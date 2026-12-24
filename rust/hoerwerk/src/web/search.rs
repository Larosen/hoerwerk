//! Indexer search -> SABnzbd with the library cross-check, and the book search in the shops.

use std::collections::HashMap;
use std::sync::Arc;

use axum::http::StatusCode;
use serde_json::{Value, json};

use super::{Reply, Req, blocking, error, json_reply};
use crate::app::App;
use crate::text::t;
use crate::words::match_words;
use crate::{audible, links, media, packs, releases, requests, tagger};

type Params = HashMap<String, String>;

const BOOK_OUT: [&str; 19] = [
    "asin",
    "title",
    "subtitle",
    "authors",
    "narrators",
    "series",
    "series_asin",
    "series_position",
    "runtime_min",
    "release_date",
    "cover_url",
    "format_type",
    "url",
    "source",
    "language",
    "isbn",
    "id",
    "region",
    "genres",
];

fn s<'a>(v: &'a Value, k: &str) -> &'a str {
    v[k].as_str().unwrap_or("")
}

fn book_key(b: &Value) -> String {
    let first = b["authors"]
        .as_array()
        .and_then(|a| a.first())
        .and_then(Value::as_str)
        .unwrap_or("");
    let last = first
        .split_whitespace()
        .last()
        .map(|w| match_words(w).into_iter().next().unwrap_or_default())
        .unwrap_or_default();
    format!("{}|{last}", match_words(s(b, "title")).join(" "))
}

fn owned(entries: &[Value]) -> Value {
    let Some(e) = entries.first() else { return Value::Null };
    json!({"path": e["path"], "title": e["title"], "authors": e["authors"],
           "why": if e["why"].is_null() { json!("similar") } else { e["why"].clone() }, "count": entries.len()})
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

/// Releases at the indexers (admins): every result marked when the library has it already.
pub async fn indexers(app: Arc<App>, req: Req, _: Params) -> Reply {
    let query: String = req.str("query").trim().chars().take(300).collect(); // a search term, not a novel
    if query.chars().count() < 2 {
        return error(400, t("Suchbegriff fehlt", &[]));
    }
    let extra: Vec<String> = req
        .get("extra")
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|x| x.as_str().map(str::to_string))
        .take(3)
        .collect();
    let language = req.str("language");
    // "also ask the other indexers": skip the preferred-first order for this one search
    let everywhere = req.get("everywhere") == &Value::Bool(true);
    let book = if req.get("book").is_object() {
        requests::clean(req.get("book")).ok()
    } else {
        None
    }; // no author: the plain search
    let a = app.clone();
    let q = query.clone();
    let result = blocking(move || match &book {
        Some(b) => {
            // a picked book: round by round, broader only while no release fits it
            let lang = language.clone();
            let fits = |found: &[Value]| {
                found
                    .iter()
                    .any(|r| releases::certain(&releases::evaluate(r, b, &lang, true, &[], true)))
            };
            a.usenet
                .search_stages(
                    &releases::search_stages(b),
                    &fits,
                    &language,
                    releases::SEARCH_BUDGET,
                    everywhere,
                )
                .map(|mut res| {
                    let mut list = res["results"].as_array().cloned().unwrap_or_default();
                    let ranked = a.usenet.rank_results(&mut list, &q, &language);
                    res["results"] = json!(ranked);
                    res
                })
        }
        None => a.usenet.search(&q, &language, &extra, true, 6, everywhere),
    })
    .await;
    let mut res = match result {
        Ok(r) => r,
        Err(e) => return error(400, e.to_string()),
    };
    let lib = &app.library;
    if let Some(list) = res["results"].as_array_mut() {
        for r in list.iter_mut() {
            let title = s(r, "title").to_string();
            r["owned"] = owned(&lib.match_release(&title, false));
            if let Some(pack) = packs::pack_info(&title) {
                // several volumes in one download: which of them are here already?
                let have = lib.series_owned(s(&pack, "series"), s(&pack, "author"));
                let mut p = pack.clone();
                let owned_map: serde_json::Map<String, Value> = pack["volumes"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_i64)
                    .filter_map(|v| have.get(&v).map(|w| (v.to_string(), json!(w))))
                    .collect();
                p["owned"] = Value::Object(owned_map);
                r["pack"] = p;
                r["owned"] = Value::Null;
            }
        }
    }
    // what the user typed may already be in the library, even if no release name says so
    res["library"] = json!(
        lib.match_release(&query, true)
            .iter()
            .take(3)
            .map(|e| json!({"path": e["path"], "title": e["title"], "authors": e["authors"], "format": e["format"]}))
            .collect::<Vec<_>>()
    );
    json_reply(res)
}

