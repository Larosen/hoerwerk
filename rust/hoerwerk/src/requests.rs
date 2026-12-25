//! Book requests: a user asks for a book, Hörwerk searches, downloads and files it.
//!
//!     pending ──approve──▶ searching ──grab──▶ downloading ──SABnzbd done──▶ processing ──filed──▶ available
//!        │                    ▲   (nothing found: again every few hours)             │
//!        └──decline──▶ declined   └──── download failed / import didn't fit: release blocked, next one ◀┘

use std::collections::{BTreeMap, HashSet};
use std::sync::{Arc, Mutex};

use rand::Rng;
use rusqlite::OptionalExtension;
use serde_json::{Map, Value, json};

use crate::app::App;
use crate::db::compact;
use crate::notify::About;
use crate::releases;
use crate::text::{self, now, t};
use crate::usenet::UsenetError;
use crate::words::match_words;

/// Finished in SABnzbd but no import after this long: it did not reach the inbox.
const INBOX_TIMEOUT: f64 = 6.0 * 3600.0;
pub const OPEN: [&str; 4] = ["pending", "searching", "downloading", "processing"];
const BOOK_KEYS: [&str; 19] = [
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
    "url",
    "source",
    "region",
    "isbn",
    "language",
    "format_type",
    "id",
    "genres",
    "series_asin",
];
const MAX_ATTEMPTS: i64 = 5;
const DOWNLOAD_TIMEOUT: f64 = 2.0 * 86400.0;
pub(crate) const SERIES_MAX: usize = 60;
const ROW_KEYS: [&str; 8] = [
    "id", "user_id", "user", "book", "book_key", "status", "created", "updated",
];

#[derive(Debug)]
pub struct RequestError {
    pub message: String,
    pub status: u16,
}

fn err<T>(message: String, status: u16) -> Result<T, RequestError> {
    Err(RequestError { message, status })
}

type Res<T> = Result<T, RequestError>;

pub fn book_key(book: &Value) -> String {
    if let Some(a) = book["asin"].as_str().filter(|a| !a.is_empty()) {
        return format!("asin:{}", a.to_uppercase());
    }
    let first = book["authors"]
        .as_array()
        .and_then(|a| a.first())
        .and_then(Value::as_str)
        .unwrap_or("");
    format!(
        "book:{}|{}",
        match_words(book["title"].as_str().unwrap_or("")).join(" "),
        releases::surname(first)
    )
}

fn empty(v: &Value) -> bool {
    match v {
        Value::Null => true,
        Value::String(s) => s.is_empty(),
        Value::Array(a) => a.is_empty(),
        _ => false,
    }
}

