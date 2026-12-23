//! The running application: configuration, database, accounts, settings, live updates and the shutdown signal.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use serde_json::{Map, Value};
use tokio::sync::{Notify, watch};

use crate::accounts::Accounts;
use crate::audible::Providers;
use crate::config::Config;
use crate::db::Db;
use crate::engine::Engine;
use crate::library::LibraryIndex;
use crate::listening::Listening;
use crate::mediaservers::{Abs, Plex};
use crate::notify::Notifier;
use crate::pipeline::Pipeline;
use crate::requests::Requests;
use crate::settings::Settings;
use crate::stats::Stats;
use crate::text;
use crate::uploads::Uploads;
use crate::usenet::Usenet;
use crate::web::Slots;

pub const MAX_SSE: usize = 32;

pub struct App {
    pub cfg: Config,
    pub db: Db,
    pub library: LibraryIndex,
    /// the first library scan is done: only then is anything processed (duplicates are checked against it)
    pub library_ready: AtomicBool,
    pub library_error: Mutex<String>,
    pub notifier: Notifier,
    pub engine: Arc<Engine>,
    pub pipeline: Pipeline,
    pub providers: Providers,
    pub uploads: Uploads,
    pub abs: Abs,
    pub plex: Plex,
    pub listening: Listening,
    /// the library check (condition score and findings per book)
    pub health: Arc<crate::health::Health>,
    /// Audible's listener ratings of the library's books
    pub ratings: Arc<crate::ratings::Ratings>,
    /// the library tidies itself: unmatched books are looked up, gaps filled where the edition is sure
    pub autofix: Arc<crate::autofix::Autofix>,
    /// chapter names of many library books renamed in the background
    pub renamer: Arc<crate::batch::Batch>,
    /// missing details of many library books added in the background
    pub enricher: Arc<crate::batch::Batch>,
    /// book folders moved to where the preview of the task "folders" said
    pub mover: Arc<crate::batch::Batch>,
    pub plans: crate::folders::Plans,
    pub free: crate::free::Free,
    pub discover: crate::discover::Discover,
    /// the daily database snapshot: when it last worked, why it last failed ("" = fine), when it last ran
    pub db_backup: Mutex<(Option<f64>, String, f64)>,
    /// when `_fertig` and `_ersetzt` were last looked through
    bins_swept: Mutex<f64>,
    pub usenet: Usenet,
    pub requests: Requests,
    pub stats: Stats,
    pub accounts: Accounts,
    pub settings: Settings,
    pub slots: Slots,
    pub refused_hosts: Mutex<HashMap<String, (f64, f64)>>,
    /// proxies in the own network that send X-Forwarded-For but are not trusted: peer -> (last seen, last logged)
    pub untrusted_proxies: Mutex<HashMap<String, (f64, f64)>>,
    pub started: f64,
    /// topic -> version; a change wakes every live connection
    pub versions: Mutex<HashMap<String, u64>>,
    pub changed: Notify,
    pub sse_clients: AtomicUsize,
    pub shutdown: watch::Sender<bool>,
    pub totp: Mutex<Totp>,
    pub setup_code: String,
}

#[derive(Default)]
pub struct Totp {
    pub tickets: HashMap<String, (i64, bool, f64, u32)>, // ticket -> (uid, persistent, expires, tries)
    pub pending: HashMap<i64, String>,
    /// accounts that proved password and current code before replacing an existing second factor
    pub replace_ok: std::collections::HashSet<i64>,
    pub used: HashMap<i64, i64>,
}

