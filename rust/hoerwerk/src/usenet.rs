//! Search Newznab indexers and send NZBs to SABnzbd – API keys stay on the server:
//! the UI only sees whether one is set, and NZB links (which embed the indexer key) never leave the backend.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{LazyLock, Mutex};

use rand::Rng;
use serde_json::{Map, Value, json};

use crate::db::{Db, compact};
use crate::http;
use crate::rx;
use crate::rx::{is_match, search, sub};
use crate::settings::Refused;
use crate::text::{now, t};
use crate::words::match_words;

const NEWZNAB_NS: &str = "http://www.newznab.com/DTD/2010/feeds/attributes/";
pub const DEFAULT_CATEGORIES: &str = "3030";
const RATE_PAUSE: f64 = 15.0 * 60.0;
const MAX_RESPONSE: u64 = 20 * 1024 * 1024;
const CAPS_TTL: f64 = 24.0 * 3600.0;
/// An indexer that did not answer is asked again this soon (not a day without its categories).
const CAPS_RETRY: f64 = 600.0;
const SECRET: &str = "apikey";

#[derive(Debug)]
pub enum UsenetError {
    Failed(String),
    /// HTTP 429: the indexer wants a break – seconds (its Retry-After, else RATE_PAUSE)
    RateLimited(String, f64),
}

impl std::fmt::Display for UsenetError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            UsenetError::Failed(m) | UsenetError::RateLimited(m, _) => write!(f, "{m}"),
        }
    }
}

pub type Result<T> = std::result::Result<T, UsenetError>;

fn fail<T>(m: impl Into<String>) -> Result<T> {
    Err(UsenetError::Failed(m.into()))
}

fn retry_after(value: Option<&str>) -> f64 {
    let Some(v) = value.filter(|v| !v.is_empty()) else {
        return RATE_PAUSE;
    };
    if let Ok(secs) = v.trim().parse::<f64>() {
        return secs.clamp(30.0, 6.0 * 3600.0);
    }
    match parse_http_date(v) {
        Some(when) => (when - now()).clamp(30.0, 6.0 * 3600.0),
        None => RATE_PAUSE,
    }
}

/// GET an indexer or SABnzbd address (blocking).
pub type Getter = dyn Fn(&str) -> Result<Vec<u8>> + Send + Sync;

pub fn http_get(url: &str) -> Result<Vec<u8>> {
    let r = http::get(url)
        .timeout(25)
        .limit(MAX_RESPONSE + 1)
        .send()
        .map_err(|e| UsenetError::Failed(t("nicht erreichbar ({reason})", &[("reason", &e)])))?;
    if r.status == 429 {
        return Err(UsenetError::RateLimited(
            "HTTP 429".into(),
            retry_after(r.retry_after.as_deref()),
        ));
    }
    if !r.ok() {
        return fail(http::status_text(r.status));
    }
    if r.body.len() as u64 > MAX_RESPONSE {
        return fail(t("Antwort zu groß", &[]));
    }
    Ok(r.body)
}

fn redact(text: &str) -> String {
    sub(rx!(r"(?i)(apikey|api_key|r|i)=[0-9a-z]{6,}"), text, "$1=…")
}

// -- release names --------------------------------------------------------------------------------------

/// What a release name tells us: format, language, bitrate, abridged …
pub fn release_info(title: &str) -> Value {
    let t = title.replace(['_', '.'], " ");
    let fmt = ["M4B", "M4A", "MP3", "FLAC", "AAC", "OPUS", "OGG"]
        .into_iter()
        .find(|f| fancy_regex::Regex::new(&format!(r"(?i)\b{f}\b")).is_ok_and(|re| is_match(&re, &t)));
    let lang = Some(crate::matching::marked_language(title)).filter(|l| !l.is_empty());
    let br = search(rx!(r"(?i)\b(\d{2,3})\s*k(?:bps|bit)?\b"), &t).and_then(|c| c[1].parse::<i64>().ok());
    json!({
        "format": fmt,
        "language": lang,
        "bitrate": br,
        "abridged": is_match(rx!(r"(?i)\bgek(ü|ue|u)rzt|\babridged"), &t) && !is_match(rx!(r"(?i)ungek(ü|ue|u)rzt|unabridged"), &t),
        "drama": is_match(rx!(r"(?i)h(ö|oe)rspiel|dramati[sz]"), &t),
    })
}

fn digraph(c: char) -> Option<&'static str> {
    Some(match c {
        'ä' => "ae",
        'ö' => "oe",
        'ü' => "ue",
        'Ä' => "Ae",
        'Ö' => "Oe",
        'Ü' => "Ue",
        'ß' => "ss",
        'ø' => "oe",
        'Ø' => "Oe",
        'å' => "aa",
        'Å' => "Aa",
        'æ' => "ae",
        'Æ' => "Ae",
        'œ' => "oe",
        'Œ' => "Oe",
        _ => return None,
    })
}

fn special(c: char) -> Option<&'static str> {
    Some(match c {
        'ø' => "o",
        'Ø' => "O",
        'æ' => "ae",
        'Æ' => "Ae",
        'œ' => "oe",
        'Œ' => "Oe",
        'ł' => "l",
        'Ł' => "L",
        'đ' => "d",
        'Đ' => "D",
        'ð' => "d",
        'þ' => "th",
        'Þ' => "Th",
        'ı' => "i",
        _ => return None,
    })
}

fn map_chars(s: &str, f: fn(char) -> Option<&'static str>) -> String {
    s.chars()
        .map(|c| f(c).map(str::to_string).unwrap_or_else(|| c.to_string()))
        .collect()
}

fn no_accents(s: &str) -> String {
    use unicode_normalization::UnicodeNormalization;
    use unicode_normalization::char::canonical_combining_class;
    map_chars(s, special)
        .nfkd()
        .filter(|c| canonical_combining_class(*c) == 0)
        .collect()
}

/// Release names spell "Fräulein" as "Fräulein", "Fraeulein" or "Fraulein" – search every spelling.
pub fn query_variants(query: &str) -> Vec<String> {
    let q = query.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut out = vec![q.clone()];
    if !q.is_ascii() {
        out.push(no_accents(&map_chars(&q, digraph)));
        let plain: String = q
            .replace('ß', "ss")
            .chars()
            .map(|c| match c {
                'ä' => 'a',
                'ö' => 'o',
                'ü' => 'u',
                'Ä' => 'A',
                'Ö' => 'O',
                'Ü' => 'U',
                x => x,
            })
            .collect();
        out.push(no_accents(&plain));
    }
    let mut seen = Vec::new();
    for v in out {
        if !seen.contains(&v) {
            seen.push(v);
        }
    }
    seen
}

pub fn api_url(base: &str) -> String {
    let base = base.trim().trim_end_matches('/');
    let base = if is_match(rx!(r"(?i)^https?://"), base) {
        base.to_string()
    } else {
        format!("http://{base}")
    };
    if base.to_lowercase().ends_with("/api") {
        base
    } else {
        format!("{base}/api")
    }
}

