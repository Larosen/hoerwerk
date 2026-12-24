//! What is already in the library – so nothing gets downloaded or filed twice.
//! Covers the books Hörwerk filed (M4B with ASIN tags) and older collections: folders of MP3s/M4As/… are
//! recognised by their tags or, failing that, by the usual "Author/Title" or "Author/Series/Title" layout.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex, OnceLock};

use regex_lite::Regex;
use serde_json::{Value, json};

use crate::db::{Db, compact};
use crate::media;
use crate::text::now;
use crate::words::{match_words, names_of, split_author_title, surnames, title_words};

pub const COVER_FILES: [&str; 7] = [
    "cover.jpg",
    "cover.jpeg",
    "cover.png",
    "folder.jpg",
    "folder.png",
    "front.jpg",
    "front.png",
];
const AUDIO_EXTS: [&str; 9] = [".m4b", ".m4a", ".mp3", ".mp4", ".aac", ".flac", ".ogg", ".opus", ".wma"];
/// bump when the way entries are read changes: cached folders are read again
const ENTRY_VERSION: i64 = 7;
const ADDED_KEY: &str = "library_added";
/// the dates of reworked books that go back on disk once the media server has read the new files
const HELD_KEY: &str = "library_times_held";
const PUBLIC_KEYS: [&str; 14] = [
    "unabridged",
    "path",
    "title",
    "authors",
    "narrators",
    "names",
    "series",
    "series_position",
    "asin",
    "format",
    "files",
    "mtime",
    "cover",
    "cover_v",
];

/// "CD1", "CD 2", "Disc 3", "Teil 1" … are parts of one book, not books of their own
static DISC: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^\s*(?:cd|disc|disk|dvd|teil|part|tape|seite|side|mc|kassette)[\s_.-]*\d+\b").expect("valid regex")
});
static VOLUME_PREFIX: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\s*\d+(?:[.,]\d+)?\s*[-–.]\s*").expect("valid regex"));
static VOLUME: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\s*(\d{1,3})(?:[.,]\d+)?\s*[-–.]").expect("valid regex"));
static LEADING_NUMBER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\s*(\d{1,3})").expect("valid regex"));

/// From this many books on, a library that a scan finds empty – or with a tenth of them at most – is not taken for
/// that: far more likely the share is not mounted. Who really emptied it starts the scan twice by hand.
const MANY_BOOKS: usize = 10;
/// How long the first of those two counts.
const EMPTY_CONFIRM: std::time::Duration = std::time::Duration::from_secs(10 * 60);

const DOUBLE_CLICK: std::time::Duration = std::time::Duration::from_millis(800);

/// Why a scan changed nothing.
#[derive(Clone)]
enum Trouble {
    Unreachable(String),
    /// (books still found, books known before)
    Empty(usize, usize),
    Store(String),
}

impl Trouble {
    /// In words, in the language of whoever reads it.
    fn text(&self) -> String {
        use crate::text::t;
        match self {
            Trouble::Unreachable(e) => t(
                "Der Bibliotheksordner ist nicht lesbar ({error}) – ist der Speicher eingebunden? Nichts wurde geändert.",
                &[("error", e)],
            ),
            Trouble::Empty(left, n) if *left > 0 => t(
                "In der Bibliothek liegen plötzlich nur noch {left} von {n} Hörbüchern – ist der Speicher eingebunden? Nichts wurde geändert. Soll es so sein: zweimal „Jetzt einlesen“ anklicken.",
                &[("left", &left.to_string()), ("n", &n.to_string())],
            ),
            Trouble::Empty(_, n) => t(
                "Die Bibliothek ist plötzlich leer (vorher {n} Hörbücher) – ist der Speicher eingebunden? Nichts wurde geändert. Soll sie wirklich leer sein: zweimal „Jetzt einlesen“ anklicken.",
                &[("n", &n.to_string())],
            ),
            Trouble::Store(e) => e.clone(),
        }
    }
}

/// What a walk of the library found, and what it could not look at.
#[derive(Default)]
struct Walk {
    books: BTreeMap<String, Vec<String>>,
    /// folders that could not be listed: what the index holds at and below them stays as it was
    blind: BTreeSet<String>,
    /// books of which a file could not be examined: their entry stays as it was
    doubtful: BTreeSet<String>,
}

impl Walk {
    fn keeps(&self, rel: &str) -> bool {
        self.doubtful.contains(rel)
            || self.blind.iter().any(|b| {
                rel.strip_prefix(b.as_str())
                    .is_some_and(|r| r.is_empty() || r.starts_with('/'))
            })
    }
}

/// Looked at before each folder is listed and each file is examined: the tests stand in for a share that fails here.
type Probe<'a> = &'a dyn Fn(&Path) -> std::io::Result<()>;

/// One folder's entries with their types; any error on the way counts for the whole folder (half a listing would
/// look like books deleted).
fn list_folder(folder: &Path, probe: Probe) -> std::io::Result<Vec<(std::fs::DirEntry, std::fs::FileType)>> {
    probe(folder)?;
    let mut out = Vec::new();
    for e in std::fs::read_dir(folder)? {
        let e = e?;
        match e.file_type() {
            Ok(t) => out.push((e, t)),
            Err(x) if x.kind() == std::io::ErrorKind::NotFound => {}
            Err(x) => return Err(x),
        }
    }
    Ok(out)
}

/// Which folder is really there: another one after the walk means the share went away underneath it.
fn folder_id(folder: &Path) -> std::io::Result<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    let m = std::fs::metadata(folder)?;
    if !m.is_dir() {
        return Err(std::io::ErrorKind::NotADirectory.into());
    }
    Ok((m.dev(), m.ino()))
}

fn examine(path: &Path, probe: Probe) -> std::io::Result<std::fs::Metadata> {
    probe(path)?;
    std::fs::metadata(path)
}

/// Whether the file's content can be read: its tags are about to be taken from it.
fn readable(path: &Path, probe: Probe) -> bool {
    use std::io::Read;
    probe(path)
        .and_then(|()| std::fs::File::open(path))
        .and_then(|mut f| f.read(&mut [0u8; 1]))
        .is_ok()
}

#[derive(Default)]
struct State {
    entries: HashMap<String, Value>,
    last_scan: Option<f64>,
    scanning: bool,
    /// why the last scan changed nothing
    trouble: Option<Trouble>,
    /// folders the last scan could not read
    unreadable: usize,
    /// a scan started by hand found the library empty: a second one means it
    empty_seen: Option<std::time::Instant>,
    /// changes by add()/remove() while a scan walks the disk (path -> entry, None = removed): applied on top of the
    /// scan's older picture at the end instead of being overwritten
    during: Option<HashMap<String, Option<Value>>>,
}

/// What the library check and the ratings add to a listing (sorting, filtering, extra fields).
pub struct Extra<'a> {
    /// path -> (condition score, findings)
    pub health: &'a HashMap<String, (i64, Vec<String>)>,
    /// asin -> (average rating, number of ratings)
    pub ratings: &'a HashMap<String, (f64, i64)>,
    /// the books whose folder would move (the tidy-up task "folders")
    pub folders: &'a std::collections::HashSet<String>,
    /// only the books of this tidy-up task ("" = all): chapters, details, match, lowrated, duplicates
    pub issue: &'a str,
    /// admins only: the order by condition, the tidy-up filter (the rest of the users get the plain library)
    pub admin: bool,
    /// the books an admin said "fine as it is" about (or gave an own cover): shown as such
    pub settled: &'a std::collections::HashSet<String>,
    /// … and the ones whose chapters are fine as they are
    pub chapters_settled: &'a std::collections::HashSet<String>,
    /// the books whose folder is fine as it is
    pub folders_settled: &'a std::collections::HashSet<String>,
}

pub struct LibraryIndex {
    pub root: PathBuf,
    db: Db,
    state: Mutex<State>,
    notify: OnceLock<Box<dyn Fn() + Send + Sync>>,
    /// Hörwerk itself took a book folder out of the library (replaced, deleted, taken back): told with its path
    gone: OnceLock<GoneHook>,
    /// Hörwerk rewrote a book that was there before (tags, chapters, cover, filed anew): told with its path and the
    /// time it was first seen – a media server can be told that it is not a new book
    rewritten: OnceLock<RewrittenHook>,
    /// when a book was first seen in the library (path -> time): the order of "Neueste" – rewriting its tags or
    /// chapters does not make it new again
    added: Mutex<HashMap<String, f64>>,
    /// what the comparisons need of each entry, worked out once per version of the entry (title words and
    /// surnames are regex work – redone for every entry on every lookup, a big library made searches slow)
    keys: Mutex<HashMap<String, (u64, std::sync::Arc<Key>)>>,
    /// the dates of reworked books, held until Plex has read the new files (path -> dates before the rework,
    /// when it was reworked)
    held: Mutex<BTreeMap<String, (media::Times, f64)>>,
    /// whether the dates have to wait for a media server (Plex skips a folder whose date did not change)
    defer_times: OnceLock<Box<dyn Fn() -> bool + Send + Sync>>,
}

fn held_json(h: &BTreeMap<String, (media::Times, f64)>) -> Value {
    Value::Object(
        h.iter()
            .map(|(p, (t, at))| (p.clone(), json!({"times": t.to_json(), "at": at})))
            .collect(),
    )
}

/// "(Ungekürzt)" behind a title is not part of the title: (the title without it, whether it was there). Other words
/// in brackets stay.
fn without_unabridged(title: &str) -> (String, bool) {
    static EDITION: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)\s*[\(\[]\s*(?:(?:ungek(?:ü|ue)rzt|unabridged)|ungek(?:ü|ue)rzte\s+(?:lesung|fassung|ausgabe|hörbuchfassung))\s*[\)\]]\s*$")
            .expect("valid regex")
    });
    match EDITION.find(title) {
        Some(m) if m.start() > 0 => (title[..m.start()].to_string(), true),
        _ => (title.to_string(), false),
    }
}

/// Folders people sort books into that are no author.
pub fn is_catch_all(folder: &str) -> bool {
    matches!(
        folder.trim().trim_end_matches('.').to_lowercase().as_str(),
        "div" | "misc" | "sonstige" | "sonstiges" | "unsortiert" | "unsorted"
    )
}

thread_local! {
    static QUIET: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Runs `f` without telling open pages about each change it makes to the index: a job over many books tells them once,
/// at its end – each event made every page load its list and tiles again.
pub fn quietly<T>(f: impl FnOnce() -> T) -> T {
    // set back also when `f` panics: the thread may go on, and everything after would stay silent
    struct Loud(bool);
    impl Drop for Loud {
        fn drop(&mut self) {
            QUIET.set(self.0);
        }
    }
    let _loud = Loud(QUIET.replace(true));
    f()
}

/// Told the folder of a book Hörwerk took out of the library.
pub type GoneHook = Box<dyn Fn(&str) + Send + Sync>;

/// Told the folder of a book Hörwerk rewrote and when the book was first seen.
pub type RewrittenHook = Box<dyn Fn(&str, f64) + Send + Sync>;

/// The parts of an entry the lookups compare.
struct Key {
    asin: String,
    names: BTreeSet<String>,
    words: Vec<String>,
    letter: String,
    series: String,
    pos: String,
}

fn fingerprint(e: &Value) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for k in ["asin", "title", "series"] {
        s(e, k).hash(&mut h);
    }
    py_str(&e["series_position"]).hash(&mut h);
    e["authors"].to_string().hash(&mut h);
    e["names"].to_string().hash(&mut h);
    h.finish()
}

fn s<'a>(e: &'a Value, k: &str) -> &'a str {
    e[k].as_str().unwrap_or("")
}

fn strs(v: &Value) -> Vec<String> {
    v.as_array()
        .map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect())
        .unwrap_or_default()
}

/// The version of the book's picture file – when it was last changed (in milliseconds: two covers chosen within one
/// second are two) plus its size (for file systems that keep whole seconds only): part of the cover's address, so a
/// new cover is fetched instead of the one the browser kept.
pub(crate) fn cover_version(folder: &Path) -> u64 {
    COVER_FILES
        .iter()
        .find_map(|n| {
            let p = folder.join(n);
            Some((media::mtime(&p)?, std::fs::metadata(&p).ok()?.len()))
        })
        .map_or(0, |(m, len)| (m * 1000.0) as u64 + len)
}

