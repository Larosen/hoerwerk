//! The library: stats, browsing, covers, rescan, books that are not one M4B yet, and tidying up.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::http::StatusCode;
use bytes::Bytes;
use serde_json::{Value, json};

use super::thumbs::{self, MAX_COVER};
use super::{Reply, Req, blocking, error, json_reply};
use crate::app::App;
use crate::library::{COVER_FILES, rel_of};
use crate::text::{self, t};
use crate::{chapters, media};

const METADATA_FILE: &str = "metadata.json";
const LEFTOVERS: [&str; 2] = ["desc.txt", "reader.txt"];

fn root(app: &App) -> PathBuf {
    std::fs::canonicalize(&app.cfg.library).unwrap_or_else(|_| app.cfg.library.clone())
}

/// A book folder inside the library (no way out via .. or symlinks).
pub fn library_path(app: &App, rel: &str) -> Result<PathBuf, Reply> {
    let root = root(app);
    let gone = || error(404, t("Ordner nicht in der Bibliothek gefunden", &[]));
    let path = std::fs::canonicalize(root.join(rel.trim_matches('/'))).map_err(|_| gone())?;
    if path == root || !path.starts_with(&root) || !path.is_dir() {
        return Err(gone());
    }
    Ok(path)
}

/// (the books that are there with their folders, the ones that are not: `{path, error}`)
pub type BatchBooks = (Vec<(String, PathBuf)>, Vec<Value>);

/// The books of a batch: what is gone (or no book at all) is named in the second list, not a reason to refuse the
/// others. Only a path that tries to leave the library is refused as a whole.
pub fn batch_books(app: &App, rels: &[&str], only_books: bool) -> Result<BatchBooks, Reply> {
    let (mut found, mut failed) = (Vec::new(), Vec::new());
    for rel in rels {
        let odd = std::path::Path::new(rel).components().any(|c| {
            matches!(
                c,
                std::path::Component::ParentDir | std::path::Component::RootDir | std::path::Component::Prefix(_)
            )
        });
        if odd {
            return Err(error(404, t("Ordner nicht in der Bibliothek gefunden", &[])));
        }
        match library_path(app, rel) {
            Ok(_) if only_books && app.library.entry(rel.trim_matches('/')).is_none() => {
                failed.push(json!({"path": rel, "error": t("Das ist kein einzelnes Hörbuch", &[])}));
            }
            Ok(f) => found.push((rel.to_string(), f)),
            Err(_) => failed.push(json!({"path": rel, "error": t("Ordner nicht in der Bibliothek gefunden", &[])})),
        }
    }
    Ok((found, failed))
}

fn query_usize(req: &Req, key: &str, default: usize) -> Result<usize, Reply> {
    match req.query.get(key).map(String::as_str) {
        None | Some("") => Ok(default),
        Some(v) => v
            .trim()
            .parse::<i64>()
            .map(|n| n.max(0) as usize)
            .map_err(|_| error(400, t("Ungültige Daten", &[]))),
    }
}

pub async fn stats(app: Arc<App>, _: Req, _: HashMap<String, String>) -> Reply {
    let mut st = app.library.stats();
    st["trickle"] = app.pipeline.trickle_status(&app);
    json_reply(st)
}

/// Switch the gentle conversion of the whole library on or off (admins).
pub async fn trickle(app: Arc<App>, req: Req, _: HashMap<String, String>) -> Reply {
    let Some(on) = req.get("on").as_bool() else {
        return error(400, t("on muss true oder false sein", &[]));
    };
    app.pipeline.set_trickle(&app, on);
    app.audit(
        &req.user_name(),
        &req.ip,
        "library_trickle",
        if on { "on" } else { "off" },
    );
    json_reply(app.pipeline.trickle_status(&app))
}