fn http_url(url: Option<&str>) -> Option<String> {
    url.filter(|u| is_match(rx!(r#"(?i)^https?://[^\s"'<>]+$"#), u))
        .map(str::to_string)
}

/// Name SABnzbd gets for the download folder: no paths, no hidden or relative names.
pub fn safe_release_name(title: &str) -> String {
    let name = sub(rx!(r#"[\\/:*?"<>|\x00-\x1f]"#), title, "_");
    let name = name.trim_matches([' ', '.']);
    let name: String = name.chars().take(200).collect();
    if name.is_empty() { "download".into() } else { name }
}

/// Parse an indexer answer; DTDs/entities are refused (entity-expansion bombs, XXE).
fn xml_doc(data: &[u8]) -> Result<String> {
    let text = String::from_utf8_lossy(data).into_owned();
    if is_match(rx!(r"(?i)<!(DOCTYPE|ENTITY)"), &text) {
        return fail(t("Antwort enthält eine DTD – abgelehnt", &[]));
    }
    Ok(text)
}

fn parse(text: &str) -> Result<roxmltree::Document<'_>> {
    roxmltree::Document::parse(text).map_err(|_| UsenetError::Failed(t("Antwort ist kein Newznab-XML", &[])))
}

/// Newznab's own "you asked too often": code 500 "Request limit reached" (the daily API limit of most
/// indexers – 20 to 25 searches on small accounts), 501 the download limit. Not an error: the indexer
/// simply rests until its limit resets at midnight.
pub const UNTIL_MIDNIGHT: f64 = f64::INFINITY;

/// When a daily limit may be fresh again: indexers count by their own day – some at local midnight, many at
/// midnight UTC (01:00 or 02:00 in Germany). The earlier of the two is tried; an indexer that is still at its
/// limit then says so again and rests until the next one.
fn next_reset(at: f64) -> f64 {
    let utc = ((at / 86400.0).floor() + 1.0) * 86400.0;
    crate::text::next_local_midnight(at).min(utc) + 60.0
}

fn check_error(root: roxmltree::Node) -> Result<()> {
    if root.tag_name().name() == "error" {
        let code = root.attribute("code").unwrap_or("");
        let text = root
            .attribute("description")
            .map(str::to_string)
            .unwrap_or_else(|| t("Fehler {code}", &[("code", code)]));
        if matches!(code, "429" | "500" | "501") || is_match(rx!(r"(?i)limit reached|too many requests"), &text) {
            return Err(UsenetError::RateLimited(text, UNTIL_MIDNIGHT));
        }
        return fail(text);
    }
    Ok(())
}

/// `<newznab:apilimits apicurrent="25" apimax="25"/>`: the search just made was the last one of today.
fn limit_used_up(xml: &[u8]) -> bool {
    let Ok(text) = xml_doc(xml) else { return false };
    let Ok(doc) = roxmltree::Document::parse(&text) else {
        return false;
    };
    doc.descendants()
        .find(|n| n.is_element() && n.tag_name().name() == "apilimits")
        .and_then(|n| {
            let num = |k: &str| n.attribute(k).and_then(|v| v.trim().parse::<u64>().ok());
            Some(num("apicurrent")? >= num("apimax")?.max(1))
        })
        .unwrap_or(false)
}

fn child_text<'a>(node: roxmltree::Node<'a, 'a>, name: &str) -> Option<&'a str> {
    node.children()
        .find(|c| c.is_element() && c.tag_name().name() == name && c.tag_name().namespace().is_none())
        .map(|c| c.text().unwrap_or(""))
}

/// RFC 2822 dates ("Mon, 02 Jan 2026 15:04:05 +0100") -> unix time.
pub fn parse_http_date(s: &str) -> Option<f64> {
    let s = s.trim();
    let s = s.split_once(',').map_or(s, |x| x.1).trim();
    let parts: Vec<&str> = s.split_whitespace().collect();
    if parts.len() < 4 {
        return None;
    }
    let day: i64 = parts[0].parse().ok()?;
    let month = [
        "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
    ]
    .iter()
    .position(|m| parts[1].to_lowercase().starts_with(m))? as i64
        + 1;
    let mut year: i64 = parts[2].parse().ok()?;
    if year < 100 {
        year += if year < 50 { 2000 } else { 1900 };
    }
    let hms: Vec<i64> = parts[3].split(':').map(|x| x.parse().unwrap_or(0)).collect();
    let (h, m, sec) = (
        hms.first().copied()?,
        hms.get(1).copied().unwrap_or(0),
        hms.get(2).copied().unwrap_or(0),
    );
    // a date from an indexer is text from outside: out of range is no date (and no overflow further down)
    if !(1..=31).contains(&day)
        || !(1900..=9999).contains(&year)
        || !(0..=23).contains(&h)
        || !(0..=59).contains(&m)
        || !(0..=60).contains(&sec)
    {
        return None;
    }
    let zone = parts.get(4).copied().unwrap_or("+0000");
    let offset = if let Some(z) = zone.strip_prefix('+').or_else(|| zone.strip_prefix('-')) {
        let n: i64 = z.parse().ok().filter(|n| (0..=1800).contains(n))?;
        let secs = (n / 100) * 3600 + (n % 100) * 60;
        if zone.starts_with('-') { -secs } else { secs }
    } else {
        0
    };
    let days = crate::text::days_from_civil(year, month as u32, day as u32);
    Some((days * 86400 + h * 3600 + m * 60 + sec - offset) as f64)
}

pub fn parse_results(xml: &[u8], indexer: &str) -> Result<Vec<Value>> {
    let text = xml_doc(xml)?;
    let doc = parse(&text)?;
    check_error(doc.root_element())?;
    let mut out = Vec::new();
    for item in doc
        .descendants()
        .filter(|n| n.is_element() && n.tag_name().name() == "item" && n.tag_name().namespace().is_none())
    {
        let attrs: Vec<(String, String)> = item
            .children()
            .filter(|c| c.is_element() && c.tag_name().name() == "attr" && c.tag_name().namespace() == Some(NEWZNAB_NS))
            .map(|c| {
                (
                    c.attribute("name").unwrap_or("").to_string(),
                    c.attribute("value").unwrap_or("").to_string(),
                )
            })
            .collect();
        let attr = |k: &str| attrs.iter().rev().find(|(n, _)| n == k).map(|(_, v)| v.clone());
        let cats: Vec<String> = attrs
            .iter()
            .filter(|(n, v)| n == "category" && !v.is_empty())
            .map(|(_, v)| v.clone())
            .collect();
        let enc = item
            .children()
            .find(|c| c.is_element() && c.tag_name().name() == "enclosure");
        let link = enc
            .and_then(|e| e.attribute("url"))
            .filter(|u| !u.is_empty())
            .or_else(|| child_text(item, "link"));
        let Some(link) = http_url(link) else { continue };
        let size = attr("size")
            .filter(|s| !s.is_empty())
            .or_else(|| enc.and_then(|e| e.attribute("length")).map(str::to_string))
            .and_then(|s| s.trim().parse::<i64>().ok())
            .unwrap_or(0);
        let published = child_text(item, "pubDate")
            .filter(|p| !p.is_empty())
            .and_then(parse_http_date);
        let title = crate::text::fix_mojibake(child_text(item, "title").unwrap_or("").trim());
        let details = [
            http_url(child_text(item, "comments")),
            http_url(child_text(item, "guid")),
        ]
        .into_iter()
        .flatten()
        .find(|u| *u != link);
        let grabs = attr("grabs")
            .filter(|g| !g.is_empty() && g.chars().all(|c| c.is_ascii_digit()))
            .and_then(|g| g.parse::<i64>().ok());
        let mut r = json!({
            "title": title, "link": link,
            "size": size, "published": published, "grabs": grabs,
            "category": attr("category").filter(|c| !c.is_empty()).or_else(|| child_text(item, "category").map(str::to_string)),
            "categories": cats, "category_name": child_text(item, "category").unwrap_or("").trim(),
            // the details page only – never the NZB link itself (it carries the indexer's key)
            "details": details,
            "indexer": indexer,
        });
        if let (Some(o), Some(info)) = (r.as_object_mut(), release_info(&title).as_object()) {
            o.extend(info.clone());
        }
        // the name says nothing about the language, but the indexer files it under one
        let filed = crate::matching::marked_language(&attr("language").unwrap_or_default());
        if r["language"].is_null() && !filed.is_empty() {
            r["language"] = json!(filed);
            r["indexer_language"] = json!(filed);
        }
        out.push(r);
    }
    Ok(out)
}

fn audiobook_name(name: &str) -> bool {
    is_match(
        rx!(r"(?i)audio\s*-?\s*book|h(?:ö|oe|o)rbu(?:ch|echer|cher)|h(?:ö|oe|o)rspiel|spoken|abook"),
        name,
    )
}

fn audio_name(name: &str) -> bool {
    is_match(rx!(r"(?i)\baudio\b|\bmusi[ck]\b|\bmp3\b|lossless|flac"), name)
}

fn digits(s: &str) -> bool {
    !s.is_empty() && s.chars().all(|c| c.is_ascii_digit())
}

/// Category ids where an indexer files audiobooks, read from its capabilities (t=caps).
pub fn audiobook_categories(caps_xml: &[u8]) -> Result<Vec<String>> {
    let text = xml_doc(caps_xml)?;
    let doc = parse(&text)?;
    let mut out: Vec<String> = Vec::new();
    for cat in doc
        .descendants()
        .filter(|n| n.is_element() && n.tag_name().name() == "category")
    {
        let (cid, name) = (cat.attribute("id").unwrap_or(""), cat.attribute("name").unwrap_or(""));
        let audio_main =
            digits(cid) && (cid.parse::<i64>().is_ok_and(|n| (3000..4000).contains(&n)) || audio_name(name));
        if digits(cid) && (audio_main || audiobook_name(name)) {
            out.push(cid.to_string());
        }
        for subcat in cat
            .children()
            .filter(|c| c.is_element() && c.tag_name().name() == "subcat")
        {
            let sid = subcat.attribute("id").unwrap_or("");
            if digits(sid) && (audio_main || audiobook_name(subcat.attribute("name").unwrap_or(""))) {
                out.push(sid.to_string());
            }
        }
    }
    let mut seen = Vec::new();
    for c in out {
        if !seen.contains(&c) {
            seen.push(c);
        }
    }
    Ok(seen)
}

/// Result from a search over all categories: keep it only if it is in the audio area.
pub fn is_audio(result: &Value, cats: &[String]) -> bool {
    let ids: Vec<String> = match result["categories"].as_array().filter(|a| !a.is_empty()) {
        Some(a) => a
            .iter()
            .map(|c| c.as_str().map(str::to_string).unwrap_or_else(|| c.to_string()))
            .collect(),
        None => result["category"]
            .as_str()
            .filter(|c| !c.is_empty())
            .map(|c| vec![c.to_string()])
            .unwrap_or_default(),
    };
    if ids
        .iter()
        .any(|c| cats.contains(c) || (digits(c) && c.parse::<i64>().is_ok_and(|n| (3000..4000).contains(&n))))
    {
        return true;
    }
    let name = result["category_name"].as_str().unwrap_or("");
    if !name.is_empty() {
        return audiobook_name(name) || audio_name(name);
    }
    ids.is_empty()
}

// -- Newznab and SABnzbd ----------------------------------------------------------------------------

/// indexer url -> (when asked, its audiobook categories)
type Caps = HashMap<String, (f64, Vec<String>)>;
static CAPS: LazyLock<Mutex<Caps>> = LazyLock::new(|| Mutex::new(HashMap::new()));

fn encode(params: &[(&str, String)]) -> String {
    params
        .iter()
        .filter(|(_, v)| !v.is_empty())
        .map(|(k, v)| format!("{k}={}", form(v)))
        .collect::<Vec<_>>()
        .join("&")
}

/// urlencode like Python (space -> +)
fn form(v: &str) -> String {
    const SET: &percent_encoding::AsciiSet = &percent_encoding::NON_ALPHANUMERIC
        .remove(b'-')
        .remove(b'_')
        .remove(b'.')
        .remove(b'~')
        .remove(b' ');
    percent_encoding::utf8_percent_encode(v, SET)
        .to_string()
        .replace(' ', "+")
}

/// What the rounds on one group of indexers did: (rounds, errors, queries asked, resting indexers).
type Rounds = (usize, Vec<String>, Vec<String>, Vec<String>);

pub struct Newznab<'a> {
    pub name: String,
    url: String,
    apikey: String,
    categories: String,
    get: &'a Getter,
    /// the indexer said this was today's last search (newznab:apilimits)
    used_up: std::sync::atomic::AtomicBool,
    /// the id of the indexer in the settings (the key of its stored feed)
    pub id: String,
    /// feed mode: the indexer is read once a day as a whole (newest releases), the searches run on that copy
    pub feed: bool,
}

impl<'a> Newznab<'a> {
    pub fn new(name: &str, url: &str, apikey: &str, categories: &str, get: &'a Getter) -> Self {
        let cats: String = categories.chars().filter(|c| c.is_ascii_digit() || *c == ',').collect();
        Newznab {
            name: name.into(),
            url: api_url(url),
            apikey: apikey.into(),
            categories: if cats.is_empty() {
                DEFAULT_CATEGORIES.into()
            } else {
                cats
            },
            get,
            used_up: std::sync::atomic::AtomicBool::new(false),
            id: String::new(),
            feed: false,
        }
    }

    pub fn with_feed(mut self, id: &str, feed: bool) -> Self {
        self.id = id.into();
        self.feed = feed;
        self
    }

    /// One page of the newest audiobook releases, without a search term (what an RSS reader would read).
    pub fn feed_page(&self, offset: usize, per_page: usize) -> Result<Vec<Value>> {
        let cats = self.audiobook_cats();
        let xml = self.call(&[
            ("t", "search".into()),
            ("cat", cats.join(",")),
            ("limit", per_page.to_string()),
            ("offset", offset.to_string()),
            ("extended", "1".into()),
        ])?;
        self.note_limit(&xml);
        Ok(self.scrub(parse_results(&xml, &self.name)?))
    }

    /// The last search used up today's limit – no more searches until midnight.
    pub fn used_up(&self) -> bool {
        self.used_up.load(std::sync::atomic::Ordering::Relaxed)
    }

    fn note_limit(&self, xml: &[u8]) {
        if limit_used_up(xml) {
            self.used_up.store(true, std::sync::atomic::Ordering::Relaxed);
        }
    }

    fn call(&self, params: &[(&str, String)]) -> Result<Vec<u8>> {
        let mut p: Vec<(&str, String)> = params.to_vec();
        p.push(("apikey", self.apikey.clone()));
        match (self.get)(&format!("{}?{}", self.url, encode(&p))) {
            Err(UsenetError::RateLimited(m, w)) => {
                Err(UsenetError::RateLimited(format!("{}: {}", self.name, redact(&m)), w))
            }
            Err(UsenetError::Failed(m)) => fail(format!("{}: {}", self.name, redact(&m))),
            ok => ok,
        }
    }

    pub fn test(&self) -> Result<String> {
        let raw = self.call(&[("t", "caps".into())])?;
        // an HTML page (a router's login, the wrong port) is no indexer, however well formed it is
        let not_an_indexer = || {
            UsenetError::Failed(t(
                "{name}: die Adresse antwortet nicht wie ein Newznab-Indexer",
                &[("name", &self.name)],
            ))
        };
        let text = xml_doc(&raw).map_err(|_| not_an_indexer())?;
        let doc = parse(&text).map_err(|_| not_an_indexer())?;
        check_error(doc.root_element())?;
        if doc.root_element().tag_name().name() != "caps" {
            return Err(not_an_indexer());
        }
        let title = doc
            .descendants()
            .find(|n| n.is_element() && n.tag_name().name() == "server")
            .and_then(|s| s.attribute("title"))
            .filter(|s| !s.is_empty())
            .unwrap_or("OK")
            .to_string();
        let found = audiobook_categories(&raw)?;
        CAPS.lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(self.url.clone(), (now(), found.clone()));
        let mut cats: Vec<String> = self
            .categories
            .split(',')
            .filter(|c| !c.is_empty())
            .map(str::to_string)
            .collect();
        for c in found {
            if !cats.contains(&c) {
                cats.push(c);
            }
        }
        Ok(t(
            "{title} · Hörbuch-Kategorien: {cats}",
            &[("title", &title), ("cats", &cats.join(", "))],
        ))
    }

    /// The configured categories plus the indexer's own audiobook categories (asked once a day).
    pub fn audiobook_cats(&self) -> Vec<String> {
        let mut own: Vec<String> = self
            .categories
            .split(',')
            .filter(|c| !c.is_empty())
            .map(str::to_string)
            .collect();
        let hit = CAPS.lock().unwrap_or_else(|p| p.into_inner()).get(&self.url).cloned();
        let found = match hit {
            Some((at, f)) if now() - at <= CAPS_TTL => f,
            old => {
                let (at, f) = match self
                    .call(&[("t", "caps".into())])
                    .and_then(|raw| audiobook_categories(&raw))
                {
                    Ok(f) => (now(), f),
                    // what was known before stays in use
                    Err(_) => (now() - CAPS_TTL + CAPS_RETRY, old.map(|o| o.1).unwrap_or_default()),
                };
                CAPS.lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .insert(self.url.clone(), (at, f.clone()));
                f
            }
        };
        for c in found.into_iter().chain(["3000".to_string()]) {
            if !own.contains(&c) {
                own.push(c);
            }
        }
        own
    }

    /// Results reach the browser (without "link"): a details address that carries the key goes.
    fn scrub(&self, mut results: Vec<Value>) -> Vec<Value> {
        for r in &mut results {
            if !self.apikey.is_empty() && r["details"].as_str().is_some_and(|d| d.contains(&self.apikey)) {
                r["details"] = Value::Null;
            }
        }
        results
    }

    /// `fallback`: when the audiobook categories have nothing, ask once more in all categories (many
    /// indexers file German audiobooks elsewhere). That is a second search off the daily limit, so a
    /// search of several queries does it only for its first one.
    pub fn search_with(&self, query: &str, limit: usize, fallback: bool) -> Result<Vec<Value>> {
        let cats = self.audiobook_cats();
        let xml = self.call(&[
            ("t", "search".into()),
            ("q", query.into()),
            ("cat", cats.join(",")),
            ("limit", limit.to_string()),
            ("extended", "1".into()),
        ])?;
        self.note_limit(&xml);
        let found = self.scrub(parse_results(&xml, &self.name)?);
        if !found.is_empty() || !fallback || self.used_up() {
            return Ok(found);
        }
        let xml = self.call(&[
            ("t", "search".into()),
            ("q", query.into()),
            ("limit", limit.to_string()),
            ("extended", "1".into()),
        ])?;
        self.note_limit(&xml);
        let everything = self.scrub(parse_results(&xml, &self.name)?);
        Ok(everything.into_iter().filter(|r| is_audio(r, &cats)).collect())
    }
}

/// The reason when SABnzbd's answer says no.
fn refusal(data: &Value) -> Option<&str> {
    data["error"]
        .as_str()
        .filter(|e| !e.is_empty() && data["status"] == false)
}

/// SABnzbd's own answers to a wrong key, in words of the page.
fn sab_error(text: &str) -> String {
    match text.trim().to_lowercase().as_str() {
        "api key incorrect" | "api key required" => t("API-Key falsch", &[]),
        _ => text.to_string(),
    }
}

pub struct Sabnzbd<'a> {
    url: String,
    apikey: String,
    category: String,
    get: &'a Getter,
}

impl<'a> Sabnzbd<'a> {
    pub fn new(url: &str, apikey: &str, category: &str, get: &'a Getter) -> Self {
        let url = url.trim().trim_end_matches('/');
        let url = if is_match(rx!(r"(?i)^https?://"), url) {
            url.to_string()
        } else {
            format!("http://{url}")
        };
        let url = if url.ends_with("/api") {
            url
        } else {
            format!("{url}/api")
        };
        Sabnzbd {
            url,
            apikey: apikey.into(),
            category: category.trim().into(),
            get,
        }
    }

    /// What SABnzbd answers; an error: no answer that can be read (down, not SABnzbd).
    fn answer(&self, params: &[(&str, String)]) -> Result<Value> {
        let mut p: Vec<(&str, String)> = params.to_vec();
        p.push(("apikey", self.apikey.clone()));
        p.push(("output", "json".into()));
        let raw = (self.get)(&format!("{}?{}", self.url, encode(&p)))
            .map_err(|e| UsenetError::Failed(format!("SABnzbd: {}", redact(&e.to_string()))))?;
        serde_json::from_slice(&raw)
            .map_err(|_| UsenetError::Failed(t("SABnzbd: die Adresse antwortet nicht wie SABnzbd", &[])))
    }

    fn call(&self, params: &[(&str, String)]) -> Result<Value> {
        let data = self.answer(params)?;
        match refusal(&data) {
            Some(e) => fail(format!("SABnzbd: {}", sab_error(e))),
            None => Ok(data),
        }
    }

    pub fn test(&self) -> Result<String> {
        let version = self.call(&[("mode", "version".into())])?["version"].clone();
        if !version.is_string() {
            return fail(t("SABnzbd: die Adresse antwortet nicht wie SABnzbd", &[]));
        }
        let cats: Vec<String> = self.call(&[("mode", "get_cats".into())])?["categories"]
            .as_array()
            .map(|a| a.iter().filter_map(|c| c.as_str().map(str::to_string)).collect())
            .unwrap_or_default();
        if !self.category.is_empty() && !cats.contains(&self.category) {
            return fail(t(
                "SABnzbd: Kategorie „{category}“ gibt es nicht (vorhanden: {available})",
                &[("category", &self.category), ("available", &cats.join(", "))],
            ));
        }
        Ok(format!(
            "SABnzbd {}",
            version
                .as_str()
                .map(str::to_string)
                .unwrap_or_else(|| version.to_string())
        ))
    }

    pub fn add(&self, nzb_url: &str, name: &str) -> Result<String> {
        let data = self.call(&[
            ("mode", "addurl".into()),
            ("name", nzb_url.into()),
            ("nzbname", name.into()),
            ("cat", self.category.clone()),
        ])?;
        let id = data["nzo_ids"]
            .as_array()
            .and_then(|a| a.first())
            .and_then(Value::as_str)
            .map(str::to_string);
        match id {
            Some(i) if data["status"].as_bool().unwrap_or(false) => Ok(i),
            _ => fail(t("SABnzbd hat den Download nicht angenommen", &[])),
        }
    }

    /// An NZB file itself (uploaded, not a link): POSTed as a form, like SABnzbd's own "Add NZB".
    pub fn add_file(&self, nzb: &[u8], name: &str) -> Result<String> {
        let params = [
            ("mode", "addfile".to_string()),
            ("nzbname", name.to_string()),
            ("cat", self.category.clone()),
            ("apikey", self.apikey.clone()),
            ("output", "json".into()),
        ];
        let boundary = format!("hoerwerk{}", hex::encode(rand::random::<[u8; 12]>()));
        let file = format!("{}.nzb", name.replace(['"', '\\', '\r', '\n'], "_"));
        let mut body = format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"name\"; filename=\"{file}\"\r\nContent-Type: application/x-nzb\r\n\r\n"
        )
        .into_bytes();
        body.extend_from_slice(nzb);
        body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
        let r = http::post(&format!("{}?{}", self.url, encode(&params)))
            .body(&format!("multipart/form-data; boundary={boundary}"), body)
            .timeout(60)
            .limit(MAX_RESPONSE)
            .send()
            .map_err(|e| UsenetError::Failed(format!("SABnzbd: {}", redact(&e))))?;
        if !r.ok() {
            return fail(format!("SABnzbd: {}", http::status_text(r.status)));
        }
        let data: Value =
            serde_json::from_slice(&r.body).map_err(|_| UsenetError::Failed(t("SABnzbd: unerwartete Antwort", &[])))?;
        let id = data["nzo_ids"]
            .as_array()
            .and_then(|a| a.first())
            .and_then(Value::as_str)
            .map(str::to_string);
        match id {
            Some(i) if data["status"].as_bool().unwrap_or(false) => Ok(i),
            _ => fail(match data["error"].as_str().filter(|e| !e.is_empty()) {
                Some(e) => format!("SABnzbd: {e}"),
                None => t("SABnzbd hat den Download nicht angenommen", &[]),
            }),
        }
    }

    pub fn history_ids(&self, limit: usize) -> Result<Vec<String>> {
        let hist = self.call(&[
            ("mode", "history".into()),
            ("limit", limit.to_string()),
            ("category", self.category.clone()),
        ])?;
        Ok(hist["history"]["slots"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|s| s["nzo_id"].as_str().filter(|x| !x.is_empty()).map(str::to_string))
                    .collect()
            })
            .unwrap_or_default())
    }

    /// Stop a download and delete what it loaded: out of the queue, and out of the history if it finished already.
    /// `Ok(Some(why))`: SABnzbd answered and will not – asking again changes nothing. An error: not done, but it may
    /// be later (no answer, a wrong key).
    pub fn cancel(&self, nzo_id: &str) -> Result<Option<String>> {
        let mut refused = None;
        for mode in ["queue", "history"] {
            let data = self.answer(&[
                ("mode", mode.into()),
                ("name", "delete".into()),
                ("value", nzo_id.into()),
                ("del_files", "1".into()),
            ])?;
            match refusal(&data) {
                Some(e) if e.to_lowercase().starts_with("api key") => {
                    return fail(format!("SABnzbd: {}", sab_error(e)));
                }
                Some(e) => refused = Some(format!("SABnzbd: {}", sab_error(e))),
                None => {}
            }
        }
        Ok(refused)
    }

    /// Take finished downloads of our category out of SABnzbd's history – the files stay (del_files=0).
    pub fn remove_history(&self, ids: &[String]) -> Result<usize> {
        let ours = self.history_ids(500)?;
        let mut todo: Vec<String> = Vec::new();
        for i in ids {
            if ours.contains(i) && !todo.contains(i) {
                todo.push(i.clone());
            }
        }
        for chunk in todo.chunks(50) {
            self.call(&[
                ("mode", "history".into()),
                ("name", "delete".into()),
                ("value", chunk.join(",")),
                ("del_files", "0".into()),
            ])?;
        }
        Ok(todo.len())
    }

    /// One download by its id, wherever it is – also behind a long queue or a long history, and in another category.
    pub fn find(&self, nzo_id: &str) -> Result<Option<Value>> {
        let ask = |mode: &str| {
            self.call(&[
                ("mode", mode.into()),
                ("nzo_ids", nzo_id.into()),
                ("limit", "500".into()),
            ])
        };
        // (the queue first: what finishes in between turns up in the history)
        let queue = ask("queue")?["queue"].clone();
        let hist = ask("history")?["history"].clone();
        let ours = |s: &&Value| s["nzo_id"] == nzo_id;
        let queued = queue["slots"]
            .as_array()
            .into_iter()
            .flatten()
            .find(ours)
            .map(queue_item);
        Ok(queued.or_else(|| {
            hist["slots"]
                .as_array()
                .into_iter()
                .flatten()
                .find(ours)
                .map(history_item)
        }))
    }

    pub fn activity(&self, limit: usize) -> Result<Value> {
        let queue = self.call(&[("mode", "queue".into()), ("limit", "50".into())])?["queue"].clone();
        let hist = self.call(&[
            ("mode", "history".into()),
            ("limit", limit.to_string()),
            ("category", self.category.clone()),
        ])?["history"]
            .clone();
        let mut items = Vec::new();
        for s in queue["slots"].as_array().cloned().unwrap_or_default() {
            if !self.category.is_empty() && !(s["cat"].is_null() || s["cat"].as_str() == Some(&self.category)) {
                continue;
            }
            items.push(queue_item(&s));
        }
        for s in hist["slots"].as_array().cloned().unwrap_or_default() {
            items.push(history_item(&s));
        }
        Ok(
            json!({"paused": queue["paused"].as_bool().unwrap_or(false), "speed": queue["speed"],
                  "kbpersec": number(&queue["kbpersec"]), "items": items}),
        )
    }
}