fn has_cover_file(folder: &Path) -> bool {
    COVER_FILES.iter().any(|n| media::is_regular(&folder.join(n)))
}

/// Path order of the library list: digits compared as text, case ignored.
/// More books than this with the same key are no copies of each other but the same wrong tags (see `duplicates`).
const MAX_COPIES: usize = 50;

/// A name in the order of a list: "Folge 99" before "Folge 100", "Özlem" beside "Olga".
fn name_key(name: &str) -> Vec<crate::words::Part> {
    crate::words::natural_key(&crate::discover::fold(name))
}

/// The place of a book in the order by author: its folders part by part (author, series, volume). Where the first one
/// is no author (a heap like "Div", a Windows short name, a book right in the library's folder), the tags say who.
fn shelf_key(e: &Value) -> Vec<Vec<crate::words::Part>> {
    let path = s(e, "path");
    let mut key: Vec<_> = path.split('/').map(name_key).collect();
    let first = path.split('/').next().unwrap_or("");
    let loose = !path.contains('/');
    if (loose || is_catch_all(first) || crate::folders::is_short_name(first))
        && let Some(author) = strs(&e["authors"]).iter().find(|a| !is_catch_all(a))
    {
        if !loose {
            key.remove(0);
        }
        key.insert(0, name_key(author));
    }
    key
}

impl LibraryIndex {
    pub fn new(root: &Path, db: Db) -> Self {
        let root = if root.as_os_str().is_empty() {
            PathBuf::new()
        } else {
            std::fs::canonicalize(root).unwrap_or(root.to_path_buf())
        };
        let idx = LibraryIndex {
            keys: Mutex::new(HashMap::new()),
            root,
            db,
            state: Mutex::new(State::default()),
            notify: OnceLock::new(),
            gone: OnceLock::new(),
            rewritten: OnceLock::new(),
            added: Mutex::new(HashMap::new()),
            held: Mutex::new(BTreeMap::new()),
            defer_times: OnceLock::new(),
        };
        idx.load();
        if let Some(d) = idx.db.get(HELD_KEY).as_ref().and_then(Value::as_object) {
            *idx.held.lock().unwrap_or_else(|p| p.into_inner()) = d
                .iter()
                .map(|(p, v)| {
                    (
                        p.clone(),
                        (media::Times::from_json(&v["times"]), v["at"].as_f64().unwrap_or(0.0)),
                    )
                })
                .collect();
        }
        if let Some(d) = idx.db.get(ADDED_KEY).as_ref().and_then(Value::as_object) {
            *idx.added.lock().unwrap_or_else(|p| p.into_inner()) =
                d.iter().filter_map(|(p, t)| Some((p.clone(), t.as_f64()?))).collect();
        }
        idx
    }

    /// Remember when books were first seen. The first time ever (nothing remembered yet) it is the files' own
    /// time, so an old library keeps its order; later a new book is new now.
    fn note_added(&self, found: &HashMap<String, Value>) {
        let mut a = self.added.lock().unwrap_or_else(|p| p.into_inner());
        let first = a.is_empty();
        let t = now();
        let before = a.len();
        a.retain(|p, _| found.contains_key(p));
        let mut changed = a.len() != before;
        for (p, e) in found {
            if !a.contains_key(p) {
                a.insert(p.clone(), if first { e["mtime"].as_f64().unwrap_or(t) } else { t });
                changed = true;
            }
        }
        if changed {
            let _ = self.db.put(ADDED_KEY, &json!(*a));
        }
    }

    /// Read one book's folder again now (after its tags, chapters or cover were rewritten): same path, same
    /// "added" time, the entry is up to date at once.
    pub fn refresh(&self, rel: &str) {
        let folder = self.root.join(rel);
        let mut audio = own_audio(&folder);
        audio.sort();
        let Some(mtime) = audio
            .iter()
            .map(|f| media::mtime(&folder.join(f)))
            .try_fold(f64::MIN, |m, x| x.map(|x| m.max(x)))
        else {
            return;
        };
        if audio.is_empty() {
            return;
        }
        let mtime = self.held_date(rel).unwrap_or(mtime);
        let mut e = entry(&folder, rel, &audio, mtime);
        e["bytes"] = json!(
            audio
                .iter()
                .filter_map(|f| std::fs::metadata(folder.join(f)).ok())
                .map(|m| m.len())
                .sum::<u64>()
        );
        {
            let mut st = self.lock();
            st.entries.insert(rel.to_string(), e.clone());
            if let Some(d) = st.during.as_mut() {
                d.insert(rel.to_string(), Some(e.clone()));
            }
            let _ = self.store(&[e], &[], None);
        }
        self.changed();
        self.touched(rel);
    }

    /// When the book in this folder was first seen (None: not known).
    pub fn added_of(&self, rel: &str) -> Option<f64> {
        self.added.lock().unwrap_or_else(|p| p.into_inner()).get(rel).copied()
    }

    /// A book filed anew (a better match, other data, another folder) is still the book it was: it keeps the time
    /// it was first seen, and the media servers are told so.
    pub fn keep_added(&self, rel: &str, first_seen: f64) {
        {
            let mut a = self.added.lock().unwrap_or_else(|p| p.into_inner());
            let t = a.get(rel).map_or(first_seen, |t| t.min(first_seen));
            a.insert(rel.to_string(), t);
            let _ = self.db.put(ADDED_KEY, &json!(*a));
        }
        self.changed();
        self.touched(rel);
    }

    /// Whether the dates of a reworked book wait for a media server to read the new files first.
    pub fn on_defer_times(&self, f: Box<dyn Fn() -> bool + Send + Sync>) {
        let _ = self.defer_times.set(f);
    }

    /// After Hörwerk rewrote a book (now in `rel`): its files and folder get back the dates of `before` – at once,
    /// or, while Plex has to read the new files first, after its next scan (`put_back_held`). Until then the
    /// library already shows and compares the old date. Call before `refresh`/`add` and before the scan is asked.
    pub fn put_back_times(&self, rel: &str, before: media::Times) {
        if before.is_empty() || self.root.as_os_str().is_empty() {
            return;
        }
        if self.defer_times.get().is_some_and(|f| f()) {
            let mut h = self.held.lock().unwrap_or_else(|p| p.into_inner());
            h.insert(rel.to_string(), (before, now()));
            let _ = self.db.put(HELD_KEY, &held_json(&h));
        } else {
            before.put_back(&self.folder_of(rel));
        }
    }

    /// The dates a book has before Hörwerk reworks it: those still held from an earlier rework, else those on disk.
    pub fn times_before(&self, rel: &str) -> media::Times {
        let held = self
            .held
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(rel)
            .map(|(t, _)| t.clone());
        held.unwrap_or_else(|| media::Times::of(&self.folder_of(rel)))
    }

    /// A book filed elsewhere: dates still held for its old folder are not put back there.
    pub fn forget_held(&self, rel: &str) {
        let mut h = self.held.lock().unwrap_or_else(|p| p.into_inner());
        if h.remove(rel).is_some() {
            let _ = self.db.put(HELD_KEY, &held_json(&h));
        }
    }

    /// The dates held for books reworked before `until` go back on disk (Plex has read the new files – a book
    /// reworked while it was reading waits for the next scan –, or there is no Plex any more). Books that are gone
    /// meanwhile are skipped. Returns how many books got their dates back.
    pub fn put_back_held(&self, until: f64) -> usize {
        let due: Vec<(String, media::Times)> = {
            let mut h = self.held.lock().unwrap_or_else(|p| p.into_inner());
            let due: Vec<String> = h
                .iter()
                .filter(|(_, (_, at))| *at <= until)
                .map(|(r, _)| r.clone())
                .collect();
            if due.is_empty() {
                return 0;
            }
            let due = due
                .into_iter()
                .filter_map(|r| h.remove(&r).map(|(t, _)| (r, t)))
                .collect();
            let _ = self.db.put(HELD_KEY, &held_json(&h));
            due
        };
        due.iter()
            .filter(|(rel, t)| self.folder_of(rel).is_dir() && t.put_back(&self.folder_of(rel)) > 0)
            .count()
    }

    /// Whether dates of reworked books wait for a scan (for instance from before a restart).
    pub fn holds_times(&self) -> bool {
        !self.held.lock().unwrap_or_else(|p| p.into_inner()).is_empty()
    }

    /// The date a reworked book keeps while its dates are held.
    fn held_date(&self, rel: &str) -> Option<f64> {
        self.held
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(rel)
            .and_then(|(t, _)| t.audio())
    }

    fn folder_of(&self, rel: &str) -> PathBuf {
        if rel.is_empty() || rel == "." {
            self.root.clone()
        } else {
            self.root.join(rel)
        }
    }

    fn touched(&self, rel: &str) {
        if let (Some(f), Some(t)) = (self.rewritten.get(), self.added_of(rel)) {
            f(rel, t);
        }
    }

    /// Called whenever Hörwerk rewrote a book that was in the library before (see `RewrittenHook`).
    pub fn on_rewritten(&self, f: RewrittenHook) {
        let _ = self.rewritten.set(f);
    }

    pub fn on_change(&self, f: Box<dyn Fn() + Send + Sync>) {
        let _ = self.notify.set(f);
    }

    /// Called with the folder (relative to the library) whenever Hörwerk itself takes a book out – not when a
    /// scan misses one (a library that is not mounted for a moment must not look like books deleted).
    pub fn on_gone(&self, f: GoneHook) {
        let _ = self.gone.set(f);
    }

    fn went(&self, rel: &str) {
        if let Some(f) = self.gone.get() {
            f(rel);
        }
    }

    fn changed(&self) {
        if let Some(f) = self.notify.get().filter(|_| !QUIET.get()) {
            f();
        }
    }

