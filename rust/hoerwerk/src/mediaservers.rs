//! Audiobookshelf and Plex: rescan after books were filed (one scan after the last book of a
//! row), connection test, and what each account heard. Tokens stay on the server, never follow a changed address
//! and never follow a redirect.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Map, Value, json};

use crate::db::Db;
use crate::http;
use crate::rx;
use crate::text::{self, now, t};

#[derive(Debug)]
pub struct MediaError {
    pub message: String,
    pub timeout: bool,
}

impl std::fmt::Display for MediaError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.message)
    }
}

type Res<T> = Result<T, MediaError>;

fn fail<T>(m: String) -> Res<T> {
    Err(MediaError {
        message: m,
        timeout: false,
    })
}

fn base(url: &str) -> String {
    let url = url.trim().trim_end_matches('/');
    if !url.is_empty() && !rx::is_match(rx!(r"(?i)^https?://"), url) {
        format!("http://{url}")
    } else {
        http::lower_scheme(url)
    }
}

fn origin(url: &str) -> String {
    let u = if rx::is_match(rx!(r"(?i)^https?://"), url) {
        url.to_string()
    } else {
        format!("http://{url}")
    };
    http::origin(&u)
}

/// The saved token, if `url` still is the server it was saved for – a token never follows an address to another one.
fn kept_token(old: &Map<String, Value>, url: &str) -> String {
    let field = |k: &str| old.get(k).map(text_of).unwrap_or_default();
    if origin(&field("url")) == origin(url) {
        field("token")
    } else {
        String::new()
    }
}

/// Would saving the address `url` with what is typed delete a saved token?
fn drops_token(old: &Map<String, Value>, url: &str, new: &Value) -> bool {
    text_of(&new["token"]).trim().is_empty() && truthy(old.get("token")) && kept_token(old, url).is_empty()
}