pub async fn books(app: Arc<App>, req: Req, _: HashMap<String, String>) -> Reply {
    let offset = match query_usize(&req, "offset", 0) {
        Ok(v) => v,
        Err(r) => return r,
    };
    let limit = match query_usize(&req, "limit", 100) {
        Ok(v) => v.clamp(1, 2000),
        Err(r) => return r,
    };
    let q: String = req
        .query
        .get("q")
        .map(|q| q.chars().take(200).collect())
        .unwrap_or_default();
    let sort = req.query.get("sort").map(String::as_str).unwrap_or("");
    let issue = req.query.get("issue").map(String::as_str).unwrap_or("");
    // "select all": the paths of every book that matches, not only of the ones shown so far
    let ids_only = req.query.get("ids").is_some_and(|v| v == "1");
    let limit = if ids_only { 100_000 } else { limit };
    let reply = |v: Value| {
        if ids_only {
            json_reply(
                json!({"total": v["total"], "paths": v["books"].as_array().map(|b| b.iter().map(|x| x["path"].clone()).collect::<Vec<_>>()).unwrap_or_default()}),
            )
        } else {
            json_reply(v)
        }
    };
    let runtimes = app.ratings.runtimes();
    let shared = app.health.clashes(&runtimes, app.library.asin_clashes());
    let moves = if issue == "folders" && req.is_admin() {
        let a = app.clone();
        tokio::task::spawn_blocking(move || a.plans.get(&a))
            .await
            .unwrap_or_default()
    } else {
        Default::default()
    };
    let by_path: HashMap<&str, &crate::folders::Move> = moves.iter().map(|m| (m.path.as_str(), m)).collect();
    let folders: std::collections::HashSet<String> = moves.iter().map(|m| m.path.clone()).collect();
    let mut v = app.library.books(
        &q,
        offset,
        limit,
        sort,
        &crate::library::Extra {
            folders: &folders,
            health: &app.health.snapshot(&runtimes, &shared),
            ratings: &app.ratings.snapshot(),
            issue,
            admin: req.is_admin(),
            settled: &app.health.settled_by_hand(),
            chapters_settled: &app.health.chapters_settled(),
            folders_settled: &app.health.folders_settled(),
        },
    );
    // "Doppelt": also what can go out of the folders (second copies, leftovers), for one "tidy up" click
    if req.is_admin() && issue == "duplicates" && !ids_only {
        v["cleanup"] = json!(app.health.cleanup(&runtimes));
    }
    // a tidy-up list says of every book why it is on it (admins only, like the list itself)
    if req.is_admin() && !issue.is_empty() && !ids_only {
        for b in v["books"].as_array_mut().into_iter().flatten() {
            let why = app.health.why(b["path"].as_str().unwrap_or(""), &runtimes, &shared);
            b["findings"] = why["findings"].clone();
            b["runtime"] = why["runtime"].clone();
            b["clash"] = clash_books(&app, &why["clash"]);
            if let Some(m) = b["path"].as_str().and_then(|p| by_path.get(p)) {
                b["findings"] = json!(m.reasons.iter().map(|r| format!("folder_{r}")).collect::<Vec<_>>());
            }
            if issue == "duplicates" {
                b["file_copies"] = why["copies"].clone();
                b["leftovers"] = why["leftovers"].clone();
            }
        }
    }
    reply(v)
}

/// `GET /api/library/folders` – the preview of the tidy-up task "folders": where each book is, where it would go and
/// what stands in the way. Nothing is moved. While books are moving, only how far that is. Admins.
pub async fn folders(app: Arc<App>, _: Req, _: HashMap<String, String>) -> Reply {
    if app.mover.running() {
        return json_reply(json!({"items": [], "run": app.mover.status()}));
    }
    let a = app.clone();
    let items = tokio::task::spawn_blocking(move || a.plans.fresh(&a).iter().map(|m| m.to_json()).collect::<Vec<_>>())
        .await
        .unwrap_or_default();
    json_reply(json!({"items": items}))
}

/// How long `POST /api/library/folders` waits for the moves: a few books are done by then and answered for good.
const MOVE_WAIT: std::time::Duration = std::time::Duration::from_secs(3);

/// While folders move, the other jobs that change many books are refused (and it refuses while they run).
fn busy_moving() -> Reply {
    error(
        409,
        t("Gerade werden Ordner verschoben – bitte danach noch einmal", &[]),
    )
}

pub(super) fn moving(app: &App) -> Option<Reply> {
    app.mover.running().then(busy_moving)
}

