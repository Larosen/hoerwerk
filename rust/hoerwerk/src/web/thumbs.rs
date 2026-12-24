//! Library covers, made small: a list shows them 135 px wide, the files are often 2400 px and several hundred KB.
//! `GET /api/library/cover?…&w=300|600` sends a small copy from a cache in the config folder; the address with the
//! current version of the picture may be kept by the browser for good.

use std::collections::HashSet;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use axum::http::StatusCode;
use bytes::Bytes;
use image::codecs::jpeg::JpegEncoder;
use image::imageops::FilterType;
use image::metadata::Orientation;
use image::{DynamicImage, ImageDecoder, ImageEncoder, ImageReader, Limits, RgbImage};
use sha2::{Digest, Sha256};

use super::covers::{BIG_WIDTH, LIST_WIDTH};
use super::{Reply, error};
use crate::app::App;
use crate::library::{COVER_FILES, cover_version};
use crate::media::{self, Stamp};
use crate::text::t;

/// A picture larger than this (the file, or the one inside an audio file) is no cover.
pub const MAX_COVER: u64 = 15 * 1024 * 1024;
/// Unpacked, a small file can be huge: larger pictures are not made small, the browser gets them as they are.
const MAX_PIXELS: u64 = 50_000_000;
const MAX_UNPACKED: u64 = 200 * 1024 * 1024;
/// A picture that is narrow enough already and no larger than this is kept as it is.
const AS_IT_IS: usize = 100 * 1024;
const QUALITY: u8 = 80;
/// What shows through a transparent cover once it is a JPEG.
const PAPER: [u8; 3] = [236, 234, 230];
/// Pictures made small at the same time: unpacking takes memory and a processor core.
const AT_ONCE: usize = 2;
/// The cache's own limit (some 1100 books in both widths take about 120 MB); beyond it the oldest go.
const KEEP_BYTES: u64 = 256 * 1024 * 1024;
const PRUNE_TO_BYTES: u64 = 200 * 1024 * 1024;

fn locked<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The width asked for: none (the original), one of the two the page uses, anything else is refused.
pub fn width(asked: Option<&str>) -> Result<Option<u32>, Reply> {
    match asked {
        None => Ok(None),
        Some("300") => Ok(Some(LIST_WIDTH)),
        Some("600") => Ok(Some(BIG_WIDTH)),
        Some(_) => Err(error(400, t("Ungültige Daten", &[]))),
    }
}

/// What the browser asked for.
pub struct Ask {
    /// the book's folder as in the library index, and on disk
    pub rel: String,
    pub folder: PathBuf,
    pub width: Option<u32>,
    /// `v=` of the address: what the page knew about the picture when it built it
    pub version: String,
    pub if_none_match: String,
}

/// Where a book's picture may come from, best first (true: inside an audio file).
fn sources(folder: &Path) -> impl Iterator<Item = (PathBuf, bool)> + '_ {
    let files = COVER_FILES
        .iter()
        .map(|n| (folder.join(n), false))
        .filter(|(p, _)| media::is_regular(p));
    let audio = std::iter::once_with(|| media::collect_audio(folder).into_iter().next())
        .flatten()
        .map(|f| (folder.join(f), true));
    files.chain(audio)
}

/// The picture inside `file`, or the file itself – as far as it is one that may be sent.
fn original(file: &Path, embedded: bool) -> Option<Vec<u8>> {
    let data = if embedded {
        media::embedded_cover(file)
    } else {
        std::fs::read(file).ok()
    };
    data.filter(|d| d.len() as u64 <= MAX_COVER && media::image_type(d).is_some())
}

/// The book's picture: a cover file of its folder, else the one inside its first audio file (as always). Blocks.
pub fn picture(app: &App, ask: &Ask) -> Reply {
    let cache = cache_control(app, ask);
    for (file, embedded) in sources(&ask.folder) {
        let Some(stamp) = media::stamp(&file) else { continue };
        if !embedded && stamp.1 > MAX_COVER {
            continue;
        }
        let key = key(&ask.rel, &file, stamp, ask.width);
        let etag = format!("\"{key}\"");
        let headers = |cache: &str, etag: Option<&str>| {
            let mut h = vec![("Cache-Control".to_string(), cache.to_string())];
            h.extend(etag.map(|e| ("ETag".to_string(), e.to_string())));
            h
        };
        if ask
            .if_none_match
            .split(',')
            .any(|t| t.trim().trim_start_matches("W/") == etag)
        {
            return Reply::Raw(
                StatusCode::NOT_MODIFIED,
                "image/jpeg",
                Bytes::new(),
                headers(cache, Some(&etag)),
            );
        }
        let original = || original(&file, embedded);
        let found = match ask.width {
            None => original().map(|d| (d, true)),
            Some(w) => made(&app.cfg.config_dir.join("thumbs"), &key, w, original),
        };
        let Some((data, as_asked)) = found else { continue };
        let Some(ctype) = media::image_type(&data) else {
            continue;
        };
        // the original instead of the small copy asked for: never kept for good, another time it may work
        let h = if as_asked {
            headers(cache, Some(&etag))
        } else {
            headers("private, max-age=600", None)
        };
        return Reply::Raw(StatusCode::OK, ctype, Bytes::from(data), h);
    }
    error(404, t("Kein Cover", &[]))
}