fn queue_item(s: &Value) -> Value {
    let pct = s["percentage"]
        .as_str()
        .and_then(|p| p.parse::<f64>().ok())
        .or_else(|| s["percentage"].as_f64())
        .unwrap_or(0.0);
    json!({"id": s["nzo_id"], "name": s["filename"], "status": s["status"], "progress": pct / 100.0,
           "size": s["size"], "left": s["timeleft"], "mb": number(&s["mb"]),
           "mbleft": number(&s["mbleft"]), "done": false})
}

fn history_item(s: &Value) -> Value {
    let error = s["fail_message"]
        .as_str()
        .filter(|m| !m.is_empty())
        .map(Value::from)
        .unwrap_or(Value::Null);
    json!({"id": s["nzo_id"], "name": s["name"], "status": s["status"],
           "progress": if s["status"] == "Completed" { 1.0 } else { 0.0 }, "size": s["size"], "error": error,
           "path": s["storage"],
           // in the history but still being checked, repaired or unpacked: not finished yet –
           // only "Completed" and "Failed" are an outcome
           "done": matches!(s["status"].as_str(), Some("Completed" | "Failed")),
           "finished": s["completed"]})
}

/// SABnzbd sends most numbers as text ("850.21"); missing or odd ones are null.
fn number(v: &Value) -> Value {
    v.as_f64()
        .or_else(|| v.as_str().and_then(|s| s.trim().parse::<f64>().ok()))
        .filter(|n| n.is_finite() && *n >= 0.0)
        .map_or(Value::Null, |n| json!(n))
}

// -- configuration + search service ------------------------------------------------------------------

/// scheme://host:port of a configured URL – keys are bound to it.
fn host(url: &str) -> String {
    let u = url.trim();
    if u.is_empty() {
        return String::new();
    }
    let u = if is_match(rx!(r"(?i)^https?://"), u) {
        u.to_string()
    } else {
        format!("http://{u}")
    };
    http::origin(&u)
}

fn hostname(url: &str) -> String {
    http::origin(url)
        .split("://")
        .nth(1)
        .and_then(|h| h.rsplit_once(':'))
        .map(|x| x.0.to_string())
        .unwrap_or_default()
}

fn truthy(v: Option<&Value>, default: bool) -> bool {
    match v {
        None => default,
        Some(Value::Null) | Some(Value::Bool(false)) => false,
        Some(Value::Number(n)) => n.as_f64() != Some(0.0),
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Array(a)) => !a.is_empty(),
        Some(Value::Object(o)) => !o.is_empty(),
        Some(Value::Bool(true)) => true,
    }
}

