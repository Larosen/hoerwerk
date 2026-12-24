//! Audio files: which files count, ffprobe through the hw-run jail (cached by modification time), tags and covers.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Map, Value, json};

use crate::words::natural_path_cmp;

pub const AUDIO_EXTS: [&str; 16] = [
    "mp3", "m4a", "m4b", "mp4", "aac", "flac", "ogg", "oga", "opus", "wav", "wma", "aif", "aiff", "mka", "ape", "alac",
];
/// Containers ffprobe/ffmpeg may open: audio only (docker/build-ffmpeg.sh builds exactly these).
pub const AUDIO_DEMUXERS: &str = "mp3,mov,aac,flac,ogg,wav,w64,aiff,asf,matroska,ape,wv,caf,mpc,mpc8,tta,au,amr,dsf";

fn ext_of(name: &str) -> String {
    let base = name.rsplit('/').next().unwrap_or(name);
    match base.rfind('.') {
        Some(i) if i > 0 && !base[..i].chars().all(|c| c == '.') => base[i + 1..].to_lowercase(),
        _ => String::new(),
    }
}

pub fn is_audio(name: &str) -> bool {
    !name.starts_with('.') && AUDIO_EXTS.contains(&ext_of(name).as_str()) && !is_leftover(name)
}

/// What a tool left behind while it worked: "Buch.tmp.m4b", "x.part", an "accessTest" probe – never part of a book.
pub fn is_leftover(name: &str) -> bool {
    let base = name.rsplit('/').next().unwrap_or(name).to_lowercase();
    let stem = base.rsplit_once('.').map_or(base.as_str(), |(a, _)| a);
    base == "accesstest"
        || [".tmp", ".temp", ".part", ".partial", ".crdownload", ".!qb"]
            .iter()
            .any(|x| base.ends_with(x))
        || [".tmp", ".temp", ".part", ".partial"].iter().any(|x| stem.ends_with(x))
}

/// Leftovers directly in a book folder (see `is_leftover`, and empty audio files – a download that broke off):
/// to be cleared away. Other empty files are no leftovers: an empty desc.txt or reader.txt is a sidecar that
/// Audiobookshelf reads, written by some tool without content – harmless, and not ours to judge.
pub fn leftovers(folder: &Path) -> Vec<String> {
    let Ok(rd) = std::fs::read_dir(folder) else {
        return Vec::new();
    };
    let mut out: Vec<String> = rd
        .flatten()
        .filter(|e| is_regular(&e.path()))
        .map(|e| {
            (
                e.file_name().to_string_lossy().into_owned(),
                e.metadata().map(|m| m.len()).unwrap_or(1),
            )
        })
        .filter(|(n, size)| {
            !n.starts_with('.') && (is_leftover(n) || (*size == 0 && AUDIO_EXTS.contains(&ext_of(n).as_str())))
        })
        .map(|(n, _)| n)
        .collect();
    out.sort();
    out
}

/// Copies among a book's audio files: the same recording a second time (same length to the second, nearly the
/// same size, and the same bytes at two places – tags of another length shift them a little, so they are looked
/// for in a window). Merged, the book would play twice. Returns (the copy, the file it copies); the copy is the one
/// with the worse name ("(0000)", "Kopie", "(1)") or else the later one.
pub fn copies(folder: &Path, files: &[String]) -> Vec<(String, String)> {
    const MIN: u64 = 20 * 1024 * 1024; // whole books and long parts – short tracks only beside a namesake
    let mut sized: Vec<(String, u64)> = files
        .iter()
        .filter_map(|f| std::fs::metadata(folder.join(f)).ok().map(|m| (f.clone(), m.len())))
        .filter(|(f, n)| *n >= MIN || files.iter().any(|g| namesakes(f, g)))
        .collect();
    sized.sort_by_key(|(_, n)| *n);
    let mut out: Vec<(String, String)> = Vec::new();
    let duration = |f: &str| probe_cached(&folder.join(f))["duration"].as_f64().unwrap_or(0.0);
    for i in 0..sized.len() {
        for j in i + 1..sized.len() {
            let ((a, na), (b, nb)) = (&sized[i], &sized[j]);
            if (*nb as f64) > (*na as f64) * 1.02 {
                break; // sorted by size: the rest is bigger still
            }
            if ext_of(a) != ext_of(b) || out.iter().any(|(c, _)| c == a || c == b) {
                continue;
            }
            // a short track is a copy only of its namesake ("03.mp3" and "03 (1).mp3"): tracks of the same
            // length are common in a book
            if (*na < MIN || *nb < MIN) && !namesakes(a, b) {
                continue;
            }
            let (da, db) = (duration(a), duration(b));
            if da <= 0.0 || (da - db).abs() > 1.0 || !same_bytes(&folder.join(a), &folder.join(b)) {
                continue;
            }
            let worse = |n: &str| {
                let l = n.to_lowercase();
                l.contains("(0000)") || l.contains("kopie") || l.contains(" copy") || l.contains("(1)")
            };
            let (copy, orig) = if worse(a) && !worse(b) {
                (a, b)
            } else if worse(b) && !worse(a) {
                (b, a)
            } else if files.iter().position(|f| f == a) > files.iter().position(|f| f == b) {
                (a, b)
            } else {
                (b, a)
            };
            out.push((copy.clone(), orig.clone()));
        }
    }
    out
}

/// A file's name without what copying adds: "03 (1).mp3", "03 - Kopie.mp3", "03 copy.mp3", "03 (0000).mp3" → "03".
fn copy_stem(name: &str) -> String {
    let base = name.rsplit('/').next().unwrap_or(name).to_lowercase();
    let stem = match base.rfind('.') {
        Some(i) if i > 0 => base[..i].to_string(),
        _ => base,
    };
    crate::rx::sub(
        crate::rx!(r"(?:\s*(?:\(\d{1,4}\)|-?\s*kopie(?:\s*\(\d+\))?|-?\s*copy(?:\s*\d+)?))+$"),
        &stem,
        "",
    )
    .trim()
    .to_string()
}

