//! Work on many library books, done by the server one book after the other: renaming chapters and adding missing
//! details both rewrite an M4B, which can take a minute, and a few hundred of them must not depend on a phone keeping
//! its page open. The tidy-up tiles show how far it is, and each book leaves its tile as soon as it is done. The media
//! servers are asked to read the library once, at the end.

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
        }
    }

    fn key(&self) -> &'static str {
        match self.kind {
            Kind::Chapters => "library_batch_chapters",
            Kind::Enrich => "library_batch_enrich",
        }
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
        json!({"running": self.running.load(Ordering::SeqCst), "done": done, "total": total, "changed": changed,
               "failed": failed})
    }

    /// One book: how many names or details changed.
    fn one(&self, app: &Arc<App>, it: &Item) -> Result<usize, String> {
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
            };
            text::info("Bibliothek", &msg);
            if changed > 0 {
                // the media servers read the changed books once, at the end
                crate::mediaservers::request_scans(app);
            }
        }
    }
}
