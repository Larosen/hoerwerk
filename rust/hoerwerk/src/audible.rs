//! Audible metadata (search, details, chapters) and the other shops as fallbacks.
//! Search and details come from the Audible catalog API of the chosen marketplace; chapters from Audnexus.

use std::collections::{BTreeSet, HashMap};
use std::net::{IpAddr, ToSocketAddrs};
use std::sync::Mutex;
use std::time::Duration;

use serde_json::{Value, json};
use unicode_normalization::UnicodeNormalization;
use unicode_normalization::char::canonical_combining_class;

use crate::difflib;
use crate::http;
use crate::rx;
use crate::rx::{is_match, search, sub};
use crate::text::{self, now, t};

pub const REGIONS: [(&str, &str); 10] = [
    ("de", "de"),
    ("us", "com"),
    ("uk", "co.uk"),
    ("au", "com.au"),
    ("ca", "ca"),
    ("fr", "fr"),
    ("it", "it"),
    ("es", "es"),
    ("in", "in"),
    ("jp", "co.jp"),
];
const RESPONSE_GROUPS: &str =
    "contributors,product_attrs,product_desc,product_extended_attrs,series,media,category_ladders,rating";
const AUDNEXUS: &str = "https://api.audnex.us";
pub const SERIES_MAX: usize = 60;
const USER_AGENT: &str = "Hoerwerk/7 (+https://github.com/Larosen/hoerwerk)";
const MAX_RESPONSE: u64 = 8 * 1024 * 1024;
const MAX_IMAGE: u64 = 15 * 1024 * 1024;
pub const AUTO_SOURCES: [&str; 2] = ["audible", "audnexus"];
/// Below this (or without a clear lead) Audible's best hit is not convincing and the other sources are asked too.
const WEAK_MATCH: f64 = 0.8;

#[derive(Debug, Clone)]
pub struct AudibleError(pub String);

impl std::fmt::Display for AudibleError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

type Result<T> = std::result::Result<T, AudibleError>;

fn err<T>(m: String) -> Result<T> {
    Err(AudibleError(m))
}

fn domain(region: &str) -> &'static str {
    REGIONS.iter().find(|r| r.0 == region).map_or("com", |r| r.1)
}

pub fn api_host(region: &str) -> String {
    format!("https://api.audible.{}", domain(region))
}

pub fn store_url(asin: &str, region: &str) -> String {
    format!("https://www.audible.{}/pd/{asin}", domain(region))
}

fn s<'a>(v: &'a Value, k: &str) -> &'a str {
    v[k].as_str().unwrap_or("")
}

fn strs(v: &Value) -> Vec<String> {
    v.as_array()
        .map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect())
        .unwrap_or_default()
}

/// urlencode like Python (space -> +)
pub fn form(params: &[(&str, String)]) -> String {
    const SET: &percent_encoding::AsciiSet = &percent_encoding::NON_ALPHANUMERIC
        .remove(b'-')
        .remove(b'_')
        .remove(b'.')
        .remove(b'~')
        .remove(b' ');
    params
        .iter()
        .map(|(k, v)| {
            format!(
                "{k}={}",
                percent_encoding::utf8_percent_encode(v, SET)
                    .to_string()
                    .replace(' ', "+")
            )
        })
        .collect::<Vec<_>>()
        .join("&")
}

// -- HTTP -------------------------------------------------------------------------------------------

pub(crate) fn global(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let o = v4.octets();
            !(v4.is_private()
                || v4.is_loopback()
                || v4.is_link_local()
                || v4.is_broadcast()
                || v4.is_documentation()
                || v4.is_unspecified()
                || v4.is_multicast()
                || o[0] == 0
                || (o[0] == 100 && (64..128).contains(&o[1]))
                || (o[0] == 198 && (18..20).contains(&o[1]))
                || (o[0] == 192 && o[1] == 0 && o[2] == 0)
                || o[0] >= 240)
        }
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return global(IpAddr::V4(v4));
            }
            let seg = v6.segments();
            (seg[0] & 0xe000) == 0x2000
                && !(seg[0] == 0x2001 && seg[1] == 0x0db8)
                && !(seg[0] == 0x2001 && seg[1] < 0x0200)
        }
    }
}

fn host_port(url: &str) -> Option<(String, u16)> {
    let (scheme, rest) = url.split_once("://")?;
    let netloc = rest.split(['/', '?', '#']).next()?;
    if netloc.contains('@') {
        return None;
    }
    let default = if scheme.eq_ignore_ascii_case("https") { 443 } else { 80 };
    match netloc.strip_prefix('[') {
        Some(v6) => {
            let (h, p) = v6.split_once(']')?;
            Some((
                h.to_string(),
                p.strip_prefix(':').and_then(|x| x.parse().ok()).unwrap_or(default),
            ))
        }
        None => match netloc.rsplit_once(':') {
            Some((h, p)) => Some((h.to_string(), p.parse().ok()?)),
            None => Some((netloc.to_string(), default)),
        },
    }
}

fn http_scheme(url: &str) -> bool {
    let l = url.to_lowercase();
    l.starts_with("http://") || l.starts_with("https://")
}

/// http(s) URL whose host resolves only to public addresses (no LAN, localhost, metadata IPs).
pub fn is_public_url(url: &str) -> bool {
    if !http_scheme(url) {
        return false;
    }
    let Some((host, port)) = host_port(url).filter(|(h, _)| !h.is_empty()) else {
        return false;
    };
    match (host.as_str(), port).to_socket_addrs() {
        Ok(addrs) => {
            let all: Vec<IpAddr> = addrs.map(|a| a.ip()).collect();
            !all.is_empty() && all.into_iter().all(global)
        }
        Err(_) => false,
    }
}

fn hostname(url: &str) -> String {
    host_port(url).map(|x| x.0).unwrap_or_else(|| url.to_string())
}

/// GET with retries (Retry-After on 429), gives up at once on 400/403/404; `allow` checks the URL and every
/// redirect target; answers capped at `max_bytes`.
pub fn http_get(
    url: &str,
    timeout: u64,
    retries: u32,
    accept_json: bool,
    max_bytes: u64,
    allow: Option<&dyn Fn(&str) -> bool>,
) -> Result<Vec<u8>> {
    if !http_scheme(url) {
        return err(t("Nur http(s)-Adressen erlaubt", &[]));
    }
    let ok = |u: &str| allow.map_or(http_scheme(u), |f| f(u));
    if allow.is_some() && !ok(url) {
        return err(t("Adresse nicht erlaubt: {host}", &[("host", &hostname(url))]));
    }
    let mut delay = 1.5f64;
    let mut last = String::new();
    for attempt in 0..retries {
        let mut target = url.to_string();
        let mut answer = None;
        for _ in 0..6 {
            // the catalogs are asked politely: a distance between requests, a daily share for the background
            if let Err(m) = crate::polite::wait(&target) {
                return err(m);
            }
            let mut call = http::get(&target)
                .header("User-Agent", USER_AGENT)
                .header("Accept", if accept_json { "application/json" } else { "*/*" })
                .timeout(timeout)
                .no_redirect()
                .limit(max_bytes + 1);
            if allow.is_some() {
                call = call.public_only();
            }
            let r = call.send();
            match r {
                Ok(resp) if (300..400).contains(&resp.status) && resp.location.is_some() => {
                    let loc = resp.location.clone().unwrap_or_default();
                    let next = if http_scheme(&loc) {
                        loc
                    } else {
                        join_url(&target, &loc)
                    };
                    if !ok(&next) {
                        return err(t("Weiterleitung zu {host} abgelehnt", &[("host", &hostname(&next))]));
                    }
                    target = next;
                }
                other => {
                    answer = Some(other);
                    break;
                }
            }
        }
        match answer {
            Some(Ok(resp)) if resp.ok() => {
                if resp.body.len() as u64 > max_bytes {
                    return err(t(
                        "Antwort zu groß (> {mb} MB)",
                        &[("mb", &(max_bytes >> 20).to_string())],
                    ));
                }
                return Ok(resp.body);
            }
            Some(Ok(resp)) => {
                if matches!(resp.status, 400 | 403 | 404) {
                    return err(t(
                        "HTTP {code} für {url}",
                        &[
                            ("code", &resp.status.to_string()),
                            ("url", url.split('?').next().unwrap_or(url)),
                        ],
                    ));
                }
                if let Some(ra) = resp
                    .retry_after
                    .as_deref()
                    .filter(|r| !r.is_empty() && r.chars().all(|c| c.is_ascii_digit()))
                {
                    delay = (ra.parse::<f64>().unwrap_or(0.0) + 1.0).min(30.0);
                }
                last = format!("HTTP Error {}", resp.status);
            }
            Some(Err(e)) => {
                // a refused connection or an unknown name will not be different a second later (a dead proxy, no
                // internet): ending it at once keeps a lookup across many sources from taking half a minute
                let hopeless = e == t("Verbindung abgelehnt", &[]) || e == t("Adresse nicht gefunden (DNS)", &[]);
                last = e;
                if hopeless {
                    break;
                }
            }
            None => last = "too many redirects".into(),
        }
        if attempt + 1 < retries {
            std::thread::sleep(Duration::from_secs_f64(delay));
            delay *= 2.0;
        }
    }
    // the host that did not answer – this serves every catalog and feed, not only Audible
    err(format!("{}: {last}", hostname(url)))
}

fn join_url(base: &str, loc: &str) -> String {
    let (scheme, rest) = base.split_once("://").unwrap_or(("https", base));
    let host = rest.split('/').next().unwrap_or("");
    if loc.starts_with("//") {
        format!("{scheme}:{loc}")
    } else if loc.starts_with('/') {
        format!("{scheme}://{host}{loc}")
    } else {
        let dir = base.rsplit_once('/').map_or(base, |x| x.0);
        format!("{dir}/{loc}")
    }
}

/// Cover download: public hosts only, size-capped, and it must really be a JPEG or PNG.
pub fn fetch_image(url: &str) -> Result<Option<Vec<u8>>> {
    if url.is_empty() || !is_public_url(url) {
        return Ok(None);
    }
    let data = http_get(url, 30, 2, false, MAX_IMAGE, Some(&is_public_url))?;
    Ok((data.starts_with(b"\xff\xd8\xff") || data.starts_with(b"\x89PNG\r\n\x1a\n")).then_some(data))
}

pub fn get_json(url: &str) -> Result<Value> {
    let data = http_get(url, 20, 3, true, MAX_RESPONSE, None)?;
    serde_json::from_slice(&data).map_err(|_| {
        AudibleError(t(
            "Ungültige Antwort von {url}",
            &[("url", url.split('?').next().unwrap_or(url))],
        ))
    })
}

// -- normalisation ------------------------------------------------------------------------------------

/// html.unescape.
pub fn unescape(text: &str) -> String {
    crate::htmlent::unescape(text)
}

/// Shop HTML (descriptions) -> plain text with paragraphs.
pub fn html_to_text(html: &str) -> String {
    if html.is_empty() {
        return String::new();
    }
    let mut parts = String::new();
    let mut rest = html;
    while let Some(i) = rest.find('<') {
        parts.push_str(&unescape(&rest[..i]));
        let after = &rest[i + 1..];
        let Some(end) = after.find('>') else {
            parts.push_str(&unescape(&rest[i..]));
            rest = "";
            break;
        };
        let tag = &after[..end];
        let closing = tag.starts_with('/');
        let name: String = tag
            .trim_start_matches('/')
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric())
            .collect::<String>()
            .to_lowercase();
        match (name.as_str(), closing) {
            ("p" | "div", _) => parts.push_str("\n\n"),
            ("br" | "li", false) => parts.push('\n'),
            _ => {}
        }
        rest = &after[end + 1..];
    }
    parts.push_str(&unescape(rest));
    let text = unescape(&parts);
    let mut out: Vec<String> = Vec::new();
    for ln in text.split(['\n', '\r']) {
        let ln = sub(rx!(r"[ \t]+"), ln, " ").trim().to_string();
        if !ln.is_empty() || out.last().is_some_and(|l| !l.is_empty()) {
            out.push(ln);
        }
    }
    out.join("\n").trim().to_string()
}

fn split_role(name: &str) -> (String, String) {
    for sep in [" — ", " - ", " – "] {
        if let Some((n, role)) = name.split_once(sep) {
            return (n.trim().to_string(), role.trim().to_string());
        }
    }
    (name.trim().to_string(), String::new())
}

/// What somebody did for a book without being its author.
fn role_word() -> &'static rx::Regex {
    rx!(
        r"(?i)(translator|übersetz|editor|herausgeb|regisseur|regie\b|director|producer|produzent|hrsg|illustrat|foreword|vorwort|introduction|einleitung|adapt|bearbeit|contributor|afterword|nachwort)"
    )
}

/// Author names as shops and Audiobookshelf write them ("Ursel Allenstein - Übersetzer"): the real authors, and the
/// translators. Editors, illustrators, foreword writers … are neither – a book is never filed under them.
pub fn split_authors(names: &[String]) -> (Vec<String>, Vec<String>) {
    let (mut authors, mut translators) = (Vec::<String>::new(), Vec::<String>::new());
    for raw in names {
        let (mut name, mut role) = split_role(raw);
        if role.is_empty()
            && let Some(m) = rx::search(rx!(r"^(.*?)\s*\(([^()]+)\)\s*$"), raw)
        {
            // "Ursel Allenstein (Übersetzer)"
            (name, role) = (m[1].trim().to_string(), m[2].trim().to_string());
        }
        // "Karl - Heinz Ott": a double first name written with spaces, not somebody called Karl with a role
        let job = rx!(r"(?i)^(?:autor(?:in)?|author|sprecher(?:in)?|erzähler(?:in)?|narrator|reader|writer)\b");
        if !name.contains(' ') && role.contains(' ') && !is_match(role_word(), &role) && !is_match(job, &role) {
            (name, role) = (raw.trim().to_string(), String::new());
        }
        if name.is_empty() {
            continue;
        }
        if !role.is_empty() && is_match(role_word(), &role) {
            if is_match(rx!(r"(?i)translator|übersetz"), &role) && !translators.contains(&name) {
                translators.push(name);
            }
            continue;
        }
        if !authors.contains(&name) {
            authors.push(name);
        }
    }
    (authors, translators)
}

/// A name as tags and folders carry it without the separator that was never resolved ("Camilla Läckberg\").
pub fn unseparated(list: &str) -> String {
    let out = sub(rx!(r"\s*\\+\s*[;,]?\s*"), list, ", ");
    out.trim().trim_matches(',').trim().to_string()
}

/// A name list without the translators, editors, illustrators … in it, as folders and tags of other tools write them
/// ("Benedict Jacka, Michelle Gyo - Übersetzer"). Untouched (character for character) when nobody has such a role –
/// "Karl - Heinz Ott" has none. "" when nobody else is in it.
pub fn strip_roles(list: &str) -> String {
    let role = rx!(
        r"(?i)^(?:translat(?:or|ion)|übersetz(?:er|erin|ung)|editor|herausgeber(?:in)?|hrsg\.?|regisseur(?:in)?|regie|director|producer|produzent(?:in)?|illustrat(?:or|orin|ion|ionen|ed)|illustrationen|foreword|vorwort|introduction|einleitung|adapter|adaptation|bearbeit(?:ung|er|erin)|contributor|afterword|nachwort)(?:\s*\(.*\))?$"
    );
    let mut kept: Vec<String> = Vec::new();
    let mut changed = false;
    for piece in rx::split(rx!(r"\s*[;,&]\s*|\s+und\s+|\s+and\s+"), list) {
        let (mut name, mut job) = split_role(&piece);
        if job.is_empty()
            && let Some(m) = rx::search(rx!(r"^(.*?)\s*\(([^()]+)\)\s*$"), &piece)
        {
            (name, job) = (m[1].trim().to_string(), m[2].trim().to_string());
        }
        if !job.is_empty() && is_match(role, &job) {
            changed = true;
        } else if !job.is_empty() && is_match(rx!(r"(?i)^(?:autor(?:in)?|author)$"), &job) {
            changed = true;
            kept.push(name);
        } else {
            kept.push(piece.to_string());
        }
    }
    if changed { kept.join(", ") } else { list.to_string() }
}

/// A list of names (one per element) without the translators & co.; when nobody else is left, the names without what
/// is said about them ("Erika Muster - editor" is Erika Muster, not somebody of that whole name).
pub fn without_roles(names: &[String]) -> Vec<String> {
    let kept: Vec<String> = names.iter().map(|n| strip_roles(n)).filter(|n| !n.is_empty()).collect();
    if !kept.is_empty() {
        return kept;
    }
    let bare = |n: &String| {
        let name = split_role(n).0;
        name.split_once(" (").map_or(name.clone(), |(n, _)| n.to_string())
    };
    names.iter().map(bare).collect()
}

pub fn series_position(seq: &Value) -> Value {
    let text = match seq {
        Value::Null => return Value::Null,
        Value::String(x) if x.is_empty() => return Value::Null,
        Value::String(x) => x.clone(),
        other => other.to_string(),
    };
    search(rx!(r"\d+(?:[.,]\d+)?(?:\s*-\s*\d+(?:[.,]\d+)?)?"), &text)
        .map(|m| json!(m[0].replace(',', ".").replace(' ', "")))
        .unwrap_or(Value::Null)
}

/// Python's str.capitalize()
pub fn capitalize(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + &c.as_str().to_lowercase(),
        None => String::new(),
    }
}

fn opt_str(v: &str) -> Value {
    if v.is_empty() { Value::Null } else { json!(v) }
}

/// Audible catalog product -> flat book used everywhere else.
/// The genre a category ladder stands for. Audible files the same thriller under "Literatur & Belletristik →
/// Action & Abenteuer → Krimis & Thriller" or directly under "Krimis & Thriller": a ladder that passes through
/// "Krimis & Thriller" counts as that genre, so one author is not a thriller writer in one book and a novelist in
/// the next.
fn ladder_genre(steps: &[String]) -> &str {
    match steps.first().map(String::as_str) {
        Some("Literatur & Belletristik") if steps.iter().any(|s| s == "Krimis & Thriller") => "Krimis & Thriller",
        Some(first) => first,
        None => "",
    }
}

/// One name per genre: the same shop category is spelled differently by shops, Audiobookshelf and old tags.
pub fn canonical_genre(name: &str) -> &str {
    match name.trim() {
        "Comedy" | "Humor" | "Comedy and Humor" => "Comedy & Humor",
        "Children's Audiobooks" | "Children's Audio Books" => "Kinder-Hörbücher",
        other => other,
    }
}

/// A title or series name without shop clutter: "(ungekürzt)", "[German Edition] 1", "(Ein Harry-Hole-Krimi 14)".
pub fn tidy_title(title: &str) -> String {
    let mut t = title.trim().to_string();
    for _ in 0..3 {
        let before = t.clone();
        t = sub(
            rx!(r"(?i)\s*[\(\[]\s*(?:un)?gekürzte?(?:\s+(?:lesung|fassung|hörbuchfassung))?\s*[\)\]]\s*$"),
            &t,
            "",
        );
        t = sub(rx!(r"(?i)\s*\[[^\]]*\b(?:edition|ausgabe)\b[^\]]*\]\s*\d*\s*$"), &t, "");
        // "Yoko (German Edition)": a language or Kindle edition in round brackets – "(Full-Cast Edition)" stays
        t = sub(
            rx!(
                r"(?i)\s*\(\s*(?:german|english|french|spanish|italian|dutch|deutsche|englische|kindle)\s+(?:edition|ausgabe)\s*\)\s*\d*\s*$"
            ),
            &t,
            "",
        );
        t = sub(rx!(r"\s*\(Ein [^()]*(?:Krimi|Thriller|Roman|Fall)[^()]*\)\s*$"), &t, "");
        t = sub(rx!(r"(?i)\s*[\(\[]\s*a-?book\s*[\)\]]\s*$"), &t, "");
        // "Das Café am Rande der Welt [The Cafe on the Edge of the World]": the original title behind the translated one
        t = sub(
            rx!(
                r"(?i)(?<=\S)\s*\[(?=[^\]]*\b(?:the|of|and|a|an|to|in|my|me|you|your|for|with|is|on|at|from|her|his)\b)[^\]\s]+\s[^\]]+\]\s*$"
            ),
            &t,
            "",
        );
        // "Deep Sleep: Staffel 2 (Original Podcast)": the shop's own title has no such note
        t = sub(
            rx!(r"(?i)\s*[\(\[]\s*(?:audible\s+)?original(?:\s+podcast)?\s*[\)\]]\s*$"),
            &t,
            "",
        );
        if t == before {
            break;
        }
    }
    if t.is_empty() { title.trim().to_string() } else { t }
}

