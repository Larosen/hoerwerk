//! Does a release name the book that is asked for? Release names are written by people and scripts, shops write titles
//! for customers: "Die 1%-Methode – Minimale Veränderung, maximale Wirkung" is loaded as "James Clear - Die 1% Methode",
//! "AchtNacht" as "Acht Nacht", and a volume of a series often only as "Gregs Tagebuch 1". This is where the two meet:
//! author, title, volume and language of a name, each with the reading that is certain and the one that is only likely.
//! contract/golden/release_names.json holds real books with their releases and what must become of them.

use std::collections::BTreeSet;

use serde_json::Value;
use unicode_normalization::UnicodeNormalization;

use crate::releases::{self, clean_title, same_name, searchable, series_core};
use crate::rx;
use crate::rx::{findall, is_match, sub};
use crate::text::t;
use crate::words::match_words;

/// From this share of the title's words on a name carries the title.
const TITLE_SHARE: f64 = 0.8;

fn s<'a>(v: &'a Value, k: &str) -> &'a str {
    v[k].as_str().unwrap_or("")
}

fn strs(v: &Value) -> Vec<String> {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(|x| x.as_str().map(str::to_string))
        .collect()
}

fn number(w: &str) -> bool {
    !w.is_empty() && w.chars().all(|c| c.is_ascii_digit())
}

/// "01" and "1" are the same number.
fn norm(w: String) -> String {
    if number(&w) {
        let short = w.trim_start_matches('0');
        return if short.is_empty() { "0".into() } else { short.into() };
    }
    w
}

fn folded(text: &str) -> Vec<String> {
    match_words(&searchable(&same_name(text)))
        .into_iter()
        .map(norm)
        .collect()
}

/// The words of a title that count ("01" as 1; one-letter words only when there is nothing else: "Q").
fn title(text: &str) -> Vec<String> {
    let words: Vec<String> = releases::title_words(&searchable(&same_name(text)))
        .into_iter()
        .map(norm)
        .collect();
    let long: Vec<String> = words
        .iter()
        .filter(|w| number(w) || w.chars().count() > 1)
        .cloned()
        .collect();
    if !long.is_empty() {
        return long;
    }
    folded(&clean_title(text))
}

/// One letter more, less or different (also two swapped) – in long words only, where that is a slip of the pen and not
/// another word.
fn nearly(a: &str, b: &str) -> bool {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    if a == b {
        return true;
    }
    if a.len().min(b.len()) < 7 || a.len().abs_diff(b.len()) > 1 || a[0] != b[0] {
        return false;
    }
    let start = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let end = a.iter().rev().zip(b.iter().rev()).take_while(|(x, y)| x == y).count();
    let left = |n: usize| n.saturating_sub(start + end);
    if left(a.len()) <= 1 && left(b.len()) <= 1 {
        return true;
    }
    a.len() == b.len() && left(a.len()) == 2 && a[start] == b[start + 1] && a[start + 1] == b[start]
}

/// The same word for somebody who types it: a slip of the pen, or one with an ending ("Schwarm", "Schwarms").
pub fn similar(a: &str, b: &str) -> bool {
    let (short, long) = if a.len() <= b.len() { (a, b) } else { (b, a) };
    nearly(a, b) || (short.len() >= 5 && !number(short) && long.starts_with(short))
}

/// A release name as words to compare.
pub struct Name {
    words: Vec<String>,
    set: BTreeSet<String>,
}

impl Name {
    pub fn new(name: &str) -> Self {
        let words = folded(name);
        Name {
            set: words.iter().cloned().collect(),
            words,
        }
    }

    /// The word itself, or its parts one after the other ("Acht Nacht" for "AchtNacht").
    fn has(&self, word: &str) -> bool {
        if self.set.contains(word) {
            return true;
        }
        word.len() >= 6
            && !number(word)
            && (2..=3).any(|n| self.words.windows(n).any(|w| !number(&w[0]) && w.concat() == word))
    }

