//! The audio book publishers' own pages (Argon, Der Audio Verlag, Hörbuch Hamburg, Penguin Random House, Penguin
//! UK): the publisher knows its editions best – cover, runtime, narrators, ISBN. One reader for all of them
//! (JSON-LD, the page's list of facts "Laufzeit: 315 Minuten" / "Length: 529 minutes", the page title as a last
//! resort); per publisher only where to search and how its product pages look.

use serde_json::{Value, json};

use crate::audible::unescape;
use crate::rx;

pub struct Publisher {
    /// the candidates' `source`
    pub key: &'static str,
    pub name: &'static str,
    pub host: &'static str,
    /// the shop's search, "{q}" for the words; None: only by ISBN
    search: Option<&'static str>,
    /// a product page by its ISBN alone, "{isbn}" for the 13 digits
    by_isbn: Option<&'static str>,
    /// the product pages on a search page (group 1: the address, absolute or from the root)
    link: &'static str,
    /// how the German National Library names the publisher (lower case, part of the name)
    known_as: &'static [&'static str],
    /// the language of its editions
    language: &'static str,
    /// the ISBN registration groups it publishes under ("3": German, "0"/"1": English) – a number from another
    /// group is not asked for
    groups: &'static [&'static str],
}

pub const ALL: [Publisher; 5] = [
    Publisher {
        key: "argon",
        name: "Argon",
        host: "www.argon-verlag.de",
        search: None,
        by_isbn: Some("https://www.argon-verlag.de/hoerbuch/x-{isbn}"),
        link: r#"href="((?:https://www\.argon-verlag\.de)?/hoerbuch/[a-z0-9-]+-97[89]\d{10})""#,
        known_as: &["argon"],
        language: "German",
        groups: &["3"],
    },
    Publisher {
        key: "dav",
        name: "Der Audio Verlag",
        host: "der-audio-verlag.de",
        search: Some("https://der-audio-verlag.de/?s={q}"),
        by_isbn: None,
        link: r#"href="(https://der-audio-verlag\.de/hoerbuecher/[a-z0-9-]+-97[89]-[\d-]{11,13}/)""#,
        known_as: &["audio verlag", "dav"],
        language: "German",
        groups: &["3"],
    },
    Publisher {
        key: "hoerbuchhamburg",
        name: "Hörbuch Hamburg",
        host: "www.hoerbuch-hamburg.de",
        search: Some("https://www.hoerbuch-hamburg.de/?s={q}"),
        by_isbn: None,
        link: r#"href="(https://www\.hoerbuch-hamburg\.de/hoerbuch/[a-z0-9-]+-97[89]\d{10}/)""#,
        known_as: &["hörbuch hamburg", "silberfisch", "osterwold"],
        language: "German",
        groups: &["3"],
    },
    Publisher {
        // Random House Audio, Penguin Audio, Listening Library … – a search for the number lands on the product page
        key: "prh",
        name: "Penguin Random House",
        host: "www.penguinrandomhouse.com",
        search: Some("https://www.penguinrandomhouse.com/search/site?q={q}"),
        by_isbn: None,
        link: r#"href="((?:https://www\.penguinrandomhouse\.com)?/books/\d+/[a-z0-9-]+/audio/)""#,
        known_as: &[],
        language: "English",
        groups: &["0", "1"],
    },
    Publisher {
        // Penguin Audio UK (its search is drawn by the browser: only by ISBN)
        key: "penguinuk",
        name: "Penguin UK",
        host: "www.penguin.co.uk",
        search: None,
        by_isbn: Some("https://www.penguin.co.uk/books/x/x/{isbn}"),
        link: r#"href="((?:https://www\.penguin\.co\.uk)?/books/\d+/[a-z0-9-]+/97[89]\d{10})""#,
        known_as: &[],
        language: "English",
        groups: &["0", "1"],
    },
];

pub fn by_key(key: &str) -> Option<&'static Publisher> {
    ALL.iter().find(|p| p.key == key)
}

/// The publisher of a host ("www.argon-verlag.de", also without "www.").
pub fn of_host(host: &str) -> Option<&'static Publisher> {
    let h = host.trim_start_matches("www.");
    ALL.iter().find(|p| p.host.trim_start_matches("www.") == h)
}

/// The publisher a library record names ("Der Audio Verlag", "Argon Verlag", "argon digital").
pub fn of_name(name: &str) -> Option<&'static Publisher> {
    let n = name.to_lowercase();
    ALL.iter().find(|p| p.known_as.iter().any(|k| n.contains(k)))
}

fn digits(s: &str) -> String {
    s.chars().filter(char::is_ascii_digit).collect()
}