impl App {
    pub fn new(cfg: Config, db: Db) -> Self {
        crate::settings::keep_earlier_behaviour(&db, &cfg.env);
        let settings = Settings::new(&cfg.env);
        let (shutdown, _) = watch::channel(false);
        App {
            library: LibraryIndex::new(&cfg.library, db.clone()),
            library_ready: AtomicBool::new(false),
            library_error: Mutex::new(String::new()),
            notifier: Notifier::new(db.clone(), cfg.env.get("TELEGRAM_API").map_or("", String::as_str), {
                let (db, settings) = (db.clone(), Settings::new(&cfg.env));
                Box::new(move || {
                    settings
                        .get(&db)
                        .get("public_url")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string()
                })
            }),
            usenet: Usenet::new(db.clone()),
            engine: Arc::new(Engine::new(cfg.encode_workers, cfg.io_workers)),
            pipeline: Pipeline::new(&cfg.inbox, &cfg.library, &cfg.work_dir),
            providers: Providers::default(),
            uploads: Uploads::new(&cfg.inbox),
            abs: Abs::new(db.clone()),
            plex: Plex::new(db.clone()),
            listening: Listening::default(),
            health: Arc::new(crate::health::Health::new(&db)),
            ratings: Arc::new(crate::ratings::Ratings::new(&db)),
            autofix: Arc::new(crate::autofix::Autofix::new(&db)),
            renamer: Arc::new(crate::batch::Batch::new(crate::batch::Kind::Chapters)),
            enricher: Arc::new(crate::batch::Batch::new(crate::batch::Kind::Enrich)),
            mover: Arc::new(crate::batch::Batch::new(crate::batch::Kind::Folders)),
            plans: crate::folders::Plans::default(),
            free: crate::free::Free::default(),
            discover: crate::discover::Discover::new(true),
            db_backup: Mutex::new((None, String::new(), 0.0)),
            bins_swept: Mutex::new(0.0),
            requests: Requests::new(),
            stats: Stats::default(),
            accounts: Accounts::new(),
            settings,
            db,
            cfg,
            slots: Slots::new(),
            refused_hosts: Mutex::new(HashMap::new()),
            untrusted_proxies: Mutex::new(HashMap::new()),
            started: text::now(),
            versions: Mutex::new(HashMap::new()),
            changed: Notify::new(),
            sse_clients: AtomicUsize::new(0),
            shutdown,
            totp: Mutex::new(Totp::default()),
            setup_code: String::new(),
        }
    }

    pub fn settings(&self) -> Map<String, Value> {
        self.settings.get(&self.db)
    }

    pub fn setting_bool(&self, key: &str) -> bool {
        self.settings().get(key).and_then(Value::as_bool).unwrap_or(false)
    }

    /// Host of the public address from the settings ("" when none): "https://hb.example.de:8443" -> "hb.example.de".
    pub fn public_host(&self) -> String {
        let url = self
            .settings()
            .get("public_url")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let rest = url.split_once("://").map(|x| x.1).unwrap_or("");
        let host = match rest.strip_prefix('[') {
            Some(v6) => v6.split(']').next().unwrap_or(""),
            None => rest.split([':', '/']).next().unwrap_or(""),
        };
        host.to_lowercase()
    }

    pub fn note_refused_host(&self, name: &str) {
        let now = text::now();
        let mut seen = self.refused_hosts.lock().unwrap_or_else(|p| p.into_inner());
        if seen.len() > 50 && !seen.contains_key(name) {
            return;
        }
        let logged = seen.get(name).map_or(0.0, |x| x.1);
        let log_now = now - logged >= 3600.0;
        seen.insert(name.to_string(), (now, if log_now { now } else { logged }));
        drop(seen);
        if log_now {
            text::warn(
                "Anmeldung",
                &text::t(
                    "Aufruf unter „{host}“ abgelehnt (DNS-Rebinding-Schutz). Als öffentliche Adresse eintragen (Einstellungen → Allgemein) oder ALLOWED_HOSTS={host} setzen.",
                    &[("host", name)],
                ),
            );
        }
    }

    pub fn note_untrusted(&self, peer: &str) {
        let now = text::now();
        let mut seen = self.untrusted_proxies.lock().unwrap_or_else(|p| p.into_inner());
        if seen.len() > 50 && !seen.contains_key(peer) {
            return;
        }
        let logged = seen.get(peer).map_or(0.0, |x| x.1);
        let log_now = now - logged >= 3600.0;
        seen.insert(peer.to_string(), (now, if log_now { now } else { logged }));
        drop(seen);
        if log_now {
            text::warn(
                "Anmeldung",
                &text::t(
                    "{peer} schickt X-Forwarded-For, steht aber nicht in TRUSTED_PROXIES – alle Besucher über diesen Proxy erscheinen mit seiner Adresse (Anmelde-Sperre, CrowdSec). TRUSTED_PROXIES={peer} setzen.",
                    &[("peer", peer)],
                ),
            );
        }
    }

    pub fn audit(&self, user: &str, ip: &str, action: &str, detail: &str) {
        let _ = self.db.lock().execute(
            "INSERT INTO audit(time, user, ip, action, detail) VALUES(?,?,?,?,?)",
            rusqlite::params![
                text::now(),
                user,
                ip,
                action,
                detail.chars().take(500).collect::<String>()
            ],
        );
    }

