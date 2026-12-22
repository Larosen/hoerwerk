//! The tidy-up task "Ordner": book folders that stand in the wrong place because of how another tool named them – a
//! translator among the authors, an unresolved tag separator, a Windows short name, a heap like "Div", author and
//! title in one folder. Nothing moves by itself: there is a preview (where the book is and
//! where it would go), and only the books a person confirms are moved, one after the other, never over anything.
//!
//! Where only one name is wrong, only that part of the path changes – how somebody arranged the rest stays; a folder
//! that is wrong as a whole goes where the folder template would put a new book.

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

/// A Windows/Samba short name ("NEBOA1~T"): the real name of the folder got lost on the way.
fn is_short_name(name: &str) -> bool {
    static SHORT: std::sync::LazyLock<regex_lite::Regex> = std::sync::LazyLock::new(|| {
        regex_lite::Regex::new(r"^[^a-z\s~]{1,6}~[0-9A-Z](?:\.[^a-z\s]{1,3})?$").expect("valid regex")
    });
    SHORT.is_match(name)
}

/// The name a folder should have, when only its name is wrong: (name, why). `above`: a folder above the book's own
/// (where an author stands – a title may well end in "- Vorwort").
fn right_folder_name(name: &str, authors: &[String], above: bool) -> Option<(String, Vec<&'static str>)> {
    let mut why = Vec::new();
    let mut clean = name.to_string();
    if name.contains('\\') {
        clean = crate::audible::unseparated(&clean);
        why.push("separator");
    }
    if above {
        let stripped = crate::audible::strip_roles(&clean);
        if stripped != clean {
            // only a translator stood there: the book's own authors take the place
            clean = if stripped.is_empty() {
                authors.join(", ")
            } else {
                stripped
            };
            why.push("translator");
        }
    }
    (!why.is_empty() && !clean.is_empty()).then(|| (filing::sanitize(&clean), why))
}

/// Why the whole path is not "author/title": sorted into a heap ("Div"), or both in one folder ("Author - Title").
fn not_author_title(parts: &[&str], authors: &[String]) -> Option<&'static str> {
    if parts.len() > 1 && crate::library::is_catch_all(parts[0]) {
        return Some("catchall");
    }
    let [only] = parts else { return None };
    let (author, _) = crate::words::split_author_title(only)?;
    let known = crate::words::surnames(authors);
    let named = crate::words::surnames(&crate::words::names_of(&[&author]));
    (!named.is_disjoint(&known)).then_some("flat")
}

/// Where a book should be instead: (folder relative to the library, why) – None when it is where it belongs.
/// `place` is where the folder template would put it (asked only for folders that are wrong as a whole).
fn wanted(entry: &Value, root: &Path, place: &dyn Fn(&Value) -> PathBuf) -> Option<(String, Vec<&'static str>)> {
    let path = s(entry, "path");
    if path.is_empty() || path == "." {
        return None;
    }
    let parts: Vec<&str> = path.split('/').collect();
    let (title, authors) = (s(entry, "title"), strs(&entry["authors"]));
    let last = parts[parts.len() - 1];
    // without a real author and title there is no better place to name
    let known = !title.is_empty()
        && !authors.is_empty()
        && !authors
            .iter()
            .any(|a| crate::library::is_catch_all(a) || is_short_name(a));
    let short = parts.iter().any(|p| is_short_name(p));
    let whole = not_author_title(&parts, &authors).or_else(|| short.then_some("shortname"));
    if let Some(why) = whole.filter(|_| known && !(short && title == last)) {
        let full = place(entry);
        // a short name of the book's own folder only: the folders above stay as they are arranged
        let target = if why == "shortname" && !parts[..parts.len() - 1].iter().any(|p| is_short_name(p)) {
            root.join(parts[..parts.len() - 1].join("/")).join(full.file_name()?)
        } else {
            full
        };
        let target = respelled(root, &target)?;
        return (target != path).then(|| (target, vec![why]));
    }
    let above = parts.len() - 1;
    let mut reasons = Vec::new();
    let fixed: Vec<String> = parts
        .iter()
        .enumerate()
        .map(|(i, part)| match right_folder_name(part, &authors, i < above) {
            Some((clean, why)) => {
                for w in why {
                    if !reasons.contains(&w) {
                        reasons.push(w);
                    }
                }
                clean
            }
            None => part.to_string(),
        })
        .collect();
    if reasons.is_empty() {
        return None;
    }
    let target = respelled(root, &root.join(fixed.join("/")))?;
    (target != path).then_some((target, reasons))
}