/// A title word as it appears in an address: lower case, umlauts spelled out.
fn slug_word(w: &str) -> String {
    w.to_lowercase()
        .replace('ä', "ae")
        .replace('ö', "oe")
        .replace('ü', "ue")
        .replace('ß', "ss")
}

impl Publisher {
    pub fn search_url(&self, query: &str) -> Option<String> {
        let q: String = crate::audible::form(&[("q", query.to_string())])
            .trim_start_matches("q=")
            .to_string();
        self.search.map(|s| s.replace("{q}", &q))
    }

    /// The product pages on a search page, each once, in their order. With `words`: only those whose address
    /// holds two thirds of the title's longer words – a search page also shows what the shop wants to sell besides.
    pub fn links(&self, html: &str, words: &[String]) -> Vec<String> {
        let wanted: Vec<String> = words
            .iter()
            .map(|w| slug_word(w))
            .filter(|w| w.chars().count() >= 4)
            .take(4)
            .collect();
        let mut out: Vec<String> = Vec::new();
        for l in rx::findall(&fancy_regex::Regex::new(self.link).expect("valid regex"), html) {
            let url = if l.starts_with('/') {
                format!("https://{}{l}", self.host)
            } else {
                l
            };
            let hits = wanted.iter().filter(|w| url.contains(w.as_str())).count();
            if !out.contains(&url) && hits * 3 >= wanted.len() * 2 {
                out.push(url);
            }
        }
        out
    }

    /// The address of the product page of an ISBN on a search page (by its digits in the address).
    pub fn link_of(&self, html: &str, isbn13: &str) -> Option<String> {
        self.links(html, &[]).into_iter().find(|u| digits(u).contains(isbn13))
    }

    /// Whether the publisher has editions under this number's registration group.
    pub fn serves(&self, isbn13: &str) -> bool {
        isbn13.len() == 13 && self.groups.iter().any(|g| isbn13[3..].starts_with(g))
    }

    pub fn isbn_url(&self, isbn13: &str) -> Option<String> {
        self.by_isbn.map(|u| u.replace("{isbn}", isbn13))
    }
}

/// "60 Stunden 0 Minuten", "1 Stunde", "315 Minuten", "38 H 51 MIN", "5 Std. 15 Min.", "PT5H15M", "315": minutes.
fn minutes(text: &str) -> i64 {
    let t = text.trim();
    if let Some(c) = rx::search(rx!(r"^PT(?:(\d+)H)?(?:(\d+)M)?"), t) {
        let n = |i: usize| c.get(i).and_then(|m| m.as_str().parse::<i64>().ok()).unwrap_or(0);
        return n(1) * 60 + n(2);
    }
    if rx::is_match(rx!(r"^\d+$"), t) {
        return t.parse().unwrap_or(0);
    }
    let num = |re: &rx::Regex| rx::search(re, t).and_then(|c| c[1].parse::<i64>().ok()).unwrap_or(0);
    num(rx!(r"(?i)(\d+)\s*(?:stunden?|std\.?|hours?|hrs?\.?|h)\b")) * 60
        + num(rx!(r"(?i)(\d+)\s*(?:minuten|minutes?|mins?\.?)"))
}

/// Names from JSON-LD ("Name", ["A", "B"], [{"name": …}]).
fn names(v: &Value) -> Vec<String> {
    match v {
        Value::String(s) => vec![unescape(s).trim().to_string()],
        Value::Array(a) => a.iter().flat_map(names).collect(),
        Value::Object(o) => o.get("name").map(names).unwrap_or_default(),
        _ => Vec::new(),
    }
    .into_iter()
    .filter(|n| !n.is_empty())
    .collect()
}

/// The page's text as "token | token | …" – a list of facts ("Laufzeit: | 315 Minuten |") reads the same on
/// every publisher's page.
fn page_text(html: &str) -> String {
    let no_script = rx::sub(rx!(r"(?is)<(script|style)\b.*?</\1>"), html, " ");
    let t = rx::sub(rx!(r"<[^>]+>"), &no_script, " | ");
    let t = unescape(&t);
    let t = rx::sub(rx!(r"\s+"), &t, " ");
    rx::sub(rx!(r"(?:\s*\|\s*)+"), &t, " | ")
}