    pub fn publish(&self, topic: &str) {
        *self
            .versions
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .entry(topic.to_string())
            .or_default() += 1;
        self.changed.notify_waiters();
    }

    pub fn version(&self, topic: &str) -> u64 {
        self.versions
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(topic)
            .copied()
            .unwrap_or(0)
    }

    /// The state of a live topic (what the pages show).
    pub fn snapshot(&self, topic: &str) -> Value {
        match topic {
            "audiobooks" => {
                let mut s = self.pipeline.status(self);
                s["queues"] = self.engine.stats();
                s
            }
            "library" => self.library.stats(),
            "progress" => self.pipeline.progress(),
            _ => Value::Null,
        }
    }

    /// `snapshot` off the async threads: a topic that waits for a lock must not stall every other page. None
    /// when it takes longer than `limit` (the caller answers "busy" instead of hanging).
    pub async fn snapshot_off(self: &Arc<Self>, topic: &str, limit: Duration) -> Option<Value> {
        // normally done in a millisecond; four still running means something hangs – no more threads for it
        static RUNNING: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
        {
            let mut r = RUNNING.lock().unwrap_or_else(|p| p.into_inner());
            if r.iter().filter(|x| *x == topic).count() >= 4 {
                return None;
            }
            r.push(topic.to_string());
        }
        let (app, name) = (self.clone(), topic.to_string());
        let task = tokio::task::spawn_blocking(move || {
            let v = app.snapshot(&name);
            let mut r = RUNNING.lock().unwrap_or_else(|p| p.into_inner());
            if let Some(i) = r.iter().position(|x| *x == name) {
                r.remove(i);
            }
            v
        });
        tokio::time::timeout(limit, task).await.ok().and_then(Result::ok)
    }

    /// Every lock that is held right now (pipeline, queues, library index, database, log).
    pub fn busy_locks(&self) -> Vec<String> {
        let mut out = self.pipeline.busy_locks();
        use crate::text::t;
        if self.engine.busy() {
            out.push(t("Warteschlangen", &[]));
        }
        if self.library.busy() {
            out.push(t("Bibliotheksindex", &[]));
        }
        if self.db.busy() {
            out.push(t("Datenbank", &[]));
        }
        if crate::text::log_busy() {
            out.push(t("Protokoll", &[]));
        }
        out
    }

    pub fn topics(&self) -> [&'static str; 3] {
        ["audiobooks", "library", "progress"]
    }

    /// Live updates of the library index reach the browser (called once the app is shared).
    pub fn wire(app: &Arc<App>) {
        let weak = Arc::downgrade(app);
        app.library.on_change(Box::new(move || {
            if let Some(a) = weak.upgrade() {
                a.publish("library");
            }
        }));
        // a book Hörwerk took out of the library: its Audiobookshelf entry goes too (with the next scan)
        let weak = Arc::downgrade(app);
        app.library.on_gone(Box::new(move |rel| {
            if let Some(a) = weak.upgrade() {
                a.abs.forget_later(rel);
                crate::mediaservers::request_scans(&a);
            }
        }));
        // a book Hörwerk only rewrote is not new: Plex is told after its next scan
        let weak = Arc::downgrade(app);
        app.library.on_rewritten(Box::new(move |rel, first_seen| {
            if let Some(a) = weak.upgrade() {
                a.plex.keep_added(rel, first_seen);
            }
        }));
        // … and its files keep their dates: with Plex only once it has read the new files (it skips a folder whose
        // date did not change)
        let weak = Arc::downgrade(app);
        app.library
            .on_defer_times(Box::new(move || weak.upgrade().is_some_and(|a| a.plex.configured())));
        // dates still held from before a restart
        if app.library.holds_times() {
            crate::mediaservers::request_scans(app);
        }
        let weak = Arc::downgrade(app);
        app.engine.on_change(Box::new(move || {
            if let Some(a) = weak.upgrade() {
                a.publish("audiobooks");
            }
        }));
    }

