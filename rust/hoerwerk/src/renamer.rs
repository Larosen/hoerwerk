//! Chapter names of many library books renamed on the server, one book after the other: rewriting an M4B can take a
//! minute, and a few hundred of them must not depend on a phone keeping its page open. The tidy-up tiles show how
//! far it is, and each book leaves the "Kapitel" tile as soon as it is done.

use std::collections::VecDeque;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};

use crate::app::App;
use crate::pipeline::PipeError;
use crate::text::{self, t};

/// What renaming one book did: names changed in the M4B (or only in metadata.json), the first and the last new name,
/// and whether metadata.json was rewritten.
pub struct Renamed {
    pub changed: usize,
    pub first: String,
    pub last: String,
    pub metadata_json: bool,
}

/// Renames the chapters of the library book in `folder` (one M4B) by the rules for new books and keeps the dates of
/// its files. `None`: nothing to rename. With `scan` the media servers are asked to read the book again. Blocking.
pub fn rename(app: &Arc<App>, rel: &str, folder: &Path, scan: bool) -> Result<Option<Renamed>, PipeError> {
    let audio = crate::media::collect_audio(folder);
    let [file] = audio.as_slice() else {
        return Err(PipeError::Refused(t(
            "Kapitel aufräumen geht nur bei einer einzelnen M4B",
            &[],
        )));
    };
    let file = folder.join(file);
    let book = app.library.entry(rel).unwrap_or_else(|| json!({}));
    let name = folder
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    // the book keeps the dates its files had: new names are no reason for it to look newly added
    let before = app.library.times_before(rel);
    let done = match app.pipeline.tidy_file(app, &file, &book, &name)? {
        Some((changed, first, last)) => {
            // Audiobookshelf reads the chapters from metadata.json first: it gets the same names
            let chapters = crate::encoder::file_chapters(&file);
            let metadata_json = crate::tagger::rename_abs_chapters(folder, &chapters).unwrap_or(false);
            Renamed {
                changed,
                first,
                last,
                metadata_json,
            }
        }
        None => {
            // the M4B is clean already – but an older metadata.json may still carry the long names
            let chapters = crate::encoder::file_chapters(&file);
            let stale = std::fs::read_to_string(folder.join(crate::tagger::METADATA_FILE))
                .ok()
                .and_then(|t| serde_json::from_str::<Value>(&t).ok())
                .and_then(|d| d["chapters"].as_array().cloned())
                .filter(|l| l.len() == chapters.len())
                .map_or(0, |l| {
                    l.iter()
                        .zip(&chapters)
                        .filter(|(a, b)| a["title"] != json!(b.title))
                        .count()
                });
            if stale == 0 || !crate::tagger::rename_abs_chapters(folder, &chapters).unwrap_or(false) {
                return Ok(None);
            }
            let (first, last) = (chapters[0].title.clone(), chapters[chapters.len() - 1].title.clone());
            Renamed {
                changed: stale,
                first,
                last,
                metadata_json: true,
            }
        }
    };
    app.library.put_back_times(rel, before);
    if scan {
        crate::mediaservers::request_scans(app);
    }
    app.library.refresh(rel);
    app.health.recheck(app, rel);
    Ok(Some(done))
}

#[derive(Default)]
pub struct Renamer {
    queue: Mutex<VecDeque<String>>,
    running: AtomicBool,
    stop: AtomicBool,
    /// (books done, books in this run, chapter names changed, books that failed)
    progress: Mutex<(usize, usize, usize, usize)>,
}

impl Renamer {
    /// Adds books to the queue (each once) and starts working through it. Returns how many were added.
    pub fn add(&self, app: &Arc<App>, paths: Vec<String>) -> usize {
        let added = {
            let mut q = self.queue.lock().unwrap_or_else(|p| p.into_inner());
            let mut added = 0;
            for p in paths {
                if !q.contains(&p) {
                    q.push_back(p);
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
            // asked again after "Anhalten": this is a new run
            self.stop.store(false, Ordering::SeqCst);
            if !self.running.swap(true, Ordering::SeqCst) {
                let a = app.clone();
                let spawned = std::thread::Builder::new()
                    .name("chapter-rename".into())
                    .spawn(move || {
                        loop {
                            a.renamer.work(&a);
                            a.renamer.running.store(false, Ordering::SeqCst);
                            // books added while it was finishing: go on with them (unless another run took them)
                            let more = !a.renamer.stop.load(Ordering::SeqCst)
                                && !a.renamer.queue.lock().unwrap_or_else(|p| p.into_inner()).is_empty();
                            if !more || a.renamer.running.swap(true, Ordering::SeqCst) {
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

    /// Stops after the book being renamed; the rest of the queue is dropped.
    pub fn stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
        self.queue.lock().unwrap_or_else(|p| p.into_inner()).clear();
    }

    pub fn status(&self) -> Value {
        let (done, total, changed, failed) = *self.progress.lock().unwrap_or_else(|p| p.into_inner());
        json!({"running": self.running.load(Ordering::SeqCst), "done": done, "total": total, "changed": changed, "failed": failed})
    }

    fn work(&self, app: &Arc<App>) {
        loop {
            let next = self.queue.lock().unwrap_or_else(|p| p.into_inner()).pop_front();
            let Some(rel) = next.filter(|_| !self.stop.load(Ordering::SeqCst)) else {
                break;
            };
            let folder = app.library.root.join(&rel);
            let outcome = if folder.is_dir() {
                rename(app, &rel, &folder, false)
            } else {
                Err(PipeError::NotFound)
            };
            let mut pr = self.progress.lock().unwrap_or_else(|p| p.into_inner());
            pr.0 += 1;
            match outcome {
                Ok(Some(r)) => pr.2 += r.changed,
                Ok(None) => {}
                Err(e) => {
                    pr.3 += 1;
                    text::warn(
                        "Bibliothek",
                        &t(
                            "Kapitel von {path} nicht umbenannt: {error}",
                            &[("path", &rel), ("error", &e.to_string())],
                        ),
                    );
                }
            }
        }
        let (done, _, changed, _) = *self.progress.lock().unwrap_or_else(|p| p.into_inner());
        if done > 0 {
            text::info(
                "Bibliothek",
                &t(
                    "Kapitel umbenannt: {n} Namen in {books} Hörbüchern",
                    &[("n", &changed.to_string()), ("books", &done.to_string())],
                ),
            );
            // the media servers read the renamed books once, at the end
            crate::mediaservers::request_scans(app);
        }
    }
}