/// The values after a label in the list of facts: "Autor*in: | A | B | Sprecher*in: …" → [A, B].
fn fact(text: &str, label: &str) -> Vec<String> {
    let re = fancy_regex::Regex::new(&format!(
        r"(?i)\|\s*{label}(?:\*?in(?:nen)?|:in(?:nen)?)?\s*:\s*\|?((?:[^|:]{{1,80}}\|){{1,12}})"
    ))
    .expect("valid regex");
    rx::search(&re, text)
        .map(|c| {
            c[1].split('|')
                .map(|x| x.trim().to_string())
                .filter(|x| !x.is_empty() && x != "...")
                .collect()
        })
        .unwrap_or_default()
}

/// The values after a label without a colon ("Length | 11 Hours 56 Minutes", "Read by | A | , | B | and | C"):
/// every place the label stands, as the label alone may also be a menu entry.
fn fact_loose(text: &str, label: &str) -> Vec<Vec<String>> {
    let re =
        fancy_regex::Regex::new(&format!(r"(?i)\|\s*{label}\s*\|((?:[^|:]{{1,80}}\|){{1,16}})")).expect("valid regex");
    re.captures_iter(text)
        .filter_map(Result::ok)
        .map(|c| {
            c[1].split('|')
                .map(|x| x.trim().to_string())
                .filter(|x| !x.is_empty())
                .collect()
        })
        .collect()
}

/// A name in a list of credits: a capital first, letters, at most five words, no word of the shop's own.
fn is_name(n: &str) -> bool {
    rx::is_match(rx!(r"^\p{Lu}[\p{L}.'’ -]{1,48}$"), n)
        && n.split(' ').count() <= 5
        && !rx::is_match(
            rx!(r"(?i)\b(?:audiobook|audio|download|hörbuch|edition|published|format|by|von|read|cd|mp3)\b"),
            n,
        )
}

/// The names of a list ("A", ",", "B", "and", "C") up to the first text that is no name.
fn name_list(values: Vec<String>) -> Vec<String> {
    values
        .into_iter()
        .map(|n| n.trim_end_matches(',').trim().to_string())
        .filter(|n| !matches!(n.to_lowercase().as_str(), "" | "and" | "und" | "&"))
        .take_while(|n| is_name(n))
        .collect()
}

/// The people after a label: the names up to the first text that is no name (the description after the list).
fn people(text: &str, label: &str) -> Vec<String> {
    name_list(fact(text, label))
}

/// The first list of people after a label without a colon.
fn people_loose(text: &str, label: &str) -> Vec<String> {
    fact_loose(text, label)
        .into_iter()
        .map(name_list)
        .find(|n| !n.is_empty())
        .unwrap_or_default()
}

/// Penguin UK's credits: "by | Mark Hodder | , | Colin Mace (Read by) | Format:" – (authors, narrators).
fn credits(text: &str) -> (Vec<String>, Vec<String>) {
    let (mut authors, mut narrators) = (Vec::new(), Vec::new());
    for list in fact_loose(text, "by") {
        for v in list {
            let v = v.trim_end_matches(',').trim();
            if matches!(v.to_lowercase().as_str(), "" | "and" | "&") {
                continue;
            }
            if let Some(c) = rx::search(rx!(r"(?i)^(.+?)\s*\((?:read by|narrator|narrated by)\)$"), v) {
                narrators.push(c[1].trim().to_string());
                continue;
            }
            let n = rx::sub(rx!(r"(?i)\s*\((?:author|editor)\)$"), v, "");
            if !is_name(&n) {
                break;
            }
            authors.push(n);
        }
        if !authors.is_empty() || !narrators.is_empty() {
            break;
        }
    }
    (authors, narrators)
}

/// The publishers' picture services as big as they make them: Holtzbrinck (Argon) by width, Penguin Random House
/// has a 700-pixel JPEG of every cover (the page names a small one).
fn big_cover(url: &str) -> String {
    if url.contains("holtzbrinck") {
        return rx::sub(rx!(r"([?&]width=)\d+"), url, "${1}1200");
    }
    rx::sub(
        rx!(r"^(https://images\d*\.penguinrandomhouse\.com/cover/)(\d{13})(?:[?#].*)?$"),
        url,
        "${1}700jpg/${2}",
    )
}

/// A field of Der Audio Verlag's list of facts: "<span …item-key>ISBN</span><span …item-value>978-…</span>".
fn pair(html: &str, key: &str) -> Option<String> {
    let re = fancy_regex::Regex::new(&format!(
        r#"(?i)item-key">\s*{key}\s*</[^>]+>\s*<[^>]+item-value">\s*([^<]+)"#
    ))
    .expect("valid regex");
    rx::search(&re, html).map(|c| unescape(&c[1]).trim().to_string())
}