pub fn for_browser(app: &App, req: &Req, books: &[Value]) -> Vec<Value> {
    super::covers::warm(
        app,
        books
            .iter()
            .filter_map(|b| b["cover_url"].as_str().map(str::to_string))
            .collect(),
    );
    let requested = app.requests.status_by_key(app);
    let admin = req.user.as_ref().is_some_and(|u| u["role"] == "admin");
    books
        .iter()
        .map(|b| {
            let mut item: serde_json::Map<String, Value> = BOOK_OUT
                .iter()
                .map(|k| (k.to_string(), b.get(*k).cloned().unwrap_or(Value::Null)))
                .collect();
            let o = owned(&app.library.find(b));
            // family accounts learn *that* a book is there, not where it lies on the server
            item.insert(
                "owned".into(),
                if admin || o.is_null() {
                    o
                } else {
                    json!({"title": o["title"]})
                },
            );
            // another recording of the same book (other narrators) – a hint, not a reason to refuse
            let edition = app.library.other_editions(b).into_iter().next().map(|e| {
                let mut x = json!({"title": e["title"], "narrators": e["narrators"]});
                if admin {
                    x["path"] = e["path"].clone();
                }
                x
            });
            item.insert("other_edition".into(), edition.unwrap_or(Value::Null));
            item.insert(
                "requested".into(),
                requested.get(&requests::book_key(b)).cloned().unwrap_or(Value::Null),
            );
            Value::Object(item)
        })
        .collect()
}

/// The hits of a typed search by how many of the typed words they carry (in title, series, volume, author, narrator);
/// ones that carry none are left out when others do. Equal ones keep the order the shops' answers were ranked in.
fn by_words(books: &[Value], query: &str) -> Vec<Value> {
    let wanted = crate::words::title_words(&releases::searchable(query));
    let share = |b: &Value| -> usize {
        let names = |k: &str| {
            b[k].as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join(" ")
        };
        let text = ["title", "subtitle", "series", "series_position"]
            .iter()
            .filter_map(|k| b[*k].as_str())
            .chain([names("authors").as_str(), names("narrators").as_str()])
            .collect::<Vec<_>>()
            .join(" ");
        let have = match_words(&releases::searchable(&text));
        let hits = wanted
            .iter()
            .filter(|w| have.iter().any(|h| crate::matching::similar(h, w)))
            .count();
        hits * 100 / wanted.len().max(1)
    };
    let mut out: Vec<(usize, &Value)> = books.iter().map(|b| (share(b), b)).collect();
    if out.iter().any(|(n, _)| *n > 0) {
        out.retain(|(n, _)| *n > 0);
    }
    out.sort_by_key(|(n, _)| std::cmp::Reverse(*n));
    out.into_iter().map(|(_, b)| b.clone()).collect()
}

