//! Robustness: every parser that sees text or bytes from outside – downloads, indexers, shops, web pages, folder
//! names, tags – gets thousands of broken, cut and random inputs. None may panic or take long, and the path of a
//! book always stays inside the library. Seeded: a failure names its round and repeats the same way.
//! More rounds: HOERWERK_FUZZ_ROUNDS=20000 cargo test robust

#![cfg(test)]

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Component, Path};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

/// xorshift64* – small, fast, and the same on every machine.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    fn below(&mut self, n: usize) -> usize {
        if n == 0 { 0 } else { (self.next() % n as u64) as usize }
    }
    fn pick<'a, T>(&mut self, xs: &'a [T]) -> &'a T {
        &xs[self.below(xs.len())]
    }
    fn float(&mut self) -> f64 {
        *self.pick(&[
            0.0,
            -1.0,
            1.0,
            0.5,
            3600.0,
            1e12,
            -1e12,
            f64::NAN,
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::MIN_POSITIVE,
        ]) * if self.below(2) == 0 {
            1.0
        } else {
            self.below(100_000) as f64 / 7.0
        }
    }
}

/// Pieces that tend to break parsers: empty, control and combining characters, right-to-left, emoji, path parts,
/// brackets, entities, huge numbers – and words the parsers look for.
const ODD: &[&str] = &[
    "",
    " ",
    "\0",
    "\u{FEFF}",
    "\u{202E}",
    "e\u{301}",
    "ß",
    "İ",
    "ǅ",
    "🎧",
    "\u{FFFD}",
    "..",
    "../",
    "/",
    "\\",
    "%",
    "{",
    "}",
    "{title}",
    "{series_position:99}",
    "[",
    "]",
    "(",
    ")",
    "-",
    "–",
    "—",
    ":",
    ";",
    "\"",
    "'",
    "<",
    ">",
    "&amp;",
    "&#0;",
    "&#x110000;",
    "\r\n",
    "\t",
    "1",
    "0",
    "-1",
    "99999999999999999999",
    "1.5",
    "NaN",
    "Band",
    "Folge",
    "CD",
    "Teil",
    "Vol.",
    "Hörbuch",
    "ungekürzt",
    "ISBN",
    "978-3-",
    "B0",
    "(5)",
    "neu",
    "<![CDATA[",
    "]]>",
    "<!--",
    "endobj",
    "stream",
    "endstream",
    "obj",
    "BT",
    "ET",
    "Tj",
    "TJ",
    "/FlateDecode",
    "<<",
    ">>",
    "R",
    "%PDF",
    "\\(",
    "\\)",
    "\\377",
];

fn mutate(rng: &mut Rng, seed: &[u8]) -> Vec<u8> {
    let mut v = seed.to_vec();
    for _ in 0..1 + rng.below(8) {
        let at = rng.below(v.len() + 1);
        match rng.below(7) {
            0 => v.truncate(at),
            1 if !v.is_empty() => {
                let i = rng.below(v.len());
                v[i] ^= 1 << rng.below(8);
            }
            2 => {
                let odd = rng.pick(ODD).as_bytes().to_vec();
                v.splice(at..at, odd);
            }
            3 => {
                let end = (at + rng.below(64)).min(v.len());
                v.drain(at..end);
            }
            4 => {
                let end = (at + rng.below(256)).min(v.len());
                let piece = v[at..end].to_vec();
                for _ in 0..rng.below(20) {
                    v.splice(at..at, piece.iter().copied());
                }
            }
            5 => {
                let bytes: Vec<u8> = (0..rng.below(32)).map(|_| rng.next() as u8).collect();
                v.splice(at..at, bytes);
            }
            _ => v.splice(at..at, b"9".repeat(rng.below(40))).for_each(drop),
        }
    }
    v
}

fn text(rng: &mut Rng, seeds: &[&str]) -> String {
    let seed = rng.pick(seeds).as_bytes();
    String::from_utf8_lossy(&mutate(rng, seed)).into_owned()
}

fn rounds() -> usize {
    std::env::var("HOERWERK_FUZZ_ROUNDS")
        .ok()
        .and_then(|n| n.parse().ok())
        .unwrap_or(1500)
}

/// Run `check` on `n` generated inputs; a panic or a slow input fails with the input that caused it.
fn fuzz<T: std::fmt::Debug>(name: &str, seed: u64, n: usize, make: impl Fn(&mut Rng) -> T, check: impl Fn(&T)) {
    let mut rng = Rng(seed | 1);
    let limit = Duration::from_secs(if cfg!(debug_assertions) { 5 } else { 1 });
    for round in 0..n {
        let input = make(&mut rng);
        let started = Instant::now();
        let outcome = catch_unwind(AssertUnwindSafe(|| check(&input)));
        let shown: String = format!("{input:?}").chars().take(600).collect();
        assert!(outcome.is_ok(), "{name}: panicked in round {round} on {shown}");
        assert!(
            started.elapsed() < limit,
            "{name}: {:?} in round {round} on {shown}",
            started.elapsed()
        );
    }
}

