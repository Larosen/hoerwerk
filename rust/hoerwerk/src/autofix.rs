//! The library tidies itself: books without an Audible link are looked up in the background, and where the edition
//! is beyond doubt its ASIN and the missing details (year, narrators, publisher, series, description, cover) are
//! written into the M4B – the same as "Daten ergänzen", only without anybody asking. What could not be settled stays
//! on the tidy-up tiles: that is the short list a person has to look at. A book that was looked at without success is
//! looked at again only when its files changed or after two weeks (new releases appear) – and each further look
//! without success waits twice as long, up to three months, so a big library of niche titles does not ask the
//! shops the same questions again and again.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};

use crate::app::App;
use crate::db::Db;
use crate::enrich::{self, Outcome};
use crate::text::{self, t};

const KEY: &str = "library_autofix";
const RETRY: f64 = 14.0 * 86400.0;
/// the longest wait between two looks at a book that was never settled
const RETRY_MAX: f64 = 90.0 * 86400.0;
const PAUSE: Duration = Duration::from_millis(1500);
/// Audible and the other sources not answering: this many failures in a row end the run.
const MAX_FAILS: usize = 5;
/// Links corrected (looked up online) per round.
const LINKS_PER_ROUND: usize = 10;
/// Rewriting the tags of a big M4B can mean copying the whole file: so many books per round, then a rest.
const BATCH: usize = 40;
const REST: Duration = Duration::from_secs(180);

/// The tool looked at a book and found nothing it is sure about: what is open stays open, but it is no finding to
/// tidy up (and not looked at again for two weeks).
fn leave_alone(app: &App, rel: &str, had_asin: bool) {
    let mut codes = vec!["no_year", "no_narrator"];
    if !had_asin {
        codes.push("no_asin");
    }
    app.health.settle(&app.db, rel, &codes, "auto");
}

#[derive(Clone, Copy)]
struct Tried {
    mtime: f64,
    at: f64,
    /// looks in a row without a sure result
    misses: u32,
}

impl Tried {
    /// Looked at lately enough (and the files are the same): not looked at again yet.
    fn fresh(&self, mtime: f64, now: f64) -> bool {
        (self.mtime - mtime).abs() < 0.001 && now - self.at < retry_after(self.misses)
    }
}

/// Two weeks after the first look without success, then twice as long after each further one, at most `RETRY_MAX`.
fn retry_after(misses: u32) -> f64 {
    (RETRY * f64::from(1u32 << misses.saturating_sub(1).min(4))).min(RETRY_MAX)
}

pub struct Autofix {
    tried: Mutex<HashMap<String, Tried>>,
    running: AtomicBool,
    stop: AtomicBool,
    /// (looked at, to look at, settled)
    progress: Mutex<(usize, usize, usize)>,
}