/// Two names of which one is the other with what copying adds, in the same folder.
fn namesakes(a: &str, b: &str) -> bool {
    let dir = |n: &str| n.rsplit_once('/').map_or("", |x| x.0).to_string();
    a != b && dir(a) == dir(b) && ext_of(a) == ext_of(b) && copy_stem(a) == copy_stem(b) && !copy_stem(a).is_empty()
}

/// The whole book a second time beside the first, file by file another one: an M4B beside its MP3s, the same CD in
/// two folders. (name, seconds, bytes) of every file → the files of the second copy and what they copy. The two
/// halves must be equally long to a second per track (folders) or to half a percent in sum (formats). Two folders
/// count only when they hold the same files, a byte copy (`same`, asked for the longest track of the first folder
/// and its namesake in the second): two CDs of a book split into tracks of equal length are just as long, but no
/// copy. A re-encoded copy is left to the length warning of the job, not removed automatically.
pub fn second_set(files: &[(String, f64, u64)], same: &dyn Fn(&str, &str) -> bool) -> Option<(Vec<String>, String)> {
    let total: f64 = files.iter().map(|f| f.1).sum();
    if files.len() < 2 || total < 600.0 {
        return None;
    }
    let describe = |g: &[&(String, f64, u64)]| {
        if g.len() == 1 {
            g[0].0.clone()
        } else {
            crate::text::t(
                "{n} Dateien ({what})",
                &[
                    ("n", &g.len().to_string()),
                    (
                        "what",
                        &g[0]
                            .0
                            .rsplit_once('/')
                            .map_or_else(|| ext_of(&g[0].0).to_uppercase(), |x| x.0.to_string()),
                    ),
                ],
            )
        }
    };
    let sum = |g: &[&(String, f64, u64)]| g.iter().map(|f| f.1).sum::<f64>();
    let bytes = |g: &[&(String, f64, u64)]| g.iter().map(|f| f.2).sum::<u64>();
    // by format: one M4B (or a set of M4A) beside MP3s of the same length
    let mut exts: Vec<String> = files.iter().map(|f| ext_of(&f.0)).collect();
    exts.sort();
    exts.dedup();
    if exts.len() == 2 {
        let a: Vec<&(String, f64, u64)> = files.iter().filter(|f| ext_of(&f.0) == exts[0]).collect();
        let b: Vec<&(String, f64, u64)> = files.iter().filter(|f| ext_of(&f.0) == exts[1]).collect();
        let (sa, sb) = (sum(&a), sum(&b));
        if sa.min(sb) >= 300.0 && (sa - sb).abs() <= sa.max(sb) * 0.005 + 2.0 {
            // the M4B stays (its chapters), else the bigger files (the better sound)
            let keeps_a = match (
                matches!(exts[0].as_str(), "m4b" | "m4a"),
                matches!(exts[1].as_str(), "m4b" | "m4a"),
            ) {
                (true, false) => true,
                (false, true) => false,
                _ => bytes(&a) >= bytes(&b),
            };
            let (keep, drop) = if keeps_a { (a, b) } else { (b, a) };
            return Some((drop.iter().map(|f| f.0.clone()).collect(), describe(&keep)));
        }
    }
    // by folder: two folders with the same tracks, each as long as its twin
    let dir = |n: &str| n.split_once('/').map_or(String::new(), |x| x.0.to_string());
    let mut dirs: Vec<String> = files.iter().map(|f| dir(&f.0)).collect();
    dirs.sort();
    dirs.dedup();
    if dirs.len() == 2 {
        let a: Vec<&(String, f64, u64)> = files.iter().filter(|f| dir(&f.0) == dirs[0]).collect();
        let b: Vec<&(String, f64, u64)> = files.iter().filter(|f| dir(&f.0) == dirs[1]).collect();
        let lengths = |g: &[&(String, f64, u64)]| {
            let mut l: Vec<f64> = g.iter().map(|f| f.1).collect();
            l.sort_by(f64::total_cmp);
            l
        };
        let (la, lb) = (lengths(&a), lengths(&b));
        let longest = |g: &[&(String, f64, u64)]| {
            g.iter()
                .max_by(|x, y| x.1.total_cmp(&y.1))
                .map_or(String::new(), |f| f.0.clone())
        };
        // the longest track of the first folder against its namesake in the second (tracks are often equally long),
        // else against the second folder's longest
        let first = longest(&a);
        let file_name = |p: &str| p.rsplit('/').next().unwrap_or(p).to_string();
        let twin = b
            .iter()
            .find(|f| file_name(&f.0) == file_name(&first))
            .map_or_else(|| longest(&b), |f| f.0.clone());
        if a.len() == b.len()
            && sum(&a) >= 300.0
            && la.iter().zip(&lb).all(|(x, y)| (x - y).abs() <= 1.5)
            && same(&first, &twin)
        {
            // the copy is the folder with the worse name ("… (1)", "Kopie"), else the later one
            let worse = |d: &str| copy_stem(d) != d.to_lowercase();
            let (keep, drop) = if worse(&dirs[0]) && !worse(&dirs[1]) {
                (b, a)
            } else {
                (a, b)
            };
            return Some((drop.iter().map(|f| f.0.clone()).collect(), describe(&keep)));
        }
    }
    None
}

/// Everything in a book's folder that is the book a second time: single copies (`copies`) and a whole second set
/// (`second_set`). (the file to leave out, what it copies)
pub fn duplicates(folder: &Path, files: &[String]) -> Vec<(String, String)> {
    let mut out = copies(folder, files);
    let rest: Vec<(String, f64, u64)> = files
        .iter()
        .filter(|f| !out.iter().any(|(c, _)| c == *f))
        .map(|f| {
            let p = folder.join(f);
            (
                f.clone(),
                probe_cached(&p)["duration"].as_f64().unwrap_or(0.0),
                std::fs::metadata(&p).map(|m| m.len()).unwrap_or(0),
            )
        })
        .collect();
    if let Some((drop, orig)) = second_set(&rest, &|a, b| same_bytes(&folder.join(a), &folder.join(b))) {
        out.extend(drop.into_iter().map(|d| (d, orig.clone())));
    }
    out
}