const NAMES: &[&str] = &[
    "Die.drei.Fragezeichen.Folge.001-050.German.MP3.2019",
    "Perry Rhodan Silber Edition 01-10 (Hörbuch)",
    "Anna Muster - Die Reihe 03 - Der Titel (ungekürzt)",
    "Harry.Potter.Band.1-7.Komplett.German.Hoerbuch.2018-GROUP",
    "Stephenie Meyer-Twilight-Saga 5 - Biss zum Abendrot",
    "Doyle, Arthur Conan - Sherlock Holmes Teil 2 CD1",
    "E. T. A. Hoffmann - Der Sandmann (gelesen von Max Muster) 2012 ISBN 978-3-8371-5049-2",
    "Homer-De Odyssee op Koelsch-BEISPIEL",
];

fn book(rng: &mut Rng) -> Value {
    let mut field = |seeds: &[&str]| -> Value {
        match rng.below(6) {
            0 => Value::Null,
            1 => json!(rng.below(1000)),
            2 => json!([text(rng, seeds), text(rng, seeds)]),
            _ => json!(text(rng, seeds)),
        }
    };
    json!({
        "title": field(&["Der Titel", "Biss zum Abendrot, Band 4", "Teil 1: Anfang"]),
        "subtitle": field(&["Die Reihe 3", "Ein Roman"]),
        "authors": field(&["Anna Muster", "Doyle, Arthur Conan", "E.T.A. Hoffmann"]),
        "narrators": field(&["Max Muster", "Eva Sprecherin"]),
        "series": field(&["Die Reihe", "Die drei ???"]),
        "series_position": field(&["3", "1.5", "03-05"]),
        "release_date": field(&["2019-03-01", "1999"]),
        "asin": field(&["B0ABC12345", "3837150492"]),
        "language": field(&["german", "english", "deutsch"]),
        "runtime_length_min": field(&["600", "0"]),
        "genres": field(&["Krimi", "Fantasy"]),
        "publisher": field(&["Der Hörverlag"]),
    })
}

#[test]
fn names_and_numbers_from_outside() {
    let n = rounds();
    fuzz(
        "isbn",
        1,
        n,
        |r| {
            text(
                r,
                &["978-3-8371-5049-2", "ISBN 3-499-23300-X", "B0ABC12345", "3257228007"],
            )
        },
        |s| {
            let _ = crate::isbn::normalize(s);
            let _ = crate::isbn::in_asin(s);
            let _ = crate::isbn::find_in(&[s.as_str(), s.as_str()]);
        },
    );
    fuzz(
        "release names",
        2,
        n,
        |r| (text(r, NAMES), book(r), r.float()),
        |(name, b, secs)| {
            let pack = crate::packs::pack_info(name);
            let _ = crate::packs::volume_of(name, pack.as_ref());
            let _ = crate::packs::title_of(name, pack.as_ref());
            for f in [
                crate::releases::clean_title,
                crate::releases::searchable,
                crate::releases::same_name,
                crate::releases::surname,
                crate::releases::series_core,
                crate::releases::guess_language,
                crate::releases::name_surname,
            ] {
                let _ = f(name);
            }
            let _ = crate::releases::title_words(name);
            let _ = crate::releases::release_volumes(name, b);
            let _ = crate::releases::name_doubt(name, b);
            let _ = crate::releases::folder_rest(name, b);
            let _ = crate::releases::name_adds_to_title(name, b);
            let _ = crate::releases::mismatch(name, b, *secs);
            let _ = crate::releases::search_stages(b);
            let _ = crate::releases::book_language(b);
            let release = json!({"title": name, "size": *secs, "pub_date": *secs, "indexer": "x"});
            let _ = crate::releases::evaluate(&release, b, "german", true, std::slice::from_ref(name), true);
            let _ = crate::edition::production_marked(name);
            let _ = crate::edition::named_readers(name);
            let _ = crate::edition::tag_names(name);
            let _ = crate::edition::jaro_winkler(name, &crate::releases::clean_title(name));
            let _ = crate::edition::release_conflict(name, *secs, b);
            let _ = crate::edition::content_conflict(name, b);
            let _ = crate::text::fix_mojibake(name);
            let _ = crate::text::repair_mojibake(name);
            let _ = crate::filing::folder_keys(name);
        },
    );
    fuzz(
        "addresses and dates",
        3,
        n,
        |r| {
            text(
                r,
                &[
                    "192.168.0.0/16, 10.0.0.1, fd00::/8",
                    "audio.example.de, tower",
                    "Tue, 15 Nov 1994 08:12:31 GMT",
                ],
            )
        },
        |s| {
            let _ = crate::config::parse_networks(s);
            let _ = crate::config::parse_hosts(s);
            let _ = crate::usenet::parse_http_date(s);
            let _ = crate::settings::public_url(s);
        },
    );
}