/// `POST /api/library/folders {moves: [{path, target}]}` – move the confirmed books, each only where the preview said
/// (and nothing is there). It goes on in the background when it takes longer (`running`, `done`, `total`). Admins.
pub async fn folders_move(app: Arc<App>, req: Req, _: HashMap<String, String>) -> Reply {
    let wanted: Option<Vec<crate::batch::Item>> =
        req.get("moves").as_array().filter(|l| l.len() <= 2000).and_then(|l| {
            l.iter()
                .map(|m| {
                    Some(crate::batch::Item {
                        path: m["path"].as_str()?.to_string(),
                        pick: m["target"].as_str()?.to_string(),
                        tries: 0,
                    })
                })
                .collect()
        });
    let Some(wanted) = wanted.filter(|w| !w.is_empty()) else {
        return error(400, t("Kein Hörbuch angegeben", &[]));
    };
    let a = app.clone();
    if !blocking(move || a.library.reachable()).await {
        return error(503, t("Die Bibliothek ist gerade nicht erreichbar", &[]));
    }
    let by = crate::batch::By {
        user: req.user_name(),
        ip: req.ip.clone(),
    };
    if !app.mover.start(&app, wanted, by) {
        return busy_moving();
    }
    let started = std::time::Instant::now();
    while app.mover.running() && started.elapsed() < MOVE_WAIT {
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    let status = app.mover.status();
    let (moved, failed) = app.mover.report();
    json_reply(
        json!({"moved": moved, "failed": failed, "running": status["running"], "done": status["done"],
                      "total": status["total"]}),
    )
}

pub(super) fn image(data: Vec<u8>) -> Option<Reply> {
    let ctype = media::image_type(&data)?;
    Some(Reply::Raw(
        StatusCode::OK,
        ctype,
        Bytes::from(data),
        vec![("Cache-Control".into(), "private, max-age=86400".into())],
    ))
}

/// `GET /api/library/cover?path=<book folder>[&v=…][&w=300|600]` – see `thumbs`.
pub async fn cover(app: Arc<App>, req: Req, _: HashMap<String, String>) -> Reply {
    let rel = req.query.get("path").map(String::as_str).unwrap_or("").to_string();
    let folder = match library_path(&app, &rel) {
        Ok(f) => f,
        Err(r) => return r,
    };
    let width = match thumbs::width(req.query.get("w").map(String::as_str)) {
        Ok(w) => w,
        Err(r) => return r,
    };
    let ask = thumbs::Ask {
        rel: rel.trim_matches('/').to_string(),
        folder,
        width,
        version: req.query.get("v").cloned().unwrap_or_default(),
        if_none_match: req.if_none_match.clone(),
    };
    blocking(move || thumbs::picture(&app, &ask)).await
}

pub async fn scan(app: Arc<App>, _: Req, _: HashMap<String, String>) -> Reply {
    tokio::task::spawn_blocking(move || match app.library.scan_by_hand() {
        Ok(_) => thumbs::warm(&app),
        Err(e) => text::error(
            "Bibliothek",
            &t("Bibliothek konnte nicht eingelesen werden: {error}", &[("error", &e)]),
        ),
    });
    json_reply(json!({"ok": true}))
}

pub async fn unconverted(app: Arc<App>, _: Req, _: HashMap<String, String>) -> Reply {
    let mut entries: Vec<Value> = app
        .library
        .entries()
        .into_iter()
        .filter(|e| e["format"] != "m4b")
        .collect();
    entries.sort_by(|a, b| {
        crate::words::natural_path_cmp(a["path"].as_str().unwrap_or(""), b["path"].as_str().unwrap_or(""))
    });
    let keys = [
        "path",
        "title",
        "authors",
        "series",
        "series_position",
        "files",
        "format",
        "cover",
    ];
    let books: Vec<Value> = entries
        .iter()
        .map(|e| {
            let mut o: serde_json::Map<String, Value> = keys
                .iter()
                .map(|k| (k.to_string(), e.get(*k).cloned().unwrap_or(Value::Null)))
                .collect();
            let src = root(&app).join(e["path"].as_str().unwrap_or("")).display().to_string();
            let job = app
                .pipeline
                .all()
                .into_iter()
                .map(|j| j.lock().clone())
                .find(|j| j.source == src && !matches!(j.status.as_str(), "done" | "failed" | "cancelled"));
            o.insert(
                "job".into(),
                job.map_or(Value::Null, |j| json!({"id": j.id, "status": j.status})),
            );
            Value::Object(o)
        })
        .collect();
    json_reply(json!({"books": books, "scanning": app.library.scanning()}))
}

pub async fn tracks(app: Arc<App>, req: Req, _: HashMap<String, String>) -> Reply {
    let folder = match library_path(&app, req.query.get("path").map(String::as_str).unwrap_or("")) {
        Ok(f) => f,
        Err(r) => return r,
    };
    let rel = rel_of(&root(&app), &folder);
    let title = app
        .library
        .entry(&rel)
        .and_then(|e| e["title"].as_str().map(str::to_string))
        .unwrap_or_default();
    let a = app.clone();
    let out = tokio::task::spawn_blocking(move || {
        // the tracks "Convert" would take
        let mut out: Vec<Value> = a
            .library
            .book_audio(&folder)
            .iter()
            .map(|f| {
                let info = media::probe_cached(&folder.join(f));
                let tag = info["tags"]["title"].as_str();
                json!({"file": f, "duration": info["duration"].as_f64().unwrap_or(0.0),
                       "auto": chapters::chapter_title(f, tag, "auto"),
                       "filename": chapters::chapter_title(f, tag, "filename"),
                       "tag": tag.unwrap_or("").trim()})
            })
            .collect();
        let autos: Vec<String> = out
            .iter()
            .map(|x| x["auto"].as_str().unwrap_or("").to_string())
            .collect();
        for (track, name) in out.iter_mut().zip(chapters::chapter_titles(&autos, &title)) {
            track["auto"] = json!(name);
        }
        out
    })
    .await
    .unwrap_or_default();
    json_reply(json!({"path": rel, "tracks": out}))
}

/// Paths (relative to the library) of redundant desc.txt/reader.txt: only in folders with a metadata.json.
fn leftovers(root: &Path) -> Vec<String> {
    let mut out = Vec::new();
    if !root.is_dir() {
        return out;
    }
    let mut stack = vec![root.to_path_buf()];
    while let Some(folder) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&folder) else { continue };
        let mut dirs = Vec::new();
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if e.file_type().is_ok_and(|f| f.is_dir()) && !name.starts_with('.') {
                dirs.push(name);
            }
        }
        dirs.sort();
        for d in dirs.iter().rev() {
            stack.push(folder.join(d));
        }
        if !media::is_regular(&folder.join(METADATA_FILE)) {
            continue;
        }
        for name in LEFTOVERS {
            let p = folder.join(name);
            if media::is_regular(&p) {
                out.push(rel_of(root, &p));
            }
        }
    }
    out
}