/// Between two copies made ahead.
const BREATHER: Duration = Duration::from_millis(100);

/// The list-size copies that are still missing are made after a scan, so that the first look at a big library does
/// not wait for them: one at a time, never while books are processed or somebody's cover is being made.
pub fn warm(app: &Arc<App>) {
    static RUNNING: AtomicBool = AtomicBool::new(false);
    if RUNNING.swap(true, Ordering::SeqCst) {
        return;
    }
    let app = app.clone();
    let started = std::thread::Builder::new().name("thumbs".into()).spawn(move || {
        let mut books = app.library.paths();
        books.sort();
        for rel in books {
            if app.stopping() {
                break;
            }
            // the loose files of the library's own folder have no cover address; no picture: nothing to do
            if rel != "." && app.library.entry(&rel).is_some_and(|e| e["cover"] == true) {
                warm_one(&app, &rel);
            }
        }
        RUNNING.store(false, Ordering::SeqCst);
    });
    if started.is_err() {
        RUNNING.store(false, Ordering::SeqCst);
    }
}

fn warm_one(app: &App, rel: &str) {
    // pictures that could not be made small are not tried again after every scan
    static TRIED: Mutex<Option<HashSet<String>>> = Mutex::new(None);
    let Ok(folder) = std::fs::canonicalize(app.library.root.join(rel)) else {
        return;
    };
    let dir = app.cfg.config_dir.join("thumbs");
    for (file, embedded) in sources(&folder) {
        let Some(stamp) = media::stamp(&file) else { continue };
        if !embedded && stamp.1 > MAX_COVER {
            continue;
        }
        let key = key(rel, &file, stamp, Some(LIST_WIDTH));
        if dir.join(&key).is_file() || locked(&TRIED).get_or_insert_with(HashSet::new).contains(&key) {
            return;
        }
        while app.pipeline.busy() || *locked(&AT_WORK) > 0 {
            if app.stopping() {
                return;
            }
            std::thread::sleep(Duration::from_secs(1));
        }
        let found = made(&dir, &key, LIST_WIDTH, || original(&file, embedded));
        std::thread::sleep(BREATHER);
        if let Some((_, small)) = found {
            if !small {
                crate::text::debug("Cover", &format!("{}: nicht verkleinert", file.display()));
                locked(&TRIED).get_or_insert_with(HashSet::new).insert(key);
            }
            return;
        }
    }
}

/// For good only when the address names the picture that is there now – judged by what the server knows, never by
/// the address alone. A picture inside the audio file has no version of its own (a rewritten file gets its old date
/// back), so its address is kept for a day.
fn cache_control(app: &App, ask: &Ask) -> &'static str {
    let Some(book) = app.library.entry(&ask.rel) else {
        return "private, no-cache";
    };
    let (date, picture) = (
        book["mtime"].as_f64().unwrap_or(0.0),
        book["cover_v"].as_u64().unwrap_or(0),
    );
    // written like the page writes it (books.ts `coverVersion`)
    if ask.version != format!("{date}-{picture}") || cover_version(&ask.folder) != picture {
        "private, no-cache"
    } else if picture == 0 {
        "private, max-age=86400"
    } else {
        "private, max-age=31536000, immutable"
    }
}

/// The name in the cache and the ETag: the book, the file the picture comes from as it is now, and the width.
fn key(rel: &str, file: &Path, stamp: Stamp, width: Option<u32>) -> String {
    let what = format!("{rel}\0{}\0{stamp:?}\0{width:?}", file.display());
    hex::encode(Sha256::digest(what.as_bytes()))
}

/// Pictures being made right now: whoever wants the same one waits and finds it in the cache.
static BUSY: Mutex<Option<HashSet<String>>> = Mutex::new(None);
static FREED: Condvar = Condvar::new();

