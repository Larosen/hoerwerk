//! The tidy-up task "Ordner": book folders that stand in the wrong place because of how another tool named them – a
//! translator among the authors of the folder. Nothing moves by itself: there is a preview (where the book is and
//! where it would go), and only the books a person confirms are moved, one after the other, never over anything.
//!
//! Only the offending part of a path is changed; how somebody arranged the rest of their folders stays.

use std::collections::{HashMap, HashSet};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::app::App;
use crate::filing;
use crate::library::rel_of;
use crate::text::t;

fn s<'a>(e: &'a Value, k: &str) -> &'a str {
    e[k].as_str().unwrap_or("")
}

fn strs(v: &Value) -> Vec<String> {
    v.as_array()
        .map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect())
        .unwrap_or_default()
}

/// A book folder that would move.
#[derive(Clone, Debug, PartialEq)]
pub struct Move {
    pub path: String,
    pub target: String,
    pub title: String,
    pub reasons: Vec<&'static str>,
    /// why it cannot move: (code, the other path it is about)
    pub conflict: Option<(&'static str, String)>,
}

impl Move {
    pub fn to_json(&self) -> Value {
        json!({"path": self.path, "target": self.target, "title": self.title, "reasons": self.reasons,
               "conflict": self.conflict.as_ref().map(|(code, other)| json!({"code": code, "other": other}))})
    }
}

/// The name a folder above a book should have – None when it is right.
fn right_folder_name(name: &str, authors: &[String]) -> Option<(String, &'static str)> {
    let clean = crate::audible::strip_roles(name);
    if clean != name {
        // only a translator stood there: the book's own authors take the place
        let clean = if clean.is_empty() { authors.join(", ") } else { clean };
        return (!clean.is_empty()).then(|| (filing::sanitize(&clean), "translator"));
    }
    None
}

/// Where a book should be instead: (folder relative to the library, why) – None when it is where it belongs.
fn wanted(entry: &Value, root: &Path) -> Option<(String, Vec<&'static str>)> {
    let path = s(entry, "path");
    if path.is_empty() || path == "." {
        return None;
    }
    let mut parts: Vec<String> = path.split('/').map(str::to_string).collect();
    let authors = strs(&entry["authors"]);
    let mut reasons = Vec::new();
    let above = parts.len() - 1;
    for part in &mut parts[..above] {
        if let Some((clean, why)) = right_folder_name(part, &authors) {
            *part = clean;
            if !reasons.contains(&why) {
                reasons.push(why);
            }
        }
    }
    if reasons.is_empty() {
        return None;
    }
    // an author or series folder that is there already under another spelling is used
    let last = parts.pop()?;
    let parent = root.join(parts.join("/"));
    let parent = filing::reuse_existing_where(root, &parent, &|d| right_folder_name(d, &[]).is_none());
    let target = rel_of(root, &parent.join(last));
    (target != path).then_some((target, reasons))
}

fn same_file(a: &Path, b: &Path) -> bool {
    match (std::fs::symlink_metadata(a), std::fs::symlink_metadata(b)) {
        (Ok(a), Ok(b)) => a.dev() == b.dev() && a.ino() == b.ino(),
        _ => false,
    }
}

/// What stands in the way of this one move (the others are compared by `plan`).
fn in_the_way(root: &Path, from: &str, to: &str, all: &[String]) -> Option<(&'static str, String)> {
    let source = root.join(from);
    // a folder that is reached over a link (or is one): moving it could move somebody else's files
    if std::fs::canonicalize(&source).is_ok_and(|real| real != source) {
        return Some(("link", from.to_string()));
    }
    if to.starts_with(&format!("{from}/")) || from.starts_with(&format!("{to}/")) {
        return Some(("inside", to.to_string()));
    }
    let below = format!("{from}/");
    if let Some(other) = all.iter().find(|p| p.starts_with(&below)) {
        return Some(("nested", other.clone()));
    }
    let target = root.join(to);
    let mut ancestor = target.parent();
    while let Some(dir) = ancestor.filter(|d| d.starts_with(root) && *d != root) {
        match std::fs::symlink_metadata(dir) {
            Ok(m) if m.is_dir() => break,
            Ok(_) => return Some(("exists", rel_of(root, dir))),
            Err(_) => ancestor = dir.parent(),
        }
    }
    if std::fs::symlink_metadata(&target).is_ok() {
        return (!same_file(&source, &target)).then(|| ("exists", to.to_string()));
    }
    // the same name in another spelling (case, umlauts): on a share that ignores case it is the same folder
    let (parent, name) = (target.parent()?, target.file_name()?.to_string_lossy().into_owned());
    let key = filing::folder_keys(&name).0;
    let near = std::fs::read_dir(parent)
        .ok()?
        .flatten()
        .find(|e| filing::folder_keys(&e.file_name().to_string_lossy()).0 == key && !same_file(&source, &e.path()))?;
    Some(("exists", rel_of(root, &near.path())))
}

/// Every book folder that would move, with what stands in the way of each.
pub fn propose(entries: &[Value], root: &Path) -> Vec<Move> {
    if root.as_os_str().is_empty() {
        return Vec::new();
    }
    let all: Vec<String> = entries.iter().map(|e| s(e, "path").to_string()).collect();
    let mut out: Vec<Move> = entries
        .iter()
        .filter_map(|e| {
            let (target, reasons) = wanted(e, root)?;
            let path = s(e, "path").to_string();
            let conflict = in_the_way(root, &path, &target, &all);
            Some(Move {
                title: s(e, "title").to_string(),
                path,
                target,
                reasons,
                conflict,
            })
        })
        .collect();
    out.sort_by(|a, b| a.path.cmp(&b.path));
    let mut by_target: HashMap<String, Vec<usize>> = HashMap::new();
    for (i, m) in out.iter().enumerate() {
        by_target.entry(filing::folder_keys(&m.target).0).or_default().push(i);
    }
    for group in by_target.into_values().filter(|g| g.len() > 1) {
        for &i in &group {
            let other = group
                .iter()
                .find(|&&j| j != i)
                .map(|&j| out[j].path.clone())
                .unwrap_or_default();
            out[i].conflict.get_or_insert(("same", other));
        }
    }
    out
}

pub fn plan(app: &App) -> Vec<Move> {
    propose(&app.library.entries(), &app.library.root)
}

fn why_not(code: &str, other: &str) -> String {
    match code {
        "exists" => t("Am Ziel liegt schon etwas: {path}", &[("path", other)]),
        "same" => t("Ein anderes Buch soll an dieselbe Stelle: {path}", &[("path", other)]),
        "nested" => t("Im Ordner liegt noch ein anderes Buch: {path}", &[("path", other)]),
        "inside" => t("Das Ziel liegt im Ordner selbst", &[]),
        _ => t("Der Ordner ist eine Verknüpfung", &[]),
    }
}

/// Move a folder without ever replacing what is there; across disks (a mount inside the library) it is copied
/// completely before the original goes.
fn move_folder(from: &Path, to: &Path) -> std::io::Result<()> {
    let c = |p: &Path| std::ffi::CString::new(p.as_os_str().as_bytes()).map_err(std::io::Error::other);
    let (a, b) = (c(from)?, c(to)?);
    // SAFETY: two NUL-terminated paths, no memory is handed over
    let done = unsafe {
        libc::syscall(
            libc::SYS_renameat2,
            libc::AT_FDCWD,
            a.as_ptr(),
            libc::AT_FDCWD,
            b.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    };
    if done == 0 {
        return Ok(());
    }
    let error = std::io::Error::last_os_error();
    let taken = || std::fs::symlink_metadata(to).is_ok() && !same_file(from, to);
    match error.raw_os_error() {
        // a share that knows no "do not replace" (some network and FUSE file systems), or another disk: looked at
        // first – an existing folder is never a target
        Some(libc::EINVAL | libc::ENOSYS | libc::EOPNOTSUPP) if !taken() => std::fs::rename(from, to),
        Some(libc::EXDEV) if !taken() => crate::pipeline::move_path(from, to),
        // the same folder under a name that differs in case only
        Some(libc::EEXIST) if same_file(from, to) => std::fs::rename(from, to),
        _ => Err(error),
    }
}

fn checked(app: &App, path: &str, target: &str) -> Result<(PathBuf, PathBuf), String> {
    let root = &app.library.root;
    let found = plan(app).into_iter().find(|m| m.path == path);
    let Some(m) = found.filter(|_| std::fs::symlink_metadata(root.join(path)).is_ok()) else {
        return Err(t("Nicht mehr da oder schon verschoben", &[]));
    };
    if m.target != target {
        return Err(t(
            "Der Vorschlag hat sich geändert – bitte die Vorschau neu öffnen",
            &[],
        ));
    }
    if let Some((code, other)) = &m.conflict {
        return Err(why_not(code, other));
    }
    let (from, to) = (root.join(path), root.join(target));
    if app.pipeline.works_in(&from) {
        return Err(t("Wird gerade bearbeitet – erst abbrechen", &[]));
    }
    Ok((from, to))
}

/// Move the confirmed books, each only if it still goes where the preview said. Returns (moved, failed). Blocking.
pub fn apply(app: &std::sync::Arc<App>, wanted: &[(String, String)]) -> (Vec<Value>, Vec<Value>) {
    let (mut moved, mut failed) = (Vec::new(), Vec::new());
    let mut seen = HashSet::new();
    for (path, target) in wanted {
        if !seen.insert(path.as_str()) {
            continue;
        }
        let done = {
            let _guard = app.pipeline.file_guard();
            if app.renamer.status()["running"] == true || app.enricher.status()["running"] == true {
                Err(t(
                    "Gerade werden Bücher im Hintergrund geändert – bitte danach noch einmal",
                    &[],
                ))
            } else {
                checked(app, path, target).and_then(|(from, to)| {
                    let parent = to.parent().unwrap_or(&app.library.root).to_path_buf();
                    std::fs::create_dir_all(&parent)
                        .and_then(|()| move_folder(&from, &to))
                        .map_err(|e| {
                            crate::pipeline::remove_empty_parents(&parent, &app.library.root);
                            t("Verschieben fehlgeschlagen: {error}", &[("error", &e.to_string())])
                        })?;
                    follow(app, path, target);
                    crate::pipeline::remove_empty_parents(
                        from.parent().unwrap_or(&app.library.root),
                        &app.library.root,
                    );
                    Ok(())
                })
            }
        };
        match done {
            Ok(()) => {
                crate::text::info(path, &t("Ordner verschoben nach {path}", &[("path", target)]));
                moved.push(json!({"path": path, "target": target}));
            }
            Err(e) => failed.push(json!({"path": path, "error": e})),
        }
    }
    if !moved.is_empty() {
        crate::mediaservers::request_scans(app);
    }
    (moved, failed)
}

/// What Hörwerk keeps under the path of a book goes along: the index (with the dates), what was decided about it,
/// where it came from, its requests and jobs – and the media servers hear about it.
fn follow(app: &std::sync::Arc<App>, old: &str, new: &str) {
    app.library.relocate(old, new);
    app.health.relocate(app, old, new);
    app.autofix.relocate(&app.db, old, new);
    app.pipeline
        .follow_move(app, &app.library.root.join(old), &app.library.root.join(new));
    let root = app.library.root.display().to_string();
    let c = app.db.lock();
    let _ = c.execute("DELETE FROM kv WHERE key=?", [format!("origin:{new}")]);
    let _ = c.execute(
        "UPDATE kv SET key=?1 WHERE key=?2",
        [format!("origin:{new}"), format!("origin:{old}")],
    );
    let rows: Vec<(i64, String)> = c
        .prepare("SELECT id, data FROM requests")
        .and_then(|mut st| {
            st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
                .map(|rows| rows.filter_map(Result::ok).collect())
        })
        .unwrap_or_default();
    for (id, data) in rows {
        let Ok(mut data) = serde_json::from_str::<Value>(&data) else {
            continue;
        };
        let mut changed = false;
        for at in ["/path", "/upgrade/path"] {
            if let Some(v) = data.pointer_mut(at)
                && let Some(to) = v.as_str().and_then(|x| moved_path(x, &root, old, new))
            {
                *v = json!(to);
                changed = true;
            }
        }
        if changed {
            let _ = c.execute(
                "UPDATE requests SET data=? WHERE id=?",
                rusqlite::params![crate::db::compact(&data), id],
            );
        }
    }
}

/// A stored path (absolute or relative to the library) of the moved folder or of something in it, as it is now.
pub fn moved_path(value: &str, root: &str, old: &str, new: &str) -> Option<String> {
    let (prefix, rest) = match value.strip_prefix(&format!("{root}/")) {
        Some(rest) => (format!("{root}/"), rest),
        None => (String::new(), value),
    };
    let tail = rest.strip_prefix(old).filter(|x| x.is_empty() || x.starts_with('/'))?;
    Some(format!("{prefix}{new}{tail}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("hw-folders-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::canonicalize(dir).unwrap()
    }

    fn entry(path: &str) -> Value {
        json!({"path": path, "title": "T", "authors": ["Benedict Jacka"]})
    }

    #[test]
    fn a_translator_leaves_the_folder_name_and_only_that_part_changes() {
        let root = tmp("translator");
        let put = |p: &str| std::fs::create_dir_all(root.join(p)).unwrap();
        let books = [
            "Benedict Jacka, Michelle Gyo - Übersetzer/Alex Verus/01 - Fatum",
            "Michelle Gyo - Übersetzer/Buch",
            "Karl - Heinz Ott/Ein Buch",
            "Autor/Titel - Vorwort",
            "Buch",
        ];
        books.iter().for_each(|b| put(b));
        put("benedict jacka"); // there already, spelled differently: used
        let moves = propose(&books.map(entry), &root);
        let got: Vec<(&str, &str)> = moves.iter().map(|m| (m.path.as_str(), m.target.as_str())).collect();
        assert_eq!(
            got,
            [
                (books[0], "benedict jacka/Alex Verus/01 - Fatum"),
                (books[1], "benedict jacka/Buch"),
            ]
        );
        assert!(moves.iter().all(|m| m.conflict.is_none()));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn nothing_in_the_way_is_ever_replaced() {
        let root = tmp("conflicts");
        let put = |p: &str| std::fs::create_dir_all(root.join(p)).unwrap();
        put("A, X - Übersetzer/Buch");
        put("A, Y - Übersetzer/Buch");
        put("B, X - Übersetzer/Buch");
        put("B/buch"); // on a share that ignores case this is the target
        put("C, X - Übersetzer/Reihe/Band");
        let books = [
            "A, X - Übersetzer/Buch",
            "A, Y - Übersetzer/Buch",
            "B, X - Übersetzer/Buch",
            "C, X - Übersetzer/Reihe",
            "C, X - Übersetzer/Reihe/Band",
        ];
        let moves = propose(&books.map(entry), &root);
        let why: Vec<Option<&str>> = moves.iter().map(|m| m.conflict.as_ref().map(|c| c.0)).collect();
        assert_eq!(why, [Some("same"), Some("same"), Some("exists"), Some("nested"), None]);
        // an empty folder at the target is not replaced either (a plain rename would)
        put("from");
        put("to");
        assert!(move_folder(&root.join("from"), &root.join("to")).is_err());
        assert!(root.join("from").is_dir());
        assert!(move_folder(&root.join("missing"), &root.join("new")).is_err());
        assert!(!root.join("new").exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn stored_paths_follow_the_folder() {
        for (value, want) in [
            ("A/B", Some("C/B2")),
            ("/lib/A/B/x.m4b", Some("/lib/C/B2/x.m4b")),
            ("A/Bx", None),
            ("/other/A/B", None),
        ] {
            assert_eq!(moved_path(value, "/lib", "A/B", "C/B2").as_deref(), want, "{value}");
        }
    }
}
