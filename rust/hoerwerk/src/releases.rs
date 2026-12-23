//! Is this release the requested book – and how good is it?
//! `evaluate` gives every indexer result a verdict with a reason a person can read.

use std::collections::BTreeSet;

use serde_json::{Value, json};

use crate::matching::{self, Reading};
use crate::quality;
use crate::rx;
use crate::rx::{findall, is_match, sub};
use crate::text::t;
use crate::words::match_words;

const STOP: [&str; 14] = [
    "der", "die", "das", "und", "ein", "eine", "the", "and", "von", "mit", "roman", "band", "teil", "folge",
];
const MIN_KBPS: i64 = 20;
const MAX_KBPS: i64 = 1600;
const LOW_KBPS: i64 = 48;
pub const SEARCH_BUDGET: usize = 9;

/// Python's round(): halves to even.
pub fn py_round(x: f64) -> i64 {
    x.round_ties_even() as i64
}

/// Python's round(x, 1), printed like Python prints a float ("8.0", "12.5").
fn py_round1(x: f64) -> String {
    format!("{:?}", (x * 10.0).round_ties_even() / 10.0)
}

fn s<'a>(v: &'a Value, k: &str) -> &'a str {
    v[k].as_str().unwrap_or("")
}

/// UK and US titles of the same book: "Philosopher's Stone" and "Sorcerer's Stone" are one name for the matching.
pub fn same_name(text: &str) -> String {
    sub(rx!(r"(?i)philosopher[’']?s?\b"), text, "Sorcerer")
}

/// The other title of a book that is published under two names (for searching), if it has one.
fn other_title(title: &str) -> Option<String> {
    is_match(rx!(r"(?i)sorcerer[’']?s?\b"), title)
        .then(|| sub(rx!(r"(?i)sorcerer([’']?s)?\b"), title, "Philosopher${1}"))
}

pub fn surname(name: &str) -> String {
    match_words(name).pop().unwrap_or_default()
}

pub fn title_words(title: &str) -> Vec<String> {
    match_words(&clean_title(title))
        .into_iter()
        .filter(|w| !STOP.contains(&w.as_str()) && w.chars().count() > 1)
        .collect()
}

/// The title as release names carry it: without the series remark the shops append.
pub fn clean_title(title: &str) -> String {
    let mut s = title.split_whitespace().collect::<Vec<_>>().join(" ");
    // BookBeat: "Folge 1: Von Idioten umzingelt!", "Bibi Blocksberg, Folge 100: Die große Hexenparty" – the number says
    // which one it is, the title comes after it
    let after = sub(
        rx!(r"(?i)^(?:[^:,]{2,60},\s*)?(?:folge|band|teil|episode|nr\.?)\s*\d{1,4}\s*[:\-–—]\s*(?=\S*\w)"),
        &s,
        "",
    );
    if is_match(rx!(r"\p{L}"), &after) {
        s = after;
    }
    loop {
        let a = sub(rx!(r"\s*[\(\[][^\(\)\[\]]*[\)\]]\s*$"), &s, "");
        let shorter = sub(
            rx!(r"(?i)\s*[,:\-–—]\s*(?:band|bd|teil|folge|buch|book|vol|volume|nr)\.?\s*\d{1,3}\s*$"),
            &a,
            "",
        );
        // "… - Gesprochen von Rufus Beck", "Tintenherz. Das Hörspiel", "…: 20th Anniversary Edition": which recording
        // or edition it is, not what the book is called
        let shorter = sub(
            rx!(
                r"(?i)(?:\s+[-–—]\s+|\s*[:,.]\s+)(?:(?:gesprochen|gelesen|vorgelesen|read|narrated)\s+(?:von|by)\b.*|(?:das\s+|ein\s+|der\s+)?(?:original[\s-]*)?(?:h(?:ö|oe)rspiel|h(?:ö|oe)rbuch|(?:psycho)?thriller|krimi|kriminalroman|roman|novelle|a\s+novel|unabridged|ungek(?:ü|ue)rzt\w*)|[^:–—]*\b(?:edition|ausgabe))\s*$"
            ),
            &shorter,
            "",
        )
        .trim()
        .to_string();
        if shorter == s || !is_match(rx!(r"\w"), &shorter) {
            return s;
        }
        s = shorter;
    }
}

/// The surname as written ("Nesbø", not "nesbo") – for searching.
pub fn name_surname(name: &str) -> String {
    findall(rx!(r"[^\W\d_][\w'’-]*"), name).pop().unwrap_or_default()
}

