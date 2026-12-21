//! Renaming the chapters of one library book by the rules for new books (the button, and the batch in `batch.rs`).

use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::{Value, json};

use crate::app::App;
use crate::pipeline::PipeError;
use crate::text::t;

/// What renaming one book did: names changed in the M4B (or only in metadata.json), the first and the last new name,
/// and whether metadata.json was rewritten.
pub struct Renamed {
    pub changed: usize,
    pub first: String,
    pub last: String,
    pub metadata_json: bool,
}

/// Renames the chapters of the library book in `folder` (its M4B, or each of its parts) by the rules for new books and keeps the dates of
/// its files. `None`: nothing to rename. With `scan` the media servers are asked to read the book again. Blocking.
pub fn rename(app: &Arc<App>, rel: &str, folder: &Path, scan: bool) -> Result<Option<Renamed>, PipeError> {
    let files: Vec<PathBuf> = crate::library::chapter_files(folder)
        .iter()
        .map(|f| folder.join(f))
        .collect();
    let Some(file) = files.first() else {
        return Err(PipeError::Refused(t("Kapitel aufräumen geht nur bei einer M4B", &[])));
    };
    let book = app.library.entry(rel).unwrap_or_else(|| json!({}));
    let name = folder
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    // the book keeps the dates its files had: new names are no reason for it to look newly added
    let before = app.library.times_before(rel);
    let mut tidied: Option<(usize, String, String)> = None;
    for part in &files {
        if let Some((changed, first, last)) = app.pipeline.tidy_file(app, part, &book, &name)? {
            tidied = Some(match tidied {
                Some((n, start, _)) => (n + changed, start, last),
                None => (changed, first, last),
            });
        }
    }
    let done = match tidied {
        Some((changed, first, last)) => {
            // Audiobookshelf reads the chapters from metadata.json first: it gets the same names
            let chapters = crate::encoder::file_chapters(file);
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
            let chapters = crate::encoder::file_chapters(file);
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
                // nothing to rename: the last look may be out of date (the names were set another way since) –
                // look again, or the book stays under "Kapitel" for good
                app.health.recheck(app, rel);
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