    /// Once a day a consistent snapshot (backups/hoerwerk-<weekday>.db, the last seven days) and the WAL moved
    /// into the main file; after a failure again in an hour. Blocking.
    pub fn maintain_db(&self, now: f64) -> Option<std::path::PathBuf> {
        let mut state = self.db_backup.lock().unwrap_or_else(|p| p.into_inner());
        let wait = if state.1.is_empty() { 23.0 * 3600.0 } else { 3600.0 };
        if now - state.2 < wait {
            return None;
        }
        state.2 = now;
        let day = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"][text::local(now).tm_wday.clamp(0, 6) as usize];
        let dir = self.cfg.config_dir.join("backups");
        let target = dir.join(format!("hoerwerk-{day}.db"));
        let done = std::fs::create_dir_all(&dir)
            .map_err(|e| e.to_string())
            .and_then(|_| {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).map_err(|e| e.to_string())
            })
            .and_then(|_| self.db.backup(&target));
        match done {
            Ok(()) => {
                self.db.checkpoint();
                *state = (Some(now), String::new(), now);
                Some(target)
            }
            Err(e) => {
                text::warn(
                    "Datenbank",
                    &text::t(
                        "Datenbank-Sicherung fehlgeschlagen, neuer Versuch in einer Stunde: {error}",
                        &[("error", &e)],
                    ),
                );
                state.1 = e;
                None
            }
        }
    }

    /// Settings the workers read without the database: after the start and after every change.
    pub fn apply_settings(&self) {
        let use_nas = self.settings().get("bin_nas").and_then(Value::as_bool).unwrap_or(true);
        self.pipeline
            .nas_bin
            .store(use_nas, std::sync::atomic::Ordering::SeqCst);
    }

    /// How many days `_fertig` and `_ersetzt` keep what lands there (0: for ever).
    pub fn bin_days(&self) -> i64 {
        self.settings()
            .get("bin_days")
            .and_then(Value::as_i64)
            .unwrap_or(0)
            .clamp(0, 3650)
    }

    /// Once a day: what has been in `_fertig` or `_ersetzt` longer than the set days is deleted. Blocking.
    pub fn sweep_bins(&self, now: f64) -> Option<crate::trash::Swept> {
        {
            let mut last = self.bins_swept.lock().unwrap_or_else(|p| p.into_inner());
            if now - *last < 23.0 * 3600.0 {
                return None;
            }
            *last = now;
        }
        let days = self.bin_days();
        let mut out = crate::trash::Swept::default();
        for bin in [self.pipeline.done_bin(), self.pipeline.replaced_bin()] {
            let swept = crate::trash::sweep(&bin, days, now);
            out.removed += swept.removed;
            out.freed += swept.freed;
        }
        if out.removed > 0 {
            text::info(
                "Papierkorb",
                &text::t(
                    "{n} alte Einträge aus _fertig und _ersetzt gelöscht ({size} frei)",
                    &[("n", &out.removed.to_string()), ("size", &text::human_size(out.freed))],
                ),
            );
        }
        Some(out)
    }

    /// The newest pipeline job of a request that belongs to its current download: made after it was sent
    /// (`since`, 0 without one) – an old failed or cancelled job stays in the list and must not stop the next try.
    pub fn job_for_request(&self, rid: i64, since: f64) -> Option<Value> {
        // (looked up before the job is turned into its answer: the list is asked every few seconds, for every
        // request that is being imported)
        self.pipeline
            .all()
            .iter()
            .rev()
            .find(|j| {
                let j = j.lock();
                j.hints["request_id"].as_i64() == Some(rid) && j.created >= since
            })
            .map(|j| j.lock().to_dict(true))
    }

    pub fn stopping(&self) -> bool {
        *self.shutdown.borrow()
    }

    pub fn sse_open(&self) -> bool {
        let n = self.sse_clients.fetch_add(1, Ordering::SeqCst);
        if n < MAX_SSE {
            crate::text::debug("web", &format!("Live-Verbindung geöffnet ({} offen)", n + 1));
            return true;
        }
        self.sse_clients.fetch_sub(1, Ordering::SeqCst);
        crate::text::warn("web", &format!("Live-Verbindung abgelehnt: schon {n} offen"));
        false
    }
}