impl Autofix {
    pub fn new(db: &Db) -> Self {
        let mut tried = HashMap::new();
        if let Some(d) = db.get(KEY).as_ref().and_then(Value::as_object) {
            for (path, v) in d {
                tried.insert(
                    path.clone(),
                    Tried {
                        mtime: v["m"].as_f64().unwrap_or(0.0),
                        at: v["t"].as_f64().unwrap_or(0.0),
                        misses: v["n"].as_u64().unwrap_or(0) as u32,
                    },
                );
            }
        }
        Autofix {
            tried: Mutex::new(tried),
            running: AtomicBool::new(false),
            stop: AtomicBool::new(false),
            progress: Mutex::new((0, 0, 0)),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, Tried>> {
        self.tried.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub fn status(&self) -> Value {
        let (done, total, settled) = *self.progress.lock().unwrap_or_else(|p| p.into_inner());
        json!({"running": self.running.load(Ordering::SeqCst), "done": done, "total": total, "settled": settled})
    }

    pub fn stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
    }

    /// A book folder moved: what was tried for it counts for its new place.
    pub fn relocate(&self, db: &Db, old: &str, new: &str) {
        let tried = self.lock().remove(old);
        if let Some(t) = tried {
            self.lock().insert(new.to_string(), t);
            self.save(db);
        }
    }

    fn save(&self, db: &Db) {
        let map: serde_json::Map<String, Value> = self
            .lock()
            .iter()
            .map(|(p, i)| (p.clone(), json!({"m": i.mtime, "t": i.at, "n": i.misses})))
            .collect();
        let _ = db.put(KEY, &Value::Object(map));
    }

    /// Look at the books that need it, in the background, slowly. False: switched off, or already running.
    pub fn start(self: &Arc<Self>, app: &Arc<App>) -> bool {
        let on = app
            .settings()
            .get("library_autofix")
            .and_then(Value::as_bool)
            .unwrap_or(true);
        if !on || self.running.swap(true, Ordering::SeqCst) {
            return false;
        }
        self.stop.store(false, Ordering::SeqCst);
        let (me, app) = (self.clone(), app.clone());
        std::thread::Builder::new()
            .name("library-autofix".into())
            .spawn(move || {
                // round after round until nothing is left to look at (a rest in between, new books go first)
                while me.run(&app) {
                    std::thread::sleep(REST);
                    if me.stop.load(Ordering::SeqCst) || *app.shutdown.borrow() {
                        break;
                    }
                }
                me.running.store(false, Ordering::SeqCst);
            })
            .map(|_| true)
            .unwrap_or_else(|_| {
                self.running.store(false, Ordering::SeqCst);
                false
            })
    }

    /// Books linked to an Audible edition whose length contradicts the file (probably another work): where another
    /// edition is beyond doubt (title fits, length agrees) the link is corrected and the change is written to the
    /// log and the admin trail, so an admin can look at it. Anything less sure is left alone. A few per round.
    fn correct_links(&self, app: &Arc<App>) {
        let now = text::now();
        let todo: Vec<String> = app
            .health
            .mismatched(&app.ratings.runtimes())
            .into_iter()
            .filter(|rel| {
                let key = format!("~{rel}");
                let mtime = app.library.entry(rel).and_then(|e| e["mtime"].as_f64()).unwrap_or(0.0);
                !self.lock().get(&key).is_some_and(|t| t.fresh(mtime, now))
            })
            .take(LINKS_PER_ROUND)
            .collect();
        for rel in todo {
            if self.stop.load(Ordering::SeqCst) || *app.shutdown.borrow() {
                break;
            }
            while app.pipeline.busy() && !self.stop.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_secs(5));
            }
            match enrich::retarget(app, &rel) {
                Ok(found) => {
                    if let Some(r) = &found {
                        let msg = t(
                            "Zuordnung korrigiert: {book} war mit {old} verknüpft, die Datei ist aber „{title}“ ({new}) – die Länge passt",
                            &[("book", &rel), ("old", &r.old), ("title", &r.title), ("new", &r.new)],
                        );
                        text::info("Bibliothek", &msg);
                        app.audit("Hörwerk", "", "library_relinked", &msg);
                    }
                    let mtime = app.library.entry(&rel).and_then(|e| e["mtime"].as_f64()).unwrap_or(0.0);
                    let key = format!("~{rel}");
                    let misses = if found.is_some() {
                        0
                    } else {
                        self.lock().get(&key).map_or(0, |t| t.misses) + 1
                    };
                    self.lock().insert(
                        key,
                        Tried {
                            mtime,
                            at: text::now(),
                            misses,
                        },
                    );
                }
                Err(_) => break, // no answer from the net: later
            }
            std::thread::sleep(PAUSE);
        }
        self.save(&app.db);
    }