fn text_of(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

fn cut(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

fn is_admin(user: &Value) -> bool {
    user["role"] == "admin"
}

fn perm(user: &Value, p: &str) -> bool {
    user["perms"][p].as_bool().unwrap_or(false)
}

pub fn sees_all(user: &Value) -> bool {
    is_admin(user) || perm(user, "see_all_requests")
}

pub fn may_search(user: &Value) -> bool {
    is_admin(user) || perm(user, "interactive_search")
}

fn auto_approve(user: &Value) -> bool {
    is_admin(user) || perm(user, "auto_approve")
}

/// Only what the shops tell about a book, cut to size; title and author are required.
/// "M4B · 64 kbit/s" of the book that is there.
fn quality_label(have: &Value) -> String {
    let format = text_of(&have["format"]).to_uppercase();
    match have["kbps"].as_i64() {
        Some(k) if !format.is_empty() => format!("{format} · {k} kbit/s"),
        Some(k) => format!("{k} kbit/s"),
        None => format,
    }
}

pub fn clean(book: &Value) -> Res<Value> {
    let Some(obj) = book.as_object() else {
        return err(t("Ungültige Daten", &[]), 400);
    };
    let mut c: Map<String, Value> = BOOK_KEYS
        .iter()
        .filter_map(|k| obj.get(*k).filter(|v| !empty(v)).map(|v| (k.to_string(), v.clone())))
        .collect();
    c.insert(
        "title".into(),
        json!(cut(text_of(c.get("title").unwrap_or(&Value::Null)).trim(), 300)),
    );
    let authors: Vec<Value> = match c.get("authors") {
        Some(Value::Array(a)) => a.iter().take(5).map(|x| json!(cut(&text_of(x), 120))).collect(),
        Some(Value::String(s)) => vec![json!(cut(s.trim(), 120))], // one name, not its letters
        _ => Vec::new(),
    };
    c.insert("authors".into(), json!(authors));
    if c["title"].as_str().unwrap_or("").is_empty() || authors.is_empty() {
        return err(t("Titel und Autor fehlen", &[]), 400);
    }
    if let Some(a) = c.get("asin").filter(|v| !empty(v)) {
        let a = cut(&text_of(a).to_uppercase(), 20);
        if !a.chars().all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_') {
            return err(t("Ungültige ASIN", &[]), 400);
        }
        c.insert("asin".into(), json!(a));
    }
    if let Some(m) = c.get("runtime_min")
        && !m.as_f64().is_some_and(|m| (0.0..=525_600.0).contains(&m))
    {
        return err(t("Ungültige Laufzeit", &[]), 400);
    }
    for k in ["series", "series_position", "series_asin", "language", "region"] {
        if let Some(v) = c.get(k).filter(|v| !v.is_null()) {
            let v = cut(&text_of(v), 200);
            c.insert(k.into(), json!(v));
        }
    }
    for k in ["cover_url", "url"] {
        if c.get(k).is_some_and(|v| !text_of(v).starts_with("https://")) {
            c.remove(k);
        }
    }
    Ok(Value::Object(c))
}

/// (judged releases, queries asked, errors)
/// (judged releases, queries asked, errors, indexers resting until midnight)
type Found = (Vec<Value>, Vec<String>, Vec<String>, Vec<String>);

/// What deleting an account takes along (see `Requests::purge_plan`).
#[derive(Default)]
pub struct PurgePlan {
    pub requests: Vec<Value>,
    /// library folders (relative) of the books that may go with them
    pub files: Vec<String>,
    /// books that stay because somebody else asked for them too
    pub shared: usize,
}

pub struct Requests {
    lock: Mutex<()>,
    busy: Mutex<HashSet<i64>>,
    /// requests whose download is being sent to SABnzbd right now
    sending: Mutex<HashSet<i64>>,
}

impl Default for Requests {
    fn default() -> Self {
        Self::new()
    }
}

impl Requests {
    pub fn new() -> Self {
        Requests {
            lock: Mutex::new(()),
            busy: Mutex::new(HashSet::new()),
            sending: Mutex::new(HashSet::new()),
        }
    }

    // -- storage -------------------------------------------------------------------------------
    fn row(app: &App, r: &rusqlite::Row) -> rusqlite::Result<Value> {
        let data: Value =
            serde_json::from_str(&r.get::<_, Option<String>>("data")?.unwrap_or_default()).unwrap_or(json!({}));
        let uid: Option<i64> = r.get("user_id")?;
        let mut out = data.as_object().cloned().unwrap_or_default();
        out.insert("id".into(), json!(r.get::<_, i64>("id")?));
        out.insert("user_id".into(), json!(uid));
        out.insert("_uid".into(), json!(uid));
        out.insert(
            "book".into(),
            serde_json::from_str(&r.get::<_, String>("book")?).unwrap_or(json!({})),
        );
        out.insert("book_key".into(), json!(r.get::<_, String>("book_key")?));
        out.insert("status".into(), json!(r.get::<_, String>("status")?));
        out.insert("created".into(), json!(r.get::<_, f64>("created")?));
        out.insert("updated".into(), json!(r.get::<_, f64>("updated")?));
        let _ = app;
        Ok(Value::Object(out))
    }

    /// Fill in the requester's name (outside the database lock).
    fn named(app: &App, mut v: Value) -> Value {
        let uid = v["_uid"].as_i64();
        let name = uid
            .filter(|u| *u != 0)
            .and_then(|u| app.accounts.get(&app.db, u))
            .and_then(|u| u["name"].as_str().map(str::to_string));
        if let Some(o) = v.as_object_mut() {
            o.remove("_uid");
            o.insert("user".into(), json!(name.unwrap_or_else(|| "–".into())));
        }
        v
    }

    fn query(app: &App, sql: &str, params: &[&dyn rusqlite::ToSql]) -> Vec<Value> {
        let rows: Vec<Value> = {
            let c = app.db.lock();
            let Ok(mut st) = c.prepare(sql) else { return Vec::new() };
            st.query_map(params, |r| Self::row(app, r))
                .map(|it| it.filter_map(Result::ok).collect())
                .unwrap_or_default()
        };
        rows.into_iter().map(|v| Self::named(app, v)).collect()
    }

    pub fn get(&self, app: &App, rid: i64) -> Option<Value> {
        let v = app
            .db
            .lock()
            .query_row("SELECT * FROM requests WHERE id=?", [rid], |r| Self::row(app, r))
            .optional()
            .ok()
            .flatten()?;
        Some(Self::named(app, v))
    }

    /// The one way to change a stored request: read, change and write back in one step under the database lock, so
    /// nothing that happened meanwhile (a decline, a blocked release, a delete) is undone by a snapshot taken before
    /// minutes of network work. `change` sees the row as it is now – its status too – and answers with the new status
    /// (None: as it is) and a history note ("" for none), or None to leave the row alone. It must not ask the network
    /// or the database. Returns the changed request.
    fn update(
        &self,
        app: &App,
        rid: i64,
        change: impl FnOnce(&mut Value) -> Option<(Option<&'static str>, String)>,
    ) -> Option<Value> {
        {
            let c = app.db.lock();
            let mut req = c
                .query_row("SELECT * FROM requests WHERE id=?", [rid], |r| Self::row(app, r))
                .optional()
                .ok()
                .flatten()?;
            let before = text_of(&req["status"]);
            let (status, note) = change(&mut req)?;
            let status = status.map(str::to_string).unwrap_or_else(|| before.clone());
            let mut data: Map<String, Value> = req
                .as_object()
                .map(|o| {
                    o.iter()
                        .filter(|(k, _)| !ROW_KEYS.contains(&k.as_str()) && *k != "_uid")
                        .map(|(k, v)| (k.clone(), v.clone()))
                        .collect()
                })
                .unwrap_or_default();
            if !note.is_empty() {
                let mut hist: Vec<Value> = data
                    .get("history")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                let skip = hist.len().saturating_sub(29);
                hist.drain(..skip);
                hist.push(json!({"time": now(), "text": note}));
                data.insert("history".into(), json!(hist));
            }
            // when the book arrived in the library (the request's "found" time; later changes keep it)
            if status == "available" && before != "available" {
                data.insert("done".into(), json!(now()));
            }
            let _ = c.execute(
                "UPDATE requests SET status=?, updated=?, data=? WHERE id=?",
                rusqlite::params![status, now(), compact(&Value::Object(data)), rid],
            );
        }
        self.get(app, rid)
    }

    /// Delete the request and return it as it was at that moment (a download sent meanwhile is in it).
    fn take(&self, app: &App, rid: i64) -> Option<Value> {
        let c = app.db.lock();
        let req = c
            .query_row("SELECT * FROM requests WHERE id=?", [rid], |r| Self::row(app, r))
            .optional()
            .ok()
            .flatten()?;
        let _ = c.execute("DELETE FROM requests WHERE id=?", [rid]);
        Some(req)
    }

    // -- rights and quota -----------------------------------------------------------------------
    pub fn can_see(user: &Value, req: &Value) -> bool {
        sees_all(user) || req["user_id"] == user["id"]
    }

    pub fn quota(&self, app: &App, user: &Value) -> Value {
        if is_admin(user) || user["quota"] == crate::accounts::UNLIMITED {
            return json!({"limit": null, "used": 0, "left": null});
        }
        let limit = user["quota"].as_i64().unwrap_or_else(|| {
            app.settings()
                .get("request_quota")
                .and_then(|v| v.as_i64().or_else(|| v.as_f64().map(|f| f as i64)))
                .unwrap_or(5)
        });
        // the volumes of a series request count once; what arrived and was taken off the list is in the ledger
        let month = text::local_month_start(now());
        let uid = user["id"].as_i64();
        let mut counted: HashSet<String> = {
            let c = app.db.lock();
            c.prepare(
                "SELECT COALESCE(json_extract(data, '$.group.id'), 'r' || id) FROM requests \
                 WHERE user_id=? AND created>=? AND status<>'declined'",
            )
            .and_then(|mut st| {
                st.query_map(rusqlite::params![uid, month], |r| r.get::<_, String>(0))
                    .map(|it| it.filter_map(Result::ok).collect())
            })
            .unwrap_or_default()
        };
        counted.extend(Self::ledger(app, uid.unwrap_or(0), month));
        let used = counted.len() as i64;
        json!({"limit": limit, "used": used, "left": (limit - used).max(0)})
    }

    /// What arrived this month and was deleted from the list since (kv, one entry per account and month).
    fn ledger(app: &App, uid: i64, month: f64) -> Vec<String> {
        let stored = app.db.get(&format!("quota_ledger:{uid}")).unwrap_or_default();
        if stored["month"].as_f64() != Some(month) {
            return Vec::new();
        }
        stored["counted"]
            .as_array()
            .into_iter()
            .flatten()
            .map(text_of)
            .collect()
    }

    /// A deleted request whose book arrived still counts for the month it was asked in.
    fn keep_counted(&self, app: &App, gone: &Value) {
        let month = text::local_month_start(now());
        let (Some(uid), Some(created)) = (gone["user_id"].as_i64(), gone["created"].as_f64()) else {
            return;
        };
        if gone["status"] != "available" || created < month {
            return;
        }
        let entry = match gone["group"]["id"].as_str() {
            Some(g) => g.to_string(),
            None => format!("r{}", gone["id"]),
        };
        let _g = self.lock.lock().unwrap_or_else(|p| p.into_inner());
        let mut counted = Self::ledger(app, uid, month);
        if !counted.contains(&entry) {
            counted.push(entry);
            let _ = app.db.put(
                &format!("quota_ledger:{uid}"),
                &json!({"month": month, "counted": counted}),
            );
        }
    }

    pub fn list(&self, app: &App, user: &Value, everyone: bool) -> Vec<Value> {
        if everyone && sees_all(user) {
            Self::query(app, "SELECT * FROM requests ORDER BY created DESC LIMIT 500", &[])
        } else {
            let uid = user["id"].as_i64();
            Self::query(
                app,
                "SELECT * FROM requests WHERE user_id=? ORDER BY created DESC LIMIT 500",
                &[&uid],
            )
        }
    }

    /// Book key -> status of its newest request (for "requested" marks in Entdecken and the search).
    pub fn status_by_key(&self, app: &App) -> Map<String, Value> {
        let c = app.db.lock();
        let mut out = Map::new();
        if let Ok(mut st) = c.prepare("SELECT book_key, status FROM requests ORDER BY created") {
            for (k, s) in st
                .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
                .into_iter()
                .flatten()
                .flatten()
            {
                out.insert(k, json!(s));
            }
        }
        out
    }

    pub fn pending_count(&self, app: &App) -> i64 {
        app.db
            .lock()
            .query_row("SELECT COUNT(*) FROM requests WHERE status='pending'", [], |r| r.get(0))
            .unwrap_or(0)
    }

    // -- create / decide ------------------------------------------------------------------------
    fn owned(app: &App, book: &Value) -> bool {
        let asin = book["asin"].as_str().unwrap_or("").to_uppercase();
        if !asin.is_empty()
            && app
                .library
                .entries()
                .iter()
                .any(|e| e["asin"].as_str() == Some(asin.as_str()))
        {
            return true;
        }
        !app.library.find(book).is_empty()
    }

    fn is_open(c: &rusqlite::Connection, key: &str) -> bool {
        c.query_row(
            "SELECT 1 FROM requests WHERE book_key=? AND status IN (?,?,?,?)",
            rusqlite::params![key, OPEN[0], OPEN[1], OPEN[2], OPEN[3]],
            |_| Ok(()),
        )
        .optional()
        .ok()
        .flatten()
        .is_some()
    }

    fn check_quota(&self, app: &App, user: &Value) -> Res<()> {
        let q = self.quota(app, user);
        if let Some(limit) = q["limit"].as_i64()
            && q["left"].as_i64().unwrap_or(0) <= 0
        {
            return err(
                match limit {
                    1 => t("Monatslimit erreicht (1 Anfrage)", &[]),
                    n => t("Monatslimit erreicht ({n} Anfragen)", &[("n", &n.to_string())]),
                },
                429,
            );
        }
        Ok(())
    }

    pub fn create(&self, app: &Arc<App>, user: &Value, book: &Value) -> Res<Value> {
        let clean = clean(book)?;
        if Self::owned(app, &clean) {
            return err(t("Das Hörbuch ist schon in der Bibliothek", &[]), 409);
        }
        let key = book_key(&clean);
        let ts = now();
        let name = text_of(&user["name"]);
        let (rid, status) = {
            let _g = self.lock.lock().unwrap_or_else(|p| p.into_inner());
            if Self::is_open(&app.db.lock(), &key) {
                return err(t("Das Hörbuch ist schon angefragt", &[]), 409);
            }
            self.check_quota(app, user)?;
            let status = if auto_approve(user) { "searching" } else { "pending" };
            let data = json!({"history": [{"time": ts, "text": t("Angefragt von {name}", &[("name", &name)])}], "blocked": [], "attempts": 0});
            let c = app.db.lock();
            c.execute(
                "INSERT INTO requests(user_id, book_key, book, status, created, updated, data) VALUES(?,?,?,?,?,?,?)",
                rusqlite::params![
                    user["id"].as_i64(),
                    key,
                    compact(&clean),
                    status,
                    ts,
                    ts,
                    compact(&data)
                ],
            )
            .map_err(|e| RequestError {
                message: e.to_string(),
                status: 500,
            })?;
            (c.last_insert_rowid(), status)
        };
        let req = self.get(app, rid).unwrap_or(Value::Null);
        text::info(
            "Anfragen",
            &t(
                "Anfrage: „{title}“ von {name}",
                &[("title", clean["title"].as_str().unwrap_or("")), ("name", &name)],
            ),
        );
        if status == "pending" {
            app.notifier.send_about(
                "request_new",
                &t("Neue Buchanfrage", &[]),
                &format!("{name}: {}", label(&req)),
                None,
                About::Request(rid),
            );
        } else {
            search_soon(app, vec![rid]);
        }
        Ok(req)
    }

    /// Look again for a book that is there: a better release replaces it. The search runs like a request –
    /// automatically it takes only a clearly better release, in the release window any pick counts.
    pub fn create_upgrade(&self, app: &Arc<App>, user: &Value, rel: &str) -> Res<Value> {
        let Some(entry) = app
            .library
            .entries()
            .into_iter()
            .find(|e| e["path"].as_str() == Some(rel))
        else {
            return err(t("Nicht in der Bibliothek", &[]), 404);
        };
        let mut book = json!({});
        for k in ["title", "authors", "narrators", "series", "series_position", "asin"] {
            book[k] = entry[k].clone();
        }
        let asin = text_of(&entry["asin"]);
        let region = app
            .settings()
            .get("ab_region")
            .and_then(Value::as_str)
            .unwrap_or("de")
            .to_string();
        if !asin.is_empty()
            && let Ok(full) = app.providers.client.product(&asin, &region)
        {
            book = full; // runtime, narrators and release date: for the bitrate and the right edition
        }
        let clean = clean(&book)?;
        let key = format!("upgrade:{}", book_key(&clean));
        let mut have = crate::pipeline::Pipeline::quality_of(&app.pipeline.library.join(rel));
        if have.is_object() {
            have["format"] = entry["format"].clone();
        }
        let ts = now();
        let name = text_of(&user["name"]);
        let rid = {
            let _g = self.lock.lock().unwrap_or_else(|p| p.into_inner());
            if Self::is_open(&app.db.lock(), &key) {
                return err(
                    t("Für dieses Hörbuch wird schon ein besseres Release gesucht", &[]),
                    409,
                );
            }
            let data = json!({"history": [{"time": ts, "text": t("Besseres Release gesucht von {name}", &[("name", &name)])}],
                              "blocked": [], "attempts": 0, "upgrade": {"path": rel, "have": have}});
            let c = app.db.lock();
            c.execute(
                "INSERT INTO requests(user_id, book_key, book, status, created, updated, data) VALUES(?,?,?,?,?,?,?)",
                rusqlite::params![
                    user["id"].as_i64(),
                    key,
                    compact(&clean),
                    "searching",
                    ts,
                    ts,
                    compact(&data)
                ],
            )
            .map_err(|e| RequestError {
                message: e.to_string(),
                status: 500,
            })?;
            c.last_insert_rowid()
        };
        text::info(
            "Anfragen",
            &t(
                "Besseres Release gesucht: „{title}“ ({path})",
                &[("title", clean["title"].as_str().unwrap_or("")), ("path", rel)],
            ),
        );
        search_soon(app, vec![rid]);
        Ok(self.get(app, rid).unwrap_or(Value::Null))
    }

    /// Several volumes of one series as one request: one group, counted once, decided together.
    /// Several books as one request: the volumes of a series, or works of an author or narrator
    /// (`series.kind` = "author" | "narrator", `series.title` = the name). They count once for the monthly limit.
    pub fn create_series(&self, app: &Arc<App>, user: &Value, series: &Value, books: &Value) -> Res<Value> {
        let kind = match series["kind"].as_str() {
            Some("author") => "author",
            Some("narrator") => "narrator",
            _ => "series",
        };
        let (Some(_), Some(list)) = (series.as_object(), books.as_array().filter(|b| !b.is_empty())) else {
            return err(t("Bitte mindestens einen Band auswählen", &[]), 400);
        };
        if list.len() > SERIES_MAX {
            return err(
                t("Höchstens {n} Bände auf einmal", &[("n", &SERIES_MAX.to_string())]),
                400,
            );
        }
        let mut title: String = cut(
            &text_of(&series["title"])
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" "),
            200,
        );
        let cleaned: Vec<Value> = list.iter().map(clean).collect::<Res<_>>()?;
        if title.is_empty() {
            title = cleaned[0]["series"]
                .as_str()
                .filter(|s| !s.is_empty())
                .unwrap_or(cleaned[0]["title"].as_str().unwrap_or(""))
                .to_string();
        }
        let ts = now();
        let mut b = [0u8; 4];
        rand::rng().fill_bytes(&mut b);
        let asin = cut(&text_of(&series["asin"]), 20);
        let mut group = json!({"id": format!("g{}-{}-{}", (ts * 1000.0) as i64, text_of(&user["id"]), hex::encode(b)), "title": title,
                               "asin": if asin.is_empty() { Value::Null } else { json!(asin) }});
        if kind != "series" {
            group["kind"] = json!(kind);
        }
        let mut skipped: Vec<String> = Vec::new();
        let mut todo = Vec::new();
        for mut b in cleaned {
            if kind == "series" && empty(&b["series"]) {
                b["series"] = json!(title);
            }
            if Self::owned(app, &b) {
                skipped.push(text_of(&b["title"]));
            } else {
                todo.push(b);
            }
        }
        let name = text_of(&user["name"]);
        let (ids, status, fresh_first) = {
            let _g = self.lock.lock().unwrap_or_else(|p| p.into_inner());
            let mut fresh: Vec<(String, Value)> = Vec::new();
            let mut keys = HashSet::new();
            for b in todo {
                let key = book_key(&b);
                if keys.contains(&key) || Self::is_open(&app.db.lock(), &key) {
                    skipped.push(text_of(&b["title"]));
                    continue;
                }
                keys.insert(key.clone());
                fresh.push((key, b));
            }
            if fresh.is_empty() {
                return err(
                    if kind == "series" {
                        t("Alle ausgewählten Bände sind schon da oder angefragt", &[])
                    } else {
                        t("Alle ausgewählten Hörbücher sind schon da oder angefragt", &[])
                    },
                    409,
                );
            }
            self.check_quota(app, user)?;
            let status = if auto_approve(user) { "searching" } else { "pending" };
            group["count"] = json!(fresh.len());
            let mut c = app.db.lock();
            let tx = c.transaction().map_err(|e| RequestError {
                message: e.to_string(),
                status: 500,
            })?;
            let mut ids = Vec::new();
            for (key, b) in &fresh {
                let why = match kind {
                    "author" => t(
                        "Angefragt von {name} (Hörbücher von {person})",
                        &[("name", &name), ("person", &title)],
                    ),
                    "narrator" => t(
                        "Angefragt von {name} (gelesen von {person})",
                        &[("name", &name), ("person", &title)],
                    ),
                    _ => t(
                        "Angefragt von {name} (Reihe „{series}“)",
                        &[("name", &name), ("series", &title)],
                    ),
                };
                let data = json!({"history": [{"time": ts, "text": why}],
                                  "blocked": [], "attempts": 0, "group": group});
                tx.execute(
                    "INSERT INTO requests(user_id, book_key, book, status, created, updated, data) VALUES(?,?,?,?,?,?,?)",
                    rusqlite::params![user["id"].as_i64(), key, compact(b), status, ts, ts, compact(&data)],
                )
                .map_err(|e| RequestError { message: e.to_string(), status: 500 })?;
                ids.push(tx.last_insert_rowid());
            }
            tx.commit().map_err(|e| RequestError {
                message: e.to_string(),
                status: 500,
            })?;
            (ids, status, fresh[0].1.clone())
        };
        let author = fresh_first["authors"]
            .as_array()
            .map(|a| a.iter().map(text_of).collect::<Vec<_>>().join(", "))
            .unwrap_or_default();
        let n = ids.len().to_string();
        let lbl = match kind {
            "author" => t("{n} Hörbücher von {person}", &[("n", &n), ("person", &title)]),
            "narrator" => t("{n} Hörbücher gelesen von {person}", &[("n", &n), ("person", &title)]),
            _ => t(
                "{author} – Reihe „{series}“ ({n} Bände)",
                &[("author", &author), ("series", &title), ("n", &n)],
            ),
        };
        text::info(
            "Anfragen",
            &t(
                "Sammel-Anfrage: {label} von {name}",
                &[("label", &lbl), ("name", &name)],
            ),
        );
        if status == "pending" {
            app.notifier.send_about(
                "request_new",
                &if kind == "series" {
                    t("Neue Reihen-Anfrage", &[])
                } else {
                    t("Neue Sammel-Anfrage", &[])
                },
                &format!("{name}: {lbl}"),
                None,
                About::request(ids.first().copied()),
            );
        } else {
            search_soon(app, ids.clone());
        }
        let items: Vec<Value> = ids.iter().filter_map(|i| self.get(app, *i)).collect();
        Ok(json!({"group": group, "status": status, "items": items, "skipped": skipped}))
    }

    /// All volumes of the series request this request belongs to (just itself without one).
    pub fn group(&self, app: &App, req: &Value) -> Vec<Value> {
        match req["group"]["id"].as_str().filter(|g| !g.is_empty()) {
            None => vec![req.clone()],
            Some(gid) => Self::query(
                app,
                "SELECT * FROM requests WHERE json_extract(data, '$.group.id')=? ORDER BY id",
                &[&gid],
            ),
        }
    }

    fn need(&self, app: &App, rid: i64) -> Res<Value> {
        self.get(app, rid).ok_or_else(|| RequestError {
            message: t("Nicht gefunden", &[]),
            status: 404,
        })
    }

    pub fn approve(&self, app: &Arc<App>, rid: i64, admin: &Value) -> Res<Value> {
        let req = self.need(app, rid)?;
        if req["status"] != "pending" {
            return err(t("Die Anfrage wartet nicht auf Freigabe", &[]), 409);
        }
        let name = text_of(&admin["name"]);
        let mut ids = Vec::new();
        for item in self.group(app, &req) {
            let id = item["id"].as_i64().unwrap_or(0);
            let approved = self.update(app, id, |r| {
                (r["status"] == "pending").then(|| {
                    r["decided_by"] = json!(name);
                    (Some("searching"), t("Freigegeben von {name}", &[("name", &name)]))
                })
            });
            if approved.is_some() {
                ids.push(id);
            }
        }
        search_soon(app, ids);
        self.need(app, rid)
    }

    pub fn decline(&self, app: &App, rid: i64, admin: &Value, reason: &str) -> Res<Value> {
        let req = self.need(app, rid)?;
        self.decline_seen(app, &req, admin, reason)
    }

    /// `seen`: the request as it was read; it may have moved on since.
    fn decline_seen(&self, app: &App, seen: &Value, admin: &Value, reason: &str) -> Res<Value> {
        let running = || err(t("Die Anfrage läuft schon – erst zurückziehen", &[]), 409);
        let (rid, req) = (seen["id"].as_i64().unwrap_or(0), seen);
        if !matches!(req["status"].as_str(), Some("pending" | "searching" | "failed")) {
            return running();
        }
        let reason = cut(reason.trim(), 300);
        let name = text_of(&admin["name"]);
        let mut note = t("Abgelehnt von {name}", &[("name", &name)]);
        if !reason.is_empty() {
            note = format!("{note}: {reason}");
        }
        let group = self.group(app, req);
        for item in &group {
            let id = item["id"].as_i64().unwrap_or(0);
            let whole = req["status"] == "pending";
            self.update(app, id, |r| {
                let mine = id == rid && matches!(r["status"].as_str(), Some("pending" | "searching" | "failed"));
                (mine || (whole && r["status"] == "pending")).then(|| {
                    r["decided_by"] = json!(name);
                    r["reason"] = json!(reason);
                    (Some("declined"), note.clone())
                })
            });
        }
        let req = self.need(app, rid)?;
        // a download was sent meanwhile: nothing was declined, so nobody hears that it was
        if req["status"] != "declined" {
            return running();
        }
        let lbl = if group.len() == 1 {
            label(&req)
        } else {
            group_label(&req)
        };
        self.tell(
            app,
            &req,
            &t("Anfrage abgelehnt", &[]),
            &if reason.is_empty() {
                lbl
            } else {
                format!("{lbl}\n{reason}")
            },
        );
        Ok(req)
    }

    /// Delete a request – one's own, or any as admin; with `whole_group` every volume of its series that may be
    /// withdrawn. A running download is stopped (SABnzbd deletes its files), a running import is cancelled and its
    /// download deleted; with `files`, a book that arrived is deleted from the library as well (only by whoever asked
    /// for it, or an admin).
    /// Returns how many were deleted and, when SABnzbd could not be told to stop a download, what to say about it.
    pub fn withdraw(
        &self,
        app: &Arc<App>,
        rid: i64,
        user: &Value,
        whole_group: bool,
        files: bool,
    ) -> Res<(usize, Option<String>)> {
        let req = self.need(app, rid)?;
        let mut items = if whole_group {
            self.group(app, &req)
        } else {
            vec![req.clone()]
        };
        if !is_admin(user) {
            if req["user_id"] != user["id"] {
                return err(t("Nicht gefunden", &[]), 404);
            }
            items.retain(|i| i["user_id"] == user["id"]);
        }
        let mut problems: Vec<String> = Vec::new();
        let mut deleted = 0;
        let mut later = false;
        for i in &items {
            // (gone already: somebody else deleted it)
            let Some(i) = self.take(app, i["id"].as_i64().unwrap_or(0)) else {
                continue;
            };
            self.keep_counted(app, &i);
            let i = &i;
            deleted += 1;
            later |= self.stop_running(app, i, &mut problems);
            match i["status"].as_str().unwrap_or("") {
                // without a recorded path the book is found by title: that may be a book somebody else added later –
                // only an admin may remove what was not filed for this very request
                "available" if files && text_of(&i["path"]).is_empty() && !is_admin(user) => {
                    problems.push(t("Die Dateien bleiben: Nur ein Admin löscht sie hier", &[]));
                }
                "available" if files => {
                    let rel = Self::library_rel(app, i, true);
                    if !rel.is_empty()
                        && let Err(e) = app.pipeline.delete_from_library(app, &rel)
                    {
                        problems.push(e.to_string());
                    }
                }
                _ => {}
            }
        }
        if let Some(p) = problems.first() {
            text::warn("Anfragen", &t("Anfrage gelöscht, aber: {error}", &[("error", p)]));
        }
        let warning = later.then(|| {
            t(
                "SABnzbd antwortet nicht – der Download wird abgebrochen, sobald es wieder erreichbar ist",
                &[],
            )
        });
        Ok((deleted, warning))
    }

    /// A request that is still under way stops: a running download is cancelled (SABnzbd deletes its files), a
    /// running import is cancelled and its download deleted.
    /// True when a download could not be cancelled now (it is tried again with every round).
    fn stop_running(&self, app: &Arc<App>, i: &Value, problems: &mut Vec<String>) -> bool {
        let mut later = false;
        match i["status"].as_str().unwrap_or("") {
            "downloading" => match self.cancel_or_later(app, &text_of(&i["nzo_id"])) {
                Ok(None) => {}
                Ok(Some(refused)) => problems.push(refused),
                Err(e) => {
                    problems.push(e);
                    later = true;
                }
            },
            "processing" => {}
            _ => return false,
        }
        // (also for "downloading": the import may have begun since the last look at SABnzbd)
        if let Some(rid) = i["id"].as_i64() {
            app.pipeline.stop_for_request(app, rid, sent_at(i));
        }
        later
    }

    /// Cancel a download at SABnzbd; without an answer the id is kept and tried again with every round (the error).
    /// `Ok(Some(why))`: SABnzbd refused – nothing to wait for.
    fn cancel_or_later(&self, app: &App, nzo_id: &str) -> Result<Option<String>, String> {
        app.usenet.cancel_download(nzo_id).map_err(|e| {
            let _g = self.lock.lock().unwrap_or_else(|p| p.into_inner());
            let mut waiting = Self::to_cancel(app);
            waiting.push(nzo_id.to_string());
            let skip = waiting.len().saturating_sub(200);
            waiting.drain(..skip);
            let _ = app.db.put("sab_cancel", &json!(waiting));
            e.to_string()
        })
    }

    fn to_cancel(app: &App) -> Vec<String> {
        let stored = app.db.get("sab_cancel").unwrap_or_default();
        stored.as_array().into_iter().flatten().map(text_of).collect()
    }

    /// The downloads of deleted requests that SABnzbd has not been told about yet.
    fn cancel_waiting(&self, app: &App) {
        for nzo in Self::to_cancel(app) {
            match app.usenet.cancel_download(&nzo) {
                // no answer: the next round (the others would not get one either)
                Err(_) => return,
                // answered and refused: asking again changes nothing, and the others must not wait behind it
                Ok(Some(why)) => text::warn("Anfragen", &why),
                Ok(None) => {}
            }
            let _g = self.lock.lock().unwrap_or_else(|p| p.into_inner());
            let mut waiting = Self::to_cancel(app);
            waiting.retain(|w| *w != nzo);
            let _ = app.db.put("sab_cancel", &json!(waiting));
        }
    }

    /// The library folder (relative) of the book that arrived for a request: the recorded path, else – only with
    /// `by_title` – the book found by its title. "" when there is none.
    fn library_rel(app: &App, i: &Value, by_title: bool) -> String {
        let path = text_of(&i["path"]);
        if path.is_empty() {
            if !by_title {
                return String::new();
            }
            return app
                .library
                .find(&i["book"])
                .first()
                .map(|e| text_of(&e["path"]))
                .unwrap_or_default();
        }
        path.strip_prefix(&app.library.root.display().to_string())
            .unwrap_or(&path)
            .trim_start_matches('/')
            .to_string()
    }

    /// What deleting an account would take along: its requests (created since `since`, 0 = all) and the library
    /// folders of the books that arrived for them and may go too – filed for this very request (a recorded path),
    /// no upgrade of a book that was there before, and nobody else asked for the same book. `shared`: books that
    /// stay because another request (of somebody else, or one that is kept) wants them.
    pub fn purge_plan(&self, app: &App, uid: i64, since: f64) -> PurgePlan {
        let items = Self::query(
            app,
            "SELECT * FROM requests WHERE user_id=? AND created>=? ORDER BY id",
            &[&uid, &since],
        );
        let ids: HashSet<i64> = items.iter().filter_map(|i| i["id"].as_i64()).collect();
        let mut plan = PurgePlan::default();
        for i in &items {
            if i["status"] != "available" || !i["upgrade"].is_null() {
                continue;
            }
            let rel = Self::library_rel(app, i, false);
            if rel.is_empty() || app.library.entry(&rel).is_none() {
                continue;
            }
            let others: Vec<i64> = {
                let c = app.db.lock();
                c.prepare("SELECT id FROM requests WHERE book_key=?")
                    .and_then(|mut st| {
                        st.query_map([text_of(&i["book_key"])], |r| r.get::<_, i64>(0))
                            .map(|it| it.filter_map(Result::ok).collect())
                    })
                    .unwrap_or_default()
            };
            if others.iter().any(|o| !ids.contains(o)) {
                plan.shared += 1;
            } else if !plan.files.contains(&rel) {
                plan.files.push(rel);
            }
        }
        plan.requests = items;
        plan
    }

    /// Delete the requests of a plan (running downloads and imports stop) and, with `files`, the books it names
    /// from the library (Audiobookshelf drops their entries with its next scan). Returns (requests, books) deleted.
    pub fn purge(&self, app: &Arc<App>, plan: &PurgePlan, files: bool) -> (usize, usize) {
        let mut problems: Vec<String> = Vec::new();
        for i in &plan.requests {
            if let Some(i) = self.take(app, i["id"].as_i64().unwrap_or(0)) {
                self.stop_running(app, &i, &mut problems);
            }
        }
        let mut books = 0;
        if files {
            for rel in &plan.files {
                match app.pipeline.delete_from_library(app, rel) {
                    Ok(_) => books += 1,
                    Err(e) => problems.push(format!("{rel}: {e}")),
                }
            }
        }
        for p in &problems {
            text::warn("Anfragen", &t("Anfrage gelöscht, aber: {error}", &[("error", p)]));
        }
        (plan.requests.len(), books)
    }

    pub fn retry(&self, app: &Arc<App>, rid: i64) -> Res<Value> {
        self.need(app, rid)?;
        let retried = self.update(app, rid, |r| {
            matches!(r["status"].as_str(), Some("failed" | "searching")).then(|| {
                for k in ["error", "last_search"] {
                    r[k] = Value::Null;
                }
                r["attempts"] = json!(0);
                (Some("searching"), t("Neuer Versuch", &[]))
            })
        });
        let Some(req) = retried else {
            return err(t("Die Anfrage läuft gerade", &[]), 409);
        };
        search_soon(app, vec![rid]);
        Ok(req)
    }

    // -- searching and grabbing ---------------------------------------------------------------------
    /// The other recordings of the requested book (Audible and BookBeat: other narrators, other years), kept with
    /// the request for a week – they tell the releases and downloads of another recording apart.
    pub fn editions_of(&self, app: &App, req: &mut Value) -> Vec<Value> {
        if let Some(e) = req["editions"].as_array()
            && now() - req["editions_at"].as_f64().unwrap_or(0.0) < 7.0 * 86400.0
        {
            return e.clone();
        }
        let book = &req["book"];
        let region = s_or(book, "region", "de");
        let title = releases::clean_title(book["title"].as_str().unwrap_or(""));
        let author = book["authors"]
            .as_array()
            .and_then(|a| a.first())
            .and_then(Value::as_str)
            .unwrap_or("");
        if title.is_empty() {
            return Vec::new();
        }
        let mut hits = app
            .providers
            .client
            .search(&region, "", &title, author, 25, false)
            .unwrap_or_default();
        hits.extend(crate::links::bookbeat_search(&format!("{title} {author}"), &region, 15));
        let found = crate::edition::siblings(book, &hits);
        req["editions"] = json!(found);
        req["editions_at"] = json!(now());
        found
    }

    fn judge(app: &App, req: &Value, results: &[Value]) -> Vec<Value> {
        let unabridged = app
            .settings()
            .get("discover_unabridged")
            .and_then(Value::as_bool)
            .unwrap_or(true);
        let lang = releases::book_language(&req["book"]);
        let lang = if lang.is_empty() { "de".to_string() } else { lang };
        let blocked: Vec<String> = req["blocked"].as_array().into_iter().flatten().map(text_of).collect();
        let mut ranked = releases::rank(results, &req["book"], &lang, unabridged, &blocked);
        // the other recordings: a release naming another narrator or another recording's year is that one
        let others = req["editions"].as_array().cloned().unwrap_or_default();
        for r in ranked.iter_mut() {
            let (other, own) = crate::edition::sibling_verdict(&text_of(&r["title"]), &req["book"], &others);
            if let Some(why) = other.filter(|_| r["verdict"]["ok"] == true) {
                r["verdict"]["ok"] = json!(false);
                r["verdict"]["score"] = json!(0.0);
                r["verdict"]["reason"] = json!(why);
            } else if let Some(note) = own
                && let Some(n) = r["verdict"]["notes"].as_array_mut()
            {
                n.insert(0, json!(note));
                if r["verdict"]["ok"] == true {
                    r["verdict"]["score"] = json!(r["verdict"]["score"].as_f64().unwrap_or(0.0) + 5.0);
                }
            } else if releases::certain(r)
                && crate::edition::production_open(&text_of(&r["title"]), &req["book"], &others)
            {
                r["verdict"]["doubt"] = json!(t("Hörspiel oder Lesung? Der Name sagt es nicht", &[]));
            }
        }
        ranked.sort_by(|a, b| {
            let k = |r: &Value| {
                (
                    r["verdict"]["ok"] == true,
                    r["verdict"]["score"].as_f64().unwrap_or(0.0),
                )
            };
            k(b).partial_cmp(&k(a)).unwrap_or(std::cmp::Ordering::Equal)
        });
        ranked
    }

    /// The recordings found by `editions_of`, written to the request as it is now.
    fn keep_editions(&self, app: &App, rid: i64, found: &Value) -> Res<Value> {
        self.update(app, rid, |r| {
            r["editions"] = found["editions"].clone();
            r["editions_at"] = found["editions_at"].clone();
            Some((None, String::new()))
        })
        .map_or_else(|| self.need(app, rid), Ok)
    }

    /// What a search found, written to the request as it is now – nothing when it no longer searches (declined,
    /// deleted, loaded by hand meanwhile).
    fn note_search(&self, app: &App, rid: i64, fields: &[(&str, Value)], note: String) -> Option<Value> {
        self.update(app, rid, |r| {
            (r["status"] == "searching").then(|| {
                if let Some(o) = r.as_object_mut() {
                    o.remove("waiting_noted");
                }
                for (k, v) in fields {
                    r[*k] = v.clone();
                }
                (None, note)
            })
        })
        .or_else(|| self.get(app, rid))
    }

    /// (judged releases, queries asked, errors). A typed query is searched as it is (in all spellings);
    /// otherwise round by round – broader only while nothing fits.
    /// `direct`: the indexers are asked themselves (a new request, the release window). False for the repeated
    /// search of an old request: indexers in feed mode are then searched on their daily copy.
    fn find(app: &App, req: &Value, query: Option<&str>, direct: bool) -> Result<Found, UsenetError> {
        let res = match query {
            Some(q) => app.usenet.search_mode(q, "", &[], true, 6, false, direct)?,
            None => {
                // a release a person has to look at first is no reason to stop searching
                let fits = |found: &[Value]| Self::judge(app, req, found).iter().any(releases::certain);
                app.usenet.search_stages_mode(
                    &releases::search_stages(&req["book"]),
                    &fits,
                    "",
                    releases::SEARCH_BUDGET,
                    false,
                    direct,
                )?
            }
        };
        let results = res["results"].as_array().cloned().unwrap_or_default();
        let strs = |k: &str| res[k].as_array().into_iter().flatten().map(text_of).collect::<Vec<_>>();
        Ok((
            Self::judge(app, req, &results),
            strs("queries"),
            strs("errors"),
            strs("resting"),
        ))
    }

    /// All releases for a request with the verdict on each (interactive search). Blocking.
    pub fn releases(&self, app: &App, rid: i64, query: &str) -> Res<Value> {
        let mut req = self.need(app, rid)?;
        if req["editions_at"].is_null() || now() - req["editions_at"].as_f64().unwrap_or(0.0) >= 7.0 * 86400.0 {
            self.editions_of(app, &mut req);
            req = self.keep_editions(app, rid, &req)?;
        }
        if !app.usenet.has_indexers() {
            return err(t("Noch kein Indexer eingerichtet", &[]), 400);
        }
        let typed = cut(query.trim(), 200);
        let typed = (!typed.is_empty()).then_some(typed);
        let (mut ranked, queries, errors, resting) =
            Self::find(app, &req, typed.as_deref(), true).map_err(|e| RequestError {
                message: e.to_string(),
                status: 502,
            })?;
        let q = typed.unwrap_or_else(|| {
            releases::search_stages(&req["book"])
                .first()
                .and_then(|s| s.first())
                .cloned()
                .unwrap_or_default()
        });
        let queries = if queries.is_empty() { vec![q.clone()] } else { queries };
        for r in ranked.iter_mut().filter(|r| r["verdict"]["ok"] == true) {
            if let Some(why) = r["verdict"]["doubt"].as_str().map(str::to_string)
                && let Some(n) = r["verdict"]["notes"].as_array_mut()
            {
                n.insert(0, json!(t("nicht automatisch: {why}", &[("why", &why)])));
            }
        }
        let have = &req["upgrade"]["have"];
        if !have.is_null() {
            // a better release for a book that is there: say which ones would be an improvement
            let (yes, no) = (t("besser als vorhanden", &[]), t("nicht besser als vorhanden", &[]));
            for r in ranked.iter_mut().filter(|r| r["verdict"]["ok"] == true) {
                let note = if releases::better_than(r, have) { &yes } else { &no };
                if let Some(n) = r["verdict"]["notes"].as_array_mut() {
                    n.insert(0, json!(note));
                }
            }
        }
        Ok(
            json!({"request": req, "query": q, "queries": queries, "errors": errors, "resting": resting,
                  "results": ranked, "editions": req["editions"]}),
        )
    }

    /// Another volume of the same series is loading a pack that holds this volume too.
    fn coming_with_pack(&self, app: &App, req: &Value) -> Option<Value> {
        let vol = releases::volumes(&req["book"])?;
        if req["group"].is_null() {
            return None;
        }
        self.group(app, req).into_iter().find(|o| {
            o["id"] != req["id"]
                && matches!(o["status"].as_str(), Some("downloading" | "processing"))
                && o["pack_volumes"]
                    .as_array()
                    .is_some_and(|v| v.iter().any(|x| x.as_i64() == Some(vol)))
        })
    }

    /// Search the indexers; the best accepted release goes to SABnzbd right away. Blocking.
    pub fn search(&self, app: &App, rid: i64) -> Option<Value> {
        {
            let mut busy = self.busy.lock().unwrap_or_else(|p| p.into_inner());
            if !busy.insert(rid) {
                return None;
            }
        }
        let out = self.search_inner(app, rid);
        self.busy.lock().unwrap_or_else(|p| p.into_inner()).remove(&rid);
        out
    }

    fn search_inner(&self, app: &App, rid: i64) -> Option<Value> {
        let mut req = self.get(app, rid)?;
        if req["status"] != "searching" {
            return Some(req);
        }
        if req["upgrade"].is_null() && Self::owned(app, &req["book"]) {
            return self
                .update(app, rid, |r| {
                    (r["status"] == "searching").then(|| (Some("available"), t("Schon in der Bibliothek", &[])))
                })
                .or_else(|| self.get(app, rid));
        }
        if !app.usenet.is_on() {
            // downloads switched off: the request is a wish – it is fulfilled when the book reaches the inbox
            let note = if req["waiting_noted"] != true {
                t(
                    "Wartet auf das Hörbuch – sobald es im Eingang liegt, wird es zugeordnet",
                    &[],
                )
            } else {
                String::new()
            };
            let waits = [
                ("waiting_noted", json!(true)),
                ("last_search", json!(now())),
                ("error", Value::Null),
            ];
            return self.note_search(app, rid, &waits, note);
        }
        // the first search of a request asks the indexers themselves (an older book is not in their newest releases),
        // until the ones in feed mode have really answered; the repeated ones search their daily copy
        // (a request that only waited while downloads were switched off counts as not searched yet)
        let direct = req["last_search"].is_null() || req["waiting_noted"] == true || req["ask_direct"] == true;
        if !app.usenet.has_indexers() {
            let none = json!(t("Noch kein Indexer eingerichtet", &[]));
            return self.note_search(
                app,
                rid,
                &[
                    ("last_search", json!(now())),
                    ("error", none),
                    ("ask_direct", json!(direct)),
                ],
                String::new(),
            );
        }
        if let Some(carrier) = self.coming_with_pack(app, &req) {
            let release = text_of(&carrier["release"]);
            let note = if req["pack_noted"].as_str() == Some(release.as_str()) {
                String::new()
            } else {
                t("Kommt mit dem Paket „{release}“", &[("release", &release)])
            };
            let comes = [
                ("last_search", json!(now())),
                ("error", Value::Null),
                ("pack_noted", json!(release)),
                ("ask_direct", json!(direct)),
            ];
            return self.note_search(app, rid, &comes, note);
        }
        if req["editions_at"].is_null() || now() - req["editions_at"].as_f64().unwrap_or(0.0) >= 7.0 * 86400.0 {
            self.editions_of(app, &mut req);
            req = self.keep_editions(app, rid, &req).ok()?;
        }
        let (mut ranked, queries, errors, resting) = match Self::find(app, &req, None, direct) {
            Ok(x) => x,
            Err(e) => {
                text::warn(
                    "Anfragen",
                    &format!(
                        "Anfrage {rid} „{}“: Suche fehlgeschlagen: {e}",
                        text_of(&req["book"]["title"])
                    ),
                );
                let failed = [
                    ("last_search", json!(now())),
                    ("error", json!(e.to_string())),
                    ("ask_direct", json!(direct)),
                ];
                return self.note_search(app, rid, &failed, String::new());
            }
        };
        // a release blocked while the indexers were asked is not taken either
        let blocked_now = self.get(app, rid)?["blocked"].clone();
        for r in ranked.iter_mut() {
            if is_blocked(&blocked_now, &text_of(&r["title"])) {
                r["verdict"]["ok"] = json!(false);
                r["verdict"]["reason"] = json!(t("gesperrt (Download oder Import ging schief)", &[]));
            }
        }
        // a feed indexer that failed or rested has not been asked yet: its copy alone would never find an old book
        let ask_direct = match direct {
            true => app
                .usenet
                .feed_names()
                .iter()
                .any(|n| resting.contains(n) || errors.iter().any(|e| e.starts_with(n.as_str()))),
            false => req["ask_direct"] == true,
        };
        let fits = ranked.iter().filter(|r| r["verdict"]["ok"] == true).count();
        let have = req["upgrade"]["have"].clone();
        // a better release for a book that is there: automatically only what is clearly better
        let good: Vec<&Value> = ranked
            .iter()
            .filter(|r| r["verdict"]["ok"] == true && (have.is_null() || releases::better_than(r, &have)))
            .collect();
        let error = if errors.is_empty() {
            Value::Null
        } else {
            json!(errors.join("; "))
        };
        let resting_value = if resting.is_empty() {
            Value::Null
        } else {
            json!(resting)
        };
        let seen = [
            ("last_search", json!(now())),
            ("error", error),
            ("resting", resting_value),
            ("found", json!(good.len())),
            ("seen", json!(ranked.len())),
            ("queries", json!(queries)),
            ("ask_direct", json!(ask_direct)),
        ];
        if good.is_empty() && fits > 0 && !have.is_null() {
            let note = t(
                "{n} passende Releases, keins besser als das vorhandene ({have}) – neuer Versuch in {h} h",
                &[
                    ("n", &fits.to_string()),
                    ("have", &quality_label(&have)),
                    ("h", &interval_hours(app).to_string()),
                ],
            );
            return self.note_search(app, rid, &seen, note);
        }
        if good.is_empty() {
            // what the search saw, for the log: who failed or rested, and why the best releases were turned down
            let top: Vec<String> = ranked
                .iter()
                .take(3)
                .map(|r| format!("{} → {}", text_of(&r["title"]), text_of(&r["verdict"]["reason"])))
                .collect();
            text::info(
                "Anfragen",
                &format!(
                    "Anfrage {rid} „{}“: nichts Passendes. Releases {}, Suchbegriffe {:?}, Fehler {:?}, ruhend {:?}. Beste: {}",
                    text_of(&req["book"]["title"]),
                    ranked.len(),
                    queries,
                    errors,
                    resting,
                    if top.is_empty() {
                        "keine".to_string()
                    } else {
                        top.join(" | ")
                    }
                ),
            );
            let note = t(
                "Nichts Passendes gefunden (geprüfte Releases: {n}, Suchbegriffe: {q}) – neuer Versuch in {h} h",
                &[
                    ("n", &ranked.len().to_string()),
                    ("q", &queries.len().to_string()),
                    ("h", &interval_hours(app).to_string()),
                ],
            );
            return self.note_search(app, rid, &seen, note);
        }
        if !app.usenet.has_sab() {
            let note = if good.len() == 1 {
                t("1 passendes Release gefunden", &[])
            } else {
                t("{n} passende Releases gefunden", &[("n", &good.len().to_string())])
            };
            let mut seen = seen.to_vec();
            seen.push(("error", json!(t("SABnzbd ist nicht eingerichtet", &[]))));
            return self.note_search(app, rid, &seen, note);
        }
        // a short title and more in the release name ("Odyssee op Kölsch"), no author, an open language: maybe
        // another work – a person chooses
        let sure: Vec<&Value> = good.iter().copied().filter(|r| releases::certain(r)).collect();
        if sure.is_empty() {
            let why = text_of(&good[0]["verdict"]["doubt"]);
            let note = if good.len() == 1 {
                t(
                    "1 mögliches Release, aber nicht eindeutig ({why}) – bitte unter „Releases“ wählen",
                    &[("why", &why)],
                )
            } else {
                t(
                    "{n} mögliche Releases, keines eindeutig ({why}) – bitte unter „Releases“ wählen",
                    &[("n", &good.len().to_string()), ("why", &why)],
                )
            };
            return self.note_search(app, rid, &seen, note);
        }
        let best = sure[0].clone();
        // what the search found is kept (found/seen/queries) before the grab reads the request again
        let now_req = self.note_search(app, rid, &seen, String::new())?;
        if now_req["status"] != "searching" {
            return Some(now_req);
        }
        match self.grab(app, rid, best["id"].as_str().unwrap_or(""), None, Some(&best)) {
            Ok(r) => Some(r),
            Err(e) => {
                text::warn(
                    "Anfragen",
                    &t(
                        "Anfrage {id}: Suche fehlgeschlagen: {error}",
                        &[("id", &rid.to_string()), ("error", &e.message)],
                    ),
                );
                self.get(app, rid)
            }
        }
    }

    pub fn grab(
        &self,
        app: &App,
        rid: i64,
        release_id: &str,
        by: Option<&Value>,
        release: Option<&Value>,
    ) -> Res<Value> {
        let name = release.map(|r| text_of(&r["title"])).unwrap_or_default();
        self.start_download(app, rid, &name, by, false, |hints| app.usenet.send(release_id, hints))
    }

    /// An NZB file uploaded for this request (e.g. found by hand): to SABnzbd, and the request follows it like a
    /// release it picked itself.
    pub fn grab_nzb(&self, app: &App, rid: i64, file_name: &str, nzb: &[u8], by: Option<&Value>) -> Res<Value> {
        let text = String::from_utf8_lossy(&nzb[..nzb.len().min(64 * 1024)]);
        if !text.contains("<nzb") || !String::from_utf8_lossy(nzb).contains("<segment") {
            return err(t("Das ist keine NZB-Datei", &[]), 400);
        }
        // the name SABnzbd gives the download: the file's own (without .nzb), or the title inside the NZB
        let stem = file_name
            .trim()
            .trim_end_matches(".nzb")
            .trim_end_matches(".NZB")
            .trim();
        let inner = crate::rx::search(crate::rx!(r#"<meta\s+type="name"\s*>([^<]+)</meta>"#), &text)
            .map(|m| m[1].trim().to_string())
            .unwrap_or_default();
        let name = if !stem.is_empty() { stem.to_string() } else { inner };
        let name = if name.is_empty() {
            text_of(&self.need(app, rid)?["book"]["title"])
        } else {
            name
        };
        self.start_download(app, rid, &name, by, true, |hints| {
            app.usenet.send_nzb(nzb, &name, hints)
        })
    }

    fn start_download(
        &self,
        app: &App,
        rid: i64,
        name: &str,
        by: Option<&Value>,
        uploaded: bool,
        send: impl FnOnce(&Value) -> crate::usenet::Result<Value>,
    ) -> Res<Value> {
        // claimed until the row says "downloading": two clicks, or a click and the search, send only one download
        let running = || err(t("Für diese Anfrage läuft schon ein Download", &[]), 409);
        if !self.sending.lock().unwrap_or_else(|p| p.into_inner()).insert(rid) {
            return running();
        }
        let _claim = Claim(&self.sending, rid);
        let req = self.need(app, rid)?;
        if matches!(req["status"].as_str(), Some("downloading" | "processing" | "available")) {
            return running();
        }
        let before = text_of(&req["status"]);
        // who asks does not decide: a family account loads nothing for a request that waits or was declined
        if by.is_some_and(|u| !is_admin(u)) {
            if before == "pending" {
                return err(t("Die Anfrage wartet noch auf die Freigabe", &[]), 403);
            }
            if before == "declined" {
                return err(t("Die Anfrage wurde abgelehnt", &[]), 403);
            }
        }
        // only the automatic search takes a release without a person: it must still be searching
        if by.is_none() && before != "searching" {
            return running();
        }
        let book = req["book"].clone();
        let authors = book["authors"]
            .as_array()
            .map(|a| a.iter().map(text_of).collect::<Vec<_>>().join(", "))
            .unwrap_or_default();
        let mut hints = json!({"title": book["title"], "author": authors, "asin": book["asin"], "request_id": rid});
        let vol = releases::volumes(&book);
        let pack = if name.is_empty() {
            None
        } else {
            crate::packs::pack_info(name)
        };
        let mut pack_volumes = Value::Null;
        if let (Some(p), Some(v)) = (&pack, vol) {
            // a pack: keep this volume – and the other volumes of the same series request that are still sought
            let in_pack: Vec<i64> = p["volumes"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_i64)
                .collect();
            let mut wanted = std::collections::BTreeSet::from([v]);
            for other in self.group(app, &req) {
                if let Some(ov) = releases::volumes(&other["book"])
                    && other["id"].as_i64() != Some(rid)
                    && other["status"] == "searching"
                    && in_pack.contains(&ov)
                {
                    wanted.insert(ov);
                }
            }
            hints["volumes"] = json!(wanted);
            pack_volumes = json!(wanted);
        }
        let sent_at = now();
        let sent = send(&hints).map_err(|e| RequestError {
            message: e.to_string(),
            status: 400,
        })?;
        let title = text_of(&sent["title"]);
        let who = match by {
            Some(u) if uploaded => t(" (NZB hochgeladen: {name})", &[("name", &text_of(&u["name"]))]),
            Some(u) => t(" (von Hand: {name})", &[("name", &text_of(&u["name"]))]),
            None => String::new(),
        };
        let note = format!("{}{who}", t("Lädt: {release}", &[("release", &title)]));
        let written = self.update(app, rid, |r| {
            (r["status"] == before.as_str() || r["status"] == "searching").then(|| {
                r["unapproved"] = Value::Null;
                r["release"] = json!(title);
                r["nzo_id"] = sent["nzo_id"].clone();
                r["sent_at"] = json!(sent_at);
                r["done_at"] = Value::Null; // a manual grab starts the clock anew
                r["review_noted"] = Value::Null;
                r["error"] = Value::Null;
                r["pack_volumes"] = pack_volumes;
                r["attempts"] = json!(r["attempts"].as_i64().unwrap_or(0) + 1);
                (Some("downloading"), note)
            })
        });
        let Some(req) = written else {
            // declined or deleted while the download was sent: nobody wants it any more
            if let Err(e) | Ok(Some(e)) = self.cancel_or_later(app, &text_of(&sent["nzo_id"])) {
                text::warn("Anfragen", &e);
            }
            return err(
                t(
                    "Die Anfrage wurde inzwischen geändert – der Download ist abgebrochen",
                    &[],
                ),
                409,
            );
        };
        text::info(
            "Anfragen",
            &t(
                "Anfrage „{title}“: {release} an SABnzbd",
                &[("title", book["title"].as_str().unwrap_or("")), ("release", &title)],
            ),
        );
        Ok(req)
    }

    pub fn block(&self, app: &App, rid: i64, release_title: &str) -> Res<Value> {
        self.update(app, rid, |r| {
            block_release(r, release_title);
            Some((None, t("Release gesperrt: {release}", &[("release", release_title)])))
        })
        .map_or_else(|| self.need(app, rid), Ok)
    }

    /// Download or import of `release` went wrong: block it and try the next one (or give up). `seen`: the request as
    /// it was when the failure was noticed – nothing happens when it moved on meanwhile (another download, declined).
    fn failed_release(&self, app: &Arc<App>, seen: &Value, release: &str, why: &str) {
        let rid = seen["id"].as_i64().unwrap_or(0);
        let written = self.update(app, rid, |r| {
            if ["status", "release", "nzo_id"].iter().any(|k| r[*k] != seen[*k]) {
                return None;
            }
            if r["status"] == "available" {
                r["path"] = Value::Null; // the wrong recording was filed
            }
            if !release.is_empty() {
                r["release"] = json!(release);
                block_release(r, release);
            }
            // a fresh start for the next release: its review gets noted again, its download timed anew
            for k in [
                "nzo_id",
                "job_id",
                "last_search",
                "pack_volumes",
                "review_noted",
                "done_at",
            ] {
                r[k] = Value::Null;
            }
            if r["status"] == "pending" || r["unapproved"] == true {
                r["unapproved"] = Value::Null;
                return Some((
                    Some("pending"),
                    t("{why} – wartet weiter auf Freigabe", &[("why", why)]),
                ));
            }
            let attempts = r["attempts"].as_i64().unwrap_or(0);
            if attempts >= MAX_ATTEMPTS {
                r["error"] = json!(why);
                let note = t(
                    "Aufgegeben nach {n} Versuchen: {why}",
                    &[("n", &attempts.to_string()), ("why", why)],
                );
                return Some((Some("failed"), note));
            }
            Some((Some("searching"), t("{why} – nächstes Release", &[("why", why)])))
        });
        let Some(req) = written else { return };
        if req["status"] == "pending" {
            return;
        }
        if req["status"] != "failed" {
            search_soon(app, vec![rid]);
            return;
        }
        app.notifier.send_about(
            "request_failed",
            &t("Buchanfrage fehlgeschlagen", &[]),
            &format!(
                "{}\n{why}\n{}",
                label(&req),
                t("„Jetzt suchen“ bei der Anfrage startet die Suche neu.", &[])
            ),
            None,
            About::request(Some(rid)),
        );
        self.tell(app, &req, &t("Anfrage fehlgeschlagen", &[]), &label(&req));
    }

    /// The inbox found that a download for this request is another book: block it, search on.
    pub fn wrong_download(&self, app: &Arc<App>, rid: i64, release_name: &str, why: &str) {
        self.reject_download(
            app,
            rid,
            release_name,
            &t("Falscher Inhalt geladen: {why}", &[("why", why)]),
        );
    }

    /// The download of an open request is not wanted: its release is blocked and the request searches on.
    pub fn reject_download(&self, app: &Arc<App>, rid: i64, release_name: &str, why: &str) {
        let Some(req) = self.get(app, rid) else { return };
        if !OPEN.contains(&req["status"].as_str().unwrap_or("")) {
            return;
        }
        let current = text_of(&req["release"]);
        if !current.is_empty() && !release_name.is_empty() && release_name != current {
            // an old download turned up again: block it, but leave the current download alone
            self.update(app, rid, |r| {
                block_release(r, release_name).then(|| {
                    let note = t(
                        "{why} – Release gesperrt: {release}",
                        &[("why", why), ("release", release_name)],
                    );
                    (None, note)
                })
            });
            return;
        }
        let release = if current.is_empty() {
            release_name.to_string()
        } else {
            current
        };
        self.failed_release(app, &req, &release, why);
    }

    /// A filed book was the wrong recording (marked by hand): also an available request blocks the release
    /// and searches again.
    pub fn wrong_edition(&self, app: &Arc<App>, rid: i64, release_name: &str, why: &str) {
        let Some(req) = self.get(app, rid) else { return };
        if !OPEN.contains(&req["status"].as_str().unwrap_or("")) && req["status"] != "available" {
            return;
        }
        let mut release = text_of(&req["release"]);
        if release.is_empty() {
            release = cut(release_name, 300);
        }
        self.failed_release(app, &req, &release, why);
    }

    // -- following the download -------------------------------------------------------------------
    /// A book was filed: requests still waiting for approval for it are fulfilled right away – nobody needs to
    /// approve a book that is there (the round below would only notice after a few minutes).
    pub fn settle_pending(&self, app: &Arc<App>) {
        let ids: Vec<i64> = {
            let c = app.db.lock();
            let Ok(mut st) = c.prepare("SELECT id FROM requests WHERE status='pending'") else {
                return;
            };
            st.query_map([], |r| r.get(0)).into_iter().flatten().flatten().collect()
        };
        for rid in ids {
            if let Some(req) = self.get(app, rid)
                && req["status"] == "pending"
                && req["upgrade"].is_null()
                && Self::owned(app, &req["book"])
            {
                self.arrived(app, req, "");
            }
        }
    }

    /// Every few minutes: search again when due, follow downloads and imports, notice arrivals. Blocking.
    pub fn tick(&self, app: &Arc<App>) {
        self.cancel_waiting(app);
        let ids: Vec<i64> = {
            let c = app.db.lock();
            let Ok(mut st) = c.prepare("SELECT id FROM requests WHERE status IN (?,?,?,?)") else {
                return;
            };
            st.query_map(rusqlite::params![OPEN[0], OPEN[1], OPEN[2], OPEN[3]], |r| r.get(0))
                .into_iter()
                .flatten()
                .flatten()
                .collect()
        };
        let mut activity: Option<Vec<Value>> = None;
        // the daily read of the indexers in feed mode (one read each, not one search per request): the time of the
        // newest copy – every old request is searched on it once, a few per round
        let feed_at = if ids.is_empty() {
            0.0
        } else {
            app.usenet.refresh_feeds()
        };
        let mut fresh_feed_searches = 0;
        // after a daily limit reset only a few requests search per round, so they do not all use up the fresh limit at once
        let mut rested_searches = 0;
        for rid in ids {
            let Some(req) = self.get(app, rid) else { continue };
            // also a request still waiting for approval: a book that has reached the library needs no approval any more
            if req["upgrade"].is_null() && Self::owned(app, &req["book"]) {
                self.arrived(app, req, "");
                continue;
            }
            match req["status"].as_str() {
                Some("searching") => {
                    let last = req["last_search"].as_f64().unwrap_or(0.0);
                    // an indexer rested (daily limit): search again right after midnight, not hours later
                    let rested = req["resting"].as_array().is_some_and(|r| !r.is_empty())
                        && crate::text::next_local_midnight(last) + 120.0 <= now();
                    // an old request (searched before) meets a copy of the indexers that is newer than its last search
                    let new_copy = last > 0.0 && feed_at > last;
                    if rested {
                        if rested_searches < 2 {
                            rested_searches += 1;
                            self.search(app, rid);
                        }
                    } else if last < now() - interval_hours(app) as f64 * 3600.0 {
                        self.search(app, rid);
                    } else if new_copy && fresh_feed_searches < FEED_SEARCHES_PER_ROUND {
                        fresh_feed_searches += 1;
                        self.search(app, rid);
                    }
                }
                Some("downloading") => {
                    let items = activity.get_or_insert_with(|| {
                        if app.usenet.has_sab() {
                            app.usenet
                                .activity(60)
                                .ok()
                                .and_then(|a| a["items"].as_array().cloned())
                                .unwrap_or_default()
                        } else {
                            Vec::new()
                        }
                    });
                    self.follow_download(app, req, &items.clone());
                }
                Some("processing") => {
                    // a download that failed in SABnzbd after it looked finished (repair, unpacking): the next release
                    let watch =
                        app.job_for_request(rid, sent_at(&req)).is_none() && !text_of(&req["nzo_id"]).is_empty();
                    let failed = if !watch {
                        None
                    } else {
                        let items = activity.get_or_insert_with(|| {
                            if app.usenet.has_sab() {
                                app.usenet
                                    .activity(60)
                                    .ok()
                                    .and_then(|a| a["items"].as_array().cloned())
                                    .unwrap_or_default()
                            } else {
                                Vec::new()
                            }
                        });
                        items.iter().find(|i| i["id"] == req["nzo_id"]).cloned()
                    };
                    match failed {
                        Some(i) if i["status"] == "Failed" => {
                            let e = i["error"]
                                .as_str()
                                .filter(|e| !e.is_empty())
                                .unwrap_or("SABnzbd")
                                .to_string();
                            let why = t("Download fehlgeschlagen: {error}", &[("error", &e)]);
                            self.failed_release(app, &req, &text_of(&req["release"]), &why);
                        }
                        _ => self.follow_job(app, req, None),
                    }
                }
                _ => {}
            }
        }
    }

    /// SABnzbd ids that requests still follow – their history entry must stay until they saw it finish.
    pub fn waiting_downloads(&self, app: &App) -> Vec<String> {
        let c = app.db.lock();
        let Ok(mut st) = c.prepare("SELECT data FROM requests WHERE status='downloading'") else {
            return Vec::new();
        };
        st.query_map([], |r| r.get::<_, String>(0))
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|d| serde_json::from_str::<Value>(&d).ok())
            .filter_map(|d| d["nzo_id"].as_str().filter(|n| !n.is_empty()).map(str::to_string))
            .collect()
    }

    fn follow_download(&self, app: &Arc<App>, req: Value, items: &[Value]) {
        let item = items
            .iter()
            .find(|i| i["id"].as_str().is_some_and(|x| !x.is_empty()) && i["id"] == req["nzo_id"]);
        let release = text_of(&req["release"]);
        let overdue = now() - sent_at(&req) > DOWNLOAD_TIMEOUT;
        let mut found = item.cloned();
        if found.is_none() && overdue {
            // the list shows only a part: ask for this download itself before calling it gone, and take it out of
            // SABnzbd before its release is blocked. No answer: no decision.
            let nzo = text_of(&req["nzo_id"]);
            found = match app.usenet.download(&nzo) {
                Ok(Some(i)) => Some(i),
                Ok(None) if app.usenet.cancel_download(&nzo).is_ok() => {
                    let why = t("Download nach 2 Tagen nicht in SABnzbd zu finden", &[]);
                    self.failed_release(app, &req, &release, &why);
                    return;
                }
                _ => return self.follow_job(app, req, None),
            };
        }
        match found {
            Some(i) if i["done"] == true => {
                if i["status"] == "Failed" {
                    let e = i["error"]
                        .as_str()
                        .filter(|e| !e.is_empty())
                        .unwrap_or("SABnzbd")
                        .to_string();
                    let why = t("Download fehlgeschlagen: {error}", &[("error", &e)]);
                    self.failed_release(app, &req, &release, &why);
                } else {
                    self.update(app, req["id"].as_i64().unwrap_or(0), |r| {
                        (r["status"] == "downloading" && r["nzo_id"] == req["nzo_id"]).then(|| {
                            r["done_at"] = json!(now());
                            (Some("processing"), t("Download fertig – wird verarbeitet", &[]))
                        })
                    });
                }
            }
            _ => self.follow_job(app, req, None), // the inbox may be quicker than SABnzbd's history
        }
    }

    /// The pipeline job of this request: done → available, failed → next release, review → note it.
    pub fn follow_job(&self, app: &Arc<App>, req: Value, job: Option<Value>) {
        let Some(job) = job.or_else(|| app.job_for_request(req["id"].as_i64().unwrap_or(0), sent_at(&req))) else {
            // finished in SABnzbd, but no import shows up: in the library already (a pack, an import whose entry
            // was removed)? Otherwise it never reached the inbox – after a while the next release is tried.
            if req["status"] != "processing" {
                return;
            }
            if req["upgrade"].is_null() && Self::owned(app, &req["book"]) {
                self.arrived(app, req, "");
                return;
            }
            let since = req["done_at"].as_f64().or(req["sent_at"].as_f64()).unwrap_or(0.0);
            if since > 0.0 && now() - since > INBOX_TIMEOUT {
                let why = t(
                    "Download kam nicht im Eingang an (Zielordner der Kategorie in SABnzbd prüfen)",
                    &[],
                );
                self.failed_release(app, &req, &text_of(&req["release"]), &why);
            }
            return;
        };
        let rid = req["id"].as_i64().unwrap_or(0);
        let running = |r: &Value| matches!(r["status"].as_str(), Some("downloading" | "processing"));
        match job["status"].as_str() {
            Some("done") => self.arrived(app, req, job["dest"].as_str().unwrap_or("")),
            Some("failed") => {
                let e = text_of(&job["error"]);
                let why = t("Import fehlgeschlagen: {error}", &[("error", &e)]);
                self.failed_release(app, &req, &text_of(&req["release"]), &why);
            }
            // the import was stopped by hand: this release is off, the request looks for another one
            Some("cancelled") => {
                self.failed_release(app, &req, &text_of(&req["release"]), &t("Import abgebrochen", &[]));
            }
            Some("review") if req["review_noted"] != true => {
                self.update(app, rid, |r| {
                    (running(r) && r["review_noted"] != true).then(|| {
                        r["review_noted"] = json!(true);
                        (Some("processing"), t("Wartet auf Prüfung durch einen Admin", &[]))
                    })
                });
            }
            _ if req["status"] == "downloading" => {
                self.update(app, rid, |r| {
                    (r["status"] == "downloading")
                        .then(|| (Some("processing"), t("Download fertig – wird verarbeitet", &[])))
                });
            }
            _ => {}
        }
    }

    /// Called by the pipeline when a job is linked to a request, finishes, fails or waits for review.
    pub fn on_job(&self, app: &Arc<App>, job: &Value) {
        let Some(rid) = job["hints"]["request_id"].as_i64().filter(|r| *r != 0) else {
            return;
        };
        let Some(mut req) = self.get(app, rid) else { return };
        if !OPEN.contains(&req["status"].as_str().unwrap_or("")) {
            return;
        }
        // a job of an earlier try says nothing about the current download – unless the book arrived with it
        if job["status"] != "done" && job["created"].as_f64().unwrap_or(f64::MAX) < sent_at(&req) {
            return;
        }
        let found = t(
            "Im Eingang gefunden: {name}",
            &[("name", job["name"].as_str().unwrap_or(""))],
        );
        if req["status"] != "processing" {
            let taken = self.update(app, rid, |r| {
                (OPEN.contains(&r["status"].as_str().unwrap_or("")) && r["status"] != "processing").then(|| {
                    // a book in the inbox is not an approval: if its import fails, the request waits for one again
                    if r["status"] == "pending" {
                        r["unapproved"] = json!(true);
                    }
                    (Some("processing"), found)
                })
            });
            let Some(taken) = taken else { return };
            req = taken;
        }
        if matches!(job["status"].as_str(), Some("done" | "failed" | "review" | "cancelled")) {
            self.follow_job(app, req, Some(job.clone()));
        }
    }

    /// Open requests for the recognition in the inbox: [{id, user, key, book}].
    pub fn open_for_matching(&self, app: &App) -> Vec<Value> {
        Self::query(
            app,
            "SELECT * FROM requests WHERE status IN ('pending','searching','downloading','processing')",
            &[],
        )
        .into_iter()
        .map(|r| json!({"id": r["id"], "user": r["user"], "key": r["book_key"], "book": r["book"]}))
        .collect()
    }

    fn arrived(&self, app: &App, req: Value, dest: &str) {
        let written = self.update(app, req["id"].as_i64().unwrap_or(0), |r| {
            OPEN.contains(&r["status"].as_str().unwrap_or("")).then(|| {
                r["path"] = json!(dest);
                (Some("available"), t("Verfügbar in der Bibliothek", &[]))
            })
        });
        let Some(req) = written else { return };
        text::info(
            "Anfragen",
            &t(
                "Anfrage erfüllt: „{title}“",
                &[("title", req["book"]["title"].as_str().unwrap_or(""))],
            ),
        );
        self.tell(app, &req, &t("Dein Hörbuch ist da", &[]), &label(&req));
    }

    /// The requester's own ntfy topic and Telegram chat (set in their account), if any.
    fn tell(&self, app: &App, req: &Value, title: &str, message: &str) {
        let Some(uid) = req["user_id"].as_i64() else { return };
        let prefs: Option<String> = app
            .db
            .lock()
            .query_row("SELECT prefs FROM users WHERE id=?", [uid], |r| r.get(0))
            .ok();
        let prefs = prefs
            .and_then(|p| serde_json::from_str::<Value>(&p).ok())
            .unwrap_or_default();
        let own = |key: &str| prefs[key].as_str().unwrap_or("");
        app.notifier.send_to(
            own("ntfy_topic"),
            own("telegram_chat"),
            title,
            message,
            About::request(req["id"].as_i64()),
        );
    }

    /// The wanted list of version 5.3 becomes requests of the first admin (once).
    pub fn import_wanted(&self, app: &Arc<App>) -> usize {
        let Some(items) = app
            .db
            .get("wanted")
            .and_then(|v| v.as_object().cloned())
            .filter(|o| !o.is_empty())
        else {
            return 0;
        };
        let Some(admin) = app.accounts.list(&app.db).into_iter().find(|u| u["role"] == "admin") else {
            return 0;
        };
        let n = items
            .values()
            .filter(|item| self.create(app, &admin, item).is_ok())
            .count();
        let _ = app.db.lock().execute("DELETE FROM kv WHERE key='wanted'", []);
        n
    }
}

/// Frees the claim on a request when the send is over, however it ended.
struct Claim<'a>(&'a Mutex<HashSet<i64>>, i64);

impl Drop for Claim<'_> {
    fn drop(&mut self) {
        self.0.lock().unwrap_or_else(|p| p.into_inner()).remove(&self.1);
    }
}

