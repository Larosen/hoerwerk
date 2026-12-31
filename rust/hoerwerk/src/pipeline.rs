//! Audiobook pipeline: watch the inbox, convert to M4B, tag from Audible, file into the library –
//! with a review queue for books that cannot be matched with confidence. A job runs in stages
//! (prepare → convert → finish), each one step in a queue of the job engine; see docs/JOBS.md.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::Duration;

use rand::Rng;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::app::App;
use crate::audible;
use crate::db::compact;
use crate::encoder::{self, Chapter, EncodeError, Runner};
use crate::filing;
use crate::media::{self, probe_cached};
use crate::notify::About;
use crate::packs;
use crate::quality;
use crate::releases;
use crate::rx;
use crate::tagger;
use crate::text::{self, now, t};
use crate::words::{natural_key, natural_path_cmp};

const GRAB_SETTLE: i64 = 15;
const TEMP_SUFFIXES: [&str; 10] = [
    ".part",
    ".!qb",
    ".crdownload",
    ".tmp",
    ".partial",
    ".download",
    ".filepart",
    ".aria2",
    ".!ut",
    ".opdownload",
];
pub const ACTIVE: [&str; 4] = ["queued", "matching", "converting", "tagging"];
const FINAL: [&str; 3] = ["done", "failed", "cancelled"];
const SUSPICIOUS_EXTS: [&str; 26] = [
    ".exe", ".com", ".bat", ".cmd", ".scr", ".pif", ".msi", ".dll", ".ps1", ".vbs", ".vbe", ".js", ".jse", ".wsf",
    ".hta", ".lnk", ".jar", ".apk", ".sh", ".py", ".app", ".dmg", ".iso", ".reg", ".docm", ".xlsm",
];
/// Finished jobs in the list itself; the older ones come page by page (`finished`).
const DONE_LISTED: usize = 25;

/// What the card of a job shows of its book – the rest comes with the job itself.
const LISTED_MATCH_KEYS: [&str; 9] = [
    "asin",
    "title",
    "authors",
    "narrators",
    "series",
    "series_position",
    "runtime_min",
    "cover_url",
    "source",
];

const CANDIDATE_KEYS: [&str; 23] = [
    "asin",
    "title",
    "subtitle",
    "authors",
    "narrators",
    "series",
    "series_position",
    "runtime_min",
    "release_date",
    "cover_url",
    "match",
    "region",
    "url",
    "format_type",
    "publisher",
    "language",
    "genres",
    "description",
    "source",
    "isbn",
    "mismatch",
    "request_id",
    "request_user",
];
const EDITABLE: [&str; 11] = [
    "title",
    "subtitle",
    "authors",
    "narrators",
    "series",
    "series_position",
    "release_date",
    "publisher",
    "genres",
    "description",
    "language",
];
/// A book set aside: (where it lies now, the folder it came from, what becomes of it – see `park`).
type Parked = Option<(PathBuf, PathBuf, String)>;
/// Beside `book.m4b` in the work folder: this is the only copy of a book taken out of the library (`cleanup_work`).
const ONLY_COPY: &str = "only-copy";
/// The hints a person set (by a button or a tick box): reading the files again keeps them.
const PERSON_HINTS: [&str; 4] = ["keep_cover", "discard", "own_title", "kept_other"];
const SIDECARS: [&str; 5] = [
    "desc.txt",
    "reader.txt",
    "cover.jpg",
    "cover.png",
    tagger::METADATA_FILE,
];

fn stage_queue(stage: &str) -> &'static str {
    if stage == "convert" { "encode" } else { "io" }
}

fn stage_status(stage: &str) -> &'static str {
    match stage {
        "prepare" => "matching",
        "convert" => "converting",
        _ => "tagging",
    }
}

pub fn candidate_id(book: &Value) -> String {
    for k in ["id", "asin"] {
        match &book[k] {
            Value::String(s) if !s.is_empty() => return s.clone(),
            Value::Number(n) => return n.to_string(),
            _ => {}
        }
    }
    String::new()
}

fn obj() -> Value {
    json!({})
}

fn default_stage() -> String {
    "prepare".into()
}

fn default_status() -> String {
    "queued".into()
}

/// A book taken back out of the library ("Korrigieren", "Falsche Fassung"): where it was and what belonged to it, so it
/// can go back there.
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct Taken {
    pub dest: String,
    /// the dates of the folder's files (`media::Times`)
    #[serde(default)]
    pub times: Value,
    #[serde(default)]
    pub added: Option<f64>,
    #[serde(default)]
    pub matched: Option<Value>,
    /// audio that lay beside it and stayed: no sign of another book when it comes back
    #[serde(default)]
    pub beside: Vec<String>,
    /// what was decided about it ("passt so"): its place may be another book's meanwhile
    #[serde(default)]
    pub settled: Value,
}

/// What is saved of a job (the same JSON as the Python version writes into the table "jobs").
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Job {
    #[serde(default)]
    pub id: String,
    pub source: String,
    #[serde(default)]
    pub rel: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub origin: String,
    #[serde(default = "default_status")]
    pub status: String,
    #[serde(default)]
    pub message: String,
    #[serde(default)]
    pub progress: f64,
    #[serde(default)]
    pub files: Vec<String>,
    #[serde(default)]
    pub duration: f64,
    #[serde(default = "obj")]
    pub hints: Value,
    #[serde(default)]
    pub candidates: Vec<Value>,
    #[serde(rename = "match", default)]
    pub matched: Option<Value>,
    #[serde(default)]
    pub region: Option<String>,
    #[serde(default)]
    pub m4b: Option<String>,
    #[serde(default)]
    pub cover: Option<String>,
    #[serde(default)]
    pub dest: Option<String>,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub log: Vec<String>,
    #[serde(default)]
    pub created: f64,
    #[serde(default)]
    pub updated: f64,
    #[serde(default = "obj")]
    pub converted_info: Value,
    #[serde(default)]
    pub duplicate: Option<Value>,
    #[serde(default)]
    pub dup_decision: Option<String>,
    #[serde(default)]
    pub chapter_names: Option<Vec<String>>,
    #[serde(default)]
    pub rename_files: bool,
    #[serde(default = "default_stage")]
    pub stage: String,
    #[serde(default)]
    pub pack: Option<Value>,
    /// converted in the background, one after the other: one CPU core, lowest priority
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub gentle: bool,
    /// taken back for a correction: never filed automatically, a person picks the right book
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub review_first: bool,
    /// a correction asked for in bulk ("Neu zuordnen" for several books, "Alle neu erkennen"): a sure match is
    /// taken without asking – and one that is the book already filed leaves the files alone
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub auto_sure: bool,
    /// a person chose the match or typed the data in (kept outside `hints`: those are made anew when the files are read)
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub by_hand: bool,
    /// series and volume of the library book being matched anew ({"series", "series_position"}): noted before anything
    /// reads or files it, offered at the choices so that they are not lost unseen
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub series_before: Option<Value>,
    #[serde(default)]
    pub filing: Option<Value>,
    /// while set, the job's M4B is the only copy of the book there is: whatever happens to the job, it goes back
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub taken: Option<Taken>,
    /// filed as soon as the library can be reached again (`recover_pending`)
    #[serde(skip)]
    pub held: bool,
    /// the files are far off the length of the book they clearly are (twice as long, a broken file, files
    /// missing): shown above the choices, and nothing is taken without a look
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alert: Option<String>,
}

/// Finished jobs, the one finished last on top.
fn by_finish(mut done: Vec<JobRef>) -> Vec<JobRef> {
    done.sort_by_cached_key(|slot| {
        let j = slot.lock();
        std::cmp::Reverse(((j.updated * 1000.0) as i64, j.id.clone()))
    });
    done
}

fn new_id() -> String {
    let mut b = [0u8; 5];
    rand::rng().fill_bytes(&mut b);
    hex::encode(b)
}

fn base_name(p: &str) -> String {
    Path::new(p)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn rel_to(path: &str, root: &Path) -> String {
    Path::new(path)
        .strip_prefix(root)
        .map(|r| r.display().to_string())
        .unwrap_or_else(|_| path.to_string())
}

impl Job {
    fn new(source: &str, rel: &str, origin: &str) -> Self {
        let base = base_name(source);
        // a folder keeps its dots ("J.K. Rowling - …"); only a file loses its extension
        let name = if Path::new(source).is_dir() {
            base.clone()
        } else {
            Path::new(&base)
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or(base.clone())
        };
        Job {
            id: new_id(),
            source: source.into(),
            rel: if rel.is_empty() { base } else { rel.into() },
            name,
            origin: origin.into(),
            status: "queued".into(),
            message: t("Wartet …", &[]),
            progress: 0.0,
            files: Vec::new(),
            duration: 0.0,
            hints: json!({}),
            candidates: Vec::new(),
            matched: None,
            region: None,
            m4b: None,
            cover: None,
            dest: None,
            error: None,
            log: Vec::new(),
            created: now(),
            updated: now(),
            converted_info: json!({}),
            duplicate: None,
            dup_decision: None,
            chapter_names: None,
            rename_files: false,
            stage: "prepare".into(),
            pack: None,
            gentle: false,
            review_first: false,
            auto_sure: false,
            by_hand: false,
            series_before: None,
            filing: None,
            taken: None,
            held: false,
            alert: None,
        }
    }

    pub fn say(&mut self, msg: &str, progress: Option<f64>, level: &str) {
        self.message = msg.to_string();
        let repeated = self.log.last().is_some_and(|l| l.ends_with(msg));
        if (progress.is_none_or(|p| p <= 0.0 || p >= 1.0) || level != "info") && !repeated {
            text::log(level, &self.name, msg);
        }
        if let Some(p) = progress {
            self.progress = p;
        }
        self.updated = now();
        if !repeated {
            let tm = text::local(now());
            self.log
                .push(format!("{:02}:{:02}:{:02} {msg}", tm.tm_hour, tm.tm_min, tm.tm_sec));
            let skip = self.log.len().saturating_sub(60);
            self.log.drain(..skip);
        }
    }

    pub fn info(&mut self, msg: &str) {
        self.say(msg, None, "info");
    }

    pub fn to_dict(&self, full: bool) -> Value {
        let mut d = serde_json::to_value(self).unwrap_or(json!({}));
        d["progress"] = json!(rounded(self.progress));
        if !full {
            if let Some(o) = d.as_object_mut() {
                o.remove("log");
            }
            d["candidates"] = self.candidates_shown();
        }
        d
    }

    /// The job as the list shows it. The hits and files stay with the job itself (`to_dict`): they were nine tenths
    /// of a list that is sent again with every change. Only a job that waits for a decision brings its hits along.
    fn listed(&self) -> Value {
        let mut d = json!({
            "id": self.id, "source": self.source, "rel": self.rel, "name": self.name, "origin": self.origin,
            "status": self.status, "stage": self.stage, "message": self.message,
            "progress": rounded(self.progress), "duration": self.duration, "hints": self.hints,
            "match": self.matched, "region": self.region, "cover": self.cover, "dest": self.dest,
            "error": self.error, "created": self.created, "updated": self.updated,
            "converted_info": self.converted_info, "duplicate": self.duplicate, "pack": self.pack,
            "file_count": self.files.len(), "candidate_count": self.candidates.len(),
        });
        if self.taken.is_some() {
            d["taken"] = json!(true); // the page offers to put it back, not to delete or ignore a download
        }
        if let Some(alert) = &self.alert {
            d["alert"] = json!(alert);
        }
        if self.status == "review" {
            if let Some(series) = &self.series_before {
                d["series_before"] = series.clone();
            }
            d["candidates"] = self.candidates_shown();
        } else if let Some(m) = d["match"].as_object_mut() {
            m.retain(|k, _| LISTED_MATCH_KEYS.contains(&k.as_str()));
        }
        d
    }

    fn candidates_shown(&self) -> Value {
        self.candidates
            .iter()
            .map(|c| {
                let mut m: Map<String, Value> = CANDIDATE_KEYS
                    .iter()
                    .map(|k| (k.to_string(), c.get(*k).cloned().unwrap_or(Value::Null)))
                    .collect();
                m.insert("id".into(), json!(candidate_id(c)));
                Value::Object(m)
            })
            .collect()
    }

    fn hint(&self, k: &str) -> String {
        match &self.hints[k] {
            Value::String(s) => s.clone(),
            Value::Null => String::new(),
            other => other.to_string(),
        }
    }
}

fn rounded(progress: f64) -> f64 {
    (progress * 10000.0).round_ties_even() / 10000.0
}

thread_local! {
    /// The jobs this thread holds locked right now (see `Slot::lock`).
    static LOCKED: std::cell::RefCell<Vec<usize>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// A locked job. Note that one within an expression lives until the end of the whole statement: `f(&slot.lock().id)`
/// calls `f` with the job locked.
pub struct Locked<'a> {
    job: MutexGuard<'a, Job>,
    at: usize,
}

impl std::ops::Deref for Locked<'_> {
    type Target = Job;
    fn deref(&self) -> &Job {
        &self.job
    }
}

impl std::ops::DerefMut for Locked<'_> {
    fn deref_mut(&mut self) -> &mut Job {
        &mut self.job
    }
}

impl Drop for Locked<'_> {
    fn drop(&mut self) {
        LOCKED.with_borrow_mut(|held| held.retain(|x| *x != self.at));
    }
}

/// The order of the locks: the files, the list of the jobs, a single job. Whoever waits for one of the first two with a
/// job locked can wait for ever – found by any test that comes by here (the released program does not ask: it can go well).
#[track_caller]
fn no_job_locked() {
    if LOCK_ORDER {
        assert!(LOCKED.with_borrow(Vec::is_empty), "waits with a job locked");
    }
}

/// On in debug builds and in the programs the CI tests with.
const LOCK_ORDER: bool = cfg!(any(debug_assertions, feature = "lock-order"));

/// A job and what belongs to it at runtime only.
pub struct Slot {
    job: Mutex<Job>,
    pub cancel: Arc<AtomicBool>,
    runner: Mutex<Option<Arc<Runner>>>,
    /// the job's name, readable while the job is locked (for the lock watchdog)
    label: String,
}

pub type JobRef = Arc<Slot>;

impl Slot {
    fn new(job: Job) -> JobRef {
        let label = job.name.clone();
        Arc::new(Slot {
            label,
            job: Mutex::new(job),
            cancel: Arc::new(AtomicBool::new(false)),
            runner: Mutex::new(None),
        })
    }

    /// Locked a second time by the same thread, the job would wait for itself, for ever – and soon every page with it.
    /// Then this panics instead: one step or one request fails and the log says where.
    #[track_caller]
    pub fn lock(&self) -> Locked<'_> {
        let at = std::ptr::from_ref(self) as usize;
        let twice = LOCKED.with_borrow(|held| held.contains(&at));
        assert!(!twice, "{}: job locked twice by one thread", self.label);
        let job = self.job.lock().unwrap_or_else(|p| p.into_inner());
        LOCKED.with_borrow_mut(|held| held.push(at));
        Locked { job, at }
    }

    fn id(&self) -> String {
        self.lock().id.clone()
    }

    fn say(&self, msg: &str) {
        self.lock().info(msg);
    }
}

/// What the last look at the inbox found.
pub enum ScanNote {
    None,
    /// at the start, until the library has been read
    WaitingForLibrary,
    NoInbox,
    Failed(String),
    Added(usize),
}

impl ScanNote {
    fn text(&self) -> String {
        match self {
            ScanNote::None => String::new(),
            ScanNote::WaitingForLibrary => t("Wartet, bis die Bibliothek eingelesen ist …", &[]),
            ScanNote::NoInbox => t("Eingangsordner nicht gefunden", &[]),
            ScanNote::Failed(e) => t("Fehler beim Durchsuchen: {error}", &[("error", e)]),
            ScanNote::Added(0) => t("Nichts Neues", &[]),
            ScanNote::Added(1) => t("1 neues Hörbuch", &[]),
            ScanNote::Added(n) => t("{n} neue Hörbücher", &[("n", &n.to_string())]),
        }
    }
}

#[derive(Debug)]
pub enum PipeError {
    Cancelled,
    Failed(String),
    NotFound,
    Refused(String),
}

impl From<EncodeError> for PipeError {
    fn from(e: EncodeError) -> Self {
        match e {
            EncodeError::Cancelled => PipeError::Cancelled,
            EncodeError::Failed(m) => PipeError::Failed(m),
        }
    }
}

impl From<std::io::Error> for PipeError {
    fn from(e: std::io::Error) -> Self {
        PipeError::Failed(e.to_string())
    }
}

impl From<String> for PipeError {
    fn from(e: String) -> Self {
        PipeError::Failed(e)
    }
}

impl std::fmt::Display for PipeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PipeError::Cancelled => write!(f, "{}", t("Abgebrochen", &[])),
            PipeError::Failed(m) | PipeError::Refused(m) => write!(f, "{m}"),
            PipeError::NotFound => write!(f, "{}", t("Hörbuch nicht gefunden", &[])),
        }
    }
}

type Res<T> = Result<T, PipeError>;

#[derive(Default)]
struct Watch {
    seen: HashMap<PathBuf, ((u64, u64, f64), f64)>,
    ready_at: HashMap<PathBuf, f64>,
    complete: HashSet<String>,
    force: bool,
}

/// Chapter names as they are and as they would become, with the reason for every change.
pub struct TidyPlan {
    pub current: Vec<Chapter>,
    pub wanted: Vec<Chapter>,
    pub reasons: Vec<Vec<&'static str>>,
}

impl TidyPlan {
    pub fn changed(&self) -> usize {
        self.current
            .iter()
            .zip(&self.wanted)
            .filter(|(a, b)| a.title != b.title)
            .count()
    }

    /// The reasons of one chapter in words ("" when it stays).
    pub fn why(&self, i: usize) -> String {
        self.reasons
            .get(i)
            .map(|r| {
                r.iter()
                    .map(|c| crate::chapters::reason_text(c))
                    .collect::<Vec<_>>()
                    .join("; ")
            })
            .unwrap_or_default()
    }

    /// One line for the log (what was done how often) and, with the debug level, a line per chapter.
    pub fn log(&self, book: &str) {
        let mut counts: Vec<(&'static str, usize)> = vec![];
        for (i, (a, b)) in self.current.iter().zip(&self.wanted).enumerate() {
            if a.title == b.title {
                continue;
            }
            for code in self.reasons.get(i).into_iter().flatten() {
                match counts.iter_mut().find(|(c, _)| c == code) {
                    Some(e) => e.1 += 1,
                    None => counts.push((code, 1)),
                }
            }
        }
        let what = counts
            .iter()
            .map(|(c, n)| format!("{n}× {}", crate::chapters::reason_text(c)))
            .collect::<Vec<_>>()
            .join(", ");
        crate::text::info(
            "Kapitel",
            &t(
                "{book}: {changed} von {total} Kapitelnamen geändert ({what}), {kept} blieben",
                &[
                    ("book", book),
                    ("changed", &self.changed().to_string()),
                    ("total", &self.current.len().to_string()),
                    ("what", &what),
                    ("kept", &(self.current.len() - self.changed()).to_string()),
                ],
            ),
        );
        if crate::text::debug_on() {
            for (i, (a, b)) in self.current.iter().zip(&self.wanted).enumerate() {
                crate::text::debug(
                    "Kapitel",
                    &format!(
                        "{book}: „{}“ → „{}“ ({})",
                        a.title,
                        b.title,
                        if a.title == b.title {
                            t("unverändert", &[])
                        } else {
                            self.why(i)
                        }
                    ),
                );
            }
        }
    }
}

pub struct Pipeline {
    jobs: Mutex<Vec<JobRef>>,
    stored: Mutex<HashMap<String, String>>,
    save_lock: Mutex<()>,
    file_lock: Mutex<()>,
    watch: Mutex<Watch>,
    wake: Condvar,
    pub last_scan: Mutex<Option<f64>>,
    /// what the last look at the inbox found – put into words when it is read, in the language of that moment
    scan_note: Mutex<ScanNote>,
    pub stopping: AtomicBool,
    /// library folders the gentle conversion has started already (not tried twice while the server runs)
    trickle_tried: Mutex<HashSet<String>>,
    pub inbox: PathBuf,
    pub library: PathBuf,
    pub work_dir: PathBuf,
    /// put away into the NAS's own recycle bin when the share has one (setting "bin_nas")
    pub nas_bin: AtomicBool,
}

fn real(p: &Path) -> PathBuf {
    std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf())
}

fn visible(name: &str) -> bool {
    !(name.starts_with('_') || crate::trash::system_folder(name))
}

/// A candidate not worth showing: under 20 % – or an album from a music shop that does not fit the files.
fn junk_candidate(c: &Value) -> bool {
    if !c["request_id"].is_null() {
        return false; // a requested book is always shown
    }
    let Some(score) = c["match"]["score"].as_f64() else {
        return false; // not scored: nothing is known against it
    };
    let mismatch = !c["mismatch"].is_null() && c["mismatch"] != false;
    score < 0.2 || (mismatch && matches!(s(c, "source"), "applemusic" | "musicbrainz"))
}

/// Take back what filing wrote into a folder before it failed. Never more than these names: anything else there is
/// somebody's.
fn remove_written(folder: &Path, filename: &str) {
    for name in SIDECARS.iter().copied().chain([filename]).filter(|n| !n.is_empty()) {
        let _ = std::fs::remove_file(folder.join(name));
    }
    filing::remove_partials(folder);
}

/// `remove_written` after a restart, when the folder may hold old files again (a recovery stopped half way): only the
/// M4B of the size that was being filed, and only sidecars whose old one is still set aside in `hidden`.
fn remove_unfinished(folder: &Path, hidden: &Path, filing: &Value) {
    let file = folder.join(s(filing, "file"));
    if std::fs::metadata(&file).is_ok_and(|m| m.is_file() && Some(m.len()) == filing["size"].as_u64()) {
        let _ = std::fs::remove_file(file);
    }
    for name in SIDECARS.iter().filter(|n| hidden.join(n).is_file()) {
        let _ = std::fs::remove_file(folder.join(name));
    }
    filing::remove_partials(folder);
}

/// Move everything in `from` into `to`, folder by folder; what is taken there stays in `from`.
fn merge_back(from: &Path, to: &Path) {
    for e in std::fs::read_dir(from).into_iter().flatten().flatten() {
        let dst = to.join(e.file_name());
        if !dst.exists() {
            let _ = std::fs::rename(e.path(), dst);
        } else if media::is_real_dir(&e.path()) && media::is_real_dir(&dst) {
            merge_back(&e.path(), &dst);
        }
    }
    let _ = std::fs::remove_dir(from);
}

fn several_books() -> String {
    t(
        "In diesem Ordner liegen mehrere Hörbücher – bitte jedes für sich wählen",
        &[],
    )
}

/// Two titles without a word in common: another book, not a spelling of the same one.
pub fn other_title(old: &str, new: &str) -> bool {
    let (a, b) = (crate::words::title_words(old), crate::words::title_words(new));
    !a.is_empty() && !b.is_empty() && !a.iter().any(|w| b.contains(w))
}

fn settle_secs(s: &Map<String, Value>) -> i64 {
    match s.get("ab_settle") {
        None | Some(Value::Null) => 120,
        Some(Value::String(x)) if x.is_empty() => 120,
        Some(v) => v
            .as_i64()
            .or_else(|| v.as_f64().map(|f| f as i64))
            .or_else(|| v.as_str().and_then(|x| x.trim().parse().ok()))
            .unwrap_or(120),
    }
}

fn sval(s: &Map<String, Value>, k: &str, d: &str) -> String {
    match s.get(k) {
        Some(Value::String(x)) => x.clone(),
        Some(Value::Null) | None => d.to_string(),
        Some(other) => other.to_string(),
    }
}

fn sbool(s: &Map<String, Value>, k: &str, d: bool) -> bool {
    s.get(k).map_or(d, |v| match v {
        Value::Bool(b) => *b,
        Value::Null => false,
        Value::Number(n) => n.as_f64() != Some(0.0),
        Value::String(x) => !x.is_empty(),
        _ => true,
    })
}

// -- inbox scanning ---------------------------------------------------------------------------------

/// (files, bytes, newest mtime) – or None while something is still downloading.
pub fn signature(path: &Path) -> Option<(u64, u64, f64)> {
    if std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink()) {
        return Some((0, 0, 0.0));
    }
    let (mut count, mut size, mut newest) = (0u64, 0u64, 0.0f64);
    let mut files: Vec<PathBuf> = Vec::new();
    if path.is_file() {
        files.push(path.to_path_buf());
    } else {
        let mut stack = vec![path.to_path_buf()];
        while let Some(d) = stack.pop() {
            let Ok(rd) = std::fs::read_dir(&d) else { continue };
            for e in rd.flatten() {
                let name = e.file_name().to_string_lossy().into_owned();
                let Ok(ft) = e.file_type() else { continue };
                if ft.is_dir() {
                    if visible(&name) {
                        stack.push(e.path());
                    }
                } else if !(ft.is_symlink() && e.path().is_dir()) {
                    files.push(e.path());
                }
            }
        }
    }
    for f in files {
        let n = f
            .file_name()
            .map(|x| x.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        if TEMP_SUFFIXES.iter().any(|x| n.ends_with(x)) {
            return None;
        }
        let m = std::fs::metadata(&f).ok()?;
        count += 1;
        size += m.len();
        newest = newest.max(media::mtime(&f).unwrap_or(0.0));
    }
    Some((count, size, newest))
}

/// Subfolders that are parts of one book (CD1, CD2 / 01, 02) – not volumes of a series.
pub fn are_discs(names: &[String]) -> bool {
    if names.iter().any(|n| {
        rx::is_match(
            rx!(r"(?i)\b(?:b(?:a|ä|ae)nde?|folgen?|vol(?:ume)?s?|books?|buch|episoden?|fall)\.?\s*\d"),
            n,
        )
    }) {
        return false;
    }
    if names.iter().all(|n| {
        rx::is_match(
            rx!(r"(?i)^\s*(?:cd|disc|disk|dvd|teil|part|tape|seite|side|mc|kassette)[\s_.-]*\d+\b"),
            n,
        )
    }) {
        return true;
    }
    names
        .iter()
        .map(|n| rx::sub(rx!(r"\d+"), n, "#").trim().to_lowercase())
        .collect::<HashSet<_>>()
        .len()
        == 1
}

/// Split an inbox entry into books: a folder with audio (or only CD-like subfolders) is one book; a folder of
/// book folders becomes several.
pub fn book_units(path: &Path) -> Vec<PathBuf> {
    if std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink()) {
        return Vec::new();
    }
    if path.is_file() {
        return if media::is_audio(&base_name(&path.display().to_string())) {
            vec![path.to_path_buf()]
        } else {
            Vec::new()
        };
    }
    let Ok(rd) = std::fs::read_dir(path) else {
        return Vec::new();
    };
    let mut entries: Vec<String> = rd
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    entries.sort_by_cached_key(|e| natural_key(e));
    let direct = entries
        .iter()
        .any(|e| media::is_audio(e) && media::is_regular(&path.join(e)));
    let subs: Vec<String> = entries
        .iter()
        .filter(|e| visible(e) && media::is_real_dir(&path.join(e)) && !media::collect_audio(&path.join(e)).is_empty())
        .cloned()
        .collect();
    if direct || subs.is_empty() {
        return if direct || !subs.is_empty() {
            vec![path.to_path_buf()]
        } else {
            Vec::new()
        };
    }
    if are_discs(&subs) {
        return vec![path.to_path_buf()];
    }
    subs.iter().flat_map(|s| book_units(&path.join(s))).collect()
}

/// Executables, scripts and links in a download – a sign of a fake or malicious release.
pub fn suspicious_files(source: &Path) -> Vec<String> {
    if source.is_file() {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut stack = vec![source.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            let p = e.path();
            let link = std::fs::symlink_metadata(&p).is_ok_and(|m| m.file_type().is_symlink());
            if link || SUSPICIOUS_EXTS.iter().any(|x| name.to_lowercase().ends_with(x)) {
                let rel = rel_to(&p.display().to_string(), source);
                out.push(if link {
                    format!("{rel} ({})", t("Verknüpfung", &[]))
                } else {
                    rel
                });
            }
            if !link && p.is_dir() {
                stack.push(p);
            }
        }
    }
    out.sort();
    out
}