fn text_of(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

fn truthy(v: Option<&Value>) -> bool {
    !matches!(v, None | Some(Value::Null) | Some(Value::Bool(false))) && v != Some(&json!("")) && v != Some(&json!(0))
}

fn quote(s: &str) -> String {
    const SET: &percent_encoding::AsciiSet = &percent_encoding::NON_ALPHANUMERIC
        .remove(b'-')
        .remove(b'_')
        .remove(b'.')
        .remove(b'~')
        .remove(b'/');
    percent_encoding::utf8_percent_encode(s, SET).to_string()
}

/// One scan after the last of several requests in a row (a debounced timer).
struct Debounce {
    generation: Arc<AtomicU64>,
}

impl Debounce {
    fn new() -> Self {
        Debounce {
            generation: Arc::new(AtomicU64::new(0)),
        }
    }

    fn later(&self, delay: Duration, f: impl FnOnce() + Send + 'static) {
        let mine = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        let generation = self.generation.clone();
        std::thread::spawn(move || {
            std::thread::sleep(delay);
            if generation.load(Ordering::SeqCst) == mine {
                f();
            }
        });
    }
}

// -- Audiobookshelf ------------------------------------------------------------------------------------

fn abs_call(method: &str, url: &str, token: &str, timeout: u64) -> Res<Value> {
    abs_send(method, url, token, timeout, None)
}

fn abs_send(method: &str, url: &str, token: &str, timeout: u64, body: Option<&Value>) -> Res<Value> {
    let mut call = http::Call::new(method, url);
    if let Some(b) = body {
        call = call.json(b);
    }
    let r = call
        .header("Authorization", &format!("Bearer {token}"))
        .header("Accept", "application/json")
        .timeout(timeout)
        .no_redirect()
        // a page of 500 library items with their descriptions is several MB
        .limit(32 << 20)
        .send()
        .map_err(|e| {
            if e == http::timeout_text() {
                MediaError {
                    message: t("Audiobookshelf antwortet nicht rechtzeitig", &[]),
                    timeout: true,
                }
            } else {
                MediaError {
                    message: t("Audiobookshelf nicht erreichbar: {reason}", &[("reason", &e)]),
                    timeout: false,
                }
            }
        })?;
    match r.status {
        401 | 403 => fail(t("Audiobookshelf: API-Token ungültig oder ohne Admin-Rechte", &[])),
        s if !(200..300).contains(&s) => fail(format!("Audiobookshelf: {}", http::status_text(s))),
        _ => Ok(if r.body.iter().all(u8::is_ascii_whitespace) {
            json!({})
        } else {
            r.json().unwrap_or(json!({}))
        }),
    }
}

/// (when read, library id, item id -> {title, author, asin, duration})
type ItemCache = (f64, String, HashMap<String, Value>);

pub struct Abs {
    db: Db,
    debounce: Debounce,
    pub last: Arc<Mutex<Option<String>>>,
    items: Mutex<Option<ItemCache>>,
    /// book folders (relative to the library) Hörwerk took out, with when: their Audiobookshelf entries go too,
    /// instead of staying behind as "missing" – once Audiobookshelf itself finds them missing
    gone: Mutex<BTreeMap<String, f64>>,
    /// book folders Hörwerk gave a new picture (with its file name and since when): Audiobookshelf keeps resized
    /// copies of a cover until the cover is set anew through its API, a cover.jpg rewritten in place goes unnoticed –
    /// so after its scan the cover is set again
    covers: Mutex<BTreeMap<String, (String, f64)>>,
    /// a later look at the entries still waiting is planned
    rechecking: AtomicBool,
}

/// How long an entry of a folder Hörwerk took out may wait for Audiobookshelf to call it missing (a big library's
/// scan takes minutes); after that it is left alone.
const GONE_PATIENCE: f64 = 3600.0;

impl Abs {
    pub fn new(db: Db) -> Self {
        Abs {
            db,
            debounce: Debounce::new(),
            last: Arc::new(Mutex::new(None)),
            items: Mutex::new(None),
            gone: Mutex::new(BTreeMap::new()),
            covers: Mutex::new(BTreeMap::new()),
            rechecking: AtomicBool::new(false),
        }
    }

    /// Hörwerk took this book folder out of the library (replaced by a new copy, deleted, taken back).
    pub fn forget_later(&self, rel: &str) {
        let rel = rel.trim_matches('/');
        if self.configured() && !rel.is_empty() && rel != "." {
            self.gone
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .entry(rel.to_string())
                .or_insert_with(now);
        }
    }

    /// Hörwerk put a new picture (`name`: cover.jpg or cover.png) into this book folder.
    pub fn cover_changed(&self, rel: &str, name: &str) {
        let rel = rel.trim_matches('/');
        if self.configured() && !rel.is_empty() && rel != "." {
            self.covers
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .insert(rel.to_string(), (name.to_string(), now()));
        }
    }

    /// Entries of folders Hörwerk took out are still waiting for Audiobookshelf to call them missing, or new
    /// pictures for it to read in.
    pub fn waiting(&self) -> bool {
        !self.gone.lock().unwrap_or_else(|p| p.into_inner()).is_empty()
            || !self.covers.lock().unwrap_or_else(|p| p.into_inner()).is_empty()
    }

    fn requeue_covers(&self, waiting: BTreeMap<String, (String, f64)>) {
        let t = now();
        let mut covers = self.covers.lock().unwrap_or_else(|p| p.into_inner());
        for (rel, (name, since)) in waiting {
            if t - since < GONE_PATIENCE {
                // a newer picture of the same book, noted meanwhile, wins
                covers.entry(rel).or_insert((name, since));
            }
        }
    }

    /// The new pictures become the covers of their Audiobookshelf entries: once it has read the file in (until then
    /// it is looked at again later), the cover is taken off first where it is the same path – only that drops the
    /// resized copies of the old picture – and set again. Returns how many were set. Blocking.
    pub fn refresh_covers(&self) -> Res<usize> {
        let pending: BTreeMap<String, (String, f64)> =
            std::mem::take(&mut *self.covers.lock().unwrap_or_else(|p| p.into_inner()));
        if pending.is_empty() || !self.configured() {
            return Ok(0);
        }
        let items = match self.all_items() {
            Ok(i) => i,
            Err(e) => {
                self.requeue_covers(pending);
                return Err(e);
            }
        };
        let c = self.load();
        let (url, token) = (base(&text_of(&c["url"])), text_of(&c["token"]));
        let mut later = BTreeMap::new();
        let mut n = 0;
        for (rel, (name, since)) in pending {
            let item = items.iter().find(|item| {
                let path = text_of(&item["path"]).replace('\\', "/");
                text_of(&item["relPath"]).replace('\\', "/").trim_matches('/') == rel
                    || path.ends_with(&format!("/{rel}"))
            });
            let Some(id) = item.map(|i| text_of(&i["id"])).filter(|id| !id.is_empty()) else {
                later.insert(rel, (name, since)); // not read in yet
                continue;
            };
            match Self::set_cover(&url, &token, &id, &name) {
                Ok(true) => {
                    n += 1;
                    text::info("Audiobookshelf", &t("Cover übernommen: {path}", &[("path", &rel)]));
                }
                Ok(false) => {
                    later.insert(rel, (name, since));
                }
                Err(e) => {
                    text::warn("Audiobookshelf", &e.message);
                    later.insert(rel, (name, since));
                }
            }
        }
        self.requeue_covers(later);
        Ok(n)
    }

    /// The picture `name` in the folder of item `id` as its cover; false while Audiobookshelf has not read it in.
    fn set_cover(url: &str, token: &str, id: &str, name: &str) -> Res<bool> {
        let at = format!("{url}/api/items/{}", quote(id));
        let item = abs_call("GET", &at, token, 15)?;
        let folder = text_of(&item["path"]).replace('\\', "/");
        if folder.is_empty() {
            return Ok(false);
        }
        let cover = format!("{}/{name}", folder.trim_end_matches('/'));
        let read_in = item["libraryFiles"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|f| text_of(&f["metadata"]["path"]).replace('\\', "/") == cover);
        if !read_in {
            return Ok(false);
        }
        let at = format!("{at}/cover");
        if text_of(&item["media"]["coverPath"]).replace('\\', "/") == cover {
            abs_call("DELETE", &at, token, 15)?;
        }
        abs_send("PATCH", &at, token, 15, Some(&json!({"cover": cover})))?;
        Ok(true)
    }

    fn requeue(&self, waiting: impl IntoIterator<Item = (String, f64)>) {
        let t = now();
        let mut gone = self.gone.lock().unwrap_or_else(|p| p.into_inner());
        for (rel, since) in waiting {
            if t - since < GONE_PATIENCE {
                let e = gone.entry(rel).or_insert(since);
                *e = e.min(since);
            }
        }
    }

    /// The entries of the folders Hörwerk took out are removed from Audiobookshelf (only the entry – no file is
    /// touched: `hard` is not set). A folder that is back on disk (the new copy was filed under the same name,
    /// or filing failed and the old one was put back) keeps its entry. So does one Audiobookshelf does not call
    /// missing: a renamed folder it has not looked at yet is still that book – it follows the folder and keeps its
    /// place under "recently added"; it is looked at again later. Returns how many were removed. Blocking.
    pub fn drop_gone(&self, root: &std::path::Path) -> Res<usize> {
        let gone: BTreeMap<String, f64> = std::mem::take(&mut *self.gone.lock().unwrap_or_else(|p| p.into_inner()))
            .into_iter()
            .filter(|(rel, _)| !root.as_os_str().is_empty() && !root.join(rel).exists())
            .collect();
        if gone.is_empty() || !self.configured() {
            return Ok(0);
        }
        let c = self.load();
        let lib = text_of(&c["library"]);
        let mut doomed: Vec<(String, String)> = Vec::new();
        let mut waiting: BTreeMap<String, f64> = BTreeMap::new();
        for page in 0..200 {
            let data = match self.api(&format!(
                "/api/libraries/{}/items?minified=1&limit=500&page={page}",
                quote(&lib)
            )) {
                Ok(d) => d,
                Err(e) => {
                    self.requeue(gone);
                    return Err(e);
                }
            };
            let results = data["results"].as_array().cloned().unwrap_or_default();
            for item in &results {
                let (id, path) = (text_of(&item["id"]), text_of(&item["path"]).replace('\\', "/"));
                let rel = text_of(&item["relPath"]).replace('\\', "/");
                let Some((g, since)) = gone
                    .iter()
                    .find(|(g, _)| rel.trim_matches('/') == g.as_str() || path.ends_with(&format!("/{g}")))
                else {
                    continue;
                };
                if id.is_empty() {
                    continue;
                }
                if item["isMissing"] == true {
                    doomed.push((id, if rel.is_empty() { path } else { rel }));
                } else {
                    waiting.insert(g.clone(), *since);
                }
            }
            if results.len() < 500 {
                break;
            }
        }
        self.requeue(waiting);
        let mut n = 0;
        for (id, rel) in &doomed {
            let url = format!("{}/api/items/{}", base(&text_of(&c["url"])), quote(id));
            match abs_call("DELETE", &url, &text_of(&c["token"]), 15) {
                Ok(_) => {
                    n += 1;
                    text::info("Audiobookshelf", &t("Eintrag entfernt: {path}", &[("path", rel)]));
                }
                Err(e) => text::warn("Audiobookshelf", &e.message),
            }
        }
        if n > 0 {
            *self.items.lock().unwrap_or_else(|p| p.into_inner()) = None;
        }
        Ok(n)
    }

    /// Every item of the chosen library, minified (one page after the other). Blocking.
    fn all_items(&self) -> Res<Vec<Value>> {
        let lib = text_of(&self.load()["library"]);
        let mut out = Vec::new();
        for page in 0..200 {
            let data = self.api(&format!(
                "/api/libraries/{}/items?minified=1&limit=500&page={page}",
                quote(&lib)
            ))?;
            let results = data["results"].as_array().cloned().unwrap_or_default();
            let n = results.len();
            out.extend(results);
            if n < 500 {
                break;
            }
        }
        Ok(out)
    }

    /// The entries Audiobookshelf shows as missing whose folder is gone from the library on Hörwerk's side too –
    /// each with the book that replaced it, where one is there (`entries`: Hörwerk's library). Blocking.
    pub fn orphans(&self, root: &std::path::Path, entries: &[Value]) -> Res<Vec<Value>> {
        if !self.configured() {
            return fail(t("Audiobookshelf ist noch nicht eingerichtet", &[]));
        }
        // a library that cannot be read right now (a share not mounted) must not make every entry look orphaned
        if root.as_os_str().is_empty() || std::fs::read_dir(root).map_or(true, |mut d| d.next().is_none()) {
            return fail(t("Die Bibliothek ist gerade nicht lesbar – nichts entfernt", &[]));
        }
        let items = self.all_items()?;
        orphans_of(&items, &|rel| root.join(rel).exists(), entries).map_err(|m| MediaError {
            message: m,
            timeout: false,
        })
    }

    /// Both directions at once: the orphaned entries (see `orphans`) and the books of the library Audiobookshelf
    /// does not show at all (`unseen` – not read in yet, or a folder it cannot see). Where one side cannot be
    /// trusted (the two look at different folders), its list stays empty and `note` says why. Blocking.
    pub fn reconcile(&self, root: &std::path::Path, entries: &[Value]) -> Res<Value> {
        if !self.configured() {
            return fail(t("Audiobookshelf ist noch nicht eingerichtet", &[]));
        }
        if root.as_os_str().is_empty() || std::fs::read_dir(root).map_or(true, |mut d| d.next().is_none()) {
            return fail(t("Die Bibliothek ist gerade nicht lesbar – nichts entfernt", &[]));
        }
        let items = self.all_items()?;
        let mut notes: Vec<String> = Vec::new();
        let orphans = orphans_of(&items, &|rel| root.join(rel).exists(), entries).unwrap_or_else(|m| {
            notes.push(m);
            Vec::new()
        });
        let unseen = unseen_of(&items, entries).unwrap_or_else(|m| {
            notes.push(m);
            Vec::new()
        });
        Ok(
            json!({"orphans": orphans, "unseen": unseen, "items": items.len(), "books": entries.len(),
                  "note": notes.first()}),
        )
    }

    /// Remove the entries with these ids from Audiobookshelf – only those that are still orphaned (looked up again
    /// right now); the files are never touched. Returns how many were removed. Blocking.
    pub fn remove_orphans(&self, root: &std::path::Path, entries: &[Value], ids: &[String]) -> Res<usize> {
        let c = self.load();
        let mut n = 0;
        for o in self.orphans(root, entries)? {
            let id = text_of(&o["id"]);
            if !ids.contains(&id) {
                continue;
            }
            let url = format!("{}/api/items/{}", base(&text_of(&c["url"])), quote(&id));
            match abs_call("DELETE", &url, &text_of(&c["token"]), 15) {
                Ok(_) => {
                    n += 1;
                    text::info(
                        "Audiobookshelf",
                        &t("Eintrag entfernt: {path}", &[("path", &text_of(&o["path"]))]),
                    );
                }
                Err(e) => text::warn("Audiobookshelf", &e.message),
            }
        }
        if n > 0 {
            *self.items.lock().unwrap_or_else(|p| p.into_inner()) = None;
        }
        Ok(n)
    }

    /// After a scan: the orphaned entries whose book is in the library again under another folder (replaced,
    /// renamed, corrected) go by themselves – also when Hörwerk was restarted before the scan and forgot them.
    pub fn drop_replaced(&self, root: &std::path::Path, entries: &[Value]) -> Res<usize> {
        let ids: Vec<String> = self
            .orphans(root, entries)?
            .iter()
            .filter(|o| !o["replaced_by"].is_null())
            .map(|o| text_of(&o["id"]))
            .collect();
        if ids.is_empty() {
            return Ok(0);
        }
        self.remove_orphans(root, entries, &ids)
    }

    fn load(&self) -> Map<String, Value> {
        self.db
            .get("abs")
            .and_then(|v| v.as_object().cloned())
            .unwrap_or_default()
    }

    pub fn configured(&self) -> bool {
        let c = self.load();
        truthy(c.get("url")) && truthy(c.get("token")) && truthy(c.get("library"))
    }

    pub fn public_config(&self) -> Value {
        let c = self.load();
        let g = |k: &str| c.get(k).map(text_of).unwrap_or_default();
        json!({"url": g("url"), "library": g("library"), "library_name": g("library_name"), "token_set": truthy(c.get("token")),
               "configured": self.configured(), "last": *self.last.lock().unwrap_or_else(|p| p.into_inner())})
    }

    /// Would `update_config` take this? (Nothing is stored – a refused save must change nothing.)
    pub fn validate(new: &Value) -> Res<()> {
        http::check_address(&text_of(&new["url"]), "http://tower:13378").or_else(fail)
    }

    /// Saving this would delete the saved token.
    pub fn drops_token(&self, new: &Value) -> bool {
        drops_token(&self.load(), text_of(&new["url"]).trim(), new)
    }

    pub fn update_config(&self, new: &Value) -> Value {
        let old = self.load();
        let url = http::lower_scheme(text_of(&new["url"]).trim());
        let keep = kept_token(&old, &url);
        let token = text_of(&new["token"]).trim().to_string();
        let name = if truthy(new.get("library_name")) {
            text_of(&new["library_name"])
        } else {
            old.get("library_name").map(text_of).unwrap_or_default()
        };
        let _ = self.db.put(
            "abs",
            &json!({"url": url, "library": text_of(&new["library"]).trim(), "library_name": name,
                                           "token": if token.is_empty() { keep } else { token }}),
        );
        self.public_config()
    }

    fn api(&self, path: &str) -> Res<Value> {
        let c = self.load();
        if !truthy(c.get("url")) || !truthy(c.get("token")) {
            return fail(t("Audiobookshelf ist noch nicht eingerichtet", &[]));
        }
        abs_call(
            "GET",
            &format!("{}{path}", base(&text_of(&c["url"]))),
            &text_of(&c["token"]),
            15,
        )
    }

    pub fn libraries(&self) -> Res<Vec<Value>> {
        let data = self.api("/api/libraries")?;
        let libs = if data.is_object() {
            data["libraries"].clone()
        } else {
            data
        };
        if !libs.is_array() {
            // an HTML page, or JSON of something else: not Audiobookshelf
            return fail(t("Audiobookshelf: die Adresse antwortet nicht wie Audiobookshelf", &[]));
        }
        Ok(libs
            .as_array()
            .into_iter()
            .flatten()
            .filter(|l| l.is_object() && truthy(l.get("id")))
            .map(|l| json!({"id": text_of(&l["id"]), "name": text_of(&l["name"]), "type": l["mediaType"]}))
            .collect())
    }

    /// Check the connection; pick the only book library when none is chosen yet.
    pub fn test(&self) -> Res<String> {
        let libs: Vec<Value> = self
            .libraries()?
            .into_iter()
            .filter(|l| l["type"].is_null() || l["type"] == "book")
            .collect();
        let mut c = self.load();
        if !truthy(c.get("library")) && libs.len() == 1 {
            c.insert("library".into(), libs[0]["id"].clone());
            c.insert("library_name".into(), libs[0]["name"].clone());
            let _ = self.db.put("abs", &Value::Object(c));
            return Ok(t(
                "verbunden, Bibliothek „{name}“ gewählt",
                &[("name", libs[0]["name"].as_str().unwrap_or(""))],
            ));
        }
        if let Some(chosen) = libs.iter().find(|l| Some(&l["id"]) == c.get("library")) {
            c.insert("library_name".into(), chosen["name"].clone());
            let _ = self.db.put("abs", &Value::Object(c));
            return Ok(t(
                "verbunden, Bibliothek „{name}“",
                &[("name", chosen["name"].as_str().unwrap_or(""))],
            ));
        }
        let names: Vec<String> = libs
            .iter()
            .map(|l| format!("{} ({})", text_of(&l["name"]), text_of(&l["id"])))
            .collect();
        Ok(t(
            "verbunden – bitte Bibliothek wählen: {names}",
            &[(
                "names",
                &if names.is_empty() {
                    "keine".to_string()
                } else {
                    names.join(", ")
                },
            )],
        ))
    }

    /// Audiobookshelf answers when the scan is finished – a big library takes minutes. Blocking.
    pub fn scan_now(&self) -> Option<String> {
        if !self.configured() {
            return None;
        }
        let c = self.load();
        let url = format!(
            "{}/api/libraries/{}/scan",
            base(&text_of(&c["url"])),
            quote(&text_of(&c["library"]))
        );
        let (last, error) = match abs_call("POST", &url, &text_of(&c["token"]), 10) {
            Ok(_) => (t("Einlesen abgeschlossen", &[]), None),
            Err(e) if e.timeout => (t("Einlesen läuft", &[]), None),
            Err(e) => {
                text::warn("Audiobookshelf", &e.message);
                (e.message.clone(), Some(e.message))
            }
        };
        *self.last.lock().unwrap_or_else(|p| p.into_inner()) = Some(last);
        error
    }

    pub fn users(&self) -> Res<Vec<Value>> {
        let data = self.api("/api/users")?;
        let users = if data.is_object() { data["users"].clone() } else { data };
        Ok(users
            .as_array()
            .into_iter()
            .flatten()
            .filter(|u| u.is_object() && truthy(u.get("id")))
            .map(|u| json!({"id": text_of(&u["id"]), "name": text_of(&u["username"]), "active": u.get("isActive").cloned().unwrap_or(json!(true))}))
            .collect())
    }

    /// The user's progress per book (no podcast episodes).
    pub fn progress(&self, user_id: &str) -> Res<Vec<Value>> {
        let data = self.api(&format!("/api/users/{}", quote(user_id)))?;
        Ok(data["mediaProgress"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|p| p.is_object() && !truthy(p.get("episodeId")))
            .cloned()
            .collect())
    }

    pub fn listening_stats(&self, user_id: &str) -> Res<Value> {
        let data = self.api(&format!("/api/users/{}/listening-stats", quote(user_id)))?;
        Ok(if data.is_object() { data } else { json!({}) })
    }

    /// id -> {title, author, asin, duration} of the chosen library (cached for 10 minutes).
    pub fn library_items(&self) -> Res<HashMap<String, Value>> {
        let c = self.load();
        let lib = c.get("library").map(text_of).unwrap_or_default();
        if let Some((at, l, items)) = self.items.lock().unwrap_or_else(|p| p.into_inner()).as_ref()
            && *at > now() - 600.0
            && *l == lib
        {
            return Ok(items.clone());
        }
        let mut out = HashMap::new();
        if !lib.is_empty() {
            for page in 0..200 {
                let data = self.api(&format!(
                    "/api/libraries/{}/items?minified=1&limit=500&page={page}",
                    quote(&lib)
                ))?;
                let results = data["results"].as_array().cloned().unwrap_or_default();
                for item in &results {
                    let media = &item["media"];
                    let meta = &media["metadata"];
                    let asin = text_of(&meta["asin"]).to_uppercase();
                    out.insert(text_of(&item["id"]), json!({"title": text_of(&meta["title"]), "author": text_of(&meta["authorName"]),
                                                            "asin": if asin.is_empty() { Value::Null } else { json!(asin) },
                                                            "duration": media["duration"].as_f64().unwrap_or(0.0),
                                                            "genres": meta["genres"].as_array().cloned().unwrap_or_default()}));
                }
                if results.len() < 500 {
                    break;
                }
            }
        }
        *self.items.lock().unwrap_or_else(|p| p.into_inner()) = Some((now(), lib, out.clone()));
        Ok(out)
    }

    /// {id, name} of the Audiobookshelf account these credentials belong to (nothing is stored). Blocking.
    pub fn check_login(&self, username: &str, password: &str) -> Res<Value> {
        let c = self.load();
        if !truthy(c.get("url")) {
            return fail(t("Audiobookshelf ist noch nicht eingerichtet", &[]));
        }
        let r = http::post(&format!("{}/login", base(&text_of(&c["url"]))))
            .json(&json!({"username": username, "password": password}))
            .header("Accept", "application/json")
            .timeout(15)
            .no_redirect()
            .limit(1 << 20)
            .send()
            .map_err(|e| MediaError {
                message: t("Audiobookshelf nicht erreichbar: {reason}", &[("reason", &e)]),
                timeout: false,
            })?;
        match r.status {
            401 | 403 => return fail(t("Audiobookshelf: Benutzername oder Passwort falsch", &[])),
            429 => return fail(t("Audiobookshelf: zu viele Versuche – bitte später noch einmal", &[])),
            s if !(200..300).contains(&s) => return fail(format!("Audiobookshelf: {}", http::status_text(s))),
            _ => {}
        }
        let user = r.json().map(|d| d["user"].clone()).unwrap_or(Value::Null);
        if !truthy(user.get("id")) {
            return fail(t("Audiobookshelf: unerwartete Antwort", &[]));
        }
        let name = if truthy(user.get("username")) {
            text_of(&user["username"])
        } else {
            username.to_string()
        };
        Ok(json!({"id": text_of(&user["id"]), "name": name}))
    }
}

// -- Plex ---------------------------------------------------------------------------------------------

fn plex_call(method: &str, url: &str, token: &str) -> Res<Value> {
    plex_send(method, url, token, None)
}

fn plex_send(method: &str, url: &str, token: &str, body: Option<(&str, Vec<u8>)>) -> Res<Value> {
    let mut call = http::Call::new(method, url);
    if let Some((ctype, data)) = body {
        call = call.body(ctype, data);
    }
    let r = call
        .header("X-Plex-Token", token)
        .header("Accept", "application/json")
        .header("X-Plex-Product", "Hoerwerk")
        .header("X-Plex-Client-Identifier", "hoerwerk")
        .timeout(15)
        .no_redirect()
        .limit(4 << 20)
        .send()
        .map_err(|e| MediaError {
            message: t("Plex nicht erreichbar: {reason}", &[("reason", &e)]),
            timeout: e == http::timeout_text(),
        })?;
    match r.status {
        401 | 403 => fail(t("Plex: Token ungültig", &[])),
        s if !(200..300).contains(&s) => fail(format!("Plex: {}", http::status_text(s))),
        _ => Ok(if r.body.iter().all(u8::is_ascii_whitespace) {
            json!({})
        } else {
            r.json().unwrap_or(json!({}))
        }),
    }
}

pub struct Plex {
    db: Db,
    debounce: Debounce,
    pub last: Arc<Mutex<Option<String>>>,
    /// books Hörwerk rewrote (folder relative to the library -> when first seen, when rewritten): Plex may take a
    /// changed file for a new one and put the book under "recently added" – it gets its date back after the scan
    kept: Mutex<BTreeMap<String, (f64, f64)>>,
    /// book folders Hörwerk gave a new picture (with its file name and since when): Plex keeps showing the picture
    /// it chose before, so after the scan the new one is uploaded to the book's album and locked there
    covers: Mutex<BTreeMap<String, (String, f64)>>,
}

/// Plex's date of a rewritten book is put back when it is this much later than the time Hörwerk first saw it.
const ADDED_SLACK: f64 = 3600.0;

impl Plex {
    pub fn new(db: Db) -> Self {
        Plex {
            db,
            debounce: Debounce::new(),
            last: Arc::new(Mutex::new(None)),
            kept: Mutex::new(BTreeMap::new()),
            covers: Mutex::new(BTreeMap::new()),
        }
    }

    /// Hörwerk put a new picture (`name`: cover.jpg or cover.png) into this book folder.
    pub fn cover_changed(&self, rel: &str, name: &str) {
        let rel = rel.trim_matches('/');
        if self.configured() && !rel.is_empty() && rel != "." {
            self.covers
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .insert(rel.to_string(), (name.to_string(), now()));
        }
    }

    /// After a scan: the new pictures are uploaded to their books' albums – Plex shows an uploaded picture – and the
    /// picture is locked, so a refresh does not put an older one back. An album is looked for by its title
    /// (`title_of` the folder) and among the newest, and taken only when its tracks lie in that folder; one Plex
    /// has not read in yet is tried at a later scan. Returns how many were set. Blocking.
    pub fn refresh_covers(&self, root: &std::path::Path, title_of: &dyn Fn(&str) -> String) -> Res<usize> {
        let pending: BTreeMap<String, (String, f64)> =
            std::mem::take(&mut *self.covers.lock().unwrap_or_else(|p| p.into_inner()));
        if pending.is_empty() || !self.configured() || root.as_os_str().is_empty() {
            return Ok(0);
        }
        self.wait_scanned();
        let c = self.load();
        let (b, key, token) = (
            base(&text_of(&c["url"])),
            quote(&text_of(&c["section"])),
            text_of(&c["token"]),
        );
        let mut later = BTreeMap::new();
        let mut n = 0;
        let mut failed = None;
        for (rel, (name, since)) in pending {
            let Ok(data) = std::fs::read(root.join(&rel).join(&name)) else {
                continue; // the picture is gone again
            };
            match self.album_of(&key, &rel, &title_of(&rel)) {
                Ok(Some(id)) => {
                    let ctype = if name.ends_with(".png") {
                        "image/png"
                    } else {
                        "image/jpeg"
                    };
                    let set = plex_send(
                        "POST",
                        &format!("{b}/library/metadata/{}/posters", quote(&id)),
                        &token,
                        Some((ctype, data)),
                    )
                    .and_then(|_| {
                        plex_call(
                            "PUT",
                            &format!("{b}/library/sections/{key}/all?type=9&id={}&thumb.locked=1", quote(&id)),
                            &token,
                        )
                    });
                    match set {
                        Ok(_) => {
                            n += 1;
                            text::info("Plex", &t("Cover übernommen: {path}", &[("path", &rel)]));
                        }
                        Err(e) => {
                            failed = Some(e);
                            later.insert(rel, (name, since));
                        }
                    }
                }
                Ok(None) => {
                    later.insert(rel, (name, since));
                }
                Err(e) => {
                    failed = Some(e);
                    later.insert(rel, (name, since));
                }
            }
        }
        let t0 = now();
        let mut covers = self.covers.lock().unwrap_or_else(|p| p.into_inner());
        for (rel, (name, since)) in later {
            if t0 - since < 86_400.0 {
                covers.entry(rel).or_insert((name, since)); // a newer picture noted meanwhile wins
            }
        }
        drop(covers);
        match failed {
            Some(e) => Err(e),
            None => Ok(n),
        }
    }

    /// The rating key of the album whose tracks lie in the book folder `rel`: among those of its title, else among
    /// the newest of the section.
    fn album_of(&self, key: &str, rel: &str, title: &str) -> Res<Option<String>> {
        let one = BTreeMap::from([(rel.to_string(), ())]);
        let mut looks = Vec::new();
        if !title.trim().is_empty() {
            looks.push(format!(
                "/library/sections/{key}/all?type=9&{}",
                crate::audible::form(&[("title", title.trim().to_string())])
            ));
        }
        looks.push(format!(
            "/library/sections/{key}/all?type=9&sort=addedAt:desc&X-Plex-Container-Start=0&X-Plex-Container-Size=50"
        ));
        let mut seen = BTreeSet::new();
        for look in looks {
            let albums = self.get(&look)?;
            for album in albums["MediaContainer"]["Metadata"].as_array().into_iter().flatten() {
                let id = text_of(&album["ratingKey"]);
                if id.is_empty() || !seen.insert(id.clone()) {
                    continue;
                }
                let tracks = self.get(&format!("/library/metadata/{}/children", quote(&id)))?;
                let inside = tracks["MediaContainer"]["Metadata"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .flat_map(part_files)
                    .any(|f| kept_folder(&one, &f).is_some());
                if inside {
                    return Ok(Some(id));
                }
            }
        }
        Ok(None)
    }

    /// Hörwerk rewrote this book (tags, chapters, cover, filed anew): it is not new.
    pub fn keep_added(&self, rel: &str, first_seen: f64) {
        let rel = rel.trim_matches('/');
        if self.configured() && !rel.is_empty() && rel != "." && first_seen > 0.0 {
            self.kept
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .insert(rel.to_string(), (first_seen, now()));
        }
    }

    /// Blocks until Plex has read the files after a scan was asked for (at most 15 minutes). Blocking.
    pub fn wait_scanned(&self) {
        let c = self.load();
        std::thread::sleep(Duration::from_secs(2));
        let end = now() + 900.0;
        while now() < end
            && self
                .sections()
                .ok()
                .and_then(|s| s.into_iter().find(|x| x["key"] == c["section"]))
                .is_some_and(|s| s["refreshing"] == true)
        {
            std::thread::sleep(Duration::from_secs(5));
        }
    }

    /// After a scan: the books Hörwerk rewrote that Plex now dates as just added get back the date Hörwerk first
    /// saw them (album and tracks; music libraries only, where Plex keeps audiobooks). Returns how many. Blocking.
    pub fn restore_added(&self) -> Res<usize> {
        let kept = self.kept.lock().unwrap_or_else(|p| p.into_inner()).clone();
        if kept.is_empty() || !self.configured() {
            return Ok(0);
        }
        let c = self.load();
        let (b, key, token) = (
            base(&text_of(&c["url"])),
            quote(&text_of(&c["section"])),
            text_of(&c["token"]),
        );
        let section = |secs: Vec<Value>| secs.into_iter().find(|x| x["key"] == c["section"]);
        if section(self.sections()?).is_none_or(|s| s["type"] != "artist") {
            self.kept.lock().unwrap_or_else(|p| p.into_inner()).clear();
            return Ok(0);
        }
        // the dates are only there once Plex has read the files
        self.wait_scanned();
        let since = kept.values().map(|(_, at)| *at).fold(f64::MAX, f64::min) - 300.0;
        let albums = self.get(&format!(
            "/library/sections/{key}/all?type=9&sort=addedAt:desc&X-Plex-Container-Start=0&X-Plex-Container-Size=200"
        ))?;
        let edit = |kind: u8, id: &str, when: f64| {
            plex_call(
                "PUT",
                &format!(
                    "{b}/library/sections/{key}/all?type={kind}&id={}&addedAt.value={}&addedAt.locked=1",
                    quote(id),
                    when as i64
                ),
                &token,
            )
        };
        let (mut done, mut n) = (BTreeSet::new(), 0);
        for album in albums["MediaContainer"]["Metadata"].as_array().into_iter().flatten() {
            let added = album["addedAt"].as_f64().unwrap_or(0.0);
            if added < since {
                break; // sorted newest first: the rest was there before
            }
            let id = text_of(&album["ratingKey"]);
            let tracks = self.get(&format!("/library/metadata/{}/children", quote(&id)))?;
            let tracks = tracks["MediaContainer"]["Metadata"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            let Some(rel) = tracks.iter().flat_map(part_files).find_map(|f| kept_folder(&kept, &f)) else {
                continue;
            };
            let first = kept[&rel].0;
            done.insert(rel);
            if added > first + ADDED_SLACK {
                edit(9, &id, first)?;
                n += 1;
            }
            for track in &tracks {
                if track["addedAt"].as_f64().unwrap_or(0.0) > first + ADDED_SLACK {
                    edit(10, &text_of(&track["ratingKey"]), first)?;
                }
            }
        }
        let checked = now();
        self.kept
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .retain(|rel, (_, at)| !done.contains(rel) && checked - *at < 86_400.0);
        if n > 0 {
            text::info(
                "Plex",
                &t(
                    "„Hinzugefügt am“ von {n} überarbeiteten Hörbüchern zurückgesetzt",
                    &[("n", &n.to_string())],
                ),
            );
        }
        Ok(n)
    }

    fn load(&self) -> Map<String, Value> {
        self.db
            .get("plex")
            .and_then(|v| v.as_object().cloned())
            .unwrap_or_default()
    }

    pub fn configured(&self) -> bool {
        let c = self.load();
        truthy(c.get("url")) && truthy(c.get("token")) && truthy(c.get("section"))
    }

    pub fn public_config(&self) -> Value {
        let c = self.load();
        let g = |k: &str| c.get(k).map(text_of).unwrap_or_default();
        json!({"url": g("url"), "section": g("section"), "section_name": g("section_name"), "empty_trash": truthy(c.get("empty_trash")),
               "token_set": truthy(c.get("token")), "configured": self.configured(),
               "last": *self.last.lock().unwrap_or_else(|p| p.into_inner())})
    }

    /// The address as it is stored (scheme in lower case, only the server) – or why it is no address.
    fn clean_url(new: &Value) -> Res<String> {
        let typed = text_of(&new["url"]);
        http::check_address(&typed, "http://tower:32400").or_else(fail)?;
        let mut url = base(&typed);
        if !url.is_empty() {
            // "http://tower:32400/web/index.html" -> the server
            let (scheme, rest) = url.split_once("://").unwrap_or(("http", ""));
            url = format!("{scheme}://{}", rest.split(['/', '?', '#']).next().unwrap_or(""));
        }
        Ok(url)
    }

    /// Would `update_config` accept this? (Nothing is stored – a refused save must change nothing.)
    pub fn validate(new: &Value) -> Res<()> {
        Self::clean_url(new).map(|_| ())
    }

    /// Saving this would delete the saved token.
    pub fn drops_token(&self, new: &Value) -> bool {
        Self::clean_url(new).is_ok_and(|url| drops_token(&self.load(), &url, new))
    }

    pub fn update_config(&self, new: &Value) -> Res<Value> {
        let old = self.load();
        let url = Self::clean_url(new)?;
        let keep = kept_token(&old, &url);
        let section = text_of(&new["section"]).trim().to_string();
        let name = if Some(&json!(section)) == old.get("section") {
            old.get("section_name").map(text_of).unwrap_or_default()
        } else {
            String::new()
        };
        let token = text_of(&new["token"]).trim().to_string();
        let _ = self.db.put(
            "plex",
            &json!({"url": url, "section": section, "section_name": name, "empty_trash": truthy(new.get("empty_trash")),
                                            "token": if token.is_empty() { keep } else { token }}),
        );
        Ok(self.public_config())
    }

    fn get(&self, path: &str) -> Res<Value> {
        let c = self.load();
        if !truthy(c.get("url")) || !truthy(c.get("token")) {
            return fail(t("Plex ist noch nicht eingerichtet", &[]));
        }
        plex_call(
            "GET",
            &format!("{}{path}", base(&text_of(&c["url"]))),
            &text_of(&c["token"]),
        )
    }

    pub fn sections(&self) -> Res<Vec<Value>> {
        let data = self.get("/library/sections")?;
        if !data["MediaContainer"].is_object() {
            return fail(t("Plex: die Adresse antwortet nicht wie Plex", &[]));
        }
        Ok(data["MediaContainer"]["Directory"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|d| d.is_object() && truthy(d.get("key")))
            .map(|d| {
                let paths: Vec<String> = d["Location"].as_array().into_iter().flatten().filter(|l| l.is_object()).map(|l| text_of(&l["path"])).collect();
                json!({"key": text_of(&d["key"]), "title": text_of(&d["title"]), "type": d["type"], "refreshing": truthy(d.get("refreshing")), "paths": paths})
            })
            .collect())
    }

    /// Check the connection; pick the audiobook library when it is clear which one it is.
    pub fn test(&self) -> Res<String> {
        let secs = self.sections()?;
        let mut c = self.load();
        if let Some(chosen) = secs.iter().find(|s| Some(&s["key"]) == c.get("section")) {
            c.insert("section_name".into(), chosen["title"].clone());
            let _ = self.db.put("plex", &Value::Object(c));
            return Ok(t(
                "verbunden, Mediathek „{name}“",
                &[("name", chosen["title"].as_str().unwrap_or(""))],
            ));
        }
        let music: Vec<&Value> = secs.iter().filter(|s| s["type"] == "artist").collect(); // Plex keeps audiobooks in music libraries
        let named: Vec<&Value> = music
            .iter()
            .copied()
            .filter(|s| {
                let paths: Vec<String> = s["paths"].as_array().into_iter().flatten().map(text_of).collect();
                rx::is_match(
                    rx!(r"(?i)h(ö|oe)rb|audio ?book|book"),
                    &format!("{}{}", text_of(&s["title"]), paths.join(" ")),
                )
            })
            .collect();
        let pick = if named.len() == 1 {
            named
        } else if music.len() == 1 {
            music
        } else {
            Vec::new()
        };
        if let Some(chosen) = pick.first() {
            c.insert("section".into(), chosen["key"].clone());
            c.insert("section_name".into(), chosen["title"].clone());
            let _ = self.db.put("plex", &Value::Object(c));
            return Ok(t(
                "verbunden, Mediathek „{name}“ gewählt",
                &[("name", chosen["title"].as_str().unwrap_or(""))],
            ));
        }
        let names: Vec<String> = secs
            .iter()
            .map(|s| format!("{} ({})", text_of(&s["title"]), text_of(&s["key"])))
            .collect();
        Ok(t(
            "verbunden – bitte Mediathek wählen: {names}",
            &[(
                "names",
                &if names.is_empty() {
                    "keine".to_string()
                } else {
                    names.join(", ")
                },
            )],
        ))
    }

    /// Refresh the section; with "empty trash" wait for the scan and remove entries whose files are gone. Blocking.
    /// Err: Plex was not told to read. Ok(Some): it reads, but the trash could not be emptied.
    pub fn scan_now(&self) -> Result<Option<String>, String> {
        if !self.configured() {
            return Ok(None);
        }
        let c = self.load();
        let (b, key, token) = (
            base(&text_of(&c["url"])),
            quote(&text_of(&c["section"])),
            text_of(&c["token"]),
        );
        let set = |m: String| *self.last.lock().unwrap_or_else(|p| p.into_inner()) = Some(m);
        if let Err(e) = plex_call("GET", &format!("{b}/library/sections/{key}/refresh"), &token) {
            text::warn("Plex", &e.message);
            set(e.message.clone());
            return Err(e.message);
        }
        set(t("Einlesen gestartet", &[]));
        text::info("Plex", &t("Plex-Mediathek wird neu eingelesen", &[]));
        if truthy(c.get("empty_trash")) {
            let end = now() + 900.0;
            std::thread::sleep(Duration::from_secs(2));
            while now() < end {
                let refreshing = self
                    .sections()
                    .ok()
                    .and_then(|s| s.into_iter().find(|x| x["key"] == c["section"]))
                    .is_some_and(|s| s["refreshing"] == true);
                if !refreshing {
                    if let Err(e) = plex_call("PUT", &format!("{b}/library/sections/{key}/emptyTrash"), &token) {
                        set(e.message.clone());
                        return Ok(Some(e.message));
                    }
                    set(t("Einlesen abgeschlossen, Papierkorb geleert", &[]));
                    text::info(
                        "Plex",
                        &t(
                            "Plex: Papierkorb geleert (entfernte Dateien sind aus der Mediathek verschwunden)",
                            &[],
                        ),
                    );
                    return Ok(None);
                }
                std::thread::sleep(Duration::from_secs(10));
            }
            set(t("Einlesen läuft noch – Papierkorb nicht geleert", &[]));
        }
        Ok(None)
    }

    /// The server's accounts (owner, Plex Home profiles, friends): [{id, name}].
    pub fn accounts(&self) -> Res<Vec<Value>> {
        let data = self.get("/accounts")?;
        Ok(data["MediaContainer"]["Account"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|a| a.is_object() && !matches!(text_of(&a["id"]).as_str(), "" | "0") && truthy(a.get("name")))
            .map(|a| json!({"id": text_of(&a["id"]), "name": text_of(&a["name"])}))
            .collect())
    }

    /// Is the audiobook library named? Without it Plex answers with everything an account played – music and films.
    pub fn has_library(&self) -> bool {
        truthy(self.load().get("section"))
    }

    /// What this account played to the end in the audiobook library, newest first – nothing while none is chosen.
    pub fn history(&self, account_id: &str, since: f64, limit: usize) -> Res<Vec<Value>> {
        let c = self.load();
        if !truthy(c.get("section")) {
            return Ok(Vec::new());
        }
        let params = vec![
            ("accountID", account_id.to_string()),
            ("sort", "viewedAt:desc".into()),
            ("X-Plex-Container-Start", "0".into()),
            ("X-Plex-Container-Size", limit.to_string()),
            ("librarySectionID", text_of(&c["section"])),
        ];
        let mut query = crate::audible::form(&params);
        if since > 0.0 {
            query.push_str(&format!("&viewedAt%3E={}", since as i64));
        }
        let data = self.get(&format!("/status/sessions/history/all?{query}"))?;
        let num = |v: &Value| {
            v.as_f64()
                .or_else(|| v.as_str().and_then(|x| x.parse().ok()))
                .unwrap_or(0.0)
        };
        Ok(data["MediaContainer"]["Metadata"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|m| m.is_object() && !(since > 0.0 && num(&m["viewedAt"]) < since))
            .map(|m| {
                let book_key = if truthy(m.get("parentRatingKey")) { text_of(&m["parentRatingKey"]) } else { text_of(&m["ratingKey"]) };
                let book = if truthy(m.get("parentTitle")) { text_of(&m["parentTitle"]) } else { text_of(&m["title"]) };
                json!({"key": text_of(&m["ratingKey"]), "book_key": book_key, "title": text_of(&m["title"]), "book": book,
                       "author": text_of(&m["grandparentTitle"]), "viewed": num(&m["viewedAt"]) as i64})
            })
            .collect())
    }

    /// Seconds per track (rating key); remembered, since a track's length does not change.
    /// Err: Plex does not answer (what was read so far is kept).
    pub fn durations(&self, keys: &[String], limit: usize) -> Res<HashMap<String, f64>> {
        let mut known: Map<String, Value> = self
            .db
            .get("plex_durations")
            .and_then(|v| v.as_object().cloned())
            .unwrap_or_default();
        let mut missing: Vec<&String> = Vec::new();
        for k in keys {
            if !k.is_empty() && !known.contains_key(k) && !missing.contains(&k) {
                missing.push(k);
            }
        }
        missing.truncate(limit);
        let gone = format!("Plex: {}", http::status_text(404));
        let mut silent = None;
        for k in &missing {
            // only a real answer is remembered: a length that could not be read is asked for again
            let d = match self.get(&format!("/library/metadata/{}", quote(k))) {
                Ok(data) if data["MediaContainer"].is_object() => data["MediaContainer"]["Metadata"][0]["duration"]
                    .as_f64()
                    .unwrap_or(0.0),
                Err(e) if e.message == gone => 0.0,
                Err(e) if e.timeout => {
                    silent = Some(e);
                    break;
                }
                _ => continue,
            };
            known.insert((*k).clone(), json!((d / 1000.0 * 10.0).round_ties_even() / 10.0));
        }
        if !missing.is_empty() {
            if known.len() > 20000 {
                let skip = known.len() - 20000;
                known = known.into_iter().skip(skip).collect();
            }
            let _ = self.db.put("plex_durations", &Value::Object(known.clone()));
        }
        if let Some(e) = silent {
            return Err(e);
        }
        Ok(keys
            .iter()
            .map(|k| (k.clone(), known.get(k).and_then(Value::as_f64).unwrap_or(0.0)))
            .collect())
    }
}

/// The files of a Plex track (its media parts), with forward slashes.
fn part_files(track: &Value) -> Vec<String> {
    track["Media"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|m| m["Part"].as_array().into_iter().flatten())
        .map(|p| text_of(&p["file"]).replace('\\', "/"))
        .filter(|f| !f.is_empty())
        .collect()
}

/// The rewritten book folder (relative to Hörwerk's library) a file Plex sees lies in – Plex may see the library
/// under another path, so the folder only has to end the file's directory.
fn kept_folder<V>(kept: &BTreeMap<String, V>, file: &str) -> Option<String> {
    let dir = file.rsplit_once('/').map_or("", |(d, _)| d);
    kept.keys()
        .filter(|rel| dir == rel.as_str() || dir.ends_with(&format!("/{rel}")))
        .max_by_key(|rel| rel.len())
        .cloned()
}

/// Quiet time before the media servers are asked to scan (30 s; MEDIA_SCAN_DELAY_SECONDS is for the contract tests).
fn scan_delay() -> Duration {
    let secs = std::env::var("MEDIA_SCAN_DELAY_SECONDS")
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .unwrap_or(30);
    Duration::from_secs(secs)
}

/// Letters and digits only, lower case: "Der Herr des Wüstenplaneten" and "der herr des wüstenplaneten!" are one.
fn fold(text: &str) -> String {
    text.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

/// The first author of "Frank Herbert, Brian Herbert" / "Frank Herbert & Brian Herbert", folded.
fn first_author(authors: &str) -> String {
    fold(authors.split([',', '&', ';']).next().unwrap_or(""))
}

/// The same book: the same ASIN, or – where one side has none – the same title and first author.
fn same_book(a: (&str, &str, &str), b: (&str, &str, &str)) -> bool {
    let ((ta, aa, xa), (tb, ab, xb)) = (a, b);
    if !xa.is_empty() && !xb.is_empty() {
        return xa.eq_ignore_ascii_case(xb);
    }
    let (ta, tb, aa, ab) = (fold(ta), fold(tb), first_author(aa), first_author(ab));
    !ta.is_empty() && ta == tb && !aa.is_empty() && aa == ab
}

/// Of Audiobookshelf's items: those it marks as missing whose folder (`exists`, relative to the library) is gone,
/// as {id, path, title, author, asin, replaced_by, replaced_in}. `replaced_by` is where the same book is without
/// a fault: first an entry of Audiobookshelf itself (not missing, not invalid; `replaced_in` "abs"), else a book of
/// Hörwerk's library (`entries`, "library"); null when there is none. When most of the library looks orphaned the
/// two do not see the same folders (another root, a mount that is down): nothing is offered then.
fn orphans_of(items: &[Value], exists: &dyn Fn(&str) -> bool, entries: &[Value]) -> Result<Vec<Value>, String> {
    let rel_of = |item: &Value| {
        text_of(&item["relPath"])
            .replace('\\', "/")
            .trim_matches('/')
            .to_string()
    };
    let book_of = |item: &Value| {
        let meta = &item["media"]["metadata"];
        (
            text_of(&meta["title"]),
            text_of(&meta["authorName"]),
            text_of(&meta["asin"]).to_uppercase(),
        )
    };
    let healthy: Vec<(String, (String, String, String))> = items
        .iter()
        .filter(|i| i["isMissing"] != true && i["isInvalid"] != true)
        .map(|i| (rel_of(i), book_of(i)))
        .filter(|(rel, _)| !rel.is_empty())
        .collect();
    let mut out = Vec::new();
    for item in items {
        let rel = rel_of(item);
        if item["isMissing"] != true || rel.is_empty() || rel.contains("..") || exists(&rel) {
            continue;
        }
        let (title, author, asin) = book_of(item);
        let me = (title.as_str(), author.as_str(), asin.as_str());
        let in_abs = healthy
            .iter()
            .find(|(r, (t, a, x))| *r != rel && same_book(me, (t, a, x)))
            .map(|(r, _)| (r.clone(), "abs"));
        let in_library = || {
            entries
                .iter()
                .find(|e| {
                    let first = e["authors"]
                        .as_array()
                        .and_then(|a| a.first())
                        .map(text_of)
                        .unwrap_or_default();
                    same_book(me, (&text_of(&e["title"]), &first, &text_of(&e["asin"])))
                })
                .map(|e| (text_of(&e["path"]).trim_matches('/').to_string(), "library"))
                .filter(|(p, _)| !p.is_empty() && *p != rel)
        };
        let replaced = in_abs.or_else(in_library);
        out.push(
            json!({"id": text_of(&item["id"]), "path": rel, "title": title, "author": author,
                        "asin": if asin.is_empty() { Value::Null } else { json!(asin) },
                        "replaced_by": replaced.as_ref().map(|(p, _)| p.clone()),
                        "replaced_in": replaced.as_ref().map(|(_, w)| *w)}),
        );
    }
    if out.len() > 5 && out.len() * 2 > items.len() {
        return Err(t(
            "{n} von {total} Einträgen fehlen – Audiobookshelf und Hörwerk sehen wohl nicht dieselben Ordner. Nichts entfernt.",
            &[("n", &out.len().to_string()), ("total", &items.len().to_string())],
        ));
    }
    Ok(out)
}

/// The books of the library (`entries`) that no Audiobookshelf item covers: none with the same folder, a folder
/// inside it (a book in parts) or around it. Errs when most of the library is unseen – then Audiobookshelf looks at
/// another folder (or has never read it in), and a list of nearly every book would only hide that.
fn unseen_of(items: &[Value], entries: &[Value]) -> Result<Vec<Value>, String> {
    let known: BTreeSet<String> = items
        .iter()
        .map(|i| text_of(&i["relPath"]).replace('\\', "/").trim_matches('/').to_string())
        .filter(|r| !r.is_empty())
        .collect();
    let covered = |path: &str| {
        known.contains(path)
            || known
                .range(format!("{path}/")..)
                .next()
                .is_some_and(|r| r.starts_with(&format!("{path}/")))
            || path.match_indices('/').any(|(i, _)| known.contains(&path[..i]))
    };
    let mut out: Vec<Value> = entries
        .iter()
        .filter_map(|e| {
            let path = text_of(&e["path"]).trim_matches('/').to_string();
            if path.is_empty() || path == "." || covered(&path) {
                return None;
            }
            let author = e["authors"]
                .as_array()
                .and_then(|a| a.first())
                .map(text_of)
                .unwrap_or_default();
            Some(json!({"path": path, "title": text_of(&e["title"]), "author": author}))
        })
        .collect();
    if out.len() > 5 && out.len() * 2 > entries.len() {
        return Err(t(
            "{n} von {total} Büchern fehlen in Audiobookshelf – es liest wohl einen anderen Ordner oder hat die Bibliothek noch nie eingelesen. Den Ordner der Bibliothek in Audiobookshelf prüfen.",
            &[("n", &out.len().to_string()), ("total", &entries.len().to_string())],
        ));
    }
    out.sort_by(|a, b| crate::words::natural_path_cmp(&text_of(&a["path"]), &text_of(&b["path"])));
    Ok(out)
}

/// Media servers should look again after books were filed (each once things calm down, 30 s after the last).
pub fn request_scans(app: &Arc<crate::app::App>) {
    if app.abs.configured() {
        let a = app.clone();
        app.abs.debounce.later(scan_delay(), move || {
            if let Some(e) = a.abs.scan_now() {
                a.notifier.send(
                    "abs_error",
                    &t("Audiobookshelf: Einlesen fehlgeschlagen", &[]),
                    &e,
                    None,
                );
            }
            // what Hörwerk took out of the library does not stay behind as a "missing" entry
            if let Err(e) = a.abs.drop_gone(&a.library.root) {
                text::warn("Audiobookshelf", &e.message);
            }
            // new pictures Hörwerk put in show instead of its copies of the old ones
            if let Err(e) = a.abs.refresh_covers() {
                text::warn("Audiobookshelf", &e.message);
            }
            recheck_gone(&a);
            // and what was left behind before (a restart before the scan, a failed call): replaced books' entries
            if let Err(e) = a.abs.drop_replaced(&a.library.root, &a.library.entries()) {
                text::warn("Audiobookshelf", &e.message);
            }
        });
    }
    if app.plex.configured() {
        let a = app.clone();
        app.plex.debounce.later(scan_delay(), move || {
            let asked = now();
            let failed = |e: &str| {
                a.notifier
                    .send("plex_error", &t("Plex: Einlesen fehlgeschlagen", &[]), e, None);
            };
            match a.plex.scan_now() {
                Err(e) => return failed(&e), // not read: the dates stay held, Plex would skip the folders otherwise
                Ok(Some(e)) => failed(&e),   // read all the same: what follows a scan still happens
                Ok(None) => {}
            }
            // Plex has read the new files: the reworked books get their dates back (it skips a folder whose
            // date did not change, so not before)
            if a.library.holds_times() {
                a.plex.wait_scanned();
                a.library.put_back_held(asked);
            }
            // a book Hörwerk only rewrote stays where it was under "recently added"
            if let Err(e) = a.plex.restore_added() {
                text::warn("Plex", &e.message);
            }
            // a new picture Hörwerk put in is the one Plex shows
            let title_of = |rel: &str| a.library.entry(rel).map(|e| text_of(&e["title"])).unwrap_or_default();
            if let Err(e) = a.plex.refresh_covers(&a.library.root, &title_of) {
                text::warn("Plex", &e.message);
            }
        });
    } else {
        // no Plex (any more): nothing to wait for
        app.library.put_back_held(f64::MAX);
    }
}

/// Entries still waiting for Audiobookshelf to call them missing, and new pictures it has not read in yet (its scan
/// was not done yet), are looked at again every few minutes, at most for `GONE_PATIENCE`.
fn recheck_gone(app: &Arc<crate::app::App>) {
    if !app.abs.waiting() || app.abs.rechecking.swap(true, Ordering::SeqCst) {
        return;
    }
    let a = app.clone();
    std::thread::spawn(move || {
        while a.abs.waiting() {
            std::thread::sleep(scan_delay() * 4);
            if let Err(e) = a.abs.drop_gone(&a.library.root) {
                text::warn("Audiobookshelf", &e.message);
            }
            if let Err(e) = a.abs.refresh_covers() {
                text::warn("Audiobookshelf", &e.message);
            }
        }
        a.abs.rechecking.store(false, Ordering::SeqCst);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_silent_audiobookshelf_counts_as_a_timeout() {
        // takes the connection, never answers
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://127.0.0.1:{}/api/libraries", l.local_addr().unwrap().port());
        let e = abs_call("GET", &url, "token", 1).unwrap_err();
        assert!(e.timeout, "{}", e.message);
        assert_eq!(e.message, "Audiobookshelf antwortet nicht rechtzeitig");
        drop(l);
        // nobody there at all: unreachable, said in words
        let e = abs_call("GET", &url, "token", 2).unwrap_err();
        assert!(
            !e.timeout && e.message.ends_with("Verbindung abgelehnt"),
            "{}",
            e.message
        );
    }

    fn item(id: &str, rel: &str, missing: bool, title: &str, author: &str, asin: &str) -> Value {
        json!({"id": id, "relPath": rel, "isMissing": missing,
               "media": {"metadata": {"title": title, "authorName": author, "asin": asin}}})
    }

    #[test]
    fn plex_files_are_found_in_the_rewritten_folders() {
        let kept: BTreeMap<String, ()> = [("Anna Autorin/Titel".to_string(), ()), ("Titel".to_string(), ())].into();
        // Plex sees the library under its own path; the longest folder that fits wins
        assert_eq!(
            kept_folder(&kept, "/audiobooks/Anna Autorin/Titel/Titel.m4b").as_deref(),
            Some("Anna Autorin/Titel")
        );
        assert_eq!(
            kept_folder(&kept, "/audiobooks/Titel/Titel.m4b").as_deref(),
            Some("Titel")
        );
        assert_eq!(kept_folder(&kept, "/audiobooks/Bert/Anderer Titel/x.m4b"), None);
        assert_eq!(kept_folder(&kept, "/audiobooks/Anna Autorin/Titel Teil 2/x.m4b"), None);
        let track = json!({"Media": [{"Part": [{"file": "D:\\Hörbücher\\A\\B\\b.m4b"}, {"file": ""}]}]});
        assert_eq!(part_files(&track), ["D:/Hörbücher/A/B/b.m4b"]);
    }

    #[test]
    fn an_entry_is_orphaned_only_when_missing_and_its_folder_is_gone() {
        let entries = vec![
            json!({"path": "Frank Herbert/Der Herr des Wüstenplaneten (2016)", "title": "Der Herr des Wüstenplaneten",
                   "authors": ["Frank Herbert"], "asin": null}),
            json!({"path": "Lars Kepler/Lazarus", "title": "Lazarus", "authors": ["Lars Kepler"], "asin": "B07LAZARUS"}),
        ];
        let mut items = vec![
            // replaced in Hörwerk's library: same title and first author, now in another folder
            item(
                "a",
                "Frank Herbert/Der Herr des Wüstenplaneten",
                true,
                "Der Herr des Wüstenplaneten!",
                "Frank Herbert, Brian Herbert",
                "",
            ),
            // same ASIN under another name; its other entry in Audiobookshelf is missing too, so Hörwerk's library counts
            item(
                "b",
                "Lars Kepler/Lazarus (alt)",
                true,
                "Lazarus - Joona Linna 7",
                "Lars Kepler",
                "b07lazarus",
            ),
            // gone, but nothing replaced it: offered, not ticked by itself
            item("c", "Weg/Verschwunden", true, "Verschwunden", "Niemand", ""),
            // missing in Audiobookshelf, but the folder is there (it only needs a scan): left alone
            item("d", "Lars Kepler/Lazarus", true, "Lazarus", "Lars Kepler", "B07LAZARUS"),
            // not missing: left alone (and it is the healthy copy of "g")
            item("e", "Andere/Der Schwarm", false, "Der Schwarm", "Frank Schätzing", ""),
            // a path that leaves the library: never
            item("f", "../etc", true, "x", "y", ""),
            // only Audiobookshelf has the healthy copy (Hörwerk knows the book by no name)
            item(
                "g",
                "Alt/Der Schwarm",
                true,
                "Der Schwarm",
                "Frank Schätzing & Sprecher",
                "",
            ),
            // a healthy entry with another ASIN is another edition, even with the same title
            item("h", "Alt/Lazarus", true, "Lazarus", "Lars Kepler", "B00ANDERES"),
        ];
        let exists = |rel: &str| rel == "Lars Kepler/Lazarus" || rel == "Andere/Der Schwarm";
        let got = orphans_of(&items, &exists, &entries).unwrap();
        let ids: Vec<(String, Value, Value)> = got
            .iter()
            .map(|o| (text_of(&o["id"]), o["replaced_by"].clone(), o["replaced_in"].clone()))
            .collect();
        assert_eq!(
            ids,
            vec![
                (
                    "a".into(),
                    json!("Frank Herbert/Der Herr des Wüstenplaneten (2016)"),
                    json!("library")
                ),
                ("b".into(), json!("Lars Kepler/Lazarus"), json!("library")),
                ("c".into(), Value::Null, Value::Null),
                ("g".into(), json!("Andere/Der Schwarm"), json!("abs")),
                ("h".into(), Value::Null, Value::Null),
            ]
        );
        // most of the library "missing": the two do not see the same folders – nothing is offered
        for n in 0..6 {
            items.push(item(&format!("x{n}"), &format!("Anders/{n}"), true, "t", "a", ""));
        }
        assert!(orphans_of(&items, &|_| false, &entries).is_err());
    }

    #[test]
    fn books_audiobookshelf_does_not_show_are_found() {
        let entry = |path: &str| json!({"path": path, "title": path, "authors": ["A"]});
        let mut entries: Vec<Value> = ["A/Eins", "A/Zwei", "A/Drei (Teil)", "B/Vier", "B/Fünf", "C/Sechs"]
            .iter()
            .map(|p| entry(p))
            .collect();
        let items = vec![
            item("1", "A/Eins", false, "t", "a", ""),
            item("2", "A/Zwei/CD1", false, "t", "a", ""), // a book in parts: its parts are the items
            item("3", "B", false, "t", "a", ""),          // a folder around the books
            item("4", "C/Sechs", true, "t", "a", ""),     // missing there, but known
        ];
        let got = unseen_of(&items, &entries).unwrap();
        let paths: Vec<String> = got.iter().map(|u| text_of(&u["path"])).collect();
        assert_eq!(paths, ["A/Drei (Teil)"]);
        // "A/Eins" must not cover "A/Eins und mehr"
        entries.push(entry("A/Eins und mehr"));
        assert_eq!(unseen_of(&items, &entries).unwrap().len(), 2);
        // nearly nothing known: another folder – say so instead of listing every book
        let many: Vec<Value> = (0..10).map(|n| entry(&format!("X/{n}"))).collect();
        assert!(unseen_of(&items, &many).is_err());
        assert!(unseen_of(&[], &many[..3]).unwrap().len() == 3);
    }
}