pub async fn cleanup_preview(app: Arc<App>, _: Req, _: HashMap<String, String>) -> Reply {
    let root = app.cfg.library.clone();
    let found = tokio::task::spawn_blocking(move || leftovers(&root))
        .await
        .unwrap_or_default();
    let folders: std::collections::BTreeSet<&str> =
        found.iter().map(|p| p.rsplit_once('/').map_or("", |x| x.0)).collect();
    json_reply(json!({"count": found.len(), "folders": folders.len(), "examples": &found[..found.len().min(5)]}))
}

pub async fn cleanup_run(app: Arc<App>, _: Req, _: HashMap<String, String>) -> Reply {
    let mut changes = serde_json::Map::new();
    changes.insert("write_desc".into(), json!(false));
    changes.insert("write_reader".into(), json!(false));
    let _ = app.settings.update(&app.db, changes);
    let root = app.cfg.library.clone();
    let (removed, errors) = tokio::task::spawn_blocking(move || {
        let (mut removed, mut errors) = (0, Vec::new());
        for rel in leftovers(&root) {
            match std::fs::remove_file(root.join(&rel)) {
                Ok(()) => removed += 1,
                Err(e) => errors.push(format!("{rel}: {e}")),
            }
        }
        (removed, errors)
    })
    .await
    .unwrap_or_default();
    text::info(
        "Bibliothek",
        &if removed == 1 {
            t("Aufgeräumt: 1 überflüssige Textdatei gelöscht", &[])
        } else {
            t(
                "Aufgeräumt: {n} überflüssige Textdateien gelöscht",
                &[("n", &removed.to_string())],
            )
        },
    );
    for e in &errors {
        text::warn("Bibliothek", &t("Nicht gelöscht: {error}", &[("error", e)]));
    }
    json_reply(json!({"removed": removed, "errors": &errors[..errors.len().min(20)]}))
}

