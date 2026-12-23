//! Work on many library books, done by the server one book after the other: renaming chapters and adding missing
//! details both rewrite an M4B, which can take a minute, and a few hundred of them must not depend on a phone keeping
//! its page open. The tidy-up tiles show how far it is, and each book leaves its tile as soon as it is done. The media
//! servers are asked to read the library once, at the end.
//!
//! Moving folders (the task "folders") runs the same way: the books were confirmed by a person, so what is left of
//! them is kept over a restart, and each is checked again before it moves.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};

use crate::app::App;
use crate::text::{self, t};

#[derive(Clone, Copy)]
pub enum Kind {
    /// chapter names by the rules for new books
    Chapters,
    /// missing details from the sure edition, or from the one the admin picked
    Enrich,
    /// book folders to the place the preview named (`Item::pick`)
    Folders,
}

/// Who confirmed the moves, for the audit log.
#[derive(Clone, Default)]
pub struct By {
    pub user: String,
    pub ip: String,
}

/// What a run of moves has to tell, and the plan it goes by (made once, when it begins).
#[derive(Default)]
struct Moves {
    moved: Vec<Value>,
    failed: Vec<Value>,
    plan: Option<Arc<Vec<crate::folders::Move>>>,
}

/// One book to work on; `pick` is the edition the admin took over (enrich only, "" = the sure one).
#[derive(Clone, PartialEq)]
pub struct Item {
    pub path: String,
    pub pick: String,
    /// how often work on it was begun (a restart in between begins it again)
    pub tries: u64,
}

/// A book whose work was cut off by a restart this often is left out: it may be what ends the server.
const MAX_TRIES: u64 = 3;
const BY_KEY: &str = "library_batch_folders_by";

pub struct Batch {
    kind: Kind,
    queue: Mutex<VecDeque<Item>>,
    /// the book being worked on (it is part of what is left until it is done)
    current: Mutex<Option<Item>>,
    /// one writer at a time: what is stored is never older than what was stored before
    saving: Mutex<()>,
    running: AtomicBool,
    stop: AtomicBool,
    /// (books done, books in this run, names or details changed, books that failed)
    progress: Mutex<(usize, usize, usize, usize)>,
    /// folders only; kept until the next run
    moves: Mutex<Moves>,
    by: Mutex<By>,
    /// one confirmation at a time: two can't both find nothing running
    starting: Mutex<()>,
}

impl Batch {
    pub fn new(kind: Kind) -> Self {
        Batch {
            kind,
            queue: Mutex::default(),
            current: Mutex::default(),
            saving: Mutex::default(),
            running: AtomicBool::new(false),
            stop: AtomicBool::new(false),
            progress: Mutex::default(),
            moves: Mutex::default(),
            by: Mutex::default(),
            starting: Mutex::default(),
        }
    }