/// "Ein Bodenstein-Kirchhoff-Krimi" -> "Bodenstein Kirchhoff" – what release names call the series.
pub fn series_core(series: &str) -> String {
    let mut s = clean_title(series);
    for _ in 0..3 {
        s = sub(
            rx!(r"(?i)^(?:ein|eine|der|die|das|a|an|the)\s+|[\s-]+(?:krimi|thriller|roman|reihe|serie|saga|series|fall|f(?:ä|ae)lle|mystery|novel)s?$"),
            &s,
            "",
        )
        .trim()
        .to_string();
    }
    sub(rx!(r"[-–&+/]"), &s, " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// What to ask the indexers for a book, in rounds – the next round only when the one before found nothing that fits.
/// Characters a file name cannot carry, as release names write them: "Die drei ???" is "Die drei Fragezeichen".
pub fn searchable(text: &str) -> String {
    let t = sub(rx!(r"\?\?\?"), text, "Fragezeichen");
    sub(rx!(r"!!!"), &t, "Ausrufezeichen")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// An episode of a radio play series ("Die drei ??? 3"): the release names the series and the episode number, but
/// hardly ever the author of the book behind it.
pub fn series_episode(name: &str, book: &Value, words: &BTreeSet<String>) -> bool {
    let series = title_words(&series_core(&matching::series_name(book)));
    let Some(v) = volumes(book).or_else(|| title_volume(book)) else {
        return false;
    };
    if series.is_empty() || !series.iter().all(|w| words.contains(w)) {
        return false;
    }
    if release_volumes(name, book).contains(&v) {
        return true;
    }
    let plain = sub(rx!(r"[-_.+]"), name, " ");
    fancy_regex::Regex::new(&format!(
        r"(?i)(?:\b|(?<=\D))(?:f|folge\s*|fall\s*|nr\.?\s*)?0*{v}(?=\D|$)"
    ))
    .is_ok_and(|re| re.is_match(&plain).unwrap_or(false))
}

/// Words in release names that say nothing about which work it is (format, language, edition, packaging).
const NOISE: &[&str] = &[
    "dolby",
    "atmos",
    "radio",
    "drama",
    "flac",
    "mp3",
    "m4b",
    "m4a",
    "aac",
    "ogg",
    "opus",
    "web",
    "webrip",
    "khz",
    "bit",
    "audiobook",
    "audiobooks",
    "abook",
    "audio",
    "book",
    "hoerbuch",
    "horbuch",
    "hoerbuecher",
    "horbucher",
    "hoerspiel",
    "horspiel",
    "lesung",
    "ungekuerzt",
    "ungekurzt",
    "ungekuerzte",
    "ungekurzte",
    "gekuerzt",
    "gekurzt",
    "gekuerzte",
    "gekurzte",
    "unabridged",
    "abridged",
    "german",
    "deutsch",
    "english",
    "proper",
    "repack",
    "retail",
    "edition",
    "complete",
    "komplett",
    "gesamtausgabe",
    "original",
    "remastered",
    "limited",
    "reissue",
    "internal",
    "digital",
    "kbps",
    "stereo",
    "mono",
    "read",
    "liest",
    "gelesen",
    "sprecher",
    "narrated",
    "full",
    "cast",
    "dramatized",
    "dramatisiert",
    "staffel",
    "kapitel",
    "chapters",
    "bonus",
    "collection",
    "sammlung",
    "ebook",
    "folge",
    "teil",
    "band",
    "vol",
    "volume",
    "book",
    "buch",
    "special",
    "fassung",
    "version",
    "ausgabe",
    "sonderausgabe",
    "neuausgabe",
    "sonderedition",
    "lesefassung",
    "horfassung",
    "autorenlesung",
    "gesprochen",
    "vorgelesen",
    "narrator",
    "autor",
    "autorin",
    "thriller",
    "psychothriller",
    "krimi",
    "kriminalroman",
    "fantasy",
    "horror",
    "science",
    "fiction",
    "reihe",
    "serie",
    "series",
    "saga",
    "trilogie",
    "trilogy",
    "zyklus",
    "verlag",
    "horverlag",
    "audible",
    "argon",
    "lubbe",
    "random",
    "house",
    "penguin",
    "osterwold",
    "exklusiv",
    "exclusive",
    "bestseller",
    "stunden",
    "minuten",
    "hours",
    "minutes",
    "tracks",
    "files",
    "dateien",
    "discs",
    "disks",
    "chaptered",
    "kapitelmarken",
    "vollstandig",
    "vollstandige",
    "gebruder",
    "bruder",
    "prozent",
    "live",
];

/// A word of a release name that is packaging, not part of a title (folded like `match_words`).
pub fn says_nothing(word: &str) -> bool {
    STOP.contains(&word) || NOISE.contains(&word)
}

/// Like `name_doubt`, but only when the name contains the whole title and says more ("… - Stenkelfeld - Zugabe"
/// for "Stenkelfeld") – a folder name that says nothing about the title ("Unbekannt - Eigenes") is no reason.
pub fn name_adds_to_title(name: &str, book: &Value) -> Option<String> {
    let title = title_words(&same_name(s(book, "title")));
    let have: BTreeSet<String> = match_words(&same_name(name)).into_iter().collect();
    if title.is_empty() || !title.iter().all(|w| have.contains(w)) {
        return None;
    }
    name_doubt(name, book)
}

/// The part of a folder name that the book's title leaves out ("Harald Wehmeier & Detlev Gröning - Stenkelfeld -
/// Zugabe" for "Stenkelfeld": "Zugabe") – for filing it under a title of its own. Pieces that only name the author,
/// narrator, title or series, or say "Hörbuch"/"ungekürzt", are left out; None when nothing is left.
pub fn folder_rest(name: &str, book: &Value) -> Option<String> {
    let mut known: BTreeSet<String> = BTreeSet::new();
    let mut add = |text: &str| known.extend(match_words(&searchable(&same_name(text))));
    for a in strs_of(&book["authors"])
        .iter()
        .chain(strs_of(&book["narrators"]).iter())
    {
        add(a);
    }
    add(s(book, "title"));
    add(s(book, "subtitle"));
    add(s(book, "series"));
    let name = sub(rx!(r"-[A-Za-z0-9]{2,14}$"), name.trim(), "");
    let rest: Vec<String> = rx::split(rx!(r"\s+[-–—]\s+"), &name)
        .into_iter()
        .map(|p| p.trim().to_string())
        .filter(|p| {
            match_words(&same_name(p)).iter().any(|w| {
                !known.contains(w)
                    && !w.chars().all(|c| c.is_ascii_digit())
                    && !STOP.contains(&w.as_str())
                    && !NOISE.contains(&w.as_str())
            })
        })
        .collect();
    (!rest.is_empty()).then(|| rest.join(" – "))
}

/// For automatic downloads: a release of a book with a short title that names more than author, narrator and
/// title is not taken by itself – it may be another work or adaptation. The first such word, or None.
pub fn name_doubt(name: &str, book: &Value) -> Option<String> {
    let title = title_words(&same_name(s(book, "title")));
    if title.is_empty() || title.len() > 2 {
        return None;
    }
    matching::other_word(name, book, &title)
}

fn strs_of(v: &Value) -> Vec<String> {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(|x| x.as_str().map(str::to_string))
        .collect()
}

/// The words of a search term as release names carry them. An indexer wants every word to be there, so each word
/// that may be spelled differently ("Ernährung", "Ernaehrung", "Gibt's") finds less and costs a search per spelling:
/// it is left out as long as two telling words remain. Signs go, too – "-" and "!" mean "not" at some indexers.
fn search_term(text: &str) -> String {
    let text = sub(rx!(r"[^\w\s'’]|_"), text, " ");
    let words: Vec<&str> = text.split_whitespace().collect();
    let words_before = words.len();
    let telling = |w: &str| w.chars().count() >= 3 && !match_words(w).iter().any(|x| STOP.contains(&x.as_str()));
    let plain: Vec<&str> = words
        .iter()
        .copied()
        .filter(|w| w.is_ascii() && !w.contains('\''))
        .collect();
    let mut kept = if plain.iter().filter(|w| telling(w)).count() >= 2 {
        plain
    } else {
        words
    };
    // more than six telling words only narrow the search
    if let Some((i, _)) = kept.iter().enumerate().filter(|(_, w)| telling(w)).nth(6) {
        kept.truncate(i);
    }
    // "Der Auftrag des" at the end of a shortened title
    let small = |w: &str| {
        !telling(w)
            || matches!(
                w.to_lowercase().as_str(),
                "des" | "den" | "dem" | "für" | "fuer" | "mit" | "aus" | "auf" | "for"
            )
    };
    while kept.len() < words_before
        && kept.len() > 1
        && kept
            .last()
            .is_some_and(|w| small(w) && !w.chars().any(|c| c.is_ascii_digit()))
    {
        kept.pop();
    }
    kept.join(" ").replace(['\'', '’'], "")
}

/// "AchtNacht" → "Acht Nacht": some releases write the two words apart.
fn written_apart(title: &str) -> String {
    sub(rx!(r"(?<=\p{Ll}{2})(?=\p{Lu}\p{Ll}{2})"), title, " ")
}

pub fn search_stages(book: &Value) -> Vec<Vec<String>> {
    let authors = matching::search_authors(book);
    let author = authors.first().cloned().unwrap_or_default();
    let sur = name_surname(&author);
    let series_name = series_core(&matching::series_name(book));
    let series = searchable(&series_name);
    let known: BTreeSet<String> = match_words(&series).into_iter().collect();
    let only_series = |text: &str| {
        !known.is_empty()
            && match_words(text)
                .iter()
                .all(|w| known.contains(w) || STOP.contains(&w.as_str()) || w.chars().all(|c| c.is_ascii_digit()))
    };
    let whole = searchable(&clean_title(s(book, "title")));
    // the title proper – unless it is only the series ("Eragon - Das Vermächtnis der Drachenreiter")
    let title = match matching::main_title(&whole) {
        Some((main, _)) if !only_series(&main) => main,
        _ => whole.clone(),
    };
    let with = |name: &str, text: &str| search_term(format!("{name} {text}").trim());
    let alone = search_term(&title);
    let enough = alone.split_whitespace().count() >= 2 || alone.chars().count() >= 8;
    let mut stages: Vec<Vec<String>> = Vec::new();
    let mut second = Vec::new();
    let both = with(&sur, &title);
    if enough && alone.is_ascii() && !both.is_ascii() {
        // "Schätzing" costs a search for each of its three spellings, "Der Schwarm" finds them all at once
        stages.push(vec![alone]);
        second.push(both);
    } else {
        stages.push(vec![both]);
        if enough {
            second.push(alone);
        }
    }
    // the title is a series and a number: the subtitle is what the book is called
    if only_series(&whole) {
        let subtitle = searchable(&clean_title(s(book, "subtitle")));
        // (not "Das Hörspiel Teil 1 von 2", which only tells the recording)
        let says = title_words(&subtitle)
            .iter()
            .any(|w| !says_nothing(w) && !w.chars().all(|c| c.is_ascii_digit()));
        if !only_series(&subtitle) && says {
            second.push(with(&sur, &subtitle));
        }
    }
    let apart = written_apart(&title);
    if apart != title {
        second.push(with(&sur, &apart));
    }
    if let Some(other) = other_title(&title) {
        second.push(with(&sur, &other));
    }
    // a series named with signs ("Die drei ???"): release names say "Die drei Fragezeichen 003", not the author
    if let Some(v) = volumes(book)
        && series != series_name
    {
        second.push(format!("{} {v:03}", search_term(&series)));
    }
    if let Some(brand) = matching::brand(book)
        && let Some(v) = title_volume(book)
    {
        // the author's place holds the name of the series ("Gregs Tagebuch")
        second.push(format!("{} {v}", search_term(&brand)));
    } else if !series.is_empty()
        && !sur.is_empty()
        && series.chars().count() >= 4
        && match_words(&series) != match_words(&title)
    {
        second.push(with(&sur, &series));
    }
    // an episode: the releases carry series and number, hardly ever who wrote it
    if matching::brand(book).is_none()
        && volumes(book).is_none()
        && !series.is_empty()
        && let Some(v) = title_volume(book)
    {
        second.push(format!("{} {v:03}", search_term(&series)));
    }
    // a title too short to ask for alone, and a release may name only the second author
    if !enough && let Some(other) = authors.get(1) {
        second.push(with(&name_surname(other), &title));
    }
    stages.push(second);
    let plain = match_words(&sur);
    stages.push(if author.is_empty() {
        Vec::new()
    } else if plain.last().is_some_and(|w| w.chars().count() >= 4) {
        vec![sur.clone()]
    } else {
        vec![author.clone()]
    });
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for stage in stages {
        let stage: Vec<String> = stage
            .into_iter()
            .filter(|q| !q.is_empty() && !seen.contains(&q.to_lowercase()))
            .collect();
        for q in &stage {
            seen.insert(q.to_lowercase());
        }
        if !stage.is_empty() {
            out.push(stage);
        }
    }
    out
}

/// "de", "en" or "" (unknown) – the language a request is for.
pub fn book_language(book: &Value) -> String {
    match s(book, "language").trim().to_lowercase().as_str() {
        "german" | "deutsch" | "de" => "de",
        "english" | "englisch" | "en" => "en",
        _ => "",
    }
    .into()
}

/// A book for somebody who looks for this language ("" = any); one the shop says nothing about stays in.
pub fn in_language(book: &Value, want: &str) -> bool {
    want.is_empty() || s(book, "language").trim().is_empty() || book_language(book) == want
}

const DE_WORDS: [&str; 27] = [
    "der",
    "die",
    "das",
    "und",
    "zum",
    "zur",
    "vom",
    "bis",
    "biss",
    "ein",
    "eine",
    "des",
    "den",
    "dem",
    "im",
    "auf",
    "aus",
    "mit",
    "nach",
    "hoerbuch",
    "horbuch",
    "ungekurzt",
    "gekurzt",
    "gelesen",
    "teil",
    "folge",
    "band",
];
const EN_WORDS: [&str; 12] = [
    "the",
    "of",
    "and",
    "in",
    "to",
    "a",
    "an",
    "unabridged",
    "narrated",
    "book",
    "audiobook",
    "edition",
];

/// "de"/"en" from the words of a release name without a language tag.
pub fn guess_language(name: &str) -> String {
    if is_match(rx!(r"[äöüÄÖÜß]"), name) {
        return "de".into();
    }
    let words = match_words(name);
    let de = words.iter().filter(|w| DE_WORDS.contains(&w.as_str())).count();
    let en = words.iter().filter(|w| EN_WORDS.contains(&w.as_str())).count();
    if de >= 2 && de > en {
        "de".into()
    } else if en >= 2 && en > de {
        "en".into()
    } else {
        String::new()
    }
}

/// The volume number of a book (int(float(series_position))) – None when there is none.
pub fn volumes(book: &Value) -> Option<i64> {
    let raw = match &book["series_position"] {
        Value::Null => String::new(),
        Value::String(x) => x.clone(),
        Value::Bool(false) => String::new(),
        other => other.to_string(),
    };
    let f: f64 = raw.replace(',', ".").trim().parse().ok()?;
    f.is_finite().then_some(f.trunc() as i64)
}

/// The number a book's own title gives when the shop names no series position: "…: Staffel 11", "Folge 3".
pub fn title_volume(book: &Value) -> Option<i64> {
    let text = format!("{} {}", s(book, "title"), s(book, "subtitle"));
    rx::search(
        rx!(r"(?i)\b(?:staffel|season|band|teil|folge|volume|vol\.?)\s*0*(\d{1,3})(?![\da-z])"),
        &text,
    )
    .and_then(|c| c.get(1).and_then(|m| m.as_str().parse().ok()))
    .filter(|n| *n > 0)
}

/// Volume numbers a release name states – after a volume word, or right after the series name.
pub fn release_volumes(name: &str, book: &Value) -> BTreeSet<i64> {
    stated_numbers(name, book, &matching::series_name(book))
}

/// Bit rates a name states without "kbps" – no part of anything.
const BARE_BITRATES: &[i64] = &[64, 96, 112, 128, 160, 192, 224, 256, 320];

/// "Das Buch der Unruhe 1": the book has no volume, yet the name numbers its title or names a volume – one part of
/// it, maybe. A number behind the series name of a book the shop gives no position is its volume and fine.
fn part_of_the_book(name: &str, book: &Value) -> Option<i64> {
    // "2. Auflage" is an edition
    let name = sub(rx!(r"(?i)\b\d+\s*\.?\s*(?:auflage|ausgabe|edition)\b"), name, " ");
    let own = match_words(&format!("{} {}", s(book, "title"), s(book, "subtitle")));
    stated_numbers(&name, book, "")
        .into_iter()
        .find(|n| !BARE_BITRATES.contains(n) && !own.contains(&n.to_string()))
}

/// The numbers behind a volume word, behind the words of the title and behind those of `series`.
fn stated_numbers(name: &str, book: &Value, series: &str) -> BTreeSet<i64> {
    // numbers that count something are no volume: "in über 200 Originalaufnahmen", "mehr als 50 Geschichten",
    // and a span of years is a period ("1900-1945")
    let name = sub(rx!(r"\b(?:1[5-9]|20)\d\d\s*[-–/]\s*(?:1[5-9]|20)\d\d\b"), name, " ");
    let name = sub(
        rx!(
            r"(?i)\b(?:über|ueber|mehr\s+als|rund|ca\.?|circa|etwa|fast|knapp|insgesamt|bis\s+zu|alle|sämtliche)\s+\d+"
        ),
        &name,
        " ",
    );
    let name = sub(
        rx!(
            r"(?i)\b\d+\s+(?:original)?(?:aufnahmen|geschichten|erzählungen|seiten|jahre|jahren|minuten|stunden|lieder|songs|gedichte|märchen|tracks|stimmen|briefe|reden|interviews|dokumente|beiträge|sketche|gags|witze|fälle|rezepte|tipps)\b"
        ),
        &name,
        " ",
    );
    // "2 CDs", "128 kbps", "14 Std.", "Kapitel 1-20" count or measure
    let name = matching::without_counts(&name);
    let text = sub(rx!(r"[-_.+]"), &name, " ");
    let mut found: BTreeSet<i64> = findall(
        rx!(r"(?i)(?:\b(?:band|bd|teil|folge|buch|book|vol|volume|nr|saga|reihe|serie|series|episode|ep|staffel|season)\b\.?|#)\s*0*(\d{1,3})(?![\da-z])"),
        &text,
    )
    .iter()
    .filter_map(|n| n.parse().ok())
    .collect();
    // "Die Drei Fragezeichen-F004": an episode
    found.extend(
        findall(rx!(r"(?i)(?<![a-z\d])f(\d{2,3})(?![\da-z])"), &text)
            .iter()
            .filter_map(|n| n.parse::<i64>().ok()),
    );
    // "S03E01 Der Killer von St. Pauli": the season of an episode
    found.extend(
        findall(rx!(r"(?i)\bs0*(\d{1,2})\s*e\d{1,3}\b"), &text)
            .iter()
            .filter_map(|n| n.parse::<i64>().ok()),
    );
    let mut anchors: BTreeSet<String> = BTreeSet::new();
    for w in match_words(&series_core(series))
        .into_iter()
        .chain(title_words(s(book, "title")))
    {
        if w.chars().count() >= 4 && !w.chars().all(|c| c.is_ascii_digit()) && !STOP.contains(&w.as_str()) {
            anchors.insert(w);
        }
    }
    let plain = match_words(&text).join(" ");
    // the number in the book's own title is no volume: "Passagier 23", "Kind 44"
    let own = match_words(&clean_title(s(book, "title")));
    for w in anchors {
        if let Ok(re) = fancy_regex::Regex::new(&format!(r"\b{}\s+0*(\d{{1,3}})(?![\da-z])", rx::escape(&w))) {
            let of_title: Vec<i64> = own
                .windows(2)
                .filter(|p| p[0] == w && matching::range(book).is_none())
                .filter_map(|p| p[1].parse().ok())
                .collect();
            found.extend(
                findall(&re, &plain)
                    .iter()
                    .filter_map(|n| n.parse::<i64>().ok())
                    .filter(|n| !of_title.contains(n) || volumes(book) == Some(*n)),
            );
        }
    }
    found.into_iter().filter(|n| *n > 0 && *n < 500).collect()
}

fn list(set: &BTreeSet<i64>) -> String {
    set.iter().map(i64::to_string).collect::<Vec<_>>().join(", ")
}

/// Is `name` one of `names` as a download is called? SABnzbd gets the name without the characters a file name
/// cannot have, so what was blocked after a download and what the indexer lists are compared in that form.
pub fn same_download<'a>(mut names: impl Iterator<Item = &'a str>, name: &str) -> bool {
    let name = crate::usenet::safe_release_name(name);
    names.any(|n| crate::usenet::safe_release_name(n) == name)
}

/// {ok, score, reason (why rejected), notes (why it scores), kbps}.
pub fn evaluate(
    release: &Value,
    book: &Value,
    prefer_language: &str,
    unabridged: bool,
    blocked: &[String],
    check_size: bool,
) -> Value {
    let name = s(release, "title");
    let mut notes: Vec<String> = Vec::new();
    let runtime = book["runtime_min"]
        .as_f64()
        .map(|f| f as i64)
        .or_else(|| s(book, "runtime_min").parse().ok())
        .unwrap_or(0);
    let size = release["size"].as_f64().map(|f| f as i64).unwrap_or(0);
    let pack = matching::pack(name, book);
    let kbps: Option<i64> = (runtime != 0 && size != 0 && pack.is_none())
        .then(|| py_round(size as f64 * 8.0 / 1000.0 / (runtime as f64 * 60.0)));
    let no = |reason: String, notes: &Vec<String>| json!({"ok": false, "score": 0.0, "reason": reason, "notes": notes, "kbps": kbps});
    if same_download(blocked.iter().map(String::as_str), name) {
        return no(t("gesperrt (Download oder Import ging schief)", &[]), &notes);
    }
    // author, title and volume: is it this book at all – and what a person should look at before it is loaded
    let (share, mut doubt) = match matching::read(name, book) {
        Reading::Other(reason) => return no(reason, &notes),
        Reading::Book { share, doubt } => (share, doubt),
    };
    let vol = volumes(book).or_else(|| title_volume(book)).filter(|v| *v > 0);
    let whole = matching::range(book);
    if let Some(p) = &pack {
        let vols: Vec<i64> = p["volumes"]
            .as_array()
            .map(|a| a.iter().filter_map(Value::as_i64).collect())
            .unwrap_or_default();
        let (first, last) = (vols.first().copied().unwrap_or(0), vols.last().copied().unwrap_or(0));
        match (vol, whole) {
            // the book is the whole series itself ("Die Tribute von Panem 1-3")
            (_, Some((a, b))) if vols.contains(&a) && vols.contains(&b) => {}
            (Some(v), None) if vols.contains(&v) => {
                notes.push(t("Paket – nur Band {n} wird übernommen", &[("n", &v.to_string())]))
            }
            // a book of no series: the range may count the parts of this very book, or books of the author
            (None, None) => {
                doubt.get_or_insert_with(|| {
                    t(
                        "mehrere Teile ({first}–{last})",
                        &[("first", &first.to_string()), ("last", &last.to_string())],
                    )
                });
            }
            _ => {
                return no(
                    t(
                        "Paket ohne diesen Band ({first}–{last})",
                        &[("first", &first.to_string()), ("last", &last.to_string())],
                    ),
                    &notes,
                );
            }
        }
    } else {
        // a series book: a release that names another volume is another book ("Twilight-Saga 5" for Band 1)
        let stated = release_volumes(name, book);
        if let Some((a, b)) = whole
            && !stated.is_empty()
        {
            return no(
                t(
                    "nur Band {found} – gesucht sind {first}–{last}",
                    &[
                        ("found", &list(&stated)),
                        ("first", &a.to_string()),
                        ("last", &b.to_string()),
                    ],
                ),
                &notes,
            );
        }
        if let Some(v) = vol {
            if !stated.is_empty() && !stated.contains(&v) {
                return no(
                    t(
                        "anderer Band ({found} statt {vol})",
                        &[("found", &list(&stated)), ("vol", &v.to_string())],
                    ),
                    &notes,
                );
            }
            if stated.contains(&v) {
                notes.push(t("Band {n} passt", &[("n", &v.to_string())]));
            }
        } else if whole.is_none()
            && let Some(n) = part_of_the_book(name, book)
        {
            doubt.get_or_insert_with(|| t("Teil {n}? Bitte ansehen", &[("n", &n.to_string())]));
        }
    }
    // the same book, but another recording (another narrator, reading vs. radio play, older than this one)
    if let Some(why) = crate::edition::release_conflict(name, release["published"].as_f64().unwrap_or(0.0), book) {
        return no(why, &notes);
    }
    // (a book that only exists abridged is asked for abridged)
    let short_book = s(book, "format_type").eq_ignore_ascii_case("abridged");
    if unabridged && !short_book && release["abridged"].as_bool().unwrap_or(false) {
        return no(t("gekürzte Fassung", &[]), &notes);
    }
    let (mut named, marked) = matching::language(name, book);
    let own = book_language(book);
    if named.is_empty() && own != prefer_language {
        // a book in another language than the one looked for (or in none known): then its title tells, too
        named = guess_language(name);
    }
    // a name that says nothing: what the indexer files it under
    let lang = if marked {
        named.clone()
    } else {
        s(release, "indexer_language").to_string()
    };
    if !prefer_language.is_empty() && !lang.is_empty() && lang != prefer_language {
        return no(t("andere Sprache ({lang})", &[("lang", &lang)]), &notes);
    }
    if !prefer_language.is_empty() && lang.is_empty() {
        if !named.is_empty() && named != prefer_language {
            return no(t("vermutlich andere Sprache ({lang})", &[("lang", &named)]), &notes);
        }
        if own == prefer_language && matching::language_open(name, book, prefer_language) {
            doubt.get_or_insert_with(|| t("Sprache unklar", &[]));
        }
    }
    let format = s(release, "format").to_string();
    let lossless = matches!(format.to_uppercase().as_str(), "FLAC" | "LOSSLESS" | "WAV");
    let hours = py_round1(runtime as f64 / 60.0);
    if check_size && let Some(k) = kbps {
        if lossless && k < 200 {
            return no(
                t(
                    "verlustfrei, aber viel zu klein für {h} h Laufzeit ({kbps} kbit/s)",
                    &[("h", &hours), ("kbps", &k.to_string())],
                ),
                &notes,
            );
        }
        if k < MIN_KBPS {
            return no(
                t(
                    "zu klein für {h} h Laufzeit ({kbps} kbit/s)",
                    &[("h", &hours), ("kbps", &k.to_string())],
                ),
                &notes,
            );
        }
        if k > MAX_KBPS {
            return no(
                t(
                    "zu groß für {h} h Laufzeit ({kbps} kbit/s)",
                    &[("h", &hours), ("kbps", &k.to_string())],
                ),
                &notes,
            );
        }
    }
    // the name states 128 kbit/s, but the size is only enough for half of the runtime
    if let (Some(k), Some(said)) = (kbps, release["bitrate"].as_i64().filter(|b| *b >= 32))
        && check_size
        && !lossless
        && (k as f64) < said as f64 * 0.6
    {
        let part = py_round(k as f64 / said as f64 * 100.0).to_string();
        doubt.get_or_insert_with(|| {
            t(
                "nur etwa {n} % der Länge – gekürzt oder unvollständig?",
                &[("n", &part)],
            )
        });
    }
    let mut score = match format.as_str() {
        "M4B" => 30.0,
        "M4A" => 20.0,
        "MP3" => 15.0,
        "FLAC" => 10.0,
        _ => 5.0,
    };
    if !format.is_empty() {
        notes.push(format.clone());
    }
    if !lang.is_empty() && lang == prefer_language {
        score += 10.0;
        notes.push(t("Sprache passt", &[]));
    }
    let drama = quality::is_drama(book, "");
    match kbps {
        Some(k) if !lossless => {
            if k < LOW_KBPS {
                score -= 40.0;
                notes.push(t("geringe Qualität ({kbps} kbit/s)", &[("kbps", &k.to_string())]));
            } else {
                score += k.min(if drama { 320 } else { 160 }) as f64 / 10.0;
            }
        }
        Some(_) if drama => {
            score += 40.0;
            notes.push(t("verlustfrei", &[]));
        }
        _ => {}
    }
    if is_match(rx!(r"(?i)\batmos\b|\be-?ac-?3\b|\bddp\b|\bdd\+|\bdolby\b"), name) {
        score += 12.0;
        notes.push(t("Dolby Atmos", &[]));
    }
    let year = findall(rx!(r"(?<!\d)((?:19|20)\d\d)(?!\d)"), name)
        .iter()
        .filter_map(|y| y.parse::<i64>().ok())
        .max()
        .unwrap_or(0);
    if year != 0 {
        score += ((year - 2005) as f64 / 2.0).clamp(0.0, 8.0).max(0.0);
    }
    // another year than the book's: perhaps another edition (not when the year is the title, "1984")
    let own_year = s(book, "release_date")
        .get(..4)
        .and_then(|y| y.parse::<i64>().ok())
        .unwrap_or(0);
    let in_title = format!("{} {}", s(book, "title"), s(book, "subtitle")).contains(&year.to_string());
    if year != 0 && own_year != 0 && year != own_year && !in_title {
        notes.push(t(
            "Jahr {year}, das Hörbuch ist von {own}",
            &[("year", &year.to_string()), ("own", &own_year.to_string())],
        ));
    }
    let grabs = release["grabs"].as_f64().map(|f| f as i64).unwrap_or(0);
    score += grabs.min(200) as f64 / 20.0;
    score += share * 5.0 - if pack.is_some() { 8.0 } else { 0.0 };
    if pack.is_none()
        && let Some(v) = vol
        && release_volumes(name, book).contains(&v)
    {
        score += 20.0;
    }
    let mut verdict = json!({"ok": true, "score": (score * 100.0).round_ties_even() / 100.0, "reason": null, "notes": notes, "kbps": kbps});
    if let Some(why) = doubt {
        // it fits, but it is loaded only when a person picks it
        verdict["doubt"] = json!(why);
    }
    verdict
}

/// A release that may be loaded without asking: it fits, and nothing about it is open.
pub fn certain(judged: &Value) -> bool {
    let v = if judged["verdict"].is_object() {
        &judged["verdict"]
    } else {
        judged
    };
    v["ok"] == true && v["doubt"].is_null()
}

fn format_rank(format: &str) -> i64 {
    match format.to_uppercase().as_str() {
        "FLAC" | "LOSSLESS" | "WAV" => 4,
        "M4B" => 3,
        "M4A" | "AAC" => 2,
        "MP3" => 1,
        _ => 0,
    }
}

/// More bitrate counts only from this share and step on (a few kbit/s more are no audible gain).
const UPGRADE_SHARE: f64 = 1.25;
const UPGRADE_STEP: i64 = 24;

/// Is this (judged) release worth replacing the book that is there (`have`: {format, kbps})? A better
/// format that keeps at least 80 % of the bitrate, or the same format with clearly more bitrate
/// (+25 % and at least +24 kbit/s). An unknown format counts as the same.
pub fn better_than(release: &Value, have: &Value) -> bool {
    let hf = format_rank(s(have, "format"));
    let rf = match format_rank(s(release, "format")) {
        0 => hf,
        x => x,
    };
    let rk = release["verdict"]["kbps"].as_i64().or_else(|| release["kbps"].as_i64());
    match (rk, have["kbps"].as_i64().filter(|k| *k > 0)) {
        (Some(r), Some(h)) => {
            (rf > hf && r as f64 >= h as f64 * 0.8)
                || (rf >= hf && r as f64 >= h as f64 * UPGRADE_SHARE && r - h >= UPGRADE_STEP)
        }
        (None, _) => false,
        (Some(_), None) => rf > hf,
    }
}

/// Runtime off by more than this share: clearly another recording (or abridged / incomplete).
pub const RUNTIME_OTHER: f64 = 0.25;
/// Off by more than this share: the match is not certain enough to be taken automatically.
pub const RUNTIME_DOUBT: f64 = 0.08;

/// |have − want| / want of a file against the shop's runtime – None when one of them is unknown.
pub fn runtime_deviation(book: &Value, duration: f64) -> Option<f64> {
    let want = book["runtime_min"]
        .as_f64()
        .or_else(|| s(book, "runtime_min").parse().ok())
        .unwrap_or(0.0)
        * 60.0;
    (duration > 0.0 && want > 0.0).then(|| (duration - want).abs() / want)
}

/// Why a downloaded folder can't be this book – another volume, another language, another recording, a far
/// other runtime – or None.
pub fn mismatch(name: &str, book: &Value, duration: f64) -> Option<String> {
    if matching::pack(name, book).is_none() {
        let stated = release_volumes(name, book);
        if let Some(v) = volumes(book).or_else(|| title_volume(book))
            && !stated.is_empty()
            && !stated.contains(&v)
        {
            return Some(t(
                "anderer Band ({found} statt {vol})",
                &[("found", &list(&stated)), ("vol", &v.to_string())],
            ));
        }
    }
    let want = book_language(book);
    let (got, _) = matching::language(name, book);
    if !want.is_empty() && !got.is_empty() && got != want {
        return Some(t("andere Sprache ({lang})", &[("lang", &got)]));
    }
    if let Some(why) = crate::edition::content_conflict(name, book) {
        return Some(why);
    }
    runtime_conflict(book, duration)
}

/// The files are clearly longer or shorter than the shop's book: another book or edition.
pub fn runtime_conflict(book: &Value, duration: f64) -> Option<String> {
    let want = runtime_min(book) as f64 * 60.0;
    if want > 0.0 && (duration / want - 2.0).abs() <= 0.03 {
        // exactly twice as long: most likely the same book twice in the folder (an M4B beside its MP3s, a copy)
        return Some(t(
            "Laufzeit doppelt so lang ({have} statt {want} min) – liegt das Buch zweimal im Ordner?",
            &[
                ("have", &py_round(duration / 60.0).to_string()),
                ("want", &runtime_min(book).to_string()),
            ],
        ));
    }
    if runtime_deviation(book, duration).is_some_and(|d| d > RUNTIME_OTHER) {
        return Some(t(
            "Laufzeit passt nicht ({have} statt {want} min)",
            &[
                ("have", &py_round(duration / 60.0).to_string()),
                ("want", &runtime_min(book).to_string()),
            ],
        ));
    }
    None
}

/// The files are not as long as the book they clearly are – the folder is off, not the match: (the alarm, or None).
/// Clearly: title (and author) fit closely. None when any candidate fits the files' length.
pub fn length_alarm(ranked: &[Value], duration: f64) -> Option<String> {
    if duration <= 0.0 {
        return None;
    }
    let fit = |c: &Value, k: &str| c["match"][k].as_f64().unwrap_or(0.0);
    let known = |c: &&Value| runtime_min(c) > 0;
    if ranked
        .iter()
        .take(10)
        .filter(known)
        .any(|c| fit(c, "title") >= 0.6 && runtime_deviation(c, duration).is_some_and(|d| d <= 0.15))
    {
        return None;
    }
    let work = ranked
        .iter()
        .take(10)
        .filter(known)
        .find(|c| fit(c, "title") >= 0.95 || (fit(c, "title") >= 0.85 && fit(c, "author") >= 0.6))?;
    let want = runtime_min(work);
    let ratio = duration / (want as f64 * 60.0);
    let args = [
        ("title", s(work, "title").to_string()),
        ("have", py_round(duration / 60.0).to_string()),
        ("want", want.to_string()),
    ];
    let args: Vec<(&str, &str)> = args.iter().map(|(k, v)| (*k, v.as_str())).collect();
    if (ratio - 2.0).abs() <= 0.04 {
        Some(t(
            "Die Dateien sind doppelt so lang wie „{title}“ ({have} statt {want} min) – das Buch liegt vermutlich zweimal im Ordner, oder eine Datei ist kaputt",
            &args,
        ))
    } else if ratio >= 1.4 {
        Some(t(
            "Die Dateien sind viel länger als „{title}“ ({have} statt {want} min) – ist eine Datei kaputt (eine falsche Länge im Kopf) oder liegt etwas anderes mit im Ordner?",
            &args,
        ))
    } else if ratio <= 0.6 {
        Some(t(
            "Die Dateien sind viel kürzer als „{title}“ ({have} statt {want} min) – fehlen Dateien, oder ist der Download unvollständig?",
            &args,
        ))
    } else {
        None
    }
}

fn runtime_min(book: &Value) -> i64 {
    book["runtime_min"]
        .as_f64()
        .or_else(|| s(book, "runtime_min").parse().ok())
        .unwrap_or(0.0) as i64
}

/// Why a match is not certain enough to be filed without a look – or None: the runtime is a bit off, the
/// file's narrator tag names someone else, the chapters don't line up with the shop's (`agreement`).
pub fn doubt(book: &Value, duration: f64, narrator_tag: &str, agreement: Option<f64>) -> Option<String> {
    if let Some(d) = runtime_deviation(book, duration).filter(|d| *d > RUNTIME_DOUBT) {
        return Some(t(
            "Laufzeit weicht {n} % ab ({have} statt {want} min)",
            &[
                ("n", &py_round(d * 100.0).to_string()),
                ("have", &py_round(duration / 60.0).to_string()),
                ("want", &runtime_min(book).to_string()),
            ],
        ));
    }
    if let Some(why) = crate::edition::narrator_doubt(&crate::edition::tag_names(narrator_tag), book) {
        return Some(why);
    }
    if let Some(a) = agreement.filter(|a| *a < CHAPTERS_AGREE) {
        return Some(t(
            "Kapitel passen nicht zur Fassung im Shop (nur {n} % der Kapitelgrenzen gleich)",
            &[("n", &py_round(a * 100.0).to_string())],
        ));
    }
    None
}

/// Below this share of matching chapter starts the file is most likely another recording.
pub const CHAPTERS_AGREE: f64 = 0.4;

/// The chapters as a fingerprint: which share of the shop's chapter starts (scaled to the file's length) has a
/// chapter start of the file close by? None when one side has too few chapters to tell.
pub fn chapter_agreement(file: &[f64], shop: &[f64], file_len: f64, shop_len: f64) -> Option<f64> {
    let inner = |v: &[f64]| v.iter().copied().filter(|x| *x > 1.0).collect::<Vec<_>>();
    let (f, sh) = (inner(file), inner(shop));
    if f.len() < 4 || sh.len() < 4 || file_len <= 0.0 || shop_len <= 0.0 {
        return None;
    }
    let scale = file_len / shop_len;
    let near = (file_len * 0.002).max(4.0);
    let hits = sh
        .iter()
        .filter(|x| f.iter().any(|y| (*y - *x * scale).abs() <= near))
        .count();
    Some(hits as f64 / sh.len() as f64)
}

/// All results with their verdict, the accepted ones first (best first).
pub fn rank(
    results: &[Value],
    book: &Value,
    prefer_language: &str,
    unabridged: bool,
    blocked: &[String],
) -> Vec<Value> {
    let mut out: Vec<(u8, Value)> = results
        .iter()
        .map(|r| {
            let mut r = r.clone();
            r["verdict"] = evaluate(&r, book, prefer_language, unabridged, blocked, true);
            // "The German Wife" is not marked as German
            let (lang, marked) = matching::language(s(&r, "title"), book);
            if marked || r["indexer_language"].is_null() {
                r["language"] = if marked { json!(lang) } else { Value::Null };
            }
            // the ones turned down: this very book first ("abridged"), then the author's others
            let far = if r["verdict"]["ok"] == true {
                0
            } else {
                matching::distance(s(&r, "title"), book)
            };
            (far, r)
        })
        .collect();
    out.sort_by(|a, b| {
        let key = |(far, r): &(u8, Value)| {
            (
                !r["verdict"]["ok"].as_bool().unwrap_or(false),
                *far,
                -r["verdict"]["score"].as_f64().unwrap_or(0.0),
            )
        };
        let (ka, kb) = (key(a), key(b));
        (ka.0, ka.1)
            .cmp(&(kb.0, kb.1))
            .then(ka.2.partial_cmp(&kb.2).unwrap_or(std::cmp::Ordering::Equal))
    });
    out.into_iter().map(|x| x.1).collect()
}

#[cfg(test)]
mod tests {
    use crate::packs;
    use crate::usenet::release_info;

    #[test]
    fn numbers_that_count_something_are_no_volume() {
        let part = |title: &str| json!({"title": title, "series": null, "series_position": null, "authors": ["Hans Sarkowicz"]});
        let folder = "Jahrhundertstimmen 1900-1945 - Deutsche Geschichte in über 200 Originalaufnahmen";
        let first = part("Jahrhundertstimmen [Teil 1].: 1900-1945 : deutsche Geschichte in über 200 Originalaufnahmen");
        assert!(release_volumes(folder, &first).is_empty());
        assert_eq!(mismatch(folder, &first, 0.0), None);
        assert!(release_volumes("Das große Buch – mehr als 50 Geschichten", &part("Das große Buch")).is_empty());
        assert!(release_volumes("Gedichte 1945-2000", &part("Gedichte")).is_empty());
        // a real volume still counts
        assert!(release_volumes("Jahrhundertstimmen Teil 2", &first).contains(&2));
    }

    #[test]
    fn another_season_or_episode_number_is_another_book() {
        let season = |n: i64| {
            json!({"title": format!("Wahre Verbrechen. Der Stern-Crime-Podcast: Staffel {n}"), "series": null,
                   "series_position": null, "authors": ["Wahre Verbrechen. Der Stern-Crime-Podcast"]})
        };
        let folder = "Wahre Verbrechen. Der Stern-Crime-Podcast_ Staffel 4 (Original Podcast)";
        assert_eq!(title_volume(&season(11)), Some(11));
        assert!(mismatch(folder, &season(11), 0.0).is_some_and(|w| w.contains("4")));
        assert_eq!(mismatch(folder, &season(4), 0.0), None);
        // the season of an episode title
        assert!(release_volumes("S03E01 Der Killer von St. Pauli", &season(3)).contains(&3));
        assert!(mismatch("S03E01 Der Killer von St. Pauli", &season(5), 0.0).is_some());
        // no number in the name: nothing to rule out
        assert_eq!(
            mismatch(
                "Wahre Verbrechen_ Der Stern-Crime-Podcast (Original Podcast)",
                &season(11),
                0.0
            ),
            None
        );
    }

    #[test]
    fn twice_the_runtime_is_the_book_twice() {
        let book = json!({"title": "Das Schweigen des Wassers", "runtime_min": 597});
        let why = runtime_conflict(&book, 1195.0 * 60.0).unwrap();
        assert!(why.contains("zweimal"), "{why}");
        assert!(!runtime_conflict(&book, 900.0 * 60.0).unwrap().contains("zweimal"));
    }

    #[test]
    fn files_far_off_the_book_they_clearly_are_raise_an_alarm() {
        let c = |title: &str, rt: i64, ft: f64, fa: f64| json!({"title": title, "runtime_min": rt, "match": {"title": ft, "author": fa}});
        let wasser = c("Das Schweigen des Wassers", 597, 1.0, 1.0);
        let other = c("Der Weg des Wassers", 1448, 0.5, 0.0);
        let library =
            json!({"title": "Das Schweigen des Wassers", "runtime_min": 0, "match": {"title": 1.0, "author": 1.0}});
        // the files twice as long as the book (a library record without runtime says nothing)
        let a = length_alarm(&[library.clone(), wasser.clone(), other.clone()], 1195.0 * 60.0).unwrap();
        assert!(a.contains("doppelt so lang") && a.contains("1195 statt 597"), "{a}");
        // a broken file: far longer (71 h for a book of 38 h 51)
        let clark = c("Frühling der Revolution", 2331, 0.96, 0.9);
        assert!(
            length_alarm(std::slice::from_ref(&clark), 71.4 * 3600.0)
                .unwrap()
                .contains("viel länger")
        );
        // missing files
        assert!(
            length_alarm(std::slice::from_ref(&clark), 15.0 * 3600.0)
                .unwrap()
                .contains("viel kürzer")
        );
        // the length fits the book, or another edition of it: no alarm
        assert!(length_alarm(std::slice::from_ref(&wasser), 600.0 * 60.0).is_none());
        assert!(
            length_alarm(
                &[wasser.clone(), c("Das Schweigen des Wassers (gekürzt)", 1190, 0.8, 1.0)],
                1195.0 * 60.0
            )
            .is_none()
        );
        // only weak matches: nothing clear to compare with
        assert!(length_alarm(&[other], 300.0 * 60.0).is_none());
        assert!(length_alarm(&[wasser], 0.0).is_none());
    }

    #[test]
    fn short_titles_doubt_releases_of_other_works() {
        let book = json!({"title": "Odyssee", "authors": ["Homer"], "narrators": ["Manfred Schradi"]});
        let sure = |name: &str| name_doubt(name, &book).is_none();
        assert_eq!(
            name_doubt(
                "Homer-De Odyssee op Koelsch ( De Odyssee op Koelsch)-16BIT-44.1KHZ-WEB-FLAC-2023-BEISPIEL",
                &book
            )
            .as_deref(),
            Some("Koelsch")
        );
        assert!(!sure("Homer.-.Odyssee-Ein.Weltgedicht.DE.2009.ABook.MP3-Bsp"));
        assert!(sure("Homer - Odyssee (Manfred Schradi) - Hoerbuch MP3"));
        assert!(sure("Homer-Odyssee-DE-2013-WEB-FLAC-BEISPIEL"));
        let afrika = json!({"title": "Afrika", "authors": ["Daniel Kehlmann"]});
        assert!(name_doubt("Daniel Kehlmann - Afrika (Ungekuerzt)", &afrika).is_none());
        let stenkelfeld = json!({"title": "Stenkelfeld", "authors": ["Harald Wehmeier", "Detlev Gröning"]});
        let folder = "Harald Wehmeier & Detlev Gröning - Stenkelfeld - Zugabe";
        assert_eq!(name_doubt(folder, &stenkelfeld).as_deref(), Some("Zugabe"));
        assert_eq!(folder_rest(folder, &stenkelfeld).as_deref(), Some("Zugabe"));
        assert_eq!(
            folder_rest(
                "Harald Wehmeier & Detlev Gröning - Stenkelfeld - Ihr Merkts Doch Selbst",
                &stenkelfeld
            )
            .as_deref(),
            Some("Ihr Merkts Doch Selbst")
        );
        assert!(folder_rest("Daniel Kehlmann - Afrika (Ungekuerzt)", &afrika).is_none());
        // only one author in the tags: the folder's "A & B" counts as known names too
        let tags = json!({"title": "Stenkelfeld", "authors": ["Harald Wehmeier", "Harald Wehmeier & Detlev Gröning"]});
        assert_eq!(folder_rest(folder, &tags).as_deref(), Some("Zugabe"));
        let long = json!({"title": "Die Woche danach. Ein Stundenbuch der Hoffnung", "authors": ["Helga Schubert"]});
        assert!(name_doubt("Helga Schubert - Die Woche danach - Extra Wort", &long).is_none()); // long titles: no check
    }

    #[test]
    fn radio_play_episodes_without_author() {
        let book = json!({"title": "Die drei ??? und der Karpatenhund", "authors": ["H.G. Francis"],
                          "series": "Die drei ???", "series_position": "3", "language": "german"});
        let ok = |name: &str| {
            evaluate(
                &json!({"title": name, "size": 0, "indexer": "x"}),
                &book,
                "de",
                false,
                &[],
                false,
            )["ok"]
                == json!(true)
        };
        assert!(ok("Die.drei.Fragezeichen.003.-.und.der.Karpatenhund.(FLAC)"));
        assert!(ok(
            "Die Drei Fragezeichen-F003 Und Der Karpatenhund DE-FLAC-2001-SRK INT"
        ));
        assert!(ok("Die Drei Fragezeichen - Folge 003 - und der Karpatenhund"));
        assert!(!ok(
            "Karpatenhund-Karpatenhund 2 Gegen den Rest-16BIT-44-KHZ-WEB-FLAC-2007-BEISPIEL"
        ));
        assert!(!ok("Die Drei Fragezeichen-F004 Und Der Karpatenhund")); // another episode number
        let stages = search_stages(&book);
        assert!(
            stages
                .iter()
                .flatten()
                .any(|q| q == "Die drei Fragezeichen und der Karpatenhund"),
            "{stages:?}"
        );
        assert!(
            stages.iter().flatten().any(|q| q.ends_with("Fragezeichen 003")),
            "{stages:?}"
        );
        assert!(!stages.iter().flatten().any(|q| q.contains('?')), "{stages:?}");
    }

    #[test]
    fn uk_and_us_titles_match_each_other() {
        let book =
            json!({"title": "Harry Potter and the Sorcerer’s Stone (Full-Cast Edition)", "authors": ["J.K. Rowling"]});
        let release = json!({"title": "J.K. Rowling - Harry Potter and the Philosopher’s Stone (Full-Cast Audio Edition, MP3, Unabridged)",
                             "size": 0, "indexer": "x"});
        let v = evaluate(&release, &book, "en", true, &[], false);
        assert_eq!(v["ok"], json!(true), "{v}");
        assert_eq!(
            other_title("Harry Potter and the Sorcerer’s Stone").as_deref(),
            Some("Harry Potter and the Philosopher’s Stone")
        );
        assert!(other_title("Krabat").is_none());
    }

    use super::*;

    fn strs(v: &Value) -> Vec<String> {
        v.as_array()
            .unwrap()
            .iter()
            .map(|x| x.as_str().unwrap().to_string())
            .collect()
    }

    #[test]
    fn another_recording_of_the_same_book_is_refused() {
        crate::text::set_language("de");
        let cast = json!({"title": "Harry Potter und der Stein der Weisen (Hörbuch mit voller Besetzung)",
                          "authors": ["J.K. Rowling"], "release_date": "2026-11-10", "runtime_min": 650,
                          "series": "Harry Potter (Hörbücher mit voller Besetzung)", "series_position": "1",
                          "narrators": ["Daniel Brühl", "Nina Hoss", "Armin Rohde", "Robert Stadlober"]});
        let beck = json!({"title": "J.K.Rowling-Harry Potter und der Stein der Weisen Gesprochen von Rufus Beck-AudioBook-2016-M4B",
                          "size": 560_000_000, "published": 1_475_000_000.0});
        let verdict = evaluate(&beck, &cast, "de", true, &[], true);
        assert_eq!(verdict["ok"], json!(false));
        assert!(verdict["reason"].as_str().unwrap().starts_with("Lesung"), "{verdict}");
        let right = json!({"title": "J.K.Rowling-Harry.Potter.und.der.Stein.der.Weisen.Hoerbuch.mit.voller.Besetzung.German.M4B",
                           "size": 600_000_000, "published": 1_794_400_000.0});
        let v = evaluate(&right, &cast, "de", true, &[], true);
        assert_eq!(v["ok"], json!(true), "{v}");
        // nothing said about the recording: loaded as before
        let plain = json!({"title": "J.K.Rowling-Harry.Potter.und.der.Stein.der.Weisen.German.M4B",
                           "size": 600_000_000, "published": 1_794_400_000.0});
        assert_eq!(evaluate(&plain, &cast, "de", true, &[], true)["ok"], json!(true));
        // after the download: the folder name gives the reading away
        assert!(
            mismatch(s(&beck, "title"), &cast, 650.0 * 60.0)
                .unwrap()
                .starts_with("Lesung")
        );
        assert_eq!(mismatch(s(&right, "title"), &cast, 650.0 * 60.0), None);
    }

    #[test]
    fn a_release_replaces_a_book_only_when_clearly_better() {
        let have = json!({"format": "m4b", "kbps": 64});
        let rel = |format: &str, kbps: i64| json!({"format": format, "verdict": {"kbps": kbps}});
        assert!(better_than(&rel("M4B", 128), &have));
        assert!(!better_than(&rel("M4B", 80), &have)); // +25 % but only +16 kbit/s
        assert!(!better_than(&rel("MP3", 192), &json!({"format": "m4b", "kbps": 160})));
        assert!(better_than(&rel("M4B", 120), &json!({"format": "mp3", "kbps": 128}))); // format up, bitrate kept
        assert!(!better_than(&rel("M4B", 64), &json!({"format": "mp3", "kbps": 128}))); // format up, half the sound
        assert!(better_than(&rel("", 128), &have)); // unknown format: like the one there
        assert!(!better_than(&json!({"format": "M4B", "verdict": {}}), &have)); // without size: no way to tell
    }

    #[test]
    fn runtime_and_chapters_decide_how_sure_a_match_is() {
        crate::text::set_language("de");
        let book = json!({"title": "Ein Buch", "authors": ["Anna Autorin"], "runtime_min": 600, "narrators": ["Sina Sprecherin"]});
        assert_eq!(runtime_deviation(&book, 0.0), None);
        // up to 8 %: sure; up to 25 %: a person looks; more: another recording
        assert_eq!(doubt(&book, 620.0 * 60.0, "", None), None);
        assert!(
            doubt(&book, 680.0 * 60.0, "", None)
                .unwrap()
                .starts_with("Laufzeit weicht 13 %")
        );
        assert_eq!(mismatch("Anna Autorin - Ein Buch", &book, 680.0 * 60.0), None);
        assert!(
            mismatch("Anna Autorin - Ein Buch", &book, 800.0 * 60.0)
                .unwrap()
                .starts_with("Laufzeit passt nicht")
        );
        // the narrator tag: another person is a doubt, the author in the tag is none
        assert!(
            doubt(&book, 600.0 * 60.0, "Rufus Beck", None)
                .unwrap()
                .starts_with("Sprecher in der Datei")
        );
        assert_eq!(doubt(&book, 600.0 * 60.0, "Anna Autorin", None), None);
        assert_eq!(doubt(&book, 600.0 * 60.0, "Sina Sprecherin", None), None);
        // chapters as a fingerprint: the same recording lines up (also a few seconds longer), another does not
        let shop = [0.0, 600.0, 1250.0, 1900.0, 2500.0, 3300.0];
        let same: Vec<f64> = shop.iter().map(|x| x * 1.002).collect();
        let other = [0.0, 450.0, 1000.0, 1700.0, 2300.0, 2950.0, 3500.0];
        assert_eq!(chapter_agreement(&same, &shop, 3607.0, 3600.0), Some(1.0));
        assert!(chapter_agreement(&other, &shop, 3600.0, 3600.0).unwrap() < CHAPTERS_AGREE);
        assert_eq!(chapter_agreement(&[0.0, 600.0], &shop, 3600.0, 3600.0), None); // too few to tell
        assert!(
            doubt(&book, 600.0 * 60.0, "", Some(0.1))
                .unwrap()
                .starts_with("Kapitel passen nicht")
        );
    }

    /// What happens to a release found for a book: "auto" (may be loaded by itself), "choose" (fits, but a person
    /// decides) or "no" – with what was said about it.
    fn decision(name: &str, book: &Value) -> (&'static str, String) {
        let mut release = release_info(name);
        release["title"] = json!(name);
        let lang = book_language(book);
        let v = evaluate(&release, book, &lang, true, &[], true);
        if v["ok"] != json!(true) {
            return ("no", v["reason"].as_str().unwrap_or("").to_string());
        }
        match v["doubt"].as_str() {
            Some(why) => ("choose", why.to_string()),
            None => ("auto", v["notes"].to_string()),
        }
    }

    /// Real books with the names their releases carry: what must be found, what a person must look at, and what is
    /// another book. A release that was judged wrongly goes in here first.
    #[test]
    fn real_books_and_the_names_of_their_releases() {
        crate::text::set_language("de");
        let table: Value = serde_json::from_str(include_str!("../../../contract/golden/release_names.json"))
            .expect("release_names.json");
        let mut wrong = Vec::new();
        for entry in table.as_array().unwrap() {
            let book = &entry["book"];
            for want in ["auto", "choose", "no"] {
                for name in entry[want].as_array().into_iter().flatten().filter_map(Value::as_str) {
                    let (got, why) = decision(name, book);
                    if got != want {
                        wrong.push(format!("{}: „{name}“ → {got} statt {want} ({why})", book["title"]));
                    }
                }
            }
        }
        assert!(wrong.is_empty(), "{} falsch:\n{}", wrong.len(), wrong.join("\n"));
    }

    /// What a person who looks at the list is told: which part is named, and a year that is not the book's.
    #[test]
    fn a_numbered_part_and_another_year_are_said() {
        crate::text::set_language("de");
        let book = json!({"title": "Das Buch der Unruhe", "authors": ["Fernando Pessoa"], "language": "german",
                          "runtime_min": 313, "release_date": "2008-03-01"});
        let (got, why) = decision("Fernando Pessoa - Das Buch der Unruhe 1 (2006) MP3", &book);
        assert_eq!((got, why.as_str()), ("choose", "Teil 1? Bitte ansehen"));
        let notes = decision("Fernando Pessoa - Das Buch der Unruhe (2006) MP3", &book).1;
        assert!(notes.contains("Jahr 2006, das Hörbuch ist von 2008"), "{notes}");
        let notes = decision("Fernando Pessoa - Das Buch der Unruhe (2008) MP3", &book).1;
        assert!(!notes.contains("Jahr"), "{notes}");
        // a year that is the title
        let orwell = json!({"title": "1984", "authors": ["George Orwell"], "language": "german",
                            "release_date": "2021-01-01"});
        let notes = decision("George Orwell - 1984 (2021) MP3", &orwell).1;
        assert!(!notes.contains("Jahr"), "{notes}");
    }

    #[test]
    fn a_book_in_a_third_language_is_not_an_unknown_one() {
        let book = |l: Value| json!({"title": "Silo", "language": l});
        assert!(in_language(&book(json!("german")), "de") && in_language(&book(json!("German")), "de"));
        assert!(in_language(&book(Value::Null), "de") && in_language(&book(json!("")), "en")); // the shop does not say
        assert!(!in_language(&book(json!("italian")), "de")); // was offered to somebody who looks for German books
        assert!(!in_language(&book(json!("catalan")), "en"));
        assert!(!in_language(&book(json!("english")), "de"));
        assert!(in_language(&book(json!("italian")), "")); // every language asked for
    }

    /// Among the releases that were turned down the ones of this very book come first – they are what a person who
    /// opens the list is looking for ("abridged", "another volume" …), not the author's other books.
    #[test]
    fn the_turned_down_releases_of_the_book_come_before_other_books() {
        let book =
            json!({"title": "Todesmal", "authors": ["Andreas Gruber"], "language": "german", "runtime_min": 859});
        let list: Vec<Value> = [
            "Andreas Gruber - Todesreigen",
            "Bert Andere - Irgendwas",
            "Andreas Gruber - Todesmal (gekürzt)",
            "Andreas Gruber - Todesmal",
        ]
        .iter()
        .map(|n| {
            let mut r = release_info(n);
            r["title"] = json!(n);
            r
        })
        .collect();
        let ranked: Vec<String> = rank(&list, &book, "de", true, &[])
            .iter()
            .map(|r| r["title"].as_str().unwrap().to_string())
            .collect();
        assert_eq!(ranked[0], "Andreas Gruber - Todesmal");
        assert_eq!(ranked[1], "Andreas Gruber - Todesmal (gekürzt)");
        assert_eq!(ranked[3], "Bert Andere - Irgendwas");
    }

    /// The search terms: every word that a release may spell differently costs an extra search or finds nothing.
    #[test]
    fn search_terms_are_what_release_names_carry() {
        let ask = |title: &str, authors: &[&str], series: &str, pos: &str, subtitle: &str| {
            search_stages(
                &json!({"title": title, "authors": authors, "series": series, "series_position": pos, "subtitle": subtitle}),
            )
        };
        let all = |s: &[Vec<String>]| s.concat();
        // the title proper, not the shop's whole sentence; no signs an indexer reads as "not"
        let s = ask(
            "Rich Dad Poor Dad - Was die Reichen ihren Kindern über Geld beibringen",
            &["Robert T. Kiyosaki"],
            "",
            "",
            "",
        );
        assert_eq!(s[0], ["Kiyosaki Rich Dad Poor Dad"]);
        let s = ask(
            "Die 1%-Methode – Minimale Veränderung, maximale Wirkung",
            &["James Clear"],
            "",
            "",
            "",
        );
        assert_eq!(s[0], ["Clear Die 1 Methode"]);
        assert!(
            all(&s)
                .iter()
                .all(|q| !q.contains(['-', '–', '%', ',', ':', '!', '?', '(', '\''])),
            "{s:?}"
        );
        // a word with an umlaut has three spellings: left out when the others are enough
        let s = ask(
            "Achtsam morden durch bewusste Ernährung",
            &["Karsten Dusse"],
            "Achtsam morden",
            "5",
            "",
        );
        assert_eq!(s[0], ["Dusse Achtsam morden durch bewusste"]);
        // the author has three spellings, the title one: the title alone finds them all with a single search
        let s = ask("Der Schwarm", &["Frank Schätzing"], "", "", "");
        assert_eq!(s[0], ["Der Schwarm"]);
        assert_eq!(s[1][0], "Schätzing Der Schwarm");
        let s = ask(
            "Gibt's Probleme?",
            &["Jeff Kinney"],
            "Gregs Tagebuch",
            "2",
            "Gregs Tagebuch 2",
        );
        assert_eq!(s[0], ["Kinney Probleme"]);
        assert!(all(&s).contains(&"Kinney Gregs Tagebuch".to_string()), "{s:?}");
        // the series is the title: the subtitle is what the releases are called
        let s = ask(
            "Das Lied von Eis und Feuer 01",
            &["George R.R. Martin"],
            "Das Lied von Eis und Feuer",
            "1",
            "Die Herren von Winterfell",
        );
        assert!(
            all(&s).contains(&"Martin Die Herren von Winterfell".to_string()),
            "{s:?}"
        );
        let s = ask(
            "Eragon - Das Vermächtnis der Drachenreiter",
            &["Christopher Paolini"],
            "Eragon",
            "1",
            "Eragon 1",
        );
        assert!(all(&s).contains(&"Paolini Eragon".to_string()), "{s:?}");
        // written as two words
        let s = ask("AchtNacht", &["Sebastian Fitzek"], "", "", "");
        assert!(all(&s).contains(&"Fitzek Acht Nacht".to_string()), "{s:?}");
        // the second author, when the title alone is too little to ask for
        let s = ask("Omen", &["Neil Gaiman", "Terry Pratchett"], "", "", "");
        assert!(all(&s).contains(&"Pratchett Omen".to_string()), "{s:?}");
        // a subtitle that only tells which recording it is, is no name
        let s = ask(
            "Fourth Wing",
            &["Rebecca Yarros"],
            "Fourth Wing",
            "1",
            "Das Hörspiel Teil 1 von 2",
        );
        assert!(!all(&s).iter().any(|q| q.contains("spiel")), "{s:?}");
        // BookBeat puts the number in front and the name of the series in the author's place
        let s = ask("Folge 1: Von Idioten umzingelt!", &["Gregs Tagebuch"], "", "", "");
        assert_eq!(s[0], ["Tagebuch Von Idioten umzingelt"]);
        assert!(all(&s).contains(&"Gregs Tagebuch 1".to_string()), "{s:?}");
        let s = ask(
            "Bibi Blocksberg, Folge 100: Die große Hexenparty",
            &["Klaus-P. Weigand"],
            "Bibi Blocksberg",
            "",
            "",
        );
        assert_eq!(s[0], ["Weigand Die Hexenparty"]);
        assert!(all(&s).contains(&"Bibi Blocksberg 100".to_string()), "{s:?}");
        // nobody is called "Diverse" in a release name
        let s = ask("Entspannung für Kinder", &["Diverse"], "", "", "");
        assert_eq!(s[0], ["Entspannung Kinder"]);
    }

    #[test]
    fn like_python() {
        crate::text::set_language("de");
        let g: Value =
            serde_json::from_str(include_str!("../../../contract/golden/releases.json")).expect("releases.json");
        let books = g["books"].as_array().unwrap();
        let mut wrong = Vec::new();
        for case in g["evaluate"].as_array().unwrap() {
            let book = &books[case[0].as_u64().unwrap() as usize];
            let mut rel = case[1].clone();
            for (k, v) in crate::usenet::release_info(rel["title"].as_str().unwrap())
                .as_object()
                .unwrap()
            {
                rel[k] = v.clone();
            }
            let a = evaluate(&rel, book, "de", true, &[], true);
            let b = evaluate(&rel, book, "en", false, &[], false);
            if a != case[2] || b != case[3] {
                wrong.push(format!(
                    "{} / {}:\n  rust   {a}\n  python {}\n  rust   {b}\n  python {}",
                    rel["title"], book["title"], case[2], case[3]
                ));
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
        let first = &g["evaluate"][0][1];
        assert_eq!(
            evaluate(
                &json!({"title": first["title"]}),
                &books[0],
                "de",
                true,
                &[first["title"].as_str().unwrap().to_string()],
                true
            ),
            g["blocked"]
        );
        let all: Vec<Value> = g["evaluate"]
            .as_array()
            .unwrap()
            .iter()
            .take(19)
            .map(|c| {
                let mut r = c[1].clone();
                for (k, v) in crate::usenet::release_info(r["title"].as_str().unwrap())
                    .as_object()
                    .unwrap()
                {
                    r[k] = v.clone();
                }
                r
            })
            .collect();
        let ranked: Vec<String> = rank(&all, &books[0], "de", true, &[])
            .iter()
            .map(|r| r["title"].as_str().unwrap().to_string())
            .collect();
        assert_eq!(ranked, strs(&g["rank"]));
        for (i, b) in books.iter().enumerate() {
            let want: Vec<Vec<String>> = g["search_stages"][i].as_array().unwrap().iter().map(strs).collect();
            assert_eq!(search_stages(b), want, "stages {}", b["title"]);
        }
        for c in g["release_volumes"].as_array().unwrap() {
            let want: Vec<i64> = c[2].as_array().unwrap().iter().map(|x| x.as_i64().unwrap()).collect();
            let got: Vec<i64> = release_volumes(c[0].as_str().unwrap(), &books[c[1].as_u64().unwrap() as usize])
                .into_iter()
                .collect();
            assert_eq!(got, want, "volumes {}", c[0]);
        }
        for c in g["pack_info"].as_array().unwrap() {
            assert_eq!(
                packs::pack_info(c[0].as_str().unwrap()).unwrap_or(Value::Null),
                c[1],
                "pack {}",
                c[0]
            );
        }
        for c in g["volume_of"].as_array().unwrap() {
            let pack = c[1].as_str().and_then(packs::pack_info);
            assert_eq!(
                json!(packs::volume_of(c[0].as_str().unwrap(), pack.as_ref())),
                c[2],
                "volume_of {}",
                c[0]
            );
        }
        for c in g["title_of"].as_array().unwrap() {
            let pack = c[1].as_str().and_then(packs::pack_info);
            assert_eq!(
                packs::title_of(c[0].as_str().unwrap(), pack.as_ref()),
                c[2].as_str().unwrap(),
                "title_of {}",
                c[0]
            );
        }
        for c in g["release_info"].as_array().unwrap() {
            assert_eq!(
                crate::usenet::release_info(c[0].as_str().unwrap()),
                c[1],
                "release_info {}",
                c[0]
            );
        }
        for c in g["query_variants"].as_array().unwrap() {
            assert_eq!(
                crate::usenet::query_variants(c[0].as_str().unwrap()),
                strs(&c[1]),
                "variants {}",
                c[0]
            );
        }
        for c in g["clean_title"].as_array().unwrap() {
            assert_eq!(
                clean_title(c[0].as_str().unwrap()),
                c[1].as_str().unwrap(),
                "clean_title {}",
                c[0]
            );
        }
        for c in g["series_core"].as_array().unwrap() {
            assert_eq!(
                series_core(c[0].as_str().unwrap()),
                c[1].as_str().unwrap(),
                "series_core {}",
                c[0]
            );
        }
        for c in g["guess_language"].as_array().unwrap() {
            assert_eq!(
                guess_language(c[0].as_str().unwrap()),
                c[1].as_str().unwrap(),
                "guess {}",
                c[0]
            );
        }
        for c in g["mismatch"].as_array().unwrap() {
            let got = mismatch(
                c[0].as_str().unwrap(),
                &books[c[1].as_u64().unwrap() as usize],
                c[2].as_f64().unwrap(),
            );
            assert_eq!(json!(got), c[3], "mismatch {}", c[0]);
        }
        let parsed = crate::usenet::parse_results(g["feed"].as_str().unwrap().as_bytes(), "Test").unwrap();
        assert_eq!(json!(parsed), g["parsed"]);
        let cats = crate::usenet::audiobook_categories(g["caps"].as_str().unwrap().as_bytes()).unwrap();
        assert_eq!(json!(cats), g["caps_categories"]);
        let dtd = br#"<?xml version="1.0"?><!-- x --><!DOCTYPE r [<!ENTITY a "b">]><r>&a;</r>"#;
        assert_eq!(
            crate::usenet::parse_results(dtd, "Test").unwrap_err().to_string(),
            g["dtd_refused"].as_str().unwrap()
        );
    }
}