/// The bytes at a third and at two thirds of `a` appear near the same places in `b` (4 KiB each, looked for
/// within ±2 MiB). Blocks with hardly any variety (silence, padding) say nothing and count as different.
fn same_bytes(a: &Path, b: &Path) -> bool {
    use std::io::{Read, Seek, SeekFrom};
    const BLOCK: usize = 4096;
    const WINDOW: u64 = 2 * 1024 * 1024;
    let read_at = |p: &Path, at: u64, len: usize| -> Option<Vec<u8>> {
        let mut f = std::fs::File::open(p).ok()?;
        f.seek(SeekFrom::Start(at)).ok()?;
        let mut buf = vec![0u8; len];
        let n = f.read(&mut buf).ok()?;
        buf.truncate(n);
        Some(buf)
    };
    let (Ok(la), Ok(lb)) = (
        std::fs::metadata(a).map(|m| m.len()),
        std::fs::metadata(b).map(|m| m.len()),
    ) else {
        return false;
    };
    [1u64, 2].iter().all(|k| {
        let at = la * k / 3;
        let Some(needle) = read_at(a, at, BLOCK).filter(|n| n.len() == BLOCK) else {
            return false;
        };
        let mut seen = [false; 256];
        needle.iter().for_each(|x| seen[*x as usize] = true);
        if seen.iter().filter(|x| **x).count() < 64 {
            return false;
        }
        let centre = lb * k / 3;
        let start = centre.saturating_sub(WINDOW);
        let Some(hay) = read_at(b, start, (WINDOW * 2) as usize + BLOCK) else {
            return false;
        };
        hay.windows(BLOCK).any(|w| w == needle.as_slice())
    })
}

/// A real file – symlinks in downloads could point at /config or /etc and are ignored.
pub fn is_regular(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_file())
}

pub fn is_real_dir(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_dir())
}

/// All audio files below `folder` (relative paths, natural order, CD1 before CD2); symlinked folders are not followed.
pub fn collect_audio(folder: &Path) -> Vec<String> {
    let mut out = Vec::new();
    let mut stack = vec![(folder.to_path_buf(), String::new())];
    while let Some((dir, rel)) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            let path = e.path();
            let sub = if rel.is_empty() {
                name.clone()
            } else {
                format!("{rel}/{name}")
            };
            if is_real_dir(&path) {
                if !name.starts_with(['.', '_']) {
                    stack.push((path, sub));
                }
            } else if is_audio(&name) && is_regular(&path) {
                out.push(sub);
            }
        }
    }
    out.sort_by(|a, b| natural_path_cmp(a, b));
    out
}

// -- the jail -------------------------------------------------------------------------------------

fn env_or(key: &str, default: &str) -> String {
    std::env::var(key)
        .ok()
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| default.to_string())
}

pub fn sandbox_mode() -> String {
    env_or("FFMPEG_SANDBOX", "auto").trim().to_lowercase()
}

/// Path of hw-run: HW_RUN, next to this program, /usr/local/bin or PATH ("" = not installed).
pub fn hw_run() -> String {
    let want = std::env::var("HW_RUN").unwrap_or_default();
    if want.eq_ignore_ascii_case("off") {
        return String::new();
    }
    if !want.is_empty() {
        return if is_executable(Path::new(&want)) {
            want
        } else {
            String::new()
        };
    }
    let mut dirs: Vec<PathBuf> = Vec::new();
    if let Some(d) = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
    {
        dirs.push(d);
    }
    dirs.push(PathBuf::from("/usr/local/bin"));
    dirs.extend(
        std::env::var("PATH")
            .unwrap_or_default()
            .split(':')
            .filter(|d| !d.is_empty())
            .map(PathBuf::from),
    );
    dirs.iter()
        .map(|d| d.join("hw-run"))
        .find(|p| is_executable(p))
        .map(|p| p.display().to_string())
        .unwrap_or_default()
}

