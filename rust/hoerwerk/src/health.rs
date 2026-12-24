//! The library check: every book of the library is looked at once (locally – no request leaves the server) and
//! gets a condition score and a list of what could be better: chapter names that repeat the title or say nothing,
//! no chapters at all, no year, no cover, no narrator, no Audible match, not one M4B yet. The result is kept (a
//! book is looked at again only when its files changed), shown in the library, sortable by condition, and every
//! finding leads to the dialog that fixes it. Nothing is changed by the check itself.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};

use crate::app::App;
use crate::db::Db;
use crate::encoder::{self, Chapter};
use crate::library::{chapter_files, own_audio};
use crate::media;
use crate::pipeline::Pipeline;
use crate::text::{self, t};

const KEY: &str = "library_check";
/// bump when the rules change – also the ones for chapter names in `chapters.rs`: every book is looked at again
const VERSION: i64 = 8;
/// A book longer than this without chapters is hard to navigate.
const LONG_BOOK: f64 = 1800.0;

/// (code, points lost) – the score is 100 minus these.
const WEIGHTS: [(&str, i64); 12] = [
    ("asin_shared", 20),
    ("copies", 30),
    ("leftovers", 5),
    ("chapters", 35),
    ("runtime_off", 25),
    ("chapters_part", 12),
    ("no_chapters", 15),
    ("no_cover", 15),
    ("no_year", 10),
    ("not_m4b", 10),
    ("no_asin", 8),
    ("no_narrator", 5),
];

/// The tidy-up tasks the library offers: a finding belongs to at most one. ("lowrated" is not a finding: it comes
/// from Audible's ratings.)
pub fn group_of(code: &str) -> Option<&'static str> {
    match code {
        // "no_chapters" has no tile: renaming cannot add chapters to a book that has none
        "chapters" | "chapters_part" => Some("chapters"),
        "no_cover" | "no_year" | "no_narrator" => Some("details"),
        "no_asin" | "runtime_off" | "asin_shared" => Some("match"),
        "copies" | "leftovers" => Some("duplicates"),
        _ => None,
    }
}

/// Has the book a finding of this task?
pub fn in_group(issues: &[String], group: &str) -> bool {
    issues.iter().any(|i| group_of(i) == Some(group))
}

pub fn score_of(issues: &[String]) -> i64 {
    let lost: i64 = issues
        .iter()
        .filter_map(|i| WEIGHTS.iter().find(|(c, _)| c == i).map(|(_, w)| *w))
        .sum();
    (100 - lost).max(0)
}

/// What is wrong with one book. `chapters` are its M4B chapters (empty for other formats), `duration` its length
/// in seconds. Pure: the tests feed it directly.
pub fn judge(entry: &Value, book: &Value, chapters: &[Chapter], duration: f64, name: &str) -> Vec<String> {
    let s = |v: &Value, k: &str| v[k].as_str().unwrap_or("").to_string();
    let mut out: Vec<&str> = Vec::new();
    let m4b = s(entry, "format") == "m4b";
    if !m4b {
        out.push("not_m4b");
    }
    if entry["cover"] != true {
        out.push("no_cover");
    }
    if entry["asin"].is_null() || s(entry, "asin").is_empty() {
        out.push("no_asin");
    }
    if m4b {
        if s(book, "release_date").is_empty() {
            out.push("no_year");
        }
        if entry["narrators"].as_array().is_none_or(Vec::is_empty) {
            out.push("no_narrator");
        }
        if chapters.len() < 2 {
            if duration > LONG_BOOK {
                out.push("no_chapters");
            }
        } else {
            let titles: Vec<&str> = chapters.iter().map(|c| c.title.as_str()).collect();
            let lang = Pipeline::chapter_lang(entry, name);
            let faults = crate::chapters::faults(&titles, &Pipeline::known_names(entry), &lang);
            if faults * 2 >= titles.len() {
                out.push("chapters");
            } else if faults > 0 {
                out.push("chapters_part");
            }
        }
    }
    out.into_iter().map(str::to_string).collect()
}

/// The findings a person (or the tool, when it is sure there is nothing to do) can settle for a book: what is
/// settled is not shown, not offered for tidying up and not touched by the automatic matching.
pub const SETTLEABLE: [&str; 6] = [
    "no_asin",
    "runtime_off",
    "asin_shared",
    "no_cover",
    "no_year",
    "no_narrator",
];
/// Settled by "fine as it is" on the chapters only: nothing else (an own cover, a decision about the match) says anything
/// about the names of the chapters.
pub const SETTLEABLE_CHAPTERS: [&str; 2] = ["chapters", "chapters_part"];
/// A person chose the edition (in the dialog, or a proposal taken over): what it does not have is no open question.
pub const SETTLED_BY_CHOICE: [&str; 4] = ["no_asin", "runtime_off", "no_year", "no_narrator"];
const SETTLED_KEY: &str = "library_settled";
/// What the tool settled by itself (nothing sure to add) is looked at again after this long – new releases appear;
/// what an admin or an uploaded cover settled stays.
const AUTO_SETTLED_FOR: f64 = 14.0 * 86400.0;

impl Settled {
    fn to_json(&self) -> Value {
        json!({"c": self.codes, "w": self.why, "t": self.at, "k": self.chapters, "p": self.folder})
    }

    fn from_json(v: &Value) -> Self {
        Settled {
            chapters: v["k"] == true,
            folder: v["p"] == true,
            codes: v["c"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|x| x.as_str().map(str::to_string))
                .collect(),
            why: v["w"].as_str().unwrap_or("admin").to_string(),
            at: v["t"].as_f64().unwrap_or(0.0),
        }
    }
}

/// A decision about a book: which findings are settled, by whom ("admin", "cover", "auto") and when.
#[derive(Clone)]
struct Settled {
    /// an admin said "fine as it is" about the names of the chapters – a decision of its own: neither an own cover nor
    /// one about the match touches it, and older decisions know nothing of it
    chapters: bool,
    /// the same about where the book's folder is and what it is called
    folder: bool,
    codes: Vec<String>,
    why: String,
    at: f64,
}

#[derive(Clone)]
struct Item {
    mtime: f64,
    /// how many audio files the book had: one more or less does not always change its date
    count: u64,
    score: i64,
    issues: Vec<String>,
    asin: String,
    /// length of the M4B in seconds (0 = unknown)
    duration: f64,
    /// identified as an edition outside Audible (a CD): "no Audible link" is no finding for it
    other: bool,
    /// the files the folder findings are about: copies ("copy|original") and leftovers
    files: Vec<String>,
}