/// Delete a book from the library (admins) – moved to `_ersetzt` or deleted, as set for replaced originals.
pub async fn delete_book(app: Arc<App>, req: Req, _: HashMap<String, String>) -> Reply {
    let rel = req.query.get("path").cloned().unwrap_or_default();
    let a = app.clone();
    let res = tokio::task::spawn_blocking(move || {
        let r = a.pipeline.delete_from_library(&a, &rel);
        if r.is_ok() {
            let _ = a.library.scan();
        }
        r
    })
    .await
    .expect("worker thread");
    match res {
        Ok(shown) => {
            app.audit(&req.user_name(), &req.ip, "library_deleted", &shown);
            json_reply(json!({"ok": true, "path": shown}))
        }
        Err(e) => error(400, e.to_string()),
    }
}

/// `GET /api/library/check` – progress and what the check found, by kind (admins).
pub async fn check_status(app: Arc<App>, _: Req, _: HashMap<String, String>) -> Reply {
    check_reply(app).await
}

/// Counting looks at every book, for some of them at the files, too: not on the threads that answer the requests.
async fn check_reply(app: Arc<App>) -> Reply {
    let status = tokio::task::spawn_blocking(move || app.health.status(&app))
        .await
        .unwrap_or_default();
    json_reply(status)
}

/// `POST /api/library/check {on}` – start the check of the library (books that are not checked yet or changed)
/// or stop a running one (admins).
pub async fn check_run(app: Arc<App>, req: Req, _: HashMap<String, String>) -> Reply {
    let Some(on) = req.get("on").as_bool() else {
        return error(400, t("on muss true oder false sein", &[]));
    };
    if on {
        if app.health.start(&app) {
            text::info("Bibliothek", &t("Bibliotheks-Check gestartet", &[]));
        }
    } else {
        app.health.stop();
        app.autofix.stop();
        app.renamer.stop(&app);
        app.enricher.stop(&app);
        app.mover.stop(&app);
    }
    app.audit(
        &req.user_name(),
        &req.ip,
        if on { "library_check" } else { "library_check_stop" },
        "",
    );
    check_reply(app).await
}

/// `GET /api/library/ratings` – how many books have an Audible rating, and the progress of fetching them (admins).
pub async fn ratings_status(app: Arc<App>, _: Req, _: HashMap<String, String>) -> Reply {
    json_reply(app.ratings.status(&app))
}

/// `POST /api/library/ratings {on}` – fetch Audible's ratings of the library's books in the background (the ones
/// missing or older than a month), or stop a running fetch (admins).
pub async fn ratings_run(app: Arc<App>, req: Req, _: HashMap<String, String>) -> Reply {
    let Some(on) = req.get("on").as_bool() else {
        return error(400, t("on muss true oder false sein", &[]));
    };
    if on {
        if app.ratings.start(&app) {
            text::info("Bibliothek", &t("Audible-Daten werden abgefragt (im Hintergrund)", &[]));
        }
    } else {
        app.ratings.stop();
    }
    app.audit(
        &req.user_name(),
        &req.ip,
        if on { "library_ratings" } else { "library_ratings_stop" },
        "",
    );
    json_reply(app.ratings.status(&app))
}

/// `PUT /api/library/cover?path=<book folder>` – the picture of a book from the body (JPEG or PNG, up to 15 MB; admins):
/// as `cover.jpg`/`cover.png` in its folder and inside the M4B, the other tags stay. For books nobody offers a
/// cover for. The path, the name and the book's place in the library are not touched.
pub async fn put_cover(app: Arc<App>, mut req: Req, _: HashMap<String, String>) -> Reply {
    use http_body_util::{BodyExt, Limited};
    let rel = req.query.get("path").cloned().unwrap_or_default();
    let folder = match library_path(&app, &rel) {
        Ok(f) => f,
        Err(r) => return r,
    };
    if req.length as u64 > MAX_COVER {
        return error(413, t("Bild zu groß (höchstens 15 MB)", &[]));
    }
    let Some(body) = req.raw.take() else {
        return error(411, t("Ungültige Länge", &[]));
    };
    let (user, ip) = (req.user_name(), req.ip.clone());
    drop(req); // the request (not Sync) must not live across the await
    let read = tokio::time::timeout(
        std::time::Duration::from_secs(60),
        Limited::new(body, MAX_COVER as usize).collect(),
    )
    .await;
    let data = match read {
        Ok(Ok(c)) => c.to_bytes().to_vec(),
        Ok(Err(_)) => return error(413, t("Bild zu groß (höchstens 15 MB)", &[])),
        Err(_) => return error(408, t("Anfrage zu langsam", &[])),
    };
    let Some(ctype) = media::image_type(&data) else {
        return error(400, t("Das ist kein JPEG- oder PNG-Bild", &[]));
    };
    let (a, r) = (app.clone(), rel.clone());
    let done = tokio::task::spawn_blocking(move || set_cover(&a, &r, &folder, data, ctype))
        .await
        .unwrap_or_else(|_| Err("intern".to_string()));
    match done {
        Ok(()) => {
            app.audit(&user, &ip, "library_cover", &rel);
            json_reply(json!({"ok": true}))
        }
        Err(e) => error(500, e),
    }
}