fn iso_date(text: &str) -> String {
    // "Apr 05, 2022", "April 5, 2022"
    if let Some(c) = rx::search(
        rx!(r"(?i)\b(jan|feb|mar|apr|may|jun|jul|aug|sep|oct|nov|dec)[a-z]*\.?\s+(\d{1,2}),?\s+(\d{4})"),
        text,
    ) {
        let months = [
            "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
        ];
        let m = months.iter().position(|x| c[1].eq_ignore_ascii_case(x)).unwrap_or(0) + 1;
        return format!("{}-{m:02}-{:0>2}", &c[3], &c[2]);
    }
    // "25/06/2020" (day first, as in Britain)
    if let Some(c) = rx::search(rx!(r"\b(\d{1,2})/(\d{1,2})/(\d{4})\b"), text) {
        return format!("{}-{:0>2}-{:0>2}", &c[3], &c[2], &c[1]);
    }
    if let Some(c) = rx::search(rx!(r"(\d{1,2})\.(\d{1,2})\.(\d{2,4})"), text) {
        let y = if c[3].len() == 2 {
            format!("20{}", &c[3])
        } else {
            c[3].to_string()
        };
        return format!("{y}-{:0>2}-{:0>2}", &c[2], &c[1]);
    }
    rx::search(rx!(r"(\d{4}-\d{2}-\d{2})"), text)
        .map(|c| c[1].to_string())
        .unwrap_or_default()
}

