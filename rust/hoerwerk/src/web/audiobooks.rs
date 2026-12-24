//! Audiobook pipeline: status, review (search, choose, own data), duplicates, retry.

use std::collections::HashMap;
use std::sync::Arc;

use serde_json::{Value, json};

use super::{Reply, Req, error, json_reply};
use crate::app::App;
use crate::audible;
use crate::pipeline::{JobRef, PipeError};
use crate::text::t;

type Params = HashMap<String, String>;

fn job_or_404(app: &App, p: &Params) -> Result<JobRef, Reply> {
    app.pipeline
        .get(p.get("job_id").map(String::as_str).unwrap_or(""))
        .ok_or_else(|| error(404, t("Hörbuch nicht gefunden", &[])))
}

fn out(slot: &JobRef) -> Reply {
    json_reply(slot.lock().to_dict(false))
}

/// Blocking pipeline work off the async threads.
async fn blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    tokio::task::spawn_blocking(f).await.expect("worker thread")
}

fn pipe_error(e: PipeError, refused: u16, failed: u16) -> Reply {
    match e {
        PipeError::NotFound => error(404, t("Hörbuch nicht gefunden", &[])),
        PipeError::Refused(m) => error(refused, m),
        other => error(failed, other.to_string()),
    }
}

fn region(app: &App, req: &Req) -> Result<String, Reply> {
    let r = req.str("region");
    let r = if r.is_empty() {
        app.settings()
            .get("ab_region")
            .and_then(Value::as_str)
            .unwrap_or("de")
            .to_string()
    } else {
        r
    };
    if !audible::REGIONS.iter().any(|x| x.0 == r) {
        return Err(error(400, t("Unbekannte Region", &[])));
    }
    Ok(r)
}

pub async fn status(app: Arc<App>, _: Req, _: Params) -> Reply {
    match app.snapshot_off("audiobooks", std::time::Duration::from_secs(10)).await {
        Some(v) => json_reply(v),
        None => error(
            503,
            t(
                "Hörwerk ist gerade blockiert – Details im Protokoll; ein Neustart hilft",
                &[],
            ),
        ),
    }
}

/// The finished jobs the list leaves out, page by page.
pub async fn finished(app: Arc<App>, req: Req, _: Params) -> Reply {
    let limit = match req.query.get("limit").map(|l| l.parse::<usize>()) {
        None => 50,
        Some(Ok(n)) if n > 0 => n.min(200),
        Some(_) => return error(400, t("Ungültige Daten", &[])),
    };
    json_reply(
        app.pipeline
            .finished(req.query.get("after").map_or("", String::as_str), limit),
    )
}

pub async fn paths(app: Arc<App>, req: Req, _: Params) -> Reply {
    let s = app.settings();
    // what is typed in the form, also when it is empty (saving an empty template files by the default one – that
    // is what the preview shows); without a value in the request, what is saved
    let pick = |q: &str, k: &str| {
        req.query
            .get(q)
            .cloned()
            .unwrap_or_else(|| s.get(k).and_then(Value::as_str).unwrap_or("").to_string())
    };
    json_reply(
        json!({"examples": crate::filing::example(&pick("folder", "ab_folder_template"), &pick("file", "ab_file_template")),
                      "regions": audible::REGIONS.iter().map(|r| r.0).collect::<Vec<_>>()}),
    )
}

pub async fn scan(app: Arc<App>, _: Req, _: Params) -> Reply {
    app.pipeline.scan_now();
    json_reply(json!({"ok": true}))
}

pub async fn detail(app: Arc<App>, _: Req, p: Params) -> Reply {
    match job_or_404(&app, &p) {
        Ok(slot) => {
            let j = slot.lock();
            let mut d = j.to_dict(false);
            d["log"] = json!(j.log);
            json_reply(d)
        }
        Err(r) => r,
    }
}