    /// The share of these words the name carries, in one word or several.
    fn share(&self, title: &[String]) -> f64 {
        if title.is_empty() {
            return 0.0;
        }
        let (mut hits, mut slips, mut i) = (0, 0, 0);
        while i < title.len() {
            if self.has(&title[i]) {
                hits += 1;
            } else if let Some(n) =
                (2..=3).find(|n| i + n <= title.len() && self.set.contains(&title[i..i + n].concat()))
            {
                hits += n;
                i += n;
                continue;
            } else if slips == 0
                && title.len() > 1
                && !number(&title[i])
                && self.words.iter().any(|w| nearly(w, &title[i]))
            {
                // "Schneewitchen muss sterben": one slip, when the rest is right
                slips += 1;
                hits += 1;
            }
            i += 1;
        }
        hits as f64 / title.len() as f64
    }

    fn all(&self, title: &[String]) -> bool {
        !title.is_empty() && self.share(title) >= 1.0
    }

    fn carries(&self, title: &[String]) -> bool {
        // a number in the title must be right: "Silber Edition 17" is not "Silber Edition 176"
        self.share(title) >= TITLE_SHARE && title.iter().filter(|w| number(w)).all(|w| self.has(w))
    }
}

// -- author --------------------------------------------------------------------------------------------------------

/// The people who wrote the book – without translators, "Jr.", and names that name nobody ("Diverse").
pub fn search_authors(book: &Value) -> Vec<String> {
    let all = strs(&book["authors"]);
    let (mut authors, _) = crate::audible::split_authors(&all);
    if authors.is_empty() {
        authors = all;
    }
    authors
        .iter()
        .filter(|a| {
            !is_match(
                rx!(
                    r"(?i)^\s*(?:div(?:erse|\.)?|verschiedene.*|various.*|anonym(?:us|ous)?|autorenkollektiv|unbekannt.*|unknown.*|n\.?\s?n\.?)\s*$"
                ),
                a,
            )
        })
        .map(|a| {
            sub(
                rx!(r"(?i)(?:[\s,]+(?:jr|sr|junior|senior|ii|iii|dr|prof|ph\.?\s?d|m\.?d)\.?)+\s*$"),
                &a.split_whitespace().collect::<Vec<_>>().join(" "),
                "",
            )
        })
        .filter(|a| !a.is_empty())
        .collect()
}

fn author_names(book: &Value) -> Vec<String> {
    search_authors(book)
        .iter()
        .filter_map(|a| match_words(a).pop())
        .collect()
}

#[derive(PartialEq, Clone, Copy, Debug)]
pub enum Author {
    Named,
    Missing,
    /// the book names nobody a release could carry
    Unknown,
}

fn author(name: &Name, book: &Value) -> Author {
    let names = author_names(book);
    if names.is_empty() {
        return Author::Unknown;
    }
    if names
        .iter()
        .any(|a| name.has(a) || name.words.iter().any(|w| nearly(w, a)))
    {
        return Author::Named;
    }
    Author::Missing
}

// -- volume --------------------------------------------------------------------------------------------------------

/// A name without the numbers that count or measure something: discs, chapters, hours, bitrates, dates.
pub fn without_counts(name: &str) -> String {
    let s = sub(
        rx!(r"(?<!\d)(?:(?:19|20)\d\d[-./]\d{1,2}[-./]\d{1,2}|\d{1,2}[-./]\d{1,2}[-./](?:19|20)\d\d)(?!\d)"),
        name,
        " ",
    );
    let s = sub(
        rx!(
            r"(?i)(?<![a-z\d])(?:cds?|dis[ck]s?|dvds?|tracks?|kapitel|chapters?|seiten?)[\s._]*\d+(?:\s*(?:-|–|bis|to|von|of|/)\s*\d+)?(?!\d)"
        ),
        &s,
        " ",
    );
    sub(
        rx!(
            r"(?i)(?<![a-z\d])\d+(?:[.,]\d+)?[\s._]*(?:x[\s._]*)?(?:mp3[\s._-]*)?(?:cds?|dvds?|dis[ck]s?|kbps|kbits?(?:/?s)?|kb/?s|khz|hz|bit|std|stunden?|hrs?|hours?|h|min|minuten?|minutes?|mb|gb|mib|gib|tracks?|titel|dateien|files|kapitel|chapters?|teile|parts|jahren?|years?)(?![a-zäöü\d])\.?"
        ),
        &s,
        " ",
    )
}