fn is_executable(p: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

/// argv that runs `binary args` jailed to `read`/`write` (sandbox.command). Without hw-run: `require` refuses.
pub fn command(
    binary: &str,
    args: &[String],
    read: &[&Path],
    write: &[&Path],
    nice: &str,
) -> Result<Vec<String>, String> {
    let mode = sandbox_mode();
    let mut argv: Vec<String> = Vec::new();
    if mode == "off" {
        if !nice.is_empty() && nice != "0" {
            argv.extend(["nice".into(), "-n".into(), nice.into()]);
        }
    } else {
        let launcher = hw_run();
        if launcher.is_empty() {
            if mode == "require" {
                return Err("hw-run fehlt (FFMPEG_SANDBOX=require)".into());
            }
        } else {
            argv.push(launcher);
            for p in read {
                argv.extend(["--read".into(), absolute(p)]);
            }
            for p in write {
                argv.extend(["--write".into(), absolute(p)]);
            }
            if !nice.is_empty() && nice != "0" {
                argv.extend(["--nice".into(), nice.into()]);
            }
            argv.push("--".into());
        }
    }
    argv.push(binary.into());
    argv.extend(args.iter().cloned());
    Ok(argv)
}

fn absolute(p: &Path) -> String {
    std::path::absolute(p)
        .unwrap_or_else(|_| p.to_path_buf())
        .display()
        .to_string()
}

/// How ffmpeg is jailed (sandbox.status): hw-run answers with --status.
pub fn sandbox_status() -> Value {
    let mode = sandbox_mode();
    let launcher = hw_run();
    if launcher.is_empty() {
        return json!({"mode": mode, "landlock_abi": 0, "active": false, "network_blocked": false, "launcher": "none", "seccomp": false});
    }
    let out = run_output(&[launcher, "--status".into()], Duration::from_secs(10))
        .and_then(|(_, o, _)| serde_json::from_slice::<Value>(&o).ok())
        .unwrap_or(json!({}));
    let abi = out["landlock_abi"].as_i64().unwrap_or(0);
    let reason = out["reason"].as_str().unwrap_or("").to_string();
    json!({"mode": mode, "landlock_abi": abi, "reason": reason, "active": mode != "off" && abi > 0, "network_blocked": mode != "off",
           "launcher": "hw-run", "seccomp": mode != "off"})
}

static FFMPEG_VERSION: std::sync::OnceLock<String> = std::sync::OnceLock::new();

/// "7.1" & co. – or "nicht gefunden" (asked once).
pub fn ffmpeg_version() -> String {
    FFMPEG_VERSION
        .get_or_init(|| {
            let first = command(&ffmpeg_bin(), &["-hide_banner".into(), "-version".into()], &[], &[], "")
                .ok()
                .and_then(|a| run_output(&a, Duration::from_secs(20)))
                .map(|(_, o, _)| String::from_utf8_lossy(&o).lines().next().unwrap_or("").to_string())
                .unwrap_or_default();
            let v = first.replace("ffmpeg version ", "");
            let v = v.split(" Copyright").next().unwrap_or("").to_string();
            if v.is_empty() {
                crate::text::t("nicht gefunden", &[])
            } else {
                v
            }
        })
        .clone()
}

pub fn ffmpeg_bin() -> String {
    env_or("FFMPEG", "ffmpeg")
}

pub fn ffprobe_bin() -> String {
    env_or("FFPROBE", "ffprobe")
}

/// Largest stdout (ffprobe JSON) and stderr kept from a helper process.
const MAX_STDOUT: usize = 32 << 20;
const MAX_STDERR: usize = 256 << 10;

/// Read to the end, but keep only the first `cap` bytes; the rest is read and dropped so the process never blocks.
pub fn drain_head(r: &mut impl std::io::Read, cap: usize) -> Vec<u8> {
    let mut keep = Vec::new();
    let mut buf = [0u8; 16 << 10];
    while let Ok(n) = r.read(&mut buf) {
        if n == 0 {
            break;
        }
        let room = cap.saturating_sub(keep.len());
        keep.extend_from_slice(&buf[..n.min(room)]);
    }
    keep
}

/// Read to the end, but keep only the last `cap` bytes (the reason for a failure is at the end).
pub fn drain_tail(r: &mut impl std::io::Read, cap: usize) -> Vec<u8> {
    let mut keep: Vec<u8> = Vec::new();
    let mut buf = [0u8; 16 << 10];
    while let Ok(n) = r.read(&mut buf) {
        if n == 0 {
            break;
        }
        keep.extend_from_slice(&buf[..n]);
        if keep.len() > cap * 2 {
            keep.drain(..keep.len() - cap);
        }
    }
    if keep.len() > cap {
        keep.drain(..keep.len() - cap);
    }
    keep
}

/// Run argv, give up after `timeout`; stdout as bytes (None on failure to start or time out).
pub fn run_output(argv: &[String], timeout: Duration) -> Option<(i32, Vec<u8>, String)> {
    let mut child = Command::new(&argv[0])
        .args(&argv[1..])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .ok()?;
    let mut stdout = child.stdout.take()?;
    let mut stderr = child.stderr.take()?;
    let out = std::thread::spawn(move || drain_head(&mut stdout, MAX_STDOUT));
    let err = std::thread::spawn(move || String::from_utf8_lossy(&drain_tail(&mut stderr, MAX_STDERR)).into_owned());
    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) if start.elapsed() < timeout => std::thread::sleep(Duration::from_millis(20)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    };
    Some((
        status.code().unwrap_or(-1),
        out.join().unwrap_or_default(),
        err.join().unwrap_or_default(),
    ))
}

/// ffprobe's JSON with every tag byte as it is in the file: by default ffprobe puts "�" in place of whatever is not
/// UTF-8 – the umlauts of ID3v1 tags (Latin-1 by definition) and of tags written by older programs – and then the
/// letter is gone for good. `charset::decode` reads those bytes instead.
pub const PRINT_JSON: &str = "json=sv=ignore";

/// Runs ffprobe with `args` (which ask for `PRINT_JSON`) and reads its answer; {} when it gives none. An ffprobe
/// too old for the option is asked once more the old way.
pub fn probe_json(args: &[String], path: &Path, timeout: Duration) -> Value {
    let ask = |args: &[String]| {
        let (_, out, err) = command(&ffprobe_bin(), args, &[path], &[], "")
            .ok()
            .and_then(|argv| run_output(&argv, timeout))?;
        Some((serde_json::from_str::<Value>(&crate::charset::decode(&out)).ok(), err))
    };
    match ask(args) {
        Some((Some(data), _)) => data,
        Some((None, err)) if err.contains("'sv'") => {
            let plain: Vec<String> = args
                .iter()
                .map(|a| if a == PRINT_JSON { "json".to_string() } else { a.clone() })
                .collect();
            ask(&plain).and_then(|(data, _)| data).unwrap_or(json!({}))
        }
        _ => json!({}),
    }
}