#[test]
fn chapters_from_files_and_shops() {
    fuzz(
        "chapters",
        4,
        rounds(),
        |r| {
            let names: Vec<String> = (0..r.below(12))
                .map(|_| {
                    text(
                        r,
                        &[
                            "01 - Kapitel 1.mp3",
                            "CD2/Track 03",
                            "Teil 1: Der Anfang",
                            "Kapitel 12",
                            "Intro",
                        ],
                    )
                })
                .collect();
            let starts: Vec<f64> = (0..names.len()).map(|_| r.float()).collect();
            let txt = text(
                r,
                &[
                    "00:00:00.000 Kapitel 1\n00:12:34.500 Kapitel 2\n",
                    "CHAPTER01=00:00:00.000\nCHAPTER01NAME=Eins\n",
                ],
            );
            (names, starts, r.float(), txt)
        },
        |(names, starts, len, txt)| {
            let known = vec!["Der Anfang".to_string()];
            let _ = crate::chapters::looks_generic(names);
            let _ = crate::chapters::chapter_titles(names, "Der Titel");
            let _ = crate::chapters::clean_titles(names, &known, "");
            let _ = crate::chapters::clean_titles(names, &known, "en");
            for n in names {
                let _ = crate::chapters::is_generic(n);
                let _ = crate::chapters::chapter_title(n, Some(n), "auto");
                let _ = crate::chapters::chapter_title(n, None, "files");
            }
            let tracks: Vec<(String, f64)> = names.iter().cloned().zip(starts.iter().copied()).collect();
            let _ = crate::chapters::adopt_tracks(starts, *len, &tracks);
            let _ = crate::releases::chapter_agreement(starts, starts, *len, *len * 1.01);
            let _ = crate::encoder::parse_chapters_txt(txt);
        },
    );
}

#[test]
fn pages_and_feeds_from_the_web() {
    let rss = r#"<rss xmlns:newznab="http://www.newznab.com/DTD/2010/feeds/attributes/"><channel><item><title>Anna Muster - Titel</title><guid>1</guid><link>https://x/nzb/1</link><pubDate>Tue, 15 Nov 2024 08:12:31 GMT</pubDate><enclosure url="https://x/1.nzb" length="123456" type="application/x-nzb"/><newznab:attr name="size" value="123456"/><newznab:attr name="category" value="3030"/></item></channel></rss>"#;
    let page = r#"<html><head><meta property="og:title" content="Der Titel"><script type="application/ld+json">{"@type":"Audiobook","name":"Der Titel","author":[{"name":"Anna Muster"}],"readBy":{"name":"Max"},"duration":"PT10H5M","isbn":"9783837150492","datePublished":"2019-03-01"}</script></head><body><h1>Der Titel</h1></body></html>"#;
    let search = r#"{"docs":[{"title":"Der Titel","author_name":["Anna Muster"],"isbn":["9783837150492"],"first_publish_year":1999}],"numFound":1}"#;
    let review = "Anna Muster: „Der Titel“ – gelesen von Max Muster\n1. Anna Muster – Der Titel (Hörverlag)\nPlatz 3 (5) Der Titel";
    fuzz(
        "web",
        5,
        rounds(),
        |r| (text(r, &[rss, page, search, review]), r.below(4)),
        |(s, which)| {
            let _ = crate::usenet::parse_results(s.as_bytes(), "x");
            let _ = crate::links::parse_product_page(
                s,
                "https://www.example.de/buch",
                ["audible", "thalia", "x", ""][*which],
            );
            let _ = crate::free::parse_search(s.as_bytes());
            let _ = crate::discover::parse_review_title(s);
            let _ = crate::discover::parse_book_mentions(s);
            let _ = crate::discover::parse_pt_list(s);
            let _ = crate::discover::parse_dlf_month(s);
        },
    );
}