    fn key(&self) -> &'static str {
        match self.kind {
            Kind::Chapters => "library_batch_chapters",
            Kind::Enrich => "library_batch_enrich",
            Kind::Folders => "library_batch_folders",
        }
    }

    pub fn running(&self) -> bool {
        self.running.load(Ordering::SeqCst)
    }

    /// Names or details changed, folders moved.
    pub fn changed(&self) -> usize {
        self.progress.lock().unwrap_or_else(|p| p.into_inner()).2
    }

    /// The moves a person confirmed, unless a run is under way: there is never more than one.
    pub fn start(self: &Arc<Self>, app: &Arc<App>, items: Vec<Item>, by: By) -> bool {
        let _one = self.starting.lock().unwrap_or_else(|p| p.into_inner());
        if self.running() {
            return false;
        }
        let _ = app.db.put(BY_KEY, &json!([by.user, by.ip]));
        *self.by.lock().unwrap_or_else(|p| p.into_inner()) = by;
        self.add(app, items);
        true
    }

    /// Keeps what is left in the database: a restart (an update) in the middle loses nothing.
    fn save(&self, app: &App) {
        let _one = self.saving.lock().unwrap_or_else(|p| p.into_inner());
        let left: Vec<Value> = {
            let q = self.queue.lock().unwrap_or_else(|p| p.into_inner());
            let current = self.current.lock().unwrap_or_else(|p| p.into_inner());
            current
                .iter()
                .chain(q.iter())
                .map(|i| json!([i.path, i.pick, i.tries]))
                .collect()
        };
        let _ = app.db.put(self.key(), &json!(left));
    }

    /// After a start: goes on with what the last run did not get to.
    pub fn resume(self: &Arc<Self>, app: &Arc<App>) {
        let stored = app.db.get(self.key()).unwrap_or(Value::Null);
        let items: Vec<Item> = stored
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|v| {
                Some(Item {
                    path: v[0].as_str()?.to_string(),
                    pick: v[1].as_str().unwrap_or("").to_string(),
                    tries: v[2].as_u64().unwrap_or(0),
                })
            })
            .filter(|i| i.tries < MAX_TRIES)
            .collect();
        if items.is_empty() {
            return;
        }
        text::info(
            "Bibliothek",
            &t(
                "Nach dem Neustart geht es weiter: {n} Hörbücher stehen noch aus",
                &[("n", &items.len().to_string())],
            ),
        );
        if matches!(self.kind, Kind::Folders) {
            let by = app.db.get(BY_KEY).unwrap_or(Value::Null);
            let text = |i: usize| by[i].as_str().unwrap_or("").to_string();
            *self.by.lock().unwrap_or_else(|p| p.into_inner()) = By {
                user: text(0),
                ip: text(1),
            };
        }
        self.add(app, items);
    }

    /// Adds books to the queue (each once) and starts working through it. Returns how many were added.
    pub fn add(self: &Arc<Self>, app: &Arc<App>, items: Vec<Item>) -> usize {
        let added = {
            let mut q = self.queue.lock().unwrap_or_else(|p| p.into_inner());
            let mut added = 0;
            for it in items {
                if !q.iter().any(|x| x.path == it.path) {
                    q.push_back(it);
                    added += 1;
                }
            }
            added
        };
        {
            let mut pr = self.progress.lock().unwrap_or_else(|p| p.into_inner());
            if !self.running.load(Ordering::SeqCst) {
                *pr = (0, 0, 0, 0);
                *self.moves.lock().unwrap_or_else(|p| p.into_inner()) = Moves::default();
            }
            pr.1 += added;
        }
        if added > 0 {
            self.save(app);
            // asked again after "Anhalten": this is a new run
            self.stop.store(false, Ordering::SeqCst);
            if !self.running.swap(true, Ordering::SeqCst) {
                let (me, a) = (self.clone(), app.clone());
                let spawned = std::thread::Builder::new().name("library-batch".into()).spawn(move || {
                    loop {
                        me.work(&a);
                        me.running.store(false, Ordering::SeqCst);
                        if matches!(me.kind, Kind::Folders) {
                            a.publish("library"); // once, for the whole run
                        }
                        // books added while it was finishing: go on with them (unless another run took them)
                        let more = !me.stop.load(Ordering::SeqCst)
                            && !me.queue.lock().unwrap_or_else(|p| p.into_inner()).is_empty();
                        if !more || me.running.swap(true, Ordering::SeqCst) {
                            break;
                        }
                    }
                });
                if spawned.is_err() {
                    self.running.store(false, Ordering::SeqCst);
                }
            }
        }
        added
    }

    /// Stops after the book being worked on; the rest of the queue is dropped.
    pub fn stop(&self, app: &App) {
        self.stop.store(true, Ordering::SeqCst);
        self.queue.lock().unwrap_or_else(|p| p.into_inner()).clear();
        self.save(app);
    }

    pub fn status(&self) -> Value {
        let (done, total, changed, failed) = *self.progress.lock().unwrap_or_else(|p| p.into_inner());
        let mut status = json!({"running": self.running(), "done": done, "total": total, "failed": failed});
        if matches!(self.kind, Kind::Folders) {
            status["moved"] = json!(changed);
            status["errors"] = json!(self.moves.lock().unwrap_or_else(|p| p.into_inner()).failed);
        } else {
            status["changed"] = json!(changed);
        }
        status
    }

    /// The books moved (`{path, target}`) and not moved (`{path, error}`) in this run.
    pub fn report(&self) -> (Vec<Value>, Vec<Value>) {
        let m = self.moves.lock().unwrap_or_else(|p| p.into_inner());
        (m.moved.clone(), m.failed.clone())
    }

    fn move_one(&self, app: &Arc<App>, it: &Item) -> Result<usize, String> {
        let by = self.by.lock().unwrap_or_else(|p| p.into_inner()).clone();
        let known = self.moves.lock().unwrap_or_else(|p| p.into_inner()).plan.clone();
        let plan = known.unwrap_or_else(|| {
            let plan = app.plans.fresh(app);
            self.moves.lock().unwrap_or_else(|p| p.into_inner()).plan = Some(plan.clone());
            plan
        });
        let done = crate::library::quietly(|| crate::folders::move_one(app, &plan, &it.path, &it.pick, it.tries > 1));
        let mut m = self.moves.lock().unwrap_or_else(|p| p.into_inner());
        match done {
            Ok(()) => {
                app.audit(
                    &by.user,
                    &by.ip,
                    "library_moved",
                    &format!("{} -> {}", it.path, it.pick),
                );
                m.moved.push(json!({"path": it.path, "target": it.pick}));
                Ok(1)
            }
            Err(e) => {
                m.failed.push(json!({"path": it.path, "error": e}));
                Err(e)
            }
        }
    }

    /// One book: how many names or details changed.
    fn one(&self, app: &Arc<App>, it: &Item) -> Result<usize, String> {
        if matches!(self.kind, Kind::Folders) {
            return self.move_one(app, it);
        }
        let folder = app.library.root.join(&it.path);
        if !folder.is_dir() {
            return Err(t("Hörbuch nicht gefunden", &[]));
        }
        match self.kind {
            Kind::Chapters => crate::renamer::rename(app, &it.path, &folder, false)
                .map(|r| r.map_or(0, |r| r.changed))
                .map_err(|e| e.to_string()),
            Kind::Enrich if it.pick.is_empty() => crate::enrich::apply(app, &it.path, false),
            Kind::Enrich => crate::enrich::apply_pick(app, &it.path, &it.pick, false),
            Kind::Folders => unreachable!("handled above"),
        }
    }

    fn work(&self, app: &Arc<App>) {
        loop {
            // the server is ending: what is left stays stored for the next start
            if *app.shutdown.borrow() {
                return;
            }
            let it = {
                let mut q = self.queue.lock().unwrap_or_else(|p| p.into_inner());
                let Some(mut it) = q.pop_front().filter(|_| !self.stop.load(Ordering::SeqCst)) else {
                    break;
                };
                it.tries += 1;
                *self.current.lock().unwrap_or_else(|p| p.into_inner()) = Some(it.clone());
                it
            };
            self.save(app);
            let outcome = self.one(app, &it);
            if outcome.is_err() && *app.shutdown.borrow() {
                return; // cut off by the end of the server, not by the book
            }
            *self.current.lock().unwrap_or_else(|p| p.into_inner()) = None;
            self.save(app);
            let mut pr = self.progress.lock().unwrap_or_else(|p| p.into_inner());
            pr.0 += 1;
            match outcome {
                Ok(n) => pr.2 += n,
                Err(e) => {
                    pr.3 += 1;
                    let msg = match self.kind {
                        Kind::Chapters => t(
                            "Kapitel von {path} nicht umbenannt: {error}",
                            &[("path", &it.path), ("error", &e)],
                        ),
                        Kind::Enrich => t("{path} nicht ergänzt: {error}", &[("path", &it.path), ("error", &e)]),
                        Kind::Folders => t("{path} nicht verschoben: {error}", &[("path", &it.path), ("error", &e)]),
                    };
                    text::warn("Bibliothek", &msg);
                }
            }
        }
        let (done, _, changed, _) = *self.progress.lock().unwrap_or_else(|p| p.into_inner());
        if done > 0 {
            let (n, books) = (changed.to_string(), done.to_string());
            let msg = match self.kind {
                Kind::Chapters => t(
                    "Kapitel umbenannt: {n} Namen in {books} Hörbüchern",
                    &[("n", &n), ("books", &books)],
                ),
                Kind::Enrich => t(
                    "Ergänzt: {n} Angaben in {books} Hörbüchern",
                    &[("n", &n), ("books", &books)],
                ),
                Kind::Folders => t(
                    "Ordner verschoben: {n} von {books} Hörbüchern",
                    &[("n", &n), ("books", &books)],
                ),
            };
            text::info("Bibliothek", &msg);
            if changed > 0 {
                // the media servers read the changed books once, at the end
                crate::mediaservers::request_scans(app);
            }
        }
    }
}