    /// The index is locked right now (for the watchdog).
    pub fn busy(&self) -> bool {
        matches!(self.state.try_lock(), Err(std::sync::TryLockError::WouldBlock))
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn load(&self) {
        let mut entries = HashMap::new();
        {
            let c = self.db.lock();
            if let Ok(mut st) = c.prepare(
                "SELECT path, title, authors, asin, series, series_position, format, files, mtime, data FROM library",
            ) {
                let rows = st.query_map([], |r| {
                    // The full entry (names, narrators, cover, version …) – rows of older versions only have the columns.
                    if let Some(full) = r
                        .get::<_, Option<String>>(9)?
                        .and_then(|d| serde_json::from_str::<Value>(&d).ok())
                        .filter(|d| d.get("path").is_some())
                    {
                        return Ok(full);
                    }
                    Ok(json!({
                        "path": r.get::<_, String>(0)?, "title": r.get::<_, Option<String>>(1)?.unwrap_or_default(),
                        "authors": serde_json::from_str::<Value>(&r.get::<_, Option<String>>(2)?.unwrap_or_default()).unwrap_or(json!([])),
                        "asin": r.get::<_, Option<String>>(3)?, "series": r.get::<_, Option<String>>(4)?,
                        "series_position": r.get::<_, Option<String>>(5)?, "format": r.get::<_, Option<String>>(6)?,
                        "files": r.get::<_, Option<i64>>(7)?.unwrap_or(0), "mtime": r.get::<_, Option<f64>>(8)?.unwrap_or(0.0),
                    }))
                });
                if let Ok(rows) = rows {
                    for e in rows.flatten() {
                        entries.insert(s(&e, "path").to_string(), e);
                    }
                }
            }
        }
        let last = self.db.get("library_last_scan").and_then(|v| v.as_f64());
        let mut st = self.lock();
        st.entries = entries;
        st.last_scan = last;
    }

    fn store(&self, changed: &[Value], removed: &[String], last_scan: Option<f64>) -> rusqlite::Result<()> {
        let mut c = self.db.lock();
        let tx = c.transaction()?;
        for path in removed {
            tx.execute("DELETE FROM library WHERE path=?", [path])?;
        }
        for e in changed {
            tx.execute(
                "INSERT OR REPLACE INTO library(path, title, authors, asin, series, series_position, format, files, mtime, data) \
                 VALUES(?,?,?,?,?,?,?,?,?,?)",
                rusqlite::params![
                    s(e, "path"),
                    s(e, "title"),
                    compact(&json!(strs(&e["authors"]))),
                    e["asin"].as_str(),
                    e["series"].as_str(),
                    match &e["series_position"] {
                        Value::Null => None,
                        Value::String(x) => Some(x.clone()),
                        other => Some(other.to_string()),
                    },
                    e["format"].as_str(),
                    e["files"].as_i64().unwrap_or(0),
                    e["mtime"].as_f64().unwrap_or(0.0),
                    compact(e),
                ],
            )?;
        }
        if let Some(t) = last_scan {
            tx.execute(
                "INSERT OR REPLACE INTO kv(key, value) VALUES('library_last_scan', ?)",
                [compact(&json!(t))],
            )?;
        }
        tx.commit()
    }

    // -- scanning ------------------------------------------------------------------------------------
    /// Walk the library; unchanged folders come from the cache. Blocking – run it off the async threads.
    pub fn scan(&self) -> Result<usize, String> {
        self.scan_with(false, &|_| Ok(()))
    }

    /// A scan somebody asked for ("Jetzt einlesen"): the second one takes an emptied library over.
    pub fn scan_by_hand(&self) -> Result<usize, String> {
        self.scan_with(true, &|_| Ok(()))
    }

    fn scan_with(&self, by_hand: bool, probe: Probe) -> Result<usize, String> {
        if self.root.as_os_str().is_empty() {
            return Ok(0);
        }
        {
            let mut st = self.lock();
            if st.scanning {
                return Ok(st.entries.len());
            }
            // not there and nothing known: a library that is yet to be made
            if st.entries.is_empty()
                && std::fs::metadata(&self.root).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
            {
                return Ok(0);
            }
            st.scanning = true;
            st.during = Some(HashMap::new());
        }
        self.changed();
        let started = std::time::Instant::now();
        let result = self.walk_and_store(by_hand, probe);
        crate::text::debug(
            "Bibliothek",
            &format!(
                "Einlesen fertig nach {:.1} s: {:?}",
                started.elapsed().as_secs_f64(),
                result.as_ref().map_err(Trouble::text)
            ),
        );
        {
            let mut st = self.lock();
            st.scanning = false;
            st.during = None;
            st.trouble = result.as_ref().err().cloned();
        }
        self.changed();
        result.map_err(|e| e.text())
    }

    fn walk(&self, probe: Probe) -> Result<Walk, Trouble> {
        let gone = |e: &std::io::Error| e.kind() == std::io::ErrorKind::NotFound;
        let root_id = folder_id(&self.root).map_err(|e| Trouble::Unreachable(e.to_string()))?;
        let mut found = Walk::default();
        // depth first in sorted order, like os.walk with sorted dirs
        let mut stack = vec![self.root.clone()];
        while let Some(folder) = stack.pop() {
            let rel = rel_of(&self.root, &folder);
            let base = folder
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let parent = rel.rsplit_once('/').map(|x| x.0.to_string());
            let (book, sub) = match parent {
                Some(p) if DISC.is_match(&base) => (p, base), // CD1 belongs to its parent
                _ => (rel.clone(), String::new()),
            };
            let listed = match list_folder(&folder, probe) {
                Ok(l) => l,
                Err(e) if folder == self.root => return Err(Trouble::Unreachable(e.to_string())),
                Err(e) if gone(&e) => continue, // removed while we walked
                Err(e) => {
                    crate::text::debug("Bibliothek", &format!("{}: {e}", folder.display()));
                    if !sub.is_empty() {
                        found.doubtful.insert(book); // a disc is missing from its book
                    }
                    found.blind.insert(rel);
                    continue;
                }
            };
            let mut renaming = false;
            let (mut dirs, mut audio) = (Vec::new(), Vec::new());
            for (e, ft) in listed {
                let mut path = e.path();
                if e.file_name().to_str().is_none() {
                    // stored in an old code page: unreadable under the name every other step would use for it
                    let shown = crate::charset::name(&e.file_name());
                    if shown.starts_with(['_', '.']) || crate::trash::system_folder(&shown) {
                        continue; // not read anyway
                    }
                    let (now, renamed) = crate::charset::utf8_names(&path);
                    if renamed.is_empty() {
                        unreadable_name(&path);
                        continue;
                    }
                    crate::text::info("Bibliothek", &crate::pipeline::renamed_note(&renamed));
                    path = now;
                }
                let name = crate::charset::name(path.file_name().unwrap_or_default());
                renaming |= name.starts_with(".rn");
                if ft.is_dir() {
                    if !name.starts_with('_') && !crate::trash::system_folder(&name) {
                        dirs.push(name);
                    }
                } else if !name.starts_with('.')
                    && AUDIO_EXTS.iter().any(|x| name.to_lowercase().ends_with(x))
                    && !media::is_leftover(&name)
                {
                    match examine(&path, probe) {
                        Ok(m) if m.is_file() => audio.push(name),
                        Ok(_) => {}
                        Err(e) if gone(&e) => {}
                        Err(e) => {
                            crate::text::debug("Bibliothek", &format!("{}: {e}", path.display()));
                            found.doubtful.insert(book.clone());
                        }
                    }
                }
            }
            // tracks hidden by a rename that never ended: back to their names, then the folder is read again
            if renaming && crate::pipeline::restore_renames(&folder) > 0 {
                stack.push(folder);
                continue;
            }
            dirs.sort();
            for d in dirs.iter().rev() {
                stack.push(folder.join(d));
            }
            if audio.is_empty() {
                continue;
            }
            audio.sort();
            found.books.entry(book).or_default().extend(
                audio
                    .into_iter()
                    .map(|f| if sub.is_empty() { f } else { format!("{sub}/{f}") }),
            );
        }
        if folder_id(&self.root).ok() != Some(root_id) || std::fs::read_dir(&self.root).is_err() {
            return Err(Trouble::Unreachable(crate::text::t(
                "während des Einlesens verschwunden",
                &[],
            )));
        }
        Ok(found)
    }

    fn walk_and_store(&self, by_hand: bool, probe: Probe) -> Result<usize, Trouble> {
        let mut walk = self.walk(probe)?;
        let old: HashMap<String, Value> = self.lock().entries.clone();
        let mut found: HashMap<String, Value> = HashMap::new();
        let mut changed: Vec<Value> = Vec::new();
        for (rel, mut audio) in std::mem::take(&mut walk.books) {
            if walk.keeps(&rel) && old.contains_key(&rel) {
                continue;
            }
            let folder = if rel == "." {
                self.root.clone()
            } else {
                self.root.join(&rel)
            };
            // the newest date and the size of all (the statistics page asks the index, not the disk)
            let seen = audio.iter().try_fold((f64::MIN, 0), |(newest, bytes), f| {
                let m = examine(&folder.join(f), probe)?;
                let t = m.modified()?.duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
                std::io::Result::Ok((newest.max(t.as_secs_f64()), bytes + m.len()))
            });
            let (mtime, bytes) = match seen {
                Ok(x) => x,
                Err(e) => {
                    if e.kind() != std::io::ErrorKind::NotFound {
                        walk.doubtful.insert(rel);
                    } else if let Some(o) = old.get(&rel).filter(|_| folder.is_dir()) {
                        found.insert(rel, o.clone()); // a file renamed just now: the next scan sees it
                    }
                    continue;
                }
            };
            let mtime = self.held_date(&rel).unwrap_or(mtime);
            audio.sort();
            if let Some(o) = old.get(&rel)
                && o["mtime"].as_f64() == Some(mtime)
                && o["files"].as_u64() == Some(audio.len() as u64)
                && o["v"].as_i64() == Some(ENTRY_VERSION)
            {
                let mut o = o.clone();
                if o["bytes"].as_u64() != Some(bytes) {
                    o["bytes"] = json!(bytes);
                    changed.push(o.clone());
                }
                found.insert(rel, o);
                continue;
            }
            // tags that cannot be read now would be remembered as none
            let unread = audio.iter().any(|f| !readable(&folder.join(f), probe));
            if unread {
                walk.doubtful.insert(rel.clone());
                if old.contains_key(&rel) {
                    continue;
                }
            }
            let mut e = entry(&folder, &rel, &audio, mtime);
            e["bytes"] = json!(bytes);
            if unread {
                e["v"] = json!(0); // a new book shows with what its folder says, and is read again next time
            }
            changed.push(e.clone());
            found.insert(rel, e);
        }
        for (rel, e) in &old {
            if walk.keeps(rel) {
                found.insert(rel.clone(), e.clone());
            }
        }
        // a book with a disc that could not be listed is that one folder, not two
        let unreadable = walk.blind.len()
            + walk
                .doubtful
                .iter()
                .filter(|b| {
                    !walk
                        .blind
                        .iter()
                        .any(|d| d.strip_prefix(b.as_str()).is_some_and(|r| r.starts_with('/')))
                })
                .count();
        let mut st = self.lock();
        let during = st.during.clone().unwrap_or_default();
        let known = st.entries.keys().filter(|p| !during.contains_key(*p)).count();
        // (a double click is one wish, not two)
        let confirmed = by_hand
            && st
                .empty_seen
                .is_some_and(|at| (DOUBLE_CLICK..=EMPTY_CONFIRM).contains(&at.elapsed()));
        if known >= MANY_BOOKS && found.len() * 10 <= known && !confirmed {
            if by_hand {
                st.empty_seen = Some(std::time::Instant::now());
            }
            return Err(Trouble::Empty(found.len(), known));
        }
        for (rel, e) in &during {
            match e {
                None => {
                    found.remove(rel);
                }
                Some(e) => {
                    found.insert(rel.clone(), e.clone());
                }
            }
        }
        changed.retain(|c| !during.contains_key(s(c, "path")));
        let removed: Vec<String> = st.entries.keys().filter(|p| !found.contains_key(*p)).cloned().collect();
        let n = found.len();
        self.note_added(&found);
        st.entries = found;
        st.last_scan = Some(now());
        st.unreadable = unreadable;
        st.empty_seen = None;
        self.store(&changed, &removed, st.last_scan)
            .map_err(|e| Trouble::Store(e.to_string()))?;
        drop(st);
        if unreadable > 0 {
            crate::text::warn(
                "Bibliothek",
                &crate::text::t(
                    "Nicht alles war lesbar ({n} Ordner) – die Hörbücher dort bleiben, wie sie waren.",
                    &[("n", &unreadable.to_string())],
                ),
            );
        }
        Ok(n)
    }

    /// Register a freshly filed book without waiting for the next scan.
    pub fn add(&self, dest_file: &Path, book: &Value) {
        let folder = dest_file.parent().unwrap_or(Path::new(""));
        let rel = rel_of(&self.root, folder);
        let authors = crate::audible::without_roles(&strs(&book["authors"]));
        let author_refs: Vec<&str> = authors.iter().map(String::as_str).collect();
        let asin = s(book, "asin").to_uppercase();
        let (title, unabridged) = without_unabridged(s(book, "title"));
        let mtime = self.held_date(&rel).or_else(|| media::mtime(dest_file)).unwrap_or(0.0);
        let e = json!({
            "path": rel, "files": 1, "mtime": mtime,
            "title": title, "unabridged": unabridged, "authors": authors, "asin": if asin.is_empty() { Value::Null } else { json!(asin) },
            "series": book["series"].clone(), "series_position": book["series_position"].clone(), "format": "m4b",
            "v": ENTRY_VERSION, "names": names_of(&author_refs), "narrators": strs(&book["narrators"]),
            "cover": has_cover_file(folder) || media::read_book(dest_file)["_cover"].as_bool().unwrap_or(false),
            "cover_v": cover_version(folder),
            "bytes": std::fs::metadata(dest_file).map(|m| m.len()).ok(),
        });
        {
            let mut st = self.lock();
            st.entries.insert(rel.clone(), e.clone());
            if let Some(d) = st.during.as_mut() {
                d.insert(rel.clone(), Some(e.clone()));
            }
            let _ = self.store(&[e], &[], None);
        }
        {
            let mut a = self.added.lock().unwrap_or_else(|p| p.into_inner());
            if let std::collections::hash_map::Entry::Vacant(v) = a.entry(rel) {
                v.insert(now());
                let _ = self.db.put(ADDED_KEY, &json!(*a));
            }
        }
        self.changed();
    }

    pub fn remove(&self, dest_file: &Path) {
        let rel = rel_of(&self.root, dest_file.parent().unwrap_or(Path::new("")));
        {
            let mut st = self.lock();
            if let Some(d) = st.during.as_mut() {
                d.insert(rel.clone(), None);
            }
            if st.entries.remove(&rel).is_some() {
                let _ = self.store(&[], std::slice::from_ref(&rel), None);
            }
        }
        self.went(&rel);
        self.changed();
    }

    /// Hörwerk moved a book folder to another place in the library: it is the book it was – same dates, seen first
    /// when it was, its old entry gone (the media servers are told).
    pub fn relocate(&self, old: &str, new: &str) {
        let first = self.added_of(old);
        {
            let mut h = self.held.lock().unwrap_or_else(|p| p.into_inner());
            let held = h.remove(old);
            if let Some(x) = held.clone() {
                h.insert(new.to_string(), x);
            }
            if held.is_some() {
                let _ = self.db.put(HELD_KEY, &held_json(&h));
            }
        }
        {
            let mut a = self.added.lock().unwrap_or_else(|p| p.into_inner());
            if a.remove(old).is_some() {
                let _ = self.db.put(ADDED_KEY, &json!(*a));
            }
        }
        self.forget(old);
        self.refresh(new);
        if let Some(t) = first {
            self.keep_added(new, t);
        }
    }

    /// A book folder (relative to the library) is gone: out of the index right away, with what is below it.
    pub fn forget(&self, rel: &str) {
        let prefix = format!("{}/", rel.trim_end_matches('/'));
        {
            let mut st = self.lock();
            let gone: Vec<String> = st
                .entries
                .keys()
                .filter(|k| *k == rel || k.starts_with(&prefix))
                .cloned()
                .collect();
            if let Some(d) = st.during.as_mut() {
                for g in &gone {
                    d.insert(g.clone(), None);
                }
            }
            for g in &gone {
                st.entries.remove(g);
            }
            if !gone.is_empty() {
                let _ = self.store(&[], &gone, None);
            }
        }
        self.went(rel);
        self.changed();
    }

    /// The library's folder is there, with books in it as far as one can tell.
    pub fn reachable(&self) -> bool {
        self.root.is_dir() && !self.looks_away()
    }

    /// The share seems not to be mounted: many books are known, none of a handful of them is there, and hardly anything
    /// else is. Whatever is filed now would land beside the library, not in it.
    pub fn looks_away(&self) -> bool {
        let known = self.paths();
        // (the index is in no order: a sample from everywhere)
        if known.len() < MANY_BOOKS || known.iter().take(20).any(|p| self.root.join(p).exists()) {
            return false;
        }
        let authors: BTreeSet<&str> = known.iter().filter_map(|p| p.split('/').next()).collect();
        // (rearranged by another program is not away: then there are folders, only other ones)
        std::fs::read_dir(&self.root).map_or(true, |rd| {
            let there = rd
                .flatten()
                .filter(|e| !e.file_name().to_string_lossy().starts_with('.'));
            there.count() * 10 <= authors.len()
        })
    }

    /// The folder of a book also holds other books (a loose file beside book folders; the library's own folder with
    /// loose files): whoever deletes, moves or converts "the book" may then only touch its own files. Asked of the
    /// index and of the disk.
    pub fn shares_folder(&self, folder: &Path) -> bool {
        let real = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
        let (root, folder) = (real(&self.root), real(folder));
        let rel = rel_of(&root, &folder);
        if rel == "." {
            return true;
        }
        let prefix = format!("{rel}/");
        if self.lock().entries.keys().any(|k| k.starts_with(&prefix)) {
            return true;
        }
        let own: BTreeSet<String> = own_only(&root, &folder).into_iter().collect();
        every_audio(&folder, &|f| !own.contains(f))
    }

    /// The audio that belongs to the book in `folder` of the library: everything below it – unless other books are
    /// there too.
    pub fn book_audio(&self, folder: &Path) -> Vec<String> {
        if self.shares_folder(folder) {
            let real = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
            own_only(&real(&self.root), &real(folder))
        } else {
            media::collect_audio(folder)
        }
    }

    // -- lookups -------------------------------------------------------------------------------------
    pub fn entries(&self) -> Vec<Value> {
        self.lock().entries.values().cloned().collect()
    }

    /// The folders of all books.
    pub fn paths(&self) -> Vec<String> {
        self.lock().entries.keys().cloned().collect()
    }

    pub fn entry(&self, rel: &str) -> Option<Value> {
        self.lock().entries.get(rel).cloned()
    }

    pub fn scanning(&self) -> bool {
        self.lock().scanning
    }

    fn names(e: &Value) -> BTreeSet<String> {
        let mut all = strs(&e["authors"]);
        all.extend(strs(&e["names"]));
        surnames(&all)
    }

    /// Library entries that are this book: same ASIN, same author and title, or same series and volume – but
    /// not another edition of it (read by someone else, see `other_editions`).
    pub fn find(&self, book: &Value) -> Vec<Value> {
        self.matches(book)
            .into_iter()
            .filter(|e| s(e, "why") != "edition")
            .collect()
    }

    /// Whether the library has this book in any edition (also read by others): what Entdecken does not suggest.
    pub fn owns(&self, book: &Value) -> bool {
        if !self.matches(book).is_empty() {
            return true;
        }
        // the shop keeps the subtitle apart, the title in the library's files often carries it
        let subtitle = s(book, "subtitle");
        if subtitle.is_empty() {
            return false;
        }
        let mut full = book.clone();
        full["title"] = json!(format!("{}: {subtitle}", s(book, "title")));
        !self.matches(&full).is_empty()
    }

    /// Other editions of the book in the library: same author and title, but read by other narrators – e.g. the
    /// classic reading next to a new full-cast production. Not a duplicate, only worth a hint.
    pub fn other_editions(&self, book: &Value) -> Vec<Value> {
        self.matches(book)
            .into_iter()
            .filter(|e| s(e, "why") == "edition")
            .collect()
    }

    /// Books that are in the library more than once (same ASIN, same author and title, or same series and
    /// volume – another edition read by someone else does not count): path -> the paths of the other copies.
    /// Grouped by key instead of comparing every book with every other: cheap enough for every listing.
    pub fn duplicates(&self) -> HashMap<String, Vec<(String, &'static str)>> {
        let st = self.lock();
        let mut keys = self.keys.lock().unwrap_or_else(|p| p.into_inner());
        let mut buckets: HashMap<String, Vec<&str>> = HashMap::new();
        for (rel, e) in st.entries.iter() {
            let k = Self::key_of(&mut keys, rel, e);
            if !k.asin.is_empty() {
                buckets.entry(format!("a\u{1}{}", k.asin)).or_default().push(rel);
            }
            for n in &k.names {
                if !k.words.is_empty() {
                    buckets
                        .entry(format!("t\u{1}{n}\u{1}{}", k.words.join(" ")))
                        .or_default()
                        .push(rel);
                }
                if !k.series.is_empty() && !k.pos.is_empty() {
                    buckets
                        .entry(format!("s\u{1}{n}\u{1}{}\u{1}{}", k.series, k.pos))
                        .or_default()
                        .push(rel);
                }
            }
        }
        let mut out: HashMap<String, BTreeMap<String, &'static str>> = HashMap::new();
        // no household has a book 50 times: a bucket that big holds books whose tags all say the same (a tagger
        // that wrote one album name everywhere) – comparing each with each would take minutes and gigabytes
        for (key, paths) in buckets.iter().filter(|(_, p)| p.len() > 1 && p.len() <= MAX_COPIES) {
            let why = match key.as_bytes()[0] {
                b'a' => "asin",
                b't' => "title",
                _ => "series",
            };
            for (i, a) in paths.iter().enumerate() {
                for b in &paths[i + 1..] {
                    if a == b {
                        continue;
                    }
                    let (ea, eb) = (&st.entries[*a], &st.entries[*b]);
                    let (ka, kb) = (Self::key_of(&mut keys, a, ea), Self::key_of(&mut keys, b, eb));
                    // another volume is no copy, whatever else is the same (an ASIN copied to the wrong book, a
                    // series without positions): other numbers in the title, or other positions in the same series
                    if other_volume(&ka, &kb) {
                        continue;
                    }
                    if why == "title" && ka.letter != kb.letter {
                        continue; // "Vitamin C" and "Vitamin D"
                    }
                    // the same ASIN is the same book; otherwise another reading is another edition, not a copy
                    // (asked both ways: only the entry side looks at the folder name, "… – Das Hörspiel")
                    if why != "asin" && (other_edition(ea, eb) || other_edition(eb, ea)) {
                        continue;
                    }
                    // the strongest reason wins: ASIN before title before series
                    let rank = |w: &str| ["asin", "title", "series"].iter().position(|x| *x == w);
                    for (x, y) in [(a, b), (b, a)] {
                        let slot = out
                            .entry(x.to_string())
                            .or_default()
                            .entry(y.to_string())
                            .or_insert(why);
                        if rank(why) < rank(slot) {
                            *slot = why;
                        }
                    }
                }
            }
        }
        out.into_iter().map(|(k, v)| (k, v.into_iter().collect())).collect()
    }

    /// Books that carry the ASIN of another one which is, by their numbers or volumes, not a copy of them ("… 2"):
    /// `duplicates` says nothing about those, but one of the two is linked to the wrong title.
    pub fn asin_clashes(&self) -> HashMap<String, Vec<String>> {
        let st = self.lock();
        let mut keys = self.keys.lock().unwrap_or_else(|p| p.into_inner());
        let mut by_asin: HashMap<String, Vec<(&str, std::sync::Arc<Key>)>> = HashMap::new();
        for (rel, e) in st.entries.iter() {
            let k = Self::key_of(&mut keys, rel, e);
            if !k.asin.is_empty() {
                by_asin.entry(k.asin.clone()).or_default().push((rel, k));
            }
        }
        let mut out: HashMap<String, Vec<String>> = HashMap::new();
        for books in by_asin.values().filter(|b| b.len() > 1 && b.len() <= MAX_COPIES) {
            for (i, (a, ka)) in books.iter().enumerate() {
                for (b, kb) in &books[i + 1..] {
                    if other_volume(ka, kb) {
                        out.entry(a.to_string()).or_default().push(b.to_string());
                        out.entry(b.to_string()).or_default().push(a.to_string());
                    }
                }
            }
        }
        out.values_mut().for_each(|v| v.sort());
        out
    }

    /// The comparison key of an entry – computed once per version of the entry.
    fn key_of(keys: &mut HashMap<String, (u64, std::sync::Arc<Key>)>, rel: &str, e: &Value) -> std::sync::Arc<Key> {
        let fp = fingerprint(e);
        if let Some((f, k)) = keys.get(rel)
            && *f == fp
        {
            return k.clone();
        }
        let k = std::sync::Arc::new(Key {
            asin: s(e, "asin").to_uppercase(),
            names: Self::names(e),
            words: title_words(s(e, "title")),
            letter: crate::words::last_letter(s(e, "title")),
            series: s(e, "series").trim().to_lowercase(),
            pos: py_str(&e["series_position"]),
        });
        if keys.len() > 50_000 {
            keys.clear(); // removed books pile up only slowly – start over now and then
        }
        keys.insert(rel.to_string(), (fp, k.clone()));
        k
    }

    fn matches(&self, book: &Value) -> Vec<Value> {
        let asin = s(book, "asin").to_uppercase();
        let authors = strs(&book["authors"]);
        let want = surnames(&names_of(&authors.iter().map(String::as_str).collect::<Vec<_>>()));
        let words = title_words(s(book, "title"));
        let letter = crate::words::last_letter(s(book, "title"));
        let series = s(book, "series").trim().to_lowercase();
        let pos = py_str(&book["series_position"]);
        let st = self.lock();
        let mut keys = self.keys.lock().unwrap_or_else(|p| p.into_inner());
        let mut out = Vec::new();
        for (rel, e) in st.entries.iter() {
            let k = Self::key_of(&mut keys, rel, e);
            if !asin.is_empty() && k.asin == asin {
                out.push(with_why(e.clone(), "asin"));
                continue;
            }
            let shared = !want.is_disjoint(&k.names);
            let why = if !words.is_empty() && shared && k.words == words && k.letter == letter {
                "title"
            } else if !series.is_empty() && !pos.is_empty() && shared && k.series == series && k.pos == pos {
                "series"
            } else {
                continue;
            };
            out.push(with_why(
                e.clone(),
                if other_edition(book, e) { "edition" } else { why },
            ));
        }
        out
    }

    /// Library books whose every title word appears in a release name (or a search term). Normally the author's
    /// surname must be there too; titles of two or more significant words also count without it. `lenient`
    /// (for what the user typed) accepts one-word titles without the author too.
    pub fn match_release(&self, release: &str, lenient: bool) -> Vec<Value> {
        let words: BTreeSet<String> = match_words(release).into_iter().collect();
        let mut hits = Vec::new();
        {
            let st = self.lock();
            let mut keys = self.keys.lock().unwrap_or_else(|p| p.into_inner());
            for (rel, e) in st.entries.iter() {
                let k = Self::key_of(&mut keys, rel, e);
                let tw = &k.words;
                if tw.is_empty() || !tw.iter().all(|w| words.contains(w)) {
                    continue;
                }
                if !k.names.is_disjoint(&words) {
                    hits.push(with_why(e.clone(), "title"));
                } else if lenient || tw.len() >= 2 {
                    hits.push(with_why(e.clone(), "similar"));
                }
            }
        }
        hits.sort_by_key(|e| {
            (
                s(e, "why") != "title",
                std::cmp::Reverse(title_words(s(e, "title")).len()),
            )
        });
        hits
    }

    /// Volumes of a series that are in the library: {volume: folder}.
    pub fn series_owned(&self, series: &str, author: &str) -> BTreeMap<i64, String> {
        let norm = |x: &str| {
            title_words(x)
                .into_iter()
                .filter(|w| !["reihe", "serie", "series", "saga", "trilogie"].contains(&w.as_str()))
                .collect::<Vec<_>>()
                .join(" ")
        };
        let want = norm(series);
        let wanted = if author.is_empty() {
            BTreeSet::new()
        } else {
            surnames(&names_of(&[author]))
        };
        let mut out = BTreeMap::new();
        if want.is_empty() {
            return out;
        }
        for e in self.entries() {
            if norm(s(&e, "series")) != want || (!wanted.is_empty() && wanted.is_disjoint(&Self::names(&e))) {
                continue;
            }
            if let Some(n) = LEADING_NUMBER
                .captures(&py_str(&e["series_position"]))
                .and_then(|c| c[1].parse().ok())
            {
                out.entry(n).or_insert_with(|| s(&e, "path").to_string());
            }
        }
        out
    }

    /// Browse the library: every word of the query in title, author, series or path.
    /// `sort`: "author" (the folder order, default), "title", "new" / "old" (when the files changed last),
    /// "format" (what is not one M4B yet first), "health" (the worst condition by the library check first), "rating" / "rating_best" (Audible's listener ratings).
    pub fn books(&self, query: &str, offset: usize, limit: usize, sort: &str, extra: &Extra) -> Value {
        let (health, ratings) = (extra.health, extra.ratings);
        let issue = if extra.admin { extra.issue } else { "" };
        let sort = if !extra.admin && sort.trim_start_matches('-') == "health" {
            "author"
        } else {
            sort
        };
        let want = match_words(query);
        let mut entries = self.entries();
        if !want.is_empty() {
            entries.retain(|e| {
                let text = [
                    s(e, "title").to_string(),
                    strs(&e["authors"]).join(" "),
                    strs(&e["names"]).join(" "),
                    s(e, "series").to_string(),
                    s(e, "path").to_string(),
                ]
                .join(" ");
                let have: BTreeSet<String> = match_words(&text).into_iter().collect();
                want.iter().all(|w| have.iter().any(|t| t.starts_with(w.as_str())))
            });
        }
        // books that are there more than once: worked out only for the tidy-up list that shows them
        let copies = if issue == "duplicates" {
            self.duplicates()
        } else {
            HashMap::new()
        };
        if !issue.is_empty() {
            entries.retain(|e| {
                if issue == "duplicates" {
                    // twice in the library – or twice (or with leftovers) inside its own folder
                    return copies.contains_key(s(e, "path"))
                        || health
                            .get(s(e, "path"))
                            .is_some_and(|(_, found)| crate::health::in_group(found, "duplicates"));
                }
                if issue == "folders" {
                    return extra.folders.contains(s(e, "path"));
                }
                if issue == "lowrated" {
                    return ratings
                        .get(s(e, "asin"))
                        .is_some_and(|(r, v)| crate::ratings::is_low(*r, *v));
                }
                health
                    .get(s(e, "path"))
                    .is_some_and(|(_, found)| crate::health::in_group(found, issue))
            });
        }
        entries.sort_by_cached_key(shelf_key);
        // a "-" in front reverses the order ("-title" is Z→A, "-health" the best condition first)
        let (reverse, sort) = match sort.strip_prefix('-') {
            Some(base) => (true, base),
            None => (false, sort),
        };
        let added = self.added.lock().unwrap_or_else(|p| p.into_inner()).clone();
        let mtime = |e: &Value| {
            added
                .get(s(e, "path"))
                .copied()
                .unwrap_or_else(|| e["mtime"].as_f64().unwrap_or(0.0))
        };
        // "rating_best" is the old word for "-rating"
        let (reverse, sort) = if sort == "rating_best" {
            (true, "rating")
        } else {
            (reverse, sort)
        };
        // a value per book (lowest first, or highest with a "-"); a book without a value stays at the end, and a
        // value with a lower tier (too few votes) comes after the books of tier 0, whichever way it goes
        let scored = |entries: &mut Vec<Value>, key: &dyn Fn(&Value) -> Option<(u8, f64)>| {
            entries.sort_by(|a, b| match (key(a), key(b)) {
                (Some((ta, x)), Some((tb, y))) => ta.cmp(&tb).then_with(|| {
                    let o = x.partial_cmp(&y).unwrap_or(std::cmp::Ordering::Equal);
                    if reverse { o.reverse() } else { o }
                }),
                (Some(_), None) => std::cmp::Ordering::Less,
                (None, Some(_)) => std::cmp::Ordering::Greater,
                (None, None) => std::cmp::Ordering::Equal,
            });
        };
        match sort {
            // by Audible's listener rating exactly as it is shown; ratings with very few votes after the others
            "rating" => scored(&mut entries, &|e| {
                ratings
                    .get(s(e, "asin"))
                    .map(|(r, n)| (u8::from(*n < crate::ratings::MIN_VOTES), *r))
            }),
            // by the condition the library check found
            "health" => scored(&mut entries, &|e| {
                health.get(s(e, "path")).map(|(score, _)| (0, *score as f64))
            }),
            other => {
                match other {
                    "title" => entries.sort_by_cached_key(|e| name_key(s(e, "title"))),
                    "new" => {
                        entries.sort_by(|a, b| mtime(b).partial_cmp(&mtime(a)).unwrap_or(std::cmp::Ordering::Equal))
                    }
                    "old" => {
                        entries.sort_by(|a, b| mtime(a).partial_cmp(&mtime(b)).unwrap_or(std::cmp::Ordering::Equal))
                    }
                    "format" => entries.sort_by_key(|e| s(e, "format") == "m4b"),
                    _ => {}
                }
                if reverse {
                    entries.reverse();
                }
            }
        }
        // of the books that are there twice, the ones to let go: each keeps its best copy (one M4B, linked to
        // Audible, with a cover, in better condition, the newer one) – a suggestion an admin ticks off, never automatic
        let spares: BTreeSet<String> = if issue == "duplicates" {
            let st = self.lock();
            let rank = |p: &str| {
                let e = st.entries.get(p);
                let e = e.unwrap_or(&Value::Null);
                (
                    s(e, "format") == "m4b",
                    !s(e, "asin").is_empty(),
                    e["cover"].as_bool().unwrap_or(false),
                    health.get(p).map_or(0, |(score, _)| *score),
                    (e["mtime"].as_f64().unwrap_or(0.0) * 1000.0) as i64,
                    std::cmp::Reverse(p.to_string()),
                )
            };
            entries
                .iter()
                .map(|e| s(e, "path"))
                .filter(|p| {
                    copies.get(*p).is_some_and(|other| {
                        let mine = rank(p);
                        // only for the sure reasons: the same ASIN, the same author and title
                        other
                            .iter()
                            .any(|(o, why)| *why != "series" && st.entries.contains_key(o) && rank(o) > mine)
                    })
                })
                .map(str::to_string)
                .collect()
        } else {
            BTreeSet::new()
        };
        let total = entries.len();
        let books: Vec<Value> = entries
            .into_iter()
            .skip(offset)
            .take(limit)
            .map(|e| {
                let mut b = Value::Object(
                    PUBLIC_KEYS
                        .iter()
                        .map(|k| (k.to_string(), e.get(*k).cloned().unwrap_or(Value::Null)))
                        .collect(),
                );
                if let Some((rating, count)) = ratings.get(s(&e, "asin")) {
                    b["rating"] = json!(rating);
                    b["ratings"] = json!(count);
                }
                if extra.admin && extra.settled.contains(s(&e, "path")) {
                    b["settled"] = json!(true);
                }
                // only the chapters: the rest may still be settled, too
                else if extra.admin && extra.chapters_settled.contains(s(&e, "path")) {
                    b["settled"] = json!("chapters");
                } else if extra.admin && extra.folders_settled.contains(s(&e, "path")) {
                    b["settled"] = json!("folders");
                }
                if let Some(other) = copies.get(s(&e, "path")) {
                    b["copies"] = other.iter().map(|(p, why)| json!({"path": p, "why": why})).collect();
                }
                if spares.contains(s(&e, "path")) {
                    b["spare"] = json!(true);
                }
                b
            })
            .collect();
        if issue == "duplicates" {
            return json!({"total": total, "offset": offset, "books": books, "spares": spares});
        }
        json!({"total": total, "offset": offset, "books": books})
    }

    pub fn stats(&self) -> Value {
        let st = self.lock();
        let error = st.trouble.as_ref().map(Trouble::text);
        let n = st.entries.len();
        let m4b = st.entries.values().filter(|e| e["format"] == "m4b").count();
        json!({"books": n, "m4b": m4b, "other": n - m4b, "last_scan": st.last_scan, "scanning": st.scanning,
               "error": error, "unreadable": st.unreadable})
    }
}

/// An author-like tag or folder name: resolved separators, no translators.
fn clean_names(value: &str) -> String {
    crate::audible::strip_roles(&crate::audible::unseparated(value))
}

fn with_why(mut e: Value, why: &str) -> Value {
    e["why"] = json!(why);
    e
}

/// Another volume: other numbers in the title ("Neuseeland 2"), or other positions in the same series.
fn other_volume(a: &Key, b: &Key) -> bool {
    let numbers = |k: &Key| -> BTreeSet<String> {
        k.words
            .iter()
            .filter(|w| w.chars().all(|c| c.is_ascii_digit()))
            .cloned()
            .collect()
    };
    numbers(a) != numbers(b) || (a.series == b.series && !a.pos.is_empty() && !b.pos.is_empty() && a.pos != b.pos)
}

/// str() of a JSON value the way Python prints it for series positions ("" for None).
fn py_str(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::String(x) => x.clone(),
        other => other.to_string(),
    }
}