fn safe_track_name(name: &str) -> String {
    let n = rx::sub(rx!(r#"[\\/:*?"<>|\x00-\x1f]"#), name, "-");
    let n = rx::sub(rx!(r"\s+"), n.trim_matches([' ', '.']), " ");
    // file systems count bytes (255 with number and extension), 150 umlauts are 300
    let mut n: String = n.chars().take(150).collect();
    while n.len() > 200 {
        n.pop();
    }
    if n.is_empty() { "Track".into() } else { n }
}

/// `03 - Name.mp3` for every track (in its own subfolder); returns the new relative paths.
/// The files are merged in the order of their names (CD folders one after the other). When every file has a
/// track number in its tags and, within one folder, these do not count up in that order, something is off
/// (badly named files): which file – else None. Without track numbers nothing can be said.
pub fn order_doubt(files: &[String], infos: &[Value]) -> Option<String> {
    let number = |v: &Value| -> Option<u64> {
        let text = match v {
            Value::String(x) => x.clone(),
            Value::Number(n) => n.to_string(),
            _ => return None,
        };
        text.split('/').next()?.trim().parse().ok()
    };
    let tracks: Vec<Option<u64>> = infos.iter().map(|i| number(&i["tags"]["track"])).collect();
    if files.len() < 2 || tracks.iter().any(Option::is_none) {
        return None;
    }
    let disc = |i: usize| number(&infos[i]["tags"]["disc"]).unwrap_or(0);
    let folder = |f: &str| f.rsplit_once('/').map_or("", |x| x.0).to_string();
    for i in 1..files.len() {
        if folder(&files[i]) != folder(&files[i - 1]) {
            continue; // a new CD folder starts counting again
        }
        if (disc(i), tracks[i]) <= (disc(i - 1), tracks[i - 1]) {
            return Some(t(
                "Track-Nummer in „{file}“ passt nicht zur Reihenfolge der Dateinamen",
                &[("file", &files[i])],
            ));
        }
    }
    None
}

pub fn rename_tracks(folder: &Path, files: &[String], names: &[String]) -> std::io::Result<Vec<String>> {
    let width = files.len().to_string().len().max(2);
    let plan: Vec<(String, String)> = files
        .iter()
        .zip(names)
        .enumerate()
        .map(|(i, (rel, name))| {
            let ext = Path::new(rel)
                .extension()
                .map(|e| format!(".{}", e.to_string_lossy().to_lowercase()))
                .unwrap_or_default();
            let dir = Path::new(rel)
                .parent()
                .map(|p| p.display().to_string())
                .unwrap_or_default();
            let file = format!("{:0width$} - {}{ext}", i + 1, safe_track_name(name));
            (rel.clone(), if dir.is_empty() { file } else { format!("{dir}/{file}") })
        })
        .collect();
    let _g = RENAMING.lock().unwrap_or_else(|p| p.into_inner());
    let mut done = Vec::new();
    let renamed = rename_in_two_steps(folder, &plan, &mut done);
    if renamed.is_err() {
        for (from, to) in done.iter().rev() {
            let _ = std::fs::rename(to, from); // all or nothing: every track keeps its name
        }
    }
    renamed
}

/// Held while tracks carry their in-between names, so nobody takes those for leftovers.
static RENAMING: Mutex<()> = Mutex::new(());
const RENAMING_PREFIX: &str = ".rn~";

/// Two steps, so swapping names between tracks can't overwrite anything. `done` notes every move made.
fn rename_in_two_steps(
    folder: &Path,
    plan: &[(String, String)],
    done: &mut Vec<(PathBuf, PathBuf)>,
) -> std::io::Result<Vec<String>> {
    let mut mv = |from: PathBuf, to: PathBuf| {
        std::fs::rename(&from, &to)?;
        done.push((from, to));
        std::io::Result::Ok(())
    };
    let mut temp = Vec::new();
    for (i, (rel, new)) in plan.iter().enumerate() {
        if rel == new {
            temp.push(rel.clone());
            continue;
        }
        let dir = Path::new(rel)
            .parent()
            .map(|p| p.display().to_string())
            .unwrap_or_default();
        // the old name is part of the in-between one: a crash here can be undone (`restore_renames`)
        let tmp_name = shortened(&format!("{RENAMING_PREFIX}{i}~{}", base_name(rel)));
        let tmp = if dir.is_empty() {
            tmp_name
        } else {
            format!("{dir}/{tmp_name}")
        };
        mv(folder.join(rel), folder.join(&tmp))?;
        temp.push(tmp);
    }
    let mut out = Vec::new();
    for (tmp, (_, new)) in temp.iter().zip(plan) {
        let mut new = new.clone();
        if *tmp != new {
            let target = folder.join(&new);
            if target.exists() {
                new = rel_to(&filing::free_path(&target).display().to_string(), folder);
            }
            mv(folder.join(tmp), folder.join(&new))?;
        }
        out.push(new);
    }
    Ok(out)
}

/// A file name of at most 255 bytes, its extension kept.
fn shortened(name: &str) -> String {
    let (stem, ext) = name
        .rsplit_once('.')
        .map_or((name, String::new()), |(a, b)| (a, format!(".{b}")));
    let mut stem = stem.to_string();
    while stem.len() + ext.len() > 255 && stem.pop().is_some() {}
    format!("{stem}{ext}")
}

/// Tracks left under their hidden in-between names (Hörwerk was stopped while renaming them) get their old names
/// back – hidden, nobody would ever see them again. Returns how many.
pub fn restore_renames(folder: &Path) -> usize {
    let _g = RENAMING.lock().unwrap_or_else(|p| p.into_inner());
    let mut n = 0;
    let mut stack = vec![folder.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for e in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if media::is_real_dir(&e.path()) {
                if visible(&name) {
                    stack.push(e.path());
                }
                continue;
            }
            let old = match name.strip_prefix(RENAMING_PREFIX) {
                Some(rest) => rest.split_once('~').map(|x| x.1.to_string()),
                // as older versions named them: the old name is not known
                None => rx::is_match(rx!(r"^\.rn-\d+-\d+(\.\w+)?$"), &name).then(|| name[1..].to_string()),
            };
            let Some(old) = old.filter(|o| !o.is_empty() && !o.starts_with('.')) else {
                continue;
            };
            if std::fs::rename(e.path(), filing::free_path(&dir.join(&old))).is_ok() {
                text::warn(&old, &t("Nach abgebrochenem Umbenennen wiederhergestellt", &[]));
                n += 1;
            }
        }
    }
    n
}

pub(crate) fn remove_empty_parents(path: &Path, stop: &Path) {
    let stop = real(stop);
    let mut path = real(path);
    while path.starts_with(&stop) && path != stop {
        let Ok(rd) = std::fs::read_dir(&path) else { return };
        let leftovers: Vec<String> = rd
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|f| !f.starts_with('.'))
            .collect();
        if !leftovers.is_empty() || std::fs::remove_dir(&path).is_err() {
            return;
        }
        match path.parent() {
            Some(p) => path = p.to_path_buf(),
            None => return,
        }
    }
}

/// Move a file or folder. Another disk: a hidden copy next to the target, renamed when complete – the target only
/// ever appears whole, and a failed copy leaves nothing behind (the source stays as it was).
pub(crate) fn move_path(from: &Path, to: &Path) -> std::io::Result<()> {
    if let Some(p) = to.parent() {
        std::fs::create_dir_all(p)?;
    }
    match std::fs::rename(from, to) {
        Ok(()) => return Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err(e),
        Err(_) => {} // another disk (EXDEV) or a share that cannot rename: copy
    }
    let name = to
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let tmp = to.with_file_name(format!(".hw-part-{name}"));
    let _ = remove_any(&tmp); // left by a crash during an earlier try
    if let Err(e) = copy_tree(from, &tmp).and_then(|_| std::fs::rename(&tmp, to)) {
        let _ = remove_any(&tmp);
        return Err(e);
    }
    if let Some(p) = to.parent() {
        sync_folder(p); // the new name is on the disk, too, before the old one goes
    }
    remove_any(from)
}

fn remove_any(path: &Path) -> std::io::Result<()> {
    match path.symlink_metadata() {
        Ok(m) if m.is_dir() => std::fs::remove_dir_all(path),
        Ok(_) => std::fs::remove_file(path),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

/// A folder's entries written to disk (best effort: not every share takes it).
fn sync_folder(dir: &Path) {
    let _ = std::fs::File::open(dir).and_then(|d| d.sync_all());
}

/// Copy a tree; links stay links (never followed – a link to "/" or a loop is no endless copy). Every file is on the
/// disk and as long as its source when this returns Ok: only then may the source be removed.
fn copy_tree(from: &Path, to: &Path) -> std::io::Result<()> {
    let meta = from.symlink_metadata()?;
    if meta.file_type().is_symlink() {
        std::os::unix::fs::symlink(std::fs::read_link(from)?, to)
    } else if meta.is_dir() {
        std::fs::create_dir_all(to)?;
        for e in std::fs::read_dir(from)? {
            let e = e?;
            copy_tree(&e.path(), &to.join(e.file_name()))?;
        }
        sync_folder(to);
        Ok(())
    } else {
        std::fs::copy(from, to)?;
        std::fs::File::open(to)?.sync_all()?;
        let (have, want) = (std::fs::metadata(to)?.len(), std::fs::metadata(from)?.len());
        if have != want {
            return Err(std::io::Error::other(t(
                "Kopie unvollständig: {path}",
                &[("path", &to.display().to_string())],
            )));
        }
        Ok(())
    }
}

fn book_from_hints(job: &Job) -> Value {
    let title = [job.hint("title"), job.hint("folder"), job.name.clone()]
        .into_iter()
        .find(|x| !x.is_empty())
        .unwrap_or_default();
    json!({"title": title,
           "authors": if job.hint("author").is_empty() { json!([]) } else { json!([job.hint("author")]) },
           "narrators": if job.hint("narrator").is_empty() { json!([]) } else { json!([job.hint("narrator")]) }})
}

fn no_value(v: &Value) -> bool {
    matches!(v, Value::Null | Value::Bool(false)) || v == &json!("") || v == &json!([])
}

fn strip_match(book: &Value) -> Value {
    let mut b = book.clone();
    if let Some(o) = b.as_object_mut() {
        for k in ["match", "request_id", "request_user"] {
            o.remove(k);
        }
    }
    b
}

/// Series and volume of the book of the library in `rel`, if it is part of one.
fn series_of(app: &App, rel: &str) -> Option<Value> {
    let e = app.library.entry(rel)?;
    (!s(&e, "series").is_empty()).then(|| json!({"series": e["series"], "series_position": e["series_position"]}))
}

/// What was left out because it is the book a second time: one line per file, or one for a whole second set.
fn skip_notes(dups: &[(String, String)]) -> Vec<String> {
    let mut origs: Vec<&String> = dups.iter().map(|(_, o)| o).collect();
    origs.dedup();
    origs
        .into_iter()
        .flat_map(|o| {
            let mine: Vec<&String> = dups.iter().filter(|(_, x)| x == o).map(|(c, _)| c).collect();
            if mine.len() > 2 {
                vec![t(
                    "Das Buch liegt zweimal im Ordner: {n} Dateien übersprungen (dasselbe wie {orig})",
                    &[("n", &mine.len().to_string()), ("orig", o)],
                )]
            } else {
                mine.into_iter()
                    .map(|c| {
                        t(
                            "Doppelte Datei übersprungen: {copy} (gleich wie {orig})",
                            &[("copy", c), ("orig", o)],
                        )
                    })
                    .collect()
            }
        })
        .collect()
}

/// One episode's tags ("S03E01 Der Killer von St. Pauli") on a folder that holds the whole season ("… Staffel 3"):
/// the folder says what the book is – (title, query) from the folder's name.
fn season_hint(album: &str, folder_name: &str) -> Option<(String, String)> {
    let spaced = rx::sub(rx!(r"_"), folder_name, " ");
    if !(rx::is_match(rx!(r"(?i)^\s*s\d{1,2}\s*e\d{1,3}\b"), album)
        && rx::is_match(rx!(r"(?i)\b(?:staffel|season)\s*\d+"), &spaced))
    {
        return None;
    }
    let season = audible::tidy_title(&spaced);
    let query = audible::clean_query(&season);
    (!query.is_empty()).then(|| (season.trim().to_string(), query))
}

fn s<'a>(v: &'a Value, k: &str) -> &'a str {
    v[k].as_str().unwrap_or("")
}

/// The job's search text: what the review's search field shows stays short, the whole of it is kept for the search.
fn set_query(hints: &mut Value, query: &str) {
    let short = audible::short_query(query);
    hints["long_query"] = json!(if short == query { "" } else { query });
    hints["query"] = json!(short);
}

impl Pipeline {
    pub fn new(inbox: &Path, library: &Path, work_dir: &Path) -> Self {
        Pipeline {
            jobs: Mutex::new(Vec::new()),
            stored: Mutex::new(HashMap::new()),
            save_lock: Mutex::new(()),
            file_lock: Mutex::new(()),
            watch: Mutex::new(Watch::default()),
            wake: Condvar::new(),
            last_scan: Mutex::new(None),
            scan_note: Mutex::new(ScanNote::None),
            stopping: AtomicBool::new(false),
            trickle_tried: Mutex::new(HashSet::new()),
            inbox: if inbox.as_os_str().is_empty() {
                PathBuf::new()
            } else {
                real(inbox)
            },
            library: if library.as_os_str().is_empty() {
                PathBuf::new()
            } else {
                real(library)
            },
            work_dir: work_dir.to_path_buf(),
            nas_bin: AtomicBool::new(true),
        }
    }