struct Claim(String);

impl Claim {
    fn of(key: &str) -> Claim {
        let mut busy = locked(&BUSY);
        while busy.get_or_insert_with(HashSet::new).contains(key) {
            busy = FREED.wait(busy).unwrap_or_else(PoisonError::into_inner);
        }
        busy.get_or_insert_with(HashSet::new).insert(key.to_string());
        Claim(key.to_string())
    }
}

impl Drop for Claim {
    fn drop(&mut self) {
        if let Some(busy) = locked(&BUSY).as_mut() {
            busy.remove(&self.0);
        }
        FREED.notify_all();
    }
}

static AT_WORK: Mutex<usize> = Mutex::new(0);
static DONE: Condvar = Condvar::new();

/// One of the `AT_ONCE` places for making a picture small.
struct Turn;

impl Turn {
    fn take() -> Turn {
        let mut n = locked(&AT_WORK);
        while *n >= AT_ONCE {
            n = DONE.wait(n).unwrap_or_else(PoisonError::into_inner);
        }
        *n += 1;
        Turn
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        *locked(&AT_WORK) -= 1;
        DONE.notify_one();
    }
}

/// A whole picture – a file cut off (disk full, power gone) is made again.
fn whole(data: &[u8]) -> bool {
    match media::image_type(data) {
        Some("image/jpeg") => data.ends_with(b"\xff\xd9"),
        Some(_) => data.ends_with(b"IEND\xae\x42\x60\x82"),
        None => false,
    }
}

/// The small copy from the cache, or made now: `(picture, true)`; `(original, false)` when it cannot be made small,
/// `None` when there is no picture at all.
fn made(dir: &Path, key: &str, width: u32, original: impl Fn() -> Option<Vec<u8>>) -> Option<(Vec<u8>, bool)> {
    let path = dir.join(key);
    let cached = || std::fs::read(&path).ok().filter(|d| whole(d));
    if let Some(data) = cached() {
        return Some((data, true));
    }
    let _claim = Claim::of(key);
    if let Some(data) = cached() {
        return Some((data, true));
    }
    let original = original()?;
    let small = {
        let _turn = Turn::take();
        // a decoder that panics on an odd file costs that picture its small copy, nothing more
        std::panic::catch_unwind(|| shrink(&original, width)).ok().flatten()
    };
    let Some(small) = small else {
        return Some((original, false));
    };
    if std::fs::create_dir_all(dir).is_ok() {
        let tmp = path.with_extension("tmp");
        if std::fs::write(&tmp, &small).is_ok() && std::fs::rename(&tmp, &path).is_ok() {
            stored(dir, small.len() as u64);
        }
    }
    Some((small, true))
}

/// The picture at most `width` wide (never enlarged), upright, as JPEG; `None` if it cannot or should not be unpacked.
fn shrink(data: &[u8], width: u32) -> Option<Vec<u8>> {
    let mut reader = ImageReader::new(Cursor::new(data)).with_guessed_format().ok()?;
    let mut limits = Limits::default();
    limits.max_alloc = Some(MAX_UNPACKED);
    reader.limits(limits);
    let mut decoder = reader.into_decoder().ok()?;
    let (w, h) = decoder.dimensions();
    if u64::from(w) * u64::from(h) > MAX_PIXELS || decoder.total_bytes() > MAX_UNPACKED {
        return None;
    }
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    let profile = decoder.icc_profile().ok().flatten();
    let mut picture = DynamicImage::from_decoder(decoder).ok()?;
    picture.apply_orientation(orientation);
    if picture.width() <= width && data.len() <= AS_IT_IS {
        return Some(data.to_vec());
    }
    let mut picture = DynamicImage::ImageRgb8(on_paper(picture));
    if picture.width() > width {
        let height = (u64::from(picture.height()) * u64::from(width) / u64::from(picture.width())).max(1) as u32;
        // a quick first step to twice the size, then the good (and slower) filter
        if picture.width() > 2 * width {
            picture = picture.thumbnail_exact(2 * width, 2 * height);
        }
        picture = picture.resize_exact(width, height, FilterType::Lanczos3);
    }
    let mut out = Vec::new();
    let mut encoder = JpegEncoder::new_with_quality(&mut out, QUALITY);
    // the colours of the original (a wide-gamut scan) – only a profile for what is written here, not for CMYK
    if let Some(profile) = profile.filter(|p| p.get(16..20) == Some(b"RGB ")) {
        let _ = encoder.set_icc_profile(profile);
    }
    picture.into_rgb8().write_with_encoder(encoder).ok()?;
    Some(out)
}