/// A name in an old code page that could not be given its UTF-8 spelling (read-only, or that name is taken): said
/// once, instead of the book silently missing.
fn unreadable_name(path: &Path) {
    static SAID: LazyLock<Mutex<BTreeSet<PathBuf>>> = LazyLock::new(Default::default);
    if SAID
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .insert(path.to_path_buf())
    {
        crate::text::warn(
            "Bibliothek",
            &crate::text::t(
                "Name nicht lesbar (alter Windows-Zeichensatz, nicht UTF-8) und nicht umzubenennen: {name}",
                &[("name", &crate::charset::name(path.as_os_str()))],
            ),
        );
    }
}

/// The audio files of the book in `folder`, as the scan of the library groups them: its own and those of its discs
/// ("CD1/…"). A folder with audio inside it is a book of its own – unless `folder` has no files itself.
pub fn own_audio(folder: &Path) -> Vec<String> {
    let all = media::collect_audio(folder);
    let own: Vec<String> = all
        .iter()
        .filter(|f| match f.rsplit_once('/') {
            None => true,
            Some((dir, _)) => !dir.contains('/') && DISC.is_match(dir),
        })
        .cloned()
        .collect();
    if own.is_empty() { all } else { own }
}

/// The files that are the book in `folder` itself, never those of a book in a folder below it: its own and those of its
/// discs. The library's own folder has its loose files only (a "CD1" there is a book of its own).
pub fn own_only(root: &Path, folder: &Path) -> Vec<String> {
    let loose = rel_of(root, folder) == ".";
    let mut files = media::collect_audio(folder);
    files.retain(|f| match f.rsplit_once('/') {
        None => true,
        Some((dir, _)) => !loose && !dir.contains('/') && DISC.is_match(dir),
    });
    files
}