/// The target relative to the library, with the author or series folders that are there already under another
/// spelling (not the book's own folder: that would merge two books).
fn respelled(root: &Path, target: &Path) -> Option<String> {
    let parent = filing::reuse_existing_where(root, target.parent()?, &|d| {
        right_folder_name(d, &[], true).is_none() && !is_short_name(d) && !crate::library::is_catch_all(d)
    });
    Some(rel_of(root, &parent.join(target.file_name()?)))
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

/// Every book folder that would move, with what stands in the way of each. `fine`: books whose folder a person called
/// fine as it is – they stay, and still stand in the way of others.
pub fn propose(entries: &[Value], fine: &HashSet<String>, root: &Path, place: &dyn Fn(&Value) -> PathBuf) -> Vec<Move> {
    if root.as_os_str().is_empty() {
        return Vec::new();
    }
    let all: Vec<String> = entries.iter().map(|e| s(e, "path").to_string()).collect();
    let mut out: Vec<Move> = entries
        .iter()
        .filter(|e| !fine.contains(s(e, "path")))
        .filter_map(|e| {
            let (target, reasons) = wanted(e, root, place)?;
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

/// The place the folder template of the settings names for a library book – as filing a new book would.
fn template_place(app: &App, settings: &serde_json::Map<String, Value>, entry: &Value) -> PathBuf {
    let root = &app.library.root;
    let folder = root.join(s(entry, "path"));
    // what the template may name beyond the index (year, publisher …) is in the file's tags
    let mut book = crate::library::own_audio(&folder)
        .iter()
        .find(|f| f.to_lowercase().ends_with(".m4b"))
        .map_or_else(|| json!({}), |f| crate::media::read_book(&folder.join(f)));
    for k in ["title", "authors", "narrators", "series", "series_position", "asin"] {
        if !entry[k].is_null() {
            book[k] = entry[k].clone();
        }
    }
    let template = settings
        .get("ab_folder_template")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let title = crate::tagger::clean_title(&book, &Value::Object(settings.clone()));
    filing::destination(root, &book, template, "", Some(&title)).0
}

/// Where the template puts a book is asked once per book: it reads the book's file, which takes its time on a share.
type Places = std::cell::RefCell<HashMap<String, PathBuf>>;

fn plan_with(app: &App, places: &Places) -> Vec<Move> {
    let settings = app.settings();
    let fine = app.health.folders_settled();
    propose(&app.library.entries(), &fine, &app.library.root, &|e| {
        let path = s(e, "path").to_string();
        if let Some(known) = places.borrow().get(&path) {
            return known.clone();
        }
        let place = template_place(app, &settings, e);
        places.borrow_mut().insert(path, place.clone());
        place
    })
}

pub fn plan(app: &App) -> Vec<Move> {
    plan_with(app, &Places::default())
}

/// How many books `plan` lists – for the tile, which asks every few seconds while something runs: worked out again only
/// when the library, the template or what was called fine changed.
pub fn count(app: &App) -> usize {
    use std::hash::{Hash, Hasher};
    static LAST: std::sync::Mutex<Option<(u64, usize)>> = std::sync::Mutex::new(None);
    let mut entries = app.library.entries();
    entries.sort_by(|a, b| s(a, "path").cmp(s(b, "path")));
    let mut h = std::collections::hash_map::DefaultHasher::new();
    app.library.root.hash(&mut h);
    Value::Object(app.settings()).to_string().hash(&mut h);
    for e in &entries {
        e.to_string().hash(&mut h);
    }
    let mut fine: Vec<String> = app.health.folders_settled().into_iter().collect();
    fine.sort();
    fine.hash(&mut h);
    let key = h.finish();
    let last = || LAST.lock().unwrap_or_else(|p| p.into_inner());
    if let Some((_, n)) = last().filter(|(k, _)| *k == key) {
        return n;
    }
    let n = plan(app).len();
    *last() = Some((key, n));
    n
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

fn checked(app: &App, places: &Places, path: &str, target: &str) -> Result<(PathBuf, PathBuf), String> {
    let root = &app.library.root;
    let found = plan_with(app, places).into_iter().find(|m| m.path == path);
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
    let places = Places::default();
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
                checked(app, &places, path, target).and_then(|(from, to)| {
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
        let moves = propose(&books.map(entry), &HashSet::new(), &root, &|_| root.clone());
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
    fn odd_folders_go_to_the_place_the_template_names() {
        let root = tmp("odd");
        let book = |path: &str, title: &str, author: &str| json!({"path": path, "title": title, "authors": [author]});
        let books = [
            book(
                "Benjamin von Stuckrad-Barre/NEBOA1~T",
                "Noch wach?",
                "Benjamin von Stuckrad-Barre",
            ),
            book("Camilla Läckberg\\/Die Eishexe", "Die Eishexe", "Camilla Läckberg"),
            book("Div/Irgendwas", "Der Titel", "Anna Autorin"),
            book("Andreas Gruber - Rachefrühling", "Rachefrühling", "Andreas Gruber"),
            // nothing wrong: a title with a tilde or a dash, a folder that is no author, anthologies, unknown authors
            book("Anna Autorin/Fern~ab", "Fern~ab", "Anna Autorin"),
            book("Die drei Fragezeichen - Der Fluch", "Der Fluch", "Alfred Hitchcock"),
            book("Diverse/Anthologie", "Anthologie", "Diverse"),
            book("Div/Ohne Autor", "Ohne Autor", "Div"),
            book("Anna Autorin/NOTAG~1", "NOTAG~1", "Anna Autorin"),
        ];
        for b in &books {
            std::fs::create_dir_all(root.join(s(b, "path"))).unwrap();
        }
        let place = |e: &Value| filing::destination(&root, e, "", "", None).0;
        let moves = propose(&books, &HashSet::new(), &root, &place);
        let got: Vec<(&str, &str, &str)> = moves
            .iter()
            .map(|m| (m.path.as_str(), m.target.as_str(), m.reasons[0]))
            .collect();
        assert_eq!(
            got,
            [
                ("Andreas Gruber - Rachefrühling", "Andreas Gruber/Rachefrühling", "flat"),
                (
                    "Benjamin von Stuckrad-Barre/NEBOA1~T",
                    "Benjamin von Stuckrad-Barre/Noch wach",
                    "shortname"
                ),
                (
                    "Camilla Läckberg\\/Die Eishexe",
                    "Camilla Läckberg/Die Eishexe",
                    "separator"
                ),
                ("Div/Irgendwas", "Anna Autorin/Der Titel", "catchall"),
            ]
        );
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
        let moves = propose(&books.map(entry), &HashSet::new(), &root, &|_| root.clone());
        let why: Vec<Option<&str>> = moves.iter().map(|m| m.conflict.as_ref().map(|c| c.0)).collect();
        assert_eq!(why, [Some("same"), Some("same"), Some("exists"), Some("nested"), None]);
        // called fine as it is: it stays, but a folder it lies in must not take it along
        let fine: HashSet<String> = [books[0], books[4]].map(str::to_string).into();
        let moves = propose(&books.map(entry), &fine, &root, &|_| root.clone());
        let why: Vec<Option<&str>> = moves.iter().map(|m| m.conflict.as_ref().map(|c| c.0)).collect();
        assert_eq!(why, [None, Some("exists"), Some("nested")]);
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
