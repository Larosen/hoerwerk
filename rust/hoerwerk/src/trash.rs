//! The two bins in the inbox: `_fertig` (originals of converted inbox books) and `_ersetzt` (old versions from the
//! library). What Hörwerk moves there is noted with the time it arrived; after `bin_days` days it is deleted
//! (0: kept for ever). A ledger in each bin keeps the times. What lies there without an entry – from older versions
//! or put there by hand – counts from the moment it is first seen, never by the file date (a rename keeps that).

use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

use serde_json::{Map, Value, json};

const LEDGER: &str = ".hoerwerk-bin.json";

/// Recycle bins of NAS systems: Synology, QNAP, Unraid (Recycle Bin plugin), TrueNAS and Samba.
pub const NAS_BINS: &[&str] = &["#recycle", "@Recycle", ".Recycle.Bin", ".recycle"];

/// Folders a NAS keeps for itself (bins, thumbnails, snapshots): never audiobooks, never inbox entries.
pub fn system_folder(name: &str) -> bool {
    name.starts_with(['.', '#', '@']) || name.eq_ignore_ascii_case("$RECYCLE.BIN")
}

/// The recycle bin of the NAS share that holds `dir`: looked for in `dir` and upwards, as long as it is the same
/// disk (a share mounted into the container ends there). Returns (bin, share root). Deleting from inside a
/// container bypasses that bin – so what Hörwerk puts away is moved into it, keeping its path below the share,
/// and the NAS empties it by its own rules.
pub fn nas_bin(dir: &Path) -> Option<(PathBuf, PathBuf)> {
    use std::os::unix::fs::MetadataExt;
    let mut dir = dir.to_path_buf();
    let dev = std::fs::metadata(&dir).ok()?.dev();
    loop {
        for name in NAS_BINS {
            let bin = dir.join(name);
            if bin.symlink_metadata().is_ok_and(|m| m.is_dir()) && writable(&bin) {
                return Some((bin, dir));
            }
        }
        let parent = dir.parent()?.to_path_buf();
        if std::fs::metadata(&parent).ok()?.dev() != dev {
            return None;
        }
        dir = parent;
    }
}

fn writable(path: &Path) -> bool {
    let Ok(c) = std::ffi::CString::new(path.as_os_str().as_encoded_bytes()) else {
        return false;
    };
    // SAFETY: access only reads the path
    unsafe { libc::access(c.as_ptr(), libc::W_OK) == 0 }
}
const DAY: f64 = 86400.0;

/// One lock for every bin: a move into a bin and a sweep never run at the same time.
static LOCK: Mutex<()> = Mutex::new(());

fn lock() -> MutexGuard<'static, ()> {
    LOCK.lock().unwrap_or_else(|p| p.into_inner())
}

#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct Swept {
    pub removed: usize,
    pub freed: u64,
}

impl Swept {
    fn add(&mut self, other: Swept) {
        self.removed += other.removed;
        self.freed += other.freed;
    }
}

/// The path of `item` inside `root` as the ledger keeps it ("Autor/Titel") – None for anything outside.
fn key(root: &Path, item: &Path) -> Option<String> {
    let rel = item.strip_prefix(root).ok()?;
    inside(rel).then(|| rel.to_string_lossy().into_owned())
}

/// Plain names only: no "..", no absolute path, not empty.
fn inside(rel: &Path) -> bool {
    let mut parts = rel.components().peekable();
    parts.peek().is_some() && parts.all(|c| matches!(c, Component::Normal(_)))
}

fn load(root: &Path) -> BTreeMap<String, f64> {
    std::fs::read(root.join(LEDGER))
        .ok()
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        .and_then(|v| v["items"].as_object().cloned())
        .into_iter()
        .flatten()
        .filter(|(k, _)| inside(Path::new(k)))
        .filter_map(|(k, v)| v.as_f64().map(|t| (k, t)))
        .collect()
}

fn save(root: &Path, items: &BTreeMap<String, f64>) {
    let map: Map<String, Value> = items.iter().map(|(k, v)| (k.clone(), json!(v))).collect();
    let tmp = root.join(format!("{LEDGER}.tmp"));
    let body = serde_json::to_vec(&json!({"version": 1, "items": map})).unwrap_or_default();
    if std::fs::write(&tmp, body).is_ok() {
        let _ = std::fs::rename(&tmp, root.join(LEDGER));
    }
}

/// Size on disk of a file or folder; symbolic links are not followed.
pub fn size(path: &Path) -> u64 {
    let Ok(meta) = path.symlink_metadata() else { return 0 };
    if !meta.is_dir() {
        return meta.len();
    }
    std::fs::read_dir(path)
        .map(|rd| rd.flatten().map(|e| size(&e.path())).sum())
        .unwrap_or(0)
}