/// Any audio in or below `folder`, hidden and parked folders included – and also when it cannot be read: what
/// cannot be seen may not be removed or taken for empty.
pub fn has_audio(folder: &Path) -> bool {
    every_audio(folder, &|_| true)
}

/// Whether there is audio below `folder` (relative path) that `wanted` picks; unreadable counts as yes.
fn every_audio(folder: &Path, wanted: &dyn Fn(&str) -> bool) -> bool {
    let mut stack = vec![(folder.to_path_buf(), String::new())];
    while let Some((dir, rel)) = stack.pop() {
        let rd = match std::fs::read_dir(&dir) {
            Ok(rd) => rd,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(_) => return true,
        };
        for e in rd {
            let Ok(e) = e else { return true };
            let name = e.file_name().to_string_lossy().into_owned();
            let sub = if rel.is_empty() {
                name.clone()
            } else {
                format!("{rel}/{name}")
            };
            if media::is_real_dir(&e.path()) {
                stack.push((e.path(), sub));
            } else if media::is_audio(&name) && media::is_regular(&e.path()) && wanted(&sub) {
                return true;
            }
        }
    }
    false
}

/// The files of the book in `folder` that carry chapters: its M4B – or several, when it came in parts. An MP3 beside
/// them (a bonus track, the old copy) is not one of them.
pub fn chapter_files(folder: &Path) -> Vec<String> {
    let mut files = own_audio(folder);
    files.retain(|f| {
        let l = f.to_lowercase();
        l.ends_with(".m4b") || l.ends_with(".m4a")
    });
    files
}