/// Audible lists another length than the file has: more than 8 % and 5 minutes apart – most likely another
/// recording or an abridged/unabridged mix-up. Audible's own figures are rounded, so small gaps are normal.
pub fn runtime_off(duration_s: f64, audible_min: i64) -> bool {
    let rt = audible_min as f64 * 60.0;
    duration_s > 0.0 && rt > 0.0 && (duration_s - rt).abs() > (rt * 0.08).max(300.0)
}

impl Item {
    /// The book is not what was looked at any more: another date, more or fewer audio files, or a file the findings
    /// name is gone (a leftover is no audio file, it changes neither).
    fn outdated(&self, entry: &Value, folder: &Path) -> bool {
        (self.mtime - entry["mtime"].as_f64().unwrap_or(0.0)).abs() > 0.001
            || self.count != entry["files"].as_u64().unwrap_or(0)
            || self.files.iter().any(|f| {
                let name = f.split_once('|').map_or(f.as_str(), |(copy, _)| copy);
                // gone – not merely unreadable for a moment (a share that hiccups must not cost the findings)
                std::fs::symlink_metadata(folder.join(name)).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
            })
    }

    /// Score and findings including the online one: the length compared with Audible's (known once the Audible
    /// data of the book was fetched).
    fn effective(&self, runtimes: &HashMap<String, i64>, settled: &[String]) -> (i64, Vec<String>) {
        let mut issues = self.issues.clone();
        if self.other {
            issues.retain(|i| i != "no_asin");
        }
        if runtimes.get(&self.asin).is_some_and(|m| runtime_off(self.duration, *m)) {
            issues.push("runtime_off".to_string());
        }
        issues.retain(|i| !settled.contains(i));
        (score_of(&issues), issues)
    }
}

/// Book -> the other books (their paths) linked to the same ASIN under other titles.
pub type Clashes = HashMap<String, Vec<String>>;

pub struct Health {
    items: Mutex<HashMap<String, Item>>,
    settled: Mutex<HashMap<String, Settled>>,
    running: AtomicBool,
    stop: AtomicBool,
    /// asked for while a check was running: what came or changed since it began is looked at right after it
    again: AtomicBool,
    progress: Mutex<(usize, usize)>,
}