fn text_of(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

/// Indexers + SABnzbd (stored in the database, keys never leave the server), search cache, grab log.
pub struct Usenet {
    db: Db,
    get: Box<Getter>,
    lock: Mutex<()>,
    /// indexer → (until, it is the daily limit)
    pauses: Mutex<HashMap<String, (f64, bool)>>,
    results: Mutex<Found>,
}

/// The releases of the latest searches by the id the browser (or the request) picks them with: the oldest make room.
/// (Never all at once: a search goes round by round and must still find its first round's pick.)
#[derive(Default)]
struct Found {
    by_id: HashMap<String, Value>,
    order: VecDeque<String>,
}

/// How many search results are kept.
const FOUND_KEPT: usize = 2000;

impl Found {
    /// The results of one search: what makes room for them are older ones, never these.
    fn add(&mut self, batch: Vec<(String, Value)>) {
        while self.order.len() + batch.len() > FOUND_KEPT {
            let Some(old) = self.order.pop_front() else { break };
            self.by_id.remove(&old);
        }
        for (id, r) in batch {
            self.order.push_back(id.clone());
            self.by_id.insert(id, r);
        }
    }

    fn get(&self, id: &str) -> Option<&Value> {
        self.by_id.get(id)
    }
}

/// How often a feed-mode indexer is read, how many pages (and releases per page), how long releases are kept.
const FEED_EVERY: f64 = 24.0 * 3600.0;
const FEED_PAGES: usize = 5;
const FEED_PER_PAGE: usize = 100;
const FEED_KEEP_DAYS: f64 = 30.0;
const FEED_MAX: usize = 3000;

/// The words of a title or query for matching: lower case, no accents, split at everything that is not a letter or digit.
fn feed_words(text: &str) -> Vec<String> {
    no_accents(&text.to_lowercase())
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_string)
        .collect()
}

/// The same release found twice (at two indexers, or by two searches): the same name whatever the signs in it, and a
/// size that differs only by how the indexer counts (with or without the repair files).
fn same_release(a: &Value, b: &Value) -> bool {
    let name = |r: &Value| sub(rx!(r"[\W_]+"), &r["title"].as_str().unwrap_or("").to_lowercase(), "");
    let size = |r: &Value| r["size"].as_f64().unwrap_or(0.0);
    let (x, y) = (size(a), size(b));
    (x - y).abs() <= x.max(y) * 0.03 && name(a) == name(b)
}

fn dedupe_key(r: &Value) -> String {
    let title = r["title"].as_str().unwrap_or("").to_lowercase();
    format!(
        "{}{}",
        sub(rx!(r"[\W_]+"), &title, ""),
        r["size"].as_i64().unwrap_or(0) >> 20
    )
}

impl Usenet {
    pub fn new(db: Db) -> Self {
        Self::with_getter(db, Box::new(http_get))
    }

    pub fn with_getter(db: Db, get: Box<Getter>) -> Self {
        Usenet {
            db,
            get,
            lock: Mutex::new(()),
            pauses: Mutex::new(HashMap::new()),
            results: Mutex::default(),
        }
    }

    fn load(&self) -> Map<String, Value> {
        let mut data = self
            .db
            .get("sources")
            .and_then(|v| v.as_object().cloned())
            .unwrap_or_default();
        if !data.get("indexers").is_some_and(Value::is_array) {
            data.insert("indexers".into(), json!([]));
        }
        if !data.get("sab").is_some_and(Value::is_object) {
            data.insert("sab".into(), json!({}));
        }
        data
    }

    /// Downloads through SABnzbd and indexers are switched on (Settings → Downloads). Off on a new installation;
    /// an installation from before the switch, with indexers or SABnzbd entered, keeps working as it did.
    fn switched_on(data: &Map<String, Value>) -> bool {
        match data.get("on") {
            Some(Value::Bool(on)) => *on,
            _ => {
                data["indexers"]
                    .as_array()
                    .is_some_and(|a| a.iter().any(|i| truthy(i.get(SECRET), false)))
                    || truthy(data["sab"].get(SECRET), false)
            }
        }
    }

    pub fn is_on(&self) -> bool {
        Self::switched_on(&self.load())
    }

    /// Config for the UI – keys replaced by a flag.
    pub fn public_config(&self) -> Value {
        let data = self.load();
        let hide = |v: &Value| {
            let mut o = v.as_object().cloned().unwrap_or_default();
            let set = truthy(o.remove(SECRET).as_ref(), false);
            o.insert("apikey_set".into(), json!(set));
            Value::Object(o)
        };
        let indexers: Vec<Value> = data["indexers"].as_array().into_iter().flatten().map(hide).collect();
        json!({"on": Self::switched_on(&data), "indexers": indexers, "sab": hide(&data["sab"]), "configured": self.configured()})
    }

    /// Take the Usenet indexers of a Prowlarr: each is added as an indexer of its own (Prowlarr answers as a Newznab
    /// indexer under `<address>/<id>/api`, with Prowlarr's API key). Indexers already known by address stay as they
    /// are; nothing is removed. Returns {added, known, skipped}.
    pub fn import_prowlarr(&self, base: &str, key: &str) -> Result<Value> {
        let base = base.trim().trim_end_matches('/');
        let base = if is_match(rx!(r"(?i)^https?://"), base) {
            base.to_string()
        } else {
            format!("http://{base}")
        };
        let key = key.trim();
        if key.is_empty() {
            return fail(t("Der API-Schlüssel von Prowlarr fehlt", &[]));
        }
        let raw = (self.get)(&format!(
            "{base}/api/v1/indexer?{}",
            encode(&[("apikey", key.to_string())])
        ))
        .map_err(|e| UsenetError::Failed(format!("Prowlarr: {}", redact(&e.to_string()))))?;
        let list: Value =
            serde_json::from_slice(&raw).map_err(|_| UsenetError::Failed(t("Prowlarr: unerwartete Antwort", &[])))?;
        let Some(list) = list.as_array() else {
            return fail(t("Prowlarr: unerwartete Antwort", &[]));
        };
        let _g = self.lock.lock().unwrap_or_else(|p| p.into_inner());
        let mut data = self.load();
        let mut indexers: Vec<Value> = data["indexers"].as_array().cloned().unwrap_or_default();
        let known_urls: Vec<String> = indexers
            .iter()
            .map(|i| api_url(&text_of(&i["url"])).to_lowercase())
            .collect();
        let (mut added, mut known, mut skipped) = (0, 0, 0);
        for p in list {
            let id = p["id"].as_i64().unwrap_or(0);
            if id <= 0 || p["protocol"].as_str() != Some("usenet") || p["enable"] == false {
                skipped += 1; // torrents and switched-off indexers are not for Hörwerk
                continue;
            }
            let url = format!("{base}/{id}");
            if known_urls.contains(&api_url(&url).to_lowercase()) {
                known += 1;
                continue;
            }
            let name = text_of(&p["name"]);
            indexers.push(
                json!({"name": format!("Prowlarr: {}", if name.is_empty() { id.to_string() } else { name }),
                                 "url": url, "categories": DEFAULT_CATEGORIES, "enabled": true, SECRET: key}),
            );
            added += 1;
        }
        data.insert("indexers".into(), Value::Array(indexers));
        drop(_g);
        self.update_config(&Value::Object(data));
        Ok(json!({"added": added, "known": known, "skipped": skipped}))
    }

    /// Indexers and SABnzbd for the settings export – the API keys only when asked for.
    pub fn export_config(&self, with_keys: bool) -> Value {
        let data = self.load();
        let strip = |v: &Value| {
            let mut o = v.as_object().cloned().unwrap_or_default();
            if !with_keys {
                o.remove(SECRET);
            }
            Value::Object(o)
        };
        let indexers: Vec<Value> = data["indexers"].as_array().into_iter().flatten().map(strip).collect();
        let mut out = json!({"indexers": indexers, "sab": strip(&data["sab"])});
        if let Some(on) = data.get("on").filter(|v| v.is_boolean()) {
            out["on"] = on.clone();
        }
        out
    }

    /// Would `update_config` take this as it is? A row with a name or a key but no address is no indexer: it is
    /// refused (with the row it is about), never dropped without a word. A row that is empty altogether is nothing.
    /// And what is typed as an address – of an indexer or SABnzbd – must be one.
    pub fn validate(new: &Value) -> std::result::Result<(), Refused> {
        for (n, i) in new["indexers"].as_array().into_iter().flatten().enumerate() {
            if !i.is_object() {
                continue;
            }
            if !text_of(&i["url"]).trim().is_empty() {
                http::check_address(&text_of(&i["url"]), "https://indexer.example/api").map_err(|message| Refused {
                    field: format!("indexers.{n}.url"),
                    message,
                })?;
                continue;
            }
            let name = text_of(&i["name"]).trim().to_string();
            if name.is_empty() && text_of(&i[SECRET]).trim().is_empty() && text_of(&i["id"]).is_empty() {
                continue; // the empty row of a new form
            }
            let message = if name.is_empty() {
                t("Indexer {n}: die Adresse fehlt", &[("n", &(n + 1).to_string())])
            } else {
                t("Indexer „{name}“: die Adresse fehlt", &[("name", &name)])
            };
            return Err(Refused {
                field: format!("indexers.{n}.url"),
                message,
            });
        }
        http::check_address(&text_of(&new["sab"]["url"]), "http://tower:8080").map_err(|message| Refused {
            field: "sab_url".into(),
            message,
        })
    }

    /// Whose saved API keys `update_config` would delete: their address is another server now and no new key is typed.
    pub fn drops_keys(&self, new: &Value) -> Vec<String> {
        let old = self.load();
        let lost = |stored: &Value, now: &Value| {
            truthy(stored.get(SECRET), false)
                && text_of(&now[SECRET]).trim().is_empty()
                && host(&text_of(&stored["url"])) != host(&text_of(&now["url"]))
        };
        let mut out = Vec::new();
        for i in new["indexers"].as_array().into_iter().flatten() {
            let stored = old["indexers"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|s| s["id"] == i["id"]);
            // a row without an address is refused before, so none is asked about
            if let Some(stored) = stored
                && lost(stored, i)
            {
                out.push(text_of(&stored["name"]));
            }
        }
        if lost(&old["sab"], &new["sab"]) {
            out.push("SABnzbd".into());
        }
        out
    }

    /// Empty or missing API keys keep the stored ones – but never for another server.
    pub fn update_config(&self, new: &Value) -> Value {
        {
            let _g = self.lock.lock().unwrap_or_else(|p| p.into_inner());
            let old = self.load();
            let old_idx: HashMap<String, Value> = old["indexers"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|i| (text_of(&i["id"]), i.clone()))
                .collect();
            let mut indexers = Vec::new();
            for i in new["indexers"].as_array().into_iter().flatten() {
                if !i.is_object() || text_of(&i["url"]).trim().is_empty() {
                    continue;
                }
                let url = http::lower_scheme(text_of(&i["url"]).trim());
                let mut prev = old_idx.get(&text_of(&i["id"])).cloned().unwrap_or(json!({}));
                if host(&text_of(&prev["url"])) != host(&url) {
                    prev = json!({}); // new address: the stored key must not travel to another server
                }
                let id = if truthy(i.get("id"), false) {
                    text_of(&i["id"])
                } else {
                    let mut b = [0u8; 4];
                    rand::rng().fill_bytes(&mut b);
                    hex::encode(b)
                };
                let name = text_of(&i["name"]).trim().to_string();
                let name = if name.is_empty() {
                    Some(hostname(&api_url(&url)))
                        .filter(|h| !h.is_empty())
                        .unwrap_or_else(|| "Indexer".into())
                } else {
                    name
                };
                let cats_raw = if truthy(i.get("categories"), false) {
                    text_of(&i["categories"])
                } else {
                    DEFAULT_CATEGORIES.into()
                };
                let cats: String = cats_raw.chars().filter(|c| c.is_ascii_digit() || *c == ',').collect();
                let key = text_of(&i[SECRET]).trim().to_string();
                // at most one preferred indexer: it is asked first, the others only when it has nothing fitting
                let preferred = truthy(i.get("preferred"), false)
                    && truthy(i.get("enabled"), true)
                    && !indexers.iter().any(|x: &Value| x["preferred"] == true);
                indexers.push(json!({"id": id, "name": name, "url": url,
                                     "categories": if cats.is_empty() { DEFAULT_CATEGORIES.to_string() } else { cats },
                                     "enabled": truthy(i.get("enabled"), true), "preferred": preferred,
                                     "feed": truthy(i.get("feed"), false),
                                     SECRET: if key.is_empty() { text_of(&prev[SECRET]) } else { key }}));
            }
            let sab_new = &new["sab"];
            let sab_url = http::lower_scheme(text_of(&sab_new["url"]).trim());
            let old_key = if host(&text_of(&old["sab"]["url"])) == host(&sab_url) {
                text_of(&old["sab"][SECRET])
            } else {
                String::new()
            };
            let key = text_of(&sab_new[SECRET]).trim().to_string();
            let sab = json!({"url": sab_url, "category": text_of(&sab_new["category"]).trim(),
                             SECRET: if key.is_empty() { old_key } else { key }});
            let mut stored = json!({"indexers": indexers, "sab": sab});
            // the switch: as sent, else as it was (an older installation without it stays without it)
            if let Some(on) = new
                .get("on")
                .filter(|v| v.is_boolean())
                .or_else(|| old.get("on").filter(|v| v.is_boolean()))
            {
                stored["on"] = on.clone();
            }
            let _ = self.db.put("sources", &stored);
        }
        self.public_config()
    }