/// Everything under "Zu prüfen" that waits for a match is recognised again in the background with the current rules.
pub async fn rematch(app: Arc<App>, req: Req, _: Params) -> Reply {
    match app.pipeline.rematch_waiting(&app) {
        Some(n) => {
            app.audit(&req.user_name(), &req.ip, "rematch", &n.to_string());
            json_reply(json!({"count": n}))
        }
        None => error(409, t("Die Neuerkennung läuft schon", &[])),
    }
}

pub async fn search(app: Arc<App>, req: Req, p: Params) -> Reply {
    if let Err(r) = job_or_404(&app, &p) {
        return r;
    }
    let query: String = req.str("query").trim().chars().take(300).collect(); // a search term, not a novel
    if query.is_empty() {
        return error(400, t("Suchbegriff fehlt", &[]));
    }
    if query.to_lowercase().starts_with("http://") || query.to_lowercase().starts_with("https://") {
        // a pasted link is looked up like the "Link" field of the own-data dialog: its book becomes a proposal
        if !crate::links::is_link(&query) {
            return error(
                400,
                t(
                    "Bitte einen Link von Audible, BookBeat, Thalia oder Amazon (mit ISBN) einfügen",
                    &[],
                ),
            );
        }
        let (a, id) = (app.clone(), p["job_id"].clone());
        return match blocking(move || a.pipeline.add_link(&a, &id, &query)).await {
            Ok((slot, _)) => out(&slot),
            Err(e) => pipe_error(e, 400, 502),
        };
    }
    let r = match region(&app, &req) {
        Ok(r) => r,
        Err(e) => return e,
    };
    let (a, id) = (app.clone(), p["job_id"].clone());
    match blocking(move || a.pipeline.search(&a, &id, &query, &r)).await {
        Ok(slot) => out(&slot),
        Err(e) => pipe_error(e, 502, 502),
    }
}

/// Fetch book data from a shop link; returns the job and the new candidate.
pub async fn link(app: Arc<App>, req: Req, p: Params) -> Reply {
    if let Err(r) = job_or_404(&app, &p) {
        return r;
    }
    let url = req.str("url").trim().to_string();
    if !crate::links::is_link(&url) {
        return error(
            400,
            t(
                "Bitte einen Link von Audible, BookBeat, Thalia oder Amazon (mit ISBN) einfügen",
                &[],
            ),
        );
    }
    let (a, id) = (app.clone(), p["job_id"].clone());
    match blocking(move || a.pipeline.add_link(&a, &id, &url)).await {
        Ok((slot, _)) => {
            let data = slot.lock().to_dict(false);
            let first = data["candidates"][0].clone();
            json_reply(json!({"job": data, "candidate": first}))
        }
        Err(e) => pipe_error(e, 400, 502),
    }
}

pub async fn duplicate(app: Arc<App>, req: Req, p: Params) -> Reply {
    if let Err(r) = job_or_404(&app, &p) {
        return r;
    }
    let (a, id, action) = (app.clone(), p["job_id"].clone(), req.str("action"));
    match blocking(move || a.pipeline.resolve_duplicate(&a, &id, &action)).await {
        Ok(slot) => out(&slot),
        Err(PipeError::Failed(e)) => error(
            500,
            t(
                "Die alte Fassung ließ sich nicht verschieben: {error}",
                &[("error", &e)],
            ),
        ),
        Err(e) => pipe_error(e, 400, 500),
    }
}

pub async fn reopen(app: Arc<App>, _: Req, p: Params) -> Reply {
    if let Err(r) = job_or_404(&app, &p) {
        return r;
    }
    let (a, id) = (app.clone(), p["job_id"].clone());
    match blocking(move || a.pipeline.reopen(&a, &id)).await {
        Ok(slot) => out(&slot),
        Err(PipeError::Failed(e)) => error(
            500,
            t("Holen aus der Bibliothek fehlgeschlagen: {error}", &[("error", &e)]),
        ),
        Err(e) => pipe_error(e, 409, 500),
    }
}