fn remove(path: &Path) -> Swept {
    let freed = size(path);
    let gone = match path.symlink_metadata() {
        Ok(m) if m.is_dir() => std::fs::remove_dir_all(path),
        Ok(_) => std::fs::remove_file(path),
        Err(_) => return Swept::default(),
    };
    match gone {
        Ok(()) => Swept { removed: 1, freed },
        Err(_) => Swept::default(),
    }
}

/// Empty folders between `path` and the bin itself go too.
fn remove_empty_parents(root: &Path, path: &Path) {
    let mut dir = path.parent();
    while let Some(d) = dir {
        if d == root || !d.starts_with(root) || std::fs::remove_dir(d).is_err() {
            return;
        }
        dir = d.parent();
    }
}

fn has_entries_below(items: &BTreeMap<String, f64>, k: &str, keep: impl Fn(f64) -> bool) -> bool {
    let prefix = format!("{k}/");
    items
        .range(prefix.clone()..)
        .take_while(|(x, _)| x.starts_with(&prefix))
        .any(|(_, t)| keep(*t))
}

/// Move something into a bin and note it. `put` does the move; noted only when it worked.
pub fn file<T, E>(root: &Path, target: &Path, put: impl FnOnce() -> Result<T, E>) -> Result<T, E> {
    let _g = lock();
    let done = put()?;
    if let Some(k) = key(root, target) {
        let mut items = load(root);
        items.insert(k, crate::text::now());
        save(root, &items);
    }
    Ok(done)
}

/// Note what lies in the bin without an entry – the largest pieces that hold nothing already noted.
fn adopt(root: &Path, dir: &Path, items: &mut BTreeMap<String, f64>, now: f64) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        if e.file_name().to_string_lossy().starts_with(".hoerwerk-") {
            continue;
        }
        let path = e.path();
        let Some(k) = key(root, &path) else { continue };
        if items.contains_key(&k) {
            continue;
        }
        let is_dir = e.file_type().is_ok_and(|t| t.is_dir());
        if is_dir && has_entries_below(items, &k, |_| true) {
            adopt(root, &path, items, now);
        } else {
            items.insert(k, now);
        }
    }
}

/// An entry that is due goes – except what was put inside it later and is not due yet.
fn expire(root: &Path, path: &Path, items: &BTreeMap<String, f64>, cutoff: f64) -> Swept {
    let Some(k) = key(root, path) else {
        return Swept::default();
    };
    if !has_entries_below(items, &k, |t| t >= cutoff) {
        return remove(path);
    }
    let mut out = Swept::default();
    for e in std::fs::read_dir(path).into_iter().flatten().flatten() {
        let child = e.path();
        match key(root, &child) {
            Some(ck) if items.contains_key(&ck) => {} // its own entry decides
            Some(_) => out.add(expire(root, &child, items, cutoff)),
            None => {}
        }
    }
    out
}

/// The daily round: note what is new, delete what has been there longer than `days` days (0: nothing).
pub fn sweep(root: &Path, days: i64, now: f64) -> Swept {
    let _g = lock();
    let mut out = Swept::default();
    if !root.is_dir() {
        return out;
    }
    let mut items = load(root);
    items.retain(|k, _| root.join(k).symlink_metadata().is_ok());
    adopt(root, root, &mut items, now);
    if days > 0 {
        let cutoff = now - days as f64 * DAY;
        let due: Vec<String> = items
            .iter()
            .filter(|(_, t)| **t < cutoff)
            .map(|(k, _)| k.clone())
            .collect();
        for k in &due {
            let path = root.join(k);
            if path.symlink_metadata().is_ok() {
                out.add(expire(root, &path, &items, cutoff));
                remove_empty_parents(root, &path);
            }
        }
        for k in due {
            items.remove(&k);
        }
        items.retain(|k, _| root.join(k).symlink_metadata().is_ok());
    }
    save(root, &items);
    out
}

/// Empty a bin now (the button in the settings).
pub fn empty(root: &Path) -> Swept {
    let _g = lock();
    let mut out = Swept::default();
    for e in std::fs::read_dir(root).into_iter().flatten().flatten() {
        if e.file_name().to_string_lossy().starts_with(".hoerwerk-") {
            continue;
        }
        out.add(remove(&e.path()));
    }
    save(root, &BTreeMap::new());
    out
}