fn pdf_seed() -> Vec<u8> {
    use std::io::Write;
    let content = b"BT /F1 12 Tf 72 700 Td (3 \\(5\\)) Tj 0 -14 Td (Der Titel) Tj 20 -14 Td [(Anna) -250 (Muster)] TJ \
                    0 -14 Td <48c3b6726275636800> Tj ET";
    let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
    z.write_all(content).unwrap();
    let packed = z.finish().unwrap();
    let mut raw = b"%PDF-1.7\n1 0 obj\n<</Type/Page/Contents 2 0 R/Resources<</Font<</F1 4 0 R>>>>>>\nendobj\n\
                    2 0 obj\n<</Filter/FlateDecode/Length "
        .to_vec();
    raw.extend(format!("{}>>stream\n", packed.len()).as_bytes());
    raw.extend(packed);
    raw.extend(b"\nendstream\nendobj\n3 0 obj\n<</Type/Page/Contents 5 0 R>>\nendobj\n5 0 obj\n<</Length 40>>stream\n");
    raw.extend(content);
    raw.extend(
        b"\nendstream\nendobj\n4 0 obj\n<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>\nendobj\ntrailer\n%%EOF\n",
    );
    raw
}

#[test]
fn pdfs_from_the_web() {
    let seed = pdf_seed();
    assert!(
        crate::pdftext::pages(&seed).is_ok_and(|p| !p.is_empty()),
        "the seed is a readable PDF"
    );
    fuzz(
        "pdf",
        6,
        rounds(),
        |r| mutate(r, &seed),
        |raw| {
            let _ = crate::pdftext::objects(raw);
            let _ = crate::pdftext::pages(raw);
            let _ = crate::pdftext::best_list(raw);
        },
    );
}

/// Whatever the shop or the tags say and whatever the admin types as template: the folder stays below the library,
/// no part is "..", and no name is longer than a file system takes (255 bytes).
#[test]
fn a_book_never_lands_outside_the_library() {
    let root = Path::new("/audiobooks");
    let templates = [
        "{author}/[{series}/][{series_position:2} - ]{title}",
        "../../{title}",
        "/{author}/{title}",
        "{author}/{title}/{narrator}",
        "[{series}][{series_position:99}]",
        "{title}",
        "",
    ];
    fuzz(
        "filing",
        7,
        rounds(),
        |r| {
            let folder = if r.below(3) == 0 {
                text(r, &templates)
            } else {
                r.pick(&templates).to_string()
            };
            let file = if r.below(3) == 0 {
                text(r, &["{title}", "{author}/{title}", "{series_position:3} {title}"])
            } else {
                "{title}".into()
            };
            (book(r), folder, file)
        },
        |(b, folder_tpl, file_tpl)| {
            let (folder, file) = crate::filing::destination(root, b, folder_tpl, file_tpl, None);
            let rel = folder.strip_prefix(root).expect("below the library");
            assert!(
                rel.components().all(|c| matches!(c, Component::Normal(_))),
                "{folder:?}"
            );
            for part in rel.components() {
                assert!(part.as_os_str().len() <= 255, "folder part too long: {part:?}");
            }
            assert!(!file.contains('/') && !file.starts_with('.'), "{file:?}");
            assert!(file.len() <= 255, "file name too long ({} bytes): {file:?}", file.len());
            assert!(!crate::filing::sanitize(folder_tpl).contains('/'));
        },
    );
}

/// Tags of a downloaded file are read before anything else is known about it: a broken file must not take the worker
/// thread down. Needs ffmpeg for the first, valid file.
#[test]
fn broken_m4b_files() {
    let dir = std::env::temp_dir().join(format!("hw-robust-m4b-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let good = dir.join("good.m4b");
    let made = std::process::Command::new("ffmpeg")
        .args([
            "-v",
            "error",
            "-y",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:duration=2",
            "-c:a",
            "aac",
            "-b:a",
            "32k",
        ])
        .arg(&good)
        .status();
    if !made.is_ok_and(|s| s.success()) {
        eprintln!("ffmpeg missing – broken_m4b_files skipped");
        return;
    }
    let book = json!({"title": "Der Titel", "authors": ["Anna Muster"], "narrators": ["Max"], "series": "Reihe",
                      "series_position": "3", "description": "Text", "asin": "B0ABC12345"});
    hw_tags::write(
        &good,
        &book,
        &json!({}),
        Some(vec![0xFF, 0xD8, 0xFF, 0xE0, 0, 0, 0xFF, 0xD9]),
    )
    .unwrap();
    let seed = std::fs::read(&good).unwrap();
    let path = dir.join("broken.m4b");
    fuzz(
        "m4b tags",
        8,
        (rounds() / 5).max(50),
        |r| mutate(r, &seed),
        |raw| {
            std::fs::write(&path, raw).unwrap();
            let _ = hw_tags::read_book(&path);
            let _ = hw_tags::embedded_cover(&path);
        },
    );
    std::fs::remove_dir_all(&dir).unwrap();
}