/// BookBeat's radio plays and children's series: "Folge 1: Von Idioten umzingelt!" by "Gregs Tagebuch" – no series, and
/// its name stands where the author belongs.
pub fn brand(book: &Value) -> Option<String> {
    let numbered = is_match(
        rx!(r"(?i)^\s*(?:folge|band|teil|episode|nr\.?)\s*\d{1,4}\s*[:\-–—]"),
        s(book, "title"),
    );
    (s(book, "series").trim().is_empty() && numbered)
        .then(|| strs(&book["authors"]).into_iter().next())
        .flatten()
}

/// The series of a book, also when the shop only names it as the author.
pub fn series_name(book: &Value) -> String {
    brand(book).unwrap_or_else(|| s(book, "series").to_string())
}

/// The volume asked for: the shop's position, else the number in the title.
fn volume(book: &Value) -> Option<i64> {
    releases::volumes(book)
        .or_else(|| releases::title_volume(book))
        .filter(|v| *v > 0)
}

/// "1-3": the volumes of a book that is a whole series.
pub fn range(book: &Value) -> Option<(i64, i64)> {
    let pos = s(book, "series_position");
    let c = rx::search(rx!(r"^\s*(\d{1,3})\s*[-–]\s*(\d{1,3})\s*$"), pos)?;
    let (a, b) = (c[1].parse().ok()?, c[2].parse().ok()?);
    (a < b).then_some((a, b))
}

/// The number runs of a book's own title ("11/22/63", "9-11"), which are no volumes: taken out of the name.
fn without_title_numbers(name: &str, book: &Value) -> String {
    let title = s(book, "title");
    let mut out = name.to_string();
    if range(book).is_some() {
        return out;
    }
    for run in findall(rx!(r"((?<!\d)\d+(?:\s*[-–/.:]\s*\d+)+(?!\d))"), title) {
        let parts: Vec<String> = findall(rx!(r"(\d+)"), &run).into_iter().map(norm).collect();
        if let Ok(re) = fancy_regex::Regex::new(&format!(r"(?<!\d)0*{}(?!\d)", parts.join(r"[^\da-zA-Z]+0*"))) {
            out = sub(&re, &out, " ");
        }
    }
    out
}

/// The range of volumes a release announces, for this book.
pub fn pack(name: &str, book: &Value) -> Option<Value> {
    crate::packs::pack_info(&without_title_numbers(name, book))
}

fn pack_volumes(pack: &Value) -> Vec<i64> {
    pack["volumes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_i64)
        .collect()
}

// -- words that are neither author nor title -----------------------------------------------------------------------

/// What the book is known by: people, title, subtitle, series.
fn known_words(book: &Value) -> BTreeSet<String> {
    let mut known = BTreeSet::new();
    for text in strs(&book["authors"])
        .iter()
        .chain(&strs(&book["narrators"]))
        .map(String::as_str)
        .chain([s(book, "title"), s(book, "subtitle"), s(book, "series")])
    {
        known.extend(folded(text));
    }
    known
}

/// Words of a name that belong neither to the book nor to the jargon of releases – and whether they stand in the same
/// piece of the name as the title ("Wiedersehen im Café am Rande der Welt") or in one of their own ("… - Hörverlag").
struct Stray {
    word: String,
    in_title: bool,
}

fn strays(name: &str, book: &Value, title: &[String]) -> Vec<Stray> {
    let known = known_words(book);
    let volume = volume(book).map(|v| v.to_string());
    let joined: Vec<String> = known.iter().filter(|w| w.len() >= 6).cloned().collect();
    // the release group at the end of a scene name ("…-2023-BEISPIEL") is no word of the title
    let name = without_counts(&sub(rx!(r"-[A-Za-z0-9]{2,14}$"), name.trim(), ""));
    // two words of the title written as one ("AchtNaechte")
    let two_known = |w: &str| {
        w.is_char_boundary(3)
            && (3..w.len().saturating_sub(2)).any(|i| known.contains(&w[..i]) && known.contains(&w[i..]))
    };
    let mut out = Vec::new();
    // who wrote it is unknown when the shop names the series instead: what stands before the series is the author
    let mut author_first = brand(book).map(|_| series_words(book));
    for piece in rx::split(rx!(r"[\s._]+[-–—][\s._]+|[()\[\]{}:]"), &name) {
        let here = Name::new(&piece);
        if let Some(series) = &author_first {
            if !series.iter().any(|w| here.has(w)) {
                continue;
            }
            author_first = None;
        }
        let in_title = title.iter().any(|w| here.has(w));
        // "Edelstein-Trilogie 01 - Rubinrot": what stands before the right number is the series, whatever the shop
        // calls it
        if !in_title && volume.is_some() && here.words.len() > 1 && here.words.last() == volume.as_ref() {
            continue;
        }
        for raw in piece.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()) {
            for w in folded(raw) {
                if w.chars().count() >= 4
                    && !w.chars().any(|c| c.is_ascii_digit())
                    && !known.contains(&w)
                    && !releases::says_nothing(&w)
                    // half of a word that is known ("Acht" of "AchtNacht"), or a slip of the pen
                    && !joined.iter().any(|k| k.starts_with(&w) && here.has(k) || k.ends_with(&w) && here.has(k))
                    && !joined.iter().any(|k| nearly(k, &w))
                    && !two_known(&w)
                {
                    out.push(Stray {
                        word: raw.to_string(),
                        in_title,
                    });
                }
            }
        }
    }
    out
}