    /// What is ready to use – nothing while downloads are switched off.
    pub fn configured(&self) -> Value {
        let data = self.load();
        if !Self::switched_on(&data) {
            return json!({"indexers": 0, "sab": false});
        }
        let indexers = data["indexers"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|i| truthy(i.get("enabled"), true) && truthy(i.get(SECRET), false))
            .count();
        json!({"indexers": indexers, "sab": truthy(data["sab"].get("url"), false) && truthy(data["sab"].get(SECRET), false)})
    }

    pub fn has_indexers(&self) -> bool {
        self.configured()["indexers"].as_u64().unwrap_or(0) > 0
    }

    /// The indexers that are searched on their daily copy.
    pub fn feed_names(&self) -> Vec<String> {
        self.tiers()
            .into_iter()
            .flatten()
            .filter(|i| i.feed)
            .map(|i| i.name)
            .collect()
    }

    pub fn has_sab(&self) -> bool {
        self.configured()["sab"].as_bool().unwrap_or(false)
    }

    /// The enabled indexers in the order they are asked, one step each: the one marked "Zuerst" in front, then the
    /// list from top to bottom. A search stops at the first step that brought something fitting.
    fn tiers(&self) -> Vec<Vec<Newznab<'_>>> {
        let (mut first, mut rest) = (Vec::new(), Vec::new());
        let data = self.load();
        if !Self::switched_on(&data) {
            return Vec::new();
        }
        for i in data["indexers"].as_array().into_iter().flatten() {
            if !truthy(i.get("enabled"), true) {
                continue;
            }
            let idx = Newznab::new(
                &text_of(&i["name"]),
                &text_of(&i["url"]),
                &text_of(&i[SECRET]),
                &text_of(&i["categories"]),
                &*self.get,
            )
            .with_feed(&text_of(&i["id"]), truthy(i.get("feed"), false));
            if truthy(i.get("preferred"), false) && first.is_empty() {
                first.push(idx);
            } else {
                rest.push(idx);
            }
        }
        first.into_iter().chain(rest).map(|i| vec![i]).collect()
    }

    fn sab(&self) -> Result<Sabnzbd<'_>> {
        let data = self.load();
        if !Self::switched_on(&data) {
            return fail(t("Downloads sind ausgeschaltet (Einstellungen → Downloads)", &[]));
        }
        let s = data["sab"].clone();
        if !truthy(s.get("url"), false) || !truthy(s.get(SECRET), false) {
            return fail(t("SABnzbd ist noch nicht eingerichtet", &[]));
        }
        Ok(Sabnzbd::new(
            &text_of(&s["url"]),
            &text_of(&s[SECRET]),
            &text_of(&s["category"]),
            &*self.get,
        ))
    }

    /// Stop a running download (a request that was deleted) – SABnzbd deletes its files.
    pub fn cancel_download(&self, nzo_id: &str) -> Result<Option<String>> {
        if nzo_id.is_empty() {
            return Ok(None);
        }
        self.sab()?.cancel(nzo_id)
    }

    /// Who a connection test is about, for the line it answers with: SABnzbd, or the name of the indexer.
    pub fn test_label(&self, kind: &str, index_id: &str) -> String {
        if kind == "sab" {
            return "SABnzbd".into();
        }
        self.load()["indexers"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|i| text_of(&i["id"]) == index_id)
            .map(|i| text_of(&i["name"]))
            .unwrap_or_default()
    }

    pub fn test(&self, kind: &str, index_id: &str) -> Result<String> {
        if kind == "sab" {
            return self.sab()?.test();
        }
        for i in self.load()["indexers"].as_array().into_iter().flatten() {
            if text_of(&i["id"]) == index_id {
                return Newznab::new(
                    &text_of(&i["name"]),
                    &text_of(&i["url"]),
                    &text_of(&i[SECRET]),
                    &text_of(&i["categories"]),
                    &*self.get,
                )
                .test();
            }
        }
        fail(t("Indexer nicht gefunden", &[]))
    }

    /// Until when an indexer gets no searches (it answered 429 or its daily limit is used up) – 0 when it
    /// may be asked.
    pub fn paused(&self, name: &str) -> f64 {
        let (until, _) = self
            .pauses
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(name)
            .copied()
            .unwrap_or((0.0, false));
        if until > now() { until } else { 0.0 }
    }

    /// Its daily limit is used up: it rests until midnight (not an error).
    pub fn resting(&self, name: &str) -> bool {
        self.paused(name) > 0.0
            && self
                .pauses
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .get(name)
                .is_some_and(|p| p.1)
    }

    fn pause(&self, name: &str, wait: f64) {
        let daily = wait.is_infinite();
        let until = if daily { next_reset(now()) } else { now() + wait };
        self.pauses
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(name.to_string(), (until, daily));
    }

    /// Search for the query (plus `extra`), in all umlaut spellings (`variants` = false: exactly these). With a
    /// preferred indexer only that one is asked – the others follow when it found nothing, or at once with
    /// `everywhere`. The answer names who was asked (`asked`) and who was not needed (`skipped`).
    /// A search somebody asked for (the search page, the release window, a new request): every indexer is asked
    /// itself, also the ones in feed mode.
    pub fn search(
        &self,
        query: &str,
        language: &str,
        extra: &[String],
        variants: bool,
        limit: usize,
        everywhere: bool,
    ) -> Result<Value> {
        self.search_mode(query, language, extra, variants, limit, everywhere, true)
    }

    /// `direct` false: the repeated search for an old request – indexers in feed mode are not asked, their daily
    /// copy is searched instead.
    #[allow(clippy::too_many_arguments)]
    pub fn search_mode(
        &self,
        query: &str,
        language: &str,
        extra: &[String],
        variants: bool,
        limit: usize,
        everywhere: bool,
        direct: bool,
    ) -> Result<Value> {
        let mut tiers = self.tiers();
        if tiers.is_empty() {
            return fail(t("Noch kein Indexer eingerichtet", &[]));
        }
        if everywhere {
            tiers = vec![tiers.into_iter().flatten().collect()];
        }
        let names = |t: &[Newznab]| t.iter().map(|i| i.name.clone()).collect::<Vec<_>>();
        let mut asked: Vec<String> = Vec::new();
        let mut errors: Vec<Value> = Vec::new();
        let mut resting: Vec<Value> = Vec::new();
        let mut out = json!({});
        let mut skipped: Vec<String> = Vec::new();
        let mut it = tiers.into_iter();
        while let Some(tier) = it.next() {
            asked.extend(names(&tier));
            out = self.search_in(&tier, query, language, extra, variants, limit, direct)?;
            errors.extend(out["errors"].as_array().cloned().unwrap_or_default());
            resting.extend(out["resting"].as_array().cloned().unwrap_or_default());
            if out["results"].as_array().is_some_and(|r| !r.is_empty()) {
                skipped = it.flat_map(|t| names(&t)).collect();
                break;
            }
        }
        out["errors"] = json!(errors);
        out["resting"] = json!(resting);
        out["asked"] = json!(asked);
        out["skipped"] = json!(skipped);
        Ok(out)
    }

    /// The stored copy of a feed-mode indexer, brought up to date at most once a day: a few pages of its newest
    /// releases instead of one search per request (indexers with a daily limit run dry on the searches of many
    /// open requests; the feed is 1–5 calls a day).
    fn feed_items(&self, idx: &Newznab<'_>) -> Result<Vec<Value>> {
        let stored = self.db.get(&format!("feed:{}", idx.id)).unwrap_or(json!({}));
        if now() - stored["fetched"].as_f64().unwrap_or(0.0) < FEED_EVERY {
            return Ok(stored["items"].as_array().cloned().unwrap_or_default());
        }
        self.read_feed(idx)
    }

    /// Reads the newest releases of an indexer now and adds them to its copy.
    fn read_feed(&self, idx: &Newznab<'_>) -> Result<Vec<Value>> {
        let key = format!("feed:{}", idx.id);
        let stored = self.db.get(&key).unwrap_or(json!({}));
        let fetched = stored["fetched"].as_f64().unwrap_or(0.0);
        let mut items: Vec<Value> = stored["items"].as_array().cloned().unwrap_or_default();
        let mut fresh: Vec<Value> = Vec::new();
        let read = (|| -> Result<()> {
            for page in 0..FEED_PAGES {
                let batch = idx.feed_page(page * FEED_PER_PAGE, FEED_PER_PAGE)?;
                let n = batch.len();
                let oldest = batch
                    .iter()
                    .filter_map(|r| r["published"].as_f64())
                    .fold(f64::INFINITY, f64::min);
                fresh.extend(batch);
                // up to what the last read already had (a day of overlap), or no more pages
                if n < FEED_PER_PAGE || (fetched > 0.0 && oldest < fetched - 86400.0) {
                    break;
                }
            }
            Ok(())
        })();
        match read {
            Ok(()) => {}
            // the limit or a pause is the caller's business; with a stored copy a failed read is not the end of the search
            Err(e @ UsenetError::RateLimited(..)) => return Err(e),
            Err(e) if items.is_empty() && fresh.is_empty() => return Err(e),
            Err(_) => {}
        }
        let horizon = now() - FEED_KEEP_DAYS * 86400.0;
        let mut seen: HashSet<String> = HashSet::new();
        items = fresh
            .into_iter()
            .chain(items)
            .filter(|r| r["published"].as_f64().is_none_or(|p| p >= horizon))
            .filter(|r| seen.insert(dedupe_key(r)))
            .take(FEED_MAX)
            .collect();
        let _ = self.db.put(&key, &json!({"fetched": now(), "items": items}));
        Ok(items)
    }

    /// The daily read of all indexers in feed mode: once a day all of them are read in one pass – the newest releases
    /// of their audiobook categories, a few pages – and the time of that pass is returned (0 = no indexer in feed
    /// mode). The caller then searches its old requests once on the fresh copies. The pass has a time of its own:
    /// copies renewed each at its own hour made every old request search once per indexer. An indexer that is resting
    /// or answers with an error gets its copy with a later search, without another round for all requests.
    pub fn refresh_feeds(&self) -> f64 {
        const ROUND: &str = "feed:round";
        let feeds: Vec<Newznab<'_>> = self.tiers().into_iter().flatten().filter(|i| i.feed).collect();
        if feeds.is_empty() {
            return 0.0;
        }
        let fetched = |idx: &Newznab<'_>| {
            let copy = self.db.get(&format!("feed:{}", idx.id));
            copy.and_then(|v| v["fetched"].as_f64()).unwrap_or(0.0)
        };
        let round = self.db.get(ROUND).unwrap_or(Value::Null);
        // before the first pass: the copies that are there already count as one
        let at = round["at"]
            .as_f64()
            .unwrap_or_else(|| feeds.iter().map(fetched).fold(0.0, f64::max));
        let next = round["next"].as_f64().unwrap_or(at + FEED_EVERY);
        // a day later – or at once for an indexer that has never been read
        let ready = |idx: &Newznab<'_>| self.paused(&idx.name) <= 0.0;
        if now() < next && !feeds.iter().any(|i| fetched(i) == 0.0 && ready(i)) {
            return at;
        }
        let mut read = false;
        for idx in feeds.iter().filter(|i| ready(i)) {
            match self.read_feed(idx) {
                Ok(_) => {
                    read = true;
                    if idx.used_up() {
                        self.pause(&idx.name, UNTIL_MIDNIGHT);
                    }
                }
                Err(UsenetError::RateLimited(_, wait)) => self.pause(&idx.name, wait),
                Err(UsenetError::Failed(e)) => {
                    crate::text::warn("Indexer", &e);
                    if fetched(idx) == 0.0 {
                        // nothing read yet: try again in an hour, not every few minutes
                        let _ = self.db.put(
                            &format!("feed:{}", idx.id),
                            &json!({"fetched": now() - FEED_EVERY + 3600.0, "items": []}),
                        );
                    }
                }
            }
        }
        // none could be read: the old copies stand, the next try is in an hour
        let (at, next) = if read {
            (now(), now() + FEED_EVERY)
        } else {
            (at, now() + 3600.0)
        };
        let _ = self.db.put(ROUND, &json!({"at": at, "next": next}));
        at
    }

    /// A search on the stored feed: every word of the query must be in the release name.
    fn feed_search(&self, idx: &Newznab<'_>, query: &str, limit: usize) -> Result<Vec<Value>> {
        let words = feed_words(query);
        if words.is_empty() {
            return Ok(Vec::new());
        }
        Ok(self
            .feed_items(idx)?
            .into_iter()
            .filter(|r| {
                let have: HashSet<String> = feed_words(r["title"].as_str().unwrap_or("")).into_iter().collect();
                words.iter().all(|w| have.contains(w))
            })
            .take(limit)
            .collect())
    }

    #[allow(clippy::too_many_arguments)]
    fn search_in(
        &self,
        indexers: &[Newznab<'_>],
        query: &str,
        language: &str,
        extra: &[String],
        variants: bool,
        limit: usize,
        direct: bool,
    ) -> Result<Value> {
        let mut queries: Vec<String> = Vec::new();
        for q in std::iter::once(query.to_string()).chain(extra.iter().filter(|e| !e.trim().is_empty()).cloned()) {
            let vs = if variants {
                query_variants(&q)
            } else {
                vec![q.split_whitespace().collect::<Vec<_>>().join(" ")]
            };
            for v in vs {
                if !queries.contains(&v) {
                    queries.push(v);
                }
            }
        }
        queries.truncate(limit.max(1));
        let errors: Mutex<Vec<(usize, String)>> = Mutex::new(Vec::new());
        let resting: Mutex<Vec<(usize, String)>> = Mutex::new(Vec::new());
        // one query after the other per indexer – a burst of parallel queries is what makes indexers answer 429
        let found: Vec<Vec<Value>> = std::thread::scope(|scope| {
            let handles: Vec<_> = indexers
                .iter()
                .enumerate()
                .map(|(n, idx)| {
                    let (queries, errors, resting) = (&queries, &errors, &resting);
                    scope.spawn(move || {
                        let mut found = Vec::new();
                        for (i, q) in queries.iter().enumerate() {
                            if self.paused(&idx.name) > 0.0 {
                                break;
                            }
                            let searched = if idx.feed && !direct {
                                self.feed_search(idx, q, 100)
                            } else {
                                idx.search_with(q, 100, i == 0)
                            };
                            match searched {
                                Ok(r) => {
                                    found.extend(r);
                                    if idx.used_up() {
                                        self.pause(&idx.name, UNTIL_MIDNIGHT);
                                    }
                                }
                                Err(UsenetError::RateLimited(_, wait)) => {
                                    self.pause(&idx.name, wait);
                                    break;
                                }
                                Err(UsenetError::Failed(e)) => {
                                    let msg = if e.starts_with(&idx.name) {
                                        e
                                    } else {
                                        format!("{}: {e}", idx.name)
                                    };
                                    let mut errs = errors.lock().unwrap_or_else(|p| p.into_inner());
                                    errs.retain(|(i, _)| *i != n);
                                    errs.push((n, msg));
                                }
                            }
                        }
                        if self.resting(&idx.name) {
                            resting
                                .lock()
                                .unwrap_or_else(|p| p.into_inner())
                                .push((n, idx.name.clone()));
                        } else if self.paused(&idx.name) > 0.0 {
                            let paused = self.paused(&idx.name);
                            let mut errs = errors.lock().unwrap_or_else(|p| p.into_inner());
                            errs.retain(|(i, _)| *i != n);
                            errs.push((
                                n,
                                t(
                                    "{name}: zu viele Anfragen – Pause bis {time}",
                                    &[("name", &idx.name), ("time", &crate::text::local_hm(paused))],
                                ),
                            ));
                        }
                        found
                    })
                })
                .collect();
            handles.into_iter().map(|h| h.join().unwrap_or_default()).collect()
        });
        let mut rest = resting.into_inner().unwrap_or_else(|p| p.into_inner());
        rest.sort_by_key(|(i, _)| *i);
        let rest: Vec<String> = rest.into_iter().map(|r| r.1).collect();
        let mut errs = errors.into_inner().unwrap_or_else(|p| p.into_inner());
        errs.sort_by_key(|(i, _)| *i);
        // one entry per release (several indexers often carry the same one)
        let mut ranked: Vec<Value> = Vec::new();
        for r in found.into_iter().flatten() {
            let Some(first) = ranked.iter_mut().find(|x| same_release(x, &r)) else {
                ranked.push(r);
                continue;
            };
            let ix = r["indexer"].clone();
            let mut also = first["also"].as_array().cloned().unwrap_or_default();
            if ix != first["indexer"] && !also.contains(&ix) {
                also.push(ix);
                first["also"] = json!(also);
            }
        }
        let wanted = std::iter::once(query.to_string())
            .chain(extra.iter().cloned())
            .collect::<Vec<_>>()
            .join(" ");
        // stable sort by the rank tuple, best first (like Python's sorted(reverse=True), which keeps ties in order)
        let keyed: Vec<(RankKey, Value)> = ranked.drain(..).map(|r| (rank_key(&r, &wanted, language), r)).collect();
        let mut keyed = keyed;
        keyed.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
        let mut out = Vec::new();
        {
            let mut batch = Vec::new();
            for (_, r) in keyed {
                let mut b = [0u8; 6];
                rand::rng().fill_bytes(&mut b);
                let rid = hex::encode(b);
                let mut stored = r.clone();
                stored["query"] = json!(query);
                batch.push((rid.clone(), stored));
                let mut shown = r;
                if let Some(o) = shown.as_object_mut() {
                    o.remove("link");
                }
                shown["id"] = json!(rid);
                out.push(shown);
            }
            self.results.lock().unwrap_or_else(|p| p.into_inner()).add(batch);
        }
        Ok(
            json!({"results": out, "errors": errs.into_iter().map(|e| e.1).collect::<Vec<_>>(), "resting": rest,
                  "queries": queries}),
        )
    }

    /// Search round by round until `fits` likes the results so far; never more than `budget` queries per indexer.
    /// With a preferred indexer: all rounds there first – the other indexers only when nothing fitting came up.
    pub fn search_stages(
        &self,
        stages: &[Vec<String>],
        fits: &dyn Fn(&[Value]) -> bool,
        language: &str,
        budget: usize,
        everywhere: bool,
    ) -> Result<Value> {
        self.search_stages_mode(stages, fits, language, budget, everywhere, true)
    }

    /// Like `search_stages`; with `direct` false the indexers in feed mode are searched on their daily copy.
    pub fn search_stages_mode(
        &self,
        stages: &[Vec<String>],
        fits: &dyn Fn(&[Value]) -> bool,
        language: &str,
        budget: usize,
        everywhere: bool,
        direct: bool,
    ) -> Result<Value> {
        let mut tiers = self.tiers();
        if tiers.is_empty() {
            return fail(t("Noch kein Indexer eingerichtet", &[]));
        }
        if everywhere {
            tiers = vec![tiers.into_iter().flatten().collect()];
        }
        let names = |t: &[Newznab]| t.iter().map(|i| i.name.clone()).collect::<Vec<_>>();
        let mut results: Vec<Value> = Vec::new();
        let mut errors: Vec<String> = Vec::new();
        let mut resting: Vec<String> = Vec::new();
        let mut queries: Vec<String> = Vec::new();
        let (mut who, mut skipped): (Vec<String>, Vec<String>) = (Vec::new(), Vec::new());
        let mut rounds = 0;
        let mut it = tiers.into_iter();
        while let Some(tier) = it.next() {
            who.extend(names(&tier));
            let res = self.stages_in(&tier, stages, fits, language, budget, &mut results, direct)?;
            rounds += res.0;
            for e in res.1 {
                if !errors.contains(&e) {
                    errors.push(e);
                }
            }
            for q in res.2 {
                if !queries.contains(&q) {
                    queries.push(q);
                }
            }
            for r in res.3 {
                if !resting.contains(&r) {
                    resting.push(r);
                }
            }
            if !results.is_empty() && fits(&results) {
                skipped = it.flat_map(|t| names(&t)).collect();
                break;
            }
        }
        Ok(json!({"results": results, "errors": errors,
                  "resting": resting, "queries": queries, "rounds": rounds, "asked": who, "skipped": skipped}))
    }

    /// The rounds on one group of indexers; results are added to `results`.
    #[allow(clippy::too_many_arguments)]
    fn stages_in(
        &self,
        indexers: &[Newznab<'_>],
        stages: &[Vec<String>],
        fits: &dyn Fn(&[Value]) -> bool,
        language: &str,
        budget: usize,
        results: &mut Vec<Value>,
        direct: bool,
    ) -> Result<Rounds> {
        let mut errors: Vec<String> = Vec::new();
        let mut resting: Vec<String> = Vec::new();
        let mut asked: Vec<String> = Vec::new();
        let mut rounds = 0;
        for stage in stages {
            let mut todo: Vec<String> = Vec::new();
            for v in stage.iter().flat_map(|q| query_variants(q)) {
                if !todo.contains(&v) && !asked.contains(&v) {
                    todo.push(v);
                }
            }
            todo.truncate(budget.saturating_sub(asked.len()));
            if todo.is_empty() {
                continue;
            }
            let res = self.search_in(indexers, &todo[0], language, &todo[1..], false, todo.len(), direct)?;
            rounds += 1;
            asked.extend(todo);
            for e in res["errors"].as_array().into_iter().flatten().filter_map(Value::as_str) {
                if !errors.iter().any(|x| x == e) {
                    errors.push(e.to_string());
                }
            }
            for r in res["resting"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
            {
                if !resting.iter().any(|x| x == r) {
                    resting.push(r.to_string());
                }
            }
            let got = res["results"].as_array().cloned().unwrap_or_default();
            for r in &got {
                if !results.iter().any(|x| same_release(x, r)) {
                    results.push(r.clone());
                }
            }
            let silent = res["errors"].as_array().map_or(0, Vec::len) + res["resting"].as_array().map_or(0, Vec::len);
            let all_failed = got.is_empty() && silent >= indexers.len();
            if (!results.is_empty() && fits(results)) || all_failed || asked.len() >= budget {
                break;
            }
        }
        Ok((rounds, errors, asked, resting))
    }

    pub fn send(&self, result_id: &str, hints: &Value) -> Result<Value> {
        let r = self
            .results
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(result_id)
            .cloned();
        let Some(r) = r else {
            return fail(t("Suchergebnis abgelaufen – bitte neu suchen", &[]));
        };
        let name = safe_release_name(r["title"].as_str().unwrap_or(""));
        let nzo = self.sab()?.add(r["link"].as_str().unwrap_or(""), &name)?;
        let mut info = json!({"query": r["query"]});
        if let (Some(o), Some(h)) = (info.as_object_mut(), hints.as_object()) {
            o.extend(h.clone());
        }
        info["nzo_id"] = json!(nzo);
        info["time"] = json!(now());
        self.remember(&name, &info);
        Ok(json!({"nzo_id": nzo, "title": name}))
    }

    /// An NZB file uploaded by hand: to SABnzbd, remembered like a grab (so the download is recognised when it
    /// arrives in the inbox, with the request it belongs to).
    pub fn send_nzb(&self, nzb: &[u8], name: &str, hints: &Value) -> Result<Value> {
        let name = safe_release_name(name);
        let nzo = self.sab()?.add_file(nzb, &name)?;
        let mut info = json!({"upload": true});
        if let (Some(o), Some(h)) = (info.as_object_mut(), hints.as_object()) {
            o.extend(h.clone());
        }
        info["nzo_id"] = json!(nzo);
        info["time"] = json!(now());
        self.remember(&name, &info);
        Ok(json!({"nzo_id": nzo, "title": name}))
    }

    fn remember(&self, name: &str, info: &Value) {
        let mut c = self.db.lock();
        if let Ok(tx) = c.transaction() {
            let _ = tx.execute(
                "INSERT OR REPLACE INTO grabs(name, key, time, data) VALUES(?,?,?,?)",
                rusqlite::params![
                    name,
                    grab_key(name),
                    info["time"].as_f64().unwrap_or_else(now),
                    compact(info)
                ],
            );
            let _ = tx.execute(
                "DELETE FROM grabs WHERE name NOT IN (SELECT name FROM grabs ORDER BY time DESC LIMIT 500)",
                [],
            );
            let _ = tx.commit();
        }
    }

    /// Search info for a download folder (SABnzbd names it after the release).
    pub fn hint_for(&self, folder_name: &str) -> Option<Value> {
        let data: Option<String> = self
            .db
            .lock()
            .query_row(
                "SELECT data FROM grabs WHERE key=? ORDER BY time DESC LIMIT 1",
                [grab_key(folder_name)],
                |r| r.get(0),
            )
            .ok();
        data.and_then(|d| serde_json::from_str(&d).ok())
    }

    pub fn activity(&self, limit: usize) -> Result<Value> {
        self.sab()?.activity(limit)
    }

    /// The download `nzo_id` in SABnzbd's queue or history (None: it is not there).
    pub fn download(&self, nzo_id: &str) -> Result<Option<Value>> {
        if nzo_id.is_empty() {
            return Ok(None);
        }
        self.sab()?.find(nzo_id)
    }

    /// Remove finished downloads from SABnzbd's history (all of our category, or just `ids`), except `keep`.
    pub fn clear_finished(&self, ids: Option<Vec<String>>, keep: &[String]) -> Result<Value> {
        let sab = self.sab()?;
        let wanted = match ids {
            Some(i) if !i.is_empty() => i,
            _ => sab.history_ids(500)?,
        };
        let kept = wanted.iter().filter(|i| keep.contains(i)).count();
        let todo: Vec<String> = wanted.into_iter().filter(|i| !keep.contains(i)).collect();
        let removed = sab.remove_history(&todo)?;
        Ok(json!({"removed": removed, "kept": kept}))
    }
}

impl Usenet {
    /// Results in search order for `query` (best first; equal ones keep their order).
    pub fn rank_results(&self, list: &mut [Value], query: &str, language: &str) -> Vec<Value> {
        let mut keyed: Vec<(RankKey, Value)> = list.iter().map(|r| (rank_key(r, query, language), r.clone())).collect();
        keyed.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
        keyed.into_iter().map(|x| x.1).collect()
    }
}

pub fn grab_key(name: &str) -> String {
    sub(rx!(r"[\W_]+"), &name.to_lowercase(), "")
}

type RankKey = (f64, i64, i64, i64, i64, f64);

/// Order of search results: share of the query's words, language, unabridged, format, grabs, date.
fn rank_key(r: &Value, query: &str, language: &str) -> RankKey {
    let mut words: Vec<String> = Vec::new();
    for w in match_words(query) {
        if w.chars().count() > 2 && !words.contains(&w) {
            words.push(w);
        }
    }
    let title = match_words(r["title"].as_str().unwrap_or("")).join(" ");
    let hits = words.iter().filter(|w| title.contains(w.as_str())).count() as f64 / words.len().max(1) as f64;
    let rl = r["language"].as_str().unwrap_or("");
    let lang = if !language.is_empty() && rl == language {
        1
    } else if rl.is_empty() {
        0
    } else if !language.is_empty() {
        -1
    } else {
        0
    };
    let fmt = match r["format"].as_str().unwrap_or("") {
        "M4B" => 2,
        "M4A" | "MP3" | "FLAC" => 1,
        _ => 0,
    };
    let abridged = i64::from(r["abridged"].as_bool().unwrap_or(false));
    (
        (hits * 10.0).round_ties_even() / 10.0,
        lang,
        -abridged,
        fmt,
        r["grabs"].as_i64().unwrap_or(0),
        r["published"].as_f64().unwrap_or(0.0),
    )
}

#[cfg(test)]
mod tests {
    #[test]
    fn daily_limit_rests_only_until_the_next_possible_reset() {
        let at = 1_794_700_000.0; // some moment
        let reset = next_reset(at);
        assert!(reset > at && reset <= at + 86400.0 + 60.0);
        let utc = ((at / 86400.0).floor() + 1.0) * 86400.0 + 60.0;
        assert!(reset <= utc);
    }

    use super::*;
    use std::sync::{Arc, Mutex};

    #[test]
    fn a_failed_caps_call_is_asked_again_after_minutes() {
        let get: Box<Getter> = Box::new(|_| Err(UsenetError::Failed("down".into())));
        let idx = Newznab::new("A", "http://capsfail.example", "k", "3030", &*get);
        assert_eq!(idx.audiobook_cats(), ["3030", "3000"]);
        let at = CAPS.lock().unwrap()[&idx.url].0;
        assert!(at + CAPS_TTL - now() <= 900.0, "kept for a day");
    }

    #[test]
    fn the_oldest_search_results_make_room_not_the_newest() {
        let u = Usenet::with_getter(
            Db::memory(),
            Box::new(|url: &str| {
                if url.contains("t=caps") {
                    return Ok(b"<caps/>".to_vec());
                }
                let q = url
                    .split("q=")
                    .nth(1)
                    .and_then(|x| x.split('&').next())
                    .unwrap_or("")
                    .to_string();
                let items: String = (0..900)
                    .map(|n| format!("<item><title>{q} {n}</title><link>http://a.example/{q}/{n}</link></item>"))
                    .collect();
                Ok(format!("<rss><channel>{items}</channel></rss>").into_bytes())
            }),
        );
        u.update_config(&json!({"indexers": [{"name": "A", "url": "http://a.example", "apikey": "k"}], "sab": {}}));
        let ids = |q: &str| -> Vec<String> {
            let res = u.search(q, "", &[], false, 1, false).unwrap();
            res["results"]
                .as_array()
                .unwrap()
                .iter()
                .map(|r| text_of(&r["id"]))
                .collect()
        };
        let held = |ids: &[String]| {
            let cache = u.results.lock().unwrap();
            ids.iter().filter(|i| cache.get(i.as_str()).is_some()).count()
        };
        let (first, second, third) = (ids("eins"), ids("zwei"), ids("drei"));
        assert_eq!(third.len(), 900);
        let fourth = ids("vier");
        assert_eq!((held(&first), held(&third), held(&fourth)), (0, 900, 900));
        assert!(held(&second) < 900, "the older ones made room");
    }

    /// Two indexers "a.example" and "b.example"; `has` says which of them knows the release.
    fn usenet(has: &'static [&'static str], asked: Arc<Mutex<Vec<String>>>) -> Usenet {
        let u = Usenet::with_getter(
            Db::memory(),
            Box::new(move |url: &str| {
                let host = if url.contains("a.example") { "a" } else { "b" };
                if url.contains("t=caps") {
                    return Ok(br#"<caps><categories><category id="3000" name="Audio"><subcat id="3030" name="Audiobook"/></category></categories></caps>"#.to_vec());
                }
                asked.lock().unwrap().push(host.to_string());
                let item = if has.contains(&host) {
                    format!(
                        r#"<item><title>Theodor Storm - Der Schimmelreiter ({host})</title><link>https://{host}.example/nzb/1</link><newznab:attr name="size" value="300000000"/><newznab:attr name="category" value="3030"/></item>"#
                    )
                } else {
                    String::new()
                };
                Ok(format!(
                    r#"<rss xmlns:newznab="http://www.newznab.com/DTD/2010/feeds/attributes/"><channel>{item}</channel></rss>"#
                )
                .into_bytes())
            }),
        );
        u.update_config(&json!({"indexers": [
            {"name": "A", "url": "https://a.example", "apikey": "k1", "preferred": true},
            {"name": "B", "url": "https://b.example", "apikey": "k2", "preferred": true}], "sab": {}}));
        u
    }

    #[test]
    fn the_same_release_at_two_indexers_is_one_entry() {
        let u = Usenet::with_getter(
            Db::memory(),
            Box::new(|url: &str| {
                if url.contains("t=caps") {
                    return Ok(b"<caps/>".to_vec());
                }
                // each indexer counts the size a little differently (with or without the repair files)
                let (title, size) = if url.contains("a.example") {
                    ("Theodor Storm - Der Schimmelreiter", 300_000_000)
                } else {
                    ("Theodor.Storm.-.Der.Schimmelreiter", 304_000_000)
                };
                Ok(format!(
                    r#"<rss xmlns:newznab="http://www.newznab.com/DTD/2010/feeds/attributes/"><channel>
                    <item><title>{title}</title><link>https://x.example/1</link><newznab:attr name="size" value="{size}"/>
                      <newznab:attr name="language" value="German"/></item>
                    <item><title>{title}</title><link>https://x.example/2</link><newznab:attr name="size" value="{}"/></item></channel></rss>"#,
                    size * 3
                )
                .into_bytes())
            }),
        );
        u.update_config(&json!({"on": true, "sab": {}, "indexers": [{"name": "A", "url": "https://a.example", "apikey": "k1"},
                                                                    {"name": "B", "url": "https://b.example", "apikey": "k2"}]}));
        let got = u.search("Schimmelreiter", "", &[], true, 6, true).unwrap();
        let list = got["results"].as_array().unwrap();
        assert_eq!(list.len(), 2, "{list:#?}"); // the big one is another release
        assert!(
            list.iter().all(|r| r["also"].as_array().is_some_and(|a| a.len() == 1)),
            "{list:#?}"
        );
        // a name that says nothing about its language: what the indexer files it under
        assert!(
            list.iter()
                .any(|r| r["language"] == "de" && r["indexer_language"] == "de"),
            "{list:#?}"
        );
    }

    #[test]
    fn downloads_are_off_on_a_new_installation_and_follow_the_switch() {
        let fresh = Usenet::with_getter(
            Db::memory(),
            Box::new(|_: &str| Err(UsenetError::Failed("no network".into()))),
        );
        assert!(!fresh.is_on());
        assert_eq!(fresh.public_config()["on"], false);
        // switched off, indexers and SABnzbd entered: nothing is asked, nothing sent
        fresh.update_config(
            &json!({"on": false, "indexers": [{"name": "A", "url": "https://a.example", "apikey": "k"}],
                                    "sab": {"url": "http://sab:8080", "apikey": "s", "category": "audiobooks"}}),
        );
        assert!(!fresh.has_indexers() && !fresh.has_sab() && fresh.tiers().is_empty() && fresh.sab().is_err());
        // a later save without the switch keeps it as it is
        let id = fresh.public_config()["indexers"][0]["id"].clone();
        fresh.update_config(&json!({"indexers": [{"id": id, "name": "A", "url": "https://a.example"}], "sab": {"url": "http://sab:8080"}}));
        assert!(!fresh.is_on());
        fresh.update_config(&json!({"on": true, "indexers": [{"id": id, "name": "A", "url": "https://a.example"}], "sab": {"url": "http://sab:8080"}}));
        assert!(fresh.has_indexers() && fresh.has_sab() && fresh.tiers().len() == 1);
        assert_eq!(fresh.export_config(false)["on"], true);
        // an installation from before the switch, with an indexer entered, keeps working
        let older = usenet(&["a"], Arc::new(Mutex::new(Vec::new())));
        assert!(older.is_on() && older.has_indexers());
        assert!(older.export_config(false).get("on").is_none());
    }

    /// One indexer "A" that answers every search with `body`; counts the searches.
    fn one_indexer(body: &'static str, asked: Arc<Mutex<usize>>) -> Usenet {
        let u = Usenet::with_getter(
            Db::memory(),
            Box::new(move |url: &str| {
                if url.contains("t=caps") {
                    return Ok(br#"<caps><categories><category id="3000" name="Audio"><subcat id="3030" name="Audiobook"/></category></categories></caps>"#.to_vec());
                }
                *asked.lock().unwrap() += 1;
                Ok(body.as_bytes().to_vec())
            }),
        );
        u.update_config(&json!({"indexers": [{"name": "A", "url": "https://a.example", "apikey": "k1"}], "sab": {}}));
        u
    }

    /// An indexer in feed mode is read once (newest releases), however many requests search – and the searches
    /// run on that copy.
    #[test]
    fn feed_mode_reads_the_indexer_once_for_many_searches() {
        crate::text::set_language("de");
        let calls = Arc::new(Mutex::new(Vec::<String>::new()));
        let log = calls.clone();
        let u = Usenet::with_getter(
            Db::memory(),
            Box::new(move |url: &str| {
                if url.contains("t=caps") {
                    return Ok(br#"<caps><categories><category id="3000" name="Audio"><subcat id="3030" name="Audiobook"/></category></categories></caps>"#.to_vec());
                }
                log.lock().unwrap().push(url.to_string());
                Ok(br#"<rss xmlns:newznab="http://www.newznab.com/DTD/2010/feeds/attributes/"><channel>
                  <item><title>Theodor.Storm-Der.Schimmelreiter.GERMAN.AUDIOBOOK</title><link>https://a.example/nzb/1</link><newznab:attr name="size" value="300000000"/><newznab:attr name="category" value="3030"/></item>
                  <item><title>Max.Frisch-Homo.Faber.GERMAN.AUDIOBOOK</title><link>https://a.example/nzb/2</link><newznab:attr name="size" value="200000000"/><newznab:attr name="category" value="3030"/></item>
                  </channel></rss>"#
                    .to_vec())
            }),
        );
        u.update_config(
            &json!({"indexers": [{"name": "A", "url": "https://a.example", "apikey": "k1", "feed": true}], "sab": {}}),
        );
        let hit = u
            .search_mode("Theodor Storm Schimmelreiter", "", &[], false, 5, false, false)
            .unwrap();
        assert_eq!(hit["results"].as_array().unwrap().len(), 1);
        assert!(hit["results"][0]["title"].as_str().unwrap().contains("Schimmelreiter"));
        let other = u
            .search_mode("Frisch Homo Faber", "", &[], false, 5, false, false)
            .unwrap();
        assert_eq!(other["results"].as_array().unwrap().len(), 1);
        let none = u
            .search_mode("Unbekannt Buch", "", &[], false, 5, false, false)
            .unwrap();
        assert!(none["results"].as_array().unwrap().is_empty());
        // three searches, one read of the feed – no search term in the call
        let calls = calls.lock().unwrap();
        assert_eq!(calls.len(), 1, "{calls:?}");
        assert!(
            calls[0].contains("t=search") && !calls[0].contains("q="),
            "{}",
            calls[0]
        );
    }

    /// The daily read: one read of the newest releases per indexer in feed mode, however often it is called; old
    /// requests are then searched on that copy without a call, a new request asks the indexer itself.
    #[test]
    fn the_daily_read_is_one_call_and_a_new_request_asks_the_indexer_itself() {
        crate::text::set_language("de");
        let calls = Arc::new(Mutex::new(Vec::<String>::new()));
        let log = calls.clone();
        let u = Usenet::with_getter(
            Db::memory(),
            Box::new(move |url: &str| {
                if url.contains("t=caps") {
                    return Ok(br#"<caps><categories><category id="3000" name="Audio"><subcat id="3030" name="Audiobook"/></category></categories></caps>"#.to_vec());
                }
                log.lock().unwrap().push(url.to_string());
                // the feed has a new release; asked for a title, the indexer knows an older one as well
                let item = if url.contains("q=") {
                    r#"<item><title>Max.Frisch-Stiller.GERMAN.AUDIOBOOK</title><link>https://a.example/nzb/9</link><newznab:attr name="size" value="100000000"/><newznab:attr name="category" value="3030"/></item>"#
                } else {
                    r#"<item><title>Theodor.Storm-Der.Schimmelreiter.GERMAN.AUDIOBOOK</title><link>https://a.example/nzb/1</link><newznab:attr name="size" value="300000000"/><newznab:attr name="category" value="3030"/></item>"#
                };
                Ok(format!(r#"<rss xmlns:newznab="http://www.newznab.com/DTD/2010/feeds/attributes/"><channel>{item}</channel></rss>"#).into_bytes())
            }),
        );
        u.update_config(
            &json!({"indexers": [{"name": "A", "url": "https://a.example", "apikey": "k1", "feed": true}], "sab": {}}),
        );
        // no indexer in feed mode: nothing to read
        let plain = Usenet::with_getter(Db::memory(), Box::new(|_: &str| Ok(Vec::new())));
        plain
            .update_config(&json!({"indexers": [{"name": "B", "url": "https://b.example", "apikey": "k"}], "sab": {}}));
        assert_eq!(plain.refresh_feeds(), 0.0);
        // the daily read: once, however often it is asked, and the time of the copy is known
        let first = u.refresh_feeds();
        assert!(first > 0.0);
        assert_eq!(u.refresh_feeds(), first);
        assert_eq!(calls.lock().unwrap().len(), 1, "{:?}", calls.lock().unwrap());
        // an old request: searched on the copy – no call
        let old = u
            .search_mode("Storm Schimmelreiter", "", &[], false, 5, false, false)
            .unwrap();
        assert_eq!(old["results"].as_array().unwrap().len(), 1);
        assert_eq!(calls.lock().unwrap().len(), 1);
        // a new request: the indexer is asked itself, with the title
        let new = u.search("Frisch Stiller", "", &[], false, 5, false).unwrap();
        assert_eq!(new["results"].as_array().unwrap().len(), 1);
        let calls = calls.lock().unwrap();
        assert_eq!(calls.len(), 2);
        assert!(calls[1].contains("q=Frisch"), "{}", calls[1]);
    }

    /// Two indexers in feed mode whose copies are of different ages: they are renewed together, once a day – each
    /// copy renewed on its own made every old request search twice a night.
    #[test]
    fn the_copies_of_all_feed_indexers_are_renewed_in_one_pass() {
        crate::text::set_language("de");
        let calls = Arc::new(Mutex::new(0));
        let n = calls.clone();
        let u = Usenet::with_getter(
            Db::memory(),
            Box::new(move |url: &str| {
                if url.contains("t=caps") {
                    return Ok(br#"<caps><categories><category id="3000" name="Audio"><subcat id="3030" name="Audiobook"/></category></categories></caps>"#.to_vec());
                }
                *n.lock().unwrap() += 1;
                Ok(br#"<rss xmlns:newznab="http://www.newznab.com/DTD/2010/feeds/attributes/"><channel></channel></rss>"#.to_vec())
            }),
        );
        u.update_config(&json!({"indexers": [{"name": "A", "url": "https://a.example", "apikey": "k1", "feed": true},
                                             {"name": "B", "url": "https://b.example", "apikey": "k2", "feed": true}], "sab": {}}));
        let ids: Vec<String> = u.tiers().into_iter().flatten().map(|i| i.id.clone()).collect();
        let age = |id: &str, hours: f64| {
            u.db.put(
                &format!("feed:{id}"),
                &json!({"fetched": now() - hours * 3600.0, "items": []}),
            )
            .unwrap();
        };
        age(&ids[0], 25.0);
        age(&ids[1], 23.0);
        // from before there was a common pass: the newer copy counts as the last one, an update searches nothing anew
        assert!((now() - u.refresh_feeds() - 23.0 * 3600.0).abs() < 60.0);
        assert_eq!(*calls.lock().unwrap(), 0);
        u.db.put(
            "feed:round",
            &json!({"at": now() - 25.0 * 3600.0, "next": now() - 3600.0}),
        )
        .unwrap();
        let round = u.refresh_feeds();
        assert!(now() - round < 60.0);
        assert_eq!(*calls.lock().unwrap(), 2, "both at once");
        // later B's old time of day passes: nothing is read and there is no newer copy to search
        age(&ids[1], 25.0);
        assert_eq!(u.refresh_feeds(), round);
        assert_eq!(*calls.lock().unwrap(), 2);
        // a day after the round: the next one, again for both
        u.db.put(
            "feed:round",
            &json!({"at": now() - 25.0 * 3600.0, "next": now() - 3600.0}),
        )
        .unwrap();
        assert!(u.refresh_feeds() >= round);
        assert_eq!(*calls.lock().unwrap(), 4);
    }

    /// An indexer that does not answer: tried again in an hour, not at every look, and no round for the requests.
    #[test]
    fn a_failed_daily_read_waits_an_hour() {
        crate::text::set_language("de");
        let calls = Arc::new(Mutex::new(0));
        let n = calls.clone();
        let u = Usenet::with_getter(
            Db::memory(),
            Box::new(move |_: &str| {
                *n.lock().unwrap() += 1;
                Err(UsenetError::Failed("weg".into()))
            }),
        );
        u.update_config(
            &json!({"indexers": [{"name": "A", "url": "https://a.example", "apikey": "k1", "feed": true}], "sab": {}}),
        );
        assert_eq!(u.refresh_feeds(), 0.0);
        let asked = *calls.lock().unwrap();
        assert!(asked > 0);
        assert_eq!(u.refresh_feeds(), 0.0);
        assert_eq!(*calls.lock().unwrap(), asked);
    }

    #[test]
    fn daily_limit_rests_the_indexer_until_midnight() {
        crate::text::set_language("de");
        let limit = br#"<error code="500" description="Request limit reached (26/25)"/>"#;
        assert!(
            matches!(parse_results(limit, "A"), Err(UsenetError::RateLimited(m, w)) if m.contains("26/25") && w.is_infinite())
        );
        let wrong_key = br#"<error code="100" description="Incorrect user credentials"/>"#;
        assert!(matches!(parse_results(wrong_key, "A"), Err(UsenetError::Failed(_))));
        let midnight = crate::text::next_local_midnight(now());

        // the indexer says "limit reached": asked once, then it rests until midnight – not an error
        let asked = Arc::new(Mutex::new(0));
        let u = one_indexer(
            r#"<error code="500" description="Request limit reached (26/25)"/>"#,
            asked.clone(),
        );
        let res = u.search("Schimmelreiter", "", &[], true, 6, false).unwrap();
        assert!(u.resting("A") && (u.paused("A") - midnight - 60.0).abs() < 1.0);
        assert_eq!(
            (res["errors"].clone(), res["resting"].clone()),
            (json!([]), json!(["A"]))
        );
        u.search("Schimmelreiter", "", &[], true, 6, false).unwrap();
        assert_eq!(*asked.lock().unwrap(), 1);

        // it tells with its answer that this was the last search of today (newznab:apilimits): the
        // results count, and nothing more is asked – not even the search in all categories
        let asked = Arc::new(Mutex::new(0));
        let u = one_indexer(
            r#"<rss xmlns:newznab="http://www.newznab.com/DTD/2010/feeds/attributes/"><channel><newznab:apilimits apicurrent="25" apimax="25" grabcurrent="1" grabmax="20"/></channel></rss>"#,
            asked.clone(),
        );
        let res = u.search("Schimmelreiter", "", &[], true, 6, false).unwrap();
        assert_eq!(*asked.lock().unwrap(), 1);
        assert_eq!(res["resting"], json!(["A"]));

        // with limit left: the search in all categories only for the first of several queries
        let asked = Arc::new(Mutex::new(0));
        let u = one_indexer(
            r#"<rss xmlns:newznab="http://www.newznab.com/DTD/2010/feeds/attributes/"><channel><newznab:apilimits apicurrent="3" apimax="25"/></channel></rss>"#,
            asked.clone(),
        );
        let res = u
            .search(
                "Der Schimmelreiter",
                "",
                &["Storm Schimmelreiter".to_string()],
                false,
                6,
                false,
            )
            .unwrap();
        assert_eq!(
            (res["queries"].as_array().unwrap().len(), *asked.lock().unwrap()),
            (2, 3)
        );
        assert!(!u.resting("A"));
    }

    #[test]
    fn preferred_indexer_first_the_others_only_when_needed() {
        crate::text::set_language("de");
        let asked = Arc::new(Mutex::new(Vec::new()));
        let u = usenet(&["a", "b"], asked.clone());
        // only one indexer can be the preferred one
        let cfg = u.public_config();
        assert_eq!(
            (
                cfg["indexers"][0]["preferred"].clone(),
                cfg["indexers"][1]["preferred"].clone()
            ),
            (json!(true), json!(false))
        );
        // A has it: B is never asked
        let res = u.search("Schimmelreiter", "", &[], false, 1, false).unwrap();
        assert_eq!(
            (res["asked"].clone(), res["skipped"].clone()),
            (json!(["A"]), json!(["B"]))
        );
        assert_eq!(res["results"].as_array().unwrap().len(), 1);
        assert!(!asked.lock().unwrap().contains(&"b".to_string()));
        // "also ask the others"
        let res = u.search("Schimmelreiter", "", &[], false, 1, true).unwrap();
        assert_eq!(
            (res["asked"].clone(), res["skipped"].clone()),
            (json!(["A", "B"]), json!([]))
        );
        assert_eq!(res["results"].as_array().unwrap().len(), 2);

        // A has nothing: B is asked as the fallback
        let asked = Arc::new(Mutex::new(Vec::new()));
        let u = usenet(&["b"], asked.clone());
        let res = u.search("Schimmelreiter", "", &[], false, 1, false).unwrap();
        assert_eq!(
            (res["asked"].clone(), res["skipped"].clone()),
            (json!(["A", "B"]), json!([]))
        );
        assert_eq!(res["results"][0]["indexer"], json!("B"));
        // round by round: A's result does not fit -> B is asked too; it fits -> done
        let u = usenet(&["a", "b"], Arc::new(Mutex::new(Vec::new())));
        let stages = vec![vec!["Schimmelreiter".to_string()]];
        let only_b = |found: &[Value]| found.iter().any(|r| r["indexer"] == "B");
        let res = u.search_stages(&stages, &only_b, "", 4, false).unwrap();
        assert_eq!(
            (res["asked"].clone(), res["results"].as_array().unwrap().len()),
            (json!(["A", "B"]), 2)
        );
        let any = |found: &[Value]| !found.is_empty();
        let res = u.search_stages(&stages, &any, "", 4, false).unwrap();
        assert_eq!(
            (res["asked"].clone(), res["skipped"].clone()),
            (json!(["A"]), json!(["B"]))
        );
        // without one marked "Zuerst": the list from top to bottom – B is not needed when A has something
        u.update_config(&json!({"indexers": [
            {"name": "A", "url": "https://a.example", "apikey": "k1"},
            {"name": "B", "url": "https://b.example", "apikey": "k2"}], "sab": {}}));
        let res = u.search("Schimmelreiter", "", &[], false, 1, false).unwrap();
        assert_eq!(
            (res["asked"].clone(), res["skipped"].clone()),
            (json!(["A"]), json!(["B"]))
        );
        // three in a row: the third is only asked when the first two had nothing
        let asked = Arc::new(Mutex::new(Vec::new()));
        let u = usenet(&["c"], asked.clone());
        u.update_config(&json!({"indexers": [
            {"name": "X", "url": "https://x.example", "apikey": "k0"},
            {"name": "B", "url": "https://b.example", "apikey": "k2"},
            {"name": "C", "url": "https://c.example", "apikey": "k3"}], "sab": {}}));
        let res = u.search("Schimmelreiter", "", &[], false, 1, false).unwrap();
        assert_eq!(res["asked"].clone(), json!(["X", "B", "C"]));
    }
}