/// Without transparency: see-through parts show the paper colour, not black.
fn on_paper(picture: DynamicImage) -> RgbImage {
    if !picture.color().has_alpha() {
        return picture.into_rgb8();
    }
    let see_through = picture.into_rgba8();
    RgbImage::from_fn(see_through.width(), see_through.height(), |x, y| {
        let [r, g, b, a] = see_through.get_pixel(x, y).0;
        let mix =
            |c: u8, paper: u8| ((u32::from(c) * u32::from(a) + u32::from(paper) * u32::from(255 - a)) / 255) as u8;
        image::Rgb([mix(r, PAPER[0]), mix(g, PAPER[1]), mix(b, PAPER[2])])
    })
}

/// How much the cache holds, counted once and then carried along.
static HELD: Mutex<Option<u64>> = Mutex::new(None);

fn stored(dir: &Path, added: u64) {
    let mut held = locked(&HELD);
    let total = held.map(|h| h + added);
    *held = Some(match total {
        Some(total) if total <= KEEP_BYTES => total,
        _ => prune(dir, KEEP_BYTES, PRUNE_TO_BYTES),
    });
}

/// When the cache holds more than `keep` bytes, the oldest files (books since moved or deleted, pictures since
/// replaced) go until it holds `to`; answers what it holds afterwards.
fn prune(dir: &Path, keep: u64, to: u64) -> u64 {
    let Ok(rd) = std::fs::read_dir(dir) else { return 0 };
    let mut files: Vec<(std::time::SystemTime, u64, PathBuf)> = rd
        .filter_map(Result::ok)
        .filter_map(|e| {
            let m = e.metadata().ok()?;
            Some((m.modified().ok()?, m.len(), e.path()))
        })
        .collect();
    let mut total: u64 = files.iter().map(|f| f.1).sum();
    if total <= keep {
        return total;
    }
    files.sort();
    for (_, len, path) in files {
        if total <= to {
            break;
        }
        if std::fs::remove_file(path).is_ok() {
            total -= len;
        }
    }
    total
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png(width: u32, height: u32) -> Vec<u8> {
        let mut out = Cursor::new(Vec::new());
        RgbImage::from_fn(width, height, |x, y| image::Rgb([x as u8, y as u8, (x ^ y) as u8]))
            .write_to(&mut out, image::ImageFormat::Png)
            .unwrap();
        out.into_inner()
    }

    fn size(data: &[u8]) -> (u32, u32) {
        image::load_from_memory(data).map(|i| (i.width(), i.height())).unwrap()
    }

    #[test]
    fn small_and_never_enlarged() {
        let wide = shrink(&png(900, 600), 300).unwrap();
        assert_eq!(size(&wide), (300, 200));
        assert!(whole(&wide));
        let tiny = png(40, 40);
        assert_eq!(shrink(&tiny, 300).unwrap(), tiny);
        assert!(whole(&tiny));
        assert!(!whole(&wide[..wide.len() - 1]));
        assert!(!whole(b""));
    }

    #[test]
    fn too_many_pixels_are_not_unpacked() {
        // 8000 x 7000 = 56 million pixels
        let head = |w: u32, h: u32| {
            let mut data = png(1, 1);
            data[16..20].copy_from_slice(&w.to_be_bytes());
            data[20..24].copy_from_slice(&h.to_be_bytes());
            let crc = crc(&data[12..29]);
            data[29..33].copy_from_slice(&crc.to_be_bytes());
            data
        };
        assert!(shrink(&head(8000, 7000), 300).is_none());
        assert!(shrink(&head(u32::MAX / 2, u32::MAX / 2), 300).is_none());
    }

    fn crc(data: &[u8]) -> u32 {
        let mut c = flate2::Crc::new();
        c.update(data);
        c.sum()
    }

    #[test]
    fn the_oldest_go_when_the_cache_is_full() {
        let dir = std::env::temp_dir().join(format!("hw-thumbs-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for i in 0..10u64 {
            std::fs::write(dir.join(format!("{i}")), [0u8; 100]).unwrap();
            let at = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1000 + i);
            let file = std::fs::File::options()
                .write(true)
                .open(dir.join(format!("{i}")))
                .unwrap();
            file.set_modified(at).unwrap();
        }
        assert_eq!(prune(&dir, 1000, 500), 1000); // not yet over the limit
        assert_eq!(prune(&dir, 999, 500), 500);
        let mut left: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        left.sort();
        assert_eq!(left, ["5", "6", "7", "8", "9"]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