pub async fn wrong_edition(app: Arc<App>, req: Req, p: Params) -> Reply {
    if let Err(r) = job_or_404(&app, &p) {
        return r;
    }
    let (a, id) = (app.clone(), p["job_id"].clone());
    match blocking(move || a.pipeline.wrong_edition(&a, &id)).await {
        Ok(slot) => {
            app.audit(&req.user_name(), &req.ip, "wrong_edition", &slot.lock().name.clone());
            out(&slot)
        }
        Err(PipeError::Failed(e)) => error(
            500,
            t("Holen aus der Bibliothek fehlgeschlagen: {error}", &[("error", &e)]),
        ),
        Err(e) => pipe_error(e, 409, 500),
    }
}

/// Clean the chapter names of a book in the library (its M4B, or all its parts): the same rules as for new books.
pub async fn tidy_chapters(app: Arc<App>, req: Req, _: Params) -> Reply {
    let rel = match &req.get("path") {
        Value::String(s) => s.clone(),
        _ => return error(400, t("Kein Hörbuch angegeben", &[])),
    };
    let folder = match super::library::library_path(&app, &rel) {
        Ok(f) => f,
        Err(r) => return r,
    };
    let files: Vec<std::path::PathBuf> = crate::library::chapter_files(&folder)
        .iter()
        .map(|f| folder.join(f))
        .collect();
    if files.is_empty() {
        return error(409, t("Kapitel aufräumen geht nur bei einer M4B", &[]));
    }
    let book = app
        .library
        .entries()
        .into_iter()
        .find(|e| e["path"].as_str() == Some(rel.as_str()))
        .unwrap_or_else(|| json!({}));
    let a = app.clone();
    let title = book["title"].clone();
    let name = folder
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    if req.get("apply") == &Value::Bool(false) {
        // preview: what each chapter is now, what it would become and why – nothing is written
        let plans = blocking(move || {
            let plans: Vec<_> = files
                .iter()
                .filter_map(|f| a.pipeline.plan_tidy(&a, f, &book, &name))
                .collect();
            Ok::<_, crate::pipeline::PipeError>(plans)
        })
        .await;
        let Ok(plans) = plans else {
            return error(500, t("Die Kapitel konnten nicht gelesen werden", &[]));
        };
        if plans.is_empty() {
            return error(409, t("Das Hörbuch hat weniger als zwei Kapitel", &[]));
        }
        let rows: Vec<Value> = plans
            .iter()
            .flat_map(|plan| {
                plan.current.iter().zip(&plan.wanted).enumerate().map(|(i, (a, b))| {
                    json!({"from": a.title, "to": b.title, "why": if a.title == b.title { String::new() } else { plan.why(i) }})
                })
            })
            .collect();
        let changed: usize = plans.iter().map(|p| p.changed()).sum();
        return json_reply(json!({"title": title, "changed": changed, "total": rows.len(), "rows": rows}));
    }
    let (a, r) = (app.clone(), rel.clone());
    match blocking(move || crate::renamer::rename(&a, &r, &folder, true)).await {
        Ok(Some(done)) => {
            app.audit(&req.user_name(), &req.ip, "library_chapters", &rel);
            json_reply(json!({"changed": done.changed, "first": done.first, "last": done.last,
                              "metadata_json": done.metadata_json}))
        }
        Ok(None) => json_reply(json!({"changed": 0})),
        Err(e) => pipe_error(e, 409, 500),
    }
}

/// `POST /api/library/chapters/batch {paths}` – the chapter names of many books renamed on the server, one after the
/// other: it goes on when the page is closed, and the tidy-up tiles show how far it is.
pub async fn tidy_chapters_batch(app: Arc<App>, req: Req, _: Params) -> Reply {
    if let Some(busy) = super::library::moving(&app) {
        return busy;
    }
    let Some(list) = req.get("paths").as_array() else {
        return error(400, t("Kein Hörbuch angegeben", &[]));
    };
    let Some(paths) = list
        .iter()
        .map(Value::as_str)
        .collect::<Option<Vec<_>>>()
        .filter(|l| !l.is_empty())
    else {
        return error(400, t("Kein Hörbuch angegeben", &[]));
    };
    let (found, failed) = match super::library::batch_books(&app, &paths, true) {
        Ok(x) => x,
        Err(r) => return r,
    };
    let items = found
        .into_iter()
        .map(|(path, _)| crate::batch::Item {
            path,
            pick: String::new(),
            tries: 0,
        })
        .collect();
    let n = app.renamer.add(&app, items);
    app.audit(&req.user_name(), &req.ip, "library_chapters", &n.to_string());
    json_reply(json!({"added": n, "failed": failed, "chapters": app.renamer.status()}))
}

