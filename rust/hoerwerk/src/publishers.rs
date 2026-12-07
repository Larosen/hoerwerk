//! The audio book publishers' own pages (Argon, Der Audio Verlag, Hörbuch Hamburg): the publisher knows its
//! editions best – cover, runtime, narrators, ISBN. One reader for all of them (JSON-LD, the page's list of facts
//! "Laufzeit: 315 Minuten", the page title as a last resort); per publisher only where to search and how its
//! product pages look.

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
}

pub const ALL: [Publisher; 3] = [
    Publisher {
        key: "argon",
        name: "Argon",
        host: "www.argon-verlag.de",
        search: None,
        by_isbn: Some("https://www.argon-verlag.de/hoerbuch/x-{isbn}"),
        link: r#"href="((?:https://www\.argon-verlag\.de)?/hoerbuch/[a-z0-9-]+-97[89]\d{10})""#,
        known_as: &["argon"],
    },
    Publisher {
        key: "dav",
        name: "Der Audio Verlag",
        host: "der-audio-verlag.de",
        search: Some("https://der-audio-verlag.de/?s={q}"),
        by_isbn: None,
        link: r#"href="(https://der-audio-verlag\.de/hoerbuecher/[a-z0-9-]+-97[89]-[\d-]{11,13}/)""#,
        known_as: &["audio verlag", "dav"],
    },
    Publisher {
        key: "hoerbuchhamburg",
        name: "Hörbuch Hamburg",
        host: "www.hoerbuch-hamburg.de",
        search: Some("https://www.hoerbuch-hamburg.de/?s={q}"),
        by_isbn: None,
        link: r#"href="(https://www\.hoerbuch-hamburg\.de/hoerbuch/[a-z0-9-]+-97[89]\d{10}/)""#,
        known_as: &["hörbuch hamburg", "silberfisch", "osterwold"],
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

    pub fn isbn_url(&self, isbn13: &str) -> Option<String> {
        self.by_isbn.map(|u| u.replace("{isbn}", isbn13))
    }
}

/// "60 Stunden 0 Minuten", "315 Minuten", "38 H 51 MIN", "5 Std. 15 Min.", "PT5H15M", "315": minutes.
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
    num(rx!(r"(?i)(\d+)\s*(?:stunden|std\.?|h)\b")) * 60 + num(rx!(r"(?i)(\d+)\s*(?:minuten|min\.?)"))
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

/// The people after a label: the names up to the first text that is no name (the description after the list).
fn people(text: &str, label: &str) -> Vec<String> {
    fact(text, label)
        .into_iter()
        .map(|n| n.trim_end_matches(',').trim().to_string())
        .take_while(|n| rx::is_match(rx!(r"^\p{Lu}[\p{L}.'’ -]{1,48}$"), n) && n.split(' ').count() <= 5)
        .collect()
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
        let all: Vec<Value> = match &j["@graph"] {
            Value::Array(g) => g.clone(),
            _ => vec![j.clone()],
        };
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
                rx!(r"\s+[-–|]\s+(?:Hörbuch Hamburg|Argon Verlag|Der Audio Verlag)\s*$"),
                x.trim(),
                "",
            )
        })?;
    let mut narrators = names(&ld["readBy"]);
    for n in people(&text, "Sprecher") {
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
    if authors.is_empty() && og.len() >= 3 {
        authors = vec![og[1].clone()];
    }
    let runtime = [ld["duration"].as_str().unwrap_or_default().to_string()]
        .into_iter()
        .chain(fact(&text, "Laufzeit").into_iter().take(1))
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
    let cover = [&ld["image"], &ld["image"]["url"]]
        .into_iter()
        .find_map(|v| v.as_str().map(str::to_string))
        .or_else(|| Some(meta(html, "og:image")).filter(|x| !x.is_empty()))
        // the publishers' picture services make it as big as asked
        .map(|c| rx::sub(rx!(r"([?&]width=)\d+"), &c, "${1}1200"));
    let publisher = names(&ld["publisher"])
        .into_iter()
        .next()
        .or_else(|| fact(&text, "Verlag").into_iter().next())
        .unwrap_or_else(|| p.name.to_string());
    let date = [ld["datePublished"].as_str().unwrap_or_default().to_string()]
        .into_iter()
        .chain(fact(&text, "Erscheinungstermin").into_iter().take(1))
        .chain(fact(&text, "Erscheinungsdatum").into_iter().take(1))
        .chain(fact(&text, "Veröffentlichung").into_iter().take(1))
        // Der Audio Verlag: "VERÖFFENTLICHUNG | 27.09.23" as a pair of fields, without a colon
        .chain(pair(html, "Veröffentlichung"))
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
    Some(crate::audible::book(
        p.key,
        json!({
            "id": if isbn.is_empty() { Value::Null } else { json!(format!("{}:{isbn}", p.key)) },
            "title": title, "authors": authors.into_iter().take(4).collect::<Vec<_>>(),
            "narrators": narrators.into_iter().take(8).collect::<Vec<_>>(),
            "series": opt(rx::sub(rx!(r"\s*\(\d+\)\s*$"), &series, "")),
            "series_position": position, "publisher": publisher,
            "release_date": opt(date), "runtime_min": runtime, "language": "German", "format_type": format_type,
            "description": description, "isbn": opt(isbn), "cover_url": cover, "url": url,
        }),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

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