pub fn normalize_product(p: &Value, region: &str) -> Value {
    let names: Vec<String> = p["authors"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|a| s(a, "name").to_string())
        .collect();
    let (authors, translators) = split_authors(&names);
    let mut narrators: Vec<String> = Vec::new();
    for n in p["narrators"].as_array().into_iter().flatten() {
        let name = split_role(s(n, "name")).0;
        if !name.is_empty() && !narrators.contains(&name) {
            narrators.push(name);
        }
    }
    let series_list = p["series"].as_array().cloned().unwrap_or_default();
    let series = series_list.first().cloned().unwrap_or(Value::Null);
    let (mut genres, mut tags) = (Vec::<String>::new(), Vec::<String>::new());
    for ladder in p["category_ladders"].as_array().into_iter().flatten() {
        let steps: Vec<String> = ladder["ladder"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|x| x["name"].as_str().filter(|n| !n.is_empty()).map(str::to_string))
            .collect();
        let first = canonical_genre(ladder_genre(&steps)).to_string();
        if !first.is_empty() && !genres.contains(&first) {
            genres.push(first);
        }
        for x in steps.iter().skip(1) {
            if !tags.contains(x) {
                tags.push(x.clone());
            }
        }
    }
    let images = p["product_images"].as_object().cloned().unwrap_or_default();
    let cover = images
        .get("1024")
        .or_else(|| images.get("500"))
        .or_else(|| images.values().next())
        .and_then(Value::as_str)
        .map(|c| {
            // Amazon image URLs: dropping the size suffix gives the original resolution
            sub(rx!(r"\._[A-Z0-9_,]+_(?=\.(jpg|png))"), c, "")
        });
    let summary = [s(p, "publisher_summary"), s(p, "merchandising_summary")]
        .into_iter()
        .find(|x| !x.is_empty())
        .unwrap_or("")
        .to_string();
    let rating = &p["rating"]["overall_distribution"];
    let num = |v: &Value| {
        v.as_f64()
            .or_else(|| v.as_str().and_then(|x| x.parse().ok()))
            .unwrap_or(0.0)
    };
    let release: String = [s(p, "release_date"), s(p, "issue_date")]
        .into_iter()
        .find(|x| !x.is_empty())
        .unwrap_or("")
        .chars()
        .take(10)
        .collect();
    let asin = s(p, "asin");
    let mut out = json!({
        "id": p["asin"], "asin": p["asin"], "title": tidy_title(s(p, "title")),
        "subtitle": opt_str(s(p, "subtitle").trim()), "authors": authors, "translators": translators, "narrators": narrators,
        "series": series["title"].as_str().map_or(Value::Null, |x| json!(tidy_title(x))), "series_asin": series["asin"], "series_position": series_position(&series["sequence"]),
        "all_series": series_list.iter().map(|x| json!({"name": x["title"], "position": series_position(&x["sequence"])})).collect::<Vec<_>>(),
        "publisher": p["publisher_name"], "release_date": opt_str(&release), "language": capitalize(s(p, "language")),
        "runtime_min": num(&p["runtime_length_min"]) as i64, "format_type": p["format_type"], "genres": genres, "tags": tags,
        "description": html_to_text(&summary), "summary_html": summary, "cover_url": cover, "region": region,
        "url": store_url(asin, region), "is_adult": p["is_adult_product"].as_bool().unwrap_or(false),
        "rating": num(&rating["display_average_rating"]), "ratings": num(&rating["num_ratings"]) as i64, "source": "audible",
    });
    if s(p, "content_delivery_type") == "PodcastParent" {
        // a season of a podcast: a candidate for files, nothing to request or to buy as one audiobook
        out["podcast_season"] = json!(true);
    }
    out
}

/// Pages of 50 asked per person: enough for prolific authors and busy narrators, few enough for the daily check.
const PERSON_PAGES: usize = 4;

/// Keep what really names the person (`want` folded), in the language, one book per title: the unabridged
/// edition in the wanted language beats the others. Newest first.
fn person_works(books: Vec<Value>, field: &str, want: &str, language: &str, limit: usize) -> Vec<Value> {
    let list = if field == "narrator" { "narrators" } else { "authors" };
    let mut best: Vec<(String, (bool, bool), Value)> = Vec::new();
    for b in books {
        if !b[list]
            .as_array()
            .into_iter()
            .flatten()
            .any(|n| fold(n.as_str().unwrap_or("")) == want)
        {
            continue;
        }
        let lang = s(&b, "language").to_lowercase();
        if !language.is_empty() && !lang.is_empty() && lang != language {
            continue;
        }
        let key = fold(s(&b, "title"));
        let rank = (b["format_type"] == "abridged", !language.is_empty() && lang != language);
        match best.iter_mut().find(|x| x.0 == key) {
            Some(x) if rank < x.1 => *x = (key, rank, b),
            Some(_) => {}
            None => best.push((key, rank, b)),
        }
    }
    let mut out: Vec<Value> = best.into_iter().map(|x| x.2).collect();
    out.sort_by(|a, b| s(b, "release_date").cmp(s(a, "release_date")));
    out.truncate(limit);
    out
}

// -- client -----------------------------------------------------------------------------------------------

pub type JsonGetter = dyn Fn(&str) -> Result<Value> + Send + Sync;

/// Rating and runtime of a title (see `Client::basics`).
pub struct Basics {
    pub rating: f64,
    pub ratings: i64,
    pub runtime_min: i64,
}

pub struct Client {
    get: Box<JsonGetter>,
    cache: Mutex<HashMap<String, (f64, Value)>>,
}

impl Default for Client {
    fn default() -> Self {
        Self::new(Box::new(get_json))
    }
}

impl Client {
    pub fn new(get: Box<JsonGetter>) -> Self {
        Client {
            get,
            cache: Mutex::new(HashMap::new()),
        }
    }

    fn cached(&self, url: &str) -> Result<Value> {
        if let Some((at, v)) = self.cache.lock().unwrap_or_else(|p| p.into_inner()).get(url)
            && now() - at < 3600.0
        {
            return Ok(v.clone());
        }
        let data = (self.get)(url)?;
        let mut c = self.cache.lock().unwrap_or_else(|p| p.into_inner());
        if c.len() > 500 {
            c.clear();
        }
        c.insert(url.to_string(), (now(), data.clone()));
        Ok(data)
    }

    /// Released audiobooks only (pre-orders too with `upcoming`) – no podcasts or magazines.
    pub fn products(products: &Value, region: &str, upcoming: bool) -> Vec<Value> {
        Self::products_of(products, region, upcoming, false)
    }

    /// The same; with `seasons` the season of a podcast ("Wahre Verbrechen …: Staffel 4", an Audible Original that
    /// people keep as an audiobook) counts too – it has no runtime of its own, but cover, narrator and title.
    fn products_of(products: &Value, region: &str, upcoming: bool, seasons: bool) -> Vec<Value> {
        let tm = text::local(now());
        let today = format!("{:04}-{:02}-{:02}", tm.tm_year + 1900, tm.tm_mon + 1, tm.tm_mday);
        products
            .as_array()
            .into_iter()
            .flatten()
            .filter(|p| !s(p, "asin").is_empty() && !s(p, "title").is_empty())
            .filter(|p| {
                upcoming || {
                    let r = s(p, "release_date");
                    (if r.is_empty() { "0" } else { r }) <= today.as_str()
                }
            })
            .filter(|p| match s(p, "content_delivery_type") {
                "PodcastParent" => seasons,
                "Periodical" => false,
                _ => true,
            })
            .map(|p| normalize_product(p, region))
            .collect()
    }

    pub fn search(
        &self,
        region: &str,
        keywords: &str,
        title: &str,
        author: &str,
        limit: usize,
        upcoming: bool,
    ) -> Result<Vec<Value>> {
        self.search_with(region, keywords, title, author, limit, upcoming, false)
    }

    /// The search behind recognising files: podcast seasons are candidates too.
    pub fn search_for_files(
        &self,
        region: &str,
        keywords: &str,
        title: &str,
        author: &str,
        limit: usize,
    ) -> Result<Vec<Value>> {
        self.search_with(region, keywords, title, author, limit, false, true)
    }

    #[allow(clippy::too_many_arguments)]
    fn search_with(
        &self,
        region: &str,
        keywords: &str,
        title: &str,
        author: &str,
        limit: usize,
        upcoming: bool,
        seasons: bool,
    ) -> Result<Vec<Value>> {
        let mut params = vec![
            ("response_groups", RESPONSE_GROUPS.to_string()),
            ("image_sizes", "500,1024".into()),
            ("num_results", limit.to_string()),
            ("products_sort_by", "Relevance".into()),
        ];
        for (k, v) in [("keywords", keywords), ("title", title), ("author", author)] {
            if !v.is_empty() {
                params.push((k, v.to_string()));
            }
        }
        let data = self.cached(&format!("{}/1.0/catalog/products?{}", api_host(region), form(&params)))?;
        Ok(Self::products_of(&data["products"], region, upcoming, seasons))
    }

    /// The released audiobooks of one author or narrator, newest first – one entry per work (unabridged and the
    /// wanted language preferred). Audible's search is fuzzy, so only books that really name the person count.
    pub fn by_person(&self, region: &str, kind: &str, name: &str, language: &str, limit: usize) -> Result<Vec<Value>> {
        let field = if kind == "narrator" { "narrator" } else { "author" };
        let want = fold(name);
        if want.is_empty() {
            return Ok(Vec::new());
        }
        let mut found: Vec<Value> = Vec::new();
        // Audible gives at most ~200 hits per search, and its own filter for the person stops early (for Sebastian
        // Fitzek at 2023: 41 of 66 German titles). So the person's filter and a keyword search – newest first and by
        // title, which reaches other books when the newest ones fill the page limit – are all read. Books that do not
        // name the person are dropped below.
        for (filter, sort) in [
            (field, "-ReleaseDate"),
            ("keywords", "-ReleaseDate"),
            ("keywords", "Title"),
        ] {
            for page in 1..=PERSON_PAGES {
                let params = [
                    ("response_groups", RESPONSE_GROUPS.to_string()),
                    ("image_sizes", "500,1024".into()),
                    ("num_results", "50".into()),
                    ("page", page.to_string()),
                    ("products_sort_by", sort.into()),
                    (filter, name.to_string()),
                ];
                let data = self.cached(&format!("{}/1.0/catalog/products?{}", api_host(region), form(&params)))?;
                let raw = data["products"].as_array().map_or(0, Vec::len);
                found.extend(Self::products(&data["products"], region, false));
                if raw < 50 {
                    break;
                }
            }
        }
        Ok(person_works(found, field, &want, language, limit))
    }

    /// The store's genres with their subcategories: [{id, name, children: [{id, name}]}].
    pub fn genres(&self, region: &str) -> Result<Vec<Value>> {
        let data = self.cached(&format!("{}/1.0/catalog/categories?root=Genres", api_host(region)))?;
        let id = |v: &Value| match &v["id"] {
            Value::Null => None,
            Value::String(x) if x.is_empty() => None,
            Value::String(x) => Some(x.clone()),
            Value::Number(n) if n.as_f64() == Some(0.0) => None,
            other => Some(other.to_string()),
        };
        Ok(data["categories"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|c| {
                let kids: Vec<Value> = c["children"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|x| id(x).map(|i| json!({"id": i, "name": s(x, "name")})))
                    .collect();
                id(c).map(|i| json!({"id": i, "name": s(c, "name"), "children": kids}))
            })
            .collect())
    }

    /// Books of one genre, sorted by Audible (BestSellers, -ReleaseDate, AvgRating).
    pub fn genre_products(
        &self,
        region: &str,
        genre_id: &str,
        sort: &str,
        limit: usize,
        page: usize,
    ) -> Result<Vec<Value>> {
        let mut params = vec![
            ("response_groups", RESPONSE_GROUPS.to_string()),
            ("image_sizes", "500".into()),
            ("num_results", limit.to_string()),
            ("products_sort_by", sort.to_string()),
        ];
        // no category = the whole catalogue (Audible answers an empty category_id with nothing at all)
        if !genre_id.is_empty() {
            params.push(("category_id", genre_id.to_string()));
        }
        if page > 1 {
            params.push(("page", page.to_string()));
        }
        let data = self.cached(&format!("{}/1.0/catalog/products?{}", api_host(region), form(&params)))?;
        Ok(Self::products(&data["products"], region, false))
    }

    /// Books that Audible's listeners connect with this one.
    pub fn similar(&self, asin: &str, region: &str, limit: usize) -> Result<Vec<Value>> {
        let params = [
            ("response_groups", RESPONSE_GROUPS.to_string()),
            ("image_sizes", "500".into()),
            ("num_results", limit.to_string()),
            ("similarity_type", "RawSimilarities".into()),
        ];
        let data = self.cached(&format!(
            "{}/1.0/catalog/products/{asin}/sims?{}",
            api_host(region),
            form(&params)
        ))?;
        Ok(Self::products(&data["similar_products"], region, false))
    }

    /// What the library check wants to know of a title, in one small request: the listeners' rating (average and
    /// number of ratings) and the runtime in minutes. None: the shop does not know the title (no failure – and a
    /// message would be in the page's language, nothing to tell it by).
    pub fn basics(&self, asin: &str, region: &str) -> Result<Option<Basics>> {
        let data = self.cached(&format!(
            "{}/1.0/catalog/products/{asin}?response_groups=rating,product_attrs",
            api_host(region)
        ))?;
        let p = &data["product"];
        if p.is_null() {
            return Ok(None);
        }
        let num = |v: &Value| {
            v.as_f64()
                .or_else(|| v.as_str().and_then(|x| x.parse().ok()))
                .unwrap_or(0.0)
        };
        let r = &p["rating"]["overall_distribution"];
        let mut runtime_min = num(&p["runtime_length_min"]) as i64;
        if runtime_min == 0 && s(p, "content_delivery_type") == "PodcastParent" {
            // a podcast season: as long as its episodes – so a file filed as the wrong season shows
            runtime_min = self
                .episodes(asin, region)
                .map(|e| e.iter().map(|x| x.1).sum())
                .unwrap_or(0);
        }
        Ok(Some(Basics {
            rating: num(&r["display_average_rating"]),
            ratings: num(&r["num_ratings"]) as i64,
            runtime_min,
        }))
    }

    pub fn product(&self, asin: &str, region: &str) -> Result<Value> {
        match self.product_or_gone(asin, region)? {
            Some(p) => Ok(p),
            None => err(t(
                "ASIN {asin} im Audible-Shop ({region}) nicht gefunden",
                &[("asin", asin), ("region", region)],
            )),
        }
    }

    /// The product, or None when the shop answers that it has no such book (an empty product or 404) – which is not
    /// the same as not answering at all.
    pub fn product_or_gone(&self, asin: &str, region: &str) -> Result<Option<Value>> {
        let params = [
            ("response_groups", RESPONSE_GROUPS.to_string()),
            ("image_sizes", "500,1024".into()),
        ];
        let url = format!("{}/1.0/catalog/products/{asin}", api_host(region));
        let data = match self.cached(&format!("{url}?{}", form(&params))) {
            Err(e) if e.0 == t("HTTP {code} für {url}", &[("code", "404"), ("url", &url)]) => return Ok(None),
            other => other?,
        };
        let p = &data["product"];
        Ok((!s(p, "title").is_empty()).then(|| normalize_product(p, region)))
    }

    /// The released volumes of a series in order: {asin, title, books}. Box sets and other editions of the same
    /// volume are left out – one book per position, unabridged and in the wanted language first.
    pub fn series(&self, series_asin: &str, region: &str, language: &str, limit: usize) -> Result<Value> {
        let params = [
            ("response_groups", "relationships,product_attrs".to_string()),
            ("image_sizes", "500".into()),
        ];
        let data = self.cached(&format!(
            "{}/1.0/catalog/products/{series_asin}?{}",
            api_host(region),
            form(&params)
        ))?;
        let p = data["product"].clone();
        let mut rel: Vec<Value> = p["relationships"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|r| {
                !s(r, "asin").is_empty()
                    && r["relationship_type"] == "series"
                    && r["relationship_to_product"] == "child"
            })
            .cloned()
            .collect();
        let sortkey = |r: &Value| {
            r["sort"]
                .as_f64()
                .or_else(|| r["sort"].as_str().and_then(|x| x.parse().ok()))
                .unwrap_or(0.0)
        };
        rel.sort_by(|a, b| sortkey(a).partial_cmp(&sortkey(b)).unwrap_or(std::cmp::Ordering::Equal));
        let mut asins: Vec<String> = Vec::new();
        for r in &rel {
            let a = s(r, "asin").to_string();
            if !asins.contains(&a) {
                asins.push(a);
            }
        }
        asins.truncate(limit * 2);
        let mut products: Vec<Value> = Vec::new();
        for chunk in asins.chunks(50) {
            let q = [
                ("response_groups", RESPONSE_GROUPS.to_string()),
                ("image_sizes", "500,1024".into()),
                ("asins", chunk.join(",")),
            ];
            let got = self.cached(&format!("{}/1.0/catalog/products?{}", api_host(region), form(&q)))?;
            products.extend(got["products"].as_array().cloned().unwrap_or_default());
        }
        let by_asin: HashMap<String, Value> = products.into_iter().map(|x| (s(&x, "asin").to_string(), x)).collect();
        let mut best: Vec<(String, (bool, bool), Value)> = Vec::new();
        for r in &rel {
            let Some(raw) = by_asin.get(s(r, "asin")) else { continue };
            let Some(mut book) = Self::products(&json!([raw]), region, false).into_iter().next() else {
                continue;
            };
            let own = raw["series"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|x| s(x, "asin") == series_asin)
                .cloned()
                .unwrap_or(Value::Null);
            let seq = if s(&own, "sequence").is_empty() {
                r["sequence"].clone()
            } else {
                own["sequence"].clone()
            };
            let pos = series_position(&seq);
            let Some(pos) = pos.as_str().filter(|x| !x.contains('-')).map(str::to_string) else {
                continue;
            };
            let title = [s(&own, "title"), s(&p, "title")]
                .into_iter()
                .find(|x| !x.is_empty())
                .map(|x| json!(x))
                .unwrap_or(book["series"].clone());
            book["series"] = title;
            book["series_asin"] = json!(series_asin);
            book["series_position"] = json!(pos);
            let rank = (
                !language.is_empty() && s(&book, "language").to_lowercase() != language,
                book["format_type"] == "abridged",
            );
            match best.iter_mut().find(|b| b.0 == pos) {
                Some(b) if rank < b.1 => *b = (pos, rank, book),
                Some(_) => {}
                None => best.push((pos, rank, book)),
            }
        }
        let num = |b: &Value| s(b, "series_position").parse::<f64>().unwrap_or(0.0);
        let mut books: Vec<Value> = best.into_iter().map(|b| b.2).collect();
        books.sort_by(|a, b| num(a).partial_cmp(&num(b)).unwrap_or(std::cmp::Ordering::Equal));
        if !language.is_empty() {
            books.retain(|b| matches!(s(b, "language").to_lowercase().as_str(), l if l == language || l.is_empty()));
        }
        let title = match s(&p, "title").trim() {
            "" => books.first().map(|b| s(b, "series").to_string()).unwrap_or_default(),
            x => x.to_string(),
        };
        books.truncate(limit);
        Ok(json!({"asin": series_asin, "title": title, "books": books}))
    }

    /// The episodes of a podcast season in their order: (title, minutes). Two requests: the season's list of
    /// episodes, then their titles and lengths (50 at a time).
    pub fn episodes(&self, asin: &str, region: &str) -> Result<Vec<(String, i64)>> {
        let data = self.cached(&format!(
            "{}/1.0/catalog/products/{asin}?response_groups=relationships",
            api_host(region)
        ))?;
        let mut kids: Vec<(f64, String)> = data["product"]["relationships"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|r| s(r, "relationship_type") == "episode" && !s(r, "asin").is_empty())
            .map(|r| {
                (
                    s(r, "sort").parse::<f64>().unwrap_or(f64::MAX),
                    s(r, "asin").to_string(),
                )
            })
            .collect();
        kids.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
        let mut known: HashMap<String, (String, i64)> = HashMap::new();
        for chunk in kids.chunks(50).take(4) {
            let asins = chunk.iter().map(|k| k.1.as_str()).collect::<Vec<_>>().join(",");
            let page = self.cached(&format!(
                "{}/1.0/catalog/products?asins={asins}&response_groups=product_attrs",
                api_host(region)
            ))?;
            for p in page["products"].as_array().into_iter().flatten() {
                let mins = p["runtime_length_min"]
                    .as_i64()
                    .or_else(|| s(p, "runtime_length_min").parse().ok())
                    .unwrap_or(0);
                known.insert(s(p, "asin").to_string(), (s(p, "title").trim().to_string(), mins));
            }
        }
        Ok(kids.into_iter().filter_map(|(_, a)| known.remove(&a)).collect())
    }

    /// Audnexus chapter data: {accurate, runtime_ms, chapters: [{start, title}]} – None when there is none.
    pub fn chapters(&self, asin: &str, region: &str) -> Option<Value> {
        let data = self
            .cached(&format!("{AUDNEXUS}/books/{asin}/chapters?region={region}"))
            .ok()?;
        let chs = data["chapters"].as_array().filter(|c| !c.is_empty())?;
        let ms = |v: &Value| v.as_f64().unwrap_or(0.0);
        Some(json!({
            "accurate": data["isAccurate"].as_bool().unwrap_or(false), "runtime_ms": ms(&data["runtimeLengthMs"]) as i64,
            "intro_ms": ms(&data["brandIntroDurationMs"]) as i64, "outro_ms": ms(&data["brandOutroDurationMs"]) as i64,
            "chapters": chs.iter().map(|c| json!({"start": ms(&c["startOffsetMs"]) / 1000.0, "title": s(c, "title").trim()})).collect::<Vec<_>>(),
        }))
    }
}

// -- queries and matching ------------------------------------------------------------------------------------

const NOISE: &str = r"(?i)\b(?:ungek(?:ü|ue)rzt|gek(?:ü|ue)rzt|unabridged|abridged|h(?:ö|oe)rbuch|h(?:ö|oe)rspiel|audiobook|audio\s*book|mp3|m4b|m4a|aac|flac|\d{2,3}\s*kbps|\d{2,3}k|retail|web|rip|german|deutsch|english|vbr|cbr)\b";

fn asin_rx() -> &'static fancy_regex::Regex {
    rx!(r"(?<![A-Z0-9])(B0[0-9A-Z]{8}|\d{9}[\dX])(?![A-Z0-9])")
}