/// Any book of the library back for a correction (also without the job that filed it). `{paths}`: several in one
/// call – what is recognised for sure is taken right away, the rest waits under "Zu prüfen".
pub async fn correct(app: Arc<App>, req: Req, _: Params) -> Reply {
    if let Some(list) = req.get("paths").as_array() {
        let Some(paths) = list
            .iter()
            .map(Value::as_str)
            .collect::<Option<Vec<_>>>()
            .filter(|l| !l.is_empty())
        else {
            return error(400, t("Kein Hörbuch angegeben", &[]));
        };
        let (folders, mut failed) = match super::library::batch_books(&app, &paths, false) {
            Ok(x) => x,
            Err(r) => return r,
        };
        let a = app.clone();
        let (count, failed) = blocking(move || {
            let mut count = 0;
            for (rel, folder) in folders {
                if !folder.is_dir() || a.library.book_audio(&folder).is_empty() {
                    failed.push(json!({"path": rel, "error": t("In diesem Ordner liegt kein Hörbuch mehr", &[])}));
                    continue;
                }
                a.pipeline.correct(&a, &folder, true);
                count += 1;
            }
            (count, failed)
        })
        .await;
        app.audit(&req.user_name(), &req.ip, "library_correct", &count.to_string());
        return json_reply(json!({"count": count, "failed": failed}));
    }
    let rel = match &req.get("path") {
        Value::String(s) => s.clone(),
        _ => return error(400, t("Kein Hörbuch angegeben", &[])),
    };
    let folder = match super::library::library_path(&app, &rel) {
        Ok(f) => f,
        Err(r) => return r,
    };
    if !folder.is_dir() || app.library.book_audio(&folder).is_empty() {
        return error(404, t("In diesem Ordner liegt kein Hörbuch mehr", &[]));
    }
    // several at once: what is recognised for sure is taken right away (and left alone when it is filed so already)
    let slot = app
        .pipeline
        .correct(&app, &folder, req.get("auto") == &Value::Bool(true));
    app.audit(&req.user_name(), &req.ip, "library_correct", &rel);
    out(&slot)
}

pub async fn choose(app: Arc<App>, req: Req, p: Params) -> Reply {
    if let Err(r) = job_or_404(&app, &p) {
        return r;
    }
    let cand = req.str("id").trim().to_string();
    let asin = req.str("asin").trim().to_uppercase();
    if cand.is_empty() && audible::find_asin(&[&asin]).as_deref() != Some(asin.as_str()) {
        return error(400, t("Ungültige ASIN", &[]));
    }
    let r = req.str("region");
    let r = if r.is_empty() {
        app.settings()
            .get("ab_region")
            .and_then(Value::as_str)
            .unwrap_or("de")
            .to_string()
    } else {
        r
    };
    // "Reihe behalten" as ticked at the hit: the series the book had is kept, also over one the hit names
    let keep_series = match req.get("keep_series") {
        Value::Null => false,
        Value::Bool(b) => *b,
        _ => return error(400, t("Ungültige Daten", &[])),
    };
    keep_cover(&app, &req, &p);
    let (a, id) = (app.clone(), p["job_id"].clone());
    let keep = req.get("keep") == &Value::Bool(true);
    match blocking(move || {
        // a download for a request, and the pick is another book: ask first – usually it should go, not be filed
        if !keep {
            let book = a.pipeline.candidate(&a, &id, &cand, &asin, &r)?;
            if let Some(wanted) = a.pipeline.other_than_requested(&a, &id, &book) {
                return Err(PipeError::Refused(format!(
                    "OTHER\u{1f}{}",
                    t(
                        "„{chosen}“ ist nicht das angefragte Hörbuch „{wanted}“.",
                        &[("chosen", s_of(&book, "title")), ("wanted", &wanted)]
                    )
                )));
            }
        }
        a.pipeline.choose(&a, &id, &cand, &asin, &r, keep_series)
    })
    .await
    {
        Err(PipeError::Refused(m)) if m.starts_with("OTHER\u{1f}") => {
            error(409, m.trim_start_matches("OTHER\u{1f}").to_string())
        }
        Ok(slot) => out(&slot),
        Err(PipeError::NotFound) => error(404, t("Treffer nicht gefunden – bitte neu suchen", &[])),
        Err(e) => pipe_error(e, 502, 502),
    }
}