fn set_cover(app: &Arc<App>, rel: &str, folder: &Path, data: Vec<u8>, ctype: &str) -> Result<(), String> {
    let name = if ctype == "image/png" { "cover.png" } else { "cover.jpg" };
    let before = app.library.times_before(rel);
    // one cover file: the other kind would win or confuse a media server
    for other in COVER_FILES.iter().filter(|f| **f != name && f.starts_with("cover.")) {
        let _ = std::fs::remove_file(folder.join(other));
    }
    std::fs::write(folder.join(name), &data).map_err(|e| e.to_string())?;
    // inside the M4B too (a single one): Plex and the players read it from there
    let audio = media::collect_audio(folder);
    if let [file] = audio.as_slice()
        && file.to_lowercase().ends_with(".m4b")
    {
        crate::tagger::set_cover(&folder.join(file), data)?;
    }
    app.library.put_back_times(rel, before);
    app.library.refresh(rel);
    app.health.recheck(app, rel);
    // an own picture: this is the admin's own work (a recording or a conference nobody sells, a cover made by hand).
    // The picture stays, and the book is not matched, completed or flagged by itself – nothing replaces it later
    app.health.settle(&app.db, rel, &crate::health::SETTLEABLE, "cover");
    // Audiobookshelf would keep showing its copies of the old picture
    app.abs.cover_changed(rel, name);
    app.plex.cover_changed(rel, name);
    crate::mediaservers::request_scans(app);
    Ok(())
}

/// `POST /api/library/settle {paths, task, undo}` – the admin says "fine as it is" about books: no match, no details and
/// no length finding is shown for them any more and the automatic matching leaves them alone; under the task "chapters"
/// it is only about the names of the chapters, under "folders" only about where the folder is, without a task about
/// everything. `undo` takes the decision back. Decided by hand, it stays – also when the files change. Admins.
pub async fn settle(app: Arc<App>, req: Req, _: HashMap<String, String>) -> Reply {
    let undo = req.get("undo") == &Value::Bool(true);
    let paths: Vec<String> = req
        .get("paths")
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|p| p.as_str().map(str::to_string))
                .take(5000)
                .collect()
        })
        .unwrap_or_default();
    if paths.is_empty() {
        return error(400, t("Ungültige Daten", &[]));
    }
    // said under a task it is about that task; without one (the menu of a book) about everything
    let task = req.str("task");
    if !matches!(
        task.as_str(),
        "" | "chapters" | "folders" | "details" | "match" | "lowrated"
    ) {
        return error(400, t("Ungültige Daten", &[]));
    }
    let mut changed = 0;
    for rel in paths.iter().filter(|p| app.library.entry(p).is_some()) {
        if undo {
            app.health.unsettle(&app.db, rel);
        } else {
            if !matches!(task.as_str(), "chapters" | "folders") {
                app.health.settle(&app.db, rel, &crate::health::SETTLEABLE, "admin");
            }
            if task.is_empty() || task == "chapters" {
                app.health.settle_chapters(&app.db, rel);
            }
            if task.is_empty() || task == "folders" {
                app.health.settle_folder(&app.db, rel);
            }
        }
        changed += 1;
    }
    app.audit(
        &req.user_name(),
        &req.ip,
        if undo { "library_unsettled" } else { "library_settled" },
        &format!("{changed}"),
    );
    json_reply(json!({"ok": true, "changed": changed}))
}