/// Is `release` on the request's list of releases that went wrong?
fn is_blocked(blocked: &Value, release: &str) -> bool {
    let list = blocked.as_array().into_iter().flatten().filter_map(Value::as_str);
    releases::same_download(list, release)
}

/// Put a release on the request's block list (the newest 50 stay). False when there was nothing to add.
fn block_release(req: &mut Value, release: &str) -> bool {
    if release.is_empty() || is_blocked(&req["blocked"], release) {
        return false;
    }
    let mut blocked: Vec<Value> = req["blocked"].as_array().cloned().unwrap_or_default();
    blocked.push(json!(cut(release, 300)));
    let skip = blocked.len().saturating_sub(50);
    blocked.drain(..skip);
    req["blocked"] = json!(blocked);
    true
}

/// Old requests searched on a fresh daily copy of the indexers per round (the rest follows in the next rounds).
const FEED_SEARCHES_PER_ROUND: usize = 20;

pub fn interval_hours(app: &App) -> i64 {
    app.settings()
        .get("wanted_interval_hours")
        .and_then(|v| v.as_i64().or_else(|| v.as_f64().map(|f| f as i64)))
        .filter(|h| *h != 0)
        .unwrap_or(12)
        .max(1)
}

fn label(req: &Value) -> String {
    let b = &req["book"];
    let authors = b["authors"]
        .as_array()
        .map(|a| a.iter().map(text_of).collect::<Vec<_>>().join(", "))
        .unwrap_or_default();
    format!("{authors} – {}", text_of(&b["title"]))
}