/// Entdecken's view of the app: the shop, the feeds, the library, what is on its way.
impl crate::discover::Env for App {
    fn db(&self) -> &Db {
        &self.db
    }
    fn discover(&self) -> &crate::discover::Discover {
        &self.discover
    }
    fn settings(&self) -> Map<String, Value> {
        self.settings.get(&self.db)
    }
    fn similar(&self, asin: &str, region: &str, limit: usize) -> Result<Vec<Value>, crate::audible::AudibleError> {
        self.providers.client.similar(asin, region, limit)
    }
    fn genre_products(
        &self,
        region: &str,
        genre: &str,
        sort: &str,
        limit: usize,
        page: usize,
    ) -> Result<Vec<Value>, crate::audible::AudibleError> {
        self.providers.client.genre_products(region, genre, sort, limit, page)
    }
    fn genres(&self, region: &str) -> Result<Vec<Value>, crate::audible::AudibleError> {
        self.providers.client.genres(region)
    }
    fn search(
        &self,
        region: &str,
        title: &str,
        author: &str,
        limit: usize,
    ) -> Result<Vec<Value>, crate::audible::AudibleError> {
        self.providers.client.search(region, "", title, author, limit, true)
    }
    fn fetch(&self, url: &str) -> Result<Vec<u8>, String> {
        crate::discover::fetch_feed(url)
    }
    /// Books on their way: grabbed in the last 30 days or being processed.
    fn pending(&self) -> std::collections::HashSet<String> {
        let mut out = std::collections::HashSet::new();
        for slot in self.pipeline.all() {
            let j = slot.lock();
            if matches!(j.status.as_str(), "failed" | "cancelled") {
                continue;
            }
            let m = j
                .matched
                .as_ref()
                .and_then(|m| m["asin"].as_str())
                .filter(|a| !a.is_empty());
            if let Some(a) = m.or_else(|| j.hints["asin"].as_str()) {
                out.insert(a.to_string());
            }
        }
        let c = self.db.lock();
        if let Ok(mut st) = c.prepare("SELECT data FROM grabs WHERE time > ?") {
            let rows = st.query_map([crate::text::now() - 30.0 * 86400.0], |r| r.get::<_, String>(0));
            for d in rows.into_iter().flatten().flatten() {
                if let Some(a) = serde_json::from_str::<Value>(&d)
                    .ok()
                    .and_then(|v| v["asin"].as_str().map(str::to_string))
                {
                    out.insert(a);
                }
            }
        }
        out.retain(|a| !a.is_empty());
        out
    }
    fn owned(&self, book: &Value) -> bool {
        self.library.owns(book)
    }
    fn active_users(&self) -> Vec<i64> {
        let since = crate::text::now() - 30.0 * 86400.0;
        self.accounts
            .list(&self.db)
            .iter()
            .filter(|u| u["disabled"] != true && u["last_seen"].as_f64().is_some_and(|t| t > since))
            .filter_map(|u| u["id"].as_i64())
            .collect()
    }
    fn library_seeds(&self) -> Vec<Value> {
        let mut all: Vec<Value> = self
            .library
            .entries()
            .into_iter()
            .filter(|e| !e["asin"].as_str().unwrap_or("").is_empty())
            .collect();
        all.sort_by(|a, b| {
            let m = |e: &Value| e["mtime"].as_f64().unwrap_or(0.0);
            m(b).partial_cmp(&m(a)).unwrap_or(std::cmp::Ordering::Equal)
        });
        all.truncate(30);
        all
    }
    fn seeds(&self, uid: i64) -> Vec<Value> {
        self.listening.seeds(self, uid, 25)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn daily_snapshot() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("hw-app-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let env: std::collections::BTreeMap<String, String> = [
            ("CONFIG_DIR", dir.join("config")),
            ("LIBRARY_DIR", dir.join("lib")),
            ("INBOX_DIR", dir.join("in")),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v.display().to_string()))
        .collect();
        let cfg = Config::from_map(env).unwrap();
        let db = Db::open(&cfg.config_dir.join("hoerwerk.db")).unwrap();
        let app = App::new(cfg, db);
        let t0 = 1_800_000_000.0;
        let target = app.maintain_db(t0).expect("snapshot");
        assert_eq!(std::fs::metadata(&target).unwrap().permissions().mode() & 0o777, 0o600);
        let copy = rusqlite::Connection::open(&target).unwrap();
        let v: i64 = copy.query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap();
        assert_eq!(v, 8);
        assert!(app.maintain_db(t0 + 3600.0).is_none()); // once a day
        assert!(app.maintain_db(t0 + 23.0 * 3600.0).is_some());
        // the watchdog sees a lock that is held – and nothing when all are free
        assert!(app.busy_locks().is_empty());
        {
            let _held = app.db.lock();
            assert_eq!(app.busy_locks(), ["Datenbank"]);
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