/// {duration, tags, bit_rate, sample_rate, channels, audio_codec, cover_codec} – like meta.probe.
pub fn probe(path: &Path) -> Value {
    let args: Vec<String> = [
        "-v",
        "error",
        "-protocol_whitelist",
        "file",
        "-format_whitelist",
        AUDIO_DEMUXERS,
        "-print_format",
        PRINT_JSON,
        "-show_format",
        "-show_streams",
    ]
    .iter()
    .map(|s| s.to_string())
    .chain([path.display().to_string()])
    .collect();
    let data = probe_json(&args, path, Duration::from_secs(60));
    let fmt = &data["format"];
    // no answer at all is not "no sound": whoever builds a book from this file must know
    let unreadable = !fmt.is_object();
    let mut tags: Map<String, Value> = fmt["tags"]
        .as_object()
        .map(|o| o.iter().map(|(k, v)| (k.to_lowercase(), v.clone())).collect())
        .unwrap_or_default();
    let num = |v: &Value| {
        v.as_str()
            .and_then(|s| s.parse::<f64>().ok())
            .or_else(|| v.as_f64())
            .unwrap_or(0.0)
    };
    let mut info = json!({"duration": num(&fmt["duration"]), "bit_rate": num(&fmt["bit_rate"]) as i64,
                          "sample_rate": null, "channels": null, "cover_codec": null, "audio_codec": null});
    for s in data["streams"].as_array().cloned().unwrap_or_default() {
        if s["codec_type"] == "audio" && info["sample_rate"].is_null() {
            let rate = num(&s["sample_rate"]) as i64;
            info["sample_rate"] = if rate > 0 { json!(rate) } else { Value::Null };
            info["channels"] = s["channels"].clone();
            info["audio_codec"] = s["codec_name"].clone();
            for (k, v) in s["tags"].as_object().cloned().unwrap_or_default() {
                tags.entry(k.to_lowercase()).or_insert(v);
            }
        } else if s["codec_type"] == "video"
            && info["cover_codec"].is_null()
            && (s["disposition"]["attached_pic"].as_i64().unwrap_or(0) != 0
                || s["codec_name"] == "mjpeg"
                || s["codec_name"] == "png")
        {
            info["cover_codec"] = s["codec_name"].clone();
        }
    }
    // old MP3 tags: UTF-8 written as Latin-1 reads as "GrÃ¶Ã\u{9f}e"
    for v in tags.values_mut() {
        if let Some(text) = v.as_str() {
            *v = Value::String(crate::text::repair_mojibake(text));
        }
    }
    info["tags"] = Value::Object(tags);
    if unreadable {
        info["unreadable"] = json!(true);
    }
    info
}

/// Bytes an ID3v2 tag takes at the start of a file (0: none).
fn id3_len(head: &[u8]) -> u64 {
    if head.len() < 10 || &head[..3] != b"ID3" {
        return 0;
    }
    let size = head[6..10].iter().fold(0u64, |n, b| n << 7 | u64::from(b & 0x7f));
    10 + size + if head[5] & 0x10 != 0 { 10 } else { 0 }
}

/// The first bytes after `skip`, at most `n`.
fn bytes_at(path: &Path, skip: u64, n: usize) -> Vec<u8> {
    use std::io::{Read, Seek, SeekFrom};
    let mut out = vec![0; n];
    let read = std::fs::File::open(path).and_then(|mut f| {
        f.seek(SeekFrom::Start(skip))?;
        f.read(&mut out)
    });
    out.truncate(read.unwrap_or(0));
    out
}

/// Nothing but tags: not one byte where sound could be (an empty "Opening Credits" of a split download). ffprobe
/// cannot read such a file, but there is nothing in it to lose.
pub fn tags_only(path: &Path) -> bool {
    let tags = id3_len(&bytes_at(path, 0, 10));
    let Ok(len) = std::fs::metadata(path).map(|m| m.len()) else {
        return false;
    };
    tags > 0 && (len <= tags || (len == tags + 128 && bytes_at(path, tags, 3) == b"TAG"))
}

/// Whether the stated length is only a guess from the first frames: raw AAC, and MP3 without a Xing/VBRI header.
pub fn length_is_a_guess(path: &Path) -> bool {
    match ext_of(&path.display().to_string()).as_str() {
        "aac" => true,
        "mp3" => {
            let head = bytes_at(path, id3_len(&bytes_at(path, 0, 10)), 4096);
            ![b"Xing", b"Info", b"VBRI"]
                .iter()
                .any(|mark| head.windows(4).any(|w| w == *mark))
        }
        _ => false,
    }
}

static CACHE: LazyLock<Mutex<HashMap<PathBuf, (Stamp, Value)>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

/// What tells that a file changed: its modification time, size and status-change time. Hörwerk puts the
/// modification time of a reworked book back (see `Times`), the status-change time it cannot: a cache keyed by
/// this sees every rewrite.
pub type Stamp = (f64, u64, i64, i64);

pub fn stamp(path: &Path) -> Option<Stamp> {
    use std::os::unix::fs::MetadataExt;
    let m = std::fs::metadata(path).ok()?;
    let modified = m
        .modified()
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_secs_f64();
    Some((modified, m.len(), m.ctime(), m.ctime_nsec()))
}

pub fn mtime(path: &Path) -> Option<f64> {
    let m = std::fs::metadata(path).ok()?.modified().ok()?;
    Some(m.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs_f64())
}

/// The dates of a book's files and folder, taken before Hörwerk rewrites it (tags, chapters, cover, filed anew) and
/// put back afterwards: a reworked book is not a new one for the programs that go by the files' dates. Paths are
/// relative to the book's folder ("" is the folder itself); times in seconds since 1970 (modified, accessed).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Times {
    entries: Vec<(String, f64, f64)>,
}

/// Disc folders (CD1, CD2) and a little more; a folder deeper than this is no book's.
const TIMES_DEPTH: usize = 3;
const TIMES_MAX: usize = 5000;

fn secs(t: std::io::Result<std::time::SystemTime>) -> Option<f64> {
    Some(t.ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs_f64())
}

fn system_time(secs: f64) -> std::time::SystemTime {
    std::time::UNIX_EPOCH + Duration::from_secs_f64(secs.max(0.0))
}