fn group_label(req: &Value) -> String {
    let b = &req["book"];
    let authors = b["authors"]
        .as_array()
        .map(|a| a.iter().map(text_of).collect::<Vec<_>>().join(", "))
        .unwrap_or_default();
    let series = req["group"]["title"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| text_of(&b["series"]));
    match req["group"]["kind"].as_str() {
        Some("author") => return t("Hörbücher von {person}", &[("person", &series)]),
        Some("narrator") => return t("Hörbücher gelesen von {person}", &[("person", &series)]),
        _ => {}
    }
    t(
        "{author} – Reihe „{series}“",
        &[("author", &authors), ("series", &series)],
    )
}

/// The volumes one after the other in the background – not all at once at the indexers.
pub fn search_soon(app: &Arc<App>, ids: Vec<i64>) {
    if ids.is_empty() {
        return;
    }
    let app = app.clone();
    std::thread::spawn(move || {
        // someone just asked (or approved): their lookups go before the background trickle
        crate::polite::as_class(crate::polite::Class::Work, || {
            for rid in ids {
                app.requests.search(&app, rid);
            }
        });
    });
}

/// When the current download was sent to SABnzbd (0: nothing was).
pub fn sent_at(req: &Value) -> f64 {
    req["sent_at"].as_f64().unwrap_or(0.0)
}