impl Health {
    pub fn new(db: &Db) -> Self {
        let mut items = HashMap::new();
        if let Some(d) = db.get(KEY)
            && d["v"] == VERSION
            && let Some(map) = d["items"].as_object()
        {
            for (path, v) in map {
                items.insert(
                    path.clone(),
                    Item {
                        mtime: v["m"].as_f64().unwrap_or(0.0),
                        count: v["n"].as_u64().unwrap_or(0),
                        score: v["s"].as_i64().unwrap_or(0),
                        asin: v["a"].as_str().unwrap_or("").to_string(),
                        duration: v["d"].as_f64().unwrap_or(0.0),
                        other: v["o"].as_bool().unwrap_or(false),
                        files: v["f"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .filter_map(|x| x.as_str().map(str::to_string))
                            .collect(),
                        issues: v["i"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .filter_map(|x| x.as_str().map(str::to_string))
                            .collect(),
                    },
                );
            }
        }
        let mut settled = HashMap::new();
        if let Some(map) = db.get(SETTLED_KEY).as_ref().and_then(Value::as_object) {
            for (path, v) in map {
                settled.insert(path.clone(), Settled::from_json(v));
            }
        }
        Health {
            items: Mutex::new(items),
            settled: Mutex::new(settled),
            running: AtomicBool::new(false),
            stop: AtomicBool::new(false),
            again: AtomicBool::new(false),
            progress: Mutex::new((0, 0)),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, Item>> {
        self.items.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn lock_settled(&self) -> std::sync::MutexGuard<'_, HashMap<String, Settled>> {
        self.settled.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// The findings that are settled for a book: they are not shown.
    fn settled_codes(&self, rel: &str) -> Vec<String> {
        self.lock_settled().get(rel).map_or_else(Vec::new, |s| {
            let mut codes = s.codes.clone();
            if s.chapters {
                codes.extend(SETTLEABLE_CHAPTERS.iter().map(|c| c.to_string()));
            }
            codes
        })
    }

    /// The settled findings the tool need not look at now: what it settled by itself is due again after a while. The
    /// finding stays hidden meanwhile – else the book would be back on the tidy-up tiles every two weeks.
    fn settled_for_now(&self, rel: &str) -> Vec<String> {
        match self.lock_settled().get(rel) {
            Some(s) if s.why != "auto" || text::now() - s.at < AUTO_SETTLED_FOR => s.codes.clone(),
            _ => Vec::new(),
        }
    }

    /// The books a person decided about.
    pub fn settled_by_hand(&self) -> std::collections::HashSet<String> {
        self.lock_settled()
            .iter()
            .filter(|(_, s)| s.why != "auto" && !s.codes.is_empty())
            .map(|(p, _)| p.clone())
            .collect()
    }

    /// The books whose chapters a person called fine as they are.
    pub fn chapters_settled(&self) -> std::collections::HashSet<String> {
        self.lock_settled()
            .iter()
            .filter(|(_, s)| s.chapters)
            .map(|(p, _)| p.clone())
            .collect()
    }

    /// The books whose folder a person called fine as it is.
    pub fn folders_settled(&self) -> std::collections::HashSet<String> {
        self.lock_settled()
            .iter()
            .filter(|(_, s)| s.folder)
            .map(|(p, _)| p.clone())
            .collect()
    }

    /// "Fine as it is" about the names of a book's chapters.
    pub fn settle_chapters(&self, db: &Db, rel: &str) {
        self.settle_one(db, rel, |s| s.chapters = true);
    }

    /// "Fine as it is" about a book's folder.
    pub fn settle_folder(&self, db: &Db, rel: &str) {
        self.settle_one(db, rel, |s| s.folder = true);
    }

    fn settle_one(&self, db: &Db, rel: &str, set: impl Fn(&mut Settled)) {
        set(self.lock_settled().entry(rel.to_string()).or_insert_with(|| Settled {
            chapters: false,
            folder: false,
            codes: Vec::new(),
            why: "auto".into(),
            at: text::now(),
        }));
        self.save_settled(db);
    }

    /// Settle findings of a book. `why`: "admin" (said so), "cover" (uploaded an own cover: the book is the
    /// admin's own work) or "auto" (the tool looked and has nothing sure to add). A decision by hand is never
    /// replaced by an automatic one, only widened.
    pub fn settle(&self, db: &Db, rel: &str, codes: &[&str], why: &str) {
        {
            let mut all = self.lock_settled();
            let entry = all.entry(rel.to_string()).or_insert_with(|| Settled {
                chapters: false,
                folder: false,
                codes: Vec::new(),
                why: why.to_string(),
                at: text::now(),
            });
            for c in codes {
                if !entry.codes.iter().any(|x| x == c) {
                    entry.codes.push((*c).to_string());
                }
            }
            if why != "auto" || entry.why == "auto" {
                entry.why = if why == "auto" {
                    entry.why.clone()
                } else {
                    why.to_string()
                };
            }
            entry.at = text::now();
        }
        self.save_settled(db);
    }

    /// The book is to be looked at again like any other (an admin took the decision back).
    pub fn unsettle(&self, db: &Db, rel: &str) {
        self.lock_settled().remove(rel);
        self.save_settled(db);
    }

    fn save_settled(&self, db: &Db) {
        let map: serde_json::Map<String, Value> = self
            .lock_settled()
            .iter()
            .map(|(p, s)| (p.clone(), s.to_json()))
            .collect();
        let _ = db.put(SETTLED_KEY, &Value::Object(map));
    }

    /// Books whose Audible length contradicts the file and that nobody settled: the file is probably another work
    /// than the linked edition.
    pub fn mismatched(&self, runtimes: &HashMap<String, i64>) -> Vec<String> {
        let mut out: Vec<String> = self
            .lock()
            .iter()
            .filter(|(p, i)| {
                i.effective(runtimes, &self.settled_codes(p))
                    .1
                    .iter()
                    .any(|c| c == "runtime_off")
            })
            .map(|(p, _)| p.clone())
            .collect();
        out.sort();
        out
    }

    /// path -> (score, findings) of the books looked at so far; `runtimes` (asin -> Audible's minutes) adds the
    /// online finding where Audible's data is known.
    pub fn snapshot(&self, runtimes: &HashMap<String, i64>, shared: &Clashes) -> HashMap<String, (i64, Vec<String>)> {
        self.lock()
            .iter()
            .map(|(p, i)| (p.clone(), self.found(p, i, runtimes, shared)))
            .collect()
    }

    /// Why a book is on the tidy-up lists: its open findings and, where the length is the reason, both lengths
    /// in minutes ({"findings": [...], "runtime": {"file": 312, "audible": 700} or null}).
    /// What can go out of the books' folders without losing anything: the second copy of a recording and the
    /// leftovers of tools – as paths relative to the library ("folder/file"), the ones an admin did not settle.
    pub fn cleanup(&self, runtimes: &HashMap<String, i64>) -> Vec<String> {
        let items = self.lock();
        let mut out: Vec<String> = Vec::new();
        for (rel, i) in items.iter() {
            let (_, found) = i.effective(runtimes, &self.settled_codes(rel));
            let (copies, left) = (
                found.iter().any(|f| f == "copies"),
                found.iter().any(|f| f == "leftovers"),
            );
            for f in &i.files {
                let name = match f.split_once('|') {
                    Some((copy, _)) if copies => copy,
                    None if left => f.as_str(),
                    _ => continue,
                };
                out.push(format!("{rel}/{name}"));
            }
        }
        out.sort();
        out
    }

    /// The findings of one book, also the one only the whole library shows: its ASIN is on another title too.
    fn found(&self, rel: &str, item: &Item, runtimes: &HashMap<String, i64>, shared: &Clashes) -> (i64, Vec<String>) {
        let settled = self.settled_codes(rel);
        let (score, mut issues) = item.effective(runtimes, &settled);
        if shared.contains_key(rel) && !settled.iter().any(|c| c == "asin_shared") {
            issues.push("asin_shared".to_string());
            return (score_of(&issues), issues);
        }
        (score, issues)
    }

    pub fn why(&self, rel: &str, runtimes: &HashMap<String, i64>, shared: &Clashes) -> Value {
        let items = self.lock();
        let Some(i) = items.get(rel) else {
            return json!({"findings": [], "runtime": null});
        };
        let (_, findings) = self.found(rel, i, runtimes, shared);
        let runtime = if findings.iter().any(|f| f == "runtime_off") {
            json!({"file": (i.duration / 60.0).round() as i64, "audible": runtimes.get(&i.asin).copied().unwrap_or(0)})
        } else {
            Value::Null
        };
        // copies: [copy, the file it copies]; leftovers: names – both relative to the book's folder
        let copies: Vec<Value> = i
            .files
            .iter()
            .filter_map(|f| f.split_once('|'))
            .filter(|_| findings.iter().any(|f| f == "copies"))
            .map(|(c, o)| json!([c, o]))
            .collect();
        let leftovers: Vec<&String> = i
            .files
            .iter()
            .filter(|f| !f.contains('|') && findings.iter().any(|x| x == "leftovers"))
            .collect();
        // the other books under this one's ASIN
        let clash = shared.get(rel).filter(|_| findings.iter().any(|f| f == "asin_shared"));
        json!({"findings": findings, "runtime": runtime, "copies": copies, "leftovers": leftovers, "clash": clash})
    }

    /// Of the books that share an ASIN (`LibraryIndex::asin_clashes`), the ones to report: a book whose length is the
    /// shop's, while every other one's is not, is the edition the ASIN stands for. In doubt all of them.
    pub fn clashes(&self, runtimes: &HashMap<String, i64>, mut pairs: Clashes) -> Clashes {
        let items = self.lock();
        let off = |rel: &str| {
            items
                .get(rel)
                .and_then(|i| runtimes.get(&i.asin).map(|m| runtime_off(i.duration, *m)))
        };
        let fits: Vec<String> = pairs
            .iter()
            .filter(|(rel, others)| off(rel) == Some(false) && others.iter().all(|o| off(o) == Some(true)))
            .map(|(rel, _)| rel.clone())
            .collect();
        for rel in fits {
            pairs.remove(&rel); // the others still name it
        }
        pairs
    }

    pub fn is_empty(&self) -> bool {
        self.lock().is_empty()
    }

    /// Look at one book again now (after its chapters were renamed) so the library shows the new condition.
    pub fn recheck(&self, app: &App, rel: &str) {
        if let Some(entry) = app.library.entry(rel) {
            let mut item = check_entry(app, &entry);
            let mut items = self.lock();
            item.other = items.get(rel).is_some_and(|old| old.other);
            items.insert(rel.to_string(), item);
            drop(items);
            self.save(&app.db);
        }
    }

    /// The book was identified as an edition outside Audible (a CD): "no Audible link" is no finding for it any more.
    pub fn mark_other(&self, app: &App, rel: &str) {
        if let Some(item) = self.lock().get_mut(rel) {
            item.other = true;
        }
        self.save(&app.db);
    }

    /// The books whose last look found something the library can try to settle by itself: no Audible link, no cover,
    /// no year, no narrator (not the ones identified as an edition outside Audible).
    pub fn needing_help(&self) -> Vec<String> {
        let mut out: Vec<String> = self
            .lock()
            .iter()
            .filter(|(p, i)| {
                let settled = self.settled_for_now(p);
                i.issues
                    .iter()
                    .filter(|c| !settled.contains(c))
                    .any(|c| match c.as_str() {
                        "no_asin" => !i.other,
                        "no_cover" | "no_year" | "no_narrator" => true,
                        _ => false,
                    })
            })
            .map(|(p, _)| p.clone())
            .collect();
        out.sort();
        out
    }

    fn save(&self, db: &Db) {
        let items: serde_json::Map<String, Value> = self
            .lock()
            .iter()
            .map(|(p, i)| {
                (
                    p.clone(),
                    json!({"m": i.mtime, "n": i.count, "s": i.score, "i": i.issues, "a": i.asin, "d": i.duration, "o": i.other, "f": i.files}),
                )
            })
            .collect();
        let _ = db.put(KEY, &json!({"v": VERSION, "items": items}));
    }

    /// A book of the library was filed anew, from `old` to `new`: what a person decided about it holds there, too –
    /// except about the folder, which was the old one. What is decided about `new` already stays. What the tool
    /// settled by itself was about the old match and is looked at again.
    pub fn carry_over(&self, db: &Db, old: &str, new: &str) {
        if old != new {
            let decided = self.take_settled(db, old);
            self.give_settled(db, new, &decided, true);
        }
    }

    /// What was decided about the book at `rel`, taken away from there – the book leaves the library for a correction.
    pub fn take_settled(&self, db: &Db, rel: &str) -> Value {
        let Some(was) = self.lock_settled().remove(rel) else {
            return Value::Null;
        };
        self.save_settled(db);
        was.to_json()
    }

    /// … and given to the book at `rel`, on top of what is decided there. `moved`: it is another place than before.
    pub fn give_settled(&self, db: &Db, rel: &str, decided: &Value, moved: bool) {
        if decided.is_null() {
            return;
        }
        let mut from = Settled::from_json(decided);
        if moved {
            from.folder = false;
            if from.why == "auto" && !from.chapters {
                return; // the tool's own "nothing to add" is left behind
            }
        }
        {
            let mut all = self.lock_settled();
            if let Some(to) = all.get_mut(rel) {
                for c in from.codes {
                    if !to.codes.contains(&c) {
                        to.codes.push(c);
                    }
                }
                to.chapters |= from.chapters;
                to.folder |= from.folder;
                if to.why == "auto" {
                    to.why = from.why;
                }
            } else {
                all.insert(rel.to_string(), from);
            }
        }
        self.save_settled(db);
    }

    /// Hörwerk took this book out of the library (deleted, or replaced by another one): what was found and decided
    /// about it must not pass to whatever is filed at its path later. (Never for a book a scan merely did not see:
    /// the share may be away.) Books below it that are still there keep theirs.
    pub fn forget(&self, app: &App, rel: &str) {
        let below = format!("{rel}/");
        let gone = |k: &str| k == rel || (k.starts_with(&below) && !app.cfg.library.join(k).exists());
        self.lock().retain(|k, _| !gone(k));
        self.lock_settled().retain(|k, _| !gone(k));
        self.save_settled(&app.db);
        self.save(&app.db);
    }

    /// A book folder moved (the task "folders"): its findings and what was decided about it go along.
    pub fn relocate(&self, app: &App, old: &str, new: &str) {
        {
            let mut items = self.lock();
            if let Some(i) = items.remove(old) {
                items.insert(new.to_string(), i);
            }
        }
        {
            let mut all = self.lock_settled();
            if let Some(x) = all.remove(old) {
                all.insert(new.to_string(), x);
            }
        }
        self.save_settled(&app.db);
        self.recheck(app, new);
        self.save(&app.db);
    }

    /// Progress and how many books each tidy-up task has: chapters, details, match (from the check) and
    /// lowrated (from Audible's ratings).
    pub fn status(&self, app: &App) -> Value {
        let folders = crate::folders::count(app);
        let shared = self.clashes(&app.ratings.runtimes(), app.library.asin_clashes());
        let items = self.lock();
        let entries = app.library.entries();
        let known: std::collections::HashSet<String> = entries
            .iter()
            .filter_map(|e| e["path"].as_str().map(str::to_string))
            .collect();
        let runtimes = app.ratings.runtimes();
        let mut counts: HashMap<&str, usize> = HashMap::new();
        let mut in_folder: std::collections::HashSet<String> = std::collections::HashSet::new();
        let mut n = 0;
        for (p, i) in items.iter().filter(|(p, _)| known.contains(*p)) {
            let (_, issues) = self.found(p, i, &runtimes, &shared);
            n += 1;
            for g in ["chapters", "details", "match"] {
                if in_group(&issues, g) {
                    *counts.entry(g).or_default() += 1;
                }
            }
            if in_group(&issues, "duplicates") {
                in_folder.insert(p.clone());
            }
        }
        // twice in the library, or twice (or with leftovers) inside one folder
        let dups = app
            .library
            .duplicates()
            .into_keys()
            .chain(in_folder)
            .collect::<std::collections::HashSet<_>>()
            .len();
        let rated = app.ratings.snapshot();
        let low = entries
            .iter()
            .filter(|e| {
                e["asin"]
                    .as_str()
                    .and_then(|a| rated.get(a))
                    .is_some_and(|(r, v)| crate::ratings::is_low(*r, *v))
            })
            .count();
        let (done, total) = *self.progress.lock().unwrap_or_else(|p| p.into_inner());
        let tiles: Vec<Value> = ["chapters", "details", "match"]
            .iter()
            .map(|g| json!({"key": g, "count": counts.get(g).copied().unwrap_or(0)}))
            .chain([
                json!({"key": "lowrated", "count": low}),
                json!({"key": "duplicates", "count": dups}),
                json!({"key": "folders", "count": folders}),
            ])
            .collect();
        json!({"running": self.running.load(Ordering::SeqCst), "done": done, "total": total, "checked": n,
               "books": known.len(), "tiles": tiles, "autofix": app.autofix.status(),
               "chapters": app.renamer.status(), "enrich": app.enricher.status(), "folders": app.mover.status()})
    }

    /// The books that are there twice (in the library, or inside their own folder): the "Doppelt" tile.
    fn duplicate_paths(&self, app: &App) -> std::collections::HashSet<String> {
        let runtimes = app.ratings.runtimes();
        let known: std::collections::HashSet<String> = app
            .library
            .entries()
            .iter()
            .filter_map(|e| e["path"].as_str().map(str::to_string))
            .collect();
        let in_folder: Vec<String> = self
            .lock()
            .iter()
            .filter(|(p, i)| {
                known.contains(*p) && in_group(&i.effective(&runtimes, &self.settled_codes(p)).1, "duplicates")
            })
            .map(|(p, _)| p.clone())
            .collect();
        app.library.duplicates().into_keys().chain(in_folder).collect()
    }

    /// After a check: tell the admins (ntfy) when more books are there twice than they were last told about.
    fn tell_duplicates(&self, app: &App) {
        const TOLD: &str = "library_duplicates_told";
        let n = self.duplicate_paths(app).len();
        let told = app.db.get(TOLD).and_then(|v| v.as_u64()).unwrap_or(0) as usize;
        if n != told {
            let _ = app.db.put(TOLD, &json!(n));
        }
        if n > told {
            app.notifier.send(
                "library_duplicates",
                &t("Doppelte Hörbücher in der Bibliothek", &[]),
                &t(
                    "{n} Hörbücher liegen doppelt vor (als zweiter Ordner oder als zweite Datei im selben Ordner). Unter Bibliothek → Doppelt steht, welche Kopie weg kann.",
                    &[("n", &n.to_string())],
                ),
                None,
            );
        }
    }

    pub fn stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
    }

    /// Look at every book that has no result yet (or whose files changed), in the background: one at a time,
    /// with a pause in between, and never while the server is busy with new books. False: already running – it then
    /// looks once more when it is through.
    pub fn start(self: &Arc<Self>, app: &Arc<App>) -> bool {
        // (also right after "stop": the run that is still ending goes on)
        self.stop.store(false, Ordering::SeqCst);
        self.again.store(true, Ordering::SeqCst);
        if self.running.swap(true, Ordering::SeqCst) {
            return false;
        }
        let (me, app) = (self.clone(), app.clone());
        std::thread::Builder::new()
            .name("library-check".into())
            .spawn(move || {
                loop {
                    while me.again.swap(false, Ordering::SeqCst) && !me.stop.load(Ordering::SeqCst) {
                        me.run(&app);
                    }
                    me.running.store(false, Ordering::SeqCst);
                    // asked for in this very moment: go on, unless another run took it
                    let more = me.again.load(Ordering::SeqCst) && !me.stop.load(Ordering::SeqCst);
                    if !more || me.running.swap(true, Ordering::SeqCst) {
                        break;
                    }
                }
            })
            .map(|_| true)
            .unwrap_or_else(|_| {
                self.running.store(false, Ordering::SeqCst);
                false
            })
    }

    /// The first time (no results yet) the library is looked at without being asked: that is "a library was added".
    pub fn start_if_new(self: &Arc<Self>, app: &Arc<App>) {
        if self.is_empty() && !app.library.entries().is_empty() && self.start(app) {
            text::info(
                "Bibliothek",
                &t("Bibliothek wird auf Verbesserungen geprüft (im Hintergrund)", &[]),
            );
        }
    }

    fn run(&self, app: &Arc<App>) {
        let mut todo: Vec<Value> = app
            .library
            .entries()
            .into_iter()
            .filter(|e| {
                let p = e["path"].as_str().unwrap_or("");
                // (looked at without the lock: a share that hangs would hold up the library page)
                let known = self.lock().get(p).cloned();
                !p.is_empty() && known.is_none_or(|i| i.outdated(e, &app.cfg.library.join(p)))
            })
            .collect();
        todo.sort_by(|a, b| a["path"].as_str().cmp(&b["path"].as_str()));
        *self.progress.lock().unwrap_or_else(|p| p.into_inner()) = (0, todo.len());
        for (n, entry) in todo.iter().enumerate() {
            if self.stop.load(Ordering::SeqCst) || *app.shutdown.borrow() {
                break;
            }
            // new books and downloads go first
            while app.pipeline.busy() && !self.stop.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_secs(5));
            }
            let path = entry["path"].as_str().unwrap_or("").to_string();
            let item = check_entry(app, entry);
            self.lock().insert(path, item);
            *self.progress.lock().unwrap_or_else(|p| p.into_inner()) = (n + 1, todo.len());
            if (n + 1) % 50 == 0 {
                self.save(&app.db);
            }
            std::thread::sleep(Duration::from_millis(40));
        }
        self.save(&app.db);
        let (done, total) = *self.progress.lock().unwrap_or_else(|p| p.into_inner());
        // now it is known what is missing: the library tries to settle that by itself
        app.autofix.start(app);
        self.tell_duplicates(app);
        text::info(
            "Bibliothek",
            &t(
                "Bibliotheks-Check: {done} von {total} Büchern angesehen",
                &[("done", &done.to_string()), ("total", &total.to_string())],
            ),
        );
    }
}

fn check_entry(app: &App, entry: &Value) -> Item {
    let rel = entry["path"].as_str().unwrap_or("");
    let folder = app.cfg.library.join(rel);
    let copies = media::duplicates(&folder, &own_audio(&folder));
    // the same files renaming the chapters works on: one M4B, or the parts of the book – not a copy of one of them
    let parts: Vec<PathBuf> = if entry["format"] == "m4b" {
        chapter_files(&folder)
    } else {
        Vec::new()
    }
    .into_iter()
    .filter(|f| !copies.iter().any(|(copy, _)| copy == f))
    .map(|f| folder.join(f))
    .filter(|f| f.is_file())
    .collect();
    let lengths: Vec<f64> = parts
        .iter()
        .map(|f| media::probe_cached(f)["duration"].as_f64().unwrap_or(0.0))
        .collect();
    let duration: f64 = lengths.iter().sum();
    let (book, chapters) = match parts.first() {
        Some(file) => (media::read_book(file), encoder::file_chapters(file)),
        None => (json!({}), Vec::new()),
    };
    let name = folder
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut issues = judge(entry, &book, &chapters, lengths.first().copied().unwrap_or(0.0), &name);
    for (file, length) in parts.iter().zip(&lengths).skip(1) {
        for more in judge(entry, &book, &encoder::file_chapters(file), *length, &name) {
            if !issues.contains(&more) {
                issues.push(more);
            }
        }
    }
    if issues.iter().any(|i| i == "chapters") {
        issues.retain(|i| i != "chapters_part");
    }
    // inside the folder: the same recording twice, and what tools left behind
    let mut files: Vec<String> = Vec::new();
    if !copies.is_empty() {
        issues.push("copies".into());
        files.extend(copies.into_iter().map(|(c, o)| format!("{c}|{o}")));
    }
    let left = media::leftovers(&folder);
    if !left.is_empty() {
        issues.push("leftovers".into());
        files.extend(left);
    }
    Item {
        mtime: entry["mtime"].as_f64().unwrap_or(0.0),
        count: entry["files"].as_u64().unwrap_or(0),
        score: score_of(&issues),
        issues,
        asin: entry["asin"].as_str().unwrap_or("").to_string(),
        duration,
        other: false,
        files,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_check_asked_for_while_one_is_running_is_not_lost() {
        let dir = std::env::temp_dir().join(format!("hw-check-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let env = [("CONFIG_DIR", "config"), ("LIBRARY_DIR", "lib"), ("INBOX_DIR", "in")]
            .map(|(k, v)| (k.to_string(), dir.join(v).display().to_string()));
        let cfg = crate::config::Config::from_map(env.into_iter().collect()).unwrap();
        let db = Db::open(&cfg.config_dir.join("hoerwerk.db")).unwrap();
        let app = Arc::new(App::new(cfg, db));
        let add = |i: usize| {
            let title = format!("Buch {i:02}");
            app.library.add(
                &dir.join(format!("lib/Anna Autorin/{title}/{title}.m4b")),
                &json!({"title": title, "authors": ["Anna Autorin"]}),
            );
        };
        (0..20).for_each(add);
        assert!(app.health.start(&app));
        while app.health.progress.lock().unwrap().1 == 0 {
            std::thread::sleep(Duration::from_millis(5));
        }
        add(99); // came while the check was running
        assert!(!app.health.start(&app));
        for _ in 0..200 {
            if !app.health.running.load(Ordering::SeqCst) {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(app.health.lock().contains_key("Anna Autorin/Buch 99"));
        assert!(!app.health.running.load(Ordering::SeqCst));
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn ch(titles: &[&str]) -> Vec<Chapter> {
        titles
            .iter()
            .enumerate()
            .map(|(i, t)| Chapter {
                start: i as f64 * 600.0,
                title: t.to_string(),
            })
            .collect()
    }

    fn entry() -> Value {
        json!({"format": "m4b", "cover": true, "asin": "B004V7TW3Y", "title": "Der Federmann",
               "authors": ["Sebastian Fitzek"], "narrators": ["Simon Jäger"]})
    }

    #[test]
    fn a_clean_book_has_no_findings() {
        let book = json!({"release_date": "2016"});
        let c = ch(&["Prolog", "Der Anruf", "Mittwoch Vormittag", "Epilog"]);
        assert!(judge(&entry(), &book, &c, 9000.0, "Der Federmann").is_empty());
        assert_eq!(score_of(&[]), 100);
    }

    /// The check reports what is wrong with a name, not how the rules of today would write it: else every better rule
    /// puts books back on the list that were fine (35 of them after 1.4.0).
    #[test]
    fn another_way_to_write_a_chapter_is_no_finding() {
        crate::text::set_language("de");
        let book = json!({"release_date": "2016"});
        let look = |title: &str, names: &[&str]| {
            let e = json!({"format": "m4b", "cover": true, "asin": "B0", "title": title, "authors": ["Anna Autorin"], "narrators": ["N"]});
            judge(&e, &book, &ch(names), 9000.0, title)
        };
        for names in [
            &["1. Kapitel", "2. Kapitel", "3. Kapitel"][..],
            &["Kap. 6 Das Kabinett", "Kap. 7 Der Garten", "Kap. 8 Der Turm"],
            &["Kapitel :1 Der Anfang", "Kapitel 2: Die Mitte", "Kapitel 3: Das Ende"],
            &["Kapitel Dreissig Der Hof", "Kapitel Einunddreissig Der Wald"],
            &["Chapter 1", "Chapter 2", "Chapter 3"],
            &["Prolog", "Bible John", "3: Der Junge", "4: Bible John"],
            &["01 - Prolog", "02 - Der Hof", "03 - Epilog"],
            &["Ausblick", "Ausblick", "Der Hof", "Das Ende"],
            &[
                "Der Anfang",
                "Woche 4 Raus aus dem Angstkreislauf mit den Gedanken spielen, die Nerven beruhigen und ruhen",
            ],
        ] {
            assert!(
                look("Der Roman", names).is_empty(),
                "{names:?} → {:?}",
                look("Der Roman", names)
            );
        }
        // these say nothing or repeat the title
        for names in [
            &[
                "01 - Achtsam morden (2019)",
                "02 - Achtsam morden (2019)",
                "03 - Achtsam morden (2019)",
            ][..],
            &["Track 01", "Track 02", "Track 03"],
            &["001", "002", "003"],
            &[
                "Der Sammler 103545913",
                "Die Experten 103545924",
                "Der Journalist 103546031",
            ],
            &["Achtsam morden: Der Hof", "Achtsam morden: Das Labor"],
            &["x", "x", "x"],
        ] {
            assert_eq!(look("Achtsam morden", names), ["chapters"], "{names:?}");
        }
        let few = ["Prolog", "Der Hof", "Track 03", "Das Labor", "Der Turm", "Epilog"];
        assert_eq!(look("Achtsam morden", &few), ["chapters_part"]);
    }

    /// What the chapter rules make of 400 fixed lists, one entry per version of the check. The rules changed once
    /// without a new version: for a week the list showed the old result, then everything came at once.
    const RULES: &[(i64, &str)] = &[(8, "109c1be3fe8f65ca")];

    #[test]
    fn other_chapter_rules_need_a_new_version_of_the_check() {
        use sha2::{Digest, Sha256};
        crate::text::set_language("de");
        let (lists, known) = crate::chapters::rule_fixes::corpus();
        let mut sum = Sha256::new();
        for names in &lists {
            let c = crate::chapters::clean_titles(names, &known, "de");
            sum.update(format!("{:?}{}", c.names, crate::chapters::faults(names, &known, "de")));
        }
        let now = hex::encode(sum.finalize())[..16].to_string();
        assert_eq!(
            RULES.last(),
            Some(&(VERSION, now.as_str())),
            "the chapter rules give other results: raise VERSION and add the new pair to RULES (when only the lists of the \
             test changed, replace the last pair)"
        );
        assert!(RULES.windows(2).all(|w| w[0].0 < w[1].0));
    }

    /// Whatever Hörwerk made of a book's chapters is no finding – now or after the next change of the version.
    #[test]
    fn a_renamed_book_stays_off_the_list() {
        crate::text::set_language("de");
        let table: Value = serde_json::from_str(include_str!("../../../contract/golden/chapter_names.json")).unwrap();
        for case in table.as_array().unwrap() {
            let title = case["known"][0].as_str().unwrap_or("Ganz anders");
            let author = case["known"][1].as_str().unwrap_or("Anna Autorin");
            let e = json!({"format": "m4b", "cover": true, "asin": "B0", "title": title, "authors": [author], "narrators": ["N"],
                           "language": if case["lang"] == "en" { "english" } else { "german" }});
            let want: Vec<&str> = case["want"]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(Value::as_str)
                .collect();
            let found = judge(&e, &json!({"release_date": "2016"}), &ch(&want), 9000.0, title);
            assert!(found.is_empty(), "{}: {found:?}", case["why"]);
        }
    }

    #[test]
    fn chapters_that_repeat_the_title_are_the_worst_finding() {
        let book = json!({"release_date": "2016"});
        let titles: Vec<String> = (1..=12).map(|i| format!("Der Federmann{i:03}")).collect();
        let c = ch(&titles.iter().map(String::as_str).collect::<Vec<_>>());
        let issues = judge(&entry(), &book, &c, 9000.0, "Der Federmann");
        assert_eq!(issues, ["chapters"]);
        assert_eq!(score_of(&issues), 65);
        // a few cluttered names among good ones are a smaller finding
        let c = ch(&[
            "Prolog",
            "Der Anruf",
            "Mittwoch Vormittag",
            "Das Finale",
            "Der Federmann005",
            "Epilog",
        ]);
        assert!(
            judge(&entry(), &book, &c, 9000.0, "Der Federmann")
                .iter()
                .all(|i| i != "chapters")
        );
    }

    #[test]
    fn a_cd_identified_outside_audible_has_no_link_to_wait_for() {
        let mut item = Item {
            mtime: 0.0,
            count: 0,
            score: 92,
            issues: vec!["no_asin".into(), "no_cover".into()],
            asin: String::new(),
            duration: 3600.0,
            other: false,
            files: Vec::new(),
        };
        assert_eq!(item.effective(&HashMap::new(), &[]).1, ["no_asin", "no_cover"]);
        item.other = true; // found at the national library or Apple Music: not an Audible book
        assert_eq!(item.effective(&HashMap::new(), &[]).1, ["no_cover"]);
    }

    #[test]
    fn a_file_that_cannot_be_examined_is_not_a_changed_book() {
        let dir = std::env::temp_dir().join(format!("hw-outdated-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // the folder has turned into a link to itself: every look inside is an error, not "not found"
        let folder = dir.join("Buch");
        std::os::unix::fs::symlink("Buch", &folder).unwrap();
        let mut item = Item {
            mtime: 1.0,
            count: 1,
            score: 90,
            issues: Vec::new(),
            asin: String::new(),
            duration: 0.0,
            other: false,
            files: vec!["rest.txt".into()],
        };
        let entry = serde_json::json!({"mtime": 1.0, "files": 1});
        assert!(!item.outdated(&entry, &folder));
        item.files = vec!["weg.txt".into()];
        assert!(item.outdated(&entry, &dir));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn what_is_settled_is_not_a_finding_any_more() {
        let item = Item {
            mtime: 0.0,
            count: 0,
            score: 60,
            issues: vec!["no_asin".into(), "no_cover".into(), "no_year".into(), "chapters".into()],
            asin: String::new(),
            duration: 3600.0,
            other: false,
            files: Vec::new(),
        };
        // an own cover settles the match and the details – it says nothing about the chapters
        let settled: Vec<String> = SETTLEABLE.iter().map(|c| c.to_string()).collect();
        assert_eq!(item.effective(&HashMap::new(), &settled).1, ["chapters"]);
        // "fine as it is" on the chapters settles just them
        let chapters: Vec<String> = SETTLEABLE_CHAPTERS.iter().map(|c| c.to_string()).collect();
        assert_eq!(
            item.effective(&HashMap::new(), &chapters).1,
            ["no_asin", "no_cover", "no_year"]
        );
        // a length that contradicts Audible is settled as well
        let mut runtimes = HashMap::new();
        let with_asin = Item {
            asin: "B0X".into(),
            issues: vec![],
            ..item.clone()
        };
        runtimes.insert("B0X".to_string(), 600);
        assert_eq!(with_asin.effective(&runtimes, &[]).1, ["runtime_off"]);
        assert!(with_asin.effective(&runtimes, &settled).1.is_empty());
    }

    #[test]
    fn a_decision_by_hand_stays_and_one_by_the_tool_is_looked_at_again() {
        let db = Db::memory();
        let health = Health::new(&db);
        health.settle(&db, "A/Buch", &["no_asin"], "auto");
        assert_eq!(health.settled_codes("A/Buch"), ["no_asin"]);
        assert!(!health.settled_by_hand().contains("A/Buch"));
        let i = Item {
            mtime: 0.0,
            count: 0,
            score: 95,
            issues: vec!["no_narrator".into()],
            asin: String::new(),
            duration: 0.0,
            other: false,
            files: Vec::new(),
        };
        health.lock().insert("A/Buch".into(), i);
        health.settle(&db, "A/Buch", &["no_narrator"], "auto");
        assert!(health.needing_help().is_empty());
        // after two weeks the tool looks at its own decision again – the book does not come back as a finding for that
        health.lock_settled().get_mut("A/Buch").unwrap().at -= 15.0 * 86400.0;
        assert_eq!(health.needing_help(), ["A/Buch"]);
        assert!(
            health.snapshot(&HashMap::new(), &Default::default())["A/Buch"]
                .1
                .is_empty()
        );
        // an admin's stays, and the tool cannot take it over or shorten it
        health.settle(&db, "A/Buch", &["no_asin", "no_year"], "admin");
        health.settle(&db, "A/Buch", &["no_narrator"], "auto");
        health.lock_settled().get_mut("A/Buch").unwrap().at -= 400.0 * 86400.0;
        assert_eq!(health.settled_codes("A/Buch"), ["no_asin", "no_narrator", "no_year"]);
        assert!(health.needing_help().is_empty());
        assert!(health.settled_by_hand().contains("A/Buch"));
        // it survives a restart
        assert!(Health::new(&db).settled_by_hand().contains("A/Buch"));
        health.unsettle(&db, "A/Buch");
        assert!(health.settled_codes("A/Buch").is_empty());
    }

    #[test]
    fn another_length_than_audible_lists_is_found() {
        // 10 h file against 10 h 20 min at Audible: rounding, fine; 6 h against 10 h: another recording
        assert!(!runtime_off(36_000.0, 620));
        assert!(runtime_off(21_600.0, 600));
        // short books: five minutes of slack
        assert!(!runtime_off(4_000.0, 70));
        assert!(runtime_off(3_000.0, 70));
        // unknown on either side: no finding
        assert!(!runtime_off(0.0, 600) && !runtime_off(3_600.0, 0));
        let item = Item {
            mtime: 0.0,
            count: 0,
            score: 100,
            issues: vec![],
            asin: "B1".into(),
            duration: 21_600.0,
            other: false,
            files: Vec::new(),
        };
        let runtimes: HashMap<String, i64> = [("B1".to_string(), 600)].into();
        assert_eq!(item.effective(&runtimes, &[]), (75, vec!["runtime_off".to_string()]));
        assert_eq!(item.effective(&HashMap::new(), &[]), (100, vec![]));
    }

    #[test]
    fn missing_details_and_other_formats_are_found() {
        let e = json!({"format": "mp3", "cover": false, "asin": null, "narrators": []});
        let issues = judge(&e, &json!({}), &[], 0.0, "Alt");
        assert_eq!(issues, ["not_m4b", "no_cover", "no_asin"]);
        let issues = judge(
            &json!({"format": "m4b", "cover": true, "asin": "X", "narrators": []}),
            &json!({}),
            &[],
            7200.0,
            "Lang",
        );
        assert_eq!(issues, ["no_year", "no_narrator", "no_chapters"]);
        // a short book without chapters is fine
        assert!(
            !judge(&entry(), &json!({"release_date": "2020"}), &[], 600.0, "Kurz").contains(&"no_chapters".to_string())
        );
        assert!(score_of(&["no_cover".into(), "no_year".into(), "chapters".into()]) < 50);
    }

    #[test]
    fn a_book_without_chapters_is_not_offered_for_renaming() {
        // renaming needs two chapters to work on: "no_chapters" stays a finding but has no tidy-up tile
        assert_eq!(group_of("no_chapters"), None);
        assert!(!in_group(&["no_chapters".to_string()], "chapters"));
        assert_eq!(group_of("chapters"), Some("chapters"));
    }

    #[test]
    fn of_two_books_under_one_asin_the_one_of_the_shops_length_is_not_accused() {
        let health = Health::new(&Db::memory());
        for (rel, minutes) in [
            ("A/Richtig", 300.0),
            ("A/Falsch 2", 100.0),
            ("B/Eins", 60.0),
            ("B/Zwei", 61.0),
        ] {
            let item = Item {
                mtime: 0.0,
                count: 1,
                score: 100,
                issues: Vec::new(),
                asin: rel[..1].to_string(),
                duration: minutes * 60.0,
                other: false,
                files: Vec::new(),
            };
            health.lock().insert(rel.into(), item);
        }
        let pairs: Clashes = [
            ("A/Richtig", "A/Falsch 2"),
            ("A/Falsch 2", "A/Richtig"),
            ("B/Eins", "B/Zwei"),
            ("B/Zwei", "B/Eins"),
        ]
        .map(|(a, b)| (a.to_string(), vec![b.to_string()]))
        .into();
        let runtimes = HashMap::from([("A".to_string(), 300), ("B".to_string(), 60)]);
        let mut named: Vec<String> = health.clashes(&runtimes, pairs.clone()).into_keys().collect();
        named.sort();
        // both fit the length of B: in doubt both
        assert_eq!(named, ["A/Falsch 2", "B/Eins", "B/Zwei"]);
        assert_eq!(health.clashes(&HashMap::new(), pairs).len(), 4);
    }

    #[test]
    fn what_was_decided_goes_along_except_about_the_folder() {
        let db = Db::memory();
        let health = Health::new(&db);
        health.settle(&db, "A/Alt", &["no_asin"], "admin");
        health.settle_folder(&db, "A/Alt");
        health.settle_chapters(&db, "A/Alt");
        health.settle(&db, "A/Neu", &["no_year"], "auto");
        health.carry_over(&db, "A/Alt", "A/Neu");
        assert!(health.settled_codes("A/Alt").is_empty());
        assert!(health.settled_codes("A/Neu").contains(&"no_asin".to_string()));
        assert!(health.settled_codes("A/Neu").contains(&"no_year".to_string()));
        assert!(health.chapters_settled().contains("A/Neu") && health.settled_by_hand().contains("A/Neu"));
        assert!(!health.folders_settled().contains("A/Neu"));
        // the tool's own "nothing to add" was about the old match
        health.settle(&db, "B/Alt", &["no_asin"], "auto");
        health.carry_over(&db, "B/Alt", "B/Neu");
        assert!(health.settled_codes("B/Neu").is_empty());
    }
}