/// What lies in a bin: (entries at the top, bytes).
pub fn usage(root: &Path) -> (usize, u64) {
    let mut n = 0;
    let mut bytes = 0;
    for e in std::fs::read_dir(root).into_iter().flatten().flatten() {
        if e.file_name().to_string_lossy().starts_with(".hoerwerk-") {
            continue;
        }
        n += 1;
        bytes += size(&e.path());
    }
    (n, bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put(root: &Path, rel: &str, bytes: usize) {
        let p = root.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, vec![b'x'; bytes]).unwrap();
    }

    fn stamp(root: &Path, k: &str, t: f64) {
        let mut items = load(root);
        items.insert(k.into(), t);
        save(root, &items);
    }

    #[test]
    fn keeps_for_ever_without_a_period() {
        let dir = std::env::temp_dir().join(format!("hw-bin-keep-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        put(&dir, "Autor/Buch/01.mp3", 10);
        assert_eq!(sweep(&dir, 0, 1000.0), Swept::default());
        assert_eq!(load(&dir).get("Autor"), Some(&1000.0)); // first seen now, not by the file date
        assert_eq!(sweep(&dir, 0, 1000.0 + 400.0 * DAY), Swept::default());
        assert!(dir.join("Autor/Buch/01.mp3").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn deletes_what_is_due_and_keeps_what_came_later() {
        let dir = std::env::temp_dir().join(format!("hw-bin-due-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let t0 = 1_000_000.0;
        put(&dir, "Autor/Alt/01.mp3", 100);
        sweep(&dir, 30, t0); // "Autor" seen for the first time
        // later a second book of the same author arrives – noted on its own
        put(&dir, "Autor/Neu/01.mp3", 50);
        file::<(), ()>(&dir, &dir.join("Autor/Neu"), || Ok(())).unwrap();
        stamp(&dir, "Autor/Neu", t0 + 20.0 * DAY);
        put(&dir, "Einzeln.m4b", 7);
        stamp(&dir, "Einzeln.m4b", t0 + 25.0 * DAY);

        let out = sweep(&dir, 30, t0 + 31.0 * DAY);
        assert_eq!(out, Swept { removed: 1, freed: 100 });
        assert!(!dir.join("Autor/Alt").exists());
        assert!(dir.join("Autor/Neu/01.mp3").exists());
        assert!(dir.join("Einzeln.m4b").exists());
        assert!(!load(&dir).contains_key("Autor"));

        let out = sweep(&dir, 30, t0 + 60.0 * DAY);
        assert_eq!(out.removed, 2);
        assert!(!dir.join("Autor").exists()); // the empty author folder went with its last book
        assert!(load(&dir).is_empty());
        assert!(dir.join(LEDGER).exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn never_reaches_outside_and_follows_no_links() {
        let dir = std::env::temp_dir().join(format!("hw-bin-out-{}", std::process::id()));
        let outside = std::env::temp_dir().join(format!("hw-bin-outside-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&outside);
        put(&outside, "wichtig.txt", 5);
        std::fs::create_dir_all(&dir).unwrap();
        std::os::unix::fs::symlink(&outside, dir.join("link")).unwrap();
        assert_eq!(key(&dir, &dir.join("../x")), None);
        assert_eq!(key(&dir, &dir), None);
        stamp(&dir, &format!("../hw-bin-outside-{}", std::process::id()), 0.0); // a forged entry is ignored
        sweep(&dir, 0, 10.0);
        let out = sweep(&dir, 1, 10.0 + 2.0 * DAY);
        assert_eq!(out.removed, 1); // the link itself
        assert!(outside.join("wichtig.txt").exists());
        assert!(!dir.join("link").exists());
        std::fs::remove_dir_all(&dir).unwrap();
        std::fs::remove_dir_all(&outside).unwrap();
    }

    #[test]
    fn finds_the_bin_of_the_nas() {
        let share = std::env::temp_dir().join(format!("hw-nas-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&share);
        std::fs::create_dir_all(share.join("Hörbücher/Autor")).unwrap();
        assert!(nas_bin(&share.join("Hörbücher/Autor")).is_none_or(|(b, _)| !b.starts_with(&share)));
        std::fs::create_dir_all(share.join("#recycle")).unwrap();
        let (bin, root) = nas_bin(&share.join("Hörbücher/Autor")).unwrap();
        assert_eq!((bin, root), (share.join("#recycle"), share.clone()));
        std::fs::remove_dir_all(share.join("#recycle")).unwrap();
        std::os::unix::fs::symlink("/tmp", share.join("@Recycle")).unwrap(); // a link is no bin
        assert!(nas_bin(&share.join("Hörbücher")).is_none_or(|(b, _)| !b.starts_with(&share)));
        assert!(system_folder("#recycle") && system_folder("@eaDir") && system_folder(".Recycle.Bin"));
        assert!(!system_folder("Anna Muster"));
        std::fs::remove_dir_all(&share).unwrap();
    }

    #[test]
    fn empties_on_request() {
        let dir = std::env::temp_dir().join(format!("hw-bin-empty-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        put(&dir, "A/1.mp3", 3);
        put(&dir, "B.m4b", 4);
        sweep(&dir, 0, 1.0);
        assert_eq!(usage(&dir), (2, 7));
        assert_eq!(empty(&dir), Swept { removed: 2, freed: 7 });
        assert_eq!(usage(&dir), (0, 0));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
