//! penguin.de – the shop of Penguin Random House (der Hörverlag, Random House Audio, …): the publisher's own data
//! for its audio books, with the cover, the series and its volume, and the runtime. Search is the shop's own
//! search page; each hit's product page carries everything (JSON-LD and the shop's tracking attribute).

use serde_json::{Value, json};

use crate::audible::unescape;
use crate::rx;

pub const HOST: &str = "www.penguin.de";
const BASE: &str = "https://www.penguin.de";

/// The address of the shop's search (the product tab) for one query.
pub fn search_url(query: &str) -> String {
    let params: Vec<(&str, String)> = [
        ("view", "asResultPage"),
        ("facetFilters", ""),
        ("docType", "PRHEdition"),
        ("pageNum", "0"),
        ("channelId", "4504"),
        ("page", "3294510"),
        ("query", query),
    ]
    .into_iter()
    .map(|(k, v)| (k, v.to_string()))
    .collect();
    format!(
        "{BASE}/service/search/penguin-de/2462916?{}",
        crate::audible::form(&params)
    )
}

/// The product page of an ISBN: the shop finds it by the number alone (the path's name part is ignored).
pub fn isbn_url(isbn13: &str) -> String {
    format!("{BASE}/buecher/x/buch/{isbn13}")
}

/// The audio book pages a search page links to, in its order, each edition once.
pub fn audio_links(html: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for path in rx::findall(rx!(r#"href="(/buecher/[^"/]+/hoerbuch[a-z0-9-]*/\d{13})""#), html) {
        let url = format!("{BASE}{path}");
        if !out.contains(&url) {
            out.push(url);
        }
    }
    out
}

/// The shop's tracking attribute ("key:value;key[]:value;…"): every value of each key. A description may itself
/// hold ";" – a piece that does not start with a key belongs to the value before it.
fn product_fields(html: &str) -> Vec<(String, String)> {
    let Some(raw) = rx::findall(rx!(r#"data-elb-product="([^"]*product_title:[^"]*)""#), html)
        .into_iter()
        .next()
    else {
        return Vec::new();
    };
    let text = unescape(&raw);
    let mut out: Vec<(String, String)> = Vec::new();
    for piece in text.split(';') {
        match rx::search(rx!(r"^([a-z][a-z0-9_-]*(?:\[\])?):(.*)$"), piece) {
            Some(c) => out.push((c[1].trim_end_matches("[]").to_string(), c[2].trim().to_string())),
            None => {
                if let Some(last) = out.last_mut() {
                    last.1.push(';');
                    last.1.push_str(piece);
                }
            }
        }
    }
    out
}

/// "24h 10min", "55min", "3h": minutes; 0 when the page names no runtime.
fn runtime(html: &str) -> i64 {
    let Some(c) = rx::search(rx!(r"Hördauer:\s*((?:\d+\s*h)?\s*(?:\d+\s*min)?)"), html) else {
        return 0;
    };
    let text = &c[1];
    let num = |re: &rx::Regex| rx::search(re, text).and_then(|c| c[1].parse::<i64>().ok()).unwrap_or(0);
    num(rx!(r"(\d+)\s*h")) * 60 + num(rx!(r"(\d+)\s*min"))
}

/// The cover in a useful size: the shop's picture service serves 600 px wide images too (the page shows 145–280).
fn big_cover(url: &str) -> String {
    rx::sub(rx!(r"(/resource/responsive-image/\d+/)\d+(/)"), url, "${1}600${2}")
}

/// One product page as a candidate; None when it is no audio book or the page is not a product page.
pub fn parse_page(html: &str, url: &str) -> Option<Value> {
    let ld: Value = rx::findall(
        rx!(r#"(?s)<script type="application/ld\+json">\s*(.*?)\s*</script>"#),
        html,
    )
    .iter()
    .filter_map(|j| serde_json::from_str::<Value>(j).ok())
    .find(|j| j["@type"].as_array().is_some_and(|t| t.iter().any(|x| x == "Book")))
    .unwrap_or(Value::Null);
    let fields = product_fields(html);
    let all = |key: &str| -> Vec<String> {
        fields
            .iter()
            .filter(|(k, v)| k == key && !v.is_empty())
            .map(|(_, v)| v.clone())
            .collect()
    };
    let one = |key: &str| all(key).into_iter().next().unwrap_or_default();
    let title = ld["name"]
        .as_str()
        .map(unescape)
        .filter(|x| !x.is_empty())
        .unwrap_or_else(|| one("product_title"));
    let minutes = runtime(html);
    let audio = ld["bookFormat"]
        .as_str()
        .is_some_and(|f| f.ends_with("AudiobookFormat"))
        || minutes > 0
        || matches!(
            one("format_type").as_str(),
            "MP3CD" | "CD" | "AUDIOCD" | "DOWNLOAD" | "AUDIODOWNLOAD"
        );
    if title.is_empty() || !audio {
        return None;
    }
    // narrators are linked as "Sprecher*innen: Name"; the tracking attribute lists them among the authors
    let narrators: Vec<String> = rx::findall(rx!(r#"title="Sprecher(?:\*innen|in|innen)?:\s*([^"]+)""#), html)
        .iter()
        .flat_map(|x| unescape(x).split(',').map(|n| n.trim().to_string()).collect::<Vec<_>>())
        .filter(|n| !n.is_empty())
        .fold(Vec::new(), |mut acc, n| {
            if !acc.contains(&n) {
                acc.push(n);
            }
            acc
        });
    let ld_authors: Vec<String> = ld["author"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|a| a["name"].as_str().map(unescape))
        .filter(|n| !n.is_empty())
        .collect();
    let authors: Vec<String> = if ld_authors.is_empty() {
        all("author_name")
            .into_iter()
            .filter(|n| !narrators.contains(n))
            .collect()
    } else {
        ld_authors
    };
    let isbn: String = {
        let ean = one("ean");
        let raw = if ean.is_empty() {
            ld["isbn"].as_str().unwrap_or_default().to_string()
        } else {
            ean
        };
        raw.chars().filter(char::is_ascii_digit).collect()
    };
    let date = {
        let d = one("publication_date"); // "18/10/2021"
        match rx::search(rx!(r"^(\d{1,2})[/.](\d{1,2})[/.](\d{4})$"), &d) {
            Some(c) => format!("{}-{:0>2}-{:0>2}", &c[3], &c[2], &c[1]),
            None => ld["datePublished"]
                .as_str()
                .and_then(|x| rx::search(rx!(r"(\d{4})"), x).map(|c| c[1].to_string()))
                .unwrap_or_default(),
        }
    };
    let series = rx::sub(rx!(r"(?i)[-\s]+reihe$"), &one("book-series_name"), "");
    let position = one("book-series_number");
    let cover = ld["image"]
        .as_str()
        .map(str::to_string)
        .or_else(|| all("image_02").into_iter().next())
        .or_else(|| all("image_01").into_iter().next())
        .map(|c| big_cover(&c));
    let page = ld["url"]
        .as_str()
        .filter(|u| u.starts_with(BASE))
        .map(str::to_string)
        .unwrap_or_else(|| url.to_string());
    let description = {
        let d = one("description");
        if d.is_empty() {
            ld["description"].as_str().map(unescape).unwrap_or_default()
        } else {
            d
        }
    };
    let opt = |x: String| if x.is_empty() { Value::Null } else { json!(x) };
    Some(crate::audible::book(
        "penguin",
        json!({
            "id": if isbn.is_empty() { Value::Null } else { json!(format!("penguin:{isbn}")) },
            "title": title, "authors": authors.into_iter().take(4).collect::<Vec<_>>(),
            "narrators": narrators.into_iter().take(6).collect::<Vec<_>>(),
            "series": opt(series.trim().to_string()),
            "series_position": crate::audible::series_position(&json!(position)),
            "publisher": ld["publisher"]["name"].as_str().map(unescape).filter(|x| !x.is_empty()).or_else(|| Some(one("publisher_name")).filter(|x| !x.is_empty())),
            "release_date": opt(date), "runtime_min": minutes, "language": "German",
            "description": description, "isbn": opt(isbn), "cover_url": cover, "url": page,
            "genres": all("product_category").into_iter().take(3).collect::<Vec<_>>(),
        }),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE: &str = r#"<html><head><link rel="canonical" href="https://www.penguin.de/buecher/frank-schaetzing-der-schwarm/hoerbuch-mp3-cd/9783844511093">
<script type="application/ld+json">{"@context":"http://schema.org","@type":"BreadcrumbList"}</script>
<script type="application/ld+json">
{"@context":"http://schema.org","@type":["Book","Product"],"author":[{"@type":"Person","name":"Frank Schätzing"}],"publisher":{"@type":"Organization","name":"der Hörverlag"},"isbn":"978-3-8445-1109-3","name":"Der Schwarm","datePublished":"09.03.2014","url":"https://www.penguin.de/buecher/frank-schaetzing-der-schwarm/hoerbuch-mp3-cd/9783844511093","image":"https://www.penguin.de/resource/responsive-image/390160/280/49/schaetzing-fder-schwarm-lesung-4mp3-144333-jpg.jpg","bookFormat":"https://schema.org/AudiobookFormat"}
</script></head><body>
<div data-elb-product="author_name[]:Frank Schätzing;author_name[]:Stefan Kaminski;publisher_name:der Hörverlag;description:Ein Fischer verschwindet; die Wale &amp; die Würmer.;product_title:Der Schwarm;format_type:MP3CD;ean:9783844511093;publication_date:10/03/2014;product_category[]:Krimi &amp; Thriller"></div>
<a href="/autoren/stefan-kaminski/209465" title="Sprecher*innen: Stefan Kaminski">Stefan Kaminski</a>
<dd>Ausgabe: Lesung, Hörbuch MP3 CD, 4 CDs , Hördauer: 38h 7min</dd></body></html>"#;

    #[test]
    fn a_product_page_is_a_candidate_with_cover_runtime_and_narrator() {
        let b = parse_page(PAGE, "https://www.penguin.de/buecher/x/hoerbuch/9783844511093").unwrap();
        assert_eq!(b["source"], "penguin");
        assert_eq!(b["title"], "Der Schwarm");
        assert_eq!(b["authors"], json!(["Frank Schätzing"]));
        assert_eq!(b["narrators"], json!(["Stefan Kaminski"]));
        assert_eq!(b["runtime_min"], 38 * 60 + 7);
        assert_eq!(b["isbn"], "9783844511093");
        assert_eq!(b["publisher"], "der Hörverlag");
        assert_eq!(b["release_date"], "2014-03-10");
        assert_eq!(
            b["cover_url"],
            "https://www.penguin.de/resource/responsive-image/390160/600/49/schaetzing-fder-schwarm-lesung-4mp3-144333-jpg.jpg"
        );
        assert_eq!(
            b["url"],
            "https://www.penguin.de/buecher/frank-schaetzing-der-schwarm/hoerbuch-mp3-cd/9783844511093"
        );
        assert_eq!(b["description"], "Ein Fischer verschwindet; die Wale & die Würmer.");
        assert_eq!(b["genres"], json!(["Krimi & Thriller"]));
    }

    #[test]
    fn a_series_volume_and_authors_without_json_ld_authors() {
        // an anthology: no author in the JSON-LD, the tracking attribute names the editors; the series is "…-Reihe"
        let page = r#"<script type="application/ld+json">{"@type":["Book","Product"],"name":"Jahrhundertstimmen 1900-1945 - Deutsche Geschichte in über 200 Originalaufnahmen","isbn":"978-3-8445-1518-3","bookFormat":"https://schema.org/AudiobookFormat"}</script>
<div data-elb-product="author_name[]:Ulrich Herbert;author_name[]:Hans Sarkowicz;book-series_name:Jahrhundertstimmen-Reihe;book-series_number:1;image_01:https://www.penguin.de/resource/responsive-image/580376/145/44/j.jpg;product_title:Jahrhundertstimmen 1900-1945;ean:9783844515183"></div>
Hördauer: 24h 10min"#;
        let b = parse_page(page, "https://www.penguin.de/buecher/x/hoerbuch/9783844515183").unwrap();
        assert_eq!(
            b["title"],
            "Jahrhundertstimmen 1900-1945 - Deutsche Geschichte in über 200 Originalaufnahmen"
        );
        assert_eq!(b["authors"], json!(["Ulrich Herbert", "Hans Sarkowicz"]));
        assert_eq!(b["series"], "Jahrhundertstimmen");
        assert_eq!(b["series_position"], "1");
        assert_eq!(b["runtime_min"], 24 * 60 + 10);
        assert_eq!(
            b["cover_url"],
            "https://www.penguin.de/resource/responsive-image/580376/600/44/j.jpg"
        );
        assert_eq!(b["url"], "https://www.penguin.de/buecher/x/hoerbuch/9783844515183");
    }

    #[test]
    fn a_printed_book_or_a_foreign_page_is_no_candidate() {
        let print = r#"<script type="application/ld+json">{"@type":["Book","Product"],"name":"Der Schwarm","bookFormat":"https://schema.org/Paperback"}</script>
<div data-elb-product="product_title:Der Schwarm;format_type:TB;ean:9783596704439"></div>"#;
        assert!(parse_page(print, "https://www.penguin.de/b").is_none());
        assert!(parse_page("<html>Seite nicht gefunden</html>", "https://www.penguin.de/b").is_none());
    }

    #[test]
    fn the_search_page_yields_the_audio_editions_once() {
        let html = r#"<a href="/buecher/frank-schaetzing-der-schwarm/hoerbuch-download/9783844501414">a</a>
<a href="/buecher/frank-schaetzing-der-schwarm/hoerbuch-download/9783844501414">b</a>
<a href="/buecher/frank-schaetzing-der-schwarm/taschenbuch/9783596704439">c</a>
<a href="/buecher/frank-schaetzing-der-schwarm/hoerbuch-mp3-cd/9783844511093">d</a>"#;
        assert_eq!(
            audio_links(html),
            vec![
                "https://www.penguin.de/buecher/frank-schaetzing-der-schwarm/hoerbuch-download/9783844501414",
                "https://www.penguin.de/buecher/frank-schaetzing-der-schwarm/hoerbuch-mp3-cd/9783844511093",
            ]
        );
        assert!(
            search_url("Der Schwarm").contains("query=Der+Schwarm")
                || search_url("Der Schwarm").contains("query=Der%20Schwarm")
        );
    }
}