// -- the verdict on the name ----------------------------------------------------------------------------------------

/// What a release name says about the book that is asked for.
#[derive(Debug)]
pub enum Reading {
    /// it names the book; `doubt`: why a person should look before it is loaded; `share`: how much of the title
    Book { share: f64, doubt: Option<String> },
    /// it names another book, or not enough (the reason)
    Other(String),
}

/// How the title was found.
struct Found {
    share: f64,
    /// the words that were looked for
    words: Vec<String>,
    /// only a part of the shop's title, or only series and number: anything else in the name speaks against it
    part: bool,
    /// what the name leaves out may be what makes this book another one ("Die 1%-Methode – das Workbook")
    missing: Option<String>,
}

/// "Die 1%-Methode – Minimale Veränderung …" → the title proper and what follows it.
pub fn main_title(title: &str) -> Option<(String, String)> {
    let title = clean_title(title);
    let c = rx::search(
        rx!(r"^(.*?\w.*?)(?:\s*:\s+|\s+[-–—]\s+|(?<=\p{L}{4})\.\s+(?=\p{Lu}))(.*\w.*)$"),
        &title,
    )?;
    Some((c[1].trim().to_string(), c[2].trim().to_string()))
}

fn series_words(book: &Value) -> Vec<String> {
    let words = title(&series_core(&series_name(book)));
    let authors: BTreeSet<String> = strs(&book["authors"]).iter().flat_map(|a| folded(a)).collect();
    // "Fitzek Thriller" is no name of a series
    if brand(book).is_none() && words.iter().all(|w| authors.contains(w)) {
        return Vec::new();
    }
    words
}

fn find_title(name: &Name, raw: &str, book: &Value, pack: Option<&Value>) -> Result<Found, f64> {
    let full = title(s(book, "title"));
    let found = |words: Vec<String>, part: bool| Found {
        share: name.share(&words),
        words,
        part,
        missing: None,
    };
    if name.carries(&full) {
        return Ok(found(full, false));
    }
    let series = series_words(book);
    let only_series = |words: &[String]| words.iter().all(|w| number(w) || series.contains(w));
    if let Some((main, tail)) = main_title(s(book, "title")) {
        let (main, rest) = (title(&main), title(&tail));
        if !only_series(&main) && name.all(&main) {
            // a sentence explains the title, one or two words belong to it
            let own = rest.len() <= 2 && !name.all(&rest);
            return Ok(Found {
                missing: own.then_some(tail),
                ..found(main, true)
            });
        }
        // "Eragon - Das Vermächtnis der Drachenreiter": the title proper comes after the series
        if only_series(&main) && name.all(&rest) && (rest.len() > 1 || name.all(&main)) {
            return Ok(found(rest, true));
        }
    }
    // "Das Lied von Eis und Feuer 01" with the title proper as the subtitle
    if !series.is_empty() && only_series(&full) {
        let sub = title(s(book, "subtitle"));
        let says = sub.iter().any(|w| !number(w) && !releases::says_nothing(w));
        if says && !only_series(&sub) && name.all(&sub) && (sub.len() > 1 || name.all(&series)) {
            return Ok(found(sub, true));
        }
    }
    // "Gregs Tagebuch 1": series and number, and nothing else that could be a title
    if name.all(&series)
        && let Some(vol) = volume(book).filter(|_| !s(book, "series_position").contains(['.', ',']))
        && match pack {
            Some(p) => pack_volumes(p).contains(&vol),
            None => releases::release_volumes(raw, book) == BTreeSet::from([vol]),
        }
    {
        return Ok(found(series, true));
    }
    Err(name.share(&full))
}