impl Times {
    /// The dates as they are now (empty when the folder is not there).
    pub fn of(folder: &Path) -> Times {
        let mut entries = Vec::new();
        let Ok(m) = std::fs::metadata(folder) else {
            return Times::default();
        };
        if !m.is_dir() {
            return Times::default();
        }
        let (Some(md), Some(ac)) = (secs(m.modified()), secs(m.accessed())) else {
            return Times::default();
        };
        entries.push((String::new(), md, ac));
        fn walk(dir: &Path, rel: &str, depth: usize, out: &mut Vec<(String, f64, f64)>) {
            let Ok(rd) = std::fs::read_dir(dir) else { return };
            for e in rd.flatten() {
                if out.len() >= TIMES_MAX {
                    return;
                }
                let Ok(meta) = std::fs::symlink_metadata(e.path()) else {
                    continue;
                };
                if meta.file_type().is_symlink() {
                    continue;
                }
                let name = e.file_name().to_string_lossy().into_owned();
                let path = if rel.is_empty() { name } else { format!("{rel}/{name}") };
                if let (Some(md), Some(ac)) = (secs(meta.modified()), secs(meta.accessed())) {
                    out.push((path.clone(), md, ac));
                }
                if meta.is_dir() && depth < TIMES_DEPTH {
                    walk(&e.path(), &path, depth + 1, out);
                }
            }
        }
        walk(folder, "", 1, &mut entries);
        Times { entries }
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// The book's own date: the newest audio file (what the library shows and compares).
    pub fn audio(&self) -> Option<f64> {
        self.entries
            .iter()
            .filter(|(p, _, _)| !p.is_empty() && is_audio(p))
            .map(|(_, m, _)| *m)
            .reduce(f64::max)
    }

    /// Puts the dates back into `folder` (the book's folder now – it may have moved): every file and folder that
    /// was there gets its own date, one that is new (a cover, the M4B of a book filed anew) the book's date. Files
    /// first, the folders last, the deepest first – writing into a folder changes its date. Returns how many dates
    /// were set; one that cannot be set (another owner, a share without dates) is left as it is.
    pub fn put_back(&self, folder: &Path) -> usize {
        let Some(book) = self
            .audio()
            .or_else(|| self.entries.iter().map(|(_, m, _)| *m).reduce(f64::max))
        else {
            return 0;
        };
        let known: HashMap<&str, (f64, f64)> = self.entries.iter().map(|(p, m, a)| (p.as_str(), (*m, *a))).collect();
        let now = Times::of(folder);
        let mut todo: Vec<(&str, bool)> = Vec::new();
        for (p, _, _) in &now.entries {
            let is_dir = p.is_empty() || folder.join(p).is_dir();
            todo.push((p.as_str(), is_dir));
        }
        // files before folders; deeper folders before the ones that hold them
        todo.sort_by_key(|(p, is_dir)| {
            (
                *is_dir,
                std::cmp::Reverse(p.matches('/').count() + usize::from(!p.is_empty())),
            )
        });
        let mut set = 0;
        for (p, _) in todo {
            // a picture keeps the date of its change: it is what tells the page (and its cache) that the cover is new
            if crate::library::COVER_FILES.contains(&p) {
                continue;
            }
            let (m, a) = known.get(p).copied().unwrap_or((book, book));
            let path = if p.is_empty() {
                folder.to_path_buf()
            } else {
                folder.join(p)
            };
            let times = std::fs::FileTimes::new()
                .set_modified(system_time(m))
                .set_accessed(system_time(a));
            if std::fs::File::open(&path).and_then(|f| f.set_times(times)).is_ok() {
                set += 1;
            }
        }
        set
    }

    pub fn to_json(&self) -> Value {
        json!(
            self.entries
                .iter()
                .map(|(p, m, a)| json!([p, m, a]))
                .collect::<Vec<_>>()
        )
    }

    pub fn from_json(v: &Value) -> Times {
        let entries = v
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|e| {
                Some((
                    e.get(0)?.as_str()?.to_string(),
                    e.get(1)?.as_f64()?,
                    e.get(2)?.as_f64()?,
                ))
            })
            .collect();
        Times { entries }
    }
}

/// probe() cached by the file's stamp (time, size, status change); {} when the file is gone.
pub fn probe_cached(path: &Path) -> Value {
    let Some(mt) = stamp(path) else { return json!({}) };
    if let Some((t, v)) = CACHE.lock().unwrap_or_else(|p| p.into_inner()).get(path)
        && *t == mt
    {
        return v.clone();
    }
    let v = probe(path);
    if v["unreadable"] == true {
        return v; // the share may only have hiccuped: asked again next time
    }
    let mut c = CACHE.lock().unwrap_or_else(|p| p.into_inner());
    if c.len() > 20000 {
        c.clear();
    }
    c.insert(path.to_path_buf(), (mt, v.clone()));
    v
}

/// As if `path` had been looked at already (for tests that need lengths, not sound).
#[cfg(test)]
pub fn put_test_probe(path: &Path, v: Value) {
    let at = stamp(path).expect("a file");
    CACHE
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .insert(path.to_path_buf(), (at, v));
}

/// The tags of an M4B as a book (tagger.read_book).
pub fn read_book(path: &Path) -> Value {
    hw_tags::read_book(path)
}

/// The picture inside an audio file: M4B/M4A from the tags, MP3/FLAC through the jailed ffmpeg.
pub fn embedded_cover(path: &Path) -> Option<Vec<u8>> {
    match ext_of(&path.display().to_string()).as_str() {
        "m4b" | "m4a" | "mp4" => hw_tags::embedded_cover(path),
        "mp3" | "flac" => {
            let args: Vec<String> = [
                "-v",
                "error",
                "-protocol_whitelist",
                "file",
                "-format_whitelist",
                AUDIO_DEMUXERS,
                "-i",
            ]
            .iter()
            .map(|s| s.to_string())
            .chain([path.display().to_string()])
            .chain(
                [
                    "-map",
                    "0:v:0",
                    "-c",
                    "copy",
                    "-frames:v",
                    "1",
                    "-f",
                    "image2pipe",
                    "pipe:1",
                ]
                .iter()
                .map(|s| s.to_string()),
            )
            .collect();
            let argv = command(&ffmpeg_bin(), &args, &[path], &[], "").ok()?;
            let (code, out, _) = run_output(&argv, Duration::from_secs(30))?;
            (code == 0 && !out.is_empty()).then_some(out)
        }
        _ => None,
    }
}

