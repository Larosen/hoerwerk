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
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};

use crate::app::App;
use crate::filing::{self, Shelf};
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
pub(crate) fn is_short_name(name: &str) -> bool {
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

/// Author and title swapped in the tags: one "author" holds the whole title and more – no place is guessed from that.
fn swapped(title: &str, authors: &[String]) -> bool {
    static DISC: std::sync::LazyLock<regex_lite::Regex> = std::sync::LazyLock::new(|| {
        regex_lite::Regex::new(r"(?i)[\s_–-]*[\(\[]?\b(?:cd|dis[ck])\s*\d+[\)\]]?\s*$").expect("valid regex")
    });
    let (title, words) = filing::folder_keys(&DISC.replace(title, ""));
    words.contains(' ')
        && authors.iter().any(|a| {
            let author = filing::folder_keys(a).0;
            author.len() > title.len() && author.contains(&title)
        })
}

/// Where a book should be instead: (folder relative to the library, why) – None when it is where it belongs,
/// "" as the folder: it is wrong, but the tags cannot say where it goes. `place` is where the folder template would
/// put it (asked only for folders that are wrong as a whole).
fn wanted(
    entry: &Value,
    root: &Path,
    place: &dyn Fn(&Value) -> PathBuf,
    shelf: &Shelf,
) -> Option<(String, Vec<&'static str>)> {
    let path = s(entry, "path");
    if path.is_empty() || path == "." {
        return None;
    }
    let parts: Vec<&str> = path.split('/').collect();
    let title = s(entry, "title");
    // an editor nobody else stands beside keeps no suffix, and a heap ("Div.") beside a real author is no person
    let mut authors = crate::audible::without_roles(&strs(&entry["authors"]));
    authors.retain(|a| !crate::library::is_catch_all(a));
    let last = parts[parts.len() - 1];
    // without a real author and title there is no better place to name
    let known = !title.is_empty() && !authors.is_empty() && !authors.iter().any(|a| is_short_name(a));
    let short = parts.iter().any(|p| is_short_name(p));
    let whole = not_author_title(&parts, &authors).or_else(|| short.then_some("shortname"));
    // (a title that is the short name itself says nothing either)
    if let Some(why) = whole.filter(|_| known && !(is_short_name(last) && title == last)) {
        if swapped(title, &authors) {
            return Some((String::new(), vec![why]));
        }
        let mut book = entry.clone();
        book["authors"] = json!(authors);
        let full = place(&book);
        // a short name of the book's own folder only: the folders above stay as they are arranged
        let target = if why == "shortname" && !parts[..parts.len() - 1].iter().any(|p| is_short_name(p)) {
            root.join(parts[..parts.len() - 1].join("/")).join(full.file_name()?)
        } else {
            full
        };
        let target = respelled(root, path, &target, shelf)?;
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
    let target = respelled(root, path, &root.join(fixed.join("/")), shelf)?;
    (target != path).then_some((target, reasons))
}

/// The target relative to the library, with the author or series folders that are there already under another
/// spelling (not the book's own folder `path`: it is no author's folder, however much its name says the same).
fn respelled(root: &Path, path: &str, target: &Path, shelf: &Shelf) -> Option<String> {
    let own = root.join(path);
    let parent = shelf.reuse(root, target.parent()?, &|folder| {
        let d = folder.file_name().unwrap_or_default().to_string_lossy();
        folder != own
            && right_folder_name(&d, &[], true).is_none()
            && !is_short_name(&d)
            && !crate::library::is_catch_all(&d)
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
fn in_the_way(root: &Path, from: &str, to: &str, all: &[String], shelf: &Shelf) -> Option<(&'static str, String)> {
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
    let near = shelf.spelled(parent, &name, &|p| !same_file(&source, p))?;
    Some(("exists", rel_of(root, &near)))
}

/// Every book folder that would move, with what stands in the way of each. `fine`: books whose folder a person called
/// fine as it is – they stay, and still stand in the way of others.
pub fn propose(entries: &[Value], fine: &HashSet<String>, root: &Path, place: &dyn Fn(&Value) -> PathBuf) -> Vec<Move> {
    if root.as_os_str().is_empty() {
        return Vec::new();
    }
    let all: Vec<String> = entries.iter().map(|e| s(e, "path").to_string()).collect();
    let shelf = Shelf::default();
    let mut out: Vec<Move> = entries
        .iter()
        .filter(|e| !fine.contains(s(e, "path")))
        .filter_map(|e| {
            let (target, reasons) = wanted(e, root, place, &shelf)?;
            let path = s(e, "path").to_string();
            let conflict = if target.is_empty() {
                Some(("swapped", String::new()))
            } else {
                in_the_way(root, &path, &target, &all, &shelf)
            };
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
    for (i, m) in out.iter().enumerate().filter(|(_, m)| !m.target.is_empty()) {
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

/// "Herbstfrühling (Walter Muster 4)": the title without series and number, which have their own places in the template.
fn series_once<'a>(title: &'a str, series: &str, nr: &str) -> &'a str {
    match title.rsplit_once(" (") {
        Some((head, tail))
            if !series.is_empty()
                && !nr.is_empty()
                && filing::folder_keys(tail).0 == filing::folder_keys(&format!("{series} {nr}")).0 =>
        {
            head
        }
        _ => title,
    }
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
    let title = series_once(&title, s(&book, "series"), s(&book, "series_position"));
    filing::destination(root, &book, template, "", Some(title)).0
}

/// Where the template puts a book is asked once per book: it reads the book's file, which takes its time on a share.
type Places = std::cell::RefCell<HashMap<String, PathBuf>>;

fn compute(app: &App) -> Vec<Move> {
    let places = Places::default();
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

/// What a plan is made of, as Hörwerk knows it: the library, the settings (the template) and what was called fine.
/// What other programs do on the share is not in it.
fn key_of(app: &App) -> u64 {
    use std::hash::{Hash, Hasher};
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
    h.finish()
}

/// The last plan, shared by the tile, the list and the preview. The lock is held while one is worked out: a second
/// caller waits for it instead of working it out again – so all of this belongs on the blocking pool.
#[derive(Default)]
pub struct Plans {
    last: Mutex<Option<(u64, Arc<Vec<Move>>)>>,
}

impl Plans {
    fn last(&self) -> std::sync::MutexGuard<'_, Option<(u64, Arc<Vec<Move>>)>> {
        self.last.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// For the tile and the list: worked out again only when something it is made of changed – and not while books
    /// are moving, when every one of them changes it (the page shows the progress then).
    pub fn get(&self, app: &App) -> Arc<Vec<Move>> {
        let moving = app.mover.running();
        let key = key_of(app);
        let mut last = self.last();
        if let Some((known, plan)) = last.as_ref()
            && (moving || *known == key)
        {
            return plan.clone();
        }
        let plan = Arc::new(compute(app));
        *last = Some((key, plan.clone()));
        plan
    }

    /// For the preview and before moving: a new look, as something may have changed on the share.
    pub fn fresh(&self, app: &App) -> Arc<Vec<Move>> {
        let key = key_of(app);
        let mut last = self.last();
        let plan = Arc::new(compute(app));
        *last = Some((key, plan.clone()));
        plan
    }
}

/// How many books the plan lists – for the tile, which asks every few seconds while something runs.
pub fn count(app: &App) -> usize {
    let plan = app.plans.get(app);
    // while moving, the plan is the one from before: what has moved since no longer counts
    let moved = if app.mover.running() { app.mover.changed() } else { 0 };
    plan.len().saturating_sub(moved)
}

fn why_not(code: &str, other: &str) -> String {
    match code {
        "exists" => t("Am Ziel liegt schon etwas: {path}", &[("path", other)]),
        "same" => t("Ein anderes Buch soll an dieselbe Stelle: {path}", &[("path", other)]),
        "nested" => t("Im Ordner liegt noch ein anderes Buch: {path}", &[("path", other)]),
        "inside" => t("Das Ziel liegt im Ordner selbst", &[]),
        "swapped" => t(
            "In den Angaben sind Autor und Titel vertauscht – erst neu zuordnen",
            &[],
        ),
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

/// Move one confirmed book, only if it still goes where the preview said: `plan` was made when the run began, so what
/// may have changed since is looked at again. `again`: a restart cut this book's move off. Blocking.
pub fn move_one(app: &Arc<App>, plan: &[Move], path: &str, target: &str, again: bool) -> Result<(), String> {
    let _guard = app.pipeline.file_guard();
    if app.renamer.running() || app.enricher.running() {
        return Err(t(
            "Gerade werden Bücher im Hintergrund geändert – bitte danach noch einmal",
            &[],
        ));
    }
    let root = &app.library.root;
    let (from, to) = (root.join(path), root.join(target));
    let gone = || t("Nicht mehr da oder schon verschoben", &[]);
    let there = std::fs::symlink_metadata(&from).is_ok();
    let found = plan.iter().find(|m| m.path == path);
    // the folder made it to the new place before the restart, what belongs to it did not yet
    if again && !there && !target.is_empty() && to.is_dir() {
        follow(app, path, target);
        return Ok(());
    }
    let Some(m) = found.filter(|_| there && !app.health.folders_settled().contains(path)) else {
        return Err(gone());
    };
    if m.target != target {
        return Err(t(
            "Der Vorschlag hat sich geändert – bitte die Vorschau neu öffnen",
            &[],
        ));
    }
    // "same" and "swapped" are about the plan, the rest about the disk as it is now
    let conflict = match &m.conflict {
        Some((code @ ("same" | "swapped"), other)) => Some((*code, other.clone())),
        _ => in_the_way(root, path, target, &app.library.paths(), &Shelf::default()),
    };
    if let Some((code, other)) = conflict {
        return Err(why_not(code, &other));
    }
    if app.pipeline.works_in(&from) {
        return Err(t("Wird gerade bearbeitet – erst abbrechen", &[]));
    }
    let parent = to.parent().unwrap_or(root).to_path_buf();
    std::fs::create_dir_all(&parent)
        .and_then(|()| move_folder(&from, &to))
        .map_err(|e| {
            crate::pipeline::remove_empty_parents(&parent, root);
            t("Verschieben fehlgeschlagen: {error}", &[("error", &e.to_string())])
        })?;
    follow(app, path, target);
    crate::pipeline::remove_empty_parents(from.parent().unwrap_or(root), root);
    crate::text::info(path, &t("Ordner verschoben nach {path}", &[("path", target)]));
    Ok(())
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

    /// Seen in a library: volume 15 of a series was to move into a new folder "…, Wolf - Regisseur" instead of to the
    /// other volumes, and a heap into another heap.
    #[test]
    fn a_director_is_no_author_and_a_heap_is_no_better_place() {
        let root = tmp("director");
        let book = |path: &str, authors: &[&str]| json!({"path": path, "title": "T", "authors": authors});
        let books = [
            book(
                "Anna Autorin, Uwe Umsetzer - Übersetzer, Rolf Regie - Regisseur/Reihe/15 - Band",
                &["Anna Autorin"],
            ),
            book("Anna Autorin, Rita Regie - Regisseurin/Allein", &["Anna Autorin"]),
            book("Div/Eine Box", &["div."]),
        ];
        for b in &books {
            std::fs::create_dir_all(root.join(s(b, "path"))).unwrap();
        }
        std::fs::create_dir_all(root.join("Anna Autorin/Reihe/14 - Band")).unwrap();
        let place = |e: &Value| filing::destination(&root, e, "", "", None).0;
        let got: Vec<(String, String)> = propose(&books, &HashSet::new(), &root, &place)
            .into_iter()
            .map(|m| (m.path, m.target))
            .collect();
        assert_eq!(
            got,
            [
                (s(&books[1], "path").to_string(), "Anna Autorin/Allein".to_string()),
                (
                    s(&books[0], "path").to_string(),
                    "Anna Autorin/Reihe/15 - Band".to_string()
                ),
            ]
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Seen in a library: "Div." as the first author of a play kept it in the heap "Div" for good.
    #[test]
    fn a_heap_among_the_authors_is_no_person() {
        let root = tmp("heap");
        let book = |path: &str, authors: &[&str]| json!({"path": path, "title": "Ein Stück", "authors": authors});
        let books = [
            book("Div/Eins", &["Div.", "Anna Autorin"]),
            book("Div/Zwei", &["Bert Beispiel", "Div."]),
            book("Div/Drei", &["div."]),
        ];
        for b in &books {
            std::fs::create_dir_all(root.join(s(b, "path"))).unwrap();
        }
        let place = |e: &Value| filing::destination(&root, e, "", "", None).0;
        let got: Vec<String> = propose(&books, &HashSet::new(), &root, &place)
            .into_iter()
            .map(|m| format!("{} -> {}", m.path, m.target))
            .collect();
        assert_eq!(
            got,
            [
                "Div/Eins -> Anna Autorin/Ein Stück",
                "Div/Zwei -> Bert Beispiel/Ein Stück"
            ]
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Seen in a library: author and title swapped in the tags – the book's own folder was taken for the author's
    /// and the proposal pointed into itself. Nothing is guessed; the preview asks to match the book again.
    #[test]
    fn swapped_tags_are_not_guessed_from_and_the_own_folder_is_no_authors() {
        let root = tmp("swapped");
        let book = |path: &str, title: &str, author: &str| json!({"path": path, "title": title, "authors": [author]});
        let books = [
            book(
                "Paul Autor - Der grüne Schlüssel",
                "Der grüne Schlüssel - CD 01",
                "Der grüne Schlüssel - Paul Autor",
            ),
            // the same words as the folder, but nothing swapped: still not into itself
            book("Tom Autor - Buch", "Etwas Anderes", "Buch - Tom Autor"),
            // one word only says nothing about a swap
            book("Anna Autorin - Anna", "Anna", "Anna Autorin"),
        ];
        for b in &books {
            std::fs::create_dir_all(root.join(s(b, "path"))).unwrap();
        }
        let place = |e: &Value| filing::destination(&root, e, "", "", None).0;
        let got: Vec<(String, String, Option<&str>)> = propose(&books, &HashSet::new(), &root, &place)
            .into_iter()
            .map(|m| (m.path, m.target, m.conflict.map(|c| c.0)))
            .collect();
        let want = |p: &str, to: &str, why| (p.to_string(), to.to_string(), why);
        assert_eq!(
            got,
            [
                want("Anna Autorin - Anna", "Anna Autorin/Anna", None),
                want("Paul Autor - Der grüne Schlüssel", "", Some("swapped")),
                want("Tom Autor - Buch", "Buch - Tom Autor/Etwas Anderes", None),
            ]
        );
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
            book("RITARE~1/Gut benannt", "Gut benannt", "Rita Regal"),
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
                ("RITARE~1/Gut benannt", "Rita Regal/Gut benannt", "shortname"),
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
    fn series_and_number_are_named_once() {
        let once = |title| series_once(title, "Walter Muster", "04");
        assert_eq!(once("Herbstfrühling (Walter Muster 4)"), "Herbstfrühling");
        assert_eq!(once("Herbstfrühling (Ungekürzt)"), "Herbstfrühling (Ungekürzt)");
        assert_eq!(
            once("Herbstfrühling (Walter Muster 5)"),
            "Herbstfrühling (Walter Muster 5)"
        );
        assert_eq!(series_once("Buch (Die Reihe)", "Die Reihe", ""), "Buch (Die Reihe)");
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