/// Without the author, a name is certain only when it carries series, number and title of an episode
/// ("TKKG 072 - Taschengeld für ein Gespenst", "Perry Rhodan Silber Edition 176").
fn numbered_episode(name: &Name, raw: &str, book: &Value, found: &Found) -> bool {
    if found.part {
        return false;
    }
    // the whole series and the whole title: "Bibi Blocksberg - Die große Hexenparty"
    let series = series_words(book);
    if name.all(&series) && found.share >= 1.0 && !found.words.iter().all(|w| series.contains(w)) {
        return true;
    }
    let Some(vol) = volume(book) else {
        return false;
    };
    let vol = vol.to_string();
    if found.words.contains(&vol) && found.words.len() > 1 {
        return true;
    }
    let first = title(&series_core(&series_name(book)))
        .into_iter()
        .find(|w| w.chars().count() >= 4);
    first.is_some_and(|w| name.has(&w)) && Name::new(&without_counts(raw)).has(&vol)
}

/// The first word of a name that belongs neither to the book nor to the jargon of releases, as it is written there.
pub fn other_word(name: &str, book: &Value, title: &[String]) -> Option<String> {
    strays(name, book, title).into_iter().next().map(|x| x.word)
}

/// Author, title and volume of a release name against the book.
pub fn read(raw: &str, book: &Value) -> Reading {
    // names from a Mac carry "ü" as two characters
    let raw: &str = &raw.nfc().collect::<String>();
    let name = Name::new(raw);
    let pack = pack(raw, book);
    let who = author(&name, book);
    let by_episode = who == Author::Missing && releases::series_episode(raw, book, &name.set);
    let found = find_title(&name, raw, book, pack.as_ref());
    let first_author = strs(&book["authors"]).first().cloned().unwrap_or_default();
    let mut doubt = None;
    if who != Author::Named && !by_episode {
        let certain = found.as_ref().is_ok_and(|f| numbered_episode(&name, raw, book, f));
        let whole = found
            .as_ref()
            .is_ok_and(|f| !f.part && f.words.len() >= 3 && f.share >= 1.0 && strays(raw, book, &f.words).is_empty());
        if !certain && !whole && who == Author::Missing {
            return Reading::Other(t("Autor „{name}“ fehlt im Namen", &[("name", &first_author)]));
        }
        if !certain {
            doubt = Some(t("kein Autor im Namen", &[]));
        }
    }
    let found = match found {
        Ok(f) => f,
        Err(_) if title(s(book, "title")).is_empty() => {
            return Reading::Other(t("Hörbuch ohne Titel", &[]));
        }
        Err(share) => {
            return Reading::Other(t(
                "Titel passt nicht ({n} % der Wörter)",
                &[("n", &releases::py_round(share * 100.0).to_string())],
            ));
        }
    };
    let strays = strays(raw, book, &found.words);
    let volume = volume(book);
    if found.part
        && pack.is_none()
        && let Some(stray) = strays.iter().find(|x| x.in_title)
    {
        // only a part of the title is there, and the same piece of the name says something else as well
        return Reading::Other(t("anderer Titel („{word}“ im Namen)", &[("word", &stray.word)]));
    }
    let only_series = found.part && found.words == series_words(book);
    if only_series
        && pack.is_none()
        && let Some(stray) = strays.first()
    {
        return Reading::Other(t("anderer Titel („{word}“ im Namen)", &[("word", &stray.word)]));
    }
    // series, number, author and title all fit: a word more is no other work
    let confirmed = !found.part
        && pack.is_none()
        && volume.is_some_and(|v| releases::release_volumes(raw, book) == BTreeSet::from([v]));
    if doubt.is_none()
        && let Some(rest) = &found.missing
    {
        doubt = Some(t("„{word}“ fehlt im Namen", &[("word", rest)]));
    }
    if doubt.is_none() && !confirmed {
        let short = found.words.len() <= 2 || found.part;
        let stray = if short {
            strays.first()
        } else {
            leading_stray(raw, book, &found.words, &strays)
        };
        doubt = stray.map(|x| t("„{word}“ im Namen", &[("word", &x.word)]));
    }
    Reading::Book {
        share: found.share,
        doubt,
    }
}