/// Look the book up at Audible first (German title and author as the shop lists them), BookBeat second.
pub async fn books(app: Arc<App>, req: Req, _: Params) -> Reply {
    let query: String = req.str("query").trim().chars().take(300).collect(); // a search term, not a novel
    if query.chars().count() < 2 {
        return error(400, t("Suchbegriff fehlt", &[]));
    }
    let region = match region(&app, &req) {
        Ok(r) => r,
        Err(e) => return e,
    };
    let language = req.str("language");
    if !matches!(language.as_str(), "" | "de" | "en") {
        return error(400, t("Ungültige Daten", &[]));
    }
    // "Die drei ??? 200": the shops find it by the word for the signs
    let query = releases::searchable(&query);
    let cq = audible::clean_query(&query);
    let hints = json!({"query": if cq.is_empty() { query.clone() } else { cq }, "asin": audible::find_asin(&[&query]),
                       "isbn": crate::isbn::find_in(&[&query])});
    let fallback = app
        .settings()
        .get("ab_fallback")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let (a, r, lang) = (app.clone(), region.clone(), language.clone());
    let found = blocking(move || {
        // a number or a link names the book itself, there are no words to compare
        let by_number = !hints["asin"].is_null() || !hints["isbn"].is_null();
        let typed = |list: Vec<Value>| {
            if by_number {
                list
            } else {
                by_words(&list, s(&hints, "query"))
            }
        };
        let (mut books, err) = match a.providers.search(&hints, &r, fallback) {
            // podcast seasons are candidates for files, not books to ask for; editions in other languages must not
            // take the places of the ones looked for
            Ok(b) => (
                typed(
                    b.into_iter()
                        .filter(|x| x["podcast_season"] != true && releases::in_language(x, &lang))
                        .collect::<Vec<_>>(),
                )
                .into_iter()
                .take(8)
                .collect::<Vec<_>>(),
                None,
            ),
            Err(e) => (Vec::new(), Some(e.0)),
        };
        // BookBeat as a second shop: only what Audible doesn't have (same title and author)
        let seen: Vec<String> = books.iter().map(book_key).collect();
        let extra: Vec<Value> = links::bookbeat_search(s(&hints, "query"), &r, 8)
            .into_iter()
            .filter(|b| {
                !seen.contains(&book_key(b))
                    && matches!(
                        if s(b, "language").is_empty() {
                            "german"
                        } else {
                            s(b, "language")
                        },
                        "german" | "deutsch"
                    )
            })
            .collect();
        books.extend(audible::rank(&extra, &hints).into_iter().take(6));
        books = typed(books);
        if !lang.is_empty() {
            let mut wanted: Vec<Value> = books
                .iter()
                .filter(|b| releases::in_language(b, &lang))
                .cloned()
                .collect();
            if wanted.is_empty() && lang == "en" && !matches!(r.as_str(), "us" | "uk") {
                // an English edition the German store doesn't list: ask the US store
                wanted = a
                    .providers
                    .search(&hints, "us", fallback)
                    .map(|b| {
                        b.into_iter()
                            .take(8)
                            .filter(|x| releases::book_language(x) == "en")
                            .collect()
                    })
                    .unwrap_or_default();
            }
            books = wanted;
        }
        (books, err)
    })
    .await;
    let (books, err) = found;
    if books.is_empty()
        && let Some(e) = err
    {
        return error(502, e);
    }
    json_reply(json!({"books": for_browser(&app, &req, &books), "region": region}))
}