pub fn image_type(data: &[u8]) -> Option<&'static str> {
    if data.starts_with(b"\xff\xd8\xff") {
        Some("image/jpeg")
    } else if data.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else {
        None
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::path::Path;

    /// Sets a file's or folder's dates (modified and accessed) to `secs` since 1970.
    pub fn date(path: &Path, secs: f64) {
        let at = std::time::UNIX_EPOCH + std::time::Duration::from_secs_f64(secs);
        let times = std::fs::FileTimes::new().set_modified(at).set_accessed(at);
        std::fs::File::open(path).unwrap().set_times(times).unwrap();
    }

    #[test]
    fn a_reworked_book_gets_its_dates_back() {
        use std::fs;
        let dir = std::env::temp_dir().join(format!("hw-times-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("CD1")).unwrap();
        fs::write(dir.join("CD1/01.mp3"), b"x").unwrap();
        fs::write(dir.join("cover.jpg"), b"x").unwrap();
        date(&dir.join("CD1/01.mp3"), 1_600_000_000.0);
        date(&dir.join("cover.jpg"), 1_500_000_000.0);
        date(&dir.join("CD1"), 1_600_000_100.0);
        date(&dir, 1_600_000_200.0);
        let before = super::Times::of(&dir);
        assert_eq!(before.audio(), Some(1_600_000_000.0));
        assert_eq!(super::Times::from_json(&before.to_json()), before);
        // the rework: tags written, a picture replaced, a file that was not there
        fs::write(dir.join("CD1/01.mp3"), b"xy").unwrap();
        fs::write(dir.join("cover.jpg"), b"neu").unwrap();
        fs::write(dir.join("metadata.json"), b"{}").unwrap();
        assert_eq!(before.put_back(&dir), 4);
        let m = |p: &str| super::mtime(&dir.join(p)).unwrap();
        assert_eq!(m("CD1/01.mp3"), 1_600_000_000.0);
        assert!(
            m("cover.jpg") > 1_600_000_000.0,
            "a replaced picture keeps its new date: it tells the cache"
        );
        assert_eq!(m("metadata.json"), 1_600_000_000.0, "a new file gets the book's date");
        assert_eq!(m("CD1"), 1_600_000_100.0);
        assert_eq!(
            super::mtime(&dir).unwrap(),
            1_600_000_200.0,
            "the folder last: writing into it dates it"
        );
        // nothing there: nothing taken, nothing set
        assert!(super::Times::of(&dir.join("nichtda")).is_empty());
        assert!(super::Times::of(&dir.join("cover.jpg")).is_empty());
        assert_eq!(super::Times::default().put_back(&dir), 0);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn leftovers_of_tools_are_no_audio() {
        for name in [
            "Buch.tmp.m4b",
            "accessTest",
            "AccessTest",
            "01.mp3.part",
            "x.crdownload",
            "Folge.partial.mp3",
            "a.m4b.!qB",
        ] {
            assert!(super::is_leftover(name), "{name}");
            assert!(!super::is_audio(name), "{name}");
        }
        for name in ["Das Temperament.m4b", "Teil 1.mp3", "Partitur.m4a", "Kapitel.tmpl.mp3"] {
            assert!(!super::is_leftover(name), "{name}");
            assert!(super::is_audio(name), "{name}");
        }
    }

    #[test]
    fn leftovers_in_a_folder_are_named_but_hidden_files_left_alone() {
        let dir = std::env::temp_dir().join(format!("hw-left-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("Buch.m4b"), b"audio").unwrap();
        std::fs::write(dir.join("Buch.tmp.m4b"), b"half").unwrap();
        std::fs::write(dir.join("leer.mp3"), b"").unwrap();
        // empty sidecars of other tools stay: Audiobookshelf reads them, nothing is wrong with them
        for side in ["desc.txt", "reader.txt", "metadata.json", ".ignore"] {
            std::fs::write(dir.join(side), b"").unwrap();
        }
        std::fs::write(dir.join("accessTest"), b"x").unwrap();
        assert_eq!(super::leftovers(&dir), ["Buch.tmp.m4b", "accessTest", "leer.mp3"]);
        // too small to be a whole book: never a copy
        std::fs::write(dir.join("Buch (1).m4b"), b"audio").unwrap();
        assert!(super::copies(&dir, &["Buch.m4b".into(), "Buch (1).m4b".into()]).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[test]
    fn drains_keep_only_the_cap_but_read_everything() {
        let data: Vec<u8> = (0..100_000u32).map(|i| (i % 251) as u8).collect();
        assert_eq!(super::drain_head(&mut &data[..], 1000), data[..1000]);
        assert_eq!(super::drain_tail(&mut &data[..], 1000), data[data.len() - 1000..]);
        assert_eq!(super::drain_tail(&mut &data[..10], 1000), data[..10]);
    }

    use super::*;

    /// A book on two CDs whose tracks are all equally long (a rip split every minute) is no second copy of one
    /// CD – only a folder with the same recording is. Needs ffmpeg.
    #[test]
    fn two_cds_with_equally_long_tracks_are_no_copy() {
        let dir = std::env::temp_dir().join(format!("hw-media-twocds-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut files = Vec::new();
        for (cd, base) in [("CD1", 300), ("CD2", 700)] {
            std::fs::create_dir_all(dir.join(cd)).unwrap();
            for i in 1..=6 {
                let name = format!("{cd}/{i:02}.mp3");
                let made = std::process::Command::new("ffmpeg")
                    .args(["-v", "error", "-y", "-f", "lavfi", "-i"])
                    .arg(format!("sine=frequency={}:duration=60", base + i * 37))
                    .args(["-c:a", "libmp3lame", "-b:a", "64k"])
                    .arg(dir.join(&name))
                    .status();
                if !made.is_ok_and(|s| s.success()) {
                    eprintln!("ffmpeg missing – two_cds_with_equally_long_tracks_are_no_copy skipped");
                    let _ = std::fs::remove_dir_all(&dir);
                    return;
                }
                files.push(name);
            }
        }
        assert_eq!(duplicates(&dir, &files), vec![], "two different CDs");
        // the same CD a second time (a sync tool's "CD1 (1)") is still a copy
        let copy = dir.join("copy");
        std::fs::create_dir_all(copy.join("CD1")).unwrap();
        std::fs::create_dir_all(copy.join("CD1 (1)")).unwrap();
        let mut twice = Vec::new();
        for i in 1..=6 {
            let src = dir.join(format!("CD1/{i:02}.mp3"));
            for cd in ["CD1", "CD1 (1)"] {
                std::fs::copy(&src, copy.join(format!("{cd}/{i:02}.mp3"))).unwrap();
                twice.push(format!("{cd}/{i:02}.mp3"));
            }
        }
        let dups = duplicates(&copy, &twice);
        assert_eq!(dups.len(), 6, "{dups:?}");
        assert!(dups.iter().all(|(d, _)| d.starts_with("CD1 (1)/")), "{dups:?}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Tracks of the same length: the longest track of the first folder is compared with its namesake in the
    /// second folder, not with whichever equally long track comes first there.
    #[test]
    fn a_copy_is_compared_with_its_namesake() {
        let f = |n: &str, s: f64| (n.to_string(), s, 1u64);
        let name = |p: &str| p.rsplit('/').next().unwrap_or("").to_string();
        // only files of the same name hold the same bytes
        let same_name = |a: &str, b: &str| name(a) == name(b);
        let mut cd: Vec<_> = (1..=6).map(|i| f(&format!("CD1/{i:02}.mp3"), 300.0)).collect();
        cd.extend((1..=6).rev().map(|i| f(&format!("CD1 (1)/{i:02}.mp3"), 300.0)));
        let (drop, _) = second_set(&cd, &same_name).expect("the copy is found");
        assert!(drop.iter().all(|d| d.starts_with("CD1 (1)/")), "{drop:?}");
        // no namesake in the second folder: its longest track is asked
        let mut other: Vec<_> = (1..=6).map(|i| f(&format!("A/{i:02}.mp3"), 300.0 + i as f64)).collect();
        other.extend((1..=6).map(|i| f(&format!("B/t{i}.mp3"), 300.0 + i as f64)));
        let asked = std::cell::RefCell::new(Vec::new());
        let _ = second_set(&other, &|a, b| {
            asked.borrow_mut().push((a.to_string(), b.to_string()));
            false
        });
        assert_eq!(*asked.borrow(), [("A/06.mp3".to_string(), "B/t6.mp3".to_string())]);
    }

    #[test]
    fn a_second_copy_of_the_whole_book_is_found() {
        let f = |n: &str, s: f64, b: u64| (n.to_string(), s, b);
        // an M4B beside its MP3s: the M4B stays
        let mp3s: Vec<_> = (1..=12)
            .map(|i| f(&format!("{i:02}.mp3"), 2985.0, 40_000_000))
            .collect();
        let mut all = mp3s.clone();
        all.push(f("Das Schweigen des Wassers.m4b", 35_820.0, 300_000_000));
        let (drop, orig) = second_set(&all, &|_, _| true).unwrap();
        assert_eq!((drop.len(), orig.as_str()), (12, "Das Schweigen des Wassers.m4b"));
        // the same CD in two folders, the copy has the worse name
        let cd: Vec<_> = (1..=10)
            .flat_map(|i| {
                let s = 300.0 + i as f64 * 7.0;
                [
                    f(&format!("CD1/{i:02}.mp3"), s, 5_000_000),
                    f(&format!("CD1 (1)/{i:02}.mp3"), s + 0.4, 5_000_100),
                ]
            })
            .collect();
        let (drop, orig) = second_set(&cd, &|_, _| true).unwrap();
        assert!(drop.iter().all(|d| d.starts_with("CD1 (1)/")), "{drop:?}");
        // as long, but not the same files: no copy
        assert!(second_set(&cd, &|_, _| false).is_none());
        assert_eq!(orig, "10 Dateien (CD1)");
        // two CDs of a book are no copy: other tracks
        let two: Vec<_> = (1..=10)
            .flat_map(|i| {
                [
                    f(&format!("CD1/{i:02}.mp3"), 300.0 + i as f64, 1),
                    f(&format!("CD2/{i:02}.mp3"), 420.0 - i as f64 * 3.0, 1),
                ]
            })
            .collect();
        assert!(second_set(&two, &|_, _| true).is_none());
        // an intro in MP3 beside the book in M4B: other lengths
        assert!(second_set(&[f("Intro.mp3", 300.0, 1), f("Buch.m4b", 30_000.0, 1)], &|_, _| true).is_none());
        // what copying adds to a name
        assert!(namesakes("03.mp3", "03 (1).mp3") && namesakes("CD1/03 - Kopie.mp3", "CD1/03.mp3"));
        assert!(
            !namesakes("03.mp3", "04.mp3")
                && !namesakes("CD1/03.mp3", "CD2/03.mp3")
                && !namesakes("Teil 1.mp3", "Teil.mp3")
        );
    }

    #[test]
    fn audio_files() {
        assert!(
            is_audio("01.MP3") && is_audio("a.b.m4b") && !is_audio(".x.mp3") && !is_audio("run.sh") && !is_audio("mp3")
        );
        let dir = std::env::temp_dir().join(format!("hw-media-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for f in [
            "CD2/01.mp3",
            "CD1/10.mp3",
            "CD1/2.mp3",
            ".hidden/x.mp3",
            "_skip/y.mp3",
            "cover.jpg",
        ] {
            let p = dir.join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, b"x").unwrap();
        }
        std::os::unix::fs::symlink("/etc/hostname", dir.join("link.mp3")).unwrap();
        assert_eq!(collect_audio(&dir), ["CD1/2.mp3", "CD1/10.mp3", "CD2/01.mp3"]);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