/// os.path.relpath for a folder inside the library ("." for the library itself).
pub fn rel_of(root: &Path, folder: &Path) -> String {
    match folder.strip_prefix(root) {
        Ok(r) if r.as_os_str().is_empty() => ".".into(),
        Ok(r) => r.display().to_string(),
        Err(_) => folder.display().to_string(),
    }
}

/// Same book, different recording: both sides name their narrators and not one of them is the same person.
/// Unknown narrators on either side count as the same edition – better ask once too often than download twice.
pub(crate) fn other_edition(book: &Value, entry: &Value) -> bool {
    // a special production ("mit voller Besetzung", "Full Cast", "Hörspiel") on one side only: another edition,
    // whatever the tags say about narrators (many MP3 books name only the author)
    let marked = |v: &Value, keys: &[&str]| {
        crate::edition::production_marked(&keys.iter().map(|k| s(v, k)).collect::<Vec<_>>().join(" "))
    };
    if marked(book, &["title", "subtitle", "series"]) != marked(entry, &["title", "series", "path"]) {
        return true;
    }
    let (a, b) = (strs(&book["narrators"]), strs(&entry["narrators"]));
    let keys = |n: &[String]| {
        surnames(&names_of(&n.iter().map(String::as_str).collect::<Vec<_>>()))
            .into_iter()
            .filter(|k| {
                !matches!(
                    k.as_str(),
                    "cast" | "besetzung" | "diverse" | "various" | "sprecher" | "div"
                )
            })
            .collect::<BTreeSet<String>>()
    };
    let (ka, kb) = (keys(&a), keys(&b));
    !ka.is_empty() && !kb.is_empty() && ka.is_disjoint(&kb)
}

/// The library entry of one book folder: tags of the M4B (or of the first audio file), folder names as fallback.
fn entry(folder: &Path, rel: &str, audio: &[String], mtime: f64) -> Value {
    let mut cover = has_cover_file(folder);
    let m4b = audio.iter().find(|f| {
        let l = f.to_lowercase();
        l.ends_with(".m4b") || l.ends_with(".m4a")
    });
    let (book, mut names): (Value, Vec<String>) = if let Some(m) = m4b {
        let mut b = media::read_book(&folder.join(m));
        // a translator is no author, whatever the tool that tagged the file made of them
        b["authors"] = json!(crate::audible::without_roles(&strs(&b["authors"])));
        let names = names_of(&strs(&b["authors"]).iter().map(String::as_str).collect::<Vec<_>>());
        (b, names)
    } else {
        let info = media::probe_cached(&folder.join(&audio[0]));
        cover = cover || !info["cover_codec"].is_null();
        let tags = &info["tags"];
        let people = ["album_artist", "artist", "composer"].map(|k| clean_names(s(tags, k)));
        let names = names_of(&people.each_ref().map(String::as_str));
        let asin = if s(tags, "asin").is_empty() {
            tags["audible_asin"].clone()
        } else {
            tags["asin"].clone()
        };
        (
            json!({"title": s(tags, "album"), "authors": names.iter().take(1).collect::<Vec<_>>(), "asin": asin}),
            names,
        )
    };
    let mut parts: Vec<&str> = rel.split('/').collect();
    // "Div/…": a heap of books, not their author
    if parts.len() > 1 && is_catch_all(parts[0]) {
        parts.remove(0);
    }
    let last = parts[parts.len() - 1];
    let mut folder_author = (parts.len() > 1).then(|| parts[0].to_string());
    folder_author = folder_author.map(|a| clean_names(&a)).filter(|a| !a.is_empty());
    let mut folder_title = VOLUME_PREFIX.replace(last, "").into_owned();
    if folder_author.is_none()
        && let Some((a, t)) = split_author_title(last)
    {
        folder_author = Some(a);
        folder_title = t;
    }
    if let Some(a) = &folder_author {
        for n in names_of(&[a]) {
            if !names.contains(&n) {
                names.push(n);
            }
        }
    }
    let mut title = if s(&book, "title").is_empty() {
        folder_title
    } else {
        s(&book, "title").to_string()
    };
    // album tags like "Theodor Storm - Der Schimmelreiter": the author is not part of the title
    if let Some((a, t)) = split_author_title(&title)
        && !surnames(&names_of(&[&a])).is_disjoint(&surnames(&names))
    {
        title = t;
    }
    let (title, unabridged) = without_unabridged(&title);
    // M4B: our own tags. MP3 & co.: the artist tag is often the narrator – a folder named after the author wins
    let tag_authors = strs(&book["authors"]);
    let authors: Vec<String> = match (&folder_author, m4b) {
        (Some(a), None) => vec![a.clone()],
        _ if !tag_authors.is_empty() => tag_authors,
        (Some(a), _) => vec![a.clone()],
        _ => Vec::new(),
    };
    let asin = s(&book, "asin").to_uppercase();
    let series = match s(&book, "series") {
        "" => (parts.len() > 2)
            .then(|| parts[1].to_string())
            .map(Value::from)
            .unwrap_or(Value::Null),
        x => json!(x),
    };
    let position = match &book["series_position"] {
        Value::String(x) if !x.is_empty() => json!(x),
        Value::Null | Value::String(_) => (parts.len() > 2)
            .then(|| VOLUME.captures(last).map(|c| c[1].to_string()))
            .flatten()
            .map(Value::from)
            .unwrap_or(Value::Null),
        other => other.clone(),
    };
    // narrators: from our own M4B tags; for MP3 & co. the names in the tags that are not the author
    let narrators: Vec<String> = if m4b.is_some() {
        strs(&book["narrators"])
    } else {
        let author_keys = surnames(&names_of(&authors.iter().map(String::as_str).collect::<Vec<_>>()));
        let tags = &media::probe_cached(&folder.join(&audio[0]))["tags"];
        let mut out: Vec<String> = Vec::new();
        let people = ["narrator", "performer", "artist", "album_artist", "composer"].map(|k| clean_names(s(tags, k)));
        for n in names_of(&people.each_ref().map(String::as_str)) {
            if !surnames(&[&n]).is_disjoint(&author_keys) || out.contains(&n) || n.contains(',') {
                continue;
            }
            out.push(n);
        }
        out
    };
    let format = if m4b.is_some() {
        "m4b".to_string()
    } else {
        audio[0]
            .rsplit_once('.')
            .map(|x| x.1.to_lowercase())
            .unwrap_or_default()
    };
    json!({
        "v": ENTRY_VERSION, "path": rel, "files": audio.len(), "mtime": mtime, "names": names,
        "cover": cover || book["_cover"].as_bool().unwrap_or(false),
        "cover_v": cover_version(folder),
        "title": title, "unabridged": unabridged, "authors": authors, "narrators": narrators,
        "asin": if asin.is_empty() { Value::Null } else { json!(asin) },
        "series": series, "series_position": position, "format": format,
    })
}

#[cfg(test)]
mod tests {
    /// Seen in a library: the author tag "div." made "div/Sammlung" the proposed place for "Div/Sammlung".
    #[test]
    fn a_heap_is_a_heap_with_or_without_a_full_stop() {
        for name in ["Div", "Div.", "div.", " DIV. ", "Misc.", "Sonstige"] {
            assert!(super::is_catch_all(name), "{name}");
        }
        for name in ["Diva", "Diverse", "Miss C.", "Vera Sonstig"] {
            assert!(!super::is_catch_all(name), "{name}");
        }
    }
    #[test]
    fn quiet_ends_also_with_a_panic() {
        assert!(std::panic::catch_unwind(|| super::quietly(|| panic!("boom"))).is_err());
        assert!(!super::QUIET.get());
    }