/// The books a finding names (their paths), as the page shows a library book – so it can open them.
fn clash_books(app: &App, paths: &Value) -> Value {
    let books = paths.as_array().into_iter().flatten().filter_map(Value::as_str);
    books.filter_map(|p| app.library.entry(p)).collect()
}

/// `POST /api/library/enrich {path, apply}` – what the book lacks that Hörwerk is sure about (the edition is known by
/// its ASIN, or title, author and length fit closely): without `apply` only the list, with it the gaps are filled
/// (year, narrators, publisher, series, description, cover …; nothing that is there is changed). Admins.
pub async fn enrich(app: Arc<App>, req: Req, _: HashMap<String, String>) -> Reply {
    let rel = req.str("path");
    if rel.is_empty() {
        return error(400, t("Kein Hörbuch angegeben", &[]));
    }
    if let Err(r) = library_path(&app, &rel) {
        return r;
    }
    let apply = req.get("apply") != &Value::Bool(false);
    // the admin took over a proposed edition (its ASIN or id)
    let pick = req.str("pick");
    let (a, r) = (app.clone(), rel.clone());
    let done = tokio::task::spawn_blocking(move || {
        if apply && !pick.is_empty() {
            crate::enrich::apply_pick(&a, &r, &pick, true).map(|n| json!({"added": n}))
        } else if apply {
            crate::enrich::apply(&a, &r, true).map(|n| json!({"added": n}))
        } else {
            // with why the book is on the tidy-up lists: "nothing to add" alone does not say why it is there
            crate::enrich::plan(&a, &r).map(|mut v| {
                let runtimes = a.ratings.runtimes();
                let shared = a.health.clashes(&runtimes, a.library.asin_clashes());
                let why = a.health.why(&r, &runtimes, &shared);
                v["findings"] = why["findings"].clone();
                v["runtime"] = why["runtime"].clone();
                v["clash"] = clash_books(&a, &why["clash"]);
                // what the book is called, not what its folder is (a second copy, a loose book)
                v["title"] = a.library.entry(&r).map_or(Value::Null, |e| e["title"].clone());
                v
            })
        }
    })
    .await
    .unwrap_or_else(|_| Err("intern".to_string()));
    match done {
        Ok(v) => {
            if apply && v["added"].as_u64().unwrap_or(0) > 0 {
                app.audit(&req.user_name(), &req.ip, "library_enrich", &rel);
            }
            json_reply(v)
        }
        Err(e) => error(502, e),
    }
}

/// `POST /api/library/enrich/batch {items: [{path, pick?}]}` – the missing details of many books added on the server,
/// one after the other (admins): from the sure edition, or from the one the admin took over (`pick`). It goes on when
/// the page is closed, and the tidy-up tiles show how far it is.
pub async fn enrich_batch(app: Arc<App>, req: Req, _: HashMap<String, String>) -> Reply {
    if let Some(busy) = moving(&app) {
        return busy;
    }
    let Some(list) = req.get("items").as_array().filter(|l| !l.is_empty()) else {
        return error(400, t("Kein Hörbuch angegeben", &[]));
    };
    let mut picks: Vec<(&str, String)> = Vec::new();
    for v in list {
        let (Some(path), pick) = (v["path"].as_str(), &v["pick"]) else {
            return error(400, t("Kein Hörbuch angegeben", &[]));
        };
        let pick = match pick {
            Value::Null => "",
            Value::String(s) if s.len() <= 64 => s.as_str(),
            _ => return error(400, t("Ungültiger Vorschlag", &[])),
        };
        picks.push((path, pick.to_string()));
    }
    let rels: Vec<&str> = picks.iter().map(|(p, _)| *p).collect();
    let (found, failed) = match batch_books(&app, &rels, false) {
        Ok(x) => x,
        Err(r) => return r,
    };
    let items = picks
        .iter()
        .filter(|(p, _)| found.iter().any(|(f, _)| f == p))
        .map(|(p, pick)| crate::batch::Item {
            path: p.to_string(),
            pick: pick.clone(),
            tries: 0,
        })
        .collect();
    let n = app.enricher.add(&app, items);
    app.audit(&req.user_name(), &req.ip, "library_enrich", &n.to_string());
    json_reply(json!({"added": n, "failed": failed, "enrich": app.enricher.status()}))
}