/// How far a name is from the book: 0 it names it, 1 only its author, 2 not even that.
pub fn distance(raw: &str, book: &Value) -> u8 {
    match read(raw, book) {
        Reading::Book { .. } => 0,
        Reading::Other(_) if author(&Name::new(raw), book) == Author::Named => 1,
        Reading::Other(_) => 2,
    }
}

/// For titles of three words and more only a word right before the title counts ("Wiedersehen im Café am Rande der
/// Welt" for "Das Café am Rande der Welt"): behind it there may stand anything.
fn leading_stray<'a>(raw: &str, book: &Value, title: &[String], strays: &'a [Stray]) -> Option<&'a Stray> {
    let authors: BTreeSet<String> = strs(&book["authors"]).iter().flat_map(|a| folded(a)).collect();
    for piece in rx::split(rx!(r"[\s._]+[-–—][\s._]+|[()\[\]{}:]"), raw) {
        let words: Vec<&str> = piece
            .split(|c: char| !c.is_alphanumeric())
            .filter(|w| !w.is_empty())
            .collect();
        let here = Name::new(&piece);
        if !here.carries(title) {
            continue;
        }
        let first = words
            .iter()
            .position(|w| folded(w).iter().any(|f| title.contains(f)))
            .unwrap_or(0);
        // what stands before the author belongs to the packaging
        let after_author = words[..first]
            .iter()
            .rposition(|w| folded(w).iter().any(|f| authors.contains(f)))
            .map_or(0, |i| i + 1);
        return strays
            .iter()
            .find(|x| x.in_title && words[after_author..first].iter().any(|w| *w == x.word));
    }
    None
}

// -- language -------------------------------------------------------------------------------------------------------

/// Languages a release may be marked with, besides German and English.
const LANGUAGES: &[(&str, &[&str])] = &[
    ("fr", &["french", "francais", "vff"]),
    ("it", &["italian", "italiano"]),
    ("es", &["spanish", "espanol", "castellano"]),
    ("nl", &["dutch", "nederlands", "nederlandse", "luisterboek"]),
    ("pl", &["polish", "polski", "polska"]),
    ("pt", &["portuguese", "portugues"]),
    ("ru", &["russian"]),
    ("sv", &["swedish", "svenska", "ljudbok"]),
    ("da", &["danish", "dansk", "lydbog"]),
    ("no", &["norwegian", "norsk", "lydbok"]),
    ("fi", &["finnish", "suomi"]),
    ("cs", &["czech", "cesky"]),
    ("hu", &["hungarian", "magyar"]),
    ("tr", &["turkish", "turkce"]),
];

/// The language a release name is marked with ("de", "en", "fr" …), "" when it says nothing.
pub fn marked_language(name: &str) -> String {
    let text = name.replace(['_', '.'], " ");
    if is_match(
        rx!(
            // DE as a mark is written in capitals; small it is one only in brackets or before the year or the format –
            // "Simone de Beauvoir" and "De Odyssee" are no German releases
            r"(?i)\b(?:german|deutsch|ger)\b|(?-i:(?<![A-Za-z])DE(?![A-Za-z]))|[\[(]\s*de\s*[\])]|[-\s]de[-\s]+(?=(?:(?:19|20)\d\d|web|\d*cd|mp3|m4b|flac|abook|audiobook)\b)"
        ),
        &text,
    ) {
        return "de".into();
    }
    if is_match(
        rx!(
            r"(?i)\b(?:english|englisch|eng)\b|(?-i:(?<![A-Za-z])EN(?![A-Za-z]))|[\[(]\s*en\s*[\])]|[-\s]en[-\s]+(?=(?:(?:19|20)\d\d|web|\d*cd|mp3|m4b|flac|abook|audiobook)\b)"
        ),
        &text,
    ) {
        return "en".into();
    }
    let words = match_words(&text);
    LANGUAGES
        .iter()
        .find(|(_, marks)| words.iter().any(|w| marks.contains(&w.as_str())))
        .map(|(code, _)| (*code).to_string())
        .unwrap_or_default()
}