/// Folder/tag text -> search keywords: drop rip cruft, years, CD numbers, brackets.
pub fn clean_query(text: &str) -> String {
    let noise = rx!(NOISE);
    let text = crate::charset::nfc(text);
    let s = sub(asin_rx(), &text, " ");
    let s = sub(rx!(r"(?<=\w)(\w*)\((\w{1,3})\)(?=[\s\-:,.!?]|$)"), &s, "$1$2");
    let s = s.replace('_', " ");
    let s = sub(rx!(r"(?<=\w)\.(?=\w{2,})"), &s, " ");
    let s = crate::rx::sub_with(rx!(r"[\[({]([^\])}]*)[\])}]"), &s, |c: &fancy_regex::Captures<str>| {
        let inner = &c[1];
        if is_match(noise, inner) || is_match(rx!(r"^[\s\d.,:/-]*$"), inner) {
            " ".to_string()
        } else {
            format!(" {inner} ")
        }
    });
    let s = sub(rx!(r"(?i)\b(?:cd|disc|disk|dvd)\s*\d+\b"), &s, " ");
    let s = sub(noise, &s, " ");
    let s = sub(rx!(r"\b(?:19|20)\d{2}\b"), &s, " ");
    let s = sub(rx!(r"\s*[-–—:|]+\s*"), &s, " ");
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub fn find_asin(texts: &[&str]) -> Option<String> {
    for text in texts {
        let up = text.to_uppercase();
        if let Some(m) = search(asin_rx(), &up) {
            let a = m[1].to_string();
            if a.starts_with("B0") || up.contains("ASIN") || text.chars().count() <= 12 {
                return Some(a);
            }
        }
    }
    None
}

fn fold(text: &str) -> String {
    let s = crate::charset::nfc(text)
        .to_lowercase()
        .replace('ß', "ss")
        .replace('ä', "ae")
        .replace('ö', "oe")
        .replace('ü', "ue");
    let s: String = s.nfkd().filter(|c| canonical_combining_class(*c) == 0).collect();
    sub(rx!(r"[^\w\s]"), &s, " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

const STOP: [&str; 19] = [
    "der", "die", "das", "the", "a", "an", "und", "and", "of", "von", "ein", "eine", "teil", "band", "book", "buch",
    "folge", "vol", "volume",
];

fn tokens(text: &str) -> BTreeSet<String> {
    fold(text)
        .split_whitespace()
        .filter(|w| {
            !STOP.contains(w) && *w != "part" && (w.chars().count() > 1 || w.chars().all(|c| c.is_ascii_digit()))
        })
        .map(str::to_string)
        .collect()
}

pub fn ratio(a: &str, b: &str) -> f64 {
    let (a, b) = (fold(a), fold(b));
    if a.is_empty() || b.is_empty() {
        0.0
    } else {
        difflib::ratio(&a, &b)
    }
}

fn coverage(needle: &str, hay: &BTreeSet<String>) -> f64 {
    let toks = tokens(needle);
    if toks.is_empty() {
        0.0
    } else {
        toks.intersection(hay).count() as f64 / toks.len() as f64
    }
}

fn r3(x: f64) -> f64 {
    (x * 1000.0).round_ties_even() / 1000.0
}

fn text_of(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::String(x) => x.clone(),
        other => other.to_string(),
    }
}

/// How well a candidate fits what we know about the files: 0..1 plus parts.
pub fn score(book: &Value, hints: &Value) -> Value {
    let query = Some(s(hints, "long_query"))
        .filter(|q| !q.is_empty())
        .unwrap_or(s(hints, "query"));
    let qtok = tokens(&format!("{query} {} {}", s(hints, "title"), s(hints, "author")));
    let title = s(book, "title");
    let variants = [
        title.to_string(),
        format!("{title} {}", text_of(&book["subtitle"])),
        format!(
            "{} {} {title}",
            text_of(&book["series"]),
            text_of(&book["series_position"])
        ),
    ];
    let t_cov = variants.iter().map(|v| coverage(v, &qtok)).fold(0.0, f64::max);
    let t_ratio = if s(hints, "title").is_empty() {
        0.0
    } else {
        ratio(title, s(hints, "title"))
    };
    let extra = tokens(title).difference(&qtok).count() as f64;
    let mut t_score = (t_cov - 0.08 * (extra - 1.0).max(0.0)).max(t_ratio);
    // the other way round: words of the files' title the candidate lacks everywhere ("Stenkelfeld – Zugabe" is not
    // "Stenkelfeld: Die Dritte", "… Staffel 4" not "…: Staffel 11") – the plain shop title alone must not fit fully
    let want = tokens(s(hints, "title"));
    if want.len() >= 2 {
        let have = tokens(&variants.join(" "));
        let found = want.intersection(&have).count() as f64 / want.len() as f64;
        t_score = t_score.min(found + 0.3);
    }
    let authors = strs(&book["authors"]);
    let dur = hints["duration"].as_f64().unwrap_or(0.0);
    let rt = book["runtime_min"].as_f64().unwrap_or(0.0) * 60.0;
    let d_score = (dur != 0.0 && rt != 0.0).then(|| {
        let diff = (dur - rt).abs() / rt;
        if diff <= 0.02 {
            1.0
        } else {
            (1.0 - (diff - 0.02) / 0.18).max(0.0)
        }
    });
    // the files carry a long subtitle the shop's title lacks: the very main title and the very length are that book
    // (not for a main title of one word, a series name as in "Die Fälle: Der rote Hahn")
    let short = tokens(s(hints, "short_title"));
    if short.len() >= 2 && tokens(title) == short && d_score == Some(1.0) {
        t_score = 1.0;
    }
    let a_score = if !s(hints, "author").is_empty() {
        let ha = s(hints, "author");
        let r = authors.iter().map(|a| ratio(a, ha)).fold(0.0, f64::max);
        let atok = tokens(ha);
        r.max(authors.iter().map(|a| coverage(a, &atok)).fold(0.0, f64::max))
    } else {
        authors
            .iter()
            .map(|a| coverage(a.split_whitespace().last().unwrap_or(a), &qtok))
            .fold(0.0, f64::max)
    };
    let n_score = if s(hints, "narrator").is_empty() {
        0.0
    } else {
        strs(&book["narrators"])
            .iter()
            .map(|n| ratio(n, s(hints, "narrator")))
            .fold(0.0, f64::max)
    };
    let mut total = match d_score {
        Some(d) => t_score * 0.55 + a_score * 0.25 + d * 0.20,
        // the files have a runtime, the candidate has none: unknown counts half – a library record without runtime
        // and cover must not rank above a shop edition whose runtime fits
        None if dur != 0.0 => t_score * 0.55 + a_score * 0.25 + 0.5 * 0.20,
        None => t_score * 0.65 + a_score * 0.35,
    };
    if n_score > 0.8 {
        total = (total + 0.03).min(1.0);
    }
    json!({"score": r3(total), "title": r3(t_score), "author": r3(a_score), "duration": d_score.map(r3)})
}

fn sc(b: &Value) -> f64 {
    b["match"]["score"].as_f64().unwrap_or(0.0)
}

pub fn rank(books: &[Value], hints: &Value) -> Vec<Value> {
    let mut out: Vec<Value> = books
        .iter()
        .map(|b| {
            let mut b = b.clone();
            b["match"] = score(&b, hints);
            b
        })
        .collect();
    // ties: unabridged before abridged/dramatised editions, then the one with a cover
    let coverless = |b: &Value| b["cover_url"].as_str().is_none_or(str::is_empty);
    out.sort_by(|a, b| {
        sc(b)
            .partial_cmp(&sc(a))
            .unwrap_or(std::cmp::Ordering::Equal)
            .then((a["format_type"] != "unabridged").cmp(&(b["format_type"] != "unabridged")))
            .then(coverless(a).cmp(&coverless(b)))
    });
    out
}

/// Rank candidates, those found by the ISBN first: the number names the very book, so its score is raised (as long as
/// the title is not something else entirely) and `match.isbn` is set.
pub fn rank_with_isbn(books: &[Value], hints: &Value) -> Vec<Value> {
    let mut out = rank(books, hints);
    for b in out.iter_mut().filter(|b| b["isbn_hit"] == true) {
        let title = b["match"]["title"].as_f64().unwrap_or(0.0);
        let unnamed = s(hints, "title").is_empty() && s(hints, "query").is_empty();
        if title >= ISBN_TITLE_MIN || unnamed {
            b["match"]["isbn"] = json!(true);
            let score = sc(b).max(ISBN_SCORE);
            b["match"]["score"] = json!(score);
        }
    }
    out.sort_by(|a, b| sc(b).partial_cmp(&sc(a)).unwrap_or(std::cmp::Ordering::Equal));
    out
}

/// A hit by ISBN counts as this score – above every threshold – when its title fits at least this well.
const ISBN_SCORE: f64 = 0.97;
pub const ISBN_TITLE_MIN: f64 = 0.6;

/// The top candidate if it is confident and clearly ahead of the runner-up.
pub fn best_match(ranked: &[Value], threshold: f64) -> Option<Value> {
    let top = ranked.first()?;
    if sc(top) < threshold {
        return None;
    }
    if top["match"]["duration"].as_f64().is_some_and(|d| d < 0.5) {
        return None;
    }
    if let Some(second) = ranked.get(1) {
        let same_book = fold(s(second, "title")) == fold(s(top, "title")) && second["authors"] == top["authors"];
        if sc(top) - sc(second) < 0.03 && !same_book {
            return None;
        }
    }
    Some(top.clone())
}

/// Candidates without a picture (the National Library has none, a music shop's entry may lack one) borrow the
/// cover of another candidate that is the same work: the same title words and an author in common – the
/// edition can differ (CD and download), the artwork is the same.
pub fn share_covers(cands: &mut [Value]) {
    let has = |c: &Value| c["cover_url"].as_str().is_some_and(|u| !u.is_empty());
    let key = |c: &Value| -> (BTreeSet<String>, BTreeSet<String>) {
        let words: BTreeSet<String> = crate::words::title_words(s(c, "title")).into_iter().collect();
        let names: Vec<String> = c["authors"]
            .as_array()
            .map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect())
            .unwrap_or_default();
        (words, crate::words::surnames(&names))
    };
    // (title words, surnames, volume, cover)
    type Donor = (BTreeSet<String>, BTreeSet<String>, Option<i64>, String);
    let donors: Vec<Donor> = cands
        .iter()
        .filter(|c| has(c))
        .map(|c| {
            let (w, a) = key(c);
            (w, a, crate::releases::title_volume(c), s(c, "cover_url").to_string())
        })
        .collect();
    for c in cands.iter_mut().filter(|c| !has(c)) {
        let (words, authors) = key(c);
        if words.is_empty() || authors.is_empty() {
            continue;
        }
        let vol = crate::releases::title_volume(c);
        let same: Vec<&Donor> = donors
            .iter()
            .filter(|(w, a, v, _)| {
                let (small, big) = if w.len() <= words.len() {
                    (w, &words)
                } else {
                    (&words, w)
                };
                // most words in common – or the same named part ("Teil 2", "Staffel 3") with a shorter title
                small.is_subset(big)
                    && (small.len() * 2 >= big.len() || (vol.is_some() && small.len() >= 2))
                    && !a.is_disjoint(&authors)
                    && (vol.is_none() || *v == vol)
            })
            .collect();
        // without a volume of its own: only when all those works are the same volume (not "Teil 1" or "Teil 2")
        let one_volume = same.windows(2).all(|p| p[0].2 == p[1].2);
        if let Some((_, _, _, url)) = same.first().filter(|_| one_volume) {
            c["cover_url"] = json!(url);
            c["cover_borrowed"] = json!(true);
        }
    }
}

pub fn author_words(author: &str) -> Vec<String> {
    let author = match author.split_once(',') {
        Some((last, first)) => format!("{first} {last}"),
        None => author.to_string(),
    };
    rx::findall(rx!(r"[\wäöüß]+"), &author.to_lowercase())
}

/// The first of a list of authors: what a shop search can do something with ("Anna Autorin, Bert Zweiter, …" finds
/// nothing). "Storm, Theodor" is one person.
pub fn first_author(names: &str) -> &str {
    let person = names.split(';').map(str::trim).find(|p| !p.is_empty()).unwrap_or("");
    match person
        .split(',')
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()[..]
    {
        [last, _] if !last.contains(' ') => person,
        [first, ..] => first,
        [] => "",
    }
}

/// A search text longer than this can't be read or edited in the review's search field (and finds nothing).
const QUERY_MAX: usize = 60;

/// The first words of a search text that fit the search field.
pub fn short_query(text: &str) -> String {
    let mut out = String::new();
    for word in text.split_whitespace() {
        if !out.is_empty() && out.chars().count() + 1 + word.chars().count() > QUERY_MAX {
            break;
        }
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(word);
    }
    out
}

/// What a shop is searched with for a book known by its title and authors: the tidied title, the title without its
/// subtitle ("" when it has none), the first author, and the short text of both for the search field.
pub struct SearchText {
    pub title: String,
    pub short_title: String,
    pub author: String,
    pub query: String,
}

pub fn search_text(title: &str, authors: &str) -> SearchText {
    let author = first_author(&unseparated(&strip_roles(authors))).to_string();
    let tidy = tidy_title(title);
    let or_tidy = |t: &str| {
        Some(clean_query(t))
            .filter(|c| !c.is_empty())
            .unwrap_or_else(|| t.trim().to_string())
    };
    let title = or_tidy(&tidy);
    // "Titel: Untertitel", "Titel - Untertitel", "Titel (Reihe 7)"; "Author - Titel" keeps the title
    let bare = sub(rx!(r"\s*(?:\([^()]*\)|\[[^\[\]]*\])\s*$"), &tidy, "");
    let split = rx::split(rx!(r":\s+|\s+[-–—|]\s+"), &bare);
    let parts: Vec<&str> = split.iter().map(|p| p.trim()).filter(|p| !p.is_empty()).collect();
    let main = match parts[..] {
        [a, b, ..] if !tidy.starts_with(&format!("{a}:")) && ratio(a, &author) > 0.9 => Some(b),
        [a, ..] => Some(a),
        [] => None,
    };
    // what only numbers the volume or season is no subtitle: without it another book would be searched
    let numbers = rx!(r"(?i)\b(?:staffel|season|teil|part|band|vol(?:ume)?|folge|buch|book)\.?\s*\d+");
    let main = main.filter(|m| {
        !tokens(&sub(numbers, m, " ")).is_empty()
            && (is_match(numbers, m) || !is_match(numbers, &tidy.replacen(*m, "", 1)))
    });
    let short_title = main
        .map(or_tidy)
        .filter(|m| m.chars().count() >= 3 && *m != title)
        .unwrap_or_default();
    // a podcast is often its own author: named once
    let with_author = |t: &str| {
        let words = tokens(t);
        if !words.is_empty() && !tokens(&author).is_empty() && tokens(&author).is_subset(&words) && words.len() > 2 {
            clean_query(t)
        } else {
            clean_query(&format!("{t} {author}"))
        }
    };
    let mut query = with_author(&title);
    if query.chars().count() > QUERY_MAX && !short_title.is_empty() {
        query = with_author(&short_title);
    }
    if query.chars().count() > QUERY_MAX {
        // the author stays, the title is cut
        let name = clean_query(&author);
        let room = QUERY_MAX.saturating_sub(name.chars().count() + 1);
        let mut head = short_query(if short_title.is_empty() { &title } else { &short_title });
        while head.chars().count() > room && head.contains(' ') {
            head.truncate(head.rfind(' ').unwrap_or(0));
        }
        query = short_query(&format!("{head} {name}"));
    }
    SearchText {
        title,
        short_title,
        author,
        query,
    }
}

pub fn surname_of(author: &str) -> String {
    author_words(author)
        .into_iter()
        .rfind(|w| w.chars().count() > 1)
        .map(|w| capitalize(&w))
        .unwrap_or_default()
}

/// ["Twilight", "Saga", "5", "Biss", …] -> (series words, Some(5), title words).
pub fn split_volume(words: &[String]) -> (Vec<String>, Option<i64>, Vec<String>) {
    for (i, w) in words.iter().enumerate() {
        if let Some(m) = search(rx!(r"^(?:#)?0*(\d{1,3})$"), w.trim_matches(['.', ',', ':', ';', '-']))
            && let Ok(n) = m[1].parse::<i64>()
            && i > 0
            && n > 0
            && n < 500
        {
            return (words[..i].to_vec(), Some(n), words[i + 1..].to_vec());
        }
    }
    (words.to_vec(), None, Vec::new())
}

const TAG_WORDS: [&str; 26] = [
    "de",
    "en",
    "ger",
    "eng",
    "dl",
    "mp3",
    "m4b",
    "flac",
    "hoerbuch",
    "hörbuch",
    "audiobook",
    "ungekuerzt",
    "ungekürzt",
    "unabridged",
    "gekuerzt",
    "gekürzt",
    "abridged",
    "retail",
    "repack",
    "proper",
    "cd",
    "cds",
    "german",
    "deutsch",
    "english",
    "englisch",
];

/// Searches built from what a folder is called – for when the full search finds nothing or only other books.
pub fn content_queries(query: &str, author: &str, limit: usize) -> Vec<String> {
    let names: BTreeSet<String> = author_words(author).into_iter().collect();
    let surname = surname_of(first_author(author));
    let words: Vec<String> = rx::split(rx!(r"[\s._]+"), query)
        .into_iter()
        .filter(|w| {
            let bare = w.trim_matches([',', ';', ':']);
            !w.is_empty()
                && !is_match(rx!(r"^\w*[a-zäöüß][A-ZÄÖÜ]{2,}[a-zäöüß]\w*$"), bare)
                && !TAG_WORDS.contains(&bare.to_lowercase().as_str())
                && !is_match(rx!(r"(?i)^(?:\d+\s*cds?|\d{4})$"), w)
        })
        .collect();
    let core: Vec<String> = words
        .iter()
        .filter(|w| !names.contains(w.to_lowercase().trim_matches([',', '.', ';', ':'])))
        .cloned()
        .collect();
    let with_name = |ws: &[String]| {
        if surname.is_empty() {
            ws.join(" ")
        } else {
            [ws.to_vec(), vec![surname.clone()]].concat().join(" ")
        }
    };
    let mut out = vec![with_name(&core)];
    let (series, volume, title) = split_volume(&core);
    if volume.is_some() {
        if title.len() >= 2 {
            out.push(with_name(&title[..title.len().min(6)]));
        }
        if title.len() >= 3 {
            out.push(with_name(&title[1..title.len().min(6)]));
        }
        if !series.is_empty() {
            out.push(with_name(&series[..series.len().min(4)]));
        }
    }
    for q in out.clone() {
        // "Maerchen" -> "Märchen" (not after a vowel: "grauen", "Feuer", "neue" stay)
        let mut back = q.clone();
        for (a, b) in [
            ("ae", "ä"),
            ("oe", "ö"),
            ("ue", "ü"),
            ("Ae", "Ä"),
            ("Oe", "Ö"),
            ("Ue", "Ü"),
        ] {
            if let Ok(re) = fancy_regex::Regex::new(&format!("(?<![aeiouäöüAEIOU]){a}")) {
                back = sub(&re, &back, b);
            }
        }
        if back != q {
            out.push(back);
        }
    }
    if core.len() > 4 {
        out.push(with_name(&core[..4]));
    }
    if words.len() > 3 {
        out.push(words[words.len() - 3..].join(" "));
    }
    let mut seen: Vec<String> = Vec::new();
    for q in out.into_iter().map(|q| q.trim().to_string()) {
        if !q.is_empty() && q != query.trim() && !seen.contains(&q) {
            seen.push(q);
        }
    }
    seen.truncate(limit);
    seen
}

fn with_query(hints: &Value, q: &str) -> Value {
    let mut h = hints.clone();
    h["query"] = json!(q);
    h
}

/// Searches one lookup may make (the shop is asked politely, see polite.rs).
const MAX_SEARCHES: usize = 8;
/// In the background (seconds between two requests and a daily share, see polite.rs), once there are hits and only
/// wrong ones: the title without its subtitle, with and without the author.
const MAX_SEARCHES_BACKGROUND: usize = 4;

/// A hit that can be the files' book: its title fits (with or without the subtitle) or its length does – and nothing
/// rules it out (another volume, language or a far other length).
fn plausible(book: &Value, hints: &Value) -> bool {
    let duration = hints["duration"].as_f64().unwrap_or(0.0);
    if crate::releases::mismatch(s(hints, "folder"), book, duration).is_some() {
        return false;
    }
    let m = score(book, hints);
    let mut title = m["title"].as_f64().unwrap_or(0.0);
    if !s(hints, "short_title").is_empty() {
        let mut short = hints.clone();
        short["title"] = hints["short_title"].clone();
        title = title.max(score(book, &short)["title"].as_f64().unwrap_or(0.0));
    }
    // the length alone is chance: the title has to be at least roughly it
    title >= 0.8 || (title >= 0.4 && m["duration"].as_f64().is_some_and(|d| d >= 0.9))
}

/// Search strategy: ASIN -> title+author -> keywords -> shorter searches while nothing is plausible (not for what a
/// person typed, `literal`); all results ranked together.
pub fn lookup(client: &Client, hints: &Value, region: &str, limit: usize) -> Result<Vec<Value>> {
    if let Some(asin) = hints["asin"].as_str().filter(|a| !a.is_empty())
        && let Ok(p) = client.product(asin, region)
    {
        return Ok(rank(&[p], &with_query(hints, "")));
    }
    let mut order: Vec<String> = Vec::new();
    let mut results: HashMap<String, Value> = HashMap::new();
    let mut searches = 0;
    let mut plausible_found = false;
    let background = crate::polite::current() == crate::polite::Class::Background;
    let mut ask = |keywords: &str,
                   title: &str,
                   author: &str,
                   order: &mut Vec<String>,
                   results: &mut HashMap<String, Value>|
     -> Result<bool> {
        searches += 1;
        for b in client.search_for_files(region, keywords, title, author, limit)? {
            let k = text_of(&b["asin"]);
            if let std::collections::hash_map::Entry::Vacant(e) = results.entry(k.clone()) {
                order.push(k);
                plausible_found |= plausible(&b, hints);
                e.insert(b);
            }
        }
        let max = if background && !results.is_empty() {
            MAX_SEARCHES_BACKGROUND
        } else {
            MAX_SEARCHES
        };
        Ok(plausible_found || searches >= max)
    };
    let (title, author) = (s(hints, "title"), first_author(s(hints, "author")));
    let mut done = false;
    if !title.is_empty() && !author.is_empty() {
        done = ask("", title, author, &mut order, &mut results)?;
    }
    let query = if s(hints, "query").is_empty() {
        [title, author]
            .into_iter()
            .filter(|x| !x.is_empty())
            .collect::<Vec<_>>()
            .join(" ")
    } else {
        s(hints, "query").to_string()
    };
    let asked_query = !query.is_empty() && results.len() < 3;
    if asked_query {
        done = ask(&query, "", "", &mut order, &mut results)?;
    }
    if !done && hints["literal"] != true {
        // (keywords, title, author), the closest to the files first
        let mut steps: Vec<(String, String, String)> = Vec::new();
        let mut step = |k: &str, t: &str, a: &str| steps.push((k.into(), t.into(), a.into()));
        if !asked_query && !query.is_empty() {
            step(&query, "", "");
        }
        let short = Some(s(hints, "short_title")).filter(|t| !t.is_empty());
        if let Some(t) = short
            && !author.is_empty()
        {
            step("", t, author);
        }
        if let Some(t) = short.or(Some(title).filter(|t| !t.is_empty() && !author.is_empty())) {
            step("", t, "");
        }
        // a search text that was cut for the search field: its words are all used here
        let long = Some(s(hints, "long_query")).filter(|q| !q.is_empty()).unwrap_or(&query);
        for q in content_queries(long, s(hints, "author"), 8) {
            step(&q, "", "");
        }
        for (k, t, a) in steps {
            match ask(&k, &t, &a, &mut order, &mut results) {
                Ok(false) => {}
                // what was found stays when a further search is refused (throttled)
                Err(e) if results.is_empty() => return Err(e),
                _ => break,
            }
        }
    }
    let mut hints = hints.clone();
    if results.is_empty() && !s(&hints, "alt_query").is_empty() {
        let alt = s(&hints, "alt_query").to_string();
        for b in client.search_for_files(region, &alt, "", "", limit)? {
            let k = text_of(&b["asin"]);
            if let std::collections::hash_map::Entry::Vacant(e) = results.entry(k.clone()) {
                order.push(k);
                e.insert(b);
            }
        }
        hints["query"] = json!(alt);
    }
    let mut books: Vec<Value> = order.into_iter().filter_map(|k| results.remove(&k)).collect();
    // a podcast season has no runtime of its own: the sum of its episodes, so that the length tells the seasons
    // apart; their titles stay with it (a file's chapters are named after them)
    for b in books
        .iter_mut()
        .filter(|b| b["podcast_season"] == true && b["runtime_min"].as_i64().unwrap_or(0) == 0)
        .take(8)
    {
        if let Ok(eps) = client.episodes(&text_of(&b["asin"]), region)
            && !eps.is_empty()
        {
            b["runtime_min"] = json!(eps.iter().map(|e| e.1).sum::<i64>());
            b["episodes"] = json!(eps.iter().take(150).map(|e| e.0.clone()).collect::<Vec<_>>());
        }
    }
    Ok(rank(&books, &hints))
}

// -- the other shops (providers.py) -------------------------------------------------------------------------

fn host_ok(url: &str) -> bool {
    url.to_lowercase().starts_with("https://")
        && matches!(
            hostname(url).to_lowercase().as_str(),
            "api.audnex.us"
                | "itunes.apple.com"
                | "openlibrary.org"
                | "services.dnb.de"
                | "musicbrainz.org"
                | crate::penguin::HOST
        )
        || crate::publishers::of_host(&hostname(url)).is_some_and(|p| p.host == hostname(url).to_lowercase())
}

fn provider_json(url: &str) -> Result<Value> {
    let data = http_get(url, 15, 2, true, MAX_RESPONSE, Some(&host_ok))?;
    serde_json::from_slice(&data)
        .map_err(|_| AudibleError(t("Ungültige Antwort von {url}", &[("url", &hostname(url))])))
}

pub(crate) fn book(source: &str, fields: Value) -> Value {
    let mut b = json!({"asin": null, "title": "", "subtitle": null, "authors": [], "narrators": [], "translators": [],
                       "series": null, "series_position": null, "publisher": null, "release_date": null,
                       "language": null, "runtime_min": 0, "format_type": null, "genres": [], "tags": [],
                       "description": "", "cover_url": null, "region": null, "url": null, "source": source, "isbn": null});
    for (k, v) in fields.as_object().cloned().unwrap_or_default() {
        if !v.is_null() {
            b[k] = v;
        }
    }
    b
}

fn names(text: &str) -> Vec<String> {
    rx::split(rx!(r"\s*(?:,|&|\bund\b|\band\b)\s*"), text)
        .into_iter()
        .map(|n| n.trim().to_string())
        .filter(|n| !n.is_empty())
        .collect()
}

pub fn from_audnexus(d: &Value, region: &str) -> Value {
    let series = &d["seriesPrimary"];
    let list = |k: &str, kind: Option<&str>| -> Vec<String> {
        d[k].as_array()
            .into_iter()
            .flatten()
            .filter(|g| kind.is_none_or(|k| g["type"] == k))
            .filter_map(|g| g["name"].as_str().filter(|n| !n.is_empty()).map(str::to_string))
            .collect()
    };
    let release: String = s(d, "releaseDate").chars().take(10).collect();
    book(
        "audnexus",
        json!({
            "id": d["asin"], "asin": d["asin"], "title": s(d, "title").trim(), "subtitle": opt_str(s(d, "subtitle").trim()),
            "authors": list("authors", None), "narrators": list("narrators", None), "series": series["name"],
            "series_position": series_position(&series["position"]), "publisher": d["publisherName"], "release_date": opt_str(&release),
            "language": opt_str(&capitalize(s(d, "language"))), "runtime_min": d["runtimeLengthMin"].as_f64().unwrap_or(0.0) as i64,
            "format_type": d["formatType"], "genres": list("genres", Some("genre")), "tags": list("genres", Some("tag")),
            "description": html_to_text([s(d, "summary"), s(d, "description")].into_iter().find(|x| !x.is_empty()).unwrap_or("")),
            "cover_url": d["image"], "region": region, "url": store_url(s(d, "asin"), region),
        }),
    )
}

pub fn from_itunes(d: &Value) -> Value {
    let cover = [s(d, "artworkUrl100"), s(d, "artworkUrl60")]
        .into_iter()
        .find(|x| !x.is_empty())
        .map(|c| sub(rx!(r"/\d+x\d+bb\.(jpg|png)$"), c, "/1400x1400bb.$1"));
    let title = sub(
        rx!(r"(?i)\s*\((?:ungekürzt|gekürzt|unabridged|abridged)\)\s*$"),
        s(d, "collectionName"),
        "",
    );
    let release: String = s(d, "releaseDate").chars().take(10).collect();
    let url = s(d, "collectionViewUrl").split('?').next().unwrap_or("").to_string();
    book(
        "apple",
        json!({
            "id": format!("apple:{}", if d["collectionId"].is_null() { "None".to_string() } else { text_of(&d["collectionId"]) }), "title": title.trim(), "authors": names(s(d, "artistName")),
            "release_date": opt_str(&release), "genres": if s(d, "primaryGenreName").is_empty() { json!([]) } else { json!([s(d, "primaryGenreName")]) },
            "description": html_to_text(s(d, "description")), "cover_url": cover, "url": opt_str(&url),
        }),
    )
}

pub fn from_openlibrary(d: &Value) -> Value {
    let key = text_of(&d["key"]);
    book(
        "openlibrary",
        json!({
            "id": format!("openlibrary:{key}"), "title": s(d, "title").trim(), "subtitle": d["subtitle"],
            "authors": strs(&d["author_name"]).into_iter().take(4).collect::<Vec<_>>(),
            "release_date": if d["first_publish_year"].is_null() { Value::Null } else { json!(text_of(&d["first_publish_year"])) },
            "cover_url": if d["cover_i"].is_null() { Value::Null } else { json!(format!("https://covers.openlibrary.org/b/id/{}-L.jpg", text_of(&d["cover_i"]))) },
            "url": if key.is_empty() { Value::Null } else { json!(format!("https://openlibrary.org{key}")) },
            "isbn": d["isbn"].as_array().and_then(|a| a.first()).cloned().unwrap_or(Value::Null),
        }),
    )
}

/// The text of a MARC subfield without the "non-sorting" control characters the library puts around articles.
fn marc_clean(text: &str) -> String {
    let s: String = text.chars().filter(|c| !matches!(*c, '\u{98}' | '\u{9c}')).collect();
    s.trim()
        .trim_end_matches([' ', '/', ':', ';', ',', '='])
        .trim()
        .to_string()
}

/// "Wehrle, Martin" -> "Martin Wehrle"
fn marc_name(text: &str) -> String {
    let n = marc_clean(text);
    match n.split_once(',') {
        // "Gerda Strehlow, Gerda": the whole name already stands before the comma
        Some((last, first)) if last.split_whitespace().any(|w| w == first.trim()) => last.trim().to_string(),
        Some((last, first)) if !first.trim().is_empty() => format!("{} {}", first.trim(), last.trim()),
        _ => n,
    }
}

/// The people a statement of responsibility names ("von A, B und C"): no broadcasters, publishers or notes.
fn persons(text: &str) -> Vec<String> {
    let station = rx!(
        r"(?i)\b(?:rundfunk|radio|deutschlandfunk|deutschlandradio|verlag|produktion|gmbh)|^(?:rbb|swr|wdr|ndr|mdr|br|hr|sr|orf|srf|dlf)\b"
    );
    rx::split(rx!(r"\s*(?:,|&|/|\bund\b)\s*"), text)
        .into_iter()
        .map(|n| {
            let n = n.trim();
            n.strip_prefix("von ")
                .or_else(|| n.strip_prefix("Von "))
                .unwrap_or(n)
                .to_string()
        })
        .filter(|n| (1..=4).contains(&n.split_whitespace().count()) && !n.contains(':'))
        .filter(|n| rx::search(station, n).is_none())
        .collect()
}

/// Minutes from an extent like "1 CD (70 Min.)", "2 CDs (2 Std. 10 Min.)" (0 when it names none).
fn marc_minutes(extent: &str) -> i64 {
    let hours = rx::search(rx!(r"(\d+)\s*(?:Std|h)\b"), extent)
        .and_then(|c| c[1].parse::<i64>().ok())
        .unwrap_or(0);
    let mins = rx::search(rx!(r"(?i)(\d+)\s*min"), extent)
        .and_then(|c| c[1].parse::<i64>().ok())
        .unwrap_or(0);
    hours * 60 + mins
}

/// One record of the German National Library (MARC 21 XML) as a candidate; None when it is not an audio medium
/// (the library also holds the printed book). Runtime comes from the extent ("1 CD (70 Min.)").
pub fn from_dnb(rec: roxmltree::Node) -> Option<Value> {
    let fields = |tag: &str| -> Vec<roxmltree::Node> {
        rec.children()
            .filter(|n| n.has_tag_name("datafield") && n.attribute("tag") == Some(tag))
            .collect()
    };
    let subs = |f: roxmltree::Node, code: &str| -> Vec<String> {
        f.children()
            .filter(|n| n.has_tag_name("subfield") && n.attribute("code") == Some(code))
            .filter_map(|n| n.text())
            .map(str::to_string)
            .collect()
    };
    let first = |tag: &str, code: &str| -> String {
        fields(tag)
            .into_iter()
            .find_map(|f| subs(f, code).into_iter().next())
            .map(|x| marc_clean(&x))
            .unwrap_or_default()
    };
    let extent = first("300", "a");
    let spoken = fields("336").into_iter().any(|f| {
        subs(f, "b").iter().any(|c| c == "spw" || c == "prm")
            || subs(f, "a")
                .iter()
                .any(|c| c.contains("gesprochenes Wort") || c.contains("aufgeführte Musik"))
    });
    if !spoken && !(extent.contains("CD") || extent.contains("Min.")) {
        return None;
    }
    let idn = rec
        .children()
        .find(|n| n.has_tag_name("controlfield") && n.attribute("tag") == Some("001"))
        .and_then(|n| n.text())
        .unwrap_or("")
        .trim()
        .to_string();
    let mut title = first("245", "a");
    if title.is_empty() {
        return None;
    }
    // "[Teil 1]." is part 1, "[...]" a part without a number; the statement of responsibility (" / Hans Sarkowicz
    // (Hg.) ; Sprecher: …") sometimes runs on in the part's name, which is no title any more
    let part_no = first("245", "n")
        .replace(['[', ']'], "")
        .trim_end_matches('.')
        .trim()
        .to_string();
    let part_name = marc_clean(first("245", "p").split(" / ").next().unwrap_or("")).replace(" : ", " – ");
    if !part_no.is_empty() {
        title = format!("{title} {part_no}");
    }
    if !part_name.is_empty() {
        title = format!("{title}: {part_name}");
    }
    let subtitle = first("245", "b");
    let (mut authors, mut narrators): (Vec<String>, Vec<String>) = (vec![], vec![]);
    let add = |list: &mut Vec<String>, name: String| {
        if !name.is_empty() && !list.contains(&name) {
            list.push(name);
        }
    };
    // the main entry (100) is the author – unless its role says otherwise ("Künstler", "Sprecher"): then it only
    // counts when no other field names an author
    let (mut others, mut editors, mut helpers): (Vec<String>, Vec<String>, Vec<String>) = (vec![], vec![], vec![]);
    for f in fields("100").into_iter().chain(fields("700")) {
        let main = f.attribute("tag") == Some("100");
        let role: Vec<String> = subs(f, "4").into_iter().chain(subs(f, "e")).collect();
        let has = |w: &[&str]| role.iter().any(|r| w.iter().any(|x| r.to_lowercase().contains(x)));
        let name = subs(f, "a").first().map(|a| marc_name(a)).unwrap_or_default();
        if has(&["edt", "herausgeber"]) {
            add(&mut editors, name.clone());
        }
        if has(&["spk", "nrt", "sprecher", "erzähler"]) {
            add(&mut narrators, name);
        } else if has(&["aut", "verfasser"]) || (main && role.is_empty()) {
            add(&mut authors, name);
        } else if main {
            add(&mut others, name);
        } else if has(&["ctb", "mitwirkender"]) {
            add(&mut helpers, name);
        }
    }
    if authors.is_empty() {
        for n in others {
            add(&mut authors, n);
        }
    }
    if authors.is_empty() {
        // CDs often list everybody as "Mitwirkender", anthologies only their editors: the first names of the
        // statement of responsibility ("Martin Wehrle. Hörbuchbearb.: Anne Büntig …", "Hans Sarkowicz [und
        // weitere] (Hg.)", "A/B/C (Hrsg.)") are the authors, then the editors
        let resp = rx::sub(rx!(r"\[[^\]]*\]|\([^)]*\)"), &first("245", "c"), "");
        let mut parts = resp.split(['.', ';']);
        let mut head = parts.next().unwrap_or("").trim();
        // a broadcaster in front ("rbb, Rundfunk Berlin-Brandenburg ; von …") is followed by the author
        if persons(head).is_empty()
            && let Some(next) = parts.next().map(str::trim).filter(|p| p.starts_with("von "))
        {
            head = next;
        }
        for n in persons(head) {
            add(&mut authors, n);
        }
        for n in editors {
            add(&mut authors, n);
        }
    }
    if authors.is_empty() {
        // a live recording that names its author only as "Mitwirkender": the one, or the one the title names
        let named = format!("{title} {subtitle}").to_lowercase();
        let sole = helpers.len() == 1;
        for n in helpers {
            if sole || named.contains(&n.to_lowercase()) {
                add(&mut authors, n);
            }
        }
    }
    let (publisher, year) = fields("264")
        .into_iter()
        .chain(fields("260"))
        .find_map(|f| {
            let b = subs(f, "b").first().map(|x| marc_clean(x)).unwrap_or_default();
            let c = subs(f, "c").first().cloned().unwrap_or_default();
            let y = rx::search(rx!(r"\b(1[5-9]\d\d|20\d\d)\b"), &c).map(|m| m[1].to_string());
            (!b.is_empty() || y.is_some()).then_some((b, y))
        })
        .unwrap_or_default();
    let all_245: String = fields("245")
        .into_iter()
        .flat_map(|f| {
            f.children()
                .filter_map(|n| n.text())
                .map(str::to_string)
                .collect::<Vec<_>>()
        })
        .chain(fields("250").into_iter().flat_map(|f| subs(f, "a")))
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase();
    let format_type = if all_245.contains("ungekürzt") {
        Some("unabridged")
    } else if all_245.contains("gekürzt") {
        Some("abridged")
    } else {
        None
    };
    let isbn = fields("020")
        .into_iter()
        .find_map(|f| subs(f, "a").into_iter().next())
        .map(|x| x.chars().filter(char::is_ascii_digit).collect::<String>())
        .filter(|x| !x.is_empty());
    let language = match first("041", "a").as_str() {
        "ger" => Some("German"),
        "eng" => Some("English"),
        _ => None,
    };
    // a digital copy ("Digitale Übertragung von") names the record of its CD – which has the ISBN, and so the cover
    let copy_of = fields("775")
        .into_iter()
        .filter(|f| subs(*f, "i").iter().any(|i| i.starts_with("Digitale Übertragung")))
        .flat_map(|f| subs(f, "w"))
        .find_map(|w| w.strip_prefix("(DE-101)").map(str::to_string));
    // the library names itself as the publisher of its digital copies – it did not publish the audiobook
    let publisher = if copy_of.is_some() && publisher == "Deutsche Nationalbibliothek" {
        String::new()
    } else {
        publisher
    };
    Some(book(
        "dnb",
        json!({
            "id": format!("dnb:{idn}"), "dnb_copy_of": copy_of, "title": title, "subtitle": opt_str(&subtitle), "authors": authors.into_iter().take(4).collect::<Vec<_>>(),
            "narrators": narrators.into_iter().take(6).collect::<Vec<_>>(), "publisher": opt_str(&publisher),
            "release_date": year, "runtime_min": marc_minutes(&extent), "format_type": format_type, "language": language,
            "description": first("520", "a"), "isbn": isbn,
            // the German National Library has no pictures itself – its cover service (from the book trade) knows
            // the ISBN, for audio books too
            "cover_url": isbn.as_ref().filter(|i| i.len() == 13 || i.len() == 10)
                .map(|i| format!("https://portal.dnb.de/opac/mvb/cover?isbn={i}")),
            "url": if idn.is_empty() { Value::Null } else { json!(format!("https://d-nb.info/{idn}")) },
        }),
    ))
}

/// The audio records of an SRU answer; the same recording on several carriers (CD, online copy) counts once.
fn parse_dnb(xml: &str) -> Result<Vec<Value>> {
    let doc = roxmltree::Document::parse_with_options(
        xml,
        roxmltree::ParsingOptions {
            allow_dtd: false,
            ..Default::default()
        },
    )
    .map_err(|_| AudibleError(t("Ungültige Antwort von {url}", &[("url", "services.dnb.de")])))?;
    let mut out: Vec<Value> = Vec::new();
    for rec in doc
        .descendants()
        .filter(|n| n.has_tag_name("record") && n.children().any(|c| c.has_tag_name("datafield")))
    {
        let Some(b) = from_dnb(rec) else { continue };
        let key = format!("{}|{}", fold(s(&b, "title")), strs(&b["authors"]).join(","));
        match out
            .iter_mut()
            .find(|o| format!("{}|{}", fold(s(o, "title")), strs(&o["authors"]).join(",")) == key)
        {
            Some(old)
                if old["runtime_min"].as_i64().unwrap_or(0) == 0 && b["runtime_min"].as_i64().unwrap_or(0) > 0 =>
            {
                let mut b = b;
                for k in ["isbn", "cover_url"] {
                    if b[k].is_null() {
                        b[k] = old[k].clone();
                    }
                }
                *old = b
            }
            Some(_) => {}
            None => out.push(b),
        }
    }
    // the digital copy of a CD that is in the answer too: one candidate – the CD's (ISBN, cover) with the copy's
    // runtime and description where the CD's record has none
    let mut i = 0;
    while i < out.len() {
        let of = s(&out[i], "dnb_copy_of").to_string();
        let orig = (!of.is_empty())
            .then(|| out.iter().position(|o| s(o, "id") == format!("dnb:{of}")))
            .flatten();
        match orig {
            Some(o) => {
                let copy = out.remove(i);
                let o = if o > i { o - 1 } else { o };
                if out[o]["runtime_min"].as_i64().unwrap_or(0) == 0 {
                    out[o]["runtime_min"] = copy["runtime_min"].clone();
                }
                if s(&out[o], "description").is_empty() {
                    out[o]["description"] = copy["description"].clone();
                }
            }
            None => i += 1,
        }
    }
    Ok(out)
}

/// An album of Apple Music (iTunes search) as a candidate: for CDs that are no audiobook anywhere, e.g. spoken
/// word with music. `runtime_min` is the sum of the track lengths (0 when unknown).
pub fn from_itunes_album(d: &Value, runtime_min: i64) -> Value {
    let cover = [s(d, "artworkUrl100"), s(d, "artworkUrl60")]
        .into_iter()
        .find(|x| !x.is_empty())
        .map(|c| sub(rx!(r"/\d+x\d+bb\.(jpg|png)$"), c, "/1400x1400bb.$1"));
    let release: String = s(d, "releaseDate").chars().take(10).collect();
    let url = s(d, "collectionViewUrl").split('?').next().unwrap_or("").to_string();
    book(
        "applemusic",
        json!({
            "id": format!("applemusic:{}", text_of(&d["collectionId"])), "title": s(d, "collectionName").trim(),
            "authors": names(s(d, "artistName")), "release_date": opt_str(&release), "runtime_min": runtime_min,
            "genres": if s(d, "primaryGenreName").is_empty() { json!([]) } else { json!([s(d, "primaryGenreName")]) },
            "cover_url": cover, "url": opt_str(&url),
        }),
    )
}

/// A MusicBrainz release (a CD, found by its barcode) as a candidate; `runtime_min` is the sum of its tracks.
pub fn from_musicbrainz(r: &Value, runtime_min: i64) -> Value {
    let id = s(r, "id");
    let authors: Vec<String> = r["artist-credit"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|a| {
            a["name"]
                .as_str()
                .or_else(|| a["artist"]["name"].as_str())
                .map(str::to_string)
        })
        .filter(|n| !n.is_empty() && !n.eq_ignore_ascii_case("various artists"))
        .collect();
    let label = r["label-info"]
        .as_array()
        .and_then(|l| l.first())
        .and_then(|l| l["label"]["name"].as_str())
        .unwrap_or("");
    let date: String = s(r, "date").chars().take(10).collect();
    book(
        "musicbrainz",
        json!({
            "id": format!("musicbrainz:{id}"), "title": s(r, "title").trim(), "authors": authors.into_iter().take(4).collect::<Vec<_>>(),
            "publisher": opt_str(label), "release_date": opt_str(&date), "runtime_min": runtime_min,
            "cover_url": if id.is_empty() { Value::Null } else { json!(format!("https://coverartarchive.org/release/{id}/front-500")) },
            "url": if id.is_empty() { Value::Null } else { json!(format!("https://musicbrainz.org/release/{id}")) },
            "isbn": opt_str(s(r, "barcode")),
        }),
    )
}

fn itunes_country(region: &str) -> &'static str {
    match region {
        "de" => "de",
        "uk" => "gb",
        "au" => "au",
        "ca" => "ca",
        "fr" => "fr",
        "it" => "it",
        "es" => "es",
        "in" => "in",
        "jp" => "jp",
        _ => "us",
    }
}