    #[track_caller]
    fn list(&self) -> MutexGuard<'_, Vec<JobRef>> {
        no_job_locked();
        self.jobs.lock().unwrap_or_else(|p| p.into_inner())
    }

    #[track_caller]
    pub fn all(&self) -> Vec<JobRef> {
        self.list().clone()
    }

    /// A job as if the inbox had made it (for the tests of the requests that follow jobs).
    #[cfg(test)]
    pub fn put_test_job(&self, job: serde_json::Value) {
        let job: Job = serde_json::from_value(job).expect("a job");
        self.list().push(Slot::new(job));
    }

    pub fn note(&self, note: ScanNote) {
        *self.scan_note.lock().unwrap_or_else(|p| p.into_inner()) = note;
    }

    // -- persistence (table "jobs") -----------------------------------------------------------------
    pub fn load(&self, app: &Arc<App>) {
        let rows: Vec<String> = {
            let c = app.db.lock();
            let Ok(mut st) = c.prepare("SELECT data FROM jobs WHERE kind='audiobook' ORDER BY created") else {
                return;
            };
            st.query_map([], |r| r.get::<_, String>(0))
                .map(|it| it.flatten().collect())
                .unwrap_or_default()
        };
        for row in rows {
            let Ok(raw) = serde_json::from_str::<Value>(&row) else {
                continue;
            };
            if s(&raw, "source").is_empty() {
                continue;
            }
            let Ok(mut job) = serde_json::from_value::<Job>(raw.clone()) else {
                continue;
            };
            if job.id.is_empty() {
                job.id = new_id();
            }
            if !matches!(job.stage.as_str(), "prepare" | "convert" | "finish") {
                job.stage = "prepare".into();
            }
            if raw.get("stage").is_none() {
                // written by version 3: derive the stage
                job.stage = if job.m4b.as_deref().is_some_and(|m| Path::new(m).exists()) {
                    "finish".into()
                } else {
                    "prepare".into()
                };
            }
            // (a correction that waited before this was noted)
            if job.series_before.is_none() && job.origin == "library" && job.status == "review" {
                job.series_before = series_of(app, &rel_to(&job.source, &self.library));
            }
            self.note_only_copy(app, &mut job);
            let slot = Slot::new(job);
            if slot.lock().taken.is_some() && slot.lock().filing.is_none() {
                self.recover_fetch(app, &slot);
            }
            if slot.lock().filing.is_some() {
                self.recover_filing(app, &slot);
            }
            {
                let mut j = slot.lock();
                if ACTIVE.contains(&j.status.as_str()) {
                    j.status = "queued".into();
                    j.info(&t("Nach Neustart erneut eingereiht", &[]));
                }
                // a conflict noted by an older version (without what is known about the book in the library now):
                // checked again, so it can tell another work under the same title from the same book
                let stale = j.duplicate.as_ref().is_some_and(|d| d.get("narrators").is_none());
                if j.status == "review"
                    && stale
                    && j.dup_decision.is_none()
                    && j.m4b.as_deref().is_some_and(|m| Path::new(m).exists())
                {
                    j.duplicate = None;
                    j.status = "queued".into();
                    j.stage = "finish".into();
                    j.info(&t("Konflikt mit der Bibliothek wird neu geprüft", &[]));
                }
            }
            self.list().push(slot);
        }
        self.save(app);
    }

    /// Version 1.4.0 and earlier took a filed book out of the library ("Korrigieren") without a note that the job now
    /// holds the only copy: made up for, so it goes back like any other.
    fn note_only_copy(&self, app: &App, job: &mut Job) {
        let work = self.job_work(&job.id);
        let m4b = work.join("book.m4b");
        let after = |line: &String, texts: [&str; 2]| {
            texts
                .iter()
                .find_map(|x| line.split_once(x))
                .map(|x| x.1.trim().to_string())
        };
        // (in both languages: the log keeps the one it was written in)
        let taken_out = [
            "Zur Korrektur aus der Bibliothek geholt",
            "Taken out of the library for correction",
        ];
        // (tried again, the older version began anew with a source that is long gone)
        let begun = job.stage == "finish" || !Path::new(&job.source).exists();
        if job.taken.is_some()
            || job.filing.is_some()
            || !begun
            || !job.log.iter().any(|l| after(l, taken_out).is_some())
            || !m4b.is_file()
        {
            return;
        }
        let was = job.log.iter().rev().find_map(|l| after(l, ["Abgelegt: ", "Filed: "]));
        let dest = was
            .filter(|p| p.ends_with(".m4b") && !p.starts_with('/') && !p.split('/').any(|x| x == ".."))
            .map(|p| self.library.join(p))
            .unwrap_or_else(|| {
                let s_ = app.settings();
                let book = tagger::read_book(&m4b);
                let (folder, file) = filing::destination(
                    &self.library,
                    &book,
                    &sval(&s_, "ab_folder_template", ""),
                    &sval(&s_, "ab_file_template", ""),
                    None,
                );
                folder.join(file)
            });
        if std::fs::write(work.join(ONLY_COPY), dest.display().to_string()).is_err() {
            return; // (the disk is full or away: looked at again after the next start)
        }
        job.stage = "finish".into();
        job.m4b = Some(m4b.display().to_string());
        job.taken = Some(Taken {
            dest: dest.display().to_string(),
            ..Taken::default()
        });
    }

    /// Stopped while a book was on its way out of the library: still there, or in the work folder – never neither.
    fn recover_fetch(&self, app: &Arc<App>, slot: &JobRef) {
        let (id, dest, status) = {
            let j = slot.lock();
            let dest = j.taken.as_ref().map(|t| PathBuf::from(&t.dest)).unwrap_or_default();
            (j.id.clone(), dest, j.status.clone())
        };
        // (filed again: it had arrived in the job, only then is there an M4B – what lies at its place now is another book)
        if status != "tagging" || slot.lock().m4b.is_some() {
            return;
        }
        if dest.is_file() {
            // not moved yet (a copy is only removed once it is complete): the library keeps it
            let mut j = slot.lock();
            j.taken = None;
            j.status = "done".into();
            j.dest = Some(dest.display().to_string());
            drop(j);
            self.drop_only_copy(&id);
            self.cleanup_work(&id);
        } else if self.job_work(&id).join("book.m4b").is_file() {
            self.fetched(app, slot);
        }
    }

    /// Write the jobs that changed since the last save (one transaction).
    pub fn save(&self, app: &App) {
        let started = std::time::Instant::now();
        {
            let _g = self.save_lock.lock().unwrap_or_else(|p| p.into_inner());
            let current: Vec<(String, String, String, String, f64, f64)> = self
                .all()
                .iter()
                .map(|slot| {
                    let j = slot.lock();
                    (
                        j.id.clone(),
                        compact(&j.to_dict(true)),
                        j.status.clone(),
                        j.source.clone(),
                        j.created,
                        j.updated,
                    )
                })
                .collect();
            let mut stored = self.stored.lock().unwrap_or_else(|p| p.into_inner());
            let ids: HashSet<&String> = current.iter().map(|c| &c.0).collect();
            let gone: Vec<String> = stored.keys().filter(|k| !ids.contains(k)).cloned().collect();
            let mut c = app.db.lock();
            if let Ok(tx) = c.transaction() {
                for id in &gone {
                    let _ = tx.execute("DELETE FROM jobs WHERE id=?", [id]);
                }
                let mut written = Vec::new();
                for (id, text, status, source, created, updated) in &current {
                    if stored.get(id) == Some(text) {
                        continue;
                    }
                    let _ = tx.execute(
                        "INSERT OR REPLACE INTO jobs(id, kind, status, source, created, updated, data) VALUES(?,?,?,?,?,?,?)",
                        rusqlite::params![id, "audiobook", status, source, created, updated, text],
                    );
                    written.push((id.clone(), text.clone()));
                }
                if tx.commit().is_ok() {
                    for id in gone {
                        stored.remove(&id);
                    }
                    stored.extend(written);
                }
            }
        }
        let ms = started.elapsed().as_millis();
        if ms >= 2000 {
            text::warn(
                "Hörbücher",
                &t("Speichern der Hörbücher dauerte {ms} ms", &[("ms", &ms.to_string())]),
            );
        } else if ms >= 100 {
            text::debug("Hörbücher", &format!("Speichern dauerte {ms} ms"));
        }
        app.publish("audiobooks");
    }

    /// Locks that are held right now (for the watchdog): their names. A lock held for a moment is normal; one
    /// that stays held is what makes pages hang.
    pub fn busy_locks(&self) -> Vec<String> {
        fn held<T>(m: &Mutex<T>) -> bool {
            matches!(m.try_lock(), Err(std::sync::TryLockError::WouldBlock))
        }
        let mut out = Vec::new();
        if held(&self.jobs) {
            out.push(t("Hörbücher: Liste", &[]));
            return out; // the jobs themselves cannot be looked at now
        }
        if held(&self.save_lock) {
            out.push(t("Hörbücher: Speichern", &[]));
        }
        if held(&self.watch) {
            out.push(t("Hörbücher: Eingang", &[]));
        }
        for slot in self.all() {
            if held(&slot.job) {
                out.push(t("Hörbuch „{name}“", &[("name", &slot.label)]));
            }
        }
        out
    }

    // -- public API --------------------------------------------------------------------------------
    pub fn status(&self, app: &App) -> Value {
        let started = std::time::Instant::now();
        let out = self.status_inner(app);
        let ms = started.elapsed().as_millis();
        if ms >= 2000 {
            text::warn(
                "Hörbücher",
                &t("Die Hörbuch-Liste brauchte {ms} ms", &[("ms", &ms.to_string())]),
            );
        } else if ms >= 50 {
            text::debug("Hörbücher", &format!("Liste berechnet in {ms} ms"));
        }
        out
    }

    fn status_inner(&self, app: &App) -> Value {
        let s = app.settings();
        // what is open first (the newest on top), then what was finished last
        let (done, mut open): (Vec<JobRef>, Vec<JobRef>) =
            self.all().into_iter().partition(|slot| slot.lock().status == "done");
        open.sort_by(|a, b| b.lock().created.total_cmp(&a.lock().created));
        let done = by_finish(done);
        let jobs: Vec<Value> = open
            .iter()
            .chain(done.iter().take(DONE_LISTED))
            .map(|slot| slot.lock().listed())
            .collect();
        let watch = self.watch.lock().unwrap_or_else(|p| p.into_inner());
        let waiting: Vec<Value> = watch
            .seen
            .iter()
            .filter(|(p, _)| !self.known(app, p))
            .map(|(p, v)| {
                let ready = watch.ready_at.get(p).copied().unwrap_or(0.0);
                json!({"name": rel_to(&p.display().to_string(), &self.inbox), "since": v.1, "ready_in": (ready - now()).round().max(0.0) as i64})
            })
            .collect();
        drop(watch);
        let mut ignored: Vec<String> = self.ignored(app).keys().cloned().collect();
        ignored.sort();
        let review = jobs.iter().filter(|j| j["status"] == "review").count();
        json!({
            "enabled": sbool(&s, "ab_watch", false) && !self.inbox.as_os_str().is_empty(),
            "inbox": self.inbox, "library": self.library,
            "inbox_ok": !self.inbox.as_os_str().is_empty() && self.inbox.is_dir(),
            "library_ok": !self.library.as_os_str().is_empty() && self.library.is_dir(),
            "last_scan": *self.last_scan.lock().unwrap_or_else(|p| p.into_inner()),
            "scan_note": self.scan_note.lock().unwrap_or_else(|p| p.into_inner()).text(),
            "waiting": waiting, "jobs": jobs, "review": review, "done": done.len(), "ignored": ignored,
        })
    }

    /// The finished jobs after the one with this id (the list holds only the newest), and how many there are in
    /// all. An id that is gone meanwhile: from the start – rather one twice than one missing.
    pub fn finished(&self, after: &str, limit: usize) -> Value {
        let mut done = self.all();
        done.retain(|slot| slot.lock().status == "done");
        let done = by_finish(done);
        let from = done.iter().position(|slot| slot.id() == after).map_or(0, |i| i + 1);
        let jobs: Vec<Value> = done[from..]
            .iter()
            .take(limit)
            .map(|slot| slot.lock().listed())
            .collect();
        json!({"jobs": jobs, "done": done.len()})
    }

    /// How many jobs there are in each state.
    pub fn counts(&self) -> HashMap<String, usize> {
        let mut out = HashMap::new();
        for slot in self.all() {
            *out.entry(slot.lock().status.clone()).or_default() += 1;
        }
        out
    }

    /// How far the running conversions are: a few numbers, sent instead of the whole list.
    pub fn progress(&self) -> Value {
        let jobs: Vec<Value> = self
            .all()
            .iter()
            .filter_map(|slot| {
                let j = slot.lock();
                (j.status == "converting")
                    .then(|| json!({"id": j.id, "progress": rounded(j.progress), "message": j.message}))
            })
            .collect();
        json!({"jobs": jobs})
    }

    pub fn get(&self, id: &str) -> Option<JobRef> {
        self.all().into_iter().find(|s| s.lock().id == id)
    }

    fn need(&self, id: &str) -> Res<JobRef> {
        self.get(id).ok_or(PipeError::NotFound)
    }

    /// origin: inbox (watched folder), manual (originals untouched) or library (an older book in the library
    /// that gets converted and replaces itself).
    pub fn add(
        &self,
        app: &Arc<App>,
        source: &Path,
        origin: &str,
        chapter_names: Option<Vec<String>>,
        rename: bool,
        pack: Option<Value>,
    ) -> JobRef {
        self.add_job(app, source, origin, chapter_names, rename, pack, false, false)
    }

    // -- the library, book by book ------------------------------------------------------------------
    /// Is the gentle conversion of the whole library switched on?
    pub fn trickle_on(&self, app: &App) -> bool {
        app.db.get("library_trickle").is_some_and(|v| v == true)
    }

    pub fn set_trickle(&self, app: &App, on: bool) {
        let _ = app.db.put("library_trickle", &json!(on));
        if on {
            self.trickle_tried.lock().unwrap_or_else(|p| p.into_inner()).clear();
        }
    }

    /// Books of the library that are not one M4B yet and have no job: what the gentle conversion still has to do.
    fn trickle_left(&self, app: &App) -> Vec<String> {
        let busy: HashSet<String> = self
            .all()
            .iter()
            .map(|j| j.lock())
            .filter(|j| j.origin == "library" && !matches!(j.status.as_str(), "done" | "cancelled"))
            .map(|j| j.rel.clone())
            .collect();
        let tried = self.trickle_tried.lock().unwrap_or_else(|p| p.into_inner());
        let mut left: Vec<String> = app
            .library
            .entries()
            .iter()
            .filter(|e| s(e, "format") != "m4b")
            .map(|e| s(e, "path").to_string())
            // (the loose files in the library's own folder are whatever was dropped there – not merged by itself)
            .filter(|p| !p.is_empty() && p != "." && !busy.contains(p) && !tried.contains(p))
            .collect();
        left.sort_by(|a, b| natural_path_cmp(a, b));
        left
    }

    /// New books or downloads are being processed.
    pub fn busy(&self) -> bool {
        self.all().iter().any(|j| ACTIVE.contains(&j.lock().status.as_str()))
    }

    pub fn trickle_status(&self, app: &App) -> Value {
        json!({"on": self.trickle_on(app), "left": self.trickle_left(app).len()})
    }

    /// Called every minute: when switched on and nothing else is being processed, the next book of the
    /// library that is not an M4B yet is converted – one at a time, with one core at the lowest priority.
    /// A book that fails or needs a look is left as it is and not tried again; when nothing is left the
    /// conversion switches itself off.
    pub fn trickle_tick(&self, app: &Arc<App>) {
        if !self.trickle_on(app) || self.stopping.load(Ordering::SeqCst) {
            return;
        }
        if self.all().iter().any(|j| ACTIVE.contains(&j.lock().status.as_str())) {
            return; // new books and downloads go first
        }
        let Some(rel) = self.trickle_left(app).into_iter().next() else {
            self.set_trickle(app, false);
            text::info(
                "Bibliothek",
                &t("Schonende Umwandlung fertig: kein Hörbuch mehr übrig", &[]),
            );
            return;
        };
        self.trickle_tried
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(rel.clone());
        let folder = self.library.join(&rel);
        if !folder.is_dir() {
            return;
        }
        let slot = self.add_job(app, &folder, "library", None, false, None, false, true);
        slot.say(&t(
            "Schonende Umwandlung der Bibliothek (ein Kern, niedrigste Priorität)",
            &[],
        ));
    }

    /// A book of the library back for a correction – whatever happened to the job that filed it: it is read
    /// and looked up like a new book, then waits for a person to pick the right one; the old files step aside
    /// only when the corrected book is filed.
    pub fn correct(&self, app: &Arc<App>, folder: &Path, auto_sure: bool) -> JobRef {
        self.add_job_with(app, folder, "library", None, false, None, true, false, auto_sure)
    }

    #[allow(clippy::too_many_arguments)]
    fn add_job(
        &self,
        app: &Arc<App>,
        source: &Path,
        origin: &str,
        chapter_names: Option<Vec<String>>,
        rename: bool,
        pack: Option<Value>,
        review_first: bool,
        gentle: bool,
    ) -> JobRef {
        self.add_job_with(
            app,
            source,
            origin,
            chapter_names,
            rename,
            pack,
            review_first,
            gentle,
            false,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn add_job_with(
        &self,
        app: &Arc<App>,
        source: &Path,
        origin: &str,
        chapter_names: Option<Vec<String>>,
        rename: bool,
        pack: Option<Value>,
        review_first: bool,
        gentle: bool,
        auto_sure: bool,
    ) -> JobRef {
        let source = real(source).display().to_string();
        let series_before = (origin == "library")
            .then(|| series_of(app, &rel_to(&source, &self.library)))
            .flatten();
        let slot = {
            let mut list = self.list();
            if let Some(j) = list.iter().find(|j| {
                let g = j.lock();
                // (a book taken back left its source long ago: what lies there now is a new download)
                g.source == source && g.taken.is_none() && !FINAL.contains(&g.status.as_str())
            }) {
                return j.clone();
            }
            let rel = match origin {
                "inbox" => rel_to(&source, &self.inbox),
                "library" => rel_to(&source, &self.library),
                _ => base_name(&source),
            };
            let mut job = Job::new(&source, &rel, origin);
            job.chapter_names = chapter_names;
            job.rename_files = rename;
            job.pack = pack;
            job.review_first = review_first;
            job.auto_sure = auto_sure;
            job.series_before = series_before;
            job.gentle = gentle;
            let slot = Slot::new(job);
            list.push(slot.clone());
            // only the newest 200 finished jobs stay
            let done: Vec<JobRef> = list.iter().filter(|j| j.lock().status == "done").cloned().collect();
            let drop_n = done.len().saturating_sub(200);
            for d in done.into_iter().take(drop_n) {
                list.retain(|x| !Arc::ptr_eq(x, &d));
            }
            slot
        };
        self.save(app);
        self.schedule(app, &slot);
        slot
    }

    /// Entries that were moved into the inbox complete (an upload): take them at once.
    pub fn arrived(&self, names: &[String]) {
        self.watch
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .complete
            .extend(names.iter().cloned());
        self.scan_now();
    }

    pub fn scan_now(&self) {
        self.watch.lock().unwrap_or_else(|p| p.into_inner()).force = true;
        self.wake.notify_all();
    }

    fn requeue_if_waiting(&self, app: &Arc<App>, slot: &JobRef) {
        let requeue = {
            let mut j = slot.lock();
            let r = matches!(j.status.as_str(), "review" | "failed");
            if r {
                j.status = "queued".into();
                j.error = None;
                j.stage = if j.m4b.as_deref().is_some_and(|m| Path::new(m).exists()) {
                    "finish".into()
                } else {
                    "prepare".into()
                };
            }
            r
        };
        self.save(app);
        if requeue {
            self.schedule(app, slot);
        }
    }

    pub fn schedule(&self, app: &Arc<App>, slot: &JobRef) {
        let (status, stage, id, pending) = {
            let j = slot.lock();
            (
                j.status.clone(),
                j.stage.clone(),
                j.id.clone(),
                j.filing.is_some() || j.held,
            )
        };
        // (an unfinished filing is put right first, and one that waits for the library waits: `recover_pending`)
        if status == "queued" && !pending {
            let (a, s) = (app.clone(), slot.clone());
            app.engine
                .submit(stage_queue(&stage), &id, Box::new(move || a.pipeline.step(&a, &s)));
        }
    }

    /// The picture in the book's folder – else the one inside its first file – copied into the job's work
    /// folder (the source may go away before the book is filed).
    fn copy_own_cover(&self, id: &str, folder: &Path, dir: bool, first: Option<&String>) -> Option<String> {
        let work = self.job_work(id);
        std::fs::create_dir_all(&work).ok()?;
        if dir && let Some(c) = encoder::find_cover(folder) {
            let ext = c
                .extension()
                .map(|e| format!(".{}", e.to_string_lossy().to_lowercase()))
                .unwrap_or_default();
            let dst = work.join(format!("local-cover{ext}"));
            std::fs::copy(&c, &dst).ok()?;
            return Some(dst.display().to_string());
        }
        let data = media::embedded_cover(&folder.join(first?))?;
        let ext = if data.starts_with(b"\x89PNG") { "png" } else { "jpg" };
        let dst = work.join(format!("local-cover.{ext}"));
        std::fs::write(&dst, &data).ok()?;
        Some(dst.display().to_string())
    }

    fn job_work(&self, id: &str) -> PathBuf {
        self.work_dir.join(id)
    }

    /// The job's work folder goes – never one that holds the only copy of a book (the last line of defence).
    fn cleanup_work(&self, id: &str) {
        let work = self.job_work(id);
        if work.join(ONLY_COPY).exists() && work.join("book.m4b").exists() {
            text::error(
                "Hörbücher",
                &t(
                    "Einzige Kopie nicht gelöscht: {path}",
                    &[("path", &work.display().to_string())],
                ),
            );
            return;
        }
        let _ = std::fs::remove_dir_all(work);
    }

    pub fn search(&self, app: &Arc<App>, id: &str, query: &str, region: &str) -> Res<JobRef> {
        if crate::links::is_link(query) {
            return Ok(self.add_link(app, id, query)?.0);
        }
        let slot = self.need(id)?;
        let mut hints = slot.lock().hints.clone();
        let cq = audible::clean_query(query);
        hints["query"] = json!(if cq.is_empty() { query.to_string() } else { cq });
        // taken as typed: nothing is searched but that, and nothing of the files' own searches
        hints["literal"] = json!(true);
        hints["long_query"] = json!("");
        hints["short_title"] = json!("");
        hints["alt_query"] = json!("");
        hints["title"] = json!("");
        hints["author"] = json!("");
        hints["asin"] = json!(audible::find_asin(&[query]));
        hints["isbn"] = json!(crate::isbn::find_in(&[query])); // an ISBN typed or pasted into the search
        let found = app
            .providers
            .search(&hints, region, sbool(&app.settings(), "ab_fallback", true))
            .map_err(|e| PipeError::Refused(e.0))?;
        let mut cands = self.demote_mismatches(&slot, found);
        audible::share_covers(&mut cands);
        {
            let mut j = slot.lock();
            if let Some(o) = j.hints.as_object_mut() {
                o.remove("doubt"); // it was about the hits shown before
            }
            j.candidates = cands.into_iter().take(12).collect();
            j.region = Some(region.into());
            let n = j.candidates.len().to_string();
            j.info(&t(
                "{n} Treffer für „{query}“ ({region})",
                &[("n", &n), ("query", query), ("region", region)],
            ));
        }
        self.save(app);
        Ok(slot)
    }

    /// Book data from an Audible/BookBeat/Thalia link becomes the top candidate. Blocking.
    pub fn add_link(&self, app: &Arc<App>, id: &str, url: &str) -> Res<(JobRef, Value)> {
        let slot = self.need(id)?;
        let book = if let Some(isbn) = crate::links::amazon_isbn(url) {
            // an Amazon link of a book or CD: its ISBN is looked up at the sources that know ISBNs
            let mut hints = slot.lock().hints.clone();
            hints["isbn"] = json!(isbn);
            let region = slot
                .lock()
                .region
                .clone()
                .unwrap_or_else(|| sval(&app.settings(), "ab_region", "de"));
            let (hits, _) = app.providers.by_isbn(&isbn, &region);
            audible::rank_with_isbn(&hits, &hints)
                .into_iter()
                .next()
                .ok_or_else(|| {
                    PipeError::Refused(t(
                        "Zur ISBN {isbn} aus dem Amazon-Link hat keine Quelle etwas gefunden",
                        &[("isbn", &isbn)],
                    ))
                })?
        } else {
            crate::links::fetch(url, &app.providers.client).map_err(|e| PipeError::Refused(e.0))?
        };
        let hints = slot.lock().hints.clone();
        let book = audible::rank_with_isbn(&[book], &hints)
            .into_iter()
            .next()
            .unwrap_or(Value::Null);
        let cid = candidate_id(&book);
        {
            let mut j = slot.lock();
            let rest: Vec<Value> = j
                .candidates
                .iter()
                .filter(|c| candidate_id(c) != cid)
                .cloned()
                .collect();
            j.candidates = std::iter::once(book.clone()).chain(rest).collect();
            j.info(&t(
                "Daten aus Link: {title} ({source})",
                &[("title", s(&book, "title")), ("source", s(&book, "source"))],
            ));
        }
        self.save(app);
        Ok((slot, book))
    }

    /// The book a download for a request was asked for, when `book` is another one: its title. Same ASIN, or same title
    /// and author, counts as the same book.
    pub fn other_than_requested(&self, app: &App, id: &str, book: &Value) -> Option<String> {
        let rid = self.get(id)?.lock().hints["request_id"].as_i64()?;
        let wanted = app.requests.get(app, rid)?["book"].clone();
        let same_asin = !s(book, "asin").is_empty() && s(book, "asin").eq_ignore_ascii_case(s(&wanted, "asin"));
        let key = |b: &Value| {
            let first = b["authors"]
                .as_array()
                .and_then(|a| a.first())
                .and_then(Value::as_str)
                .unwrap_or("");
            (releases::title_words(s(b, "title")), releases::surname(first))
        };
        (!same_asin && key(book) != key(&wanted)).then(|| s(&wanted, "title").to_string())
    }

    /// The candidate a person picked (or the book of an ASIN they typed).
    pub fn candidate(&self, app: &Arc<App>, id: &str, cand_id: &str, asin: &str, region: &str) -> Res<Value> {
        let slot = self.need(id)?;
        let mut book = if cand_id.is_empty() {
            None
        } else {
            slot.lock()
                .candidates
                .iter()
                .find(|c| candidate_id(c) == cand_id)
                .cloned()
        };
        if book.is_none() && !asin.is_empty() {
            book = slot
                .lock()
                .candidates
                .iter()
                .find(|c| s(c, "asin") == asin && s(c, "region") == region)
                .cloned();
            if book.is_none() {
                book = Some(
                    app.providers
                        .client
                        .product(asin, region)
                        .map_err(|e| PipeError::Refused(e.0))?,
                );
            }
        }
        book.ok_or(PipeError::NotFound)
    }

    /// The jobs under "Zu prüfen" that wait for a match to be chosen: recognised again one after another in the
    /// background with the current rules – what is sure now goes on by itself, the others get fresh candidates (a
    /// correction always waits for its person). None while a round is running already; else how many are waiting.
    pub fn rematch_waiting(&self, app: &Arc<App>) -> Option<usize> {
        static RUNNING: AtomicBool = AtomicBool::new(false);
        let waiting: Vec<JobRef> = self
            .list()
            .iter()
            .filter(|x| Self::waits_for_match(x))
            .cloned()
            .collect();
        if waiting.is_empty() {
            return Some(0);
        }
        if RUNNING.swap(true, Ordering::SeqCst) {
            return None;
        }
        let n = waiting.len();
        let app = app.clone();
        std::thread::spawn(move || {
            let p = &app.pipeline;
            for slot in waiting {
                if p.stopping.load(Ordering::SeqCst) {
                    break;
                }
                {
                    // chosen, cancelled or removed in the meantime: left alone
                    if !Self::waits_for_match(&slot) || !p.list().iter().any(|x| Arc::ptr_eq(x, &slot)) {
                        continue;
                    }
                    let mut j = slot.lock();
                    j.status = "matching".into();
                    j.candidates.clear();
                    j.auto_sure = true; // asked for all at once: what is sure now is taken, a correction too
                }
                p.refresh_prepared(&slot);
                p.save(&app);
                p.do_match(&app, &slot);
                let sure = {
                    let mut j = slot.lock();
                    if j.status == "matching" {
                        j.status = "review".into();
                    }
                    j.matched.is_some()
                };
                if sure {
                    p.requeue_if_waiting(&app, &slot);
                } else {
                    p.save(&app);
                }
            }
            RUNNING.store(false, Ordering::SeqCst);
        });
        Some(n)
    }

    /// Does the book keep the cover it came with? As the person chose ("Eigenes Cover behalten") – else a book of
    /// the library does, unless it became another title altogether (its old cover shows another book then).
    fn keeps_cover(&self, app: &Arc<App>, slot: &JobRef, book: &Value) -> bool {
        let (choice, origin, source, tag_title) = {
            let j = slot.lock();
            (
                j.hints["keep_cover"].as_bool(),
                j.origin.clone(),
                j.source.clone(),
                j.hint("title"),
            )
        };
        if let Some(keep) = choice {
            return keep;
        }
        if origin != "library" {
            return false;
        }
        let rel = rel_to(&source, &self.library);
        let old = app
            .library
            .entries()
            .into_iter()
            .find(|e| s(e, "path") == rel)
            .map(|e| s(&e, "title").to_string())
            .filter(|t| !t.is_empty())
            .unwrap_or(tag_title);
        !other_title(&old, s(book, "title"))
    }

    /// "Eigenes Cover behalten" for a job (sent with the pick or the own data).
    pub fn set_keep_cover(&self, id: &str, keep: bool) -> Res<()> {
        let slot = self.need(id)?;
        slot.lock().hints["keep_cover"] = json!(keep);
        Ok(())
    }

    /// The cover the job's files came with (from their folder or embedded), if there is one.
    pub fn own_cover(&self, id: &str) -> Option<Vec<u8>> {
        let slot = self.need(id).ok()?;
        let (path, dest, source) = {
            let j = slot.lock();
            (j.cover.clone()?, j.dest.clone(), PathBuf::from(&j.source))
        };
        if let Ok(data) = std::fs::read(path) {
            return Some(data);
        }
        // the work folder is gone (filed, or cancelled): the picture is where the book is now
        let (folder, file) = match dest.map(PathBuf::from) {
            Some(m4b) => (m4b.parent().map(Path::to_path_buf), Some(m4b)),
            None if source.is_dir() => {
                let first = crate::library::own_audio(&source).first().map(|f| source.join(f));
                (Some(source), first)
            }
            None => (None, Some(source)),
        };
        folder
            .and_then(|f| encoder::find_cover(&f))
            .and_then(|c| std::fs::read(c).ok())
            .or_else(|| media::embedded_cover(&file.filter(|f| f.is_file())?))
    }

    /// The sure match of a correction is the book that is filed in that folder already: the same ASIN – or, for a
    /// book without one, the same title and author.
    fn same_as_filed(&self, app: &Arc<App>, slot: &JobRef, best: &Value) -> bool {
        let (origin, source) = {
            let j = slot.lock();
            (j.origin.clone(), j.source.clone())
        };
        if origin != "library" {
            return false;
        }
        let rel = rel_to(&source, &self.library);
        let Some(entry) = app.library.entries().into_iter().find(|e| s(e, "path") == rel) else {
            return false;
        };
        let (old, new) = (s(&entry, "asin").to_uppercase(), s(best, "asin").to_uppercase());
        if !old.is_empty() || !new.is_empty() {
            return old == new;
        }
        let key = |b: &Value| {
            let first = b["authors"]
                .as_array()
                .and_then(|a| a.first())
                .and_then(Value::as_str)
                .unwrap_or("");
            (
                crate::words::title_words(s(b, "title")).join(" "),
                crate::words::surname(first),
            )
        };
        key(&entry) == key(best) && !key(best).0.is_empty()
    }

    /// Under "Zu prüfen" because nobody has chosen a match yet (not a duplicate or a request that does not fit).
    fn waits_for_match(slot: &JobRef) -> bool {
        let j = slot.lock();
        j.status == "review" && j.matched.is_none() && j.hints["request_conflict"].is_null() && j.duplicate.is_none()
    }

    #[allow(clippy::too_many_arguments)]
    pub fn choose(
        &self,
        app: &Arc<App>,
        id: &str,
        cand_id: &str,
        asin: &str,
        region: &str,
        keep_series: bool,
    ) -> Res<JobRef> {
        let book = self.candidate(app, id, cand_id, asin, region)?;
        let slot = self.need(id)?;
        {
            let mut j = slot.lock();
            let mut matched = strip_match(&book);
            if keep_series && let Some(before) = &j.series_before {
                matched["series"] = before["series"].clone();
                matched["series_position"] = before["series_position"].clone();
                matched["series_asin"] = Value::Null; // it named the hit's series
            }
            j.matched = Some(matched);
            j.by_hand = true;
            j.duplicate = None;
            j.dup_decision = None;
            if let Some(o) = j.hints.as_object_mut() {
                o.remove("own_title");
            }
            let source = if s(&book, "source").is_empty() {
                "audible"
            } else {
                s(&book, "source")
            };
            j.info(&t(
                "Ausgewählt: {title} ({source})",
                &[("title", s(&book, "title")), ("source", source)],
            ));
        }
        self.link_request(app, &slot, &book);
        self.requeue_if_waiting(app, &slot);
        Ok(slot)
    }

    /// The user's own data – on top of a candidate they edited, or of the file tags.
    pub fn manual(&self, app: &Arc<App>, id: &str, data: &Value, base_id: &str) -> Res<JobRef> {
        let slot = self.need(id)?;
        let mut d: Map<String, Value> = EDITABLE
            .iter()
            .filter_map(|k| data.get(*k).map(|v| (k.to_string(), v.clone())))
            .collect();
        for k in ["authors", "narrators", "genres"] {
            if let Some(Value::String(x)) = d.get(k).cloned() {
                d.insert(
                    k.into(),
                    json!(
                        x.split(',')
                            .map(str::trim)
                            .filter(|v| !v.is_empty())
                            .collect::<Vec<_>>()
                    ),
                );
            }
        }
        // nothing nonsensical is filed: a date as JJJJ-MM-TT (or JJJJ-MM, JJJJ), a volume as a number
        if let Some(Value::String(date)) = d.get("release_date") {
            let date = date.trim();
            let ok = date.is_empty()
                || rx::search(rx!(r"^(\d{4})(?:-(\d{2})(?:-(\d{2}))?)?$"), date).is_some_and(|c| {
                    let part = |i: usize| c.get(i).and_then(|m| m.as_str().parse::<u32>().ok());
                    part(2).is_none_or(|m| (1..=12).contains(&m)) && part(3).is_none_or(|d| (1..=31).contains(&d))
                });
            if !ok {
                return Err(PipeError::Refused(t(
                    "Das Erscheinungsdatum muss als JJJJ-MM-TT eingetragen werden, zum Beispiel 2020-12-31",
                    &[],
                )));
            }
        }
        if let Some(Value::String(pos)) = d.get("series_position") {
            let pos = pos.trim();
            if !pos.is_empty() && !rx::is_match(rx!(r"^\d+(?:[.,]\d+)?(?:\s*-\s*\d+(?:[.,]\d+)?)?$"), pos) {
                return Err(PipeError::Refused(t(
                    "Band / Folge muss eine Zahl sein, zum Beispiel 3 oder 2.5",
                    &[],
                )));
            }
        }
        let (base, m4b, hints, name) = {
            let j = slot.lock();
            let base = if base_id.is_empty() {
                None
            } else {
                j.candidates.iter().find(|c| candidate_id(c) == base_id).cloned()
            };
            (base, j.m4b.clone(), j.hints.clone(), j.name.clone())
        };
        let mut book = match &base {
            Some(b) => {
                // the form was prefilled with the candidate: what the user left there is what they want,
                // including fields they emptied (e.g. a wrong series)
                let mut book = b.clone();
                if let Some(o) = book.as_object_mut() {
                    o.remove("match");
                }
                for (k, v) in &d {
                    let list = matches!(k.as_str(), "authors" | "narrators" | "genres");
                    let empty = matches!(v, Value::Null | Value::Bool(false))
                        || v == &json!("")
                        || v == &json!([])
                        || v == &json!(0);
                    book[k] = if !list && empty { Value::Null } else { v.clone() };
                }
                book["source"] = json!(if s(b, "source").is_empty() {
                    "audible"
                } else {
                    s(b, "source")
                });
                book["edited"] = json!(true);
                book
            }
            None => {
                let mut book = match m4b.filter(|m| Path::new(m).exists()) {
                    Some(m) => tagger::read_book(Path::new(&m)),
                    None => json!({}),
                };
                for (k, v) in &d {
                    if !(v.is_null() || v == &json!("") || v == &json!([])) {
                        book[k] = v.clone();
                    }
                }
                // null: the form showed the book's series, and it was emptied – that is an answer, too
                if d.get("series").is_some_and(Value::is_null) {
                    book["series"] = Value::Null;
                    book["series_position"] = Value::Null;
                }
                book["source"] = json!("manual");
                book
            }
        };
        if s(&book, "title").is_empty() {
            let title = hints["title"]
                .as_str()
                .filter(|x| !x.is_empty())
                .map(str::to_string)
                .unwrap_or(name);
            book["title"] = json!(title);
        }
        if book["authors"].as_array().is_none_or(|a| a.is_empty()) && !s(&hints, "author").is_empty() {
            book["authors"] = json!([s(&hints, "author")]);
        }
        {
            let mut j = slot.lock();
            j.matched = Some(book);
            j.by_hand = true;
            j.duplicate = None;
            j.dup_decision = None;
            if let Some(o) = j.hints.as_object_mut() {
                o.remove("own_title");
            }
            let msg = match &base {
                Some(b) => t("Eigene Angaben (auf Basis von {source})", &[("source", s(b, "source"))]),
                None => t("Eigene Angaben", &[]),
            };
            j.info(&msg);
        }
        self.requeue_if_waiting(app, &slot);
        Ok(slot)
    }

    /// "Wrong edition": the filed book is another recording than the one asked for. Its request (if any)
    /// blocks this release and searches on; the book comes back for a correction under its real name.
    pub fn wrong_edition(&self, app: &Arc<App>, id: &str) -> Res<JobRef> {
        let slot = self.need(id)?;
        let taken;
        let (rid, release) = {
            let mut j = slot.lock();
            // (taken back already, and now it turns out to be the wrong one)
            taken = j.taken.is_some() && matches!(j.status.as_str(), "review" | "failed");
            if j.status != "done" && !taken {
                return Err(PipeError::Refused(t(
                    "Nur abgelegte Hörbücher lassen sich korrigieren",
                    &[],
                )));
            }
            let rid = j.hints["request_id"].as_i64();
            // what the request said must not decide again: the book is looked up by its content
            if let Some(h) = j.hints.as_object_mut() {
                h.remove("request_id");
                h.insert("asin".into(), Value::Null);
            }
            (rid, base_name(&j.source))
        };
        let back = if taken { slot } else { self.reopen(app, id)? };
        let why = t("Falsche Fassung (von Hand markiert)", &[]);
        back.say(&why);
        if let Some(rid) = rid {
            app.requests.wrong_edition(app, rid, &release, &why);
            back.say(&t("Anfrage sucht weiter, dieses Release ist gesperrt", &[]));
        }
        Ok(back)
    }

    /// Take a filed book back out of the library to match it again.
    pub fn reopen(&self, app: &Arc<App>, id: &str) -> Res<JobRef> {
        let slot = self.need(id)?;
        {
            let mut j = slot.lock();
            if j.status != "done" {
                return Err(PipeError::Refused(t(
                    "Nur abgelegte Hörbücher lassen sich korrigieren",
                    &[],
                )));
            }
            let dest = j.dest.clone().filter(|d| Path::new(d).is_file());
            let Some(dest) = dest else {
                // moved or replaced since: the book is looked for in the library instead
                let asin = j
                    .matched
                    .as_ref()
                    .map(|m| s(m, "asin").to_uppercase())
                    .unwrap_or_default();
                let was = j.dest.clone().unwrap_or_default();
                drop(j);
                let found = (!asin.is_empty())
                    .then(|| {
                        app.library
                            .entries()
                            .into_iter()
                            .find(|e| s(e, "asin").to_uppercase() == asin)
                    })
                    .flatten()
                    .map(|e| self.library.join(s(&e, "path")))
                    .filter(|p| p.is_dir());
                return match found {
                    Some(folder) => Ok(self.correct(app, &folder, false)),
                    None => Err(PipeError::Refused(t(
                        "Die Datei liegt nicht mehr unter {path}, und in der Bibliothek ist das Hörbuch nicht zu finden. Korrigieren geht auch direkt in der Bibliothek beim Hörbuch.",
                        &[("path", &was)],
                    ))),
                };
            };
            // noted before anything moves: from here on the job is in charge of the only copy
            let folder = Path::new(&dest).parent().unwrap_or(Path::new("")).to_path_buf();
            let rel = crate::library::rel_of(&self.library, &folder);
            j.series_before = series_of(app, &rel);
            j.taken = Some(Taken {
                added: app.library.added_of(&rel),
                times: app.library.times_before(&rel).to_json(),
                matched: j.matched.clone(),
                beside: crate::library::own_only(&self.library, &folder),
                settled: Value::Null,
                dest,
            });
            j.status = "tagging".into();
            j.stage = "finish".into();
            j.m4b = None;
            slot.cancel.store(false, Ordering::SeqCst);
            j.info(&t("Wird aus der Bibliothek geholt …", &[]));
        }
        self.save(app);
        // moved without the job's lock: across disks this copies for minutes, and every page asks for the job
        if let Err(e) = self.fetch(app, &slot) {
            let (id, dest) = {
                let mut j = slot.lock();
                let dest = j.taken.as_ref().map(|t| t.dest.clone()).unwrap_or_default();
                j.status = "done".into();
                // gone from the library all the same (a copy that could not be removed whole): the job keeps it
                if Path::new(&dest).is_file() || !self.job_work(&j.id).join("book.m4b").is_file() {
                    j.taken = None;
                }
                (j.id.clone(), dest)
            };
            if Path::new(&dest).is_file() {
                self.drop_only_copy(&id);
                self.cleanup_work(&id);
            }
            self.save(app);
            return Err(e);
        }
        if slot.cancel.load(Ordering::SeqCst) {
            self.put_back(app, &slot)?;
        }
        self.save(app);
        Ok(slot)
    }

    /// Move the noted book of `slot` (`taken`) into its work folder.
    fn fetch(&self, app: &Arc<App>, slot: &JobRef) -> Res<()> {
        let _g = self.file_guard();
        let (id, taken) = {
            let j = slot.lock();
            (j.id.clone(), j.taken.clone().unwrap_or_default())
        };
        let dest = PathBuf::from(&taken.dest);
        let work = self.job_work(&id);
        std::fs::create_dir_all(&work)?;
        std::fs::write(work.join(ONLY_COPY), taken.dest.as_bytes())?;
        move_path(&dest, &work.join("book.m4b"))?;
        self.fetched(app, slot);
        Ok(())
    }

    /// The M4B is in the work folder: its sidecars follow, the job waits for the right match.
    fn fetched(&self, app: &Arc<App>, slot: &JobRef) {
        let (id, taken) = {
            let j = slot.lock();
            (j.id.clone(), j.taken.clone().unwrap_or_default())
        };
        let dest = PathBuf::from(&taken.dest);
        let folder = dest.parent().unwrap_or(Path::new("")).to_path_buf();
        let work = self.job_work(&id);
        for name in SIDECARS {
            let p = folder.join(name);
            if p.is_file() {
                let _ = move_path(&p, &work.join("taken").join(name));
            }
        }
        remove_empty_parents(&folder, &self.library);
        app.library.remove(&dest);
        // what belongs to this book and not to its place goes with it: another one may be filed there meanwhile
        let rel = crate::library::rel_of(&self.library, &folder);
        app.library.forget_held(&rel);
        let settled = app.health.take_settled(&app.db, &rel);
        let mut j = slot.lock();
        if let Some(taken) = j.taken.as_mut().filter(|_| !settled.is_null()) {
            taken.settled = settled;
        }
        j.m4b = Some(work.join("book.m4b").display().to_string());
        j.dest = None;
        j.matched = None;
        j.by_hand = false;
        j.duplicate = None;
        j.dup_decision = None;
        j.error = None;
        j.status = "review".into();
        j.info(&t("Zur Korrektur aus der Bibliothek geholt", &[]));
    }

    /// A book that was taken back goes into the library again as it was: its place, sidecars, dates. Never over
    /// anything: is the place taken meanwhile, it goes into a folder of its own beside it. Ok(false): the job has no
    /// such book. On an error the job keeps it.
    fn put_back(&self, app: &Arc<App>, slot: &JobRef) -> Res<bool> {
        if slot.lock().taken.is_none() {
            return Ok(false);
        }
        // one at a time, and never while another book is being filed: it may be on its way to the same place
        let _g = self.file_guard();
        let (id, taken) = {
            let j = slot.lock();
            let Some(taken) = j.taken.clone() else {
                return Ok(false);
            };
            (j.id.clone(), taken)
        };
        let work = self.job_work(&id);
        let m4b = work.join("book.m4b");
        let mut target = PathBuf::from(&taken.dest);
        let old = target.parent().unwrap_or(Path::new("")).to_path_buf();
        let mut elsewhere = false;
        if m4b.is_file() {
            if !app.library.reachable() {
                return Err(PipeError::Refused(t("Die Bibliothek ist gerade nicht erreichbar", &[])));
            }
            let others = crate::library::own_only(&self.library, &old)
                .iter()
                .any(|f| !taken.beside.contains(f));
            if target.exists() || others {
                let name = base_name(&taken.dest);
                target = filing::unique_folder(&old).join(name);
                elsewhere = true;
            }
            move_path(&m4b, &target)?;
        } else if !target.is_file() {
            return Err(PipeError::Failed(t(
                "Die Datei des Hörbuchs ist nicht mehr da: {path}",
                &[("path", &m4b.display().to_string())],
            )));
        }
        let folder = target.parent().unwrap_or(Path::new("")).to_path_buf();
        for name in SIDECARS {
            let (from, to) = (work.join("taken").join(name), folder.join(name));
            if from.is_file() && !to.exists() {
                let _ = move_path(&from, &to);
            }
        }
        let rel = crate::library::rel_of(&self.library, &folder);
        app.library.put_back_times(&rel, media::Times::from_json(&taken.times));
        app.library.refresh(&rel);
        if let Some(added) = taken.added {
            app.library.keep_added(&rel, added);
        }
        app.health.give_settled(&app.db, &rel, &taken.settled, elsewhere);
        app.health.recheck(app, &rel);
        {
            let mut j = slot.lock();
            let shown = rel_to(&target.display().to_string(), &self.library);
            let msg = if elsewhere {
                t(
                    "Der alte Platz ist belegt – zurückgelegt unter {path}",
                    &[("path", &shown)],
                )
            } else {
                t("Zurück in der Bibliothek: {path}", &[("path", &shown)])
            };
            j.taken = None;
            j.m4b = None;
            j.matched = taken.matched;
            j.duplicate = None;
            j.dup_decision = None;
            j.error = None;
            j.dest = Some(target.display().to_string());
            j.status = "done".into();
            j.stage = "finish".into();
            if elsewhere {
                text::warn(&j.name, &msg);
            }
            j.say(&msg, Some(1.0), "info");
        }
        self.drop_only_copy(&id);
        self.cleanup_work(&id);
        Ok(true)
    }

    /// The book left the work folder for the library: the folder may go like any other.
    fn drop_only_copy(&self, id: &str) {
        let _ = std::fs::remove_file(self.job_work(id).join(ONLY_COPY));
    }

    /// Put the book back, or keep it in the job and say why.
    fn put_back_or_keep(&self, app: &Arc<App>, slot: &JobRef) {
        if let Err(e) = self.put_back(app, slot) {
            let mut j = slot.lock();
            let msg = t("Zurücklegen fehlgeschlagen: {error}", &[("error", &e.to_string())]);
            j.say(&msg, None, "error");
            j.error = Some(msg);
            j.status = "failed".into();
        }
    }

    /// {kbps, duration, size, files} of a book file or folder – what one hears, averaged over all its audio.
    pub fn quality_of(path: &Path) -> Value {
        if !path.exists() {
            return Value::Null;
        }
        let files: Vec<PathBuf> = if path.is_dir() {
            media::collect_audio(path).into_iter().map(|f| path.join(f)).collect()
        } else {
            vec![path.to_path_buf()]
        };
        let (mut size, mut duration) = (0.0f64, 0.0f64);
        for f in files.iter().take(500) {
            let Ok(m) = std::fs::metadata(f) else { continue };
            size += m.len() as f64;
            duration += probe_cached(f)["duration"].as_f64().unwrap_or(0.0);
        }
        if files.is_empty() || duration == 0.0 {
            return Value::Null;
        }
        json!({"kbps": releases::py_round(size * 8.0 / 1000.0 / duration), "duration": releases::py_round(duration), "size": size as i64, "files": files.len()})
    }

    /// The book is already in the library: keep both, replace the old one, or drop the new one.
    pub fn resolve_duplicate(&self, app: &Arc<App>, id: &str, action: &str) -> Res<JobRef> {
        let slot = self.need(id)?;
        text::debug("Hörbücher", &format!("Konflikt mit der Bibliothek: {action} für {id}"));
        if !matches!(action, "keep" | "keep_named" | "replace" | "discard") {
            return Err(PipeError::Refused(t("Unbekannte Aktion", &[])));
        }
        let dup =
            slot.lock().duplicate.clone().ok_or_else(|| {
                PipeError::Refused(t("Für dieses Hörbuch gibt es keinen Treffer in der Bibliothek", &[]))
            })?;
        if action == "discard" && self.put_back(app, &slot)? {
            self.save(app);
            return Ok(slot);
        }
        if action == "discard" {
            // the one in the library may be gone meanwhile – then this is the last copy. Two copies of one book can also
            // name each other: looked at and deleted in one step
            let of_library = slot.lock().origin == "library";
            let _g = of_library.then(|| self.file_guard());
            if !app.library.reachable() {
                return Err(PipeError::Refused(t("Die Bibliothek ist gerade nicht erreichbar", &[])));
            }
            if crate::library::own_audio(&self.library.join(s(&dup, "path"))).is_empty() {
                let msg = t(
                    "Nicht verworfen: {path} ist nicht mehr in der Bibliothek – wird neu geprüft",
                    &[("path", s(&dup, "path"))],
                );
                {
                    let mut j = slot.lock();
                    j.duplicate = None;
                    j.dup_decision = None;
                    j.status = "queued".into();
                    j.info(&msg);
                }
                self.save(app);
                self.schedule(app, &slot);
                return Err(PipeError::Refused(msg));
            }
            self.dispose_source(app, &slot, &app.settings());
            let (origin, source) = {
                let mut j = slot.lock();
                self.cleanup_work(&j.id);
                j.m4b = None;
                j.status = "cancelled".into();
                j.info(&t(
                    "Verworfen – schon in der Bibliothek: {path}",
                    &[("path", s(&dup, "path"))],
                ));
                if j.origin == "inbox" && !Path::new(&j.source).exists() {
                    j.hints["source_moved"] = json!(true); // the name is free again for a new drop
                }
                (j.origin.clone(), j.source.clone())
            };
            if origin == "library" {
                // a book of the library that is there a second time: its old copy (the MP3s) is what goes – else it
                // stays "not an M4B" and comes back to the gentle conversion after every start
                let rel = rel_to(&source, &real(&self.library));
                let kept = s(&dup, "path");
                let inside = kept == rel || kept.starts_with(&format!("{}/", rel.trim_end_matches('/')));
                // a reading next to a radio play (or another narrator) is another edition, never a double
                let other = app
                    .library
                    .entry(&rel)
                    .zip(app.library.entry(kept))
                    .is_some_and(|(own, kept)| crate::library::other_edition(&own, &kept));
                let result = if inside || rel.is_empty() {
                    Err(PipeError::Refused(t(
                        "das vorhandene Hörbuch liegt im selben Ordner",
                        &[],
                    )))
                } else if other {
                    Err(PipeError::Refused(t(
                        "sieht nach einer anderen Fassung aus (Hörspiel oder andere Sprecher)",
                        &[],
                    )))
                } else {
                    self.delete_locked(app, &rel)
                };
                let msg = match result {
                    Ok(shown) => t("Doppel aus der Bibliothek entfernt: {path}", &[("path", &shown)]),
                    Err(e) => t("Doppel blieb in der Bibliothek: {error}", &[("error", &e.to_string())]),
                };
                slot.say(&msg);
            }
            self.save(app);
            return Ok(slot);
        }
        if action == "keep_named" {
            // another work under the same short title: filed under the title with the folder's missing part
            let title = s(&dup, "own_title").to_string();
            if title.is_empty() {
                return Err(PipeError::Refused(t("Kein eigener Titel bekannt", &[])));
            }
            let mut j = slot.lock();
            if let Some(m) = j.matched.as_mut() {
                m["title"] = json!(title);
                m["asin"] = Value::Null; // the shop's book is the other one
            }
            j.hints["own_title"] = json!(title); // also when the details are read from the tags again
            j.duplicate = None;
            j.dup_decision = None;
            j.info(&t("Als eigenes Hörbuch: „{title}“", &[("title", &title)]));
            drop(j);
            self.requeue_if_waiting(app, &slot);
            return Ok(slot);
        }
        {
            let mut j = slot.lock();
            j.dup_decision = Some(action.into());
            let msg = if action == "keep" {
                t("Trotzdem ablegen (zusätzlich)", &[])
            } else {
                t("Ersetzt {path}", &[("path", s(&dup, "path"))])
            };
            j.info(&msg);
        }
        self.requeue_if_waiting(app, &slot);
        Ok(slot)
    }

    /// A job with a filing still to be put right keeps its note: it is all that says where the old files are.
    fn not_pending(job: &Job) -> Res<()> {
        if job.status == "queued" && job.filing.is_some() {
            return Err(PipeError::Refused(t("Wartet, bis die Bibliothek erreichbar ist", &[])));
        }
        Ok(())
    }

    /// Back into the queue; the answer is the job as queued (a worker may pick it up at once).
    pub fn retry(&self, app: &Arc<App>, id: &str) -> Res<Value> {
        let slot = self.need(id)?;
        let queued = {
            let mut j = slot.lock();
            // also a book waiting for a look that is not converted yet: its folder read again (after removing a
            // copy or a broken file)
            let unread = j.status == "review" && j.m4b.is_none() && j.duplicate.is_none();
            if !matches!(j.status.as_str(), "failed" | "cancelled") && !unread {
                return Ok(j.to_dict(false));
            }
            j.alert = None;
            if j.taken.is_some() {
                // the M4B is all there is: filed again, never read anew
                j.stage = "finish".into();
                j.m4b = Some(self.job_work(&j.id).join("book.m4b").display().to_string());
                j.error = None;
                if j.matched.is_none() {
                    // it could not be put back, and nobody has said yet what it is
                    j.status = "review".into();
                    j.info(&t("Bitte Treffer auswählen", &[]));
                    let waiting = j.to_dict(false);
                    drop(j);
                    self.save(app);
                    return Ok(waiting);
                }
                j.status = "queued".into();
                j.info(&t("Erneut eingereiht", &[]));
                let queued = j.to_dict(false);
                drop(j);
                self.save(app);
                self.schedule(app, &slot);
                return Ok(queued);
            }
            let failed = j.dest.clone().filter(|d| j.origin == "inbox" && Path::new(d).exists());
            if let Some(failed) = failed {
                let back = self.inbox.join(&j.rel);
                if !back.exists() {
                    move_path(Path::new(&failed), &back)?;
                    remove_empty_parents(Path::new(&failed).parent().unwrap_or(Path::new("")), &self.inbox);
                    let note = back.join("FEHLER.txt");
                    if note.is_file() {
                        let _ = std::fs::remove_file(note);
                    }
                }
                j.source = back.display().to_string();
                j.dest = None;
            }
            j.status = "queued".into();
            j.error = None;
            j.progress = 0.0;
            j.stage = "prepare".into();
            j.m4b = None;
            j.info(&t("Erneut eingereiht", &[]));
            j.to_dict(false)
        };
        self.save(app);
        self.schedule(app, &slot);
        Ok(queued)
    }

    /// Hörwerk stops (docker stop): running ffmpeg ends now, its job goes back to the queue (not cancelled).
    pub fn shutdown(&self) {
        self.stopping.store(true, Ordering::SeqCst);
        for slot in self.all() {
            if let Some(r) = slot.runner.lock().unwrap_or_else(|p| p.into_inner()).as_ref() {
                r.kill();
            }
        }
        self.wake.notify_all();
    }

    pub fn cancel(&self, app: &Arc<App>, id: &str) -> Res<JobRef> {
        let slot = self.need(id)?;
        Self::not_pending(&slot.lock())?;
        let (discard, taken) = {
            // under the job's lock: a worker taking the job up right now resets the flag under it, too
            let mut j = slot.lock();
            slot.cancel.store(true, Ordering::SeqCst);
            if let Some(r) = slot.runner.lock().unwrap_or_else(|p| p.into_inner()).as_ref() {
                r.kill();
            }
            // (failed: a book that could not be put back is tried again)
            let waiting =
                matches!(j.status.as_str(), "queued" | "review") || (j.status == "failed" && j.taken.is_some());
            if waiting {
                j.status = "cancelled".into();
                j.info(&t("Abgebrochen", &[]));
                if j.taken.is_none() {
                    self.cleanup_work(&j.id);
                }
                (j.hints["discard"] == true, j.taken.is_some())
            } else {
                (false, false)
            }
        };
        if taken {
            self.put_back_or_keep(app, &slot); // (what lies at its source now is somebody else's)
        } else if discard {
            self.discard_source(app, &slot);
        }
        app.engine.discard(id);
        self.save(app);
        Ok(slot)
    }

    pub fn remove(&self, app: &Arc<App>, id: &str) -> Res<()> {
        let slot = self.need(id)?;
        Self::not_pending(&slot.lock())?;
        if ACTIVE.contains(&slot.lock().status.as_str()) {
            return Err(PipeError::Refused(t("Läuft noch – erst abbrechen", &[])));
        }
        self.put_back(app, &slot)?;
        self.cleanup_work(id);
        self.list().retain(|x| !Arc::ptr_eq(x, &slot));
        app.engine.discard(id);
        self.save(app);
        Ok(())
    }

    /// The top-level inbox entry this job came from – only that may be deleted or ignored.
    fn inbox_entry(&self, job: &Job) -> Res<PathBuf> {
        if job.origin != "inbox" || self.inbox.as_os_str().is_empty() {
            return Err(PipeError::Refused(t("Nur für Einträge aus dem Eingang", &[])));
        }
        let src = Path::new(&job.source);
        let r = real(src);
        if r.parent() != Some(self.inbox.as_path())
            || std::fs::symlink_metadata(src).is_ok_and(|m| m.file_type().is_symlink())
        {
            return Err(PipeError::Refused(t(
                "Teil eines größeren Downloads – bitte den ganzen Ordner im Eingang löschen",
                &[],
            )));
        }
        Ok(r)
    }

    /// Delete the download itself (folder or file) from the inbox – and its entry. Returns the name.
    pub fn delete_from_inbox(&self, app: &Arc<App>, id: &str) -> Res<String> {
        let slot = self.need(id)?;
        if slot.lock().taken.is_some() {
            // the job holds a book of the library, nothing of the inbox is its own: the book goes back
            let name = slot.lock().name.clone();
            self.remove(app, id)?;
            return Ok(name);
        }
        let (path, failed_copy) = {
            let j = slot.lock();
            if ACTIVE.contains(&j.status.as_str()) {
                return Err(PipeError::Refused(t("Läuft noch – erst abbrechen", &[])));
            }
            // a failed download has moved to _failed: that is where its files are
            let moved = j
                .dest
                .as_deref()
                .map(|d| real(Path::new(d)))
                .filter(|d| j.status == "failed" && d.starts_with(self.inbox.join("_failed")) && d.exists());
            (self.inbox_entry(&j)?, moved)
        };
        if let Some(moved) = failed_copy {
            if moved.is_dir() {
                std::fs::remove_dir_all(&moved)?;
            } else {
                std::fs::remove_file(&moved)?;
            }
        }
        let gone: Vec<JobRef> = self
            .all()
            .into_iter()
            .filter(|x| {
                let j = x.lock();
                j.origin == "inbox" && real(Path::new(&j.source)) == path
            })
            .collect();
        let asked: Vec<i64> = gone.iter().filter_map(waiting_request).collect();
        if path.is_dir() {
            std::fs::remove_dir_all(&path)?;
        } else if path.exists() {
            std::fs::remove_file(&path)?;
        }
        for g in &gone {
            self.put_back_or_keep(app, g);
            let gid = g.id();
            self.cleanup_work(&gid);
            self.list().retain(|x| !Arc::ptr_eq(x, g));
            app.engine.discard(&gid);
        }
        self.watch.lock().unwrap_or_else(|p| p.into_inner()).seen.remove(&path);
        self.save(app);
        let name = base_name(&path.display().to_string());
        text::info(&name, &t("Aus dem Eingang gelöscht", &[]));
        for rid in asked {
            app.requests
                .reject_download(app, rid, &name, &t("Download von Hand aus dem Eingang gelöscht", &[]));
        }
        Ok(name)
    }

    pub fn ignored(&self, app: &App) -> Map<String, Value> {
        app.db
            .get("inbox_ignored")
            .and_then(|v| v.as_object().cloned())
            .unwrap_or_default()
    }

    /// Leave the download where it is, but never pick it up again (until un-ignored).
    pub fn ignore(&self, app: &Arc<App>, id: &str) -> Res<String> {
        let slot = self.need(id)?;
        if slot.lock().taken.is_some() {
            // as for "delete": no download is this job's – the book goes back, nothing is ignored
            let name = slot.lock().name.clone();
            self.remove(app, id)?;
            return Ok(name);
        }
        let name = {
            let j = slot.lock();
            if ACTIVE.contains(&j.status.as_str()) {
                return Err(PipeError::Refused(t("Läuft noch – erst abbrechen", &[])));
            }
            base_name(&self.inbox_entry(&j)?.display().to_string())
        };
        let asked = waiting_request(&slot);
        let mut ig = self.ignored(app);
        ig.insert(name.clone(), json!(now()));
        let _ = app.db.put("inbox_ignored", &Value::Object(ig));
        self.remove(app, id)?;
        text::info(&name, &t("Wird im Eingang ignoriert", &[]));
        if let Some(rid) = asked {
            app.requests
                .reject_download(app, rid, &name, &t("Download von Hand im Eingang ignoriert", &[]));
        }
        Ok(name)
    }

    /// Pick an ignored download up again (or all of them).
    pub fn unignore(&self, app: &App, name: &str) -> usize {
        let ig = self.ignored(app);
        let keep: Map<String, Value> = if name.is_empty() {
            Map::new()
        } else {
            ig.iter()
                .filter(|(k, _)| *k != name)
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect()
        };
        let _ = app.db.put("inbox_ignored", &Value::Object(keep.clone()));
        self.scan_now();
        ig.len() - keep.len()
    }

    pub fn clear_finished(&self, app: &App) {
        self.list().retain(|j| j.lock().status != "done");
        self.save(app);
    }

    /// Inbox entries that already have a job (cancelled ones stay known until removed, unless their folder was put
    /// away: a discarded duplicate) – or are ignored.
    fn known(&self, app: &App, path: &Path) -> bool {
        if path.parent() == Some(self.inbox.as_path())
            && self.ignored(app).contains_key(&base_name(&path.display().to_string()))
        {
            return true;
        }
        let p = path.display().to_string();
        self.all().iter().any(|x| {
            let j = x.lock();
            let moved = j.status == "cancelled" && j.hints["source_moved"] == true;
            j.status != "done"
                && !moved
                && j.taken.is_none()
                && j.origin == "inbox"
                && (j.source == p || j.source.starts_with(&format!("{p}/")))
        })
    }

    // -- the inbox watcher -----------------------------------------------------------------------
    pub fn scanner(&self, app: &Arc<App>) {
        while !self.stopping.load(Ordering::SeqCst) {
            let s = app.settings();
            let interval = s
                .get("ab_scan_interval")
                .and_then(|v| v.as_i64())
                .filter(|i| *i != 0)
                .unwrap_or(60)
                .max(10) as f64;
            self.recover_pending(app);
            if sbool(&s, "ab_watch", false) && !self.inbox.as_os_str().is_empty() {
                self.scan_once(app, settle_secs(&s));
            }
            // wake up when the next waiting download counts as complete, not a whole interval later
            let mut watch = self.watch.lock().unwrap_or_else(|p| p.into_inner());
            let due = watch
                .ready_at
                .values()
                .map(|at| (at - now() + 1.0).max(1.0))
                .fold(interval, f64::min);
            if !watch.force {
                watch = self
                    .wake
                    .wait_timeout(watch, Duration::from_secs_f64(due))
                    .unwrap_or_else(|p| p.into_inner())
                    .0;
            }
            watch.force = false;
        }
    }

    /// One pass over the inbox; queues every entry that has been quiet for `settle` seconds.
    pub fn scan_once(&self, app: &Arc<App>, settle: i64) -> Vec<JobRef> {
        *self.last_scan.lock().unwrap_or_else(|p| p.into_inner()) = Some(now());
        if !self.inbox.is_dir() {
            self.note(ScanNote::NoInbox);
            return Vec::new();
        }
        // a name stored in an old code page is shown in its UTF-8 spelling, but found on disk by its own bytes
        let mut names: Vec<(String, PathBuf)> = match std::fs::read_dir(&self.inbox) {
            Ok(rd) => rd
                .flatten()
                .map(|e| (crate::charset::name(&e.file_name()), e.path()))
                .collect(),
            Err(e) => {
                // e.g. no read permission (PUID/PGID): shown on the page instead of an empty inbox
                self.note(ScanNote::Failed(e.to_string()));
                return Vec::new();
            }
        };
        names.sort_by_cached_key(|(n, _)| natural_key(n));
        let mut added = Vec::new();
        let mut present: HashSet<PathBuf> = HashSet::new();
        for (name, path) in names {
            if !visible(&name) {
                continue;
            }
            if std::fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_symlink()) {
                continue; // never follow links out of the inbox
            }
            present.insert(path.clone());
            if self.known(app, &path) || self.still_left(app, &path) {
                continue;
            }
            let Some(sig) = signature(&path) else {
                self.watch.lock().unwrap_or_else(|p| p.into_inner()).seen.remove(&path); // still downloading
                continue;
            };
            if sig.0 == 0 {
                continue;
            }
            let grab = settle != 0 && app.usenet.hint_for(&name).is_some();
            let mut wait = if grab { settle.min(GRAB_SETTLE) } else { settle };
            let mut watch = self.watch.lock().unwrap_or_else(|p| p.into_inner());
            if watch.complete.contains(&name) {
                wait = 0;
            }
            let prev = watch.seen.get(&path).cloned();
            if prev.is_none() {
                let msg = if wait != 0 {
                    t(
                        "Neu im Eingang – wird verarbeitet, sobald {n} s lang nichts mehr geschrieben wurde",
                        &[("n", &wait.to_string())],
                    )
                } else {
                    t("Neu im Eingang – wird jetzt verarbeitet", &[])
                };
                text::info(&name, &msg);
            }
            if prev.is_none_or(|p| p.0 != sig) {
                watch.seen.insert(path.clone(), (sig, now()));
                watch.ready_at.insert(path.clone(), now() + wait as f64);
                if wait > 0 {
                    continue;
                }
            }
            let quiet_since = sig.2.max(watch.seen[&path].1);
            watch.ready_at.insert(path.clone(), quiet_since + wait as f64);
            if wait > 0 && now() - quiet_since < wait as f64 {
                continue;
            }
            drop(watch);
            // names in an old code page get their UTF-8 spelling first: every later step finds the files by name
            let (path, renamed) = crate::charset::utf8_names(&path);
            if !renamed.is_empty() {
                text::info(&name, &renamed_note(&renamed));
            }
            let mut units = book_units(&path);
            units.retain(|u| !self.still_left(app, u));
            if units.is_empty() {
                continue;
            }
            added.extend(self.add_units(app, &path, &units));
            let mut watch = self.watch.lock().unwrap_or_else(|p| p.into_inner());
            watch.complete.remove(&name);
            watch.seen.remove(&path);
            watch.ready_at.remove(&path);
        }
        {
            let mut watch = self.watch.lock().unwrap_or_else(|p| p.into_inner());
            let gone: Vec<PathBuf> = watch.seen.keys().filter(|p| !present.contains(*p)).cloned().collect();
            for p in gone {
                watch.seen.remove(&p);
                watch.ready_at.remove(&p);
            }
        }
        let ig = self.ignored(app);
        if !ig.is_empty() && ig.keys().any(|n| !present.contains(&self.inbox.join(n))) {
            // deleted by hand meanwhile: no need to remember it
            let keep: Map<String, Value> = ig
                .into_iter()
                .filter(|(n, _)| present.contains(&self.inbox.join(n)))
                .collect();
            let _ = app.db.put("inbox_ignored", &Value::Object(keep));
        }
        self.note(ScanNote::Added(added.len()));
        app.publish("audiobooks");
        added
    }

    /// Jobs for one inbox entry; a download with several volumes becomes one job per volume – only the chosen
    /// volumes, and (without a choice) none that are already owned.
    fn add_units(&self, app: &Arc<App>, path: &Path, units: &[PathBuf]) -> Vec<JobRef> {
        if units == [path.to_path_buf()] {
            return vec![self.add(app, path, "inbox", None, false, None)];
        }
        let name = base_name(&path.display().to_string());
        let info = packs::pack_info(&name).unwrap_or(json!({}));
        let grab = app.usenet.hint_for(&name).unwrap_or(json!({}));
        let chosen: Option<Vec<i64>> = grab["volumes"]
            .as_array()
            .map(|a| a.iter().filter_map(Value::as_i64).collect());
        let author = [s(&info, "author"), s(&grab, "author")]
            .into_iter()
            .find(|x| !x.is_empty())
            .unwrap_or("")
            .to_string();
        let series = s(&info, "series").to_string();
        let owned = if series.is_empty() {
            Default::default()
        } else {
            app.library.series_owned(&series, &author)
        };
        let settings = app.settings();
        let mut jobs = Vec::new();
        for u in units {
            let vol = packs::volume_of(&base_name(&u.display().to_string()), Some(&info));
            if let (Some(c), Some(v)) = (&chosen, vol)
                && !c.contains(&v)
            {
                text::info(
                    &name,
                    &t("Band {n} nicht ausgewählt – übersprungen", &[("n", &v.to_string())]),
                );
                self.dispose_path(app, u, &settings);
                continue;
            }
            if chosen.is_none()
                && let Some(v) = vol
                && let Some(where_) = owned.get(&v)
            {
                text::info(
                    &name,
                    &t(
                        "Band {n} ist schon in der Bibliothek ({where}) – übersprungen",
                        &[("n", &v.to_string()), ("where", where_)],
                    ),
                );
                self.dispose_path(app, u, &settings);
                continue;
            }
            let pack =
                json!({"name": name, "volume": vol, "series": series, "author": author, "chosen": chosen.is_some()});
            jobs.push(self.add(app, u, "inbox", None, false, Some(pack)));
        }
        jobs
    }

    // -- running a stage -----------------------------------------------------------------------------
    /// Run the job's current stage (called by an engine worker).
    pub fn step(&self, app: &Arc<App>, slot: &JobRef) {
        // lock order: the list first and alone, then the job – `add` looks into the jobs while it holds the
        // list, so asking for the list with a job locked would let the two wait for each other forever
        let listed = self.list().iter().any(|x| Arc::ptr_eq(x, slot));
        let stage = {
            let mut j = slot.lock();
            if j.status != "queued" || !listed {
                return; // cancelled or removed while waiting
            }
            slot.cancel.store(false, Ordering::SeqCst);
            j.status = stage_status(&j.stage).into();
            j.stage.clone()
        };
        self.save(app);
        let started = std::time::Instant::now();
        text::debug(&slot.label, &format!("Schritt „{stage}“ beginnt"));
        // (a bug that panics fails this job, with a word in the log – it does not leave it "running" for ever)
        let run = || match stage.as_str() {
            "prepare" => (|| {
                self.prepare(app, slot)?;
                if let Some(why) = self.manual_doubt(app, slot) {
                    // a metadata.json beside the files (Audiobookshelf's, or an old one) that describes another book
                    let mut j = slot.lock();
                    let src = j
                        .matched
                        .as_ref()
                        .map(|m| s(m, "source").to_string())
                        .unwrap_or_default();
                    j.matched = None;
                    j.info(&t(
                        "Angaben aus {source} passen nicht zu den Dateien: {why} – suche selbst",
                        &[("source", &src), ("why", &why)],
                    ));
                }
                if slot.lock().matched.is_none() {
                    self.do_match(app, slot);
                }
                if slot.lock().status == "done" {
                    return Ok(()); // a correction that changes nothing: the files stay where they are
                }
                if slot.cancel.load(Ordering::SeqCst) {
                    return Err(PipeError::Cancelled); // stopped (or a wrong download) while it was being recognised
                }
                if !self.skip_owned_volume(app, slot) {
                    let mut j = slot.lock();
                    j.stage = "convert".into();
                    if j.matched.is_none() {
                        // not sure what it is: a person decides first – nothing is converted for a book nobody wants
                        j.status = "review".into();
                        let msg = if j.candidates.is_empty() {
                            t("Kein Treffer – bitte suchen oder Angaben eintragen", &[])
                        } else {
                            t("Bitte Treffer auswählen – umgewandelt wird erst danach", &[])
                        };
                        j.info(&msg);
                    } else {
                        j.status = "queued".into();
                    }
                }
                Ok(())
            })(),
            "convert" => (|| {
                self.convert(app, slot)?;
                let mut j = slot.lock();
                j.stage = "finish".into();
                if j.matched.is_none() {
                    j.status = "review".into();
                    let msg = if j.candidates.is_empty() {
                        t("Kein Treffer – bitte suchen oder Angaben eintragen", &[])
                    } else {
                        t("Bitte Treffer auswählen", &[])
                    };
                    j.info(&msg);
                } else {
                    j.status = "queued".into();
                }
                Ok(())
            })(),
            _ => {
                let _g = self.file_guard();
                self.finish(app, slot)
            }
        };
        let result: Res<()> = std::panic::catch_unwind(std::panic::AssertUnwindSafe(run)).unwrap_or_else(|_| {
            Err(PipeError::Failed(t(
                "Interner Fehler – Einzelheiten stehen im Protokoll",
                &[],
            )))
        });
        let stopping = self.stopping.load(Ordering::SeqCst) && !slot.cancel.load(Ordering::SeqCst);
        // "Abbrechen" while a stage ran that cannot be interrupted: it ends, but nothing comes after it
        let result = match result {
            Ok(()) if slot.cancel.load(Ordering::SeqCst) => {
                let mut j = slot.lock();
                if j.status == "done" {
                    // filed already: saying "cancelled" would hide where the book is
                    j.info(&t("Zum Abbrechen zu spät – das Hörbuch ist schon abgelegt", &[]));
                    Ok(())
                } else {
                    Err(PipeError::Cancelled)
                }
            }
            other => other,
        };
        match result {
            Ok(()) => {}
            Err(_) if stopping => {
                // Hörwerk shuts down: the step runs again after the next start
                let mut j = slot.lock();
                j.status = "queued".into();
                j.info(&t(
                    "Beim Beenden unterbrochen – geht nach dem nächsten Start weiter",
                    &[],
                ));
            }
            Err(e) if matches!(e, PipeError::Cancelled) || slot.cancel.load(Ordering::SeqCst) => {
                let (discard, taken) = {
                    let mut j = slot.lock();
                    j.status = "cancelled".into();
                    j.info(&t("Abgebrochen", &[]));
                    if j.taken.is_none() {
                        self.cleanup_work(&j.id);
                    }
                    (j.hints["discard"] == true, j.taken.is_some())
                };
                if taken {
                    self.put_back_or_keep(app, slot);
                } else if discard {
                    self.discard_source(app, slot);
                }
            }
            Err(e) => self.fail(app, slot, &e.to_string()),
        }
        *slot.runner.lock().unwrap_or_else(|p| p.into_inner()) = None;
        self.save(app);
        let status = slot.lock().status.clone();
        text::debug(
            &slot.label,
            &format!(
                "Schritt „{stage}“ fertig nach {:.1} s – Status {status}",
                started.elapsed().as_secs_f64()
            ),
        );
        if matches!(status.as_str(), "done" | "review" | "failed") {
            book_event(app, slot);
        }
        self.schedule(app, slot);
    }

    fn prepare(&self, app: &Arc<App>, slot: &JobRef) -> Res<()> {
        let (source, rename, names, name, origin, rel, pack) = {
            let j = slot.lock();
            (
                PathBuf::from(&j.source),
                j.rename_files,
                j.chapter_names.clone(),
                j.name.clone(),
                j.origin.clone(),
                j.rel.clone(),
                j.pack.clone(),
            )
        };
        // names copied from a Mac spell "ä" as "a" + "¨": the same letter for every search and comparison
        let (name, rel) = (crate::charset::nfc(&name), crate::charset::nfc(&rel));
        if !source.exists() {
            return Err(PipeError::Failed(t(
                "Quelle nicht mehr vorhanden: {path}",
                &[("path", &source.display().to_string())],
            )));
        }
        {
            let mut j = slot.lock();
            j.status = "matching".into();
            j.say(&t("Lese Dateien …", &[]), Some(0.0), "info");
        }
        if source.is_dir() {
            restore_renames(&source);
        }
        let (folder, mut files) = if source.is_file() {
            (
                source.parent().unwrap_or(Path::new("")).to_path_buf(),
                vec![base_name(&source.display().to_string())],
            )
        } else if origin == "library" {
            // a book of the library is its own files only, when other books lie in its folder
            (source.clone(), app.library.book_audio(&source))
        } else {
            (source.clone(), media::collect_audio(&source))
        };
        if files.is_empty() {
            return Err(PipeError::Failed(
                if origin == "library" && app.library.shares_folder(&source) {
                    several_books()
                } else {
                    t("Keine Audiodateien gefunden", &[])
                },
            ));
        }
        if rename && names.as_ref().is_some_and(|n| n.len() == files.len()) {
            files = rename_tracks(&folder, &files, names.as_deref().unwrap_or(&[]))?;
            let mut j = slot.lock();
            j.rename_files = false; // done – a retry must not rename again
            let msg = if files.len() == 1 {
                t("1 Track umbenannt", &[])
            } else {
                t("{n} Tracks umbenannt", &[("n", &files.len().to_string())])
            };
            j.info(&msg);
        }
        // the same recording twice in the folder (a copy beside the original): taken once – merged, the book
        // would play twice (and be twice as long as any shop's edition)
        let dups = media::duplicates(&folder, &files);
        files.retain(|f| !dups.iter().any(|(c, _)| c == f));
        for n in skip_notes(&dups) {
            slot.lock().info(&n);
        }
        Self::all_readable(&folder, &files)?;
        let suspicious = suspicious_files(&source);
        let infos: Vec<Value> = files.iter().map(|f| probe_cached(&folder.join(f))).collect();
        let duration: f64 = infos.iter().map(|i| i["duration"].as_f64().unwrap_or(0.0)).sum();
        let tags = infos.first().map(|i| i["tags"].clone()).unwrap_or(json!({}));
        let mut folder_name = name.clone();
        if rx::is_match(
            rx!(r"(?i)^\s*(?:cd|disc|disk|dvd|teil|part|tape|seite|side|mc|kassette)?[\s_.-]*\d+\b$"),
            name.trim(),
        ) || rx::sub(rx!(r"[\W\d_]"), &name, "").chars().count() < 3
        {
            let parent = source
                .parent()
                .map(|p| base_name(&p.display().to_string()))
                .unwrap_or_default();
            if !parent.is_empty() {
                folder_name = parent;
            }
        }
        let album = s(&tags, "album").trim().to_string();
        let author = [s(&tags, "album_artist"), s(&tags, "artist")]
            .into_iter()
            .find(|x| !x.is_empty())
            .unwrap_or("")
            .trim()
            .to_string();
        let various = matches!(
            author.to_lowercase().as_str(),
            "various artists" | "various" | "unknown" | "unbekannt"
        );
        // the same search text as for "Daten ergänzen": tidied title and first author
        let text = (!album.is_empty()).then(|| audible::search_text(&album, if various { "" } else { &author }));
        let query = if let Some(t) = text.as_ref().filter(|_| !author.is_empty()) {
            t.query.clone()
        } else if origin == "library" {
            // Author/Series/NN - Title: the whole path says more than the last folder
            audible::clean_query(
                &rel.split('/')
                    .map(|p| rx::sub(rx!(r"^\s*\d+(?:[.,]\d+)?\s*[-–.]\s*"), p, ""))
                    .collect::<Vec<_>>()
                    .join(" "),
            )
        } else if !folder_name.trim().contains(' ') {
            // scene-style names have dots instead of spaces
            audible::clean_query(&rx::sub(rx!(r"[._]+"), &folder_name, " "))
        } else {
            audible::clean_query(&folder_name)
        };
        let narrator = [s(&tags, "composer"), s(&tags, "narrator")]
            .into_iter()
            .find(|x| !x.is_empty())
            .unwrap_or("")
            .trim()
            .to_string();
        let mut hints = json!({
            "query": query, "title": text.as_ref().map_or("", |t| t.title.as_str()),
            "short_title": text.as_ref().map_or("", |t| t.short_title.as_str()),
            "author": if various { String::new() } else { author.clone() }, "narrator": narrator,
            "asin": audible::find_asin(&[s(&tags, "asin"), s(&tags, "audible_asin"), &name]), "duration": duration, "folder": folder_name,
            // an ISBN in the tags (or an ISBN-10 in the ASIN tag, the barcode of a CD): looked up by the number first
            "isbn": crate::isbn::find_in(&[s(&tags, "isbn"), s(&tags, "barcode"), s(&tags, "upc"), s(&tags, "ean")])
                .or_else(|| crate::isbn::in_asin(s(&tags, "asin"))),
        });
        // a folder or path as search text can be long: the search field gets its beginning, the search the rest
        set_query(&mut hints, &query);
        if let Some((title, query)) = season_hint(&album, &folder_name) {
            hints["title"] = json!(title);
            hints["short_title"] = json!("");
            set_query(&mut hints, &query);
        }
        let mut notes: Vec<String> = Vec::new();
        if let Some(why) = order_doubt(&files, &infos) {
            // the files are merged in the order of their names – the tags say otherwise: a person looks first
            hints["order_doubt"] = json!(why);
            notes.push(t("Reihenfolge unsicher: {why}", &[("why", &why)]));
        }
        if let Some(p) = &pack {
            // one volume of a pack: author and series from the download, the title from this folder
            let mut title = packs::title_of(if album.is_empty() { &name } else { &album }, Some(p));
            if title.is_empty() {
                title = packs::title_of(&name, Some(p));
            }
            let pa = if s(p, "author").is_empty() {
                hints["author"].as_str().unwrap_or("").to_string()
            } else {
                s(p, "author").to_string()
            };
            let text = audible::search_text(&title, &pa);
            hints["short_title"] = json!(text.short_title);
            hints["title"] = json!(title);
            hints["author"] = json!(pa);
            hints["series"] = json!(s(p, "series"));
            hints["series_position"] = p["volume"].clone();
            if !text.query.is_empty() {
                set_query(&mut hints, &text.query);
            }
            let vol = if p["volume"].is_null() {
                "?".to_string()
            } else {
                p["volume"].to_string()
            };
            notes.push(t("Band {n} aus „{pack}“", &[("n", &vol), ("pack", s(p, "name"))]));
        }
        // (a download kept although it is not what was asked for is no longer the request's: recognised by itself)
        let kept_other = slot.lock().hints["kept_other"] == true;
        let grab = if pack.is_none() && !kept_other {
            app.usenet.hint_for(&base_name(&source.display().to_string()))
        } else {
            None
        };
        if let Some(g) = &grab {
            if !s(g, "asin").is_empty() || !s(g, "title").is_empty() {
                // downloaded for a book picked in the shop: its ASIN / title and author are the surest hint
                for k in ["title", "author", "asin"] {
                    if !s(g, k).is_empty() {
                        hints[k] = g[k].clone();
                    }
                }
                if !s(g, "title").is_empty() {
                    hints["short_title"] = json!(audible::search_text(s(g, "title"), s(g, "author")).short_title);
                }
                let what = [s(g, "title"), s(g, "query"), s(g, "asin")]
                    .into_iter()
                    .find(|x| !x.is_empty())
                    .unwrap_or("");
                notes.push(t("Download für „{title}“", &[("title", what)]));
            }
            if g["request_id"].as_i64().is_some_and(|r| r != 0) {
                hints["request_id"] = g["request_id"].clone(); // the request reports back when this is done
            } else if !s(g, "query").is_empty() {
                let cq = audible::clean_query(s(g, "query"));
                hints["alt_query"] = json!(if cq.is_empty() { s(g, "query").to_string() } else { cq });
                notes.push(t("Download aus der Suche „{query}“", &[("query", s(g, "query"))]));
            }
        }
        let manual = if source.is_dir() {
            tagger::load_manual(&source).map_err(PipeError::Failed)?
        } else {
            None
        };
        // the cover the files came with: shown beside the choices, kept when wanted ("Eigenes Cover behalten")
        let id = slot.lock().id.clone();
        let own_cover = self.copy_own_cover(&id, &folder, source.is_dir(), files.first());
        let mut j = slot.lock();
        if own_cover.is_some() {
            j.cover = own_cover;
        }
        j.files = files;
        if !suspicious.is_empty() {
            let mut list = suspicious.iter().take(5).cloned().collect::<Vec<_>>().join(", ");
            if suspicious.len() > 5 {
                list.push_str(" …");
            }
            j.info(&t(
                "⚠ Verdächtige Dateien im Download (werden weder ausgeführt noch übernommen): {files}",
                &[("files", &list)],
            ));
            hints["suspicious"] = json!(suspicious.iter().take(20).collect::<Vec<_>>());
        }
        j.duration = duration;
        for k in PERSON_HINTS {
            if !j.hints[k].is_null() {
                hints[k] = j.hints[k].clone();
            }
        }
        j.hints = hints;
        for n in notes {
            j.info(&n);
        }
        // a correction: the metadata.json beside a filed book is what Hörwerk wrote – the data in question
        // … but never over what a person picked or entered already (review happens before the conversion)
        if let Some(mut m) = manual.filter(|_| !j.review_first && j.matched.is_none()) {
            let src = s(&m, "source").to_string();
            let folder = Self::folder_author(&j);
            if m["authors"].as_array().is_none_or(|a| a.is_empty()) && !folder.is_empty() {
                m["authors"] = json!([folder]); // only translators listed there: the folder knows the author
            }
            j.matched = Some(m);
            j.info(&t("Angaben aus {source}", &[("source", &src)]));
        }
        Ok(())
    }

    /// What `prepare` learned to do better since a job was read, applied again before it is recognised anew ("Alle
    /// neu erkennen"): a copy beside the original no longer counts (nor doubles the runtime), one episode's tags on a
    /// season folder no longer steer the search. What a person set (a cover choice, a search) stays.
    fn refresh_prepared(&self, slot: &JobRef) {
        let (source, mut files, folder_name) = {
            let j = slot.lock();
            (PathBuf::from(&j.source), j.files.clone(), j.hint("folder"))
        };
        if !source.is_dir() || files.is_empty() {
            return;
        }
        let copies = media::duplicates(&source, &files);
        files.retain(|f| !copies.iter().any(|(c, _)| c == f));
        let j_notes = skip_notes(&copies);
        let first = probe_cached(&source.join(&files[0]));
        let album = s(&first["tags"], "album").trim().to_string();
        let season = season_hint(&album, &folder_name);
        // read before the search text was made of the first author alone
        let tag_author = [s(&first["tags"], "album_artist"), s(&first["tags"], "artist")]
            .into_iter()
            .find(|x| !x.is_empty())
            .unwrap_or("")
            .trim()
            .to_string();
        let old_query = audible::clean_query(&format!("{album} {tag_author}"));
        let duration = (!copies.is_empty()).then(|| {
            files
                .iter()
                .map(|f| probe_cached(&source.join(f))["duration"].as_f64().unwrap_or(0.0))
                .sum::<f64>()
        });
        let mut j = slot.lock();
        if let Some(d) = duration {
            j.files = files;
            j.duration = d;
            j.hints["duration"] = json!(d);
        }
        if !album.is_empty() && !tag_author.is_empty() && j.hint("query") == old_query {
            let text = audible::search_text(&album, &tag_author);
            j.hints["title"] = json!(text.title);
            j.hints["short_title"] = json!(text.short_title);
            set_query(&mut j.hints, &text.query);
        }
        if let Some((title, query)) = season {
            j.hints["title"] = json!(title);
            j.hints["short_title"] = json!("");
            set_query(&mut j.hints, &query);
        }
        for n in j_notes {
            j.info(&n);
        }
    }

    /// The files' track lengths against Audible's chapters, for works whose name says nothing (a comedy CD under
    /// the name of a book, the albums of a series all about as long): the candidates of about the right length
    /// first, then the author's other works. Only a single fitting book counts.
    fn by_tracks(&self, app: &Arc<App>, slot: &JobRef, ranked: &[Value], region: &str) -> Option<Value> {
        let (source, files, duration, author, folder) = {
            let j = slot.lock();
            (
                PathBuf::from(&j.source),
                j.files.clone(),
                j.duration,
                j.hint("author"),
                j.hint("folder"),
            )
        };
        if !source.is_dir() || files.len() < 4 || duration <= 0.0 {
            return None;
        }
        let lens: Vec<f64> = files
            .iter()
            .map(|f| probe_cached(&source.join(f))["duration"].as_f64().unwrap_or(0.0))
            .collect();
        let near = |c: &Value| {
            let rt = c["runtime_min"].as_f64().unwrap_or(0.0) * 60.0;
            audible::AUTO_SOURCES.contains(&s(c, "source"))
                && !s(c, "asin").is_empty()
                && rt > 0.0
                && (rt - duration).abs() <= 0.05 * duration + 90.0
        };
        let client = &app.providers.client;
        let fitting = |pool: &[Value]| -> Vec<Value> {
            pool.iter()
                .filter(|c| near(c))
                .take(8)
                .filter(|c| {
                    client
                        .chapters(s(c, "asin"), region)
                        .is_some_and(|ch| crate::chapters::tracks_fit(&lens, &ch))
                })
                .cloned()
                .collect()
        };
        let mut fits = fitting(ranked);
        if fits.is_empty() {
            let who = if author.is_empty() {
                folder.split(" - ").next().unwrap_or("").trim().to_string()
            } else {
                author
            };
            let query = audible::clean_query(audible::first_author(&who));
            if query.is_empty() {
                return None;
            }
            let hints = json!({"query": query, "duration": duration, "literal": true});
            let more = audible::lookup(client, &hints, region, 25).ok()?;
            fits = fitting(&more);
        }
        if fits.len() != 1 {
            return None;
        }
        let mut b = fits.remove(0);
        b["match"]["tracks"] = json!(true);
        Some(b)
    }

    /// A podcast season among the candidates whose episodes are the file's chapters (or the files' titles): the
    /// one season that holds most of them – at least half, and clearly more than any other.
    fn by_episodes(&self, slot: &JobRef, ranked: &[Value]) -> Option<(Value, f64)> {
        let seasons: Vec<&Value> = ranked
            .iter()
            .filter(|c| c["episodes"].as_array().is_some_and(|e| !e.is_empty()))
            .collect();
        if seasons.is_empty() {
            return None;
        }
        let (source, files) = {
            let j = slot.lock();
            (PathBuf::from(&j.source), j.files.clone())
        };
        let folder = if source.is_dir() {
            source.clone()
        } else {
            source.parent()?.to_path_buf()
        };
        let names: Vec<String> = if files.len() == 1 {
            crate::encoder::file_chapters(&folder.join(&files[0]))
                .into_iter()
                .map(|c| c.title)
                .collect()
        } else {
            files
                .iter()
                .map(|f| {
                    let tag = s(&probe_cached(&folder.join(f))["tags"], "title").trim().to_string();
                    if tag.is_empty() { base_name(f) } else { tag }
                })
                .collect()
        };
        let mut scored: Vec<(f64, &Value)> = seasons
            .into_iter()
            .map(|c| {
                let eps: Vec<&str> = c["episodes"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .collect();
                (crate::chapters::episodes_fit(&names, &eps), c)
            })
            .collect();
        scored.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
        let (top, b) = scored[0];
        let next = scored.get(1).map_or(0.0, |x| x.0);
        if top < 0.5 || next > top / 2.0 {
            return None;
        }
        let mut b = b.clone();
        b["match"]["episodes"] = json!(top);
        Some((b, top))
    }

    fn do_match(&self, app: &Arc<App>, slot: &JobRef) {
        let s_ = app.settings();
        let mode = sval(&s_, "ab_match", "auto");
        {
            let mut j = slot.lock();
            j.by_hand = false; // whatever is matched from here on, no person picked it
            if let Some(o) = j.hints.as_object_mut() {
                o.remove("doubt"); // what was in doubt is judged anew
            }
        }
        // why a person should look, when a match is not taken by itself
        let mut reason: Option<String> = None;
        let order = slot.lock().hints["order_doubt"].as_str().map(str::to_string);
        if mode == "off"
            && let Some(why) = &order
        {
            slot.say(&t("Bitte prüfen: {why}", &[("why", why)]));
            return;
        }
        if mode == "off" && !slot.lock().review_first {
            slot.lock().matched = Some(json!({"source": "tags"}));
            return;
        }
        let region = slot
            .lock()
            .region
            .clone()
            .unwrap_or_else(|| sval(&s_, "ab_region", "de"));
        slot.say(&t("Suche bei Audible ({region}) …", &[("region", &region)]));
        let fallback = sbool(&s_, "ab_fallback", true);
        {
            // a correction: the ASIN in the tags is what was wrong – look up by title and author instead,
            // so that the other editions show up as choices
            let mut j = slot.lock();
            if j.review_first {
                j.hints["asin"] = Value::Null;
            }
        }
        let hints = slot.lock().hints.clone();
        let (mut ranked, mut notes) = app.providers.lookup(&hints, &region, fallback);
        let (name, duration) = {
            let j = slot.lock();
            (j.name.clone(), j.duration)
        };
        let request = hints["request_id"].as_i64().and_then(|rid| app.requests.get(app, rid));
        let others = request
            .as_ref()
            .and_then(|r| r["editions"].as_array().cloned())
            .unwrap_or_default();
        if !s(&hints, "asin").is_empty()
            && let Some(top) = ranked.first().cloned()
            && let Some(why) = releases::mismatch(&name, &top, duration).or_else(|| {
                request
                    .as_ref()
                    .and_then(|_| crate::edition::runtime_sibling(duration, &top, &others))
            })
        {
            // the ASIN of the download (or of the requested book) – but is that really what came?
            if request.is_some() {
                // downloaded for a request, but it does not fit: a person decides – throw away (deleted and blocked
                // for this book) or keep it as whatever book it is
                let mut j = slot.lock();
                j.hints["request_conflict"] = json!(why);
                j.info(&t(
                    "Passt nicht zur Anfrage „{title}“: {why} – verwerfen (löschen und sperren) oder behalten?",
                    &[("title", s(&top, "title")), ("why", &why)],
                ));
                drop(j);
                self.save(app);
                return;
            }
            slot.say(&t(
                "Passt nicht zu „{title}“ (ASIN {asin}): {why} – suche nach dem Inhalt",
                &[("title", s(&top, "title")), ("asin", s(&hints, "asin")), ("why", &why)],
            ));
            slot.lock().hints["asin"] = Value::Null;
            let hints = slot.lock().hints.clone();
            (ranked, notes) = app.providers.lookup(&hints, &region, fallback);
        }
        for n in &notes {
            slot.say(n);
        }
        let threshold = s_
            .get("ab_threshold")
            .and_then(Value::as_f64)
            .filter(|x| *x != 0.0)
            .unwrap_or(0.8);
        let ranked = self.with_requests(app, slot, ranked, &region);
        let mut ranked = self.demote_mismatches(slot, ranked);
        if ranked.is_empty()
            || ranked
                .iter()
                .take(5)
                .all(|c| !c["mismatch"].is_null() && c["mismatch"] != false)
        {
            // the shop found books – but none of them is this one: search by content
            let better = self.search_by_content(app, slot, &region, fallback);
            if !better.is_empty() {
                let ids: HashSet<String> = better.iter().map(candidate_id).collect();
                let rest: Vec<Value> = ranked.into_iter().filter(|c| !ids.contains(&candidate_id(c))).collect();
                ranked = better.into_iter().chain(rest).collect();
            } else if !ranked.is_empty() {
                slot.say(&t(
                    "Kein Treffer passt zu den Dateien – bitte selbst suchen oder eintragen",
                    &[],
                ));
            }
        }
        // what hardly fits at all is no choice: other books at a few percent, music albums that do not fit
        ranked.retain(|c| !junk_candidate(c));
        audible::share_covers(&mut ranked);
        let alert = releases::length_alarm(&ranked, duration);
        {
            let mut j = slot.lock();
            j.candidates = ranked.iter().take(12).cloned().collect();
            j.region = Some(region.clone());
            j.alert = alert.clone();
            if let Some(a) = &alert {
                j.say(a, None, "warn");
            }
        }
        let mut best = if mode == "auto" {
            audible::auto_match(&ranked, threshold)
        } else {
            None
        };
        if mode == "auto" && best.is_none() && ranked.first().is_some_and(|r| !r["request_id"].is_null()) {
            // a requested book from another shop: clearly the best, certain enough → take it
            best = audible::best_match(&ranked, threshold);
        }
        if best.is_none()
            && let Some(b) = self.by_tracks(app, slot, &ranked, &region)
        {
            // the title said nothing, the recording does: every track as long as one of Audible's chapters
            // (asked for before `say`, which locks the job itself: within its arguments the two would wait for each other)
            let n = slot.lock().files.len().to_string();
            slot.say(&t(
                "Die {n} Tracks passen Sekunde für Sekunde zu „{title}“",
                &[("n", &n), ("title", s(&b, "title"))],
            ));
            {
                let mut j = slot.lock();
                let id = candidate_id(&b);
                j.candidates.retain(|c| candidate_id(c) != id);
                j.candidates.insert(0, b.clone());
            }
            if mode == "auto" {
                best = Some(b);
            }
        } else if best.is_none()
            && let Some((b, hits)) = self.by_episodes(slot, &ranked)
        {
            // a podcast season: the file's chapters are its episodes
            slot.say(&t(
                "{n} % der Kapitel sind Folgen von „{title}“",
                &[
                    ("n", &((hits * 100.0).round() as i64).to_string()),
                    ("title", s(&b, "title")),
                ],
            ));
            {
                let mut j = slot.lock();
                let id = candidate_id(&b);
                j.candidates.retain(|c| candidate_id(c) != id);
                j.candidates.insert(0, b.clone());
            }
            if mode == "auto" {
                best = Some(b);
            }
        }
        if alert.is_some() {
            best = None; // the folder is off: a person looks first
        }
        if let Some(why) = &order
            && best.is_some()
        {
            reason = Some(t("Bitte prüfen: {why}", &[("why", why)]));
            best = None;
        }
        let (review_first, auto_sure) = {
            let j = slot.lock();
            (j.review_first, j.auto_sure)
        };
        if review_first
            && auto_sure
            && let Some(b) = &best
            && self.same_as_filed(app, slot, b)
        {
            // corrected in bulk, and the sure match is the book that is filed already: nothing to do – the files
            // stay as they are (no new folder, nothing new for Audiobookshelf or Plex)
            let mut j = slot.lock();
            j.matched = None;
            j.candidates.clear();
            j.status = "done".into();
            j.stage = "finish".into();
            j.dest = None;
            j.info(&t(
                "Unverändert: „{title}“ ist schon richtig zugeordnet",
                &[("title", s(b, "title"))],
            ));
            self.cleanup_work(&j.id);
            let rel = rel_to(&j.source, &self.library);
            drop(j);
            // looked at and right: if another title shares its ASIN, that one is the wrong one
            app.health.settle(&app.db, &rel, &["asin_shared"], "auto");
            app.publish("library");
            self.save(app);
            return;
        }
        if review_first && !auto_sure {
            // taken back for a correction: the person who asked for it picks
            if best.is_some() {
                reason = Some(t("Zur Korrektur: bitte den richtigen Treffer wählen", &[]));
            }
            best = None;
        }
        // corrected in bulk: a hit that names no series would file the book outside the one it was in, unseen
        if review_first
            && best.as_ref().is_some_and(|b| s(b, "series").is_empty())
            && let Some(before) = &slot.lock().series_before
        {
            reason = Some(t(
                "Bitte prüfen: der Treffer nennt keine Reihe, das Hörbuch gehört bisher zu „{series}“",
                &[("series", s(before, "series"))],
            ));
            best = None;
        }
        // only converted, not matched anew: nobody is asked, so the book stays in its series when the hit names none
        if !review_first
            && let Some(b) = best.as_mut().filter(|b| s(b, "series").is_empty())
            && let Some(before) = &slot.lock().series_before
        {
            b["series"] = before["series"].clone();
            b["series_position"] = before["series_position"].clone();
        }
        if let Some(b) = best.clone()
            && let Some(why) = self.doubt(app, slot, &b, &region)
        {
            // fits on paper, but something about the recording is off: a person decides
            reason = Some(t("Bitte prüfen: {why}", &[("why", &why)]));
            slot.lock().hints["doubt"] = json!(why);
            best = None;
        }
        if let Some(b) = best {
            {
                let mut j = slot.lock();
                j.matched = Some(strip_match(&b));
                let authors = b["authors"]
                    .as_array()
                    .map(|a| a.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(", "))
                    .unwrap_or_default();
                let score = releases::py_round(b["match"]["score"].as_f64().unwrap_or(0.0) * 100.0).to_string();
                j.info(&t(
                    "Erkannt: {title} – {authors} (Trefferquote {score} %)",
                    &[("title", s(&b, "title")), ("authors", &authors), ("score", &score)],
                ));
            }
            self.link_request(app, slot, &b);
        } else {
            slot.say(&undecided(reason, &ranked));
        }
        self.save(app);
    }

    /// Why the book details of a metadata.json beside the files are not to be trusted – or None: the shop's runtime
    /// of its ASIN does not fit the files, the folder names another author, or a short title leaves out a word of
    /// the folder name ("Stenkelfeld" for "… - Stenkelfeld - Zugabe").
    fn manual_doubt(&self, app: &Arc<App>, slot: &JobRef) -> Option<String> {
        let (book, name, duration, author, region) = {
            let j = slot.lock();
            let m = j.matched.clone()?;
            if !tagger::is_manual_source(s(&m, "source")) {
                return None;
            }
            let split = rx::is_match(rx!(r"\s[-–]\s"), &j.name);
            let author = if split {
                Self::name_author(&j.name)
            } else {
                String::new()
            };
            (m, j.name.clone(), j.duration, author, j.region.clone())
        };
        if !author.is_empty() {
            let want = crate::words::surname(&author);
            let names: Vec<&str> = book["authors"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect();
            if !want.is_empty() && !names.is_empty() && !names.iter().any(|n| crate::words::surname(n) == want) {
                return Some(t(
                    "der Ordner nennt {author} als Autor, dort steht {names}",
                    &[("author", &author), ("names", &names.join(", "))],
                ));
            }
        }
        if let Some(word) = releases::name_adds_to_title(&name, &book) {
            return Some(t(
                "der Ordnername nennt „{word}“, der Titel „{title}“ nicht",
                &[("word", &word), ("title", s(&book, "title"))],
            ));
        }
        if !s(&book, "asin").is_empty() && duration > 0.0 {
            let region = region.unwrap_or_else(|| sval(&app.settings(), "ab_region", "de"));
            let shop = app.providers.client.chapters(s(&book, "asin"), &region)?;
            let ms = shop["runtime_ms"].as_f64().unwrap_or(0.0);
            if ms > 0.0 {
                let mut b = book.clone();
                b["runtime_min"] = json!((ms / 60_000.0).round());
                return releases::runtime_conflict(&b, duration);
            }
        }
        None
    }

    /// Why a match should not be filed without a look (runtime a bit off, another narrator in the tags, the
    /// chapters of a single M4B not lining up with the shop's) – or None.
    fn doubt(&self, app: &Arc<App>, slot: &JobRef, book: &Value, region: &str) -> Option<String> {
        let (duration, narrator, file) = {
            let j = slot.lock();
            let src = PathBuf::from(&j.source);
            let file = (j.files.len() == 1).then(|| {
                if src.is_dir() {
                    src.join(&j.files[0])
                } else {
                    src.clone()
                }
            });
            (j.duration, j.hint("narrator"), file)
        };
        // the chapters as a fingerprint: only for one M4B/M4A with real chapter names (CD tracks say nothing)
        let agreement = file
            .filter(|f| {
                let ext = f.extension().and_then(|e| e.to_str()).unwrap_or("").to_lowercase();
                matches!(ext.as_str(), "m4b" | "m4a") && !s(book, "asin").is_empty()
            })
            .and_then(|f| {
                let mine = encoder::file_chapters(&f);
                if mine.len() < 4 || encoder::looks_generic(&mine) {
                    return None;
                }
                let shop = app.providers.client.chapters(s(book, "asin"), region)?;
                let starts: Vec<f64> = shop["chapters"]
                    .as_array()?
                    .iter()
                    .filter_map(|c| c["start"].as_f64())
                    .collect();
                let shop_len = shop["runtime_ms"].as_f64().unwrap_or(0.0) / 1000.0;
                let mine: Vec<f64> = mine.iter().map(|c| c.start).collect();
                releases::chapter_agreement(&mine, &starts, duration, shop_len)
            });
        releases::doubt(book, duration, &narrator, agreement).or_else(|| {
            // a short title, and the folder names a word it doesn't have: perhaps another work of a series or brand
            let name = slot.lock().name.clone();
            releases::name_doubt(&name, book).map(|word| {
                t(
                    "der Ordnername nennt „{word}“, der Titel „{title}“ nicht – vielleicht ein anderes Werk",
                    &[("word", &word), ("title", s(book, "title"))],
                )
            })
        })
    }

    /// A download for a request that does not fit, kept on purpose: the request blocks the release and searches on,
    /// the download is recognised by its content and filed as the book it is.
    pub fn keep_other(&self, app: &Arc<App>, id: &str) -> Res<JobRef> {
        let slot = self.need(id)?;
        let (rid, source, why) = {
            let mut j = slot.lock();
            let why = j.hints["request_conflict"].as_str().unwrap_or("").to_string();
            let rid = j
                .hints
                .as_object_mut()
                .and_then(|o| o.remove("request_id"))
                .and_then(|v| v.as_i64());
            if let Some(o) = j.hints.as_object_mut() {
                o.remove("request_conflict");
                o.remove("asin");
                o.insert("kept_other".into(), json!(true));
            }
            j.info(&t("Behalten – wird nach dem Inhalt eingeordnet", &[]));
            (rid, base_name(&j.source), why)
        };
        if let Some(rid) = rid {
            app.requests.wrong_download(app, rid, &source, &why);
        }
        self.requeue_if_waiting(app, &slot);
        Ok(slot)
    }

    /// The download of a job is not wanted (a wrong release for a request): delete it from the inbox.
    fn discard_source(&self, app: &Arc<App>, slot: &JobRef) {
        let entry = {
            let j = slot.lock();
            if j.taken.is_some() {
                return;
            }
            self.inbox_entry(&j)
        };
        let Ok(path) = entry else { return };
        let gone = remove_any(&path);
        if let Err(e) = &gone {
            slot.say(&self.left_behind(app, &path, &e.to_string()));
        }
        if gone.is_ok() {
            slot.lock().hints["source_moved"] = json!(true);
            let name = base_name(&path.display().to_string());
            self.watch.lock().unwrap_or_else(|p| p.into_inner()).seen.remove(&path);
            slot.say(&t("Download gelöscht: {name}", &[("name", &name)]));
            self.save(app);
        }
    }

    /// Marked by hand as the wrong release of a request: stop the import, delete the download, the request blocks
    /// the release and searches on.
    pub fn wrong_release(&self, app: &Arc<App>, id: &str) -> Res<JobRef> {
        let slot = self.need(id)?;
        let (rid, source, taken) = {
            let j = slot.lock();
            (j.hints["request_id"].as_i64(), base_name(&j.source), j.taken.is_some())
        };
        if taken {
            return self.wrong_edition(app, id); // filed long ago: there is no download any more
        }
        let Some(rid) = rid else {
            return Err(PipeError::Refused(t("Kein Download für eine Anfrage", &[])));
        };
        app.requests
            .wrong_download(app, rid, &source, &t("von Hand als falsch markiert", &[]));
        self.stop_and_discard(app, id)
    }

    /// Stop an import and delete its download – waiting: now; running: when the step stops.
    fn stop_and_discard(&self, app: &Arc<App>, id: &str) -> Res<JobRef> {
        self.need(id)?.lock().hints["discard"] = json!(true);
        let slot = self.cancel(app, id)?;
        if matches!(slot.lock().status.as_str(), "cancelled" | "failed") {
            self.discard_source(app, &slot);
        }
        Ok(slot)
    }

    /// A request was deleted: the imports of its download (sent at `since`) stop, the download goes. What is filed
    /// already stays, also while it is being corrected.
    pub fn stop_for_request(&self, app: &Arc<App>, rid: i64, since: f64) {
        for slot in self.all() {
            let id = {
                let j = slot.lock();
                let its = j.hints["request_id"].as_i64() == Some(rid) && j.created >= since;
                if !its || j.origin != "inbox" || j.status == "done" || j.taken.is_some() {
                    continue;
                }
                j.id.clone()
            };
            if let Err(e) = self.stop_and_discard(app, &id) {
                slot.say(&e.to_string());
            }
        }
    }

    /// Held while files of the library are changed by hand, so two changes never cross.
    #[track_caller]
    pub fn file_guard(&self) -> MutexGuard<'_, ()> {
        no_job_locked();
        self.file_lock.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Whether a job that is running or waits for a decision works with files below `folder`.
    pub fn works_in(&self, folder: &Path) -> bool {
        self.all().iter().any(|x| {
            let j = x.lock();
            (ACTIVE.contains(&j.status.as_str()) || j.status == "review")
                && (Path::new(&j.source).starts_with(folder)
                    || j.dest.as_deref().is_some_and(|d| Path::new(d).starts_with(folder)))
        })
    }

    /// A library folder moved: the jobs that name it (their source, where they filed it) name the new place.
    pub fn follow_move(&self, app: &App, old: &Path, new: &Path) {
        let mut changed = false;
        for slot in self.all() {
            let mut j = slot.lock();
            if let Ok(rest) = Path::new(&j.source).strip_prefix(old) {
                j.source = new.join(rest).display().to_string().trim_end_matches('/').to_string();
                changed = true;
            }
            if let Some(rest) = j.dest.as_deref().and_then(|d| Path::new(d).strip_prefix(old).ok()) {
                let to = new.join(rest).display().to_string().trim_end_matches('/').to_string();
                j.dest = Some(to);
                changed = true;
            }
            if let Some(taken) = j.taken.as_mut()
                && let Ok(rest) = Path::new(&taken.dest).strip_prefix(old)
            {
                taken.dest = new.join(rest).display().to_string();
                changed = true;
            }
            // (paths relative to the library)
            let root = self.library.display().to_string();
            let (from, to) = (
                rel_to(&old.display().to_string(), &self.library),
                rel_to(&new.display().to_string(), &self.library),
            );
            let moved = |p: &str| crate::folders::moved_path(p, &root, &from, &to);
            if j.origin == "library"
                && let Some(rel) = moved(&j.rel)
            {
                j.rel = rel;
                changed = true;
            }
            if let Some(d) = j.duplicate.as_mut()
                && let Some(path) = moved(s(d, "path"))
            {
                d["path"] = json!(path);
                changed = true;
            }
        }
        if changed {
            self.save(app);
        }
    }

    /// Delete a book from the library (admin, or whoever asked for it): moved to `_ersetzt` in the inbox or deleted,
    /// as set for replaced originals. `rel` is the book's folder (or file) relative to the library.
    pub fn delete_from_library(&self, app: &Arc<App>, rel: &str) -> Res<String> {
        let _g = self.file_guard();
        self.delete_locked(app, rel)
    }

    /// `delete_from_library` for whoever holds the file lock already.
    fn delete_locked(&self, app: &Arc<App>, rel: &str) -> Res<String> {
        if self.library.as_os_str().is_empty() || rel.trim().is_empty() {
            return Err(PipeError::Refused(t("Ungültige Daten", &[])));
        }
        if !app.library.reachable() {
            return Err(PipeError::Refused(t("Die Bibliothek ist gerade nicht erreichbar", &[])));
        }
        let root = real(&self.library);
        let path = real(&self.library.join(rel.trim_start_matches('/')));
        if !path.starts_with(&root) || path == root || !path.exists() {
            return Err(PipeError::Refused(t("Nicht in der Bibliothek", &[])));
        }
        if self.all().iter().any(|x| {
            let j = x.lock();
            ACTIVE.contains(&j.status.as_str()) && Path::new(&j.source).starts_with(&path)
        }) {
            return Err(PipeError::Refused(t("Wird gerade bearbeitet – erst abbrechen", &[])));
        }
        let shown = rel_to(&path.display().to_string(), &root);
        let mode = sval(&app.settings(), "ab_library_originals", "archive");
        if path.is_dir() && app.library.shares_folder(&path) {
            // other books are in this folder: only the files of this one go
            if crate::library::own_only(&root, &path).is_empty() {
                return Err(PipeError::Refused(several_books()));
            }
            let parked = self.plan_park(app, &new_id(), &shown, &mode);
            self.do_park(app, &parked)?;
            self.settle(&parked)?;
            app.health.forget(app, &shown);
            text::info(&shown, &t("Aus der Bibliothek gelöscht", &[]));
            return Ok(shown);
        }
        if mode == "delete" {
            if path.is_dir() {
                std::fs::remove_dir_all(&path)?;
            } else {
                std::fs::remove_file(&path)?;
            }
        } else {
            self.put_away(&path, &path, &self.replaced_bin(), &shown)?;
        }
        remove_empty_parents(path.parent().unwrap_or(Path::new("")), &root);
        app.library.forget(&shown);
        app.health.forget(app, &shown);
        // a single file that was all its folder had: the folder is gone, and with it the book
        for folder in Path::new(&shown).ancestors().skip(1) {
            if folder.as_os_str().is_empty() || root.join(folder).exists() {
                break;
            }
            app.health.forget(app, &folder.display().to_string());
        }
        text::info(&shown, &t("Aus der Bibliothek gelöscht", &[]));
        Ok(shown)
    }

    /// The author from the tags – or from a folder called "Stephenie Meyer-Twilight-Saga 5 - …".
    fn folder_author(job: &Job) -> String {
        if !job.hint("author").is_empty() {
            return job.hint("author");
        }
        Self::name_author(&job.name)
    }

    /// The author a folder name starts with ("Anna Muster - Titel") – or "".
    fn name_author(name: &str) -> String {
        let first = rx::split(rx!(r"\s+[-–]\s+|(?<=[a-zäöüß])-(?=[A-ZÄÖÜ])"), name)
            .into_iter()
            .next()
            .unwrap_or_default()
            .trim()
            .to_string();
        // "Anna Muster" – or two of them: "Harald Wehmeier & Detlev Gröning", "A. Muster und B. Beispiel"
        let is_name = |part: &str| {
            let words: Vec<String> = part.replace('.', ". ").split_whitespace().map(str::to_string).collect();
            (2..=4).contains(&words.len()) && words.iter().all(|w| rx::is_match(rx!(r"^[A-ZÄÖÜ][\wäöüß'.]*$"), w))
        };
        if rx::split(rx!(r"\s*(?:&|,|\bund\b)\s*"), &first)
            .iter()
            .all(|p| is_name(p))
        {
            return first;
        }
        String::new()
    }

    fn content_regions(name: &str, region: &str) -> Vec<String> {
        let lang = crate::usenet::release_info(name)["language"]
            .as_str()
            .map(str::to_string)
            .unwrap_or_else(|| releases::guess_language(name));
        let mut out = vec![region.to_string()];
        if lang == "en" && !matches!(region, "us" | "uk" | "au" | "ca" | "in") {
            out.push("us".into());
        }
        if lang == "de" && region != "de" {
            out.push("de".into());
        }
        out
    }

    fn search_by_content(&self, app: &Arc<App>, slot: &JobRef, region: &str, fallback: bool) -> Vec<Value> {
        let (author, query, name, hints) = {
            let j = slot.lock();
            let q = [j.hint("long_query"), j.hint("query")]
                .into_iter()
                .find(|q| !q.is_empty())
                .unwrap_or_else(|| audible::clean_query(&j.name));
            (Self::folder_author(&j), q, j.name.clone(), j.hints.clone())
        };
        let queries = audible::content_queries(&query, &author, 8);
        let mut tried = 0;
        for place in Self::content_regions(&name, region) {
            for q in &queries {
                if tried >= 10 {
                    return Vec::new();
                }
                tried += 1;
                let mut h = hints.clone();
                h["query"] = json!(q);
                h["literal"] = json!(true);
                h["long_query"] = json!("");
                h["short_title"] = json!("");
                h["title"] = json!("");
                h["author"] = json!(author);
                h["asin"] = Value::Null;
                let (found, _) = app.providers.lookup(&h, &place, fallback);
                let fitting: Vec<Value> = self
                    .demote_mismatches(slot, found)
                    .into_iter()
                    .filter(|c| c["mismatch"].is_null())
                    .collect();
                if !fitting.is_empty() {
                    let suffix = if place != region {
                        format!(" ({place})")
                    } else {
                        String::new()
                    };
                    slot.say(&format!(
                        "{}{suffix}",
                        t("Passende Treffer mit „{query}“", &[("query", q)])
                    ));
                    return fitting;
                }
            }
        }
        Vec::new()
    }

    /// Candidates the download clearly can't be (other volume, language, runtime) go down, never auto; a candidate
    /// with exactly the volume the folder names goes up.
    fn demote_mismatches(&self, slot: &JobRef, ranked: Vec<Value>) -> Vec<Value> {
        let (name, duration) = {
            let j = slot.lock();
            (j.name.clone(), j.duration)
        };
        let mut out: Vec<Value> = ranked
            .into_iter()
            .map(|mut c| {
                if let Some(why) = releases::mismatch(&name, &c, duration) {
                    let mut m = c["match"].as_object().cloned().unwrap_or_default();
                    let sc = m.get("score").and_then(Value::as_f64).unwrap_or(0.0);
                    m.insert("score".into(), json!((sc * 0.5 * 1000.0).round_ties_even() / 1000.0));
                    c["mismatch"] = json!(why);
                    c["match"] = Value::Object(m);
                }
                c
            })
            .collect();
        let named = |c: &Value| {
            releases::volumes(c)
                .or_else(|| releases::title_volume(c))
                .is_some_and(|v| releases::release_volumes(&name, c).contains(&v))
        };
        out.sort_by_key(|b| (!b["mismatch"].is_null(), !named(b)));
        out
    }

    /// Mark candidates that are an open book request; add requested books the shop search missed.
    fn with_requests(&self, app: &Arc<App>, slot: &JobRef, ranked: Vec<Value>, region: &str) -> Vec<Value> {
        let (hints, name, duration) = {
            let j = slot.lock();
            (j.hints.clone(), j.name.clone(), j.duration)
        };
        if !hints["request_id"].is_null() {
            return ranked; // downloaded for a request already: nothing to guess
        }
        let reqs = app.requests.open_for_matching(app);
        if reqs.is_empty() {
            return ranked;
        }
        let mut by_key: Vec<(String, Value)> = reqs.into_iter().map(|r| (s(&r, "key").to_string(), r)).collect();
        let mut out = Vec::new();
        for mut c in ranked {
            let key = crate::requests::book_key(&c);
            if let Some(i) = by_key.iter().position(|(k, _)| *k == key) {
                let (_, r) = by_key.remove(i);
                c["request_id"] = r["id"].clone();
                c["request_user"] = r["user"].clone();
            }
            out.push(c);
        }
        for (_, r) in by_key {
            let mut book = r["book"].clone();
            if !s(&book, "asin").is_empty()
                && let Ok(full) = app.providers.client.product(s(&book, "asin"), region)
            {
                book = full; // the full Audible data (runtime, narrators, chapters)
                book["source"] = json!("audible");
            }
            let sc = audible::score(&book, &hints);
            if sc["score"].as_f64().unwrap_or(0.0) >= 0.5 && releases::mismatch(&name, &book, duration).is_none() {
                if s(&book, "source").is_empty() {
                    book["source"] = json!("audible");
                }
                book["match"] = sc;
                book["request_id"] = r["id"].clone();
                book["request_user"] = r["user"].clone();
                out.push(book);
            }
        }
        out.sort_by(|a, b| {
            let k = |x: &Value| {
                (
                    -x["match"]["score"].as_f64().unwrap_or(0.0),
                    x["format_type"] != "unabridged",
                    x["request_id"].is_null(),
                )
            };
            let (ka, kb) = (k(a), k(b));
            ka.0.partial_cmp(&kb.0)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then(ka.1.cmp(&kb.1))
                .then(ka.2.cmp(&kb.2))
        });
        out
    }

    fn link_request(&self, app: &Arc<App>, slot: &JobRef, book: &Value) {
        let linked = {
            let mut j = slot.lock();
            if !book["request_id"].is_null() && j.hints["request_id"].is_null() {
                j.hints["request_id"] = book["request_id"].clone();
                let who = if s(book, "request_user").is_empty() {
                    "–"
                } else {
                    s(book, "request_user")
                };
                j.info(&t("Gehört zur Anfrage von {name}", &[("name", who)]));
                Some(j.to_dict(false))
            } else {
                None
            }
        };
        if let Some(job) = linked {
            app.requests.on_job(app, &job);
        }
    }

    /// A file ffprobe cannot read stops the book and is named – left out quietly, the book would be filed without
    /// it and its original cleared away. (A file of nothing but tags is a stub, see `without_stubs`.)
    fn all_readable(folder: &Path, files: &[String]) -> Res<()> {
        let bad: Vec<&str> = files
            .iter()
            .filter(|f| {
                let path = folder.join(f);
                probe_cached(&path)["unreadable"] == true && !media::tags_only(&path)
            })
            .map(String::as_str)
            .take(3)
            .collect();
        if bad.is_empty() {
            return Ok(());
        }
        Err(PipeError::Failed(t(
            "Datei nicht lesbar: {files}",
            &[("files", &bad.join(", "))],
        )))
    }

    /// What was built is not shorter than what it was built from: a file that ends early (a broken download) would
    /// otherwise be filed, and its original cleared away.
    fn check_length(folder: &Path, files: &[String], made: &Path) -> Res<()> {
        let length = probe_cached(made)["duration"].as_f64().unwrap_or(0.0);
        let parts: f64 = files
            .iter()
            .map(|f| probe_cached(&folder.join(f))["duration"].as_f64().unwrap_or(0.0))
            .sum();
        let short = |sum: f64| length + (sum * 0.01).max(5.0) < sum;
        if !short(parts) {
            return Ok(());
        }
        // some files only guess their length: count what they really hold before calling anything missing
        let real: f64 = files
            .iter()
            .map(|f| {
                let path = folder.join(f);
                let info = probe_cached(&path);
                let stated = info["duration"].as_f64().unwrap_or(0.0);
                let rate = info["sample_rate"].as_i64().unwrap_or(0);
                if !media::length_is_a_guess(&path) {
                    return stated;
                }
                let samples = match info["audio_codec"].as_str() {
                    Some("mp3") if rate <= 24_000 => 576.0,
                    Some("mp3") => 1152.0,
                    _ => 1024.0,
                };
                encoder::packet_seconds(&path, samples, rate).unwrap_or(stated)
            })
            .sum();
        if !short(real) {
            return Ok(());
        }
        let minutes = |secs: f64| crate::settings::number((secs / 6.0).round() / 10.0);
        Err(PipeError::Failed(t(
            "Die M4B ist kürzer als die Dateien ({made} statt {parts} Minuten) – vermutlich ist eine Datei unvollständig",
            &[("made", &minutes(length)), ("parts", &minutes(real))],
        )))
    }

    /// Files without any sound (an empty "Opening Credits" chapter of a split download, a stub with only tags) are
    /// left out – the book is built from the files that have sound, with their names. Only files that were read and
    /// are shorter than two seconds (or hold nothing but tags) count as stubs, and only when other files do have
    /// sound.
    fn without_stubs(
        folder: &Path,
        files: Vec<String>,
        names: Option<Vec<String>>,
        slot: &JobRef,
    ) -> (Vec<String>, Option<Vec<String>>) {
        let silent: Vec<bool> = files
            .iter()
            .map(|f| {
                let i = probe_cached(&folder.join(f));
                if i["unreadable"] == true {
                    return media::tags_only(&folder.join(f));
                }
                i["sample_rate"].as_i64().unwrap_or(0) == 0 && i["duration"].as_f64().unwrap_or(0.0) < 2.0
            })
            .collect();
        if !silent.iter().any(|s| *s) || silent.iter().all(|s| *s) {
            return (files, names);
        }
        let skipped: Vec<&str> = files
            .iter()
            .zip(&silent)
            .filter(|(_, s)| **s)
            .map(|(f, _)| f.as_str())
            .collect();
        slot.say(&t(
            "Ohne Ton übersprungen: {files}",
            &[("files", &skipped.iter().take(3).copied().collect::<Vec<_>>().join(", "))],
        ));
        let keep = |v: Vec<String>| -> Vec<String> {
            v.into_iter()
                .zip(&silent)
                .filter(|(_, s)| !**s)
                .map(|(x, _)| x)
                .collect()
        };
        let names = names.filter(|n| n.len() == files.len()).map(keep);
        (keep(files), names)
    }

    fn convert(&self, app: &Arc<App>, slot: &JobRef) -> Res<()> {
        let s_ = app.settings();
        let (id, source, files, chapter_names, matched, name) = {
            let mut j = slot.lock();
            j.status = "converting".into();
            (
                j.id.clone(),
                PathBuf::from(&j.source),
                j.files.clone(),
                j.chapter_names.clone(),
                j.matched.clone(),
                j.name.clone(),
            )
        };
        let work = self.job_work(&id);
        std::fs::create_dir_all(&work)?;
        let folder = if source.is_dir() {
            source.clone()
        } else {
            source.parent().unwrap_or(Path::new("")).to_path_buf()
        };
        let out = work.join("book.m4b");
        let runner = Arc::new(Runner::new(slot.cancel.clone()));
        *slot.runner.lock().unwrap_or_else(|p| p.into_inner()) = Some(runner.clone());
        if self.stopping.load(Ordering::SeqCst) {
            runner.kill();
        }
        let gentle = slot.lock().gentle;
        // the background conversion of the library must not be felt: lowest priority, one core
        let nice = if gentle { "19".to_string() } else { app.cfg.nice.clone() };
        let mut chapters_txt: Option<Vec<Chapter>> = None;
        if source.is_dir() {
            let mut names: Vec<String> = std::fs::read_dir(&folder)
                .map(|rd| {
                    rd.flatten()
                        .map(|e| e.file_name().to_string_lossy().into_owned())
                        .collect()
                })
                .unwrap_or_default();
            names.sort();
            for f in names {
                let p = folder.join(&f);
                if f.to_lowercase().ends_with("chapters.txt")
                    && media::is_regular(&p)
                    && std::fs::metadata(&p).is_ok_and(|m| m.len() <= encoder::MAX_TEXT_FILE)
                {
                    let bytes = std::fs::read(&p)?;
                    chapters_txt = Some(encoder::parse_chapters_txt(&String::from_utf8_lossy(&bytes)));
                    break;
                }
            }
        }
        Self::all_readable(&folder, &files)?;
        let (files, chapter_names) = Self::without_stubs(&folder, files, chapter_names, slot);
        let first = folder.join(&files[0]);
        let single = files.len() == 1
            && [".m4b", ".m4a", ".mp4"]
                .iter()
                .any(|x| files[0].to_lowercase().ends_with(x));
        let profile = sval(&s_, "audio_quality", "high");
        let drama = quality::is_drama(matched.as_ref().unwrap_or(&json!({})), &name);
        if drama {
            slot.say(&t("Hörspiel erkannt – höhere Qualität beim Umwandeln", &[]));
        }
        let codec = probe_cached(&first)["audio_codec"].as_str().unwrap_or("").to_string();
        if single && (codec == "aac" || quality::keep_codec(&codec, &profile)) {
            slot.lock().say(
                &t(
                    "M4B übernehmen (ohne Neukodierung, {codec}) …",
                    &[("codec", &codec.to_uppercase())],
                ),
                Some(0.2),
                "info",
            );
            let ch = chapters_txt.as_deref().filter(|c| !c.is_empty());
            encoder::remux(&first, &out, ch, &runner, &nice)?;
            tagger::copy_tags(&first, &out)?;
            slot.lock().converted_info = json!({"copied": true});
        } else {
            let msg = if files.len() == 1 {
                t("Konvertiere 1 Datei …", &[])
            } else {
                t("Konvertiere {n} Dateien …", &[("n", &files.len().to_string())])
            };
            slot.lock().say(&msg, Some(0.0), "info");
            let a = app.clone();
            let progress = move |p: f64, msg: String| {
                {
                    let mut j = slot.lock();
                    j.progress = p;
                    j.message = msg;
                    j.updated = now();
                }
                a.publish("progress"); // only the numbers: not the whole list with every percent
            };
            let bitrate = sval(&s_, "bitrate", "auto");
            let mode = sval(&s_, "chapter_titles", "auto");
            let book = matched.clone().unwrap_or(json!({}));
            let known = Self::known_names(&book);
            let lang = Self::chapter_lang(&book, &name);
            let m = encoder::Merge {
                bitrate: &bitrate,
                mono: sbool(&s_, "force_mono", false),
                jobs: if gentle { 1 } else { app.cfg.cpu_jobs },
                chapter_mode: &mode,
                known: &known,
                lang: &lang,
                titles: chapter_names.as_deref(),
                nice: &nice,
                profile: &profile,
                drama,
            };
            let info = encoder::merge_to_m4b(&folder, &files, &out, &m, &progress, &runner)?;
            if let Some(ch) = &chapters_txt {
                let tmp = PathBuf::from(format!("{}.tmp.m4b", out.display()));
                encoder::remux(&out, &tmp, Some(ch), &runner, &nice)?;
                std::fs::rename(&tmp, &out)?;
            }
            let mut j = slot.lock();
            j.converted_info = json!({"bitrate": info.bitrate, "chapters": info.chapters.len(), "copied": info.copied,
                                      "repetitive": info.repetitive});
            j.say(
                &t(
                    "M4B fertig: {n} Kapitel, {bitrate}",
                    &[("n", &info.chapters.len().to_string()), ("bitrate", &info.bitrate)],
                ),
                Some(1.0),
                "info",
            );
        }
        Self::check_length(&folder, &files, &out)?;
        let d = probe_cached(&out)["duration"].as_f64().filter(|d| *d != 0.0);
        let cover = if source.is_dir() {
            encoder::find_cover(&folder)
        } else {
            None
        }
        .or_else(|| encoder::extract_cover(&first, &work));
        let mut j = slot.lock();
        if let Some(d) = d {
            j.duration = d;
        }
        if let Some(c) = cover {
            let ext = c
                .extension()
                .map(|e| format!(".{}", e.to_string_lossy().to_lowercase()))
                .unwrap_or_default();
            let dst = work.join(format!("local-cover{ext}"));
            std::fs::copy(&c, &dst)?;
            j.cover = Some(dst.display().to_string());
        }
        j.m4b = Some(out.display().to_string());
        Ok(())
    }

    /// What the files themselves say about the book: the tags of its M4B – and, as a conversion takes over none but the
    /// chapters, year, genre and publisher of the first original.
    fn said_by_files(slot: &JobRef, m4b: &Path) -> Map<String, Value> {
        let mut book = tagger::read_book(m4b).as_object().cloned().unwrap_or_default();
        book.retain(|k, v| !k.starts_with('_') && !no_value(v));
        let (source, file, taken) = {
            let j = slot.lock();
            (PathBuf::from(&j.source), j.files.first().cloned(), j.taken.is_some())
        };
        let first = match file {
            _ if taken => return book, // what lies at its source now is somebody else's
            Some(f) if source.is_dir() => source.join(f),
            _ => source,
        };
        let probed = probe_cached(&first);
        let tag = |names: &[&str]| {
            let found = names.iter().map(|n| s(&probed["tags"], n).trim());
            found.filter(|v| !v.is_empty()).map(str::to_string).next()
        };
        if let Some(day) = tag(&["date", "year", "originaldate"])
            && let Some(c) = rx::search(rx!(r"^\d{4}(?:-\d{2}(?:-\d{2})?)?"), &day)
        {
            book.entry("release_date").or_insert(json!(&c[0]));
        }
        if let Some(publisher) = tag(&["publisher", "label", "organization"]) {
            book.entry("publisher").or_insert(json!(publisher));
        }
        // ("Audiobook" is what every conversion writes)
        let says_nothing = |g: &str| {
            rx::is_match(
                rx!(r"(?i)^(?:audio ?books?|h(?:ö|oe)rb(?:u|ü|ue)ch(?:er)?|speech|spoken.*|other|unknown|\(?\d+\)?)$"),
                g,
            )
        };
        let genres: Vec<String> = tag(&["genre"])
            .unwrap_or_default()
            .split([';', ',', '\0'])
            .map(|g| audible::canonical_genre(g).to_string())
            .filter(|g| !g.is_empty() && !says_nothing(g))
            .collect();
        let known = book.get("genres").and_then(Value::as_array).into_iter().flatten();
        let known = known.filter_map(Value::as_str).any(|g| !says_nothing(g));
        if !genres.is_empty() && !known {
            book.insert("genres".into(), json!(genres));
        }
        book
    }

    /// The library is not there: the job waits for it (`recover_pending`).
    fn hold(slot: &JobRef) {
        let mut j = slot.lock();
        j.status = "queued".into();
        j.held = true;
        j.info(&t("Wartet, bis die Bibliothek erreichbar ist", &[]));
    }

    fn finish(&self, app: &Arc<App>, slot: &JobRef) -> Res<()> {
        if app.library.looks_away() {
            Self::hold(slot);
            return Ok(());
        }
        {
            let mut j = slot.lock();
            if j.matched.is_none() {
                // never filed as "Unbekannt/Unbenannt": a person says what it is
                j.status = "review".into();
                j.info(&t("Bitte Treffer auswählen", &[]));
                return Ok(());
            }
            // the copy to be replaced is gone or has moved: whether the book is there is asked again
            let gone = j.duplicate.as_ref().is_some_and(|d| {
                let path = s(d, "path");
                path.is_empty() || !self.library.join(path).is_dir()
            });
            if gone && j.dup_decision.as_deref() == Some("replace") {
                j.duplicate = None;
                j.dup_decision = None;
            }
        }
        let s_ = app.settings();
        let settings = Value::Object(s_.clone());
        let (m4b, matched, origin, source, dup_decision, id) = {
            let j = slot.lock();
            (
                j.m4b.clone().unwrap_or_default(),
                j.matched.clone().unwrap_or(json!({})),
                j.origin.clone(),
                j.source.clone(),
                j.dup_decision.clone(),
                j.id.clone(),
            )
        };
        // taken back: the only copy is never written to – tags and chapters go into a second one, which is filed
        let only = slot.lock().taken.is_some().then(|| self.job_work(&id).join("book.m4b"));
        let mut m4b_path = only.clone().unwrap_or_else(|| PathBuf::from(&m4b));
        let mut dup_decision = dup_decision;
        // a better release for a book that is there: it replaces exactly that book (the old copy is archived)
        let upgrade = slot.lock().hints["request_id"]
            .as_i64()
            .and_then(|rid| app.requests.get(app, rid))
            .and_then(|r| r["upgrade"]["path"].as_str().map(str::to_string))
            .filter(|p| !p.is_empty() && self.library.join(p).is_dir());
        if dup_decision.is_none()
            && let Some(up) = &upgrade
        {
            let entry = app
                .library
                .entries()
                .into_iter()
                .find(|e| s(e, "path") == up)
                .unwrap_or_else(|| json!({"path": up}));
            let mut dup: Map<String, Value> = ["path", "title", "authors", "asin", "format"]
                .iter()
                .map(|k| (k.to_string(), entry.get(*k).cloned().unwrap_or(Value::Null)))
                .collect();
            dup.insert("why".into(), json!("upgrade"));
            dup.insert(
                "quality".into(),
                json!({"old": Self::quality_of(&self.library.join(up)), "new": Self::quality_of(&m4b_path)}),
            );
            let mut j = slot.lock();
            j.duplicate = Some(Value::Object(dup));
            j.dup_decision = Some("replace".into());
            j.info(&t("Ersetzt das vorhandene Hörbuch: {path}", &[("path", up)]));
            dup_decision = Some("replace".into());
        }
        let mut book = matched;
        if s(&book, "source") == "tags" {
            // no lookup: keep what the files say, fill gaps from the folder name
            let mut b = book_from_hints(&slot.lock());
            for (k, v) in Self::said_by_files(slot, &m4b_path) {
                b[k] = v;
            }
            b["source"] = json!("tags");
            book = b;
        } else if s(&book, "source") == "manual" {
            // typed in without a match: what was left empty is taken from the files, as the form says
            let series = book.get("series").is_some(); // named by the person, or taken out (null)
            for (k, v) in Self::said_by_files(slot, &m4b_path) {
                if !(series && k.starts_with("series")) && no_value(&book[&k]) {
                    book[k] = v;
                }
            }
        }
        let own_title = slot.lock().hint("own_title");
        if !own_title.is_empty() {
            book["title"] = json!(own_title); // filed as a book of its own under that title
            book["asin"] = Value::Null;
        }
        // already in the library? ask (or follow the setting) instead of silently adding a "(2)"
        let dup_mode = sval(&s_, "ab_duplicates", "ask");
        if dup_mode != "keep" && dup_decision.is_none() {
            let own = (origin == "library").then(|| rel_to(&source, &self.library));
            let found: Vec<Value> = app
                .library
                .find(&book)
                .into_iter()
                .filter(|d| Some(s(d, "path")) != own.as_deref())
                .collect();
            if let Some(d) = found.first() {
                let mut dup: Map<String, Value> = [
                    "path",
                    "title",
                    "authors",
                    "narrators",
                    "series",
                    "series_position",
                    "asin",
                    "format",
                    "cover",
                    "why",
                ]
                .iter()
                .map(|k| (k.to_string(), d.get(*k).cloned().unwrap_or(Value::Null)))
                .collect();
                let quality = json!({"old": Self::quality_of(&self.library.join(s(d, "path"))), "new": Self::quality_of(&m4b_path)});
                // where the book in the library came from (the folder or download name it was filed from)
                if let Some(o) = app.db.get(&format!("origin:{}", s(d, "path"))) {
                    dup.insert("origin".into(), o["name"].clone());
                }
                if s(d, "why") == "title" {
                    // only author and title are the same: perhaps another work under a short or brand title
                    let name = slot.lock().name.clone();
                    let (old_len, new_len) = (
                        quality["old"]["duration"].as_f64().unwrap_or(0.0),
                        quality["new"]["duration"].as_f64().unwrap_or(0.0),
                    );
                    // names of both (authors and narrators of either are no extra words of the folder name)
                    let mut both = d.clone();
                    let folder_authors = {
                        let j = slot.lock();
                        [j.hint("author"), Self::name_author(&j.name)]
                    };
                    for k in ["authors", "narrators"] {
                        let mut all: Vec<Value> = d[k].as_array().cloned().unwrap_or_default();
                        all.extend(book[k].as_array().cloned().unwrap_or_default());
                        if k == "authors" {
                            // as the tags and the folder write them ("A & B")
                            all.extend(folder_authors.iter().filter(|a| !a.is_empty()).map(|a| json!(a)));
                        }
                        both[k] = Value::Array(all);
                    }
                    let other = if let Some(word) = releases::name_doubt(&name, &both) {
                        Some(t(
                            "der Ordnername nennt „{word}“, das vorhandene heißt nur „{title}“",
                            &[("word", &word), ("title", s(d, "title"))],
                        ))
                    } else if old_len > 0.0 && new_len > 0.0 && (old_len - new_len).abs() / old_len.max(new_len) > 0.15
                    {
                        Some(t(
                            "Laufzeit {new} statt {old} min",
                            &[
                                ("new", &releases::py_round(new_len / 60.0).to_string()),
                                ("old", &releases::py_round(old_len / 60.0).to_string()),
                            ],
                        ))
                    } else {
                        None
                    };
                    if let Some(why) = other {
                        dup.insert("other_work".into(), json!(why));
                        if let Some(rest) = releases::folder_rest(&name, &both) {
                            dup.insert("own_title".into(), json!(format!("{} – {rest}", s(&book, "title"))));
                        }
                    }
                }
                dup.insert("quality".into(), quality);
                let why = match s(d, "why") {
                    "asin" => t("gleiche ASIN", &[]),
                    "title" => t("gleicher Autor und Titel", &[]),
                    _ => t("gleiche Serie und Folge", &[]),
                };
                let where_ = format!("{} ({why})", s(d, "path"));
                if dup_mode == "skip" && slot.lock().taken.is_none() {
                    self.dispose_source(app, slot, &s_);
                    self.cleanup_work(&id);
                    let mut j = slot.lock();
                    j.duplicate = Some(Value::Object(dup));
                    j.m4b = None;
                    j.status = "cancelled".into();
                    j.info(&t(
                        "Übersprungen – schon in der Bibliothek: {where}",
                        &[("where", &where_)],
                    ));
                    return Ok(());
                }
                let mut j = slot.lock();
                j.duplicate = Some(Value::Object(dup));
                j.status = "review".into();
                j.info(&t(
                    "Schon in der Bibliothek: {where} – bitte entscheiden",
                    &[("where", &where_)],
                ));
                return Ok(());
            }
        }
        if let Some(only) = &only {
            m4b_path = only.with_file_name("tagged.m4b");
            std::fs::copy(only, &m4b_path)?;
            slot.lock().m4b = Some(m4b_path.display().to_string());
        }
        {
            let mut j = slot.lock();
            j.status = "tagging".into();
            j.say(&t("Schreibe Tags …", &[]), Some(1.0), "info");
        }
        // cover: the book's own one where it stays (a book of the library keeps its cover) > shop (full
        // resolution) > image in the folder > embedded
        let own_cover = || {
            slot.lock()
                .cover
                .clone()
                .filter(|c| Path::new(c).exists())
                .and_then(|c| std::fs::read(c).ok())
                .or_else(|| tagger::read_cover(&m4b_path))
        };
        let mut cover: Option<Vec<u8>> = if self.keeps_cover(app, slot, &book) {
            own_cover()
        } else {
            None
        };
        if cover.is_some() {
            slot.say(&t("Eigenes Cover behalten", &[]));
        } else if !s(&book, "cover_url").is_empty() && sval(&s_, "ab_cover_source", "audible") == "audible" {
            match audible::fetch_image(s(&book, "cover_url")) {
                Ok(Some(c)) => cover = Some(c),
                Ok(None) => slot.say(&t(
                    "Cover aus dem Shop übersprungen (keine öffentliche Adresse oder kein JPEG/PNG)",
                    &[],
                )),
                Err(e) => slot.say(&t("Cover-Download fehlgeschlagen: {error}", &[("error", &e.0)])),
            }
        }
        if cover.is_none()
            && let Some(c) = slot.lock().cover.clone().filter(|c| Path::new(c).exists())
        {
            cover = std::fs::read(c).ok();
        }
        if cover.is_none() {
            cover = tagger::read_cover(&m4b_path);
        }
        // chapters from Audible when they fit the file
        let ch_mode = sval(&s_, "ab_chapters", "auto");
        if !s(&book, "asin").is_empty() && ch_mode != "files" {
            self.audible_chapters(app, slot, &book, &ch_mode)?;
        }
        if sval(&s_, "chapter_titles", "auto") == "auto" {
            self.tidy_chapters(app, slot, &book)?;
        }
        tagger::write_tags(&m4b_path, &book, &settings, cover.clone())?;
        let root = self.library.clone();
        if root.as_os_str().is_empty() {
            return Err(PipeError::Failed(t(
                "Kein Bibliotheksordner (LIBRARY_DIR) eingerichtet",
                &[],
            )));
        }
        let title = tagger::clean_title(&book, &settings);
        let (folder, filename) = filing::destination(
            &root,
            &book,
            &sval(&s_, "ab_folder_template", ""),
            &sval(&s_, "ab_file_template", ""),
            Some(&title),
        );
        // a book of the library filed anew stays the book it was: it keeps the time it was first seen
        // (a book taken back before: what was noted then – its folder is gone meanwhile, or somebody else's)
        let taken = slot.lock().taken.clone();
        let replaces = origin == "library" && taken.is_none();
        let first_seen = match &taken {
            Some(t) => t.added,
            None => replaces
                .then(|| app.library.added_of(&rel_to(&source, &root)))
                .flatten(),
        };
        // … and the dates of its files: tags, chapters or a new place are no reason for it to look newly added
        let before_times = match &taken {
            Some(t) => Some(media::Times::from_json(&t.times)),
            None => replaces.then(|| app.library.times_before(&rel_to(&source, &root))),
        };
        // what remains to be done once the file is placed: written into the journal, so a restart does the same
        let was = replaces.then(|| rel_to(&source, &root));
        // (a book taken back brings its decisions along: at its old place may be another book)
        let decided = taken.as_ref().map(|t| {
            let from = Path::new(&t.dest).parent().map(|p| crate::library::rel_of(&root, p));
            json!({"settled": t.settled, "from": from})
        });
        let asin_before = match &taken {
            Some(t) => t.matched.as_ref().map(|m| s(m, "asin").to_uppercase()),
            None => was
                .as_deref()
                .and_then(|w| app.library.entry(w))
                .map(|e| s(&e, "asin").to_uppercase()),
        };
        // the other copy that steps aside is taken out for good: what was decided about it goes with it
        let replaced = slot
            .lock()
            .duplicate
            .as_ref()
            .filter(|_| dup_decision.as_deref() == Some("replace"))
            .map(|d| s(d, "path").to_string())
            .filter(|p| Some(p) != was.as_ref());
        let after = json!({"book": book, "added": first_seen, "times": before_times.as_ref().map(media::Times::to_json),
                           "was": was, "decided": decided, "asin_before": asin_before, "replaced": replaced});
        // "Abbrechen" counts until the library is touched; after that the book is filed
        if slot.cancel.load(Ordering::SeqCst) {
            return Err(PipeError::Cancelled);
        }
        // … and the library must still be there: writing the tags takes minutes, and what is filed into the empty mount
        // point is gone once the share is back
        if app.library.looks_away() {
            Self::hold(slot);
            return Ok(());
        }
        // only now – tags and chapters are written – do the old files step aside: an error until here touches nothing
        let mut parked: Vec<Parked> = Vec::new();
        let dup = slot.lock().duplicate.clone();
        if dup_decision.as_deref() == Some("replace")
            && let Some(d) = &dup
        {
            parked.push(self.plan_park(app, &id, s(d, "path"), "archive"));
        }
        if replaces {
            // the new M4B replaces the old files of this very book
            let mode = sval(&s_, "ab_library_originals", "archive");
            let own = self.plan_park(app, &id, &rel_to(&source, &root), &mode);
            let twice = own
                .as_ref()
                .is_some_and(|o| parked.iter().flatten().any(|p| p.1 == o.1));
            if !twice {
                parked.push(own);
            }
        }
        if parked.iter().any(Option::is_some) {
            self.journal(app, slot, &parked, None, &after);
            for p in &parked {
                if let Err(e) = self.do_park(app, p) {
                    for p in parked.iter().rev() {
                        self.unpark(app, p);
                    }
                    slot.lock().filing = None;
                    return Err(e);
                }
            }
        }
        // existing author/series folders win, even when spelled a little differently
        let wanted = filing::reuse_existing(&root, &folder);
        // the folder of the book that is replaced stays the book's folder – renamed when the new data asks for
        // another place, never made anew: Audiobookshelf knows a book by its folder (it stays the same book, not
        // a new one under "recently added"), and Plex keeps it when the path stays
        let kept: Vec<PathBuf> = parked
            .iter()
            .flatten()
            .filter(|(_, o, m)| m.starts_with("in:") && o.is_dir())
            .map(|(_, o, _)| o.clone())
            .collect();
        // a book that shares its folder with others stays in it: nothing of the folder is renamed or cleared
        let home = parked
            .iter()
            .flatten()
            .any(|(_, o, m)| m.starts_with("own:") && *o == wanted);
        let mut moved_from: Option<PathBuf> = None;
        let folder = if home {
            wanted
        } else if let Some(old) = kept.iter().find(|o| **o == wanted) {
            old.clone()
        } else if let Some(old) = kept.last().filter(|o| !wanted.exists() && !wanted.starts_with(o)) {
            self.journal(app, slot, &parked, Some((&wanted, &filename)), &after);
            let renamed = wanted
                .parent()
                .map_or(Ok(()), std::fs::create_dir_all)
                .and_then(|()| std::fs::rename(old, &wanted));
            if renamed.is_ok() {
                moved_from = Some(old.clone());
                wanted
            } else {
                filing::unique_folder(&wanted)
            }
        } else {
            filing::unique_folder(&wanted)
        };
        let reused = home || moved_from.is_some() || kept.contains(&folder);
        let created = (!folder.exists()).then(|| folder.clone());
        let placed = (|| -> Res<PathBuf> {
            std::fs::create_dir_all(&folder)?;
            tagger::write_sidecars(&folder, &book, &s_, cover.as_deref())?;
            self.journal(app, slot, &parked, Some((&folder, &filename)), &after);
            Ok(filing::place(&m4b_path, &folder, &filename)?)
        })();
        let dest = match placed {
            Ok(d) => d,
            Err(e) => {
                if created.is_some() || reused {
                    remove_written(&folder, &filename); // what was written there (cover, desc.txt) goes again …
                }
                if let Some(c) = created {
                    let _ = std::fs::remove_dir(c); // … with the new folder, when nothing else is in it
                }
                if let Some(old) = &moved_from {
                    let _ = std::fs::rename(&folder, old);
                }
                for p in parked.iter().rev() {
                    self.unpark(app, p); // … and the old copy comes back
                }
                slot.lock().filing = None;
                return Err(e);
            }
        };
        slot.lock().dest = Some(dest.display().to_string());
        for p in &parked {
            self.settle_for(slot, p); // only now: delete or archive the old copy
        }
        // the book is in the library: from here on nothing fails the job, and a restart only finishes it
        slot.lock().filing = Some(json!({"placed": dest, "after": after}));
        self.save(app);
        let left = self.filed(app, slot, &dest, &after);
        let mut j = slot.lock();
        Self::close(&mut j);
        j.say(
            &t(
                "Abgelegt: {path}",
                &[("path", &rel_to(&dest.display().to_string(), &root))],
            ),
            Some(1.0),
            "info",
        );
        if let Some(left) = left {
            j.info(&left); // the card says it, not only the log
        }
        drop(j);
        crate::mediaservers::request_scans(app);
        app.requests.settle_pending(app);
        Ok(())
    }

    /// Everything that follows a book file placed in the library – while filing, or after a restart that came in
    /// between. `after` is what `finish` noted in the journal. Returns what to tell about the source, if anything.
    fn filed(&self, app: &Arc<App>, slot: &JobRef, dest: &Path, after: &Value) -> Option<String> {
        let s_ = app.settings();
        let root = self.library.clone();
        let folder = dest.parent().unwrap_or(Path::new(""));
        let rel = rel_to(&folder.display().to_string(), &root);
        let was = after["was"].as_str();
        let book = &after["book"];
        // (a note of an older version says too little about the book: the next scan reads it from the file)
        let known = !s(book, "title").is_empty();
        if known && sbool(&s_, "write_abs", true) {
            let d = probe_cached(dest)["duration"]
                .as_f64()
                .filter(|d| *d != 0.0)
                .unwrap_or_else(|| slot.lock().duration);
            if let Err(e) = tagger::write_abs_metadata(folder, book, &encoder::file_chapters(dest), d) {
                slot.lock().say(
                    &t("metadata.json nicht geschrieben: {error}", &[("error", &e.to_string())]),
                    None,
                    "warn",
                );
            }
        }
        if !after["times"].is_null() {
            if let Some(was) = was.filter(|w| *w != rel) {
                app.library.forget_held(was);
            }
            app.library
                .put_back_times(&rel, media::Times::from_json(&after["times"]));
        }
        if known {
            app.library.add(dest, book);
        }
        if let Some(t) = after["added"].as_f64() {
            app.library.keep_added(&rel, t);
        }
        if let Some(gone) = after["replaced"].as_str() {
            app.health.forget(app, gone);
        }
        if let Some(was) = was {
            app.health.carry_over(&app.db, was, &rel);
        }
        let decided = &after["decided"];
        app.health
            .give_settled(&app.db, &rel, &decided["settled"], decided["from"] != json!(rel));
        // the new book is looked at for the tidy-up lists at once
        app.health.recheck(app, &rel);
        let (by_hand, name) = {
            let j = slot.lock();
            (j.by_hand, j.name.clone())
        };
        if by_hand {
            let mut codes = crate::health::SETTLED_BY_CHOICE.to_vec();
            // the same edition picked again: the person says this is the book the ASIN stands for
            let asin = s(book, "asin").to_uppercase();
            if !asin.is_empty() && after["asin_before"] == json!(asin) {
                codes.push("asin_shared");
            }
            app.health.settle(&app.db, &rel, &codes, "admin");
        }
        app.publish("library");
        // remembered, so a later conflict can say which download or folder this book came from
        let _ = app
            .db
            .put(&format!("origin:{rel}"), &json!({"name": name, "time": now()}));
        // (the job's notes stay until all of it is done, see `close`: a restart in between does the rest)
        let left = self.dispose_source(app, slot, &s_);
        let id = slot.id();
        self.drop_only_copy(&id);
        self.cleanup_work(&id);
        left
    }

    /// The book is filed and nothing is left to do: the job is done, and all it noted for a restart goes in one step.
    fn close(j: &mut Job) {
        j.status = "done".into();
        j.error = None;
        j.m4b = None;
        j.filing = None;
        j.taken = None;
    }

    /// Write down what filing is about to change – saved before it happens.
    fn journal(&self, app: &App, slot: &JobRef, parked: &[Parked], target: Option<(&Path, &str)>, after: &Value) {
        {
            let mut j = slot.lock();
            let list: Vec<Value> = parked.iter().flatten().map(|(h, o, m)| json!([h, o, m])).collect();
            let mut f = json!({"parked": list, "after": after});
            if let Some((folder, file)) = target
                && let Some(size) = j
                    .m4b
                    .as_deref()
                    .and_then(|m| std::fs::metadata(m).ok())
                    .map(|m| m.len())
            {
                f["folder"] = json!(folder);
                f["file"] = json!(file);
                f["size"] = json!(size);
            }
            j.filing = Some(f);
        }
        self.save(app);
    }

    /// What waited for the library: filings interrupted by a stop that could not be undone at the start, and books
    /// ready to be filed.
    pub fn recover_pending(&self, app: &Arc<App>) {
        for slot in self.all() {
            let held = slot.lock().held;
            if held && !app.library.looks_away() {
                slot.lock().held = false;
                self.schedule(app, &slot);
            }
            let pending = {
                let j = slot.lock();
                j.status == "queued" && j.filing.is_some()
            };
            if !pending {
                continue;
            }
            self.recover_filing(app, &slot);
            if slot.lock().filing.is_none() {
                self.save(app);
                self.schedule(app, &slot);
            }
        }
    }

    /// `settle` for a job: what happened is told at it.
    fn settle_for(&self, slot: &JobRef, parked: &Parked) {
        let msg = self.settle(parked).unwrap_or_else(|e| e.to_string());
        if !msg.is_empty() {
            slot.say(&msg);
        }
    }

    /// After a restart during filing: the M4B made it into the library -> finish; it did not -> put the old
    /// copies back. Nothing is lost or filed twice.
    fn recover_filing(&self, app: &Arc<App>, slot: &JobRef) {
        // a share that is not mounted shows an empty folder: nothing is touched and the note kept (`recover_pending`)
        if app.library.looks_away() || std::fs::read_dir(&self.library).map_or(true, |mut rd| rd.next().is_none()) {
            slot.say(&t("Wartet, bis die Bibliothek erreichbar ist", &[]));
            return;
        }
        let (f, m4b) = {
            let j = slot.lock();
            (j.filing.clone().unwrap_or(json!({})), j.m4b.clone())
        };
        let parked: Vec<Parked> = f["parked"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|p| {
                p.as_array().filter(|a| a.len() == 3).map(|a| {
                    Some((
                        PathBuf::from(a[0].as_str().unwrap_or("")),
                        PathBuf::from(a[1].as_str().unwrap_or("")),
                        a[2].as_str().unwrap_or("").to_string(),
                    ))
                })
            })
            .collect();
        // (noted once the old copies were dealt with: it is filed)
        let mut placed = f["placed"].as_str().map(PathBuf::from);
        if let Some(folder) = f["folder"].as_str().filter(|x| !x.is_empty()) {
            filing::remove_partials(Path::new(folder));
            let cand = Path::new(folder).join(s(&f, "file"));
            let m4b_there = m4b.as_deref().is_some_and(|m| Path::new(m).exists());
            if !m4b_there && cand.is_file() && std::fs::metadata(&cand).ok().map(|m| m.len()) == f["size"].as_u64() {
                placed = Some(cand);
            }
        }
        if let Some(placed) = placed {
            for p in &parked {
                self.settle_for(slot, p);
            }
            let after = {
                let mut j = slot.lock();
                j.dest = Some(placed.display().to_string());
                j.status = "done".into();
                match &f["after"] {
                    Value::Null => json!({"book": j.matched}), // the note of an older version
                    after => after.clone(),
                }
            };
            let left = self.filed(app, slot, &placed, &after);
            let mut j = slot.lock();
            Self::close(&mut j);
            j.say(
                &t(
                    "Nach Neustart: war schon abgelegt – {path}",
                    &[("path", &rel_to(&placed.display().to_string(), &self.library))],
                ),
                Some(1.0),
                "info",
            );
            if let Some(left) = left {
                j.info(&left);
            }
            drop(j);
            crate::mediaservers::request_scans(app);
            app.requests.settle_pending(app);
        } else {
            let target = f["folder"].as_str().filter(|x| !x.is_empty()).map(PathBuf::from);
            for (hidden, old, mode) in parked.iter().rev().flatten() {
                // the old folder itself was kept (and maybe renamed): what was written into it now goes, the folder
                // gets its name back
                let Some(target) = &target else { break };
                if mode.starts_with("in:") && !old.exists() && target.is_dir() {
                    remove_unfinished(target, hidden, &f);
                    let _ = std::fs::rename(target, old);
                } else if old == target {
                    remove_unfinished(old, hidden, &f);
                }
            }
            // noted before anything goes back: run a second time, nothing that came back may be taken for new
            if target.is_some() {
                slot.lock().filing = Some(json!({"parked": f["parked"]}));
                self.save(app);
            }
            for p in parked.iter().rev() {
                self.unpark(app, p);
            }
            if !parked.is_empty() {
                slot.say(&t("Nach Neustart: alte Fassung wieder an ihren Platz gestellt", &[]));
            }
        }
        slot.lock().filing = None;
    }

    /// Where the old files of a book would be set aside (a hidden folder beside it) – nothing is moved yet, so it can
    /// be written down first. The mode is marked "in:" (the folder holds this book only: all of it steps aside, the
    /// folder itself stays for the new copy) or "own:" (other books are in the folder too: only this book's files).
    /// None: nothing to set aside. The library's own folder is never touched.
    fn plan_park(&self, app: &App, id: &str, rel: &str, mode: &str) -> Parked {
        let old = real(&self.library.join(rel));
        if !old.starts_with(&self.library) || old == self.library || !old.is_dir() {
            return None;
        }
        let hidden = filing::free_path(
            &old.parent()
                .unwrap_or(Path::new(""))
                .join(format!(".br-alt-{id}-{}", base_name(&old.display().to_string()))),
        );
        let how = if app.library.shares_folder(&old) { "own" } else { "in" };
        Some((hidden, old, format!("{how}:{mode}")))
    }

    /// The files of the book in `folder` and what lies beside them for it – all that moves when the folder also holds
    /// other books.
    fn own_files(&self, folder: &Path) -> Vec<String> {
        let mut files = crate::library::own_only(&self.library, folder);
        for name in SIDECARS.iter().chain(crate::library::COVER_FILES.iter()) {
            if media::is_regular(&folder.join(name)) && !files.iter().any(|f| f == name) {
                files.push(name.to_string());
            }
        }
        files
    }

    /// Set the files aside (renames, no copies). Half way and failing: everything goes back.
    fn do_park(&self, app: &App, parked: &Parked) -> Res<()> {
        let Some((hidden, old, mode)) = parked else {
            return Ok(());
        };
        let own = mode.starts_with("own:");
        let names: Vec<std::ffi::OsString> = if own {
            self.own_files(old).into_iter().map(Into::into).collect()
        } else {
            std::fs::read_dir(old)?.flatten().map(|e| e.file_name()).collect()
        };
        std::fs::create_dir(hidden)?;
        for name in &names {
            let to = hidden.join(name);
            let moved = to
                .parent()
                .map_or(Ok(()), std::fs::create_dir_all)
                .and_then(|()| std::fs::rename(old.join(name), &to));
            if let Err(e) = moved {
                self.unpark(app, parked);
                return Err(e.into());
            }
        }
        if own {
            for name in &names {
                if let Some(dir) = Path::new(name).parent().filter(|d| !d.as_os_str().is_empty()) {
                    let _ = std::fs::remove_dir(old.join(dir)); // an emptied CD folder (only if empty)
                }
            }
        }
        app.library.remove(&old.join("x"));
        Ok(())
    }

    /// The old files go back to their place. What cannot (the name is taken) stays where it is seen.
    fn unpark(&self, app: &App, parked: &Parked) {
        let Some((hidden, old, _)) = parked else { return };
        if !hidden.is_dir() {
            return;
        }
        if old.is_dir() {
            merge_back(hidden, old); // the folder is still there: its files go back into it
        } else {
            let _ = std::fs::rename(hidden, old); // the folder itself was put aside (or is gone): it comes back
        }
        if hidden.is_dir() {
            self.make_visible(hidden, old);
        }
        app.library.refresh(&crate::library::rel_of(&self.library, old)); // `do_park` took it out of the list
    }

    /// Set-aside files that could neither go back nor away must not stay in a hidden folder nobody looks into: a
    /// folder beside the book, left out by the library ("_…") but there on the share.
    fn make_visible(&self, hidden: &Path, old: &Path) -> PathBuf {
        let name = base_name(&old.display().to_string());
        let visible = filing::free_path(&old.parent().unwrap_or(Path::new("")).join(format!("_ersetzt - {name}")));
        let at = if std::fs::rename(hidden, &visible).is_ok() {
            visible
        } else {
            hidden.to_path_buf()
        };
        text::warn(
            &name,
            &t(
                "Alte Fassung liegt unter {path}",
                &[("path", &at.display().to_string())],
            ),
        );
        at
    }

    /// The new copy is filed (or the book was to be deleted): the set-aside files are deleted or moved to `_ersetzt`.
    /// Says what happened; an error names where the files are instead.
    fn settle(&self, parked: &Parked) -> Res<String> {
        let Some((hidden, old, mode)) = parked else {
            return Ok(String::new());
        };
        if !hidden.is_dir() {
            return Ok(String::new()); // settled before (recovery after a restart)
        }
        let rel = rel_to(&old.display().to_string(), &self.library);
        let mode = mode.rsplit(':').next().unwrap_or(mode);
        let done = if mode == "delete" {
            std::fs::remove_dir_all(hidden)
                .map(|()| t("Alte Dateien gelöscht: {path}", &[("path", &rel)]))
                .map_err(|e| e.to_string())
        } else {
            self.put_away(hidden, old, &self.replaced_bin(), &rel)
                .map(|target| {
                    t(
                        "Alte Fassung verschoben nach {path}",
                        &[("path", &target.display().to_string())],
                    )
                })
                .map_err(|e| e.to_string())
        };
        let done = done.map_err(|e| {
            let at = self.make_visible(hidden, old);
            PipeError::Failed(t(
                "Alte Fassung nicht weggeräumt ({error}) – sie liegt unter {path}",
                &[("error", &e), ("path", &at.display().to_string())],
            ))
        });
        let _ = std::fs::remove_dir(old); // emptied, and the new copy went elsewhere: the folder goes (only if empty)
        remove_empty_parents(old.parent().unwrap_or(Path::new("")), &self.library);
        done
    }

    fn audible_chapters(&self, app: &Arc<App>, slot: &JobRef, book: &Value, mode: &str) -> Res<()> {
        let region = if s(book, "region").is_empty() {
            "de"
        } else {
            s(book, "region")
        };
        let Some(data) = app.providers.client.chapters(s(book, "asin"), region) else {
            return Ok(());
        };
        let chs = data["chapters"].as_array().cloned().unwrap_or_default();
        let aud = match data["runtime_ms"].as_f64().unwrap_or(0.0) / 1000.0 {
            0.0 => chs.last().and_then(|c| c["start"].as_f64()).unwrap_or(0.0),
            x => x,
        };
        let (m4b, duration) = {
            let j = slot.lock();
            (PathBuf::from(j.m4b.clone().unwrap_or_default()), j.duration)
        };
        let dur = probe_cached(&m4b)["duration"]
            .as_f64()
            .filter(|d| *d != 0.0)
            .unwrap_or(duration);
        if aud == 0.0 || dur == 0.0 {
            return Ok(());
        }
        let diff = (dur - aud).abs() / aud;
        let current = encoder::file_chapters(&m4b);
        if (dur - aud).abs() > (0.02 * aud).max(2.0) {
            slot.say(&t(
                "Audible-Kapitel passen nicht (Laufzeit weicht {diff} % ab) – behalte eigene",
                &[("diff", &crate::settings::number((diff * 1000.0).round() / 10.0))],
            ));
            return Ok(());
        }
        if mode == "auto" && !encoder::looks_generic(&current) {
            // real names – but made mostly of text every track repeated: with as many chapters as the shop
            // has, its names are the better ones (the starts stay those of the tracks)
            let repetitive = slot.lock().converted_info["repetitive"] == true;
            if repetitive && chs.len() == current.len() {
                let named: Vec<Chapter> = current
                    .iter()
                    .zip(&chs)
                    .map(|(c, a)| Chapter {
                        start: c.start,
                        title: a["title"]
                            .as_str()
                            .map(str::trim)
                            .filter(|x| !x.is_empty())
                            .map_or_else(|| c.title.clone(), str::to_string),
                    })
                    .collect();
                self.rechapter(app, &m4b, &named)?;
                slot.say(&t(
                    "{n} Kapitelnamen von Audible übernommen (Laufzeit und Kapitelzahl passen)",
                    &[("n", &named.len().to_string())],
                ));
            }
            return Ok(());
        }
        let scale = dur / aud;
        let chapters: Vec<Chapter> = chs
            .iter()
            .enumerate()
            .map(|(i, c)| Chapter {
                start: c["start"].as_f64().unwrap_or(0.0) * scale,
                title: c["title"]
                    .as_str()
                    .filter(|x| !x.is_empty())
                    .map(str::to_string)
                    .unwrap_or_else(|| t("Kapitel {n}", &[("n", &(i + 1).to_string())])),
            })
            .collect();
        self.rechapter(app, &m4b, &chapters)?;
        slot.say(&t(
            "{n} Kapitel von Audible übernommen",
            &[("n", &chapters.len().to_string())],
        ));
        Ok(())
    }

    fn rechapter(&self, app: &App, m4b: &Path, chapters: &[Chapter]) -> Res<()> {
        // hidden and no audio extension: a media server scanning meanwhile does not see a second book
        let tmp = m4b.with_file_name(format!(
            ".{}.hw-new",
            m4b.file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default()
        ));
        let runner = Runner::new(Arc::new(AtomicBool::new(false)));
        encoder::remux(m4b, &tmp, Some(chapters), &runner, &app.cfg.nice)?;
        tagger::copy_tags(m4b, &tmp)?;
        std::fs::rename(&tmp, m4b)?;
        Ok(())
    }

    /// What a book is called – these go from its chapter names: title, series, authors.
    pub(crate) fn known_names(book: &Value) -> Vec<String> {
        let mut out: Vec<String> = ["title", "series"]
            .iter()
            .map(|k| s(book, k).trim().to_string())
            .filter(|x| !x.is_empty())
            .collect();
        out.extend(
            book["authors"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(|a| a.trim().to_string())
                .filter(|a| !a.is_empty()),
        );
        out
    }

    /// The language for "Kapitel N" / "Chapter N": the book's, else the download's.
    pub(crate) fn chapter_lang(book: &Value, name: &str) -> String {
        [
            releases::book_language(book),
            // the folder of a book in the library is no release name: the title's own words mark no language
            crate::matching::language(name, book).0,
            releases::guess_language(name),
        ]
        .into_iter()
        .find(|l| !l.is_empty())
        .unwrap_or_default()
    }

    /// What cleaning the chapter names of a finished M4B would do – nothing is written. None: fewer than two chapters.
    /// Names that would only be numbered ("Kapitel 7") are first looked for online: Audible's chapters of the
    /// book, or the track names of the CD – adopted only when they surely belong to the file.
    pub fn plan_tidy(&self, app: &App, m4b: &Path, book: &Value, name: &str) -> Option<TidyPlan> {
        let current = encoder::file_chapters(m4b);
        if current.len() < 2 {
            return None;
        }
        let titles: Vec<String> = current.iter().map(|c| c.title.clone()).collect();
        let lang = Self::chapter_lang(book, name);
        let known = Self::known_names(book);
        let cleaned = crate::chapters::clean_titles(&titles, &known, &lang);
        let (mut names, mut reasons) = (cleaned.names, cleaned.reasons);
        let numbered = reasons
            .iter()
            .filter(|r| r.iter().any(|c| matches!(*c, "numbered" | "all_numbered")))
            .count();
        if numbered * 2 >= current.len()
            && sbool(&app.settings(), "ab_fallback", true)
            && let Some((online, source)) = self.online_names(app, book, m4b, &current, &known, &lang)
        {
            names = online;
            reasons = vec![vec![source]; current.len()];
        }
        let wanted = current
            .iter()
            .zip(&names)
            .map(|(c, title)| Chapter {
                start: c.start,
                title: title.clone(),
            })
            .collect();
        Some(TidyPlan {
            current,
            wanted,
            reasons,
        })
    }

    /// Real chapter names from outside for a file whose own are only numbers: Audible's chapters (the book has an
    /// ASIN) or the tracks of a CD at Apple Music. Only when the length and the structure agree.
    fn online_names(
        &self,
        app: &App,
        book: &Value,
        m4b: &Path,
        current: &[Chapter],
        known: &[String],
        lang: &str,
    ) -> Option<(Vec<String>, &'static str)> {
        let region = sval(&app.settings(), "ab_region", "de");
        let dur = probe_cached(m4b)["duration"].as_f64().unwrap_or(0.0);
        let asin = s(book, "asin");
        let finish = |names: Vec<String>, source: &'static str| {
            // the names go through the same cleaning as any (a repeated title in front of every track goes)
            let cleaned = crate::chapters::clean_titles(&names, known, lang).names;
            (!crate::chapters::looks_generic(&cleaned)).then_some((cleaned, source))
        };
        if !asin.is_empty()
            && let Some(data) = app.providers.client.chapters(asin, &region)
        {
            let chs = data["chapters"].as_array().cloned().unwrap_or_default();
            let shop_len = match data["runtime_ms"].as_f64().unwrap_or(0.0) / 1000.0 {
                0.0 => chs.last().and_then(|c| c["start"].as_f64()).unwrap_or(0.0),
                x => x,
            };
            let titles: Vec<String> = chs.iter().map(|c| s(c, "title").to_string()).collect();
            if let Some(names) = crate::chapters::adopt_audible(current.len(), dur, shop_len, &titles)
                && let Some(done) = finish(names, "audible")
            {
                return Some(done);
            }
        }
        let hints = json!({"title": s(book, "title"), "author": book["authors"].as_array().and_then(|a| a.first()).cloned().unwrap_or(Value::Null)});
        let starts: Vec<f64> = current.iter().map(|c| c.start).collect();
        for tracks in app.providers.cd_tracklists(&hints, &region).ok()? {
            if let Some(names) = crate::chapters::adopt_tracks(&starts, dur, &tracks)
                && let Some(done) = finish(names, "applemusic")
            {
                return Some(done);
            }
        }
        None
    }

    /// Clean the chapter names of a finished M4B in place (a library book, or "Kapitel aufräumen"): the rules
    /// of `chapters::clean_titles`; the chapter starts stay. (changed, first, last) – or None when nothing changed.
    /// The decisions go to the log.
    pub fn tidy_file(&self, app: &App, m4b: &Path, book: &Value, name: &str) -> Res<Option<(usize, String, String)>> {
        let Some(plan) = self.plan_tidy(app, m4b, book, name) else {
            return Ok(None);
        };
        let changed = plan.changed();
        if changed == 0 {
            return Ok(None);
        }
        self.rechapter(app, m4b, &plan.wanted)?;
        let label = if name.is_empty() {
            s(book, "title").to_string()
        } else {
            name.to_string()
        };
        plan.log(&label);
        let (first, last) = (
            plan.wanted[0].title.clone(),
            plan.wanted[plan.wanted.len() - 1].title.clone(),
        );
        Ok(Some((changed, first, last)))
    }

    /// Chapters that are only numbers are numbered 1, 2, 3 … in their real order, in the book's language;
    /// real but cluttered names (one M4B with "Book Title: Chapter One - …") are cleaned like track names.
    fn tidy_chapters(&self, app: &Arc<App>, slot: &JobRef, book: &Value) -> Res<()> {
        let (m4b, name) = {
            let j = slot.lock();
            (PathBuf::from(j.m4b.clone().unwrap_or_default()), j.name.clone())
        };
        let current = encoder::file_chapters(&m4b);
        if current.len() < 2 {
            return Ok(());
        }
        if !encoder::looks_generic(&current) {
            if let Some((n, first, last)) = self.tidy_file(app, &m4b, book, &name)? {
                slot.say(&t(
                    "{n} Kapitelnamen aufgeräumt: {first} … {last}",
                    &[("n", &n.to_string()), ("first", &first), ("last", &last)],
                ));
            }
            return Ok(());
        }
        let lang = Some(Self::chapter_lang(book, &name))
            .filter(|l| !l.is_empty())
            .unwrap_or_else(|| "de".into());
        let wanted = encoder::numbered_chapters(&current, &lang);
        if current.iter().map(|c| &c.title).eq(wanted.iter().map(|c| &c.title)) {
            return Ok(());
        }
        self.rechapter(app, &m4b, &wanted)?;
        slot.say(&t(
            "Kapitel neu nummeriert: {first} … {last}",
            &[("first", &wanted[0].title), ("last", &wanted[wanted.len() - 1].title)],
        ));
        Ok(())
    }

    /// The job's download goes away. None: done (or nothing to do); else what to say – it stays in the inbox.
    fn dispose_source(&self, app: &App, slot: &JobRef, s_: &Map<String, Value>) -> Option<String> {
        let (origin, source, taken) = {
            let j = slot.lock();
            (j.origin.clone(), j.source.clone(), j.taken.is_some())
        };
        // a book taken back has left its source long ago: what lies there now is somebody else's
        if origin != "inbox" || taken {
            return None;
        }
        let msg = self.dispose_path(app, Path::new(&source), s_)?;
        slot.say(&msg);
        Some(msg)
    }

    /// The download could not be cleared away: remembered (also when the job is gone), so the same files are not
    /// imported again and again.
    fn left_behind(&self, app: &App, path: &Path, error: &str) -> String {
        let mut left = self.left(app);
        left.retain(|p, _| Path::new(p).exists());
        left.insert(path.display().to_string(), json!(signature(path)));
        let _ = app.db.put("inbox_left", &Value::Object(left));
        let msg = t(
            "Original bleibt im Eingang, es ließ sich nicht wegräumen: {error}",
            &[("error", error)],
        );
        text::warn(&base_name(&path.display().to_string()), &msg);
        msg
    }

    fn left(&self, app: &App) -> Map<String, Value> {
        app.db
            .get("inbox_left")
            .and_then(|v| v.as_object().cloned())
            .unwrap_or_default()
    }

    /// Already imported, and nothing about it changed since it could not be cleared away.
    fn still_left(&self, app: &App, path: &Path) -> bool {
        self.left(app)
            .get(&path.display().to_string())
            .is_some_and(|sig| *sig == json!(signature(path)))
    }

    /// Put away what is done with (`item`, which stood at `original`): into the NAS's own recycle bin when the share
    /// has one – same disk, so only a rename, kept below the share's path, emptied by the NAS – else into our bin
    /// `own` as `rel`, noted for the period. Returns where it went.
    fn put_away(&self, item: &Path, original: &Path, own: &Path, rel: &str) -> std::io::Result<PathBuf> {
        if self.nas_bin.load(Ordering::SeqCst)
            && let Some((bin, share)) = original.parent().and_then(crate::trash::nas_bin)
            && let Ok(below) = original.strip_prefix(&share)
        {
            let target = filing::free_path(&bin.join(below));
            move_path(item, &target)?;
            return Ok(target);
        }
        let target = filing::free_path(&own.join(rel));
        crate::trash::file(own, &target, || move_path(item, &target))?;
        Ok(target)
    }

    /// The NAS recycle bin things are put away into instead of `_fertig`/`_ersetzt` – None: our own bins.
    pub fn nas_bins(&self) -> Vec<PathBuf> {
        if !self.nas_bin.load(Ordering::SeqCst) {
            return Vec::new();
        }
        let mut out: Vec<PathBuf> = [&self.inbox, &self.library]
            .iter()
            .filter(|p| !p.as_os_str().is_empty())
            .filter_map(|p| crate::trash::nas_bin(p).map(|(b, _)| b))
            .collect();
        out.dedup();
        out
    }

    /// Where originals from the inbox go once converted.
    pub fn done_bin(&self) -> PathBuf {
        self.inbox.join("_fertig")
    }

    /// Where old versions from the library go when replaced or deleted.
    pub fn replaced_bin(&self) -> PathBuf {
        let base = if self.inbox.as_os_str().is_empty() {
            self.work_dir.parent().unwrap_or(Path::new("")).to_path_buf()
        } else {
            self.inbox.clone()
        };
        base.join("_ersetzt")
    }

    /// An inbox entry is done with: to `_fertig` (default) or deleted. None: gone; else what to say.
    fn dispose_path(&self, app: &App, path: &Path, s_: &Map<String, Value>) -> Option<String> {
        if !path.exists() {
            return None;
        }
        let gone = if sval(s_, "ab_originals", "archive") == "delete" {
            remove_any(path)
        } else {
            let rel = rel_to(&path.display().to_string(), &self.inbox);
            self.put_away(path, path, &self.done_bin(), &rel).map(|_| ())
        };
        if let Err(e) = gone {
            return Some(self.left_behind(app, path, &e.to_string()));
        }
        remove_empty_parents(path.parent().unwrap_or(Path::new("")), &self.inbox);
        None
    }

    /// A pack volume recognised as a book we already have: skip it before converting (chosen ones are not).
    fn skip_owned_volume(&self, app: &Arc<App>, slot: &JobRef) -> bool {
        let (pack, matched, id) = {
            let j = slot.lock();
            (j.pack.clone(), j.matched.clone(), j.id.clone())
        };
        let (Some(pack), Some(m)) = (pack, matched) else {
            return false;
        };
        if pack["chosen"] == true || s(&m, "title").is_empty() {
            return false;
        }
        let found = app.library.find(&m);
        let Some(first) = found.first() else { return false };
        if slot.lock().taken.is_some() {
            return false;
        }
        self.dispose_source(app, slot, &app.settings());
        self.cleanup_work(&id);
        let mut j = slot.lock();
        j.status = "cancelled".into();
        j.info(&t(
            "Übersprungen – schon in der Bibliothek: {where}",
            &[("where", s(first, "path"))],
        ));
        true
    }

    /// The job failed: its files go to `_failed`, and only then it says so – with the place they are in now. Told
    /// before, "try again" was offered for a folder that was just being moved.
    fn fail(&self, app: &Arc<App>, slot: &JobRef, msg: &str) {
        if slot.lock().taken.is_some() {
            // a book taken back goes back into the library instead – the error is told, the book is not lost
            slot.lock().say(&t("Fehler: {error}", &[("error", msg)]), None, "error");
            self.put_back_or_keep(app, slot);
            let mut j = slot.lock();
            if j.status == "done" {
                j.error = Some(msg.to_string());
            }
            return;
        }
        let (id, origin, source, rel) = {
            let mut j = slot.lock();
            j.m4b = None;
            (j.id.clone(), j.origin.clone(), j.source.clone(), j.rel.clone())
        };
        self.cleanup_work(&id);
        let src = Path::new(&source);
        let moved = (origin == "inbox" && src.exists()).then(|| {
            let target = filing::free_path(&self.inbox.join("_failed").join(&rel));
            move_path(src, &target).map(|()| {
                remove_empty_parents(src.parent().unwrap_or(Path::new("")), &self.inbox);
                target
            })
        });
        let mut j = slot.lock();
        j.say(&t("Fehler: {error}", &[("error", msg)]), None, "error");
        match moved {
            Some(Ok(target)) => {
                if target.is_dir() {
                    let _ = std::fs::write(target.join("FEHLER.txt"), format!("{msg}\n\n{}\n", j.log.join("\n")));
                }
                j.dest = Some(target.display().to_string());
            }
            Some(Err(e)) => j.info(&t(
                "Verschieben nach _failed fehlgeschlagen: {error}",
                &[("error", &e.to_string())],
            )),
            None => {}
        }
        j.error = Some(msg.to_string());
        j.status = "failed".into();
    }
}

/// A job ended up done / review / failed: the request hears about it, and a notification goes out.
fn book_event(app: &Arc<App>, slot: &JobRef) {
    let job = slot.lock().to_dict(true);
    app.requests.on_job(app, &job);
    let about = About::Job(s(&job, "id"));
    let m = job["match"].clone();
    let name = if s(&m, "title").is_empty() {
        s(&job, "name").to_string()
    } else {
        s(&m, "title").to_string()
    };
    let who = m["authors"]
        .as_array()
        .map(|a| a.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(", "))
        .unwrap_or_default();
    // (done with an error: a book taken back that went back into the library because filing it failed)
    let status = if job["error"].is_string() {
        "failed"
    } else {
        s(&job, "status")
    };
    match status {
        "done" => {
            let where_ = job["dest"]
                .as_str()
                .map(|d| rel_to(d, &app.cfg.library))
                .unwrap_or_default();
            let mut text = name.clone();
            if !who.is_empty() {
                text.push_str(&format!(" – {who}"));
            }
            if !where_.is_empty() {
                text.push_str(&format!("\n{where_}"));
            }
            app.notifier
                .send_about("filed", &t("Hörbuch abgelegt", &[]), &text, None, about);
        }
        "review" if !job["duplicate"].is_null() => app.notifier.send_about(
            "duplicate",
            &t("Schon in der Bibliothek", &[]),
            &format!("{}\n→ {}", s(&job, "name"), s(&job["duplicate"], "path")),
            None,
            about,
        ),
        "review" => app.notifier.send_about(
            "review",
            &t("Hörbuch braucht Prüfung", &[]),
            &format!("{}\n{}", s(&job, "name"), s(&job, "message")),
            None,
            about,
        ),
        "failed" => app.notifier.send_about(
            "failed",
            &t("Fehler bei einem Hörbuch", &[]),
            format!("{}\n{}", s(&job, "name"), s(&job, "error")).trim(),
            Some(4),
            about,
        ),
        _ => {}
    }
}

/// The log line for names that were given their UTF-8 spelling.
pub fn renamed_note(renamed: &[String]) -> String {
    let first = renamed.last().map(String::as_str).unwrap_or("");
    match renamed.len() {
        1 => t(
            "Name in UTF-8 umgeschrieben (er war im alten Windows-Zeichensatz gespeichert): {name}",
            &[("name", first)],
        ),
        n => t(
            "{n} Namen in UTF-8 umgeschrieben (sie waren im alten Windows-Zeichensatz gespeichert): {name}",
            &[("n", &n.to_string()), ("name", first)],
        ),
    }
}

/// The request a download waits for a decision on (a failed or stopped one has told its request already).
fn waiting_request(slot: &JobRef) -> Option<i64> {
    let j = slot.lock();
    (j.status == "review").then(|| j.hints["request_id"].as_i64()).flatten()
}

/// What a job says when no match is taken by itself: why a person should look, else what there is to choose from.
fn undecided(reason: Option<String>, ranked: &[Value]) -> String {
    if let Some(reason) = reason {
        reason
    } else if ranked.first().is_some_and(|r| {
        !audible::AUTO_SOURCES.contains(&s(r, "source"))
            && !matches!(s(r, "source"), "dnb" | "penguin")
            && crate::publishers::by_key(s(r, "source")).is_none()
    }) {
        t(
            "Nur Treffer außerhalb von Audible – bitte prüfen (ohne Laufzeit und Sprecher)",
            &[],
        )
    } else if ranked.len() == 1 {
        t("1 möglicher Treffer, aber nicht eindeutig", &[])
    } else if !ranked.is_empty() {
        t(
            "{n} mögliche Treffer, keiner eindeutig",
            &[("n", &ranked.len().to_string())],
        )
    } else {
        t("Kein Treffer", &[])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_reason_for_a_look_is_not_overwritten_by_the_number_of_hits() {
        crate::text::set_language("de");
        let hits = [json!({"source": "audible"}), json!({"source": "audible"})];
        let why = "Bitte prüfen: Laufzeit weicht 18 % ab (258 statt 313 min)";
        assert_eq!(undecided(Some(why.into()), &hits), why);
        assert_eq!(undecided(None, &hits), "2 mögliche Treffer, keiner eindeutig");
        assert_eq!(undecided(None, &[]), "Kein Treffer");
    }

    #[test]
    fn a_season_folder_with_one_episodes_tags_is_the_season() {
        let (title, query) = season_hint(
            "S03E01 Der Killer von St. Pauli",
            "Wahre_Verbrechen_Der_Stern-Crime-Podcast_Staffel_3",
        )
        .unwrap();
        assert_eq!(title, "Wahre Verbrechen Der Stern-Crime-Podcast Staffel 3");
        assert_eq!(query, "Wahre Verbrechen Der Stern Crime Podcast Staffel 3");
        // the tags name the book itself, or the folder is no season: the tags stay in charge
        assert!(season_hint("Der Killer von St. Pauli", "Wahre Verbrechen Staffel 3").is_none());
        assert!(season_hint("S03E01 Der Killer", "Wahre Verbrechen (Original Podcast)").is_none());
    }

    #[test]
    fn hardly_fitting_candidates_are_no_choice() {
        let c = |score: f64, source: &str, mismatch: Value| json!({"title": "X", "source": source, "match": {"score": score}, "mismatch": mismatch});
        assert!(junk_candidate(&c(0.12, "audible", Value::Null)));
        assert!(!junk_candidate(&c(0.45, "audible", Value::Null)));
        // a music album that does not fit the files is no audiobook choice; a shop's book that does not fit stays
        assert!(junk_candidate(&c(0.7, "applemusic", json!("Laufzeit passt nicht"))));
        assert!(junk_candidate(&c(0.7, "musicbrainz", json!("Laufzeit passt nicht"))));
        assert!(!junk_candidate(&c(0.7, "audible", json!("Laufzeit passt nicht"))));
        assert!(!junk_candidate(&c(0.7, "applemusic", Value::Null)));
        // a requested book is always shown, an unscored one is not judged
        let mut r = c(0.05, "audible", Value::Null);
        r["request_id"] = json!(3);
        assert!(!junk_candidate(&r));
        assert!(!junk_candidate(&json!({"title": "X"})));
    }

    #[test]
    fn a_copy_of_another_size_is_no_copy() {
        // /proc says 0 bytes and hands out more: the copy and the source differ, so the source may not be removed
        let to = std::env::temp_dir().join(format!("hw-size-{}", std::process::id()));
        assert!(copy_tree(Path::new("/proc/version"), &to).is_err());
        let _ = std::fs::remove_file(to);
    }

    #[test]
    fn a_rename_that_fails_changes_nothing_and_long_names_fit() {
        let dir = std::env::temp_dir().join(format!("hw-rn-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let listed = || {
            let mut n: Vec<String> = std::fs::read_dir(&dir)
                .unwrap()
                .flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect();
            n.sort();
            n
        };
        std::fs::write(dir.join("a.mp3"), b"a").unwrap();
        std::fs::write(dir.join("b.mp3"), b"b").unwrap();
        // the third file is gone: the first two keep their names
        let files: Vec<String> = ["a.mp3", "b.mp3", "c.mp3"].map(String::from).to_vec();
        let names: Vec<String> = ["Eins", "Zwei", "Drei"].map(String::from).to_vec();
        assert!(rename_tracks(&dir, &files, &names).is_err());
        assert_eq!(listed(), ["a.mp3", "b.mp3"]);
        // a name of 150 umlauts is 300 bytes: no file system takes it
        let out = rename_tracks(&dir, &files[..2], &["ü".repeat(150), "ö".repeat(150)]).unwrap();
        assert!(out.iter().all(|n| n.len() <= 255 && dir.join(n).is_file()), "{out:?}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The job locked within the arguments of `say`, which locks it again: the server stood still, and again after
    /// every restart.
    #[test]
    fn a_book_known_by_the_lengths_of_its_tracks_is_matched_and_nothing_hangs() {
        let dir = std::env::temp_dir().join(format!("hw-tracks-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let env = [("CONFIG_DIR", "config"), ("LIBRARY_DIR", "lib"), ("INBOX_DIR", "in")]
            .map(|(k, v)| (k.to_string(), dir.join(v).display().to_string()));
        let cfg = crate::config::Config::from_map(env.into_iter().collect()).unwrap();
        let db = crate::db::Db::open(&cfg.config_dir.join("hoerwerk.db")).unwrap();
        let mut app = App::new(cfg, db);
        app.providers.client = audible::Client::new(Box::new(|url| {
            let starts = [0, 200, 510, 930, 1190].map(|s| json!({"startOffsetMs": s * 1000, "title": "Nummer"}));
            Ok(if url.contains("/chapters") {
                json!({"chapters": starts, "runtimeLengthMs": 1_500_000})
            } else {
                json!({"products": [{"asin": "B0TRACKS01", "title": "Ganz anders benannt", "runtime_length_min": 25,
                                     "authors": [{"name": "Klara Komik"}], "language": "german"}]})
            })
        }));
        app.providers.fallbacks = vec![]; // the other catalogs are real ones: a slow one took longer than this test waits
        let app = Arc::new(app);
        let source = dir.join("in/Klara Komik - Abend 3");
        std::fs::create_dir_all(&source).unwrap();
        let files: Vec<String> = (1..=5).map(|i| format!("{i:02}.mp3")).collect();
        for (f, seconds) in files.iter().zip([200.0, 310.0, 420.0, 260.0, 310.0]) {
            std::fs::write(source.join(f), b"x").unwrap();
            media::put_test_probe(&source.join(f), json!({"duration": seconds}));
        }
        let job = json!({"id": "tracks", "source": source, "name": "Klara Komik - Abend 3", "status": "matching",
                         "files": files, "duration": 1500.0, "created": 1.0,
                         "hints": {"author": "Klara Komik", "title": "Abend 3", "query": "Klara Komik Abend 3"}});
        let slot = Slot::new(serde_json::from_value(job).unwrap());
        let (tell, done) = std::sync::mpsc::channel();
        let worker = slot.clone();
        std::thread::spawn(move || {
            app.pipeline.do_match(&app, &worker);
            let _ = tell.send(());
        });
        done.recv_timeout(std::time::Duration::from_secs(20))
            .expect("the job waits for itself");
        let j = slot.lock();
        assert!(j.log.iter().any(|l| l.contains("Sekunde für Sekunde")), "{:?}", j.log);
        assert_eq!(j.matched.as_ref().map(|m| s(m, "asin")), Some("B0TRACKS01"));
        drop(j);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_job_locked_twice_fails_instead_of_hanging() {
        let job = |name: &str| Slot::new(serde_json::from_value(json!({"source": "/x", "name": name})).unwrap());
        let (one, two) = (job("eins"), job("zwei"));
        let caught = |f: &dyn Fn()| std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).is_err();
        assert!(caught(&|| one.say(&one.lock().name.clone())));
        assert!(!caught(&|| one.say(&two.lock().name.clone())));
        assert_eq!(one.lock().message, "zwei"); // free again
        let p = Pipeline::new(Path::new("/in"), Path::new("/lib"), Path::new("/work"));
        let waits = caught(&|| {
            let _job = one.lock();
            let _files = p.file_guard();
        });
        assert_eq!(waits, LOCK_ORDER);
        drop(p.file_guard());
    }

    #[test]
    fn the_only_copy_of_a_book_is_never_cleared_away() {
        let dir = std::env::temp_dir().join(format!("hw-only-{}", std::process::id()));
        let p = Pipeline::new(&dir.join("inbox"), &dir.join("lib"), &dir.join("work"));
        let work = dir.join("work").join("j1");
        std::fs::create_dir_all(&work).unwrap();
        std::fs::write(work.join(ONLY_COPY), b"x").unwrap();
        std::fs::write(work.join("book.m4b"), b"audio").unwrap();
        p.cleanup_work("j1");
        assert!(work.join("book.m4b").is_file());
        p.drop_only_copy("j1");
        p.cleanup_work("j1");
        assert!(!work.exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn folders_move_whole_also_across_disks() {
        use std::os::unix::fs::MetadataExt;
        let disk = std::env::temp_dir().join(format!("hw-pmove-{}", std::process::id()));
        let ram = Path::new("/dev/shm").join(format!("hw-pmove-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&disk);
        let _ = std::fs::remove_dir_all(&ram);
        let src = disk.join("Autor - Buch");
        std::fs::create_dir_all(src.join("CD1")).unwrap();
        std::fs::write(src.join("CD1/01.mp3"), vec![1u8; 1 << 20]).unwrap();
        std::fs::write(src.join("cover.jpg"), b"jpg").unwrap();
        std::os::unix::fs::symlink(".", src.join("loop")).unwrap(); // a loop must not be copied for ever
        std::os::unix::fs::symlink("/nirgends", src.join("broken")).unwrap();
        std::fs::create_dir_all(&ram).unwrap();
        if std::fs::metadata(&disk).unwrap().dev() == std::fs::metadata(&ram).unwrap().dev() {
            eprintln!("/dev/shm is on the same disk – only the rename is tested");
        }
        let to = ram.join("_fertig/Autor - Buch");
        std::fs::create_dir_all(ram.join("_fertig/.hw-part-Autor - Buch/alt")).unwrap(); // from a crash before
        move_path(&src, &to).unwrap();
        assert!(!src.exists());
        assert_eq!(std::fs::read(to.join("CD1/01.mp3")).unwrap().len(), 1 << 20);
        assert_eq!(std::fs::read(to.join("cover.jpg")).unwrap(), b"jpg");
        assert_eq!(std::fs::read_link(to.join("loop")).unwrap(), Path::new("."));
        assert_eq!(std::fs::read_link(to.join("broken")).unwrap(), Path::new("/nirgends"));
        let names: Vec<String> = std::fs::read_dir(ram.join("_fertig"))
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, ["Autor - Buch"], "no partial copy is left");
        assert!(move_path(&disk.join("gibt es nicht"), &ram.join("x")).is_err());
        std::fs::remove_dir_all(&disk).unwrap();
        std::fs::remove_dir_all(&ram).unwrap();
    }

    #[test]
    fn puts_away_into_the_bin_of_the_nas() {
        let root = std::env::temp_dir().join(format!("hw-putaway-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (inbox, library) = (root.join("inbox"), root.join("library"));
        std::fs::create_dir_all(library.join("Autor/Buch")).unwrap();
        std::fs::create_dir_all(&inbox).unwrap();
        std::fs::write(library.join("Autor/Buch/Buch.m4b"), b"alt").unwrap();
        let p = Pipeline::new(&inbox, &library, &root.join("work"));
        // no bin on the share: ours, noted for the period
        let old = p.library.join("Autor/Buch");
        let went = p.put_away(&old, &old, &p.replaced_bin(), "Autor/Buch").unwrap();
        assert_eq!(went, p.replaced_bin().join("Autor/Buch"));
        // the share has a recycle bin (a Synology mounted whole): the old copy goes there, below the same path
        std::fs::create_dir_all(library.join("Autor/Buch")).unwrap();
        std::fs::write(library.join("Autor/Buch/Buch.m4b"), b"alt 2").unwrap();
        std::fs::create_dir_all(library.join("#recycle")).unwrap();
        assert_eq!(p.nas_bins(), [p.library.join("#recycle")]);
        let went = p.put_away(&old, &old, &p.replaced_bin(), "Autor/Buch").unwrap();
        assert_eq!(went, p.library.join("#recycle/Autor/Buch"));
        assert_eq!(std::fs::read(went.join("Buch.m4b")).unwrap(), b"alt 2");
        // switched off: our bin again
        p.nas_bin.store(false, Ordering::SeqCst);
        assert!(p.nas_bins().is_empty());
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn the_language_of_a_books_chapters() {
        // "ßen" was read as the mark "EN" once: these German books got "Chapter 1"
        let lang = |title: &str| Pipeline::chapter_lang(&json!({"title": title, "authors": ["Anna Autorin"]}), title);
        for title in ["Preußen", "Den Netten beißen die Hunde", "Bilder deiner großen Liebe"] {
            assert_eq!(lang(title), "de", "{title}");
        }
        // the title's own words are no mark of a language
        for title in ["The German Wife", "The French Girl", "The Spanish Love Deception"] {
            assert_ne!(lang(title), "de", "{title}");
            assert!(matches!(lang(title).as_str(), "" | "en"), "{title}: {}", lang(title));
        }
    }

    #[test]
    fn track_numbers_that_contradict_the_file_order() {
        crate::text::set_language("de");
        let info = |track: &str, disc: &str| json!({"tags": {"track": track, "disc": disc}});
        let files = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        // counting up, also "3/12": fine
        assert_eq!(
            order_doubt(&files(&["01.mp3", "02.mp3"]), &[info("1/12", ""), info("2/12", "")]),
            None
        );
        // CD folders start again at 1: fine
        let cds = files(&["CD1/01.mp3", "CD1/02.mp3", "CD2/01.mp3"]);
        assert_eq!(order_doubt(&cds, &[info("1", ""), info("2", ""), info("1", "")]), None);
        // one folder, discs in the tags: fine
        let one = files(&["a.mp3", "b.mp3"]);
        assert_eq!(order_doubt(&one, &[info("9", "1"), info("1", "2")]), None);
        // badly named: the second file is track 1
        let bad = order_doubt(
            &files(&["Kapitel 10.mp3", "Kapitel 2.mp3"]),
            &[info("2", ""), info("1", "")],
        );
        assert!(bad.unwrap().contains("Kapitel 2.mp3"));
        // without track numbers nothing can be said
        assert_eq!(order_doubt(&one, &[json!({"tags": {}}), info("1", "")]), None);
    }

    #[test]
    fn another_title_only_without_a_shared_word() {
        assert!(!super::other_title("Erste Fassung", "Zweite Fassung"));
        assert!(!super::other_title(
            "Das Schweigen des Wassers",
            "Das Schweigen des Wassers – Kriminalroman"
        ));
        assert!(super::other_title("Der Schimmelreiter", "Immensee"));
        assert!(
            !super::other_title("", "Immensee"),
            "nothing known before: nothing to compare"
        );
    }
}