    /// One round of at most `BATCH` books. True when more are waiting.
    fn run(&self, app: &Arc<App>) -> bool {
        self.correct_links(app);
        let now = text::now();
        let mut todo: Vec<(String, f64)> = app
            .health
            .needing_help()
            .into_iter()
            .filter_map(|rel| {
                let mtime = app.library.entry(&rel)?["mtime"].as_f64().unwrap_or(0.0);
                let fresh = self.lock().get(&rel).is_some_and(|t| t.fresh(mtime, now));
                if fresh {
                    // looked at lately and still open: there was nothing sure to do – it does not nag as a finding
                    let had_asin = app
                        .library
                        .entry(&rel)
                        .is_some_and(|e| e["asin"].as_str().is_some_and(|a| !a.is_empty()));
                    leave_alone(app, &rel, had_asin);
                }
                (!fresh).then_some((rel, mtime))
            })
            .collect();
        let more = todo.len() > BATCH;
        todo.truncate(BATCH);
        *self.progress.lock().unwrap_or_else(|p| p.into_inner()) = (0, todo.len(), 0);
        if todo.is_empty() {
            return false;
        }
        let (mut settled, mut changed, mut fails) = (0usize, 0usize, 0usize);
        let mut aborted = false;
        for (n, (rel, mtime)) in todo.iter().enumerate() {
            if self.stop.load(Ordering::SeqCst) || *app.shutdown.borrow() {
                break;
            }
            while app.pipeline.busy() && !self.stop.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_secs(5));
            }
            let had_asin = app
                .library
                .entry(rel)
                .is_some_and(|e| e["asin"].as_str().is_some_and(|a| !a.is_empty()));
            let outcome = enrich::auto(app, rel);
            match outcome {
                Ok(o) => {
                    fails = 0;
                    let missed = matches!(o, Outcome::Unsure | Outcome::Skipped);
                    if o.nothing_more() {
                        // the edition has nothing more to give: year and narrator that are missing stay missing
                        app.health.settle(&app.db, rel, &["no_year", "no_narrator"], "auto");
                    }
                    let mut now_mtime = *mtime;
                    match o {
                        Outcome::Added {
                            n: added,
                            source,
                            asin,
                            title,
                        } => {
                            changed += 1;
                            settled += 1;
                            now_mtime = app
                                .library
                                .entry(rel)
                                .and_then(|e| e["mtime"].as_f64())
                                .unwrap_or(*mtime);
                            // an edition outside Audible (a CD): there is no ASIN to wait for
                            if !asin && !had_asin {
                                app.health.mark_other(app, rel);
                            }
                            text::info(
                                "Bibliothek",
                                &t(
                                    "Automatisch ergänzt: {book} – {n} Angaben (Fassung: {title}, {source})",
                                    &[
                                        ("book", rel),
                                        ("n", &added.to_string()),
                                        ("title", &title),
                                        ("source", &source),
                                    ],
                                ),
                            );
                        }
                        Outcome::Complete { source } => {
                            settled += 1;
                            if !had_asin && !matches!(source.as_str(), "audible" | "audnexus") {
                                app.health.mark_other(app, rel);
                            }
                        }
                        // nothing sure enough (a niche work, a recording of one's own, an edition the shop does not
                        // know) or not one M4B: the book is left alone and does not nag as a finding – looked at
                        // again after two weeks (then less and less often), or when the admin asks for it
                        Outcome::Unsure | Outcome::Skipped => leave_alone(app, rel, had_asin),
                    }
                    let misses = if missed {
                        self.lock().get(rel).map_or(0, |t| t.misses) + 1
                    } else {
                        0
                    };
                    self.lock().insert(
                        rel.clone(),
                        Tried {
                            mtime: now_mtime,
                            at: text::now(),
                            misses,
                        },
                    );
                }
                Err(_) => {
                    fails += 1;
                    if fails >= MAX_FAILS {
                        aborted = true;
                        text::warn(
                            "Bibliothek",
                            &t(
                                "Automatisch zuordnen: keine Antwort aus dem Netz – abgebrochen, später erneut versuchen",
                                &[],
                            ),
                        );
                        break;
                    }
                }
            }
            *self.progress.lock().unwrap_or_else(|p| p.into_inner()) = (n + 1, todo.len(), settled);
            if (n + 1) % 20 == 0 {
                self.save(&app.db);
            }
            std::thread::sleep(PAUSE);
        }
        self.save(&app.db);
        if changed > 0 {
            crate::mediaservers::request_scans(app); // once, not per book
        }
        let (done, total, settled) = *self.progress.lock().unwrap_or_else(|p| p.into_inner());
        text::info(
            "Bibliothek",
            &t(
                "Automatisch zuordnen: {done} von {total} Büchern angesehen, {settled} zugeordnet oder ergänzt",
                &[
                    ("done", &done.to_string()),
                    ("total", &total.to_string()),
                    ("settled", &settled.to_string()),
                ],
            ),
        );
        // another round only when this one got somewhere (a book that could not be settled is not asked again soon)
        more && !aborted && !self.stop.load(Ordering::SeqCst)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_book_that_is_never_settled_is_looked_at_less_and_less_often() {
        let days = |m: u32| retry_after(m) / 86400.0;
        assert_eq!(
            [days(0), days(1), days(2), days(3), days(4), days(9)],
            [14.0, 14.0, 28.0, 56.0, 90.0, 90.0]
        );
        let t = Tried {
            mtime: 5.0,
            at: 0.0,
            misses: 3,
        };
        assert!(t.fresh(5.0, 50.0 * 86400.0));
        assert!(!t.fresh(5.0, 57.0 * 86400.0));
        // changed files: looked at again at once
        assert!(!t.fresh(6.0, 86400.0));
    }
}