pub async fn manual(app: Arc<App>, req: Req, p: Params) -> Reply {
    if let Err(r) = job_or_404(&app, &p) {
        return r;
    }
    keep_cover(&app, &req, &p);
    let data = if req.body.is_object() {
        req.body.clone()
    } else {
        json!({})
    };
    let base = match &data["base_id"] {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        other => other.to_string(),
    };
    let (a, id) = (app.clone(), p["job_id"].clone());
    match blocking(move || a.pipeline.manual(&a, &id, &data, &base)).await {
        Ok(slot) => out(&slot),
        Err(e) => pipe_error(e, 400, 500),
    }
}

/// "Eigenes Cover behalten" as ticked beside the pick or in the own data (left as it is when not sent).
fn keep_cover(app: &App, req: &Req, p: &Params) {
    if let Some(keep) = req.get("keep_cover").as_bool() {
        let _ = app.pipeline.set_keep_cover(&p["job_id"], keep);
    }
}

/// The cover the job's files came with: shown beside the choices, kept when "Eigenes Cover behalten" is ticked.
pub async fn own_cover(app: Arc<App>, _: Req, p: Params) -> Reply {
    if let Err(r) = job_or_404(&app, &p) {
        return r;
    }
    let (a, id) = (app.clone(), p["job_id"].clone());
    blocking(move || a.pipeline.own_cover(&id))
        .await
        .and_then(super::library::image)
        .unwrap_or_else(|| error(404, t("Kein Cover", &[])))
}

pub async fn retry(app: Arc<App>, _: Req, p: Params) -> Reply {
    if let Err(r) = job_or_404(&app, &p) {
        return r;
    }
    let (a, id) = (app.clone(), p["job_id"].clone());
    match blocking(move || a.pipeline.retry(&a, &id)).await {
        Ok(job) => json_reply(job),
        Err(PipeError::Failed(e)) => error(
            500,
            t(
                "Verschieben zurück in den Eingang fehlgeschlagen: {error}",
                &[("error", &e)],
            ),
        ),
        Err(e) => pipe_error(e, 400, 500),
    }
}

pub async fn cancel(app: Arc<App>, _: Req, p: Params) -> Reply {
    if let Err(r) = job_or_404(&app, &p) {
        return r;
    }
    match app.pipeline.cancel(&app, &p["job_id"]) {
        Ok(slot) => out(&slot),
        Err(e) => pipe_error(e, 400, 500),
    }
}

pub async fn remove(app: Arc<App>, _: Req, p: Params) -> Reply {
    if let Err(r) = job_or_404(&app, &p) {
        return r;
    }
    match app.pipeline.remove(&app, &p["job_id"]) {
        Ok(()) => json_reply(json!({"ok": true})),
        Err(e) => pipe_error(e, 409, 500),
    }
}

pub async fn delete_source(app: Arc<App>, req: Req, p: Params) -> Reply {
    if let Err(r) = job_or_404(&app, &p) {
        return r;
    }
    let (a, id) = (app.clone(), p["job_id"].clone());
    match blocking(move || a.pipeline.delete_from_inbox(&a, &id)).await {
        Ok(name) => {
            app.audit(&req.user_name(), &req.ip, "inbox_deleted", &name);
            json_reply(json!({"ok": true, "name": name}))
        }
        Err(PipeError::Failed(e)) => error(500, t("Löschen fehlgeschlagen: {error}", &[("error", &e)])),
        Err(e) => pipe_error(e, 409, 500),
    }
}