/// What the browser gets: no blocked-release internals for family accounts.
pub fn summary(req: &Value, user: &Value, sees_all: bool) -> Value {
    let keys = [
        "id",
        "book",
        "status",
        "created",
        "updated",
        "done",
        "reason",
        "release",
        "error",
        "last_search",
        "found",
        "seen",
        "history",
        "path",
        "attempts",
        "group",
        "resting",
        "upgrade",
    ];
    let mut out: BTreeMap<String, Value> = keys
        .iter()
        .map(|k| (k.to_string(), req.get(*k).cloned().unwrap_or(Value::Null)))
        .collect();
    out.insert("mine".into(), json!(req["user_id"] == user["id"]));
    if sees_all {
        out.insert("user".into(), req["user"].clone());
    }
    if is_admin(user) {
        out.insert(
            "blocked".into(),
            req.get("blocked")
                .filter(|b| !b.is_null())
                .cloned()
                .unwrap_or(json!([])),
        );
    } else {
        // where books lie on the server is for admins
        out.insert("path".into(), Value::Null);
        if let Some(upgrade) = out.get_mut("upgrade").and_then(Value::as_object_mut) {
            upgrade.remove("path");
        }
    }
    json!(out)
}

fn s_or(v: &Value, k: &str, d: &str) -> String {
    v[k].as_str().filter(|x| !x.is_empty()).unwrap_or(d).to_string()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::config::Config;
    use crate::db::Db;
    use crate::usenet::Usenet;

    /// What the stand-in indexer and SABnzbd answer, and what they were asked.
    #[derive(Default)]
    struct Fake {
        releases: Vec<String>,
        /// SABnzbd's queue and history slots
        queue: Vec<Value>,
        history: Vec<Value>,
        sab_down: bool,
        indexer_down: bool,
        caps_down: bool,
        calls: Vec<String>,
        /// runs once, while the indexer answers a search (what happens meanwhile)
        during_search: Option<Box<dyn FnOnce() + Send>>,
        /// the same while SABnzbd takes a new download
        during_add: Option<Box<dyn FnOnce() + Send>>,
    }

    pub(crate) struct Env {
        pub(crate) app: Arc<App>,
        fake: Arc<Mutex<Fake>>,
        dir: std::path::PathBuf,
    }

    impl Drop for Env {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    fn param(url: &str, key: &str) -> String {
        let query = url.split_once('?').map(|x| x.1).unwrap_or("");
        let found = query.split('&').filter_map(|p| p.split_once('=')).find(|p| p.0 == key);
        found.map(|p| p.1.replace('+', " ")).unwrap_or_default()
    }

    fn answer(fake: &Mutex<Fake>, url: &str) -> crate::usenet::Result<Vec<u8>> {
        let mode = param(url, "mode");
        let hook = {
            let mut f = fake.lock().unwrap();
            f.calls.push(url.to_string());
            match (mode.as_str(), param(url, "t").as_str()) {
                ("addurl", _) => f.during_add.take(),
                (_, "search") => f.during_search.take(),
                _ => None,
            }
        };
        if let Some(h) = hook {
            h();
        }
        let f = fake.lock().unwrap();
        let down = |m: &str| Err(UsenetError::Failed(m.to_string()));
        if mode.is_empty() {
            if param(url, "t") == "caps" {
                return if f.caps_down {
                    down("connection refused")
                } else {
                    Ok(b"<caps><categories><category id=\"3000\" name=\"Audio\"><subcat id=\"3030\" name=\"Audiobook\"/>\
                         </category></categories></caps>"
                        .to_vec())
                };
            }
            if f.indexer_down {
                return down("connection refused");
            }
            let items: String = f
                .releases
                .iter()
                .enumerate()
                .map(|(i, r)| {
                    format!("<item><title>{r}</title><link>http://indexer.test/nzb/{i}</link><newznab:attr name=\"size\" value=\"288000000\"/></item>")
                })
                .collect();
            return Ok(format!("<rss xmlns:newznab=\"http://www.newznab.com/DTD/2010/feeds/attributes/\"><channel>{items}</channel></rss>").into_bytes());
        }
        if f.sab_down {
            return down("connection refused");
        }
        let wanted = param(url, "nzo_ids");
        let slots = |all: &[Value]| -> Vec<Value> {
            all.iter()
                .filter(|s| wanted.is_empty() || s["nzo_id"] == wanted.as_str())
                .take(if wanted.is_empty() { 50 } else { usize::MAX })
                .cloned()
                .collect()
        };
        let out = match (mode.as_str(), param(url, "name").as_str()) {
            (_, "delete") if param(url, "value") == "bad" => json!({"status": false, "error": "no such job"}),
            (_, "delete") => json!({"status": true}),
            ("addurl", _) => json!({"status": true, "nzo_ids": [format!("nzo_{}", f.calls.len())]}),
            ("queue", _) => json!({"queue": {"slots": slots(&f.queue)}}),
            ("history", _) => json!({"history": {"slots": slots(&f.history)}}),
            _ => json!({"status": false, "error": "unknown mode"}),
        };
        Ok(out.to_string().into_bytes())
    }

    /// An app with a stand-in indexer and SABnzbd. `tag` keeps the folders apart.
    pub(crate) fn env(tag: &str, feed: bool) -> Env {
        let dir = std::env::temp_dir().join(format!("hw-requests-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let vars: std::collections::BTreeMap<String, String> = [
            ("CONFIG_DIR", dir.join("config")),
            ("LIBRARY_DIR", dir.join("lib")),
            ("INBOX_DIR", dir.join("in")),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v.display().to_string()))
        .collect();
        let cfg = Config::from_map(vars).unwrap();
        let db = Db::open(&cfg.config_dir.join("hoerwerk.db")).unwrap();
        let fake = Arc::new(Mutex::new(Fake::default()));
        let mut app = App::new(cfg, db.clone());
        let f = fake.clone();
        app.usenet = Usenet::with_getter(db, Box::new(move |url| answer(&f, url)));
        app.usenet.update_config(&json!({"on": true,
            "indexers": [{"name": format!("Fake-{tag}"), "url": format!("http://indexer-{tag}.test"), "apikey": "key", "feed": feed}],
            "sab": {"url": "http://sab.test", "apikey": "key", "category": "hoerbuecher"}}));
        // id 1: the admin, id 2: a family account
        for (name, role) in [("admin", "admin"), ("Eva", "user")] {
            app.accounts
                .create(
                    &app.db,
                    name,
                    "Kaffee Garten Hund Fahrrad",
                    role,
                    &json!({"interactive_search": true}),
                    &Value::Null,
                )
                .unwrap();
        }
        Env {
            app: Arc::new(app),
            fake,
            dir,
        }
    }

    const NAME: &str = "Anna.Autorin-Der.Vertrag.German.M4B";

    impl Env {
        /// A request written straight to the database: no search runs by itself.
        fn request(&self, status: &str, data: Value) -> i64 {
            let book = json!({"title": "Der Vertrag", "authors": ["Anna Autorin"], "language": "german"});
            self.request_for(status, &book, data)
        }

        fn request_for(&self, status: &str, book: &Value, data: Value) -> i64 {
            let c = self.app.db.lock();
            c.execute(
                "INSERT INTO requests(user_id, book_key, book, status, created, updated, data) VALUES(?,?,?,?,?,?,?)",
                rusqlite::params![1, book_key(book), compact(book), status, now(), now(), compact(&data)],
            )
            .unwrap();
            c.last_insert_rowid()
        }

        fn get(&self, rid: i64) -> Value {
            self.app.requests.get(&self.app, rid).unwrap()
        }

        fn calls(&self, what: &str) -> usize {
            self.fake
                .lock()
                .unwrap()
                .calls
                .iter()
                .filter(|c| c.contains(what))
                .count()
        }

        fn job(&self, rid: i64, status: &str, name: &str, created: f64) {
            self.app.pipeline.put_test_job(
                json!({"id": format!("j{created}"), "source": format!("/inbox/{name}"), "name": name,
                "status": status, "error": "kaputt", "created": created, "hints": {"request_id": rid}}),
            );
        }
    }

    #[test]
    fn an_old_failed_job_does_not_stop_the_next_release() {
        let e = env("oldjob", false);
        let sent = now();
        let rid = e.request(
            "downloading",
            json!({"release": NAME, "nzo_id": "nzo_2", "sent_at": sent, "attempts": 2}),
        );
        e.job(rid, "failed", "Anna.Autorin-Der.Vertrag.German.MP3", sent - 3600.0);
        e.fake.lock().unwrap().queue =
            vec![json!({"nzo_id": "nzo_2", "filename": NAME, "status": "Downloading", "cat": "hoerbuecher"})];
        e.app.requests.tick(&e.app);
        let r = e.get(rid);
        assert_eq!(
            (r["status"].as_str(), r["release"].as_str()),
            (Some("downloading"), Some(NAME)),
            "{}",
            r["history"]
        );
        assert!(r["blocked"].is_null());
        // the old job fails once more (retried by hand): still not this download
        e.app.requests.on_job(
            &e.app,
            &json!({"status": "failed", "error": "kaputt", "created": sent - 3600.0,
            "name": "Anna.Autorin-Der.Vertrag.German.MP3", "hints": {"request_id": rid}}),
        );
        assert_eq!(e.get(rid)["status"], "downloading");
        // this download's own job does count
        e.job(rid, "failed", NAME, sent + 1.0);
        e.app.requests.tick(&e.app);
        assert_eq!(e.get(rid)["blocked"], json!([NAME]));
    }

    fn searching() -> Value {
        json!({"blocked": [], "attempts": 0, "history": [], "editions_at": now(), "editions": []})
    }

    fn admin() -> Value {
        json!({"id": 1, "name": "admin", "role": "admin", "perms": {}})
    }

    #[test]
    fn a_search_undoes_nothing_that_happened_meanwhile() {
        let e = env("stale", false);
        e.fake.lock().unwrap().releases = vec![NAME.into()];
        let rid = e.request("searching", searching());
        let app = e.app.clone();
        e.fake.lock().unwrap().during_search = Some(Box::new(move || {
            app.requests.decline(&app, rid, &admin(), "doch nicht").unwrap();
        }));
        e.app.requests.search(&e.app, rid);
        let r = e.get(rid);
        assert_eq!(r["status"], "declined", "{}", r["history"]);
        assert_eq!(e.calls("mode=addurl"), 0, "a declined request loads nothing");

        // a release blocked while the indexers are asked stays blocked, and is not loaded
        let rid = e.request_for(
            "searching",
            &json!({"title": "Der Vertrag", "authors": ["Anna Autorin"], "region": "de", "asin": "B0BLOCKNOW"}),
            searching(),
        );
        let app = e.app.clone();
        e.fake.lock().unwrap().during_search = Some(Box::new(move || {
            app.requests.block(&app, rid, NAME).unwrap();
        }));
        e.app.requests.search(&e.app, rid);
        let r = e.get(rid);
        assert_eq!(
            (r["status"].as_str(), &r["blocked"]),
            (Some("searching"), &json!([NAME]))
        );
        assert_eq!(e.calls("mode=addurl"), 0);
    }

    #[test]
    fn a_request_is_claimed_before_its_download_is_sent() {
        let e = env("claim", false);
        e.fake.lock().unwrap().releases = vec![NAME.into()];
        let rid = e.request("searching", searching());
        let found = e.app.requests.releases(&e.app, rid, "").unwrap();
        let release = found["results"][0]["id"].as_str().unwrap().to_string();
        let (app, again) = (e.app.clone(), release.clone());
        let second = Arc::new(Mutex::new(None));
        let out = second.clone();
        e.fake.lock().unwrap().during_add = Some(Box::new(move || {
            *out.lock().unwrap() = Some(app.requests.grab(&app, rid, &again, Some(&admin()), None));
        }));
        e.app
            .requests
            .grab(&e.app, rid, &release, Some(&admin()), None)
            .unwrap();
        let second = second.lock().unwrap().take().unwrap();
        assert_eq!(second.err().map(|e| e.status), Some(409), "two clicks, two downloads");
        assert_eq!(e.calls("mode=addurl"), 1);
    }

    #[test]
    fn a_request_deleted_while_its_download_is_sent_takes_it_along() {
        let e = env("gone", false);
        e.fake.lock().unwrap().releases = vec![NAME.into()];
        let rid = e.request("searching", searching());
        let app = e.app.clone();
        e.fake.lock().unwrap().during_add = Some(Box::new(move || {
            app.requests.withdraw(&app, rid, &admin(), false, false).unwrap();
        }));
        e.app.requests.search(&e.app, rid);
        assert!(e.app.requests.get(&e.app, rid).is_none());
        assert_eq!(
            e.calls("name=delete"),
            2,
            "the download is cancelled (queue and history)"
        );
    }

    fn eva() -> Value {
        json!({"id": 2, "name": "Eva", "role": "user", "perms": {"interactive_search": true}})
    }

    #[test]
    fn a_family_account_loads_nothing_for_a_request_nobody_approved() {
        let e = env("family", false);
        e.fake.lock().unwrap().releases = vec![NAME.into()];
        for status in ["pending", "declined"] {
            let rid = e.request(status, searching());
            let found = e.app.requests.releases(&e.app, rid, "").unwrap();
            let release = found["results"][0]["id"].as_str().unwrap().to_string();
            let out = e.app.requests.grab(&e.app, rid, &release, Some(&eva()), None);
            assert_eq!(out.err().map(|e| e.status), Some(403), "{status}");
            let nzb = e
                .app
                .requests
                .grab_nzb(&e.app, rid, "x.nzb", b"<nzb><segment/></nzb>", Some(&eva()));
            assert_eq!(nzb.err().map(|e| e.status), Some(403), "{status}");
        }
        assert_eq!(e.calls("mode=add"), 0);
    }

    #[test]
    fn a_failing_import_does_not_approve_a_request() {
        let e = env("unapproved", false);
        let rid = e.request("pending", searching());
        e.app.requests.on_job(
            &e.app,
            &json!({"status": "failed", "error": "kaputt", "created": now(), "name": NAME,
            "hints": {"request_id": rid}}),
        );
        assert_eq!(e.get(rid)["status"], "pending", "{}", e.get(rid)["history"]);
        // the same when the download waiting for a check is thrown out of the inbox
        e.app.requests.reject_download(&e.app, rid, NAME, "gelöscht");
        assert_eq!(e.get(rid)["status"], "pending", "{}", e.get(rid)["history"]);
        assert_eq!(e.get(rid)["blocked"], json!([NAME]));
        // approved, it searches like any other
        e.app.requests.approve(&e.app, rid, &admin()).unwrap();
        assert_eq!(e.get(rid)["status"], "searching");
    }

    #[test]
    fn a_blocked_release_is_recognised_under_its_download_name() {
        // SABnzbd gets the name without the characters a file name cannot have
        let e = env("cleaned", false);
        e.fake.lock().unwrap().releases = vec!["Anna Autorin: Der Vertrag? (German)".into()];
        let rid = e.request("searching", searching());
        e.app.requests.search(&e.app, rid);
        let sent = e.get(rid)["release"].as_str().unwrap().to_string();
        assert_eq!(sent, "Anna Autorin_ Der Vertrag_ (German)");
        e.app.requests.reject_download(&e.app, rid, &sent, "kaputt");
        e.app.requests.search(&e.app, rid);
        assert_eq!(e.calls("mode=addurl"), 1, "{}", e.get(rid)["history"]);
    }

    #[test]
    fn deleting_what_arrived_gives_no_quota_back() {
        let e = env("quota", false);
        let book = |n: i64| json!({"title": format!("Band {n}"), "authors": ["Anna Autorin"]});
        let add = |n: i64, status: &str, data: Value| {
            let rid = e.request_for(status, &book(n), data);
            e.app
                .db
                .lock()
                .execute("UPDATE requests SET user_id=2 WHERE id=?", [rid])
                .unwrap();
            rid
        };
        let one = add(1, "available", searching());
        let group = json!({"group": {"id": "g1"}});
        let (two, three) = (add(2, "available", group.clone()), add(3, "available", group));
        let open = add(4, "searching", searching());
        let user = json!({"id": 2, "name": "Eva", "role": "user", "perms": {}});
        let used = || e.app.requests.quota(&e.app, &user)["used"].as_i64().unwrap();
        assert_eq!(used(), 3);
        for rid in [one, two, three] {
            e.app.requests.withdraw(&e.app, rid, &user, false, false).unwrap();
        }
        assert_eq!(used(), 3, "what arrived this month counts, on the list or not");
        e.app.requests.withdraw(&e.app, open, &user, false, false).unwrap();
        assert_eq!(used(), 2, "a request taken back before anything arrived is free again");
    }

    fn downloading(sent: f64) -> Value {
        json!({"release": NAME, "nzo_id": "nzo_1", "sent_at": sent, "attempts": 1, "blocked": []})
    }

    #[test]
    fn a_silent_sabnzbd_or_a_long_queue_blocks_no_release() {
        let e = env("outage", false);
        let rid = e.request("downloading", downloading(now() - 3.0 * 86400.0));
        e.fake.lock().unwrap().sab_down = true;
        e.app.requests.tick(&e.app);
        let r = e.get(rid);
        assert_eq!(
            (r["status"].as_str(), &r["blocked"]),
            (Some("downloading"), &json!([])),
            "no answer"
        );

        // behind 60 others: not in the part of the queue that the list shows
        let mut f = e.fake.lock().unwrap();
        f.sab_down = false;
        f.queue = (0..60)
            .map(|n| json!({"nzo_id": format!("other_{n}"), "filename": "x", "status": "Queued", "cat": "hoerbuecher"}))
            .collect();
        f.queue
            .push(json!({"nzo_id": "nzo_1", "filename": NAME, "status": "Queued", "cat": "hoerbuecher"}));
        drop(f);
        e.app.requests.tick(&e.app);
        let r = e.get(rid);
        assert_eq!(
            (r["status"].as_str(), &r["blocked"]),
            (Some("downloading"), &json!([])),
            "still queued"
        );

        // really gone: cancelled at SABnzbd first, then the next release
        e.fake.lock().unwrap().queue.clear();
        e.app.requests.tick(&e.app);
        assert_eq!(e.get(rid)["blocked"], json!([NAME]));
        assert_eq!(e.calls("name=delete"), 2);
    }

    #[test]
    fn a_feed_indexer_is_asked_itself_until_it_answered() {
        let e = env("feeddown", true);
        e.fake.lock().unwrap().releases = vec![NAME.into()];
        e.fake.lock().unwrap().indexer_down = true;
        let rid = e.request("searching", searching());
        e.app.requests.search(&e.app, rid);
        assert!(e.get(rid)["error"].is_string());
        // the daily copy of a book older than the newest releases never has it
        e.fake.lock().unwrap().indexer_down = false;
        e.fake.lock().unwrap().calls.clear();
        e.app.requests.search(&e.app, rid);
        assert!(e.calls("q=") > 0, "{:?}", e.fake.lock().unwrap().calls);
    }

    #[test]
    fn an_answered_feed_indexer_is_then_read_from_its_copy() {
        let e = env("feedup", true);
        let rid = e.request("searching", searching());
        e.app.requests.search(&e.app, rid);
        assert!(e.calls("q=") > 0, "the first search asks the indexer itself");
        e.app.requests.search(&e.app, rid);
        e.fake.lock().unwrap().calls.clear();
        e.app.requests.search(&e.app, rid);
        assert_eq!(e.calls("q="), 0, "from then on the daily copy");
    }

    #[test]
    fn a_download_that_could_not_be_cancelled_is_cancelled_later() {
        let e = env("cancel", false);
        let rid = e.request("downloading", downloading(now()));
        e.fake.lock().unwrap().sab_down = true;
        let (n, warning) = e.app.requests.withdraw(&e.app, rid, &admin(), false, false).unwrap();
        assert_eq!(n, 1);
        assert!(warning.is_some(), "it says that the download goes on");
        e.app.requests.tick(&e.app);
        e.fake.lock().unwrap().calls.clear();
        e.fake.lock().unwrap().sab_down = false;
        e.app.requests.tick(&e.app);
        assert_eq!(e.calls("name=delete&value=nzo_1"), 2);
        e.app.requests.tick(&e.app);
        assert_eq!(e.calls("name=delete&value=nzo_1"), 2, "done once");
    }

    #[test]
    fn family_accounts_receive_no_server_paths() {
        let req = json!({"id": 1, "user_id": 2, "path": "/audiobooks/Anna Autorin/Der Vertrag",
            "upgrade": {"path": "Anna Autorin/Der Vertrag", "have": {"kbps": 64}}});
        let out = summary(&req, &eva(), false);
        assert!(!out.to_string().contains("Anna Autorin"), "{out}");
        assert_eq!(out["upgrade"]["have"]["kbps"], 64);
        assert_eq!(
            summary(&req, &admin(), true)["upgrade"]["path"],
            "Anna Autorin/Der Vertrag"
        );
    }

    #[test]
    fn a_decline_that_comes_too_late_says_so() {
        let e = env("late", false);
        let rid = e.request("searching", searching());
        let seen = e.get(rid);
        e.app
            .db
            .lock()
            .execute("UPDATE requests SET status='downloading' WHERE id=?", [rid])
            .unwrap();
        let out = e.app.requests.decline_seen(&e.app, &seen, &admin(), "");
        assert_eq!(out.err().map(|e| e.status), Some(409));
        assert_eq!(e.get(rid)["status"], "downloading");
    }

    #[test]
    fn a_refused_cancel_does_not_keep_the_others_waiting() {
        let e = env("refused", false);
        e.app.db.put("sab_cancel", &json!(["bad", "nzo_1"])).unwrap();
        e.app.requests.tick(&e.app);
        assert_eq!(e.calls("name=delete&value=nzo_1"), 2);
        assert_eq!(e.app.db.get("sab_cancel"), Some(json!([])));
    }
}