/// The language of a release of this book, and whether the name marks it (true) or only its words suggest it. The
/// book's own words say nothing: "The German Wife" is no German release, and the German edition of "The Secret of
/// Secrets" keeps its English title.
pub fn language(name: &str, book: &Value) -> (String, bool) {
    let known = known_words(book);
    let rest = findall(rx!(r"(\w+|[^\w]+)"), name)
        .into_iter()
        .map(|p| {
            let w = folded(&p);
            if !w.is_empty() && !matches!(p.as_str(), "DE" | "EN") && w.iter().all(|x| known.contains(x)) {
                " ".to_string()
            } else {
                p
            }
        })
        .collect::<String>();
    let marked = marked_language(&rest);
    if !marked.is_empty() {
        return (marked, true);
    }
    (releases::guess_language(&rest), false)
}

/// The title is written in the other language ("The Secret of Secrets" for a German book) and nothing in the name says
/// which edition it is.
pub fn language_open(name: &str, book: &Value, want: &str) -> bool {
    let of_title = if is_match(rx!(r"^The\s"), s(book, "title")) {
        "en".to_string()
    } else {
        // without the original title some shops add: "Das Café … [The Cafe on the Edge of the World]"
        releases::guess_language(&clean_title(s(book, "title")))
    };
    if want.is_empty() || of_title.is_empty() || of_title == want {
        return false;
    }
    let words = Name::new(name);
    let read_by = strs(&book["narrators"])
        .iter()
        .filter_map(|n| match_words(n).pop())
        .any(|n| n.chars().count() >= 4 && words.has(&n));
    !read_by && language(name, book).0.is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slips_of_the_pen_are_no_other_words() {
        assert!(nearly("schneewitchen", "schneewittchen"));
        assert!(nearly("dostojewski", "dostojewskij"));
        assert!(nearly("vermachtins", "vermachtnis"));
        assert!(!nearly("todesmal", "todesreigen"));
        assert!(!nearly("band", "bald")); // short words: another word
        assert!(!nearly("verlust", "berlust"));
    }

    #[test]
    fn numbers_that_count_are_taken_out() {
        for name in [
            "CD 01-12",
            "2 MP3-CDs",
            "128 kbps",
            "44.1 KHZ",
            "14 Std. 19 Min.",
            "Kapitel 1-20",
            "2004-03-08",
            "3 Teile",
        ] {
            let left = without_counts(name);
            assert!(!left.chars().any(|c| c.is_ascii_digit()), "{name} → {left}");
        }
        for name in [
            "Band 5",
            "Todesmal 5 MP3",
            "Folge 012",
            "Sneijder 05 - Todesmal",
            "Teil 2 (2019)",
        ] {
            assert_eq!(without_counts(name), name);
        }
    }

    #[test]
    fn the_title_proper() {
        let m = |x: &str| main_title(x).map(|m| m.0).unwrap_or_default();
        assert_eq!(
            m("Die 1%-Methode – Minimale Veränderung, maximale Wirkung"),
            "Die 1%-Methode"
        );
        assert_eq!(
            m("Rich Dad Poor Dad - Was die Reichen - und die Mittelschicht"),
            "Rich Dad Poor Dad"
        );
        assert_eq!(m("Die Woche danach. Ein Stundenbuch der Hoffnung"), "Die Woche danach");
        assert_eq!(m("Dr. Jekyll und Mr. Hyde"), "");
        assert_eq!(m("Die Känguru-Chroniken"), "");
    }

    #[test]
    fn marks_of_a_language() {
        for (name, want) in [
            ("Simone.de.Beauvoir.-.The.Second.Sex", ""),
            ("Homer-De Odyssee op Koelsch", ""),
            ("homer-odyssee-de-2013-web-flac", "de"),
            ("Titel (de)", "de"),
            ("Titel - DE - MP3", "de"),
            ("Titel.iTALiAN.MP3", "it"),
            ("Alles Gute en Masse", ""),
            ("Title.EN.MP3", "en"),
        ] {
            assert_eq!(marked_language(name), want, "{name}");
        }
    }
}