/// One book in detail: its description and what Audible's listeners connect with it ("Ähnlich wie …").
pub async fn detail(app: Arc<App>, req: Req, _: Params) -> Reply {
    let asin = req.query.get("asin").map_or(String::new(), |a| a.trim().to_uppercase());
    let region = match req.query.get("region").map(String::as_str).filter(|r| !r.is_empty()) {
        Some(r) => r.to_string(),
        None => app
            .settings()
            .get("ab_region")
            .and_then(Value::as_str)
            .unwrap_or("de")
            .to_string(),
    };
    let valid = asin.len() == 10 && asin.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit());
    if !valid || !audible::REGIONS.iter().any(|x| x.0 == region) {
        return error(400, t("Ungültige Daten", &[]));
    }
    let (a, rg) = (app.clone(), region.clone());
    let asin_for_log = asin.clone();
    let res = blocking(move || {
        let Some(book) = a.providers.client.product_or_gone(&asin, &rg)? else {
            return Ok(None);
        };
        let similar = a.providers.client.similar(&asin, &rg, 16).unwrap_or_default();
        Ok::<_, audible::AudibleError>(Some((book, similar)))
    })
    .await;
    let res = match res {
        Ok(Some(found)) => Ok(found),
        Ok(None) => Err((404, t("Audible führt dieses Buch nicht mehr", &[]))),
        Err(e) => Err((502, e.0)),
    };
    match res {
        Ok((book, similar)) => {
            let lang = book["language"].as_str().unwrap_or("").to_lowercase();
            let own = book["asin"].as_str().unwrap_or("").to_string();
            // only the same language (a German listener does not want the English edition suggested), never the book itself
            let similar: Vec<Value> = similar
                .into_iter()
                .filter(|b| b["asin"].as_str().unwrap_or("") != own)
                .filter(|b| {
                    lang.is_empty()
                        || b["language"]
                            .as_str()
                            .is_none_or(|l| l.is_empty() || l.to_lowercase() == lang)
                })
                .take(10)
                .collect();
            let mut item = for_browser(&app, &req, std::slice::from_ref(&book))
                .pop()
                .unwrap_or(Value::Null);
            let text: String = book["description"].as_str().unwrap_or("").chars().take(1500).collect();
            item["description"] = json!(text);
            // admins see what the book is on disk (folder, size, bitrate, number of files)
            if let (true, Some(path)) = (req.is_admin(), item["owned"]["path"].as_str().map(str::to_string)) {
                let a = app.clone();
                let rel = path.clone();
                let file = blocking(move || {
                    let full = a.library.root.join(&rel);
                    let format = a
                        .library
                        .entry(&rel)
                        .map(|e| e["format"].clone())
                        .unwrap_or(Value::Null);
                    let mut q = crate::pipeline::Pipeline::quality_of(&full);
                    if let Some(o) = q.as_object_mut() {
                        o.insert("format".into(), format);
                    }
                    q
                })
                .await;
                if !file.is_null() {
                    item["owned"]["file"] = file;
                }
            }
            crate::text::info(
                "Details",
                &format!(
                    "Details {} ({}): Beschreibung {} Zeichen, {} ähnliche",
                    own,
                    region,
                    text.chars().count(),
                    similar.len()
                ),
            );
            json_reply(json!({"book": item, "similar": for_browser(&app, &req, &similar), "region": region}))
        }
        Err((status, message)) => {
            crate::text::warn("Details", &format!("Details {asin_for_log} ({region}): {message}"));
            let mut body = json!({"error": message});
            if status == 404 {
                body["gone"] = json!(true);
            }
            // a book of the library: the page shows what its files know instead
            let (a, path) = (app.clone(), req.query.get("path").cloned().unwrap_or_default());
            if let Some(known) = blocking(move || from_files(&a, &path, &asin_for_log)).await {
                body["book"] = known;
            }
            Reply::Json(
                StatusCode::from_u16(status).unwrap_or(StatusCode::BAD_GATEWAY),
                body,
                vec![],
            )
        }
    }
}