/// `POST /api/library/delete {paths}` – several books at once (admins): each goes as `DELETE /api/library/book`
/// does (moved to `_ersetzt` or deleted, as set), the library is read once at the end.
pub async fn delete_books(app: Arc<App>, req: Req, _: HashMap<String, String>) -> Reply {
    let paths: Vec<String> = req.get("paths").as_array().map_or_else(Vec::new, |a| {
        a.iter()
            .filter_map(|p| p.as_str().map(str::to_string))
            .take(2000)
            .collect()
    });
    if paths.is_empty() {
        return error(400, t("Kein Hörbuch angegeben", &[]));
    }
    let a = app.clone();
    let (deleted, failed, gone) = tokio::task::spawn_blocking(move || {
        let (mut deleted, mut failed, mut gone) = (Vec::new(), Vec::new(), Vec::new());
        for rel in paths {
            match a.pipeline.delete_from_library(&a, &rel) {
                Ok(shown) => deleted.push(shown),
                // not there any more (removed by hand, by another tool, by an earlier click): nothing to delete – the
                // list was only out of date, which is put right below
                Err(_) if std::fs::symlink_metadata(a.library.root.join(rel.trim_start_matches('/'))).is_err() => {
                    gone.push(rel);
                }
                Err(e) => failed.push(json!({"path": rel, "error": e.to_string()})),
            }
        }
        if !deleted.is_empty() || !gone.is_empty() {
            let _ = a.library.scan();
            // files out of a book's folder (a copy, leftovers): the book is looked at again at once – also when the
            // files were gone already, or the old result would stay in the list
            let mut folders: Vec<String> = deleted
                .iter()
                .chain(&gone)
                .filter_map(|d: &String| d.rsplit_once('/').map(|(f, _)| f.to_string()))
                .filter(|f| a.library.entry(f).is_some())
                .collect();
            folders.sort();
            folders.dedup();
            for f in folders {
                a.health.recheck(&a, &f);
            }
        }
        (deleted, failed, gone.len())
    })
    .await
    .unwrap_or_default();
    for shown in &deleted {
        app.audit(&req.user_name(), &req.ip, "library_deleted", shown);
    }
    json_reply(json!({"deleted": deleted.len(), "failed": failed, "gone": gone}))
}

/// The reconciliation with Audiobookshelf: its entries whose folder is gone (shown as "missing" there), each with
/// the book that replaced it, and the books of the library it does not show at all.
pub async fn abs_orphans(app: Arc<App>, _: Req, _: HashMap<String, String>) -> Reply {
    let a = app.clone();
    let res = tokio::task::spawn_blocking(move || a.abs.reconcile(&a.library.root, &a.library.entries()))
        .await
        .expect("worker thread");
    match res {
        Ok(v) => json_reply(v),
        Err(e) => error(502, e.message),
    }
}

/// Have Audiobookshelf read its library again now (instead of waiting for its own schedule).
pub async fn abs_scan(app: Arc<App>, _: Req, _: HashMap<String, String>) -> Reply {
    if !app.abs.configured() {
        return error(400, t("Audiobookshelf ist noch nicht eingerichtet", &[]));
    }
    let a = app.clone();
    match tokio::task::spawn_blocking(move || a.abs.scan_now())
        .await
        .expect("worker thread")
    {
        None => json_reply(json!({"ok": true})),
        Some(e) => error(502, e),
    }
}

/// Remove the chosen orphaned entries from Audiobookshelf (only the entry – no file is touched; only what is still
/// orphaned when asked).
pub async fn abs_orphans_remove(app: Arc<App>, req: Req, _: HashMap<String, String>) -> Reply {
    let ids: Vec<String> = req
        .get("ids")
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|v| v.as_str().map(str::to_string))
        .take(5000)
        .collect();
    if ids.is_empty() {
        return error(400, t("Ungültige Daten", &[]));
    }
    let a = app.clone();
    let res = tokio::task::spawn_blocking(move || a.abs.remove_orphans(&a.library.root, &a.library.entries(), &ids))
        .await
        .expect("worker thread");
    match res {
        Ok(n) => json_reply(json!({"ok": true, "removed": n})),
        Err(e) => error(502, e.message),
    }
}