pub async fn ignore(app: Arc<App>, req: Req, p: Params) -> Reply {
    if let Err(r) = job_or_404(&app, &p) {
        return r;
    }
    match app.pipeline.ignore(&app, &p["job_id"]) {
        Ok(name) => {
            app.audit(&req.user_name(), &req.ip, "inbox_ignored", &name);
            json_reply(json!({"ok": true, "name": name}))
        }
        Err(e) => pipe_error(e, 409, 500),
    }
}

pub async fn unignore(app: Arc<App>, req: Req, _: Params) -> Reply {
    json_reply(json!({"ok": true, "count": app.pipeline.unignore(&app, &req.str("name"))}))
}

pub async fn clear(app: Arc<App>, _: Req, _: Params) -> Reply {
    app.pipeline.clear_finished(&app);
    json_reply(json!({"ok": true}))
}

/// Queue library books for conversion: [{path, chapter_names?, rename_files?}].
pub async fn convert(app: Arc<App>, req: Req, _: Params) -> Reply {
    let Some(items) = req.get("items").as_array().filter(|i| !i.is_empty()).cloned() else {
        return error(400, t("Keine Hörbücher ausgewählt", &[]));
    };
    let mut jobs = Vec::new();
    for it in items.iter().take(200).filter(|i| i.is_object()) {
        let rel = match &it["path"] {
            Value::String(s) => s.clone(),
            Value::Null => String::new(),
            other => other.to_string(),
        };
        let folder = match super::library::library_path(&app, &rel) {
            Ok(f) => f,
            Err(r) => return r,
        };
        let mut names: Option<Vec<String>> = None;
        if !it["chapter_names"].is_null() {
            let Some(list) = it["chapter_names"]
                .as_array()
                .filter(|l| l.iter().all(Value::is_string))
            else {
                return error(400, t("chapter_names muss eine Liste von Texten sein", &[]));
            };
            if list.len() != app.library.book_audio(&folder).len() {
                return error(409, t("Die Tracks haben sich geändert – bitte neu laden", &[]));
            }
            names = Some(
                list.iter()
                    .map(|n| n.as_str().unwrap_or("").trim().chars().take(200).collect())
                    .collect(),
            );
        }
        let rename = it["rename_files"].as_bool().unwrap_or(false) && names.is_some();
        let slot = app.pipeline.add(&app, &folder, "library", names, rename, None);
        jobs.push(slot.lock().to_dict(false));
    }
    json_reply(json!({"jobs": jobs}))
}

/// The download of a request is the wrong book: stop the import, delete the download, the request searches on.
pub async fn wrong_release(app: Arc<App>, req: Req, p: Params) -> Reply {
    let id = p.get("job_id").cloned().unwrap_or_default();
    let a = app.clone();
    match tokio::task::spawn_blocking(move || a.pipeline.wrong_release(&a, &id).map(|_| ()))
        .await
        .expect("worker thread")
    {
        Ok(()) => {
            app.audit(
                &req.user_name(),
                &req.ip,
                "wrong_release",
                p.get("job_id").map_or("", String::as_str),
            );
            json_reply(json!({"ok": true}))
        }
        Err(e) => pipe_error(e, 409, 400),
    }
}

fn s_of<'a>(v: &'a Value, k: &str) -> &'a str {
    v[k].as_str().unwrap_or("")
}

/// A download for a request that does not fit, kept on purpose: filed as the book it is, the request searches on.
pub async fn keep_other(app: Arc<App>, req: Req, p: Params) -> Reply {
    let id = p.get("job_id").cloned().unwrap_or_default();
    let a = app.clone();
    match blocking(move || a.pipeline.keep_other(&a, &id)).await {
        Ok(slot) => {
            app.audit(
                &req.user_name(),
                &req.ip,
                "kept_other",
                p.get("job_id").map_or("", String::as_str),
            );
            out(&slot)
        }
        Err(e) => pipe_error(e, 409, 400),
    }
}