    #[test]
    fn a_book_in_a_folder_of_its_own_inside_another_book_is_not_part_of_it() {
        let dir = std::env::temp_dir().join(format!("hw-nested-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let put = |f: &str| {
            let p = dir.join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, b"x").unwrap();
        };
        // volume 5 was dropped into the folder of volume 1: two books, like the scan of the library sees them
        put("Eins/01 - Eins.m4b");
        put("Eins/5 - Fünf/01 - Fünf.m4b");
        assert_eq!(super::own_audio(&dir.join("Eins")), ["01 - Eins.m4b"]);
        assert_eq!(super::own_audio(&dir.join("Eins/5 - Fünf")), ["01 - Fünf.m4b"]);
        // the discs of a book belong to it
        put("CDs/CD1/1.mp3");
        put("CDs/CD2/1.mp3");
        assert_eq!(super::own_audio(&dir.join("CDs")), ["CD1/1.mp3", "CD2/1.mp3"]);
        // a folder without files of its own: everything below it, as before
        put("Autor/Buch/1.mp3");
        assert_eq!(super::own_audio(&dir.join("Autor")), ["Buch/1.mp3"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn tracks_left_hidden_by_a_rename_are_picked_up() {
        let dir = std::env::temp_dir().join(format!("hw-rnscan-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let book = dir.join("lib").join("Buch");
        std::fs::create_dir_all(&book).unwrap();
        std::fs::write(book.join(".rn~0~01.mp3"), b"a").unwrap();
        std::fs::write(book.join(".rn-1-7.mp3"), b"b").unwrap();
        let db = crate::db::Db::open(&dir.join("db.sqlite")).unwrap();
        let index = super::LibraryIndex::new(&dir.join("lib"), db);
        assert_eq!(
            index.walk(&|_| Ok(())).ok().unwrap().books["Buch"],
            ["01.mp3", "rn-1-7.mp3"]
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn unabridged_is_a_field_and_real_words_in_brackets_stay() {
        for (title, shown, unabridged) in [
            ("Der Insasse (Ungekürzt)", "Der Insasse", true),
            ("Views [Unabridged]", "Views", true),
            ("Views (Ungekürzte Lesung)", "Views", true),
            ("Die Verwandlung (Gekürzt)", "Die Verwandlung (Gekürzt)", false),
            ("Sturmhöhe (Wuthering Heights)", "Sturmhöhe (Wuthering Heights)", false),
            ("Ungekürzt", "Ungekürzt", false),
            ("Er sagte (ungekürzt) nichts", "Er sagte (ungekürzt) nichts", false),
        ] {
            assert_eq!(
                super::without_unabridged(title),
                (shown.to_string(), unabridged),
                "{title}"
            );
        }
    }

    #[test]
    fn two_titles_under_one_asin_are_found() {
        let dir = std::env::temp_dir().join(format!("hw-clash-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let idx = super::LibraryIndex::new(&dir, crate::db::Db::memory());
        for (rel, title, asin) in [
            ("A/True Crime Neuseeland", "True Crime Neuseeland", "B0DBMGW97D"),
            ("A/True Crime Neuseeland 2", "True Crime Neuseeland 2", "B0DBMGW97D"),
            ("A/Kopie 1", "Zwei Mal da", "B0COPY"),
            ("A/Kopie 2", "Zwei Mal da", "B0COPY"),
            ("A/Ohne", "Ohne 3", ""),
        ] {
            idx.lock().entries.insert(
                rel.into(),
                serde_json::json!({"path": rel, "title": title, "authors": ["A"], "asin": asin}),
            );
        }
        let found = idx.asin_clashes();
        let mut got: Vec<&String> = found.keys().collect();
        got.sort();
        assert_eq!(got, ["A/True Crime Neuseeland", "A/True Crime Neuseeland 2"]);
        assert_eq!(found["A/True Crime Neuseeland 2"], ["A/True Crime Neuseeland"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_suggestion_in_another_edition_is_owned_but_another_work_is_not() {
        let dir = std::env::temp_dir().join(format!("hw-owns-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let idx = super::LibraryIndex::new(&dir, crate::db::Db::memory());
        for (rel, title, narrators) in [
            (
                "Brianna Wiest/The Mountain Is You",
                "The Mountain Is You",
                "Stacey Glemboski",
            ),
            ("Brianna Wiest/Pillow", "The Pivot Year: 365 Days", "Stacey Glemboski"),
            ("Frank Herbert/Dune Messiah", "Dune: Messiah", "Scott Brick"),
        ] {
            let author = rel.split('/').next().unwrap();
            idx.lock().entries.insert(
                rel.to_string(),
                serde_json::json!({"path": rel, "title": title, "authors": [author], "narrators": [narrators], "asin": "B0OWNED"}),
            );
        }
        let book = |title: &str, subtitle: &str, author: &str| serde_json::json!({"title": title, "subtitle": subtitle, "authors": [author], "narrators": ["Someone Else"], "asin": "B0OTHER"});
        // read by somebody else: still the same book
        assert!(idx.owns(&book("The Mountain is You", "", "Brianna Wiest")));
        // the shop keeps the subtitle apart, the library's title carries it
        assert!(idx.owns(&book("The Pivot Year", "365 Days", "Brianna Wiest")));
        // other works of the author
        assert!(!idx.owns(&book("The Pivot Year", "A Workbook", "Brianna Wiest")));
        assert!(!idx.owns(&book("101 Essays", "", "Brianna Wiest")));
        assert!(!idx.owns(&book("Dune", "", "Frank Herbert")));
        assert!(!idx.owns(&book("The Mountain Is You", "", "Anna Autorin")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_new_picture_within_the_same_second_gets_a_new_version() {
        // two covers chosen one after the other: the address of the picture must change, else the old one stays
        let dir = std::env::temp_dir().join(format!("hw-cover-v-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let at = |secs: f64| {
            let t = std::time::UNIX_EPOCH + std::time::Duration::from_secs_f64(secs);
            let f = std::fs::File::options()
                .write(true)
                .open(dir.join("cover.png"))
                .unwrap();
            f.set_times(std::fs::FileTimes::new().set_modified(t).set_accessed(t))
                .unwrap();
        };
        std::fs::write(dir.join("cover.png"), b"rot").unwrap();
        at(1_600_000_000.2);
        let first = cover_version(&dir);
        std::fs::write(dir.join("cover.png"), b"blau").unwrap();
        at(1_600_000_000.7);
        assert_ne!(cover_version(&dir), first);
        assert_eq!(cover_version(&dir.join("nichtda")), 0);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    use super::*;

    #[test]
    fn other_recordings_are_other_editions() {
        let entry = json!({"narrators": ["Rufus Beck"]});
        let book = |n: Value| json!({"title": "Der Stein", "narrators": n});
        // a new production with a whole cast: another edition
        assert!(other_edition(
            &book(json!(["Felix von Manteuffel", "Anna Muster", "Full Cast"])),
            &entry
        ));
        // the same reader, written differently or among others: the same edition
        assert!(!other_edition(&book(json!(["R. Beck"])), &entry));
        assert!(!other_edition(&book(json!(["Anna Muster", "Rufus Beck"])), &entry));
        // unknown on either side: treated as the same edition (asked rather than downloaded twice)
        assert!(!other_edition(&book(json!([])), &entry));
        assert!(!other_edition(&book(Value::Null), &json!({"narrators": []})));
        // "Full cast" / "Diverse" alone say nothing about who reads
        assert!(!other_edition(&book(json!(["Full Cast"])), &entry));
        // the production itself says so – even when the old MP3s name no narrator at all
        let mp3 = json!({"title": "Der Stein", "series": "Die Reihe", "path": "Anna Autorin/Die Reihe/01 - Der Stein", "narrators": []});
        let cast =
            json!({"title": "Der Stein", "series": "Die Reihe (Hörbücher mit voller Besetzung)", "narrators": []});
        assert!(other_edition(&cast, &mp3));
        assert!(!other_edition(
            &json!({"title": "Der Stein", "series": "Die Reihe"}),
            &mp3
        ));
        let both = json!({"title": "Der Stein", "path": "Anna Autorin/Hörspiel/Der Stein", "narrators": []});
        assert!(!other_edition(
            &json!({"title": "Der Stein", "subtitle": "Das Hörspiel"}),
            &both
        ));
    }

    #[test]
    fn the_library_sorts_by_audible_rating() {
        let db = Db::memory();
        let idx = LibraryIndex::new(Path::new(""), db.clone());
        let e = |p: &str, asin: Option<&str>| {
            json!({"v": ENTRY_VERSION, "path": p, "title": p, "authors": ["A"], "names": ["a"], "files": 1, "mtime": 1.0,
                   "format": "m4b", "cover": true, "asin": asin})
        };
        idx.store(
            &[
                e("Gut", Some("G")),
                e("Schlecht", Some("S")),
                e("Ohne", None),
                e("Wenige", Some("W")),
            ],
            &[],
            Some(1.0),
        )
        .unwrap();
        let idx = LibraryIndex::new(Path::new(""), db); // entries come back from the database
        // by the rating as shown (ascending: lowest first); 4.9 from two people has too few votes and follows the
        // others; no ASIN or no rating: at the end
        let ratings: HashMap<String, (f64, i64)> = [
            ("G".into(), (4.6, 2000)),
            ("S".into(), (2.8, 500)),
            ("W".into(), (4.9, 2)),
        ]
        .into();
        let titles = |sort: &str| -> Vec<String> {
            idx.books(
                "",
                0,
                10,
                sort,
                &Extra {
                    folders: &Default::default(),
                    health: &HashMap::new(),
                    ratings: &ratings,
                    issue: "",
                    admin: true,
                    settled: &Default::default(),
                    chapters_settled: &Default::default(),
                    folders_settled: &Default::default(),
                },
            )["books"]
                .as_array()
                .unwrap()
                .iter()
                .map(|b| b["title"].as_str().unwrap().to_string())
                .collect()
        };
        assert_eq!(titles("rating"), ["Schlecht", "Gut", "Wenige", "Ohne"]);
        assert_eq!(titles("rating_best"), ["Gut", "Schlecht", "Wenige", "Ohne"]);
        assert_eq!(titles("-rating"), titles("rating_best"));
        // a "-" in front turns any order around
        assert_eq!(titles("title"), ["Gut", "Ohne", "Schlecht", "Wenige"]);
        assert_eq!(titles("-title"), ["Wenige", "Schlecht", "Ohne", "Gut"]);
        let books = idx.books(
            "",
            0,
            10,
            "rating",
            &Extra {
                folders: &Default::default(),
                health: &HashMap::new(),
                ratings: &ratings,
                issue: "",
                admin: true,
                settled: &Default::default(),
                chapters_settled: &Default::default(),
                folders_settled: &Default::default(),
            },
        );
        assert_eq!(books["books"][0]["ratings"], 500);
    }

    #[test]
    fn rewriting_a_book_does_not_make_it_new() {
        let db = Db::memory();
        let idx = LibraryIndex::new(Path::new(""), db.clone());
        let e = |p: &str, m: f64| json!({"path": p, "mtime": m});
        let found: HashMap<String, Value> = [
            ("Alt".to_string(), e("Alt", 1000.0)),
            ("Auch alt".to_string(), e("Auch alt", 2000.0)),
        ]
        .into();
        idx.note_added(&found);
        // an old library keeps the order of its files' own times
        assert_eq!(idx.added.lock().unwrap()["Alt"], 1000.0);
        // its tags were rewritten: the file is newer now, the book is not
        let rewritten: HashMap<String, Value> = [
            ("Alt".to_string(), e("Alt", 9_999_999_999.0)),
            ("Auch alt".to_string(), e("Auch alt", 2000.0)),
        ]
        .into();
        idx.note_added(&rewritten);
        assert_eq!(idx.added.lock().unwrap()["Alt"], 1000.0);
        // a book that shows up later is new now
        let mut more = rewritten.clone();
        more.insert("Neu".into(), e("Neu", 1.0));
        idx.note_added(&more);
        assert!(idx.added.lock().unwrap()["Neu"] > 1_000_000.0);
        // and it is remembered across a restart
        let again = LibraryIndex::new(Path::new(""), db);
        assert_eq!(again.added.lock().unwrap()["Alt"], 1000.0);
    }

    #[test]
    fn a_book_filed_anew_keeps_the_time_it_was_first_seen() {
        let idx = LibraryIndex::new(Path::new(""), Db::memory());
        idx.note_added(&[("Alt/Titel".to_string(), json!({"path": "Alt/Titel", "mtime": 1000.0}))].into());
        let told = std::sync::Arc::new(Mutex::new(Vec::new()));
        let t2 = told.clone();
        idx.on_rewritten(Box::new(move |rel, t| t2.lock().unwrap().push((rel.to_string(), t))));
        // filed anew under another folder: the old time goes along, and the media servers are told
        let first = idx.added_of("Alt/Titel").unwrap();
        idx.keep_added("Neu/Titel", first);
        assert_eq!(idx.added_of("Neu/Titel"), Some(1000.0));
        assert_eq!(*told.lock().unwrap(), [("Neu/Titel".to_string(), 1000.0)]);
        // never later than it was
        idx.keep_added("Neu/Titel", 5000.0);
        assert_eq!(idx.added_of("Neu/Titel"), Some(1000.0));
    }

    #[test]
    fn books_in_the_library_twice_are_found() {
        let idx = LibraryIndex::new(Path::new(""), Db::memory());
        let e = |path: &str, title: &str, asin: Value, narrators: Value| {
            json!({"v": ENTRY_VERSION, "path": path, "title": title, "authors": ["Sebastian Fitzek"],
                   "names": ["fitzek"], "narrators": narrators, "asin": asin, "files": 1, "format": "m4b"})
        };
        let entries = [
            e("Fitzek/Der Nachbar", "Der Nachbar", Value::Null, json!([])),
            e(
                "Fitzek/Der Nachbar (2025)",
                "Der Nachbar",
                json!("B0X1"),
                json!(["Simon Jäger"]),
            ),
            e(
                "Fitzek/Elternabend",
                "Elternabend",
                json!("B0X2"),
                json!(["Anna Muster"]),
            ),
            e(
                "Fitzek/Elternabend (2023)",
                "Elternabend – Kein Horror",
                json!("B0X2"),
                json!(["Anna Muster"]),
            ),
            // the radio play next to the reading: another edition, not a copy
            e("Fitzek/Der Heimweg", "Der Heimweg", Value::Null, json!(["Simon Jäger"])),
            e(
                "Fitzek/Der Heimweg - Das Hörspiel",
                "Der Heimweg",
                Value::Null,
                json!([]),
            ),
            e("Fitzek/Das Kind", "Das Kind", Value::Null, json!([])),
            // two volumes of one series: the same ASIN by mistake does not make them one book …
            e(
                "Fitzek/Neuseeland",
                "True Crime Neuseeland: Wahre Verbrechen",
                json!("B0X3"),
                json!(["N"]),
            ),
            e(
                "Fitzek/Neuseeland 2",
                "True Crime Neuseeland 2 - Wahre Verbrechen",
                json!("B0X3"),
                json!(["N"]),
            ),
        ];
        let mut entries = entries.to_vec();
        // … and neither do other positions in the same series
        for (path, pos) in [("Fitzek/Teil 1", "1"), ("Fitzek/Teil 2", "2")] {
            let mut x = e(path, "Die Reihe", json!("B0X4"), json!(["N"]));
            x["series"] = json!("Die Reihe");
            x["series_position"] = json!(pos);
            entries.push(x);
        }
        idx.lock().entries = entries.iter().map(|e| (s(e, "path").to_string(), e.clone())).collect();
        let d = idx.duplicates();
        assert_eq!(
            d["Fitzek/Der Nachbar"],
            vec![("Fitzek/Der Nachbar (2025)".to_string(), "title")]
        );
        assert_eq!(
            d["Fitzek/Der Nachbar (2025)"],
            vec![("Fitzek/Der Nachbar".to_string(), "title")]
        );
        assert_eq!(
            d["Fitzek/Elternabend"],
            vec![("Fitzek/Elternabend (2023)".to_string(), "asin")]
        );
        assert!(!d.contains_key("Fitzek/Der Heimweg"));
        assert!(!d.contains_key("Fitzek/Das Kind"));
        assert_eq!(d.len(), 4);
    }

    /// "Vitamin C" and "Vitamin D" are two books: the single letter at the end is all that tells them apart.
    #[test]
    fn a_single_letter_at_the_end_is_another_title() {
        let idx = LibraryIndex::new(Path::new(""), Db::memory());
        let book = |path: &str, title: &str| {
            (
                path.to_string(),
                json!({"path": path, "title": title, "authors": ["Ada Autor"], "names": ["autor"]}),
            )
        };
        idx.lock().entries = [
            book("A/C", "Vitamin C"),
            book("A/D", "Vitamin D (Ungekürzt)"),
            book("A/D2", "Vitamin D"),
            book("A/0", "Vitamin"),
            book("A/K1", "Kain's Kind"),
            book("A/K2", "Kains Kind"),
        ]
        .into_iter()
        .collect();
        let copies = idx.duplicates();
        let of = |p: &str| {
            copies
                .get(p)
                .map_or(Vec::new(), |v| v.iter().map(|(p, _)| p.clone()).collect::<Vec<_>>())
        };
        assert_eq!(of("A/D"), ["A/D2"]);
        assert!(of("A/C").is_empty() && of("A/0").is_empty(), "{copies:?}");
        // nor is a new one "already in the library"
        let have = |title: &str| {
            idx.matches(&json!({"title": title, "authors": ["Ada Autor"]}))
                .iter()
                .map(|e| e["path"].as_str().unwrap().to_string())
                .collect::<Vec<_>>()
        };
        assert_eq!(have("Vitamin C"), ["A/C"]);
        assert!(have("Vitamin E").is_empty());
        assert_eq!(have("Vitamin"), ["A/0"]);
    }

    #[test]
    fn one_wrong_tag_on_thousands_of_books_is_no_copy() {
        // a tagger wrote the same album and artist into every book: not 2000 copies of each other (that took
        // 44 s and over a gigabyte for 3000 books), just nothing to show
        let idx = LibraryIndex::new(Path::new(""), Db::memory());
        let n = MAX_COPIES * 40;
        idx.lock().entries = (0..n)
            .map(|i| {
                let path = format!("Verlag/Folge {i:04}");
                (
                    path.clone(),
                    json!({"path": path, "title": "Hörbuch", "authors": ["Unbekannt"], "names": ["unbekannt"]}),
                )
            })
            .collect();
        let started = std::time::Instant::now();
        assert!(idx.duplicates().is_empty());
        assert!(started.elapsed().as_secs() < 5);
    }

    #[test]
    fn reworked_books_keep_their_dates_at_once_or_after_the_scan() {
        let dir = std::env::temp_dir().join(format!("hw-held-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("A/Buch")).unwrap();
        let m4b = dir.join("A/Buch/Buch.m4b");
        std::fs::write(&m4b, b"alt").unwrap();
        let old = 1_600_000_000.0;
        crate::media::tests::date(&m4b, old);
        crate::media::tests::date(&dir.join("A/Buch"), old);
        let db = Db::memory();
        let idx = LibraryIndex::new(&dir, db.clone());
        let rework = |idx: &LibraryIndex, text: &[u8]| {
            let before = idx.times_before("A/Buch");
            std::fs::write(&m4b, text).unwrap();
            idx.put_back_times("A/Buch", before);
            idx.refresh("A/Buch");
        };
        let shown = |idx: &LibraryIndex| idx.lock().entries["A/Buch"]["mtime"].as_f64();
        // no media server to wait for: the dates are back at once
        rework(&idx, b"neu");
        assert_eq!(media::mtime(&m4b), Some(old));
        assert!(!idx.holds_times());
        // Plex has to read the new files first: held, while the library already shows the old date
        idx.on_defer_times(Box::new(|| true));
        let asked = now() - 1.0;
        rework(&idx, b"neuer");
        assert!(media::mtime(&m4b).unwrap() > old + 1000.0);
        assert_eq!(shown(&idx), Some(old));
        // reworked again before the scan: still the first dates
        rework(&idx, b"noch neuer");
        assert_eq!(shown(&idx), Some(old));
        // a scan asked before the rework does not let them go; they survive a restart
        assert_eq!(idx.put_back_held(asked), 0);
        let again = LibraryIndex::new(&dir, db);
        assert!(again.holds_times());
        assert_eq!(again.put_back_held(f64::MAX), 1);
        assert_eq!(media::mtime(&m4b), Some(old));
        assert_eq!(media::mtime(&dir.join("A/Buch")), Some(old));
        assert!(!again.holds_times());
        // a book filed elsewhere meanwhile: its old folder gets nothing
        again.on_defer_times(Box::new(|| true));
        rework(&again, b"anders");
        again.forget_held("A/Buch");
        assert_eq!(again.put_back_held(f64::MAX), 0);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn stored_entries_come_back_whole() {
        // after a restart the scan must find the full entry, or it reads every book again (minutes for thousands)
        let db = Db::memory();
        let idx = LibraryIndex::new(Path::new(""), db.clone());
        let e = json!({"v": ENTRY_VERSION, "path": "A/B", "title": "B", "authors": ["A"], "names": ["a"],
            "narrators": ["N"], "files": 3, "mtime": 1.5, "format": "mp3", "cover": true});
        idx.store(std::slice::from_ref(&e), &[], Some(2.0)).unwrap();
        let again = LibraryIndex::new(Path::new(""), db);
        let st = again.lock();
        assert_eq!(st.entries["A/B"], e);
        assert_eq!(st.last_scan, Some(2.0));
    }

    /// A library folder with one book per name, and its index.
    fn shelf(name: &str, books: &[&str]) -> (std::path::PathBuf, super::LibraryIndex) {
        let dir = std::env::temp_dir().join(format!("hw-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for b in books {
            let file = dir.join("lib").join(b).join("01.mp3");
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, b"a").unwrap();
        }
        let db = crate::db::Db::open(&dir.join("db.sqlite")).unwrap();
        let index = super::LibraryIndex::new(&dir.join("lib"), db);
        (dir, index)
    }

    fn sorted(mut v: Vec<String>) -> Vec<String> {
        v.sort();
        v
    }

    /// A share that fails for everything whose path ends like this.
    fn failing(end: &'static str) -> impl Fn(&std::path::Path) -> std::io::Result<()> {
        move |p| match p.ends_with(end) {
            true => Err(std::io::Error::other("share gone")),
            false => Ok(()),
        }
    }

    #[test]
    fn the_order_by_author_and_by_title() {
        let (dir, index) = shelf("order", &["A/Eins"]);
        index.scan().unwrap();
        let book = |path: &str, title: &str, author: &str| {
            let file = dir.join("lib").join(path).join("b.m4b");
            index.add(&file, &json!({"title": title, "authors": [author]}));
        };
        book("Div/Heft", "Heft", "Bea Autorin");
        book("Cora/Reihe/99 - Neun", "Neun", "Cora");
        book("Cora/Reihe/100 - Hundert", "Hundert", "Cora");
        book("Özlem/Übermut", "Übermut", "Özlem");
        book("Paul/Vier", "Vier", "Paul");
        let extra = super::Extra {
            health: &HashMap::new(),
            ratings: &HashMap::new(),
            folders: &Default::default(),
            settled: &Default::default(),
            chapters_settled: &Default::default(),
            folders_settled: &Default::default(),
            issue: "",
            admin: true,
        };
        let order = |sort: &str| -> Vec<String> {
            let found = index.books("", 0, 50, sort, &extra);
            let books = found["books"].as_array().unwrap();
            books.iter().map(|b| s(b, "path").to_string()).collect()
        };
        assert_eq!(
            order("author"),
            [
                "A/Eins",
                "Div/Heft",
                "Cora/Reihe/99 - Neun",
                "Cora/Reihe/100 - Hundert",
                "Özlem/Übermut",
                "Paul/Vier"
            ]
        );
        assert_eq!(order("title")[4..], ["Özlem/Übermut", "Paul/Vier"]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn what_a_scan_cannot_read_stays_as_it_was() {
        let books = ["A/Eins", "A/Zwei", "B/Drei/CD1", "B/Drei/CD2", "C/Vier"];
        let (dir, index) = shelf("blind", &books);
        index.scan().unwrap();
        let all = ["A/Eins", "A/Zwei", "B/Drei", "C/Vier"];
        assert_eq!(sorted(index.paths()), all);
        let added = index.added_of("A/Eins");
        // a folder that cannot be listed, and one disc of a book
        for (end, folders) in [("lib/A", 1), ("Drei/CD2", 1)] {
            index.scan_with(false, &failing(end)).unwrap();
            assert_eq!(sorted(index.paths()), all, "{end}");
            assert_eq!(index.entry("B/Drei").unwrap()["files"], 2, "{end}");
            assert_eq!(index.stats()["unreadable"], folders, "{end}");
        }
        assert_eq!(index.added_of("A/Eins"), added);
        // really deleted: gone, also while something else cannot be read
        std::fs::remove_dir_all(dir.join("lib/C")).unwrap();
        index.scan_with(false, &failing("lib/A")).unwrap();
        assert_eq!(sorted(index.paths()), ["A/Eins", "A/Zwei", "B/Drei"]);
        index.scan().unwrap();
        assert_eq!(index.stats()["unreadable"], 0);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_share_that_goes_away_during_the_walk_changes_nothing() {
        let (dir, index) = shelf("midwalk", &["A/Eins", "B/Zwei"]);
        index.scan().unwrap();
        let (root, away) = (index.root.clone(), dir.join("away"));
        let unmount = move |p: &std::path::Path| {
            if p.ends_with("lib/A") {
                std::fs::rename(&root, &away)?;
                std::fs::create_dir(&root)?;
            }
            Ok(())
        };
        let e = index.scan_with(false, &unmount).unwrap_err();
        assert!(e.contains("Nichts wurde geändert"), "{e}");
        assert_eq!(sorted(index.paths()), ["A/Eins", "B/Zwei"]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_library_suddenly_empty_needs_two_scans_by_hand() {
        let names: Vec<String> = (0..super::MANY_BOOKS).map(|i| format!("A/Buch {i}")).collect();
        let (dir, index) = shelf("empty", &names.iter().map(String::as_str).collect::<Vec<_>>());
        index.scan().unwrap();
        std::fs::remove_dir_all(dir.join("lib/A")).unwrap();
        // automatic scans never take it over, and do not count as the first of the two
        assert!(index.scan().is_err());
        assert!(index.scan().is_err());
        assert!(index.scan_by_hand().is_err());
        assert!(index.scan_by_hand().is_err(), "a double click");
        std::thread::sleep(super::DOUBLE_CLICK);
        assert!(index.scan().is_err());
        assert_eq!(index.paths().len(), super::MANY_BOOKS);
        assert_eq!(index.scan_by_hand(), Ok(0));
        assert!(index.paths().is_empty());
        assert_eq!(index.stats()["error"], serde_json::Value::Null);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