/// What the files of a library book (by its path, else its ASIN) know about it: metadata.json before the tags. No
/// path or file name in it – family accounts get it too. Reads the disk.
fn from_files(app: &App, path: &str, asin: &str) -> Option<Value> {
    let entry = app.library.entry(path).or_else(|| {
        let by_asin = app.library.find(&json!({"asin": asin})).into_iter().next()?;
        app.library.entry(by_asin["path"].as_str()?)
    })?;
    let folder = app.library.root.join(entry["path"].as_str()?);
    let audio = media::collect_audio(&folder);
    let first = audio.first()?;
    let m4b = audio.iter().find(|f| {
        let f = f.to_lowercase();
        f.ends_with(".m4b") || f.ends_with(".m4a")
    });
    let tags = m4b.map_or(Value::Null, |f| media::read_book(&folder.join(f)));
    let manual = tagger::load_manual(&folder).ok().flatten().unwrap_or(Value::Null);
    let known = |key: &str| {
        [&manual[key], &tags[key]]
            .into_iter()
            .find(|v| v.as_str().is_some_and(|x| !x.is_empty()) || v.as_array().is_some_and(|x| !x.is_empty()))
            .cloned()
    };
    let mut out = serde_json::Map::new();
    if let Some(d) = known("description").as_ref().and_then(Value::as_str) {
        out.insert("description".into(), json!(d.chars().take(1500).collect::<String>()));
    }
    // MP3 & co.: the library worked the narrators and the year out of the tags
    let narrators = known("narrators").unwrap_or_else(|| entry["narrators"].clone());
    if narrators.as_array().is_some_and(|n| !n.is_empty()) {
        out.insert("narrators".into(), narrators);
    }
    if let Some(p) = known("publisher") {
        out.insert("publisher".into(), p);
    }
    let date =
        known("release_date").unwrap_or_else(|| media::probe_cached(&folder.join(first))["tags"]["date"].clone());
    let year: String = date.as_str().unwrap_or("").chars().take(4).collect();
    if year.len() == 4 && year.chars().all(|c| c.is_ascii_digit()) {
        out.insert("release_date".into(), json!(year));
    }
    let seconds = crate::pipeline::Pipeline::quality_of(&folder)["duration"]
        .as_f64()
        .unwrap_or(0.0);
    if seconds > 0.0 {
        out.insert("runtime_min".into(), json!((seconds / 60.0).round().max(1.0) as i64));
    }
    (!out.is_empty()).then(|| Value::Object(out))
}

/// All released volumes of a series, in order – for a series request.
pub async fn series(app: Arc<App>, req: Req, _: Params) -> Reply {
    let asin = req.str("asin").trim().to_uppercase();
    let r = req.str("region");
    let region = if r.is_empty() {
        app.settings()
            .get("ab_region")
            .and_then(Value::as_str)
            .unwrap_or("de")
            .to_string()
    } else {
        r
    };
    let language = match req.str("language").as_str() {
        "de" => "german",
        "en" => "english",
        _ => "",
    };
    let valid = asin.len() == 10 && asin.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit());
    if !valid || !audible::REGIONS.iter().any(|x| x.0 == region) {
        return error(400, t("Ungültige Daten", &[]));
    }
    let (a, rg) = (app.clone(), region.clone());
    match blocking(move || a.providers.client.series(&asin, &rg, language, audible::SERIES_MAX)).await {
        Ok(series) => {
            let books = series["books"].as_array().cloned().unwrap_or_default();
            json_reply(
                json!({"series": {"asin": series["asin"], "title": series["title"], "region": region}, "books": for_browser(&app, &req, &books)}),
            )
        }
        Err(e) => error(502, e.0),
    }
}

/// A release from the search to SABnzbd (admins).
pub async fn send(app: Arc<App>, req: Req, _: Params) -> Reply {
    let mut hints = serde_json::Map::new();
    for k in ["title", "author", "asin"] {
        let v = req.get(k);
        if !(v.is_null() || v == &json!("") || v == &json!(false) || v == &json!(0)) {
            hints.insert(k.into(), v.clone());
        }
    }
    let vols = req.get("volumes");
    if !vols.is_null() {
        let Some(list) = vols.as_array().filter(|l| {
            !l.is_empty()
                && l.iter()
                    .all(|v| v.as_i64().is_some_and(|n| (0..1000).contains(&n)) && v.is_i64())
        }) else {
            return error(400, t("Bitte mindestens einen Band auswählen", &[]));
        };
        let mut v: Vec<i64> = list.iter().filter_map(Value::as_i64).collect();
        v.sort();
        v.dedup();
        hints.insert("volumes".into(), json!(v));
    }
    let id = req.str("id");
    let a = app.clone();
    match blocking(move || a.usenet.send(&id, &Value::Object(hints))).await {
        Ok(res) => {
            app.notifier.send(
                "download_sent",
                &t("Download an SABnzbd geschickt", &[]),
                res["title"].as_str().unwrap_or(""),
                None,
            );
            json_reply(res)
        }
        Err(e) => error(400, e.to_string()),
    }
}