/// The Book / Audiobook / Product of the page's JSON-LD (also inside "@graph").
fn json_ld(html: &str) -> Value {
    let is_book = |j: &Value| {
        let t = &j["@type"];
        let has = |x: &str| matches!(x, "Book" | "Audiobook" | "Product");
        t.as_str().is_some_and(has)
            || t.as_array()
                .is_some_and(|a| a.iter().filter_map(Value::as_str).any(has))
    };
    for raw in rx::findall(
        rx!(r#"(?s)<script[^>]*application/ld\+json[^>]*>\s*(.*?)\s*</script>"#),
        html,
    ) {
        let Ok(j) = serde_json::from_str::<Value>(&raw) else {
            continue;
        };
        let mut all: Vec<Value> = match &j["@graph"] {
            Value::Array(g) => g.clone(),
            _ => vec![j.clone()],
        };
        // a WebPage whose main entity is the book (Penguin Random House)
        let inner: Vec<Value> = all
            .iter()
            .map(|x| x["mainEntity"].clone())
            .filter(|x| !x.is_null())
            .collect();
        all.extend(inner);
        if let Some(b) = all.into_iter().find(is_book) {
            return b;
        }
    }
    Value::Null
}

fn meta(html: &str, prop: &str) -> String {
    let re = fancy_regex::Regex::new(&format!(
        r#"<meta[^>]+(?:property|name)="{prop}"[^>]+content="([^"]*)""#
    ))
    .expect("valid regex");
    rx::search(&re, html)
        .map(|c| unescape(&c[1]).trim().to_string())
        .unwrap_or_default()
}

/// One product page as a candidate; None when it holds no title.
pub fn parse_page(html: &str, url: &str, p: &Publisher) -> Option<Value> {
    let ld = json_ld(html);
    let text = page_text(html);
    // "Title – Author – Ungekürzte Lesung mit A und B – Hörbuch (Genre) – Der Audio Verlag"
    let og: Vec<String> = meta(html, "og:title")
        .split(" – ")
        .map(|x| x.trim().to_string())
        .collect();
    let title = ld["name"]
        .as_str()
        .map(unescape)
        .filter(|x| !x.trim().is_empty())
        .or_else(|| og.first().cloned().filter(|x| !x.is_empty()))
        .map(|x| {
            rx::sub(
                rx!(r"\s+[-–|]\s+(?:Hörbuch Hamburg|Argon Verlag|Der Audio Verlag|PenguinRandomHouse\.com.*)\s*$"),
                x.trim(),
                "",
            )
        })?;
    let mut narrators = names(&ld["readBy"]);
    let (credited, credited_narrators) = credits(&text);
    for n in people(&text, "Sprecher")
        .into_iter()
        .chain(people_loose(&text, "Read by"))
        .chain(credited_narrators)
    {
        if !narrators.contains(&n) {
            narrators.push(n);
        }
    }
    if narrators.is_empty()
        && let Some(c) = og
            .iter()
            .find_map(|x| rx::search(rx!(r"(?i)\bmit\s+(.+)$"), x).map(|c| c[1].to_string()))
    {
        narrators = rx::split(rx!(r"\s*(?:,|\bund\b|&)\s*"), &c)
            .into_iter()
            .map(|x| x.trim().to_string())
            .filter(|x| !x.is_empty())
            .collect();
    }
    let mut authors = people(&text, "Autor");
    if authors.is_empty() {
        // Argon lists the narrators as authors too – but an author may read the book himself
        let all = names(&ld["author"]);
        let only: Vec<String> = all.iter().filter(|a| !narrators.contains(a)).cloned().collect();
        authors = if only.is_empty() { all } else { only };
    }
    if authors.is_empty() {
        authors = credited;
    }
    if authors.is_empty() && og.len() >= 3 {
        authors = vec![og[1].clone()];
    }
    let runtime = [ld["duration"].as_str().unwrap_or_default().to_string()]
        .into_iter()
        .chain(fact(&text, "Laufzeit").into_iter().take(1))
        .chain(fact(&text, "Length").into_iter().take(1))
        .chain(fact_loose(&text, "Length").into_iter().filter_map(|v| v.into_iter().next()))
        .chain(rx::search(rx!(r"(?i)detail-facts__duration\D{1,80}?(\d+)\D{1,120}?unit\D{1,5}?H\b(?:\D{1,120}?duration\D{1,5}?(\d+))?"), html)
            .map(|c| format!("{} h {} min", &c[1], c.get(2).map_or("0", |m| m.as_str()))))
        .map(|x| minutes(&x))
        .find(|m| *m > 0)
        .unwrap_or(0);
    let isbn = [ld["isbn"].as_str().unwrap_or_default().to_string()]
        .into_iter()
        .chain(fact(&text, "ISBN").into_iter().take(1))
        .chain(pair(html, "ISBN"))
        .map(|x| digits(&x))
        .find(|d| d.len() == 13);
    // no product data, no number on the page: an overview the shop shows instead (Argon for an unknown ISBN)
    if ld.is_null() && runtime == 0 && isbn.is_none() {
        return None;
    }
    let isbn = isbn
        .or_else(|| rx::search(rx!(r"97[89][\d-]{10,14}"), url).map(|c| digits(&c[0])))
        .filter(|d| d.len() == 13)
        .unwrap_or_default();
    let cover = [
        &ld["image"],
        &ld["image"]["url"],
        &ld["image"][0],
        &ld["image"][0]["url"],
    ]
    .into_iter()
    .find_map(|v| v.as_str().filter(|x| x.starts_with("https://")).map(str::to_string))
    .or_else(|| Some(meta(html, "og:image")).filter(|x| x.starts_with("https://")))
    .map(|c| big_cover(&c));
    // what the page shows first: Penguin Random House's data says only "Audio" for "Random House Audio"
    let publisher = fact(&text, "Verlag")
        .into_iter()
        .next()
        .or_else(|| fact(&text, "Imprint").into_iter().next())
        .or_else(|| {
            fact_loose(&text, "Published by")
                .into_iter()
                .find_map(|v| v.into_iter().next())
        })
        .or_else(|| names(&ld["publisher"]).into_iter().next())
        .unwrap_or_else(|| p.name.to_string());
    let date = [ld["datePublished"].as_str().unwrap_or_default().to_string()]
        .into_iter()
        .chain(fact(&text, "Erscheinungstermin").into_iter().take(1))
        .chain(fact(&text, "Erscheinungsdatum").into_iter().take(1))
        .chain(fact(&text, "Veröffentlichung").into_iter().take(1))
        // Der Audio Verlag: "VERÖFFENTLICHUNG | 27.09.23" as a pair of fields, without a colon
        .chain(pair(html, "Veröffentlichung"))
        .chain(fact(&text, "Published").into_iter().take(1))
        .chain(
            fact_loose(&text, "Published on")
                .into_iter()
                .filter_map(|v| v.into_iter().next()),
        )
        .map(|x| iso_date(&x))
        .find(|x| !x.is_empty())
        .unwrap_or_default();
    let series = fact(&text, "Reihe").into_iter().next().unwrap_or_default();
    // "Das Känguru-Manifest (Die Känguru-Werke 2)": the volume in the title
    let position = rx::search(rx!(r"\(([^()]+?)\s+(\d{1,3})\)\s*$"), &title)
        .filter(|c| !series.is_empty() && c[1].trim().eq_ignore_ascii_case(series.trim()))
        .map(|c| c[2].to_string());
    let description = ld["description"]
        .as_str()
        .map(unescape)
        .filter(|x| !x.trim().is_empty())
        .unwrap_or_else(|| meta(html, "og:description"));
    // a description that only repeats the title is none
    let description = if title.starts_with(description.trim()) {
        String::new()
    } else {
        description
    };
    let format_type =
        if rx::is_match(rx!(r"(?i)\|\s*(?:Fassung|Format)\s*:?\s*\|\s*Ungekürzt"), &text) || ld["abridged"] == false {
            json!("unabridged")
        } else {
            Value::Null
        };
    let opt = |x: String| if x.is_empty() { Value::Null } else { json!(x) };
    // read without its address (a search that landed on the product page): the page's own
    let page_url = if url.is_empty() {
        Some(meta(html, "og:url"))
            .filter(|u| u.starts_with(&format!("https://{}/", p.host)))
            .unwrap_or_default()
    } else {
        url.to_string()
    };
    Some(crate::audible::book(
        p.key,
        json!({
            "id": if isbn.is_empty() { Value::Null } else { json!(format!("{}:{isbn}", p.key)) },
            "title": title, "authors": authors.into_iter().take(4).collect::<Vec<_>>(),
            "narrators": narrators.into_iter().take(8).collect::<Vec<_>>(),
            "series": opt(rx::sub(rx!(r"\s*\(\d+\)\s*$"), &series, "")),
            "series_position": position, "publisher": publisher,
            "release_date": opt(date), "runtime_min": runtime, "language": p.language, "format_type": format_type,
            "description": description, "isbn": opt(isbn), "cover_url": cover, "url": page_url,
        }),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_single_hour_is_read() {
        assert_eq!(minutes("1 Stunde 12 Minuten"), 72);
        assert_eq!(minutes("1 Stunde"), 60);
        assert_eq!(minutes("60 Stunden 0 Minuten"), 3600);
    }

    #[test]
    fn argon_hoerbuch_hamburg_and_dav_pages_read_alike() {
        let argon = r#"<meta property="og:title" content="Thomas-Mann-Box">
<script type="application/ld+json">{"@context":"https://schema.org","@type":["Audiobook","Book","Product"],"name":"Thomas-Mann-Box","author":[{"@type":"Person","name":"Thomas Mann"},{"@type":"Person","name":"Thomas Sarbacher"}],"image":"https://cdn.holtzbrinck-buchverlage.de/argon/public/x/U1_978-3-7324-1024-8.png?width=520&fit=crop"}</script>
<ul><li>Verlag: argon digital</li><li>Erscheinungstermin: 30.06.2025</li><li>Laufzeit: 60 Stunden 0 Minuten</li><li>ISBN: 978-3-7324-1024-8</li>
<li>Autor: <a>Thomas Mann</a></li><li>Sprecher:innen: <a>Thomas Sarbacher</a><a>Boris Aljinović</a></li></ul><p>Dieses E-Book ist barrierefrei:</p>"#;
        let b = parse_page(
            argon,
            "https://www.argon-verlag.de/hoerbuch/x-9783732410248",
            by_key("argon").unwrap(),
        )
        .unwrap();
        assert_eq!(
            (b["source"].as_str(), b["title"].as_str()),
            (Some("argon"), Some("Thomas-Mann-Box"))
        );
        assert_eq!(b["authors"], json!(["Thomas Mann"]));
        assert_eq!(b["narrators"], json!(["Thomas Sarbacher", "Boris Aljinović"]));
        assert_eq!(b["runtime_min"], 3600);
        assert_eq!(b["isbn"], "9783732410248");
        assert_eq!(b["publisher"], "argon digital");
        assert_eq!(b["release_date"], "2025-06-30");
        assert!(b["cover_url"].as_str().unwrap().contains("width=1200"));

        let hh = r#"<script type="application/ld+json">{"@context":"http:\/\/schema.org","@type":"Audiobook","name":"Das Känguru-Manifest (Die Känguru-Werke 2)","publisher":"Hörbuch Hamburg","isbn":"978-3-86909-075-7","datePublished":"12.08.2011","duration":"315","author":"Marc-Uwe Kling","readBy":["Marc-Uwe Kling"],"abridged":false}</script>
<meta property="og:image" content="https://www.hoerbuch-hamburg.de/wp-content/uploads/pondus/books/608/9783869090757.jpg">
<div>Fakten</div><div>Laufzeit:</div><div>315 Minuten</div><div>Reihe:</div><div>Die Känguru-Werke</div>"#;
        let b = parse_page(
            hh,
            "https://www.hoerbuch-hamburg.de/hoerbuch/das-kaenguru-manifest-9783869090757/",
            by_key("hoerbuchhamburg").unwrap(),
        )
        .unwrap();
        assert_eq!(b["title"], "Das Känguru-Manifest (Die Känguru-Werke 2)");
        assert_eq!(
            (b["authors"].clone(), b["narrators"].clone()),
            (json!(["Marc-Uwe Kling"]), json!(["Marc-Uwe Kling"]))
        );
        assert_eq!(
            (b["runtime_min"].as_i64(), b["format_type"].as_str()),
            (Some(315), Some("unabridged"))
        );
        assert_eq!(
            (b["series"].as_str(), b["release_date"].as_str()),
            (Some("Die Känguru-Werke"), Some("2011-08-12"))
        );
        assert_eq!(b["series_position"], "2");
        assert!(b["cover_url"].as_str().unwrap().ends_with("9783869090757.jpg"));

        let dav = r#"<meta property="og:title" content="Frühling der Revolution. Europa 1848/49 &#8211; Christopher Clark &#8211; Ungekürzte Lesung mit Frank Arnold &#8211; Hörbuch (Sachhörbuch) &#8211; Der Audio Verlag">
<meta property="og:image" content="https://nbg1.your-objectstorage.com/dav-production-uploads/uploads/2023/04/9783742429131.jpg">
<div class="detail-facts"><span class="detail-facts__duration">38</span>
<span class="detail-facts__duration-unit">H</span>
<span class="detail-facts__duration">51</span>
<span class="detail-facts__duration-unit">MIN</span>
<span class="detail-facts__item-key">ISBN</span><span class="detail-facts__item-value">978-3-7424-2914-8</span>
<span class="detail-facts__item-key">VERÖFFENTLICHUNG</span>
<span class="detail-facts__item-value">27.09.23</span></div>"#;
        let b = parse_page(
            dav,
            "https://der-audio-verlag.de/hoerbuecher/fruehling-der-revolution-clark-christopher-978-3-7424-2914-8/",
            by_key("dav").unwrap(),
        )
        .unwrap();
        assert_eq!(b["title"], "Frühling der Revolution. Europa 1848/49");
        assert_eq!(
            (b["authors"].clone(), b["narrators"].clone()),
            (json!(["Christopher Clark"]), json!(["Frank Arnold"]))
        );
        assert_eq!(
            (b["runtime_min"].as_i64(), b["isbn"].as_str()),
            (Some(38 * 60 + 51), Some("9783742429148"))
        );
        assert_eq!(b["release_date"], "2023-09-27");
    }

    #[test]
    fn english_publishers_pages_read_alike() {
        // Penguin Random House: a search for the number lands on the product page; the book is the page's main
        // entity, the credits and the length stand in the text without a colon
        let prh = r#"<meta property="og:url" content="https://www.penguinrandomhouse.com/books/677234/lessons-in-chemistry-by-bonnie-garmus/9780593507537"/>
<script type="application/ld+json">{"@context":"https:\/\/schema.org","@type":"WebPage","mainEntity":{"@type":"Book","author":"Bonnie Garmus","image":"https:\/\/images.penguinrandomhouse.com\/cover\/9780593507537","inLanguage":"English","isbn":"9780593507537","name":"Lessons in Chemistry","publisher":"Audio"}}</script>
<div>By <a>Bonnie Garmus</a></div><div>Read by <a>Miranda Raison</a>, <a>Bonnie Garmus</a> and <a>Pandora Sykes</a></div><span>Audiobook Download</span>
<h3>Product Details</h3><dl><dt>ISBN</dt><dd>9780593507537</dd><dt>Published on</dt><dd>Apr 05, 2022</dd><dt>Published by</dt><dd>Random House Audio</dd><dt>Length</dt><dd>11 Hours 56 Minutes</dd></dl>"#;
        let b = parse_page(prh, "", by_key("prh").unwrap()).unwrap();
        assert_eq!(
            (b["title"].as_str(), b["language"].as_str()),
            (Some("Lessons in Chemistry"), Some("English"))
        );
        assert_eq!(b["authors"], json!(["Bonnie Garmus"]));
        assert_eq!(
            b["narrators"],
            json!(["Miranda Raison", "Bonnie Garmus", "Pandora Sykes"])
        );
        assert_eq!(
            (b["runtime_min"].as_i64(), b["release_date"].as_str()),
            (Some(716), Some("2022-04-05"))
        );
        assert_eq!(b["publisher"], "Random House Audio");
        // the page names a small picture; the service has a 700-pixel JPEG of every cover
        assert_eq!(
            b["cover_url"],
            "https://images.penguinrandomhouse.com/cover/700jpg/9780593507537"
        );
        assert!(b["url"].as_str().unwrap().ends_with("/9780593507537"));

        let uk = r#"<meta property="og:title" content="Sexton Blake Versus the Master Crooks">
<meta property="og:image" content="https://cdn.penguin.co.uk/dam-assets/books/9781786182906/9781786182906-jacket-large.jpg">
<h1>Sexton Blake Versus the Master Crooks</h1><p>by <a>Mark Hodder</a>, <a>Colin Mace (Read by)</a></p><p>Format:</p><p>Audio Download</p>
<ul><li>Imprint: Penguin Audio</li><li>Published: 25/06/2020</li><li>ISBN: 9781786182906</li><li>Length: 529 minutes</li></ul>"#;
        let b = parse_page(
            uk,
            "https://www.penguin.co.uk/books/321455/x/9781786182906",
            by_key("penguinuk").unwrap(),
        )
        .unwrap();
        assert_eq!(
            (b["authors"].clone(), b["narrators"].clone()),
            (json!(["Mark Hodder"]), json!(["Colin Mace"]))
        );
        assert_eq!(
            (b["runtime_min"].as_i64(), b["isbn"].as_str()),
            (Some(529), Some("9781786182906"))
        );
        assert_eq!(
            (b["publisher"].as_str(), b["release_date"].as_str()),
            (Some("Penguin Audio"), Some("2020-06-25"))
        );
        assert!(b["cover_url"].as_str().unwrap().ends_with("-jacket-large.jpg"));
    }

    #[test]
    fn each_publisher_is_asked_only_for_numbers_of_its_language() {
        let asked = |isbn: &str| ALL.iter().filter(|p| p.serves(isbn)).map(|p| p.key).collect::<Vec<_>>();
        assert_eq!(asked("9783732410248"), ["argon", "dav", "hoerbuchhamburg"]);
        assert_eq!(asked("9780593507537"), ["prh", "penguinuk"]);
        assert_eq!(asked("9781786182906"), ["prh", "penguinuk"]);
        assert!(asked("9782070360024").is_empty()); // French
        // the picture services as big as they make them, others left alone
        assert_eq!(
            big_cover("https://cdn.holtzbrinck-buchverlage.de/argon/x.png?width=520&fit=crop"),
            "https://cdn.holtzbrinck-buchverlage.de/argon/x.png?width=1200&fit=crop"
        );
        assert_eq!(
            big_cover("https://example.org/c.jpg?width=300"),
            "https://example.org/c.jpg?width=300"
        );
    }

    #[test]
    fn an_overview_instead_of_the_product_is_no_candidate() {
        let page = r#"<title>Hörbücher | argon hörbuch</title><meta property="og:title" content="Hörbücher | argon hörbuch">
<a href="/hoerbuch/die-thomas-mann-box-9783732410248">x</a>"#;
        assert!(
            parse_page(
                page,
                "https://www.argon-verlag.de/hoerbuch/x-9783000000002",
                by_key("argon").unwrap()
            )
            .is_none()
        );
    }

    #[test]
    fn search_pages_yield_the_fitting_product_pages() {
        let dav = by_key("dav").unwrap();
        let html = r#"<a href="https://der-audio-verlag.de/hoerbuecher/die-jahre-ernaux-annie-978-3-7424-1032-0/">x</a>
<a href="https://der-audio-verlag.de/hoerbuecher/fruehling-der-revolution-europa-1848-49-clark-christopher-978-3-7424-2914-8/">y</a>
<a href="https://der-audio-verlag.de/hoerbuecher/fruehling-der-revolution-europa-1848-49-clark-christopher-978-3-7424-2914-8/">y</a>"#;
        let words: Vec<String> = ["Frühling", "der", "Revolution"]
            .iter()
            .map(|x| x.to_string())
            .collect();
        assert_eq!(dav.links(html, &words).len(), 1);
        assert!(dav.link_of(html, "9783742410320").unwrap().contains("die-jahre"));
        assert_eq!(
            dav.search_url("Frühling Clark").unwrap(),
            "https://der-audio-verlag.de/?s=Fr%C3%BChling+Clark"
        );
        assert_eq!(
            by_key("argon").unwrap().isbn_url("9783732410248").unwrap(),
            "https://www.argon-verlag.de/hoerbuch/x-9783732410248"
        );
        assert_eq!(of_name("Der Audio Verlag").map(|p| p.key), Some("dav"));
        assert_eq!(of_name("Argon Verlag").map(|p| p.key), Some("argon"));
        assert_eq!(of_host("hoerbuch-hamburg.de").map(|p| p.key), Some("hoerbuchhamburg"));
        // a pasted link from the publisher is read like one from a shop
        assert_eq!(
            crate::links::shop_of("https://www.argon-verlag.de/hoerbuch/thomas-mann-thomas-mann-box-9783732410248"),
            Some("argon")
        );
    }
}