/// Audible first; Audnexus, Apple Books and Open Library when Audible has nothing (setting "ab_fallback").
pub struct Providers {
    pub client: Client,
    get: Box<JsonGetter>,
    get_text: Box<TextGetter>,
    pub fallbacks: Vec<&'static str>,
}

/// (name, seconds) of the tracks of a CD, in order.
type Tracks = Vec<(String, f64)>;

type TextGetter = dyn Fn(&str) -> Result<String> + Send + Sync;

fn provider_text(url: &str) -> Result<String> {
    let data = http_get(url, 20, 2, false, MAX_RESPONSE, Some(&host_ok))?;
    Ok(String::from_utf8_lossy(&data).into_owned())
}

impl Default for Providers {
    fn default() -> Self {
        Providers {
            client: Client::default(),
            get: Box::new(provider_json),
            get_text: Box::new(provider_text),
            fallbacks: vec![
                "audnexus",
                "apple",
                "openlibrary",
                "dnb",
                "applemusic",
                "penguin",
                "publishers",
            ],
        }
    }
}

impl Providers {
    /// Everything the sources that know ISBNs and barcodes have for one ISBN-13 (also the EAN on a CD): the German
    /// National Library (audio media), Apple Books, Apple Music (the CD's barcode), MusicBrainz (CDs by barcode)
    /// and Open Library. Each hit carries `isbn_hit` – it was found by the number, not by the title.
    pub fn by_isbn(&self, isbn13: &str, region: &str) -> (Vec<Value>, Vec<String>) {
        let mut found: Vec<Value> = Vec::new();
        let mut notes: Vec<String> = Vec::new();
        let country = itunes_country(region);
        let mut take = |name: &str, hits: Result<Vec<Value>>, found: &mut Vec<Value>| match hits {
            Ok(h) => {
                if !h.is_empty() {
                    notes.push(t(
                        "{n} Treffer bei {source} (ISBN)",
                        &[("n", &h.len().to_string()), ("source", name)],
                    ));
                }
                found.extend(h.into_iter().map(|mut b| {
                    b["isbn_hit"] = json!(true);
                    if s(&b, "isbn").is_empty() {
                        b["isbn"] = json!(isbn13);
                    }
                    b
                }));
            }
            Err(e) => notes.push(format!("{name}: {e}")),
        };
        if self.fallbacks.contains(&"dnb") {
            let params = [
                ("version", "1.1".to_string()),
                ("operation", "searchRetrieve".into()),
                ("query", format!("num={isbn13}")),
                ("recordSchema", "MARC21-xml".into()),
                ("maximumRecords", "5".into()),
            ];
            let hits = (self.get_text)(&format!("https://services.dnb.de/sru/dnb?{}", form(&params)))
                .and_then(|x| parse_dnb(&x));
            take("Deutsche Nationalbibliothek", hits, &mut found);
        }
        if self.fallbacks.contains(&"publishers") {
            // the publishers' own shops by the number – those of its language (the ISBN's registration group): a
            // page only for their own editions, so an unknown number costs a request or two and finds nothing
            for p in crate::publishers::ALL.iter().filter(|p| p.serves(isbn13)) {
                if let Some(b) = self.publisher_edition(p, isbn13) {
                    take(p.name, Ok(vec![b]), &mut found);
                }
            }
        }
        if self.fallbacks.contains(&"penguin") {
            // the publisher's shop knows only its own editions: an unknown number is a "not found" page, no error
            let url = crate::penguin::isbn_url(isbn13);
            if let Some(b) = (self.get_text)(&url)
                .ok()
                .and_then(|html| crate::penguin::parse_page(&html, &url))
            {
                take("Penguin", Ok(vec![b]), &mut found);
            }
        }
        if self.fallbacks.contains(&"apple") {
            let hits = (self.get)(&format!(
                "https://itunes.apple.com/lookup?isbn={isbn13}&country={country}"
            ))
            .map(|d| {
                d["results"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|r| !s(r, "collectionName").is_empty() || !s(r, "trackName").is_empty())
                    .map(|r| {
                        let mut r = r.clone();
                        if s(&r, "collectionName").is_empty() {
                            r["collectionName"] = r["trackName"].clone();
                        }
                        from_itunes(&r)
                    })
                    .collect()
            });
            take("Apple Books", hits, &mut found);
        }
        if self.fallbacks.contains(&"applemusic") {
            // the album and its tracks in one answer: the runtime is the sum of the tracks
            let hits = (self.get)(&format!(
                "https://itunes.apple.com/lookup?upc={isbn13}&entity=song&country={country}"
            ))
            .map(|d| {
                let all = d["results"].as_array().cloned().unwrap_or_default();
                let secs: f64 = all
                    .iter()
                    .filter(|r| r["wrapperType"] == "track")
                    .filter_map(|r| r["trackTimeMillis"].as_f64())
                    .sum::<f64>()
                    / 1000.0;
                all.iter()
                    .filter(|r| r["wrapperType"] == "collection" && !s(r, "collectionName").is_empty())
                    .map(|r| from_itunes_album(r, (secs / 60.0).round() as i64))
                    .collect()
            });
            take("Apple Music", hits, &mut found);
        }
        // MusicBrainz knows many audiobook CDs by their barcode; the runtime needs a second call (its tracks)
        let mb = (self.get)(&format!(
            "https://musicbrainz.org/ws/2/release/?query=barcode:{isbn13}&fmt=json&limit=3"
        ))
        .map(|d| {
            d["releases"]
                .as_array()
                .into_iter()
                .flatten()
                .take(2)
                .map(|r| {
                    let ms: f64 = (self.get)(&format!(
                        "https://musicbrainz.org/ws/2/release/{}?inc=recordings&fmt=json",
                        s(r, "id")
                    ))
                    .map(|full| {
                        full["media"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .flat_map(|m| m["tracks"].as_array().cloned().unwrap_or_default())
                            .filter_map(|tr| tr["length"].as_f64())
                            .sum()
                    })
                    .unwrap_or(0.0);
                    from_musicbrainz(r, (ms / 60000.0).round() as i64)
                })
                .collect()
        });
        take("MusicBrainz", mb, &mut found);
        if self.fallbacks.contains(&"openlibrary") {
            let params = [
                ("isbn", isbn13.to_string()),
                ("limit", "3".into()),
                (
                    "fields",
                    "key,title,subtitle,author_name,first_publish_year,cover_i,isbn".into(),
                ),
            ];
            let hits = (self.get)(&format!("https://openlibrary.org/search.json?{}", form(&params))).map(|d| {
                d["docs"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|x| !s(x, "title").is_empty())
                    .map(from_openlibrary)
                    .collect()
            });
            take("Open Library", hits, &mut found);
        }
        (found, notes)
    }

    fn apple(&self, hints: &Value, region: &str) -> Result<Vec<Value>> {
        let ta = [s(hints, "title"), first_author(s(hints, "author"))]
            .into_iter()
            .filter(|x| !x.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
        let term = if ta.is_empty() {
            s(hints, "query").to_string()
        } else {
            ta
        };
        if term.is_empty() {
            return Ok(Vec::new());
        }
        let params = [
            ("term", term),
            ("media", "audiobook".into()),
            ("country", itunes_country(region).into()),
            ("limit", "8".into()),
        ];
        let data = (self.get)(&format!("https://itunes.apple.com/search?{}", form(&params)))?;
        Ok(data["results"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|d| !s(d, "collectionName").is_empty())
            .map(from_itunes)
            .collect())
    }

    /// German National Library (SRU, MARC 21): audio media only – CDs that are not at Audible. Tries the words of
    /// the title with the author, then the title alone, then its first words; the first try with audio hits wins.
    fn dnb(&self, hints: &Value) -> Result<Vec<Value>> {
        let source = if s(hints, "title").is_empty() {
            s(hints, "query")
        } else {
            s(hints, "title")
        };
        let words = |text: &str| -> Vec<String> {
            let mut seen = Vec::new();
            for w in rx::findall(rx!(r"[\wäöüßÄÖÜ]+"), text) {
                let lw = w.to_lowercase();
                if lw.chars().count() >= 4 && !seen.contains(&lw) && !lw.chars().all(|c| c.is_ascii_digit()) {
                    seen.push(lw);
                }
            }
            seen
        };
        let title_words = words(source);
        if title_words.is_empty() {
            return Ok(Vec::new());
        }
        let author_words: Vec<String> = author_words(first_author(s(hints, "author")))
            .into_iter()
            .filter(|w| w.chars().count() >= 3)
            .collect();
        let mut tries: Vec<Vec<String>> = vec![];
        let t5: Vec<String> = title_words.iter().take(5).cloned().collect();
        if !author_words.is_empty() {
            tries.push(t5.iter().cloned().chain(author_words.last().cloned()).collect());
        }
        tries.push(t5);
        tries.push(title_words.iter().take(3).cloned().collect());
        tries.dedup();
        for terms in tries {
            let query = terms
                .iter()
                .map(|w| format!("WOE={w}"))
                .collect::<Vec<_>>()
                .join(" and ");
            let params = [
                ("version", "1.1".to_string()),
                ("operation", "searchRetrieve".into()),
                ("query", query),
                ("recordSchema", "MARC21-xml".into()),
                ("maximumRecords", "40".into()),
            ];
            let xml = (self.get_text)(&format!("https://services.dnb.de/sru/dnb?{}", form(&params)))?;
            let mut hits = parse_dnb(&xml)?;
            if !hits.is_empty() {
                self.dnb_copy_covers(&mut hits);
                return Ok(hits);
            }
        }
        Ok(Vec::new())
    }

    /// A digital copy without an ISBN (no cover from the book trade's service): the ISBN and cover of the CD it was
    /// copied from, one request for each (the first few).
    fn dnb_copy_covers(&self, hits: &mut [Value]) {
        for b in hits
            .iter_mut()
            .filter(|b| b["cover_url"].is_null() && !s(b, "dnb_copy_of").is_empty())
            .take(3)
        {
            let params = [
                ("version", "1.1".to_string()),
                ("operation", "searchRetrieve".into()),
                ("query", format!("idn={}", s(b, "dnb_copy_of"))),
                ("recordSchema", "MARC21-xml".into()),
                ("maximumRecords", "1".into()),
            ];
            let Ok(orig) = (self.get_text)(&format!("https://services.dnb.de/sru/dnb?{}", form(&params)))
                .and_then(|x| parse_dnb(&x))
            else {
                continue;
            };
            if let Some(o) = orig.first().filter(|o| !o["cover_url"].is_null()) {
                b["cover_url"] = o["cover_url"].clone();
                if b["isbn"].is_null() {
                    b["isbn"] = o["isbn"].clone();
                }
            }
        }
    }

    /// penguin.de (der Hörverlag, Random House Audio …): the shop's search with title and author, then title alone;
    /// the first few audio editions, each from its product page (cover, series volume, runtime, narrators).
    fn penguin(&self, hints: &Value) -> Result<Vec<Value>> {
        let title = if s(hints, "title").is_empty() {
            s(hints, "query")
        } else {
            s(hints, "title")
        };
        let title_words: Vec<String> = rx::findall(rx!(r"[\wäöüßÄÖÜ]+"), title)
            .into_iter()
            .filter(|w| w.chars().count() >= 2)
            .take(8)
            .collect();
        if title_words.is_empty() {
            return Ok(Vec::new());
        }
        let surname = author_words(first_author(s(hints, "author"))).into_iter().last();
        let mut queries = vec![title_words.join(" ")];
        if let Some(name) = surname {
            queries.insert(
                0,
                format!(
                    "{} {name}",
                    title_words.iter().take(5).cloned().collect::<Vec<_>>().join(" ")
                ),
            );
        }
        let mut links: Vec<String> = Vec::new();
        for q in queries {
            links = crate::penguin::audio_links(&(self.get_text)(&crate::penguin::search_url(&q))?);
            if !links.is_empty() {
                break;
            }
        }
        Ok(links
            .iter()
            .take(4)
            .filter_map(|url| {
                let html = (self.get_text)(url).ok()?;
                crate::penguin::parse_page(&html, url)
            })
            .collect())
    }

    /// The audio book publishers' own shops (Der Audio Verlag, Hörbuch Hamburg, Penguin Random House): their search with the title's
    /// words, the first few product pages whose address holds the title.
    fn publishers(&self, hints: &Value) -> Vec<(&'static str, Result<Vec<Value>>)> {
        let title = if s(hints, "title").is_empty() {
            s(hints, "query")
        } else {
            s(hints, "title")
        };
        let words: Vec<String> = rx::findall(rx!(r"[\wäöüßÄÖÜ]+"), title)
            .into_iter()
            .filter(|w| w.chars().count() >= 2)
            .take(6)
            .collect();
        if words.is_empty() {
            return Vec::new();
        }
        let mut out = Vec::new();
        for p in crate::publishers::ALL.iter() {
            let Some(url) = p.search_url(&words.join(" ")) else {
                continue;
            };
            let hits = (self.get_text)(&url).map(|html| {
                p.links(&html, &words)
                    .iter()
                    .take(3)
                    .filter_map(|u| crate::publishers::parse_page(&(self.get_text)(u).ok()?, u, p))
                    .collect()
            });
            out.push((p.name, hits));
        }
        out
    }

    /// The publisher's own page of one edition (by its ISBN: the address, else the shop's search for the number).
    fn publisher_edition(&self, p: &crate::publishers::Publisher, isbn13: &str) -> Option<Value> {
        let url = match p.isbn_url(isbn13) {
            Some(u) => u,
            None => {
                let html = (self.get_text)(&p.search_url(isbn13)?).ok()?;
                // a search for the number may land on the product page itself (Penguin Random House)
                if let Some(b) = crate::publishers::parse_page(&html, "", p).filter(|b| s(b, "isbn") == isbn13) {
                    return Some(b);
                }
                p.link_of(&html, isbn13)?
            }
        };
        crate::publishers::parse_page(&(self.get_text)(&url).ok()?, &url, p).filter(|b| s(b, "isbn") == isbn13)
    }

    /// Library records whose publisher has its own shop (Argon, Der Audio Verlag, Hörbuch Hamburg): that shop's
    /// page of the same ISBN – cover, runtime and narrators the library often lacks.
    fn publisher_editions(&self, found: &[Value]) -> Vec<Value> {
        if !self.fallbacks.contains(&"publishers") {
            return Vec::new();
        }
        let mut seen: Vec<String> = Vec::new();
        let mut out = Vec::new();
        for b in found.iter().filter(|b| s(b, "source") == "dnb") {
            let isbn = s(b, "isbn");
            let Some(p) = crate::publishers::of_name(s(b, "publisher")) else {
                continue;
            };
            if isbn.len() != 13 || seen.iter().any(|x| x == isbn) || seen.len() >= 3 {
                continue;
            }
            seen.push(isbn.to_string());
            out.extend(self.publisher_edition(p, isbn));
        }
        out
    }

    /// Apple Music albums for CDs that are no audiobook anywhere: the first few hits, each with the sum of its
    /// track lengths (one more request per album) – so the runtime can be compared with the files.
    fn apple_albums(&self, hints: &Value, region: &str) -> Result<Vec<Value>> {
        Ok(self
            .apple_albums_with_tracks(hints, region)?
            .into_iter()
            .map(|(d, tracks)| {
                let secs: f64 = tracks.iter().map(|(_, s)| s).sum();
                from_itunes_album(&d, (secs / 60.0).round() as i64)
            })
            .collect())
    }

    /// The track lists of the first few Apple Music albums for a title: (name, seconds) in disc and track order –
    /// for CD works, whose track names are the chapter names when count and starts fit the files.
    pub fn cd_tracklists(&self, hints: &Value, region: &str) -> Result<Vec<Tracks>> {
        Ok(self
            .apple_albums_with_tracks(hints, region)?
            .into_iter()
            .map(|(_, t)| t)
            .collect())
    }

    /// Album hits (iTunes search, music) each with its tracks (one lookup per album).
    fn apple_albums_with_tracks(&self, hints: &Value, region: &str) -> Result<Vec<(Value, Tracks)>> {
        let ta = [s(hints, "title"), first_author(s(hints, "author"))]
            .into_iter()
            .filter(|x| !x.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
        let term = if ta.is_empty() {
            s(hints, "query").to_string()
        } else {
            ta
        };
        if term.is_empty() {
            return Ok(Vec::new());
        }
        let country = itunes_country(region);
        let params = [
            ("term", term),
            ("media", "music".into()),
            ("entity", "album".into()),
            ("country", country.into()),
            ("limit", "6".into()),
        ];
        let data = (self.get)(&format!("https://itunes.apple.com/search?{}", form(&params)))?;
        let mut out = Vec::new();
        for d in data["results"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|d| !s(d, "collectionName").is_empty())
            .take(3)
        {
            let id = text_of(&d["collectionId"]);
            let mut tracks: Vec<(i64, i64, String, f64)> = (self.get)(&format!(
                "https://itunes.apple.com/lookup?id={id}&entity=song&country={country}"
            ))
            .map(|l| {
                l["results"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|r| r["wrapperType"] == "track")
                    .filter_map(|r| {
                        Some((
                            r["discNumber"].as_i64().unwrap_or(1),
                            r["trackNumber"].as_i64().unwrap_or(0),
                            s(r, "trackName").trim().to_string(),
                            r["trackTimeMillis"].as_f64()? / 1000.0,
                        ))
                    })
                    .collect()
            })
            .unwrap_or_default();
            tracks.sort_by_key(|(disc, no, _, _)| (*disc, *no));
            out.push((d.clone(), tracks.into_iter().map(|(_, _, n, s)| (n, s)).collect()));
        }
        Ok(out)
    }

    fn openlibrary(&self, hints: &Value) -> Result<Vec<Value>> {
        let mut params = vec![
            ("limit", "5".to_string()),
            (
                "fields",
                "key,title,subtitle,author_name,first_publish_year,cover_i,isbn".into(),
            ),
        ];
        if !s(hints, "title").is_empty() {
            params.push(("title", s(hints, "title").into()));
            if !s(hints, "author").is_empty() {
                params.push(("author", first_author(s(hints, "author")).into()));
            }
        } else if !s(hints, "query").is_empty() {
            params.push(("q", s(hints, "query").into()));
        } else {
            return Ok(Vec::new());
        }
        let data = (self.get)(&format!("https://openlibrary.org/search.json?{}", form(&params)))?;
        Ok(data["docs"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|d| !s(d, "title").is_empty())
            .map(from_openlibrary)
            .collect())
    }

    /// (ranked candidates, notes for the job log, Audible failed)
    pub fn lookup_full(&self, hints: &Value, region: &str, enabled: bool) -> (Vec<Value>, Vec<String>, bool) {
        // an ISBN (also an ISBN-10 in the ASIN field, the EAN of a CD): the sources that know the number first – a hit
        // there is that very book, whatever the title search says
        if let Some(isbn13) =
            crate::isbn::find_in(&[s(hints, "isbn")]).or_else(|| crate::isbn::in_asin(s(hints, "asin")))
            && enabled
        {
            let (hits, mut notes) = self.by_isbn(&isbn13, region);
            let mut plain = hints.clone();
            if crate::isbn::in_asin(s(hints, "asin")).is_some() {
                plain["asin"] = Value::Null; // not an Audible ASIN: Audible is searched by title
            }
            let (others, more, failed) = self.lookup_full_titles(&plain, region, enabled);
            notes.extend(more);
            if hits.is_empty() {
                return (others, notes, failed);
            }
            let mut all = hits;
            all.extend(others);
            return (rank_with_isbn(&all, hints), notes, false);
        }
        self.lookup_full_titles(hints, region, enabled)
    }

    /// The lookup by title, author and length (Audible first, the other sources when Audible has nothing convincing).
    fn lookup_full_titles(&self, hints: &Value, region: &str, enabled: bool) -> (Vec<Value>, Vec<String>, bool) {
        let mut notes = Vec::new();
        let (ranked, failed) = match lookup(&self.client, hints, region, 10) {
            Ok(r) => (r, false),
            Err(e) => {
                notes.push(if e.0.starts_with("Audible") {
                    e.0
                } else {
                    t("Audible nicht erreichbar: {error}", &[("error", &e.0)])
                });
                (Vec::new(), true)
            }
        };
        if !enabled {
            return (ranked, notes, failed);
        }
        // Audible has a convincing match: done. Nothing, or only weak hits (the work may exist only as a CD):
        // the other sources are asked too and their candidates are ranked together with Audible's.
        let confident = best_match(&ranked, WEAK_MATCH).is_some();
        if confident {
            return (ranked, notes, failed);
        }
        let mut found: Vec<Value> = Vec::new();
        if ranked.is_empty() {
            if failed && !s(hints, "asin").is_empty() && self.fallbacks.contains(&"audnexus") {
                match (self.get)(&format!(
                    "https://api.audnex.us/books/{}?region={region}",
                    s(hints, "asin")
                )) {
                    Ok(d) => {
                        found.push(from_audnexus(&d, region));
                        notes.push(t("Daten von Audnexus (Audible-Spiegel)", &[]));
                    }
                    Err(e) => notes.push(format!("Audnexus: {e}")),
                }
            }
            if found.is_empty() {
                for (name, key) in [("Apple Books", "apple"), ("Open Library", "openlibrary")] {
                    if !self.fallbacks.contains(&key) {
                        continue;
                    }
                    let hits = if key == "apple" {
                        self.apple(hints, region)
                    } else {
                        self.openlibrary(hints)
                    };
                    match hits {
                        Err(e) => notes.push(format!("{name}: {e}")),
                        Ok(h) => {
                            if !h.is_empty() {
                                notes.push(t(
                                    "{n} Treffer bei {source}",
                                    &[("n", &h.len().to_string()), ("source", name)],
                                ));
                            }
                            found.extend(h);
                        }
                    }
                }
            }
        }
        if self.fallbacks.contains(&"dnb") {
            match self.dnb(hints) {
                Err(e) => notes.push(format!("Deutsche Nationalbibliothek: {e}")),
                Ok(h) => {
                    if !h.is_empty() {
                        notes.push(t(
                            "{n} Treffer bei {source}",
                            &[("n", &h.len().to_string()), ("source", "Deutsche Nationalbibliothek")],
                        ));
                    }
                    found.extend(h);
                }
            }
        }
        if self.fallbacks.contains(&"penguin") {
            match self.penguin(hints) {
                Err(e) => notes.push(format!("Penguin: {e}")),
                Ok(h) => {
                    if !h.is_empty() {
                        notes.push(t(
                            "{n} Treffer bei {source}",
                            &[("n", &h.len().to_string()), ("source", "Penguin")],
                        ));
                    }
                    found.extend(h);
                }
            }
        }
        if self.fallbacks.contains(&"publishers") {
            let mut hits = self.publisher_editions(&found);
            for (name, h) in self.publishers(hints) {
                match h {
                    Err(e) => notes.push(format!("{name}: {e}")),
                    Ok(h) => hits.extend(h),
                }
            }
            let mut urls: Vec<String> = Vec::new();
            hits.retain(|b| {
                let new = !urls.iter().any(|u| u == s(b, "url"));
                urls.push(s(b, "url").to_string());
                new
            });
            for p in crate::publishers::ALL.iter() {
                let n = hits.iter().filter(|b| s(b, "source") == p.key).count();
                if n > 0 {
                    notes.push(t(
                        "{n} Treffer bei {source}",
                        &[("n", &n.to_string()), ("source", p.name)],
                    ));
                }
            }
            found.extend(hits);
        }
        if self.fallbacks.contains(&"applemusic") {
            match self.apple_albums(hints, region) {
                Err(e) => notes.push(format!("Apple Music: {e}")),
                Ok(h) => {
                    if !h.is_empty() {
                        notes.push(t(
                            "{n} Treffer bei {source}",
                            &[("n", &h.len().to_string()), ("source", "Apple Music")],
                        ));
                    }
                    found.extend(h);
                }
            }
        }
        let mut all = ranked;
        all.extend(found);
        (rank(&all, hints), notes, failed)
    }

    pub fn lookup(&self, hints: &Value, region: &str, enabled: bool) -> (Vec<Value>, Vec<String>) {
        let (r, n, _) = self.lookup_full(hints, region, enabled);
        (r, n)
    }

    /// Manual search in the review: Audible errors are reported, the other shops fill gaps.
    pub fn search(&self, hints: &Value, region: &str, enabled: bool) -> Result<Vec<Value>> {
        let (ranked, notes, failed) = self.lookup_full(hints, region, enabled);
        if ranked.is_empty() && failed {
            return err(notes.first().cloned().unwrap_or_default());
        }
        Ok(ranked)
    }
}

/// Automatic acceptance only for Audible data (runtime and narrators known).
pub fn auto_match(ranked: &[Value], threshold: f64) -> Option<Value> {
    let only: Vec<Value> = ranked
        .iter()
        .filter(|b| AUTO_SOURCES.contains(&s(b, "source")))
        .cloned()
        .collect();
    if let Some(b) = best_match(&only, threshold) {
        return Some(b);
    }
    // A CD from the German National Library has runtime and often narrators too, an album on Apple Music the length
    // of its tracks, the publisher's own page (penguin.de, Argon, Der Audio Verlag, Hörbuch Hamburg) both: only when title, author and runtime all fit closely and nothing from Audible competes
    let top = ranked.first()?;
    let m = &top["match"];
    let strict = (matches!(s(top, "source"), "dnb" | "applemusic" | "penguin")
        || crate::publishers::by_key(s(top, "source")).is_some())
        && m["title"].as_f64().unwrap_or(0.0) >= 0.9
        && m["author"].as_f64().unwrap_or(0.0) >= 0.8
        && m["duration"].as_f64().unwrap_or(0.0) >= 0.95;
    if strict { best_match(ranked, threshold) } else { None }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_refused_connection_is_not_asked_again_and_again() {
        // no internet (a dead proxy): every source answers "refused" at once – waiting between tries only adds up
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let start = std::time::Instant::now();
        let r = super::http_get(
            &format!("http://127.0.0.1:{port}/"),
            3,
            3,
            true,
            super::MAX_RESPONSE,
            None,
        );
        assert!(r.is_err());
        assert!(
            start.elapsed() < std::time::Duration::from_secs(2),
            "{:?}",
            start.elapsed()
        );
    }

    #[test]
    fn a_coverless_candidate_borrows_the_cover_of_the_same_work() {
        let c = |title: &str, authors: &[&str], cover: Option<&str>| json!({"title": title, "authors": authors, "cover_url": cover});
        let mut cands = vec![
            c("Das Schweigen des Wassers – Kriminalroman", &["Susanne Tägder"], None),
            c(
                "Das Schweigen des Wassers",
                &["Susanne Tägder"],
                Some("https://img/x.jpg"),
            ),
            c("Der Weg des Wassers", &["Norman Brenner"], Some("https://img/y.jpg")),
            c("Die Geschichte des Wassers", &["Maja Lunde"], None),
        ];
        share_covers(&mut cands);
        assert_eq!(cands[0]["cover_url"], "https://img/x.jpg");
        assert_eq!(cands[0]["cover_borrowed"], true);
        assert!(cands[3]["cover_url"].is_null()); // another work: nothing to borrow
        // another volume is another cover; without a volume only when there is just one
        let mut parts = vec![
            c(
                "Jahrhundertstimmen – deutsche Geschichte in über 200 Originalaufnahmen",
                &["Hans Sarkowicz"],
                None,
            ),
            c(
                "Jahrhundertstimmen [Teil 1].: deutsche Geschichte in über 200 Originalaufnahmen",
                &["Hans Sarkowicz"],
                Some("https://img/1.jpg"),
            ),
            c(
                "Jahrhundertstimmen Teil 2: deutsche Geschichte in über 400 Originalaufnahmen",
                &["Hans Sarkowicz"],
                Some("https://img/2.jpg"),
            ),
            c("Jahrhundertstimmen Teil 2", &["Hans Sarkowicz"], None),
            c("Jahrhundertstimmen", &["Hans Sarkowicz"], None),
        ];
        share_covers(&mut parts);
        // "über 200" is part 1 ("über 400" is part 2)
        assert_eq!(parts[0]["cover_url"], "https://img/1.jpg");
        assert_eq!(parts[3]["cover_url"], "https://img/2.jpg");
        // just the series name: which part? none
        assert!(parts[4]["cover_url"].is_null());
    }

    #[test]
    fn one_genre_for_one_thriller() {
        let l = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        let thriller = l(&[
            "Literatur & Belletristik",
            "Action & Abenteuer",
            "Krimis & Thriller",
            "Thriller",
        ]);
        assert_eq!(super::ladder_genre(&thriller), "Krimis & Thriller");
        assert_eq!(
            super::ladder_genre(&l(&["Krimis & Thriller", "Thriller"])),
            "Krimis & Thriller"
        );
        assert_eq!(
            super::ladder_genre(&l(&["Literatur & Belletristik", "Horror"])),
            "Literatur & Belletristik"
        );
        assert_eq!(super::canonical_genre("Children's Audiobooks"), "Kinder-Hörbücher");
    }

    #[test]
    fn tidy_titles() {
        assert_eq!(super::tidy_title("VIEWS (Ungekürzt)"), "VIEWS");
        assert_eq!(super::tidy_title("Messer (Ein Harry-Hole-Krimi 14)"), "Messer");
        assert_eq!(super::tidy_title("Reihe [German Edition] 1"), "Reihe");
        assert_eq!(super::tidy_title("Yoko (German Edition)"), "Yoko");
        assert_eq!(super::tidy_title("Engel Aus Eis (Abook)"), "Engel Aus Eis");
        assert_eq!(
            super::tidy_title("Deep Sleep: Staffel 2 (Original Podcast)"),
            "Deep Sleep: Staffel 2"
        );
        assert_eq!(
            super::tidy_title("Kleine Schritte (Audible Original Podcast)"),
            "Kleine Schritte"
        );
        assert_eq!(super::tidy_title("Der Insasse (Deutsche Ausgabe)"), "Der Insasse");
        assert_eq!(
            super::tidy_title("Harry Potter and the Sorcerer's Stone (Full-Cast Edition)"),
            "Harry Potter and the Sorcerer's Stone (Full-Cast Edition)"
        );
        assert_eq!(super::tidy_title("Der Schimmelreiter"), "Der Schimmelreiter");
        // the original title behind the German one
        assert_eq!(
            super::tidy_title("Das Café am Rande der Welt [The Cafe on the Edge of the World]"),
            "Das Café am Rande der Welt"
        );
        assert_eq!(
            super::tidy_title("Ergreife mich [Take Me: The Complete Trilogy]"),
            "Ergreife mich"
        );
        assert_eq!(super::tidy_title("Tintenwelt [Hörspiele]"), "Tintenwelt [Hörspiele]");
        assert_eq!(super::tidy_title("[The Wall]"), "[The Wall]");
    }

    const DNB_XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<searchRetrieveResponse xmlns="http://www.loc.gov/zing/srw/"><numberOfRecords>3</numberOfRecords><records>
<record><recordData><record xmlns="http://www.loc.gov/MARC21/slim">
<controlfield tag="001">1234567890</controlfield>
<datafield tag="245" ind1="1" ind2="0"><subfield code="a">Ich arbeite in einem Irrenhaus</subfield><subfield code="b">vom ganz normalen Büroalltag</subfield><subfield code="c">Martin Wehrle. Hörbuchbearb.: Anne Büntig. Mit den Stimmen von Matthias Keller</subfield></datafield>
<datafield tag="264" ind1=" " ind2="1"><subfield code="a">Leipzig</subfield><subfield code="b">Deutsche Nationalbibliothek</subfield><subfield code="c">2021</subfield></datafield>
<datafield tag="300" ind1=" " ind2=" "><subfield code="a">1 Online-Ressource (1 CD (70 Min.))</subfield></datafield>
<datafield tag="336" ind1=" " ind2=" "><subfield code="a">gesprochenes Wort</subfield><subfield code="b">spw</subfield></datafield>
</record></recordData></record>
<record><recordData><record xmlns="http://www.loc.gov/MARC21/slim">
<controlfield tag="001">1234567891</controlfield>
<datafield tag="245" ind1="1" ind2="0"><subfield code="a">Ich arbeite in einem Irrenhaus</subfield><subfield code="c">Martin Wehrle. Hörbuchbearb.: Anne Büntig</subfield></datafield>
<datafield tag="300" ind1=" " ind2=" "><subfield code="a">Online-Ressource</subfield></datafield>
<datafield tag="336" ind1=" " ind2=" "><subfield code="a">gesprochenes Wort</subfield><subfield code="b">spw</subfield></datafield>
</record></recordData></record>
<record><recordData><record xmlns="http://www.loc.gov/MARC21/slim">
<controlfield tag="001">9999999999</controlfield>
<datafield tag="100" ind1="1" ind2=" "><subfield code="a">Wehrle, Martin</subfield><subfield code="4">aut</subfield></datafield>
<datafield tag="245" ind1="1" ind2="0"><subfield code="a">Ich arbeite in einem Irrenhaus</subfield></datafield>
<datafield tag="300" ind1=" " ind2=" "><subfield code="a">287 Seiten</subfield></datafield>
<datafield tag="336" ind1=" " ind2=" "><subfield code="a">Text</subfield><subfield code="b">txt</subfield></datafield>
</record></recordData></record>
</records></searchRetrieveResponse>"#;

    fn dnb_record(idn: &str, inner: &str) -> String {
        format!(
            r#"<record><recordData><record xmlns="http://www.loc.gov/MARC21/slim"><controlfield tag="001">{idn}</controlfield>
<datafield tag="336" ind1=" " ind2=" "><subfield code="a">gesprochenes Wort</subfield><subfield code="b">spw</subfield></datafield>{inner}</record></recordData></record>"#
        )
    }

    fn dnb_answer(records: &[String]) -> String {
        format!(
            r#"<?xml version="1.0" encoding="UTF-8"?><searchRetrieveResponse xmlns="http://www.loc.gov/zing/srw/"><records>{}</records></searchRetrieveResponse>"#,
            records.concat()
        )
    }

    #[test]
    fn a_statement_of_responsibility_gives_persons_as_authors() {
        let record = |resp: &str| {
            let inner = format!(
                r#"<datafield tag="245" ind1="1" ind2="0"><subfield code="a">Das Buch der Unruhe</subfield><subfield code="c">{resp}</subfield></datafield>"#
            );
            parse_dnb(&dnb_answer(&[dnb_record("1", &inner)])).unwrap().remove(0)["authors"].clone()
        };
        assert_eq!(
            record("von Fernando Pessoa. Sprecher: Udo Samel"),
            json!(["Fernando Pessoa"])
        );
        // a broadcaster produced it, it did not write it
        assert_eq!(record("rbb, Rundfunk Berlin-Brandenburg"), json!([]));
        assert_eq!(
            record("rbb, Rundfunk Berlin-Brandenburg ; von Fernando Pessoa"),
            json!(["Fernando Pessoa"])
        );
        assert_eq!(record("Deutschlandfunk Kultur. Fernando Pessoa"), json!([]));
        assert_eq!(record("Cornelia Funke"), json!(["Cornelia Funke"]));
    }

    #[test]
    fn the_publishers_own_pages_add_cover_and_runtime() {
        let cd = dnb_record(
            "1361234567",
            r#"<datafield tag="245" ind1="1" ind2="0"><subfield code="a">Thomas-Mann-Box</subfield></datafield>
<datafield tag="100" ind1="1" ind2=" "><subfield code="a">Mann, Thomas</subfield><subfield code="4">aut</subfield></datafield>
<datafield tag="020" ind1=" " ind2=" "><subfield code="a">9783732410248</subfield></datafield>
<datafield tag="264" ind1=" " ind2="1"><subfield code="b">Argon Verlag</subfield></datafield>"#,
        );
        let answer = dnb_answer(&[cd]);
        let asked = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let log = asked.clone();
        let providers = Providers {
            client: Client::new(Box::new(|_| Ok(json!({"products": []})))),
            get: Box::new(|_| err("offline".into())),
            get_text: Box::new(move |url| {
                log.lock().unwrap().push(url.to_string());
                if url.contains("services.dnb.de") {
                    return Ok(answer.clone());
                }
                if url == "https://www.argon-verlag.de/hoerbuch/x-9783732410248" {
                    return Ok(r#"<script type="application/ld+json">{"@type":"Audiobook","name":"Thomas-Mann-Box","author":"Thomas Mann","image":"https://cdn.holtzbrinck-buchverlage.de/argon/x.png?width=520"}</script>
<li>Laufzeit: 60 Stunden 0 Minuten</li><li>ISBN: 978-3-7324-1024-8</li>"#
                        .to_string());
                }
                if url.starts_with("https://der-audio-verlag.de/?s=") {
                    return Ok(r#"<a href="https://der-audio-verlag.de/hoerbuecher/thomas-mann-box-mann-thomas-978-3-7424-0000-1/">x</a>
<a href="https://der-audio-verlag.de/hoerbuecher/die-jahre-ernaux-annie-978-3-7424-1032-0/">y</a>"#
                        .to_string());
                }
                if url.contains("/hoerbuecher/thomas-mann-box") {
                    return Ok(r#"<meta property="og:title" content="Thomas-Mann-Box – Thomas Mann – Lesung mit Gert Westphal – Hörbuch – Der Audio Verlag">
<span class="detail-facts__duration">12</span><span class="detail-facts__duration-unit">H</span>"#
                        .to_string());
                }
                Ok("<html></html>".to_string())
            }),
            fallbacks: vec!["dnb", "publishers"],
        };
        let hints = json!({"title": "Thomas-Mann-Box", "author": "Thomas Mann", "duration": 216000.0});
        let (ranked, notes) = providers.lookup(&hints, "de", true);
        let argon = ranked.iter().find(|b| s(b, "source") == "argon").expect("Argon's page");
        assert_eq!(argon["runtime_min"], 3600);
        assert!(s(argon, "cover_url").contains("width=1200"));
        let dav = ranked
            .iter()
            .find(|b| s(b, "source") == "dav")
            .expect("Der Audio Verlag's page");
        assert_eq!(
            (dav["runtime_min"].as_i64(), dav["narrators"].clone()),
            (Some(720), json!(["Gert Westphal"]))
        );
        // the runtime fits: Argon's edition is first and taken like a CD from the library
        assert_eq!(s(&ranked[0], "source"), "argon", "{ranked:?} {notes:?}");
        assert!(notes.iter().any(|n| n.contains("Argon")), "{notes:?}");
        // what the search showed besides was not opened
        assert!(!asked.lock().unwrap().iter().any(|u| u.contains("die-jahre")));
        assert!(auto_match(&ranked, 0.8).is_some());
        // by the number alone: the publishers are asked directly, also when the library does not know it
        let (hits, _) = providers.by_isbn("9783732410248", "de");
        assert!(
            hits.iter().any(|b| s(b, "source") == "argon" && b["isbn_hit"] == true),
            "{hits:?}"
        );
    }

    #[test]
    fn a_digital_copy_in_the_library_gets_the_cover_of_its_cd() {
        let cd = dnb_record(
            "1230763422",
            r#"<datafield tag="245" ind1="1" ind2="0"><subfield code="a">Jahrhundertstimmen</subfield><subfield code="n">[Teil 1].</subfield><subfield code="p">1900-1945 : deutsche Geschichte in über 200 Originalaufnahmen / Hans Sarkowicz (Hg.)</subfield></datafield>
<datafield tag="020" ind1=" " ind2=" "><subfield code="a">9783844515183</subfield></datafield>
<datafield tag="300" ind1=" " ind2=" "><subfield code="a">3 CDs</subfield></datafield>"#,
        );
        let copy = dnb_record(
            "126444494X",
            r#"<datafield tag="245" ind1="1" ind2="0"><subfield code="a">Jahrhundertstimmen</subfield><subfield code="p">1900-1945</subfield></datafield>
<datafield tag="300" ind1=" " ind2=" "><subfield code="a">1 Online-Ressource (3 CDs, circa 1440 min)</subfield></datafield>
<datafield tag="775" ind1="0" ind2="8"><subfield code="i">Digitale Übertragung von</subfield><subfield code="w">(DE-101)1230763422</subfield></datafield>
<datafield tag="787" ind1="0" ind2="8"><subfield code="i">In Beziehung stehende Ressource</subfield><subfield code="z">9783844523263</subfield></datafield>"#,
        );
        // both in one answer: one candidate, the CD's ISBN and cover with the copy's runtime
        let both = parse_dnb(&dnb_answer(&[copy.clone(), cd.clone()])).unwrap();
        assert_eq!(both.len(), 1, "{both:?}");
        assert_eq!(s(&both[0], "isbn"), "9783844515183");
        assert!(s(&both[0], "cover_url").ends_with("isbn=9783844515183"));
        assert_eq!(both[0]["runtime_min"].as_i64(), Some(1440));
        // only the copy found: the CD's record is asked for by its number
        let asked = std::sync::Arc::new(Mutex::new(Vec::<String>::new()));
        let log = asked.clone();
        let (only_copy, only_cd) = (dnb_answer(&[copy]), dnb_answer(&[cd]));
        let providers = Providers {
            client: Client::new(Box::new(|_| Ok(json!({"products": []})))),
            get: Box::new(|_| err("offline".into())),
            get_text: Box::new(move |url| {
                log.lock().unwrap().push(url.to_string());
                Ok(if url.contains("idn%3D1230763422") {
                    only_cd.clone()
                } else {
                    only_copy.clone()
                })
            }),
            fallbacks: vec!["dnb"],
        };
        let hits = providers
            .dnb(&json!({"title": "Jahrhundertstimmen 1900-1945"}))
            .unwrap();
        assert_eq!(hits.len(), 1);
        assert!(s(&hits[0], "cover_url").ends_with("isbn=9783844515183"), "{hits:?}");
        // a related resource ("In Beziehung stehende Ressource", here another part) lends nothing
        assert!(!asked.lock().unwrap().iter().any(|u| u.contains("9783844523263")));
    }

    #[test]
    fn apple_music_albums_come_with_cover_and_summed_runtime() {
        let providers = Providers {
            client: Client::new(Box::new(|_| Ok(json!({"products": []})))),
            get: Box::new(|url| {
                if url.contains("/lookup?") {
                    Ok(json!({"results": [
                        {"wrapperType": "collection"},
                        {"wrapperType": "track", "trackTimeMillis": 1_900_000},
                        {"wrapperType": "track", "trackTimeMillis": 1_880_000}]}))
                } else {
                    assert!(url.contains("entity=album") && url.contains("media=music"), "{url}");
                    Ok(
                        json!({"results": [{"collectionId": 42, "collectionName": "Rilke Projekt - Überfließende Himmel",
                        "artistName": "Schönherz & Fleer", "releaseDate": "2004-01-01T08:00:00Z", "primaryGenreName": "Klassik",
                        "artworkUrl100": "https://is1-ssl.mzstatic.com/image/thumb/x/100x100bb.jpg",
                        "collectionViewUrl": "https://music.apple.com/de/album/x/42?uo=4"}]}),
                    )
                }
            }),
            get_text: Box::new(|_| Ok("<x/>".to_string())),
            fallbacks: vec!["applemusic"],
        };
        let hints = json!({"title": "Überfließende Himmel", "author": "Rilke Projekt", "duration": 3780.0});
        let (ranked, _) = providers.lookup(&hints, "de", true);
        let b = &ranked[0];
        assert_eq!((s(b, "source"), b["runtime_min"].as_i64()), ("applemusic", Some(63)));
        assert!(s(b, "cover_url").ends_with("/1400x1400bb.jpg"), "{}", s(b, "cover_url"));
        assert_eq!(b["match"]["duration"].as_f64(), Some(1.0));
    }

    /// A CD known by its ISBN (here an ISBN-10 in the ASIN field): the sources that know the number are asked, the
    /// title search of Audible finds something else – the hit by number wins, and only when its title fits.
    #[test]
    fn a_book_with_an_isbn_is_found_by_the_number() {
        let asked = std::sync::Arc::new(Mutex::new(Vec::<String>::new()));
        let log = asked.clone();
        let providers = Providers {
            client: Client::new(Box::new(|url| {
                assert!(
                    !url.contains("/products/3866100981"),
                    "no Audible product call for an ISBN: {url}"
                );
                Ok(
                    json!({"products": [{"asin": "B0OTHER001", "title": "Weltgeschichte in 90 Minuten", "authors": [{"name": "Jemand"}],
                                        "language": "german", "runtime_length_min": 90}]}),
                )
            })),
            get: Box::new(move |url| {
                log.lock().unwrap().push(url.to_string());
                if url.contains("musicbrainz.org/ws/2/release/?query=barcode:9783866100985") {
                    Ok(
                        json!({"releases": [{"id": "mb-1", "title": "Eine kurze Weltgeschichte für junge Leser",
                        "artist-credit": [{"name": "Ernst H. Gombrich"}], "date": "2005", "barcode": "9783866100985",
                        "label-info": [{"label": {"name": "Hörverlag"}}]}]}),
                    )
                } else if url.contains("musicbrainz.org/ws/2/release/mb-1") {
                    Ok(json!({"media": [{"tracks": [{"length": 3_600_000}, {"length": 1_800_000}]}]}))
                } else {
                    Ok(json!({"results": [], "docs": []}))
                }
            }),
            get_text: Box::new(|_| Ok("<x/>".to_string())),
            fallbacks: vec!["apple", "applemusic", "openlibrary"],
        };
        let hints = json!({"title": "Eine kurze Weltgeschichte für junge Leser", "author": "Gombrich", "asin": "3866100981",
                           "duration": 5400.0});
        let (ranked, notes) = providers.lookup(&hints, "de", true);
        let top = &ranked[0];
        assert_eq!(s(top, "source"), "musicbrainz", "{notes:?}");
        assert_eq!(top["match"]["isbn"], json!(true));
        assert_eq!(
            (top["runtime_min"].as_i64(), s(top, "publisher")),
            (Some(90), "Hörverlag")
        );
        assert!(crate::enrich::sure(top));
        // the number was asked where numbers are known: Apple (book and CD barcode), MusicBrainz, Open Library
        let asked = asked.lock().unwrap();
        assert!(asked.iter().any(|u| u.contains("lookup?isbn=9783866100985")));
        assert!(asked.iter().any(|u| u.contains("lookup?upc=9783866100985")));
        assert!(asked.iter().any(|u| u.contains("search.json?isbn=9783866100985")));
        // a hit by number whose title is something else entirely is not taken for the book
        let wrong = json!({"title": "Ganz anderes Buch", "authors": ["X"], "isbn_hit": true, "runtime_min": 0, "source": "openlibrary"});
        let ranked = rank_with_isbn(&[wrong], &json!({"title": "Eine kurze Weltgeschichte für junge Leser"}));
        assert_ne!(ranked[0]["match"]["isbn"], json!(true));
        assert!(!crate::enrich::sure(&ranked[0]));
    }

    #[test]
    fn the_publishers_shop_answers_with_cover_volume_and_runtime() {
        let asked = std::sync::Arc::new(Mutex::new(Vec::<String>::new()));
        let log = asked.clone();
        let providers = Providers {
            client: Client::new(Box::new(|_| Ok(json!({"products": []})))),
            get: Box::new(|_| err("offline".into())),
            get_text: Box::new(move |url| {
                log.lock().unwrap().push(url.to_string());
                if url.contains("/service/search/") {
                    return Ok(
                        r#"<a href="/buecher/jahrhundertstimmen-1900-1945/hoerbuch-mp3-cd/9783844515183">x</a>
<a href="/buecher/ein-roman/taschenbuch/9783442762712">y</a>"#
                            .to_string(),
                    );
                }
                if url.ends_with("/9783844515183") {
                    return Ok(r#"<script type="application/ld+json">{"@type":["Book","Product"],"name":"Jahrhundertstimmen 1900-1945 - Deutsche Geschichte in über 200 Originalaufnahmen","bookFormat":"https://schema.org/AudiobookFormat","image":"https://www.penguin.de/resource/responsive-image/580376/280/44/j.jpg"}</script>
<div data-elb-product="author_name[]:Hans Sarkowicz;book-series_name:Jahrhundertstimmen-Reihe;book-series_number:1;product_title:Jahrhundertstimmen;ean:9783844515183"></div> Hördauer: 24h 10min"#
                        .to_string());
                }
                err("404".into())
            }),
            fallbacks: vec!["penguin"],
        };
        let hints = json!({"title": "Jahrhundertstimmen 1900-1945 - Deutsche Geschichte in über 200 Originalaufnahmen",
                           "author": "Hans Sarkowicz", "duration": 87000.0});
        let (ranked, notes) = providers.lookup(&hints, "de", true);
        assert_eq!(ranked.len(), 1, "{ranked:?} {notes:?}");
        let b = &ranked[0];
        assert_eq!((s(b, "source"), b["runtime_min"].as_i64()), ("penguin", Some(1450)));
        assert_eq!((s(b, "series"), s(b, "series_position")), ("Jahrhundertstimmen", "1"));
        assert!(s(b, "cover_url").contains("/600/"));
        // title, author and runtime fit closely: the publisher's own data is taken like a CD from the library
        assert!(auto_match(&ranked, 0.8).is_some());
        // the search asked with the author's name first; the printed book was not opened
        let asked = asked.lock().unwrap().clone();
        assert!(asked[0].to_lowercase().contains("sarkowicz"), "{asked:?}");
        assert!(!asked.iter().any(|u| u.contains("taschenbuch")));
        // by ISBN: the shop's page for the number; an unknown number is no error note
        let (found, notes) = providers.by_isbn("9783844515183", "de");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0]["isbn_hit"], true);
        let (found, notes2) = providers.by_isbn("9783000000000", "de");
        assert!(found.is_empty());
        assert!(!notes2.iter().any(|n| n.contains("Penguin")), "{notes:?} {notes2:?}");
    }

    #[test]
    fn cds_from_the_national_library_are_found_when_audible_has_nothing() {
        let providers = Providers {
            client: Client::new(Box::new(|_| Ok(json!({"products": []})))),
            get: Box::new(|_| err("offline".into())),
            get_text: Box::new(|url| {
                assert!(url.starts_with("https://services.dnb.de/sru/dnb?"), "{url}");
                Ok(DNB_XML.to_string())
            }),
            fallbacks: vec!["dnb"],
        };
        let hints = json!({"title": "Ich arbeite in einem Irrenhaus", "author": "Martin Wehrle", "duration": 4200.0,
                           "query": "Ich arbeite in einem Irrenhaus Martin Wehrle"});
        let (ranked, notes) = providers.lookup(&hints, "de", true);
        // the printed book is no audio medium; the online copy of the same CD counts once
        assert_eq!(ranked.len(), 1, "{ranked:?}");
        let b = &ranked[0];
        assert_eq!(
            (s(b, "source"), s(b, "title"), b["runtime_min"].as_i64()),
            ("dnb", "Ich arbeite in einem Irrenhaus", Some(70))
        );
        assert_eq!(b["authors"], json!(["Martin Wehrle"]));
        assert_eq!(s(b, "release_date"), "2021");
        assert!(
            notes.iter().any(|n| n.contains("Deutsche Nationalbibliothek")),
            "{notes:?}"
        );
        // title, author and runtime fit: accepted without asking
        assert!(auto_match(&ranked, 0.85).is_some());
        // another runtime: only offered
        let other = json!({"title": "Ich arbeite in einem Irrenhaus", "author": "Martin Wehrle", "duration": 9000.0});
        let (ranked, _) = providers.lookup(&other, "de", true);
        assert!(auto_match(&ranked, 0.85).is_none());
        // switched off: nothing is asked
        assert!(providers.lookup(&hints, "de", false).0.is_empty());
    }

    #[test]
    fn a_library_record_without_runtime_does_not_beat_the_shop_edition_that_fits() {
        // "Yoko" (6 h 55 min): the National Library knows title and author only, Audible calls it "(German Edition)"
        let hints = json!({"title": "Yoko", "author": "Bernhard Aichner", "duration": 24900.0,
                           "query": "Yoko Bernhard Aichner"});
        let dnb = json!({"source": "dnb", "title": "Yoko", "authors": ["Bernhard Aichner"], "cover_url": null});
        let shop = normalize_product(
            &json!({"asin": "B0D8BWYDH9", "title": "Yoko (German Edition)", "runtime_length_min": 414,
                    "authors": [{"name": "Bernhard Aichner"}], "narrators": [{"name": "Vera Teltz"}],
                    "series": [{"title": "Die Rache-Reihe", "sequence": "1"}],
                    "product_images": {"500": "https://c.example/yoko.jpg"}}),
            "de",
        );
        let ranked = rank(&[dnb, shop], &hints);
        assert_eq!(s(&ranked[0], "title"), "Yoko");
        assert_eq!(s(&ranked[0], "source"), "audible", "{ranked:?}");
        assert!(sc(&ranked[0]) >= 0.95, "{ranked:?}");
        assert!(sc(&ranked[1]) <= 0.9, "unknown runtime counts half: {ranked:?}");
        assert_eq!(
            auto_match(&ranked, 0.8).map(|b| b["asin"].clone()),
            Some(json!("B0D8BWYDH9"))
        );
    }

    #[test]
    fn a_national_library_artist_entry_is_no_second_author() {
        // the record of "Aneta und Borwin": main entry "Gerda Strehlow, Gerda" as "Künstler", the author in 700
        let xml = r#"<record><datafield tag="100" ind1="1" ind2=" "><subfield code="a">Gerda Strehlow, Gerda</subfield><subfield code="e">Künstler</subfield><subfield code="4">art</subfield></datafield>
<datafield tag="245" ind1="1" ind2="0"><subfield code="a">Aneta und Borwin</subfield><subfield code="c">Gerda Strehlow</subfield></datafield>
<datafield tag="700" ind1="1" ind2=" "><subfield code="a">Strehlow, Gerda</subfield><subfield code="e">Verfasser</subfield><subfield code="4">aut</subfield></datafield>
<datafield tag="700" ind1="1" ind2=" "><subfield code="a">Elevenlabs, David</subfield><subfield code="e">Erzähler</subfield><subfield code="4">nrt</subfield></datafield>
<datafield tag="336" ind1=" " ind2=" "><subfield code="a">gesprochenes Wort</subfield><subfield code="b">spw</subfield></datafield>
<datafield tag="300" ind1=" " ind2=" "><subfield code="a">Online-Ressource</subfield></datafield></record>"#;
        let wrapped = format!(
            "<searchRetrieveResponse><records><record><recordData>{xml}</recordData></record></records></searchRetrieveResponse>"
        );
        let books = parse_dnb(&wrapped).unwrap();
        assert_eq!(books.len(), 1, "{books:?}");
        assert_eq!(books[0]["authors"], json!(["Gerda Strehlow"]));
        assert_eq!(books[0]["narrators"], json!(["David Elevenlabs"]));
        assert_eq!(marc_name("Gerda Strehlow, Gerda"), "Gerda Strehlow");
        assert_eq!(marc_name("Strehlow, Gerda"), "Gerda Strehlow");
    }

    #[test]
    fn a_collection_in_the_national_library_gets_clean_authors_and_title() {
        // real records of the German National Library (fields cut down): anthologies name only their editors, a
        // live recording only its "Mitwirkender"; a part's title holds the statement of responsibility
        let field = |tag: &str, subs: &[(&str, &str)]| {
            let inner: String = subs
                .iter()
                .map(|(c, v)| format!(r#"<subfield code="{c}">{v}</subfield>"#))
                .collect();
            format!(r#"<datafield tag="{tag}" ind1=" " ind2=" ">{inner}</datafield>"#)
        };
        let person = |name: &str, roles: &[(&str, &str)]| {
            let mut subs = vec![("a", name)];
            for (e, four) in roles {
                subs.extend([("e", *e), ("4", *four)]);
            }
            field("700", &subs)
        };
        let record = |title: Vec<(&str, &str)>, people: Vec<String>| {
            let xml = format!(
                "<record>{}{}{}{}</record>",
                field("245", &title),
                people.concat(),
                field("300", &[("a", "3 CDs")]),
                field("336", &[("a", "gesprochenes Wort"), ("b", "spw")])
            );
            let wrapped = format!(
                "<searchRetrieveResponse><records><record><recordData>{xml}</recordData></record></records></searchRetrieveResponse>"
            );
            parse_dnb(&wrapped).unwrap().remove(0)
        };
        let four = json!([
            "Hans Sarkowicz",
            "Ulrich Herbert",
            "Michael Krüger",
            "Christiane Collorio"
        ]);
        // 1230763422: no person fields, "[und weitere]" and "(Hg.)" in the statement of responsibility
        let b = record(
            vec![
                ("a", "Jahrhundertstimmen"),
                ("n", "[Teil 1]."),
                ("p", "1900-1945"),
                (
                    "c",
                    "Hans Sarkowicz [und weitere] (Hg.) ; Sprecher: Hans Sarkowicz [und weitere]",
                ),
            ],
            vec![],
        );
        assert_eq!(b["authors"], json!(["Hans Sarkowicz"]));
        assert_eq!(b["title"], "Jahrhundertstimmen Teil 1: 1900-1945");
        // 1285430697: the part's name runs on into subtitle, editors and narrators
        let b = record(
            vec![
                ("a", "Jahrhundertstimmen"),
                ("n", "Teil 2."),
                (
                    "p",
                    "1945-2000 : deutsche Geschichte in über 400 Originalaufnahmen / Hans Sarkowicz, Ulrich Herbert, Michael Krüger, Ines Geipel, Christiane Collorio (Hg.) ; Sprecher: Hans Sarkowicz, Ulrich Herbert, Michael Krüger und Ines Geipel",
                ),
            ],
            vec![],
        );
        assert_eq!(
            b["title"],
            "Jahrhundertstimmen Teil 2: 1945-2000 – deutsche Geschichte in über 400 Originalaufnahmen"
        );
        // 126444494X: the editors listed with commas
        let b = record(
            vec![
                ("a", "Jahrhundertstimmen"),
                ("n", "[...]"),
                ("p", "1900-1945"),
                (
                    "c",
                    "Hans Sarkowicz, Ulrich Herbert, Michael Krüger, Christiane Collorio (Hg.) ; Sprecher: Hans Sarkowicz, Ulrich Herbert, Michael Krüger und Annette Vogt",
                ),
            ],
            vec![],
        );
        assert_eq!(b["authors"], four);
        assert_eq!(b["title"], "Jahrhundertstimmen: 1900-1945");
        // 1260645479: joined with "/", and each editor in a field of their own (the first is the narrator too)
        let b = record(
            vec![
                ("a", "Jahrhundertstimmen 1900-1945"),
                (
                    "c",
                    "Hans Sarkowicz/Ulrich Herbert/Michael Krüger/Christiane Collorio (Hrsg.)",
                ),
            ],
            vec![
                person("Sarkowicz, Hans", &[("Herausgeber", "edt"), ("Erzähler", "nrt")]),
                person("Herbert, Ulrich", &[("Herausgeber", "edt")]),
                person("Krüger, Michael", &[("Herausgeber", "edt")]),
                person("Collorio, Christiane", &[("Herausgeber", "edt")]),
            ],
        );
        assert_eq!((&b["authors"], &b["narrators"]), (&four, &json!(["Hans Sarkowicz"])));
        // 1285430697: the first editor only in the statement, the others only in their fields
        let b = record(
            vec![("a", "Jahrhundertstimmen"), ("c", "Hans Sarkowicz [und weitere] (Hg.)")],
            vec![
                person("Krüger, Michael", &[("Herausgeber", "edt")]),
                person("Geipel, Ines", &[("Herausgeber", "edt")]),
            ],
        );
        assert_eq!(b["authors"], json!(["Hans Sarkowicz", "Michael Krüger", "Ines Geipel"]));
        // 1209627957: nothing but one "Mitwirkender", whose name is in the title
        let b = record(
            vec![
                ("a", "Marc-Uwe Kling live, Die Känguru-Chroniken"),
                ("b", "Live-Mitschnitte ; Lesung"),
            ],
            vec![person("Kling, Marc-Uwe", &[("Mitwirkender", "ctb")])],
        );
        assert_eq!(b["authors"], json!(["Marc-Uwe Kling"]));
        // a CD that lists its musicians as "Mitwirkende": none of them is taken for the author
        let b = record(
            vec![("a", "Lieder für Kinder")],
            vec![
                person("Muster, Max", &[("Mitwirkender", "ctb")]),
                person("Beispiel, Erika", &[("Mitwirkender", "ctb")]),
            ],
        );
        assert_eq!(b["authors"], json!([]));
    }

    #[test]
    fn the_first_of_the_authors() {
        for (got, want) in [
            ("Anna Autorin, Bert Zweiter, Cora Dritte", "Anna Autorin"),
            ("Anna Autorin; Bert Zweiter", "Anna Autorin"),
            ("Storm, Theodor", "Storm, Theodor"),
            ("Storm, Theodor; Keller, Gottfried", "Storm, Theodor"),
            ("Anna Autorin", "Anna Autorin"),
            ("", ""),
        ] {
            assert_eq!(first_author(got), want, "{got}");
        }
    }

    #[test]
    fn the_text_a_shop_is_searched_with() {
        let t = search_text("Die Insel: Wahre Fälle (Ungekürzt)", "Anna Autorin, Bert Zweiter");
        assert_eq!(
            (
                t.title.as_str(),
                t.short_title.as_str(),
                t.author.as_str(),
                t.query.as_str()
            ),
            (
                "Die Insel Wahre Fälle",
                "Die Insel",
                "Anna Autorin",
                "Die Insel Wahre Fälle Anna Autorin"
            )
        );
        let t = search_text("Anna Autorin - Die Insel", "Anna Autorin");
        assert_eq!(t.short_title, "Die Insel");
        // a year as a title stays one, a translator is no author
        assert_eq!(
            search_text("1984", "Max Bild - Übersetzer, George Orwell").query,
            "George Orwell"
        );
        assert_eq!(search_text("1984", "George Orwell").title, "1984");
        let long = "Von den vielen Dingen die alle einen Namen haben und noch immer mehr davon bekommen";
        let t = search_text(long, "Vera Vorlage, Uwe Umsetzer");
        assert!(
            t.query.chars().count() <= 60 && t.query.ends_with("Vera Vorlage"),
            "{}",
            t.query
        );
        assert!(t.short_title.is_empty());
    }

    #[test]
    fn a_volume_or_a_series_note_is_no_subtitle() {
        let t = search_text("Die Verwandlung (Große Klassiker der Weltliteratur 7)", "Franz Kafka");
        assert_eq!(
            (t.short_title.as_str(), t.query.as_str()),
            ("Die Verwandlung", "Die Verwandlung Franz Kafka")
        );
        // a podcast is its own author: named once, the season stays
        let t = search_text(
            "Wahre Fälle. Der lange Podcast: Staffel 4",
            "Wahre Fälle. Der lange Podcast",
        );
        assert_eq!(t.short_title, "");
        assert_eq!(t.query, "Wahre Fälle. Der lange Podcast Staffel 4");
        assert_eq!(search_text("Die Insel (Teil 2)", "Anna Autorin").short_title, "");
        assert_eq!(search_text("Folge 3: Der rote Hahn", "Anna Autorin").short_title, "");
    }

    #[test]
    fn the_book_without_the_subtitle_beats_the_next_volume() {
        // the files carry a long subtitle, the shop's title is the short one and the length is the same
        let hints = json!({"title": "Die Insel im Nebel Wahre Begebenheiten aus aller Welt", "short_title": "Die Insel im Nebel",
            "author": "Anna Autorin", "query": "Die Insel im Nebel Anna Autorin", "duration": 20700.0});
        let book = |title: &str, min: i64| json!({"title": title, "authors": ["Anna Autorin"], "runtime_min": min});
        let ranked = rank(
            &[
                book("Die Insel im Nebel 2 - Wahre Begebenheiten", 354),
                book("Die Insel im Nebel", 344),
            ],
            &hints,
        );
        assert_eq!(s(&ranked[0], "title"), "Die Insel im Nebel", "{ranked:?}");
        assert!(best_match(&ranked, 0.8).is_some(), "{ranked:?}");
        // another length, or a main title of one word (a series name): as before
        assert!(
            score(&book("Die Insel im Nebel", 200), &hints)["title"]
                .as_f64()
                .unwrap()
                < 0.8
        );
        let series = json!({"title": "Die Fälle Der rote Hahn", "short_title": "Die Fälle", "duration": 4200.0});
        assert!(score(&book("Die Fälle", 70), &series)["title"].as_f64().unwrap() < 0.8);
    }

    #[test]
    fn a_book_the_shop_no_longer_has_is_not_an_unreachable_shop() {
        let client = Client::new(Box::new(|url| {
            if url.contains("B0GONE0001") {
                Ok(json!({"product": {"asin": "B0GONE0001"}, "response_groups": ["always-returned"]}))
            } else if url.contains("B0GONE0002") {
                err(t(
                    "HTTP {code} für {url}",
                    &[("code", "404"), ("url", url.split('?').next().unwrap_or(url))],
                ))
            } else {
                err("api.audible.de: HTTP Error 503".into())
            }
        }));
        assert!(client.product_or_gone("B0GONE0001", "de").unwrap().is_none());
        assert!(client.product_or_gone("B0GONE0002", "de").unwrap().is_none());
        assert!(client.product_or_gone("B0THROTTL1", "de").is_err());
    }

    #[test]
    fn in_the_background_other_books_are_followed_up_less() {
        // the background asks every few seconds and has a daily share: short title with and without author, no more
        let calls = Arc::new(Mutex::new(Vec::new()));
        let log = calls.clone();
        let client = Client::new(Box::new(move |url: &str| {
            log.lock().unwrap().push(url.to_string());
            Ok(
                json!({"products": [{"asin": "B0OTHER001", "title": "Etwas ganz anderes", "authors": [{"name": "X Y"}]}]}),
            )
        }));
        let hints = island(json!({"query": "Der Bote 3 Die sehr lange Reise nach Maerchen Anna Autorin"}));
        crate::polite::as_class(crate::polite::Class::Background, || lookup(&client, &hints, "de", 10)).unwrap();
        let asked = calls.lock().unwrap().clone();
        assert_eq!(asked.len(), 4, "{asked:?}");
    }

    /// A shop of stand-ins: two other books for a search with the subtitle, the right one for the short one.
    fn two_wrong_hits_for_the_long_search(calls: Arc<Mutex<Vec<String>>>) -> Client {
        Client::new(Box::new(move |url: &str| {
            calls.lock().unwrap().push(url.to_string());
            let p = |asin: &str, title: &str, min: i64| {
                json!({"asin": asin, "title": title, "language": "german", "runtime_length_min": min,
                       "authors": [{"name": "Anna Autorin"}]})
            };
            let long = url.contains("Begebenheiten");
            Ok(if long {
                json!({"products": [p("B0WRONG001", "Wahre Abenteuer #3", 82), p("B0WRONG002", "Wahre Abenteuer #4", 82)]})
            } else if url.contains("title=Die+Insel+im+Nebel&") || url.ends_with("title=Die+Insel+im+Nebel") {
                json!({"products": [p("B0RIGHT001", "Die Insel im Nebel", 344)]})
            } else {
                json!({"products": []})
            })
        }))
    }

    fn island(extra: Value) -> Value {
        let mut h = json!({"title": "Die Insel im Nebel Wahre Begebenheiten", "short_title": "Die Insel im Nebel",
            "author": "Anna Autorin, Bert Zweiter", "query": "Die Insel im Nebel Wahre Begebenheiten Anna Autorin",
            "duration": 20700.0});
        for (k, v) in extra.as_object().unwrap() {
            h[k] = v.clone();
        }
        h
    }

    #[test]
    fn other_books_alone_do_not_end_the_search() {
        let calls = Arc::new(Mutex::new(Vec::new()));
        let client = two_wrong_hits_for_the_long_search(calls.clone());
        let ranked = lookup(&client, &island(json!({})), "de", 10).unwrap();
        assert_eq!(s(&ranked[0], "asin"), "B0RIGHT001", "{ranked:?}");
        assert_eq!(
            ranked.len(),
            3,
            "the results of all searches are ranked together: {ranked:?}"
        );
        let calls = calls.lock().unwrap();
        assert!(calls.len() <= 4, "stops at the first plausible hit: {calls:?}");
        assert!(
            calls.iter().all(|u| !u.contains("Bert")),
            "the first author only: {calls:?}"
        );
    }

    #[test]
    fn a_typed_search_is_taken_literally() {
        let calls = Arc::new(Mutex::new(Vec::new()));
        let client = two_wrong_hits_for_the_long_search(calls.clone());
        let typed = json!({"query": "Insel Begebenheiten Nebel", "title": "", "author": "", "literal": true});
        let ranked = lookup(&client, &typed, "de", 10).unwrap();
        assert_eq!(ranked.len(), 2);
        assert_eq!(calls.lock().unwrap().len(), 1);
        let calls2 = Arc::new(Mutex::new(Vec::new()));
        let none = two_wrong_hits_for_the_long_search(calls2.clone());
        assert!(
            lookup(
                &none,
                &json!({"query": "Die Insel Teil 2 Anna", "literal": true}),
                "de",
                10
            )
            .unwrap()
            .is_empty()
        );
        assert_eq!(calls2.lock().unwrap().len(), 1, "nothing is widened without a word");
    }

    #[test]
    fn a_hopeless_book_costs_a_bounded_number_of_searches() {
        let waiting = crate::polite::Class::Interactive;
        let calls = Arc::new(Mutex::new(Vec::new()));
        let log = calls.clone();
        let client = Client::new(Box::new(move |url: &str| {
            log.lock().unwrap().push(url.to_string());
            Ok(
                json!({"products": [{"asin": "B0OTHER001", "title": "Etwas ganz anderes", "authors": [{"name": "X Y"}]}]}),
            )
        }));
        let hints = island(json!({"query": "Der Bote 3 Die sehr lange Reise nach Maerchen Anna Autorin"}));
        crate::polite::as_class(waiting, || lookup(&client, &hints, "de", 10)).unwrap();
        let asked = calls.lock().unwrap().clone();
        assert!((5..=8).contains(&asked.len()), "{asked:?}");
    }

    #[test]
    fn a_podcast_season_is_as_long_as_its_episodes() {
        let client = Client::new(Box::new(|url| {
            if url.contains("response_groups=relationships") {
                let season = if url.contains("/S1SEASON1") { "1" } else { "5" };
                return Ok(json!({"product": {"relationships": [
                    {"relationship_type": "episode", "asin": format!("E{season}B"), "sort": "2"},
                    {"relationship_type": "episode", "asin": format!("E{season}A"), "sort": "1"},
                    {"relationship_type": "season", "asin": "X"}]}}));
            }
            if url.contains("asins=") {
                let (a, b) = if url.contains("E1A") { (150, 153) } else { (200, 196) };
                let pre = if url.contains("E1A") { "E1" } else { "E5" };
                return Ok(json!({"products": [
                    {"asin": format!("{pre}B"), "title": "Flg. 2 - Zwei", "runtime_length_min": b.to_string()},
                    {"asin": format!("{pre}A"), "title": "Flg. 1 - Eins", "runtime_length_min": a}]}));
            }
            let season = |asin: &str, n: &str| {
                json!({"asin": asin, "title": format!("Wahre Verbrechen: Staffel {n}"),
                "content_delivery_type": "PodcastParent", "language": "german",
                "authors": [{"name": "Wahre Verbrechen"}]})
            };
            Ok(json!({"products": [season("S5SEASON5", "5"), season("S1SEASON1", "1")]}))
        }));
        // a file of 5 h 09: season 1 (5 h 03), not season 5 (6 h 36)
        let hints = json!({"query": "Wahre Verbrechen Original Podcast", "duration": 18540.0});
        let ranked = lookup(&client, &hints, "de", 10).unwrap();
        assert_eq!(s(&ranked[0], "asin"), "S1SEASON1", "{ranked:?}");
        assert_eq!(ranked[0]["runtime_min"], 303);
        assert_eq!(ranked[0]["episodes"], json!(["Flg. 1 - Eins", "Flg. 2 - Zwei"]));
        assert_eq!(ranked[1]["runtime_min"], 396);
    }

    #[test]
    fn a_podcast_season_is_a_candidate_for_files_only() {
        let raw = json!([{"asin": "B09VTJGSC9", "title": "Wahre Verbrechen. Der Stern-Crime-Podcast: Staffel 4",
                          "content_delivery_type": "PodcastParent", "release_date": "2021-02-23",
                          "authors": [{"name": "Wahre Verbrechen. Der Stern-Crime-Podcast"}],
                          "narrators": [{"name": "Christian Redl"}]}]);
        assert!(Client::products(&raw, "de", false).is_empty()); // not in the shop search
        let found = Client::products_of(&raw, "de", false, true);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0]["podcast_season"], json!(true));
        assert_eq!(found[0]["narrators"], json!(["Christian Redl"]));
    }

    #[test]
    fn the_files_title_words_must_be_in_the_candidate_too() {
        // Audible calls every Stenkelfeld album "Stenkelfeld"; the subtitle tells them apart
        let hints = json!({"title": "Stenkelfeld Zugabe", "author": "Harald Wehmeier", "query": "Stenkelfeld Zugabe Harald Wehmeier"});
        let book = |sub: &str| json!({"title": "Stenkelfeld", "subtitle": sub, "authors": ["Harald Wehmeier", "Detlev Gröning"]});
        let right = score(&book("Zugabe"), &hints)["title"].as_f64().unwrap();
        let other = score(&book("Die Dritte"), &hints)["title"].as_f64().unwrap();
        assert!(right >= 0.95, "{right}");
        assert!(other <= 0.8, "{other}");
        let folge = json!({"title": "Das Beste aus Stenkelfeld - Folge 1", "author": "Stenkelfeld", "query": ""});
        assert!(score(&book("Rauhe Zeiten"), &folge)["title"].as_f64().unwrap() <= 0.6);
    }

    #[test]
    fn a_tag_separator_that_was_never_resolved_is_resolved() {
        use super::unseparated;
        for (got, want) in [
            ("Camilla Läckberg\\", "Camilla Läckberg"),
            ("Camilla Läckberg\\;Henrik Fexeus", "Camilla Läckberg, Henrik Fexeus"),
            ("Anna Autorin\\\\Bert Autor", "Anna Autorin, Bert Autor"),
            ("Anna Autorin, Bert Autor", "Anna Autorin, Bert Autor"),
            ("AC/DC", "AC/DC"),
        ] {
            assert_eq!(unseparated(got), want, "{got}");
        }
    }

    #[test]
    fn a_translator_leaves_a_list_of_names_and_nothing_else_does() {
        use super::strip_roles;
        for (got, want) in [
            ("Benedict Jacka, Michelle Gyo - Übersetzer", "Benedict Jacka"),
            (
                "Benedict Jacka, Michelle Gyo - Übersetzerin, Anna Muster",
                "Benedict Jacka, Anna Muster",
            ),
            ("Ursel Allenstein (Übersetzer)", ""),
            ("Helene Flood & Ursel Allenstein – Übersetzung", "Helene Flood"),
            ("Max Bild - Herausgeber; Anna Autorin", "Anna Autorin"),
            ("Anna Autorin - Autor", "Anna Autorin"),
            // untouched, character for character
            ("Karl - Heinz Ott", "Karl - Heinz Ott"),
            ("Kathryn Editorson", "Kathryn Editorson"),
            ("Jo Nachwort", "Jo Nachwort"),
            (
                "Anna Muster - Die Illustratorin von Berlin",
                "Anna Muster - Die Illustratorin von Berlin",
            ),
            ("Storm, Theodor", "Storm, Theodor"),
            ("Simon und Garfunkel", "Simon und Garfunkel"),
        ] {
            assert_eq!(strip_roles(got), want, "{got}");
        }
    }

    /// Seen in a library: the director of a radio play stood among its authors.
    #[test]
    fn a_director_is_no_author() {
        let names = ["Anna Autorin", "Rolf Regie - Regisseur", "Petra Muster (Producer)"].map(String::from);
        assert_eq!(split_authors(&names).0, ["Anna Autorin"]);
        for list in [
            "Anna Autorin, Rolf Regie - Regisseur",
            "Rita Regie - Regisseurin, Anna Autorin",
            "Anna Autorin & Rolf Regie (Regie)",
        ] {
            assert_eq!(super::strip_roles(list), "Anna Autorin", "{list}");
        }
    }

    /// Nobody else is left: the name, without what is said about them.
    #[test]
    fn an_editor_alone_keeps_no_suffix() {
        let names = ["Erika Muster - editor", "Max Beispiel (Herausgeber)"].map(String::from);
        assert_eq!(super::without_roles(&names), ["Erika Muster", "Max Beispiel"]);
    }

    #[test]
    fn translators_and_editors_are_no_authors() {
        let names: Vec<String> = [
            "Helene Flood",
            "Ursel Allenstein - Übersetzer",
            "Anna Muster (Hrsg.)",
            "Max Bild (Illustrator)",
        ]
        .iter()
        .map(|x| x.to_string())
        .collect();
        let (authors, translators) = split_authors(&names);
        assert_eq!(authors, ["Helene Flood"]);
        assert_eq!(translators, ["Ursel Allenstein"]);
        for (raw, name) in [
            ("Karl - Heinz Ott", "Karl - Heinz Ott"),
            ("Homer - Autor", "Homer"),
            ("Loriot - Sprecher und Autor", "Loriot"),
            ("Jo Nesbø - Autor", "Jo Nesbø"),
        ] {
            assert_eq!(split_authors(&[raw.to_string()]).0, [name], "{raw}");
        }
    }

    use super::*;
    use std::sync::Arc;

    #[test]
    fn a_macs_decomposed_umlaut_is_the_same_letter() {
        let mac = "Die Ka\u{308}nguru-Offenbarung";
        assert_eq!(clean_query(mac), "Die Känguru Offenbarung");
        assert_eq!(fold(mac), fold("Die Känguru-Offenbarung"));
        assert_eq!(fold(mac), "die kaenguru offenbarung");
    }

    #[test]
    fn like_python() {
        crate::text::set_language("de");
        let g: Value =
            serde_json::from_str(include_str!("../../../contract/golden/audible.json")).expect("audible.json");
        let books: Vec<Value> = g["products"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| normalize_product(p, "de"))
            .collect();
        for (a, b) in books.iter().zip(g["normalized"].as_array().unwrap()) {
            assert_eq!(a, b);
        }
        for (i, h) in g["hints"].as_array().unwrap().iter().enumerate() {
            let r = rank(&books, h);
            assert_eq!(json!(r), g["ranked"][i], "rank {i}");
            let best: Vec<Value> = [0.5, 0.8, 0.95]
                .iter()
                .map(|th| best_match(&r, *th).map_or(Value::Null, |b| b["asin"].clone()))
                .collect();
            assert_eq!(json!(best), g["best"][i], "best {i}");
            assert_eq!(
                auto_match(&r, 0.5).map_or(Value::Null, |b| b["asin"].clone()),
                g["auto"][i]
            );
        }
        for c in g["clean_query"].as_array().unwrap() {
            assert_eq!(clean_query(c[0].as_str().unwrap()), c[1].as_str().unwrap(), "{}", c[0]);
        }
        for c in g["find_asin"].as_array().unwrap() {
            let texts: Vec<&str> = c[0].as_array().unwrap().iter().map(|x| x.as_str().unwrap()).collect();
            assert_eq!(json!(find_asin(&texts)), c[1], "{}", c[0]);
        }
        for c in g["content_queries"].as_array().unwrap() {
            assert_eq!(
                json!(content_queries(c[0].as_str().unwrap(), c[1].as_str().unwrap(), 8)),
                c[2],
                "{}",
                c[0]
            );
        }
        for c in g["ratio"].as_array().unwrap() {
            assert_eq!(
                difflib::ratio(c[0].as_str().unwrap(), c[1].as_str().unwrap()),
                c[2].as_f64().unwrap()
            );
        }
        for c in g["series_position"].as_array().unwrap() {
            assert_eq!(series_position(&c[0]), c[1], "{}", c[0]);
        }
        for c in g["lookup"].as_array().unwrap() {
            let calls: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
            let log = calls.clone();
            let products = g["products"].clone();
            let client = Client::new(Box::new(move |url: &str| {
                log.lock().unwrap().push(url.to_string());
                Ok(if url.contains("/catalog/products/B0STORM001") {
                    json!({"product": products[0]})
                } else if url.contains("keywords=Kurz") || url.contains("keywords=Schimmel") {
                    json!({"products": [products[0], products[1], products[2]]})
                } else {
                    json!({"products": []})
                })
            }));
            let got: Vec<Value> = lookup(&client, &c[0], "de", 10)
                .unwrap()
                .iter()
                .map(|b| b["asin"].clone())
                .collect();
            assert_eq!(json!(got), c[1], "lookup {}", c[0]);
            assert_eq!(json!(*calls.lock().unwrap()), c[2], "calls {}", c[0]);
        }
        let n: Value = serde_json::from_value(json!({"asin": "B0N", "title": "T ", "authors": [{"name": "A"}],
            "genres": [{"type": "genre", "name": "G"}, {"type": "tag", "name": "X"}], "seriesPrimary": {"name": "S", "position": "2"},
            "language": "english", "releaseDate": "2020-01-02T00:00:00Z", "summary": "<p>Hi</p>"})).unwrap();
        assert_eq!(from_audnexus(&n, "us"), g["audnexus"]);
        assert_eq!(
            from_itunes(
                &json!({"collectionId": 7, "collectionName": "Titel (Ungekürzt)", "artistName": "A & B und C",
            "artworkUrl100": "https://x/100x100bb.jpg", "collectionViewUrl": "https://a/b?c=d"})
            ),
            g["itunes"]
        );
        assert_eq!(
            from_openlibrary(&json!({"key": "/works/OL1W", "title": "T", "author_name": ["A", "B"],
            "first_publish_year": 1888, "cover_i": 5, "isbn": ["123"]})),
            g["openlibrary"]
        );
    }

    #[test]
    fn links_and_series_like_python() {
        crate::text::set_language("de");
        let g: Value =
            serde_json::from_str(include_str!("../../../contract/golden/audible.json")).expect("audible.json");
        assert_eq!(
            crate::links::parse_product_page(g["page_html"].as_str().unwrap(), "https://www.thalia.de/x", "thalia")
                .unwrap(),
            g["page"]
        );
        assert_eq!(
            crate::links::parse_product_page(g["page_og_html"].as_str().unwrap(), "https://www.thalia.de/y", "thalia")
                .unwrap(),
            g["page_og"]
        );
        let bb: Value = serde_json::from_value(json!({"id": 4711, "title": "Titel ", "author": "A & B", "narrator": ["C", {"name": "D"}],
            "series": {"name": "S", "partnumber": 2}, "language": "german", "audiobooklength": 3725,
            "editions": [{"format": "Ebook", "isbn": "1"}, {"format": "Audiobook", "isbn": "2", "publisher": "P", "published": "2021-02-03T00:00:00Z"}],
            "genres": [{"name": "G"}, {}], "summary": "<b>Hi</b>", "cover": "https://c.example/x.jpg?w=200&h=1"})).unwrap();
        assert_eq!(crate::links::normalize_bookbeat(&bb, ""), g["bookbeat"]);
        for c in g["shops"].as_array().unwrap() {
            assert_eq!(json!(crate::links::shop_of(c[0].as_str().unwrap())), c[1], "{}", c[0]);
        }
        let series = json!({"relationships": [
            {"asin": "B0VOL00002", "relationship_type": "series", "relationship_to_product": "child", "sort": "2", "sequence": "2"},
            {"asin": "B0VOL00001", "relationship_type": "series", "relationship_to_product": "child", "sort": "1", "sequence": "1"},
            {"asin": "B0BOX00013", "relationship_type": "series", "relationship_to_product": "child", "sort": "3", "sequence": "1-3"},
            {"asin": "B0VOL0001E", "relationship_type": "series", "relationship_to_product": "child", "sort": "1.5", "sequence": "1"}],
            "title": "Die Reihe"});
        let products = json!([
            {"asin": "B0VOL00001", "title": "Eins", "language": "german", "format_type": "unabridged", "authors": [{"name": "A"}]},
            {"asin": "B0VOL0001E", "title": "One", "language": "english", "format_type": "unabridged", "authors": [{"name": "A"}]},
            {"asin": "B0VOL00002", "title": "Zwei", "language": "german", "format_type": "abridged", "authors": [{"name": "A"}],
             "series": [{"asin": "B0SERIES01", "title": "Die Reihe (Eigentitel)", "sequence": "2"}]},
            {"asin": "B0BOX00013", "title": "Box", "language": "german", "authors": [{"name": "A"}]}]);
        let client = Client::new(Box::new(move |url: &str| {
            Ok(if url.contains("/catalog/products/B0SERIES01") {
                json!({"product": series})
            } else {
                json!({"products": products})
            })
        }));
        assert_eq!(
            client.series("B0SERIES01", "de", "", SERIES_MAX).unwrap(),
            g["series"]["all"]
        );
        assert_eq!(
            client.series("B0SERIES01", "de", "german", SERIES_MAX).unwrap(),
            g["series"]["german"]
        );
    }

    #[test]
    fn works_of_a_person() {
        let products = json!([
            {"asin": "B0NEW00001", "title": "Neu", "language": "german", "format_type": "unabridged", "release_date": "2026-10-01",
             "authors": [{"name": "Klara Klang"}], "narrators": [{"name": "Rudi Ruhig"}]},
            {"asin": "B0NEW0000A", "title": "Neu", "language": "german", "format_type": "abridged", "release_date": "2026-10-02",
             "authors": [{"name": "Klara Klang"}]},
            {"asin": "B0OLD00001", "title": "Alt", "language": "german", "format_type": "unabridged", "release_date": "2019-01-01",
             "authors": [{"name": "Klára Klang"}]},
            {"asin": "B0ENG00001", "title": "Old", "language": "english", "release_date": "2020-01-01", "authors": [{"name": "Klara Klang"}]},
            {"asin": "B0OTHER001", "title": "Fremd", "language": "german", "release_date": "2025-01-01", "authors": [{"name": "Klara Klangvoll"}]},
            {"asin": "B0SOON0001", "title": "Bald", "language": "german", "release_date": "2999-01-01", "authors": [{"name": "Klara Klang"}]}]);
        let seen = std::sync::Arc::new(Mutex::new(Vec::<String>::new()));
        let log = seen.clone();
        let client = Client::new(Box::new(move |url: &str| {
            log.lock().unwrap().push(url.to_string());
            Ok(json!({"products": products}))
        }));
        let works = client.by_person("de", "author", "Klara Klang", "german", 50).unwrap();
        let asins: Vec<&str> = works.iter().map(|b| b["asin"].as_str().unwrap()).collect();
        // unabridged beats abridged, accents don't matter, other language, other person and pre-orders are out
        assert_eq!(asins, ["B0NEW00001", "B0OLD00001"]);
        let url = seen.lock().unwrap()[0].clone();
        assert!(
            url.contains("author=Klara") && url.contains("products_sort_by=-ReleaseDate"),
            "{url}"
        );
        // the keyword search is asked too: the person's own filter can stop early
        assert!(seen.lock().unwrap().iter().any(|u| u.contains("keywords=Klara")));
        let narrated = client.by_person("de", "narrator", "Rudi Ruhig", "", 50).unwrap();
        assert_eq!(narrated.len(), 1);
    }

    #[test]
    fn only_public_addresses() {
        for bad in [
            "http://127.0.0.1/x.jpg",
            "http://10.0.0.1/",
            "http://[::1]/",
            "http://169.254.169.254/latest",
            "file:///etc/passwd",
            "http://localhost/",
        ] {
            assert!(!is_public_url(bad), "{bad}");
        }
        assert!(global("8.8.8.8".parse().unwrap()) && global("2a00:1450::1".parse().unwrap()));
    }
}