/// Free, legal audiobooks (LibriVox): what matches the text, with what is in the library already.
pub async fn free(app: Arc<App>, req: Req, _: Params) -> Reply {
    let query: String = req.str("query").trim().chars().take(300).collect(); // a search term, not a novel
    if query.chars().count() < 2 {
        return error(400, t("Suchbegriff fehlt", &[]));
    }
    let language = match req.str("language").as_str() {
        "de" => "de",
        "en" => "en",
        _ => "",
    };
    let a = app.clone();
    let found = match blocking(move || a.free.search(&query, language)).await {
        Ok(f) => f,
        Err(e) => return error(502, e),
    };
    let books: Vec<Value> = found
        .into_iter()
        .map(|mut b| {
            b["owned"] = owned(&app.library.find(&b));
            b
        })
        .collect();
    json_reply(json!({"books": books, "loading": app.free.jobs()}))
}

/// Load one LibriVox recording into the inbox – from there it is processed like every other book.
pub async fn free_get(app: Arc<App>, req: Req, _: Params) -> Reply {
    let id = req.str("id");
    let a = app.clone();
    let id2 = id.clone();
    match blocking(move || a.free.fetch(&a, &id2)).await {
        Ok(res) => {
            app.audit(&req.user_name(), &req.ip, "librivox_download", &id);
            json_reply(res)
        }
        Err(e) => error(400, e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn titles(list: &[Value]) -> Vec<&str> {
        list.iter().map(|b| b["title"].as_str().unwrap()).collect()
    }

    /// Audible's search is fuzzy: "Der Schwarm" brings "Harry Potter und der Stein der Weisen" on place three.
    #[test]
    fn hits_that_carry_the_typed_words_come_first() {
        let b = |t: &str, a: &str| json!({"title": t, "authors": [a]});
        let hits = [
            b("Der Schwarm", "Frank Schätzing"),
            b("Harry Potter und der Stein der Weisen", "J.K. Rowling"),
            b("Herrscher des Schwarms", "William Voltz"),
        ];
        assert_eq!(
            titles(&by_words(&hits, "Der Schwarm")),
            ["Der Schwarm", "Herrscher des Schwarms"]
        );
        let hits = [
            b("Achtsam morden", "Karsten Dusse"),
            b("Richter morden besser", "Thorsten Schleif"),
            b("Das Kind in mir will achtsam morden", "Karsten Dusse"),
        ];
        assert_eq!(
            titles(&by_words(&hits, "achtsam morden")),
            [
                "Achtsam morden",
                "Das Kind in mir will achtsam morden",
                "Richter morden besser"
            ]
        );
        // the number is the volume
        let vol = |t: &str, n: &str| json!({"title": t, "authors": ["J.K. Rowling"], "series": "Harry Potter", "series_position": n});
        let hits = [
            vol("Harry Potter und der Feuerkelch", "4"),
            vol("Harry Potter und der Gefangene von Askaban", "3"),
        ];
        assert_eq!(
            titles(&by_words(&hits, "harry potter 3"))[0],
            "Harry Potter und der Gefangene von Askaban"
        );
        // signs a series is named with, or their name
        let ep =
            |t: &str, n: &str| json!({"title": t, "authors": ["A"], "series": "Die drei ???", "series_position": n});
        let hits = [ep("Der Automarder", "40"), ep("Feuriges Auge", "200")];
        for typed in ["Die drei Fragezeichen 200", "die drei ??? 200"] {
            assert_eq!(titles(&by_words(&hits, typed))[0], "Feuriges Auge", "{typed}");
        }
        // a slip of the pen, umlauts spelled out: still the book
        let hits = [b("Helden", "Simon Muster"), b("Der Schwarm", "Frank Schätzing")];
        assert_eq!(titles(&by_words(&hits, "schaetzin schwarm")), ["Der Schwarm"]);
        // nothing fits word for word: the shop's own order stays, nothing is thrown away
        let hits = [b("Eins", "A"), b("Zwei", "B")];
        assert_eq!(titles(&by_words(&hits, "xyz")), ["Eins", "Zwei"]);
        assert_eq!(titles(&by_words(&hits, "???")), ["Eins", "Zwei"]);
    }
}
