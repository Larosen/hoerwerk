//! Chapter names from track files and tags (encoder.chapter_title / chapter_titles / looks_generic).

use crate::text::t;
use std::sync::LazyLock;

use regex_lite::Regex;

static GENERIC: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^\s*(?:track|kapitel|chapter|chapitre|cap[ií]tulo|capitolo|hoofdstuk|teil|part|cd|disc|disk|titel)?[\s_.-]*\d+\s*$")
        .expect("valid regex")
});
static LEADING_NUMBER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\s*\d{1,4}(?:\s*[-_.)]\s*|\s+)").expect("valid regex"));
static BARE_WORD: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)^(?:track|kapitel|chapter|teil|part|titel|cd|disc)$").expect("valid regex"));
static YEAR: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s*[(\[]\s*(?:19|20)\d\d\s*[)\]]").expect("valid regex"));
static CHAPTER_WORD: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^\s*(?:kapitel|chapter|track|teil|part|titel|folge)[\s.]*$").expect("valid regex")
});
static SPACES: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s+").expect("valid regex"));
/// A counter in front of a name: "01", "Track 1", "[01]", "#1" – or two of them, disc and track: "1-01", "CD 1 - 02",
/// "CD 1 - Track 02". With spaces around the dash the second one must look like a track number: "01 - 3. Mai" is the
/// third of May. A pair with a dot ("1.2 Grundlagen") is the number of a section.
static COUNTER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)^\s*[\[(#]?\s*(?:(?:track|titel|nr|cd|disc|disk)\.?\s*)?(\d{1,4})(?:(?:[-_]|\s*[-_,]?\s*(?:track|titel|nr)\.?\s*)(\d{1,4})|\s*[-_]\s*(0\d{1,3})|\.(\d{1,4}))?(?:\s*[-_.:)\]–—]+\s*|\s+|$)",
    )
    .expect("valid regex")
});
/// A counter behind a name: "Der Anfang - 01", "Der Anfang (1)".
static TRAILING_COUNTER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(.*\S)\s*(?:\s[-–—]\s*|[(\[])(\d{1,4})[)\]]?$").expect("valid regex"));
/// "1. Kapitel", "2. Kapitel - Die Mitte": the number belongs to the word.
static NUMBERED_CHAPTER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^\s*(\d{1,4})\.\s*(kapitel|chapter|teil|part)(\s*(?:[-–—:,.(].*)?)$").expect("valid regex")
});
/// "Kap. 1", "Kapitel1", "Kapitel: 1", "Ch. 1 - …" → word and number apart.
static CHAPTER_ABBR: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^(kapitel|kap|chapter|chap|ch|teil|part|folge)\b?[\s.:_#-]*(\d.*)$").expect("valid regex")
});
/// "von 45", "of 45", "/45" behind a chapter's number.
static OF_TOTAL: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)^(?:von|of|aus|/)\s*\d{1,4}\b").expect("valid regex"));
static UP_TO: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\s*[-–—]\s*(\d{1,4})\s*$").expect("valid regex"));
static AND_MORE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)^(?:[&+/]|und\b|and\b|bis\b|to\b|u\.)\s*\d").expect("valid regex"));
static AUDIO_FILE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)^(.*\S)\.(?:mp3|m4a|m4b|flac|ogg|opus|aac|wav|wma)$").expect("valid regex"));
static ALL_IN_BRACKETS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\([^()]*\)$").expect("valid regex"));
/// A name that ends in its part ("Die Teilung, Teil 1", "Der Weg (Teil 2)"): it gets no second part number.
static ENDS_IN_PART: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\b(?:teil|part|partie|parte|deel)\s*\d{1,4}\s*\)?$").expect("valid regex"));
/// "Teil 2" / "Part 2" and nothing else.
static ONLY_PART: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)^\s*(teil|part)\s*0*(\d{1,4})\s*$").expect("valid regex"));

/// What a number in front of it counts in the story itself: "5 Uhr", "3. Mai", "2 Jahre zuvor" – no track number.
const MEASURED: &[&str] = &[
    "uhr",
    "jahr",
    "jahre",
    "jahren",
    "tag",
    "tage",
    "tagen",
    "nacht",
    "nachte",
    "stunde",
    "stunden",
    "woche",
    "wochen",
    "monat",
    "monate",
    "monaten",
    "minute",
    "minuten",
    "sekunde",
    "sekunden",
    "grad",
    "meter",
    "kilometer",
    "year",
    "years",
    "day",
    "days",
    "night",
    "nights",
    "hour",
    "hours",
    "week",
    "weeks",
    "month",
    "months",
    "minutes",
    "januar",
    "februar",
    "marz",
    "april",
    "mai",
    "juni",
    "juli",
    "august",
    "september",
    "oktober",
    "november",
    "dezember",
    "january",
    "february",
    "march",
    "may",
    "june",
    "july",
    "october",
    "december",
];
/// Words a book counts with ("Tag 1", "Brief 3"): the word belongs to the name, whoever repeats it.
const COUNTED: &[&str] = &[
    "tag",
    "nacht",
    "woche",
    "monat",
    "jahr",
    "stunde",
    "brief",
    "akt",
    "szene",
    "buch",
    "lektion",
    "ubung",
    "episode",
    "fall",
    "geschichte",
    "gesang",
    "strophe",
    "day",
    "night",
    "week",
    "month",
    "year",
    "hour",
    "letter",
    "act",
    "scene",
    "book",
    "lesson",
    "story",
    "case",
];

/// "08:15 Uhr", "12.03.1944": a time or a date is a name, whatever counts up in it.
static TIME_OR_DATE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^\s*(?:\d{1,2}:\d{2}|\d{1,2}\.\s?\d{1,2}\.\s?(?:\d{4}|\d{2}))\b").expect("valid regex")
});

/// A year as the name of a chapter – "Kapitel 1848" is none.
fn is_year(name: &str) -> bool {
    let n = name.trim();
    n.len() == 4 && n.parse::<u32>().is_ok_and(|y| (1500..2100).contains(&y))
}
static MURK: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)^\s*(?:track|titel|nr|no|cd|disc|disk)?[\s_.#-]*\d+\s*$").expect("valid regex"));
static BRACKETS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\([^)]*\)|\[[^\]]*\]").expect("valid regex"));
static CHAPTER_START: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^(kapitel|chapter|chapitre|cap[ií]tulo|capitolo|hoofdstuk|teil|part|folge)\s+(.+)$")
        .expect("valid regex")
});
static ORDINAL_CHAPTER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)^([a-zäöüß]+)\s+(kapitel|chapter|teil|part)\b(.*)$").expect("valid regex"));
static ENGLISH_CHAPTER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)(?:^|\s)chapter\s").expect("valid regex"));
static GERMAN_CHAPTER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)(?:^|\s)kapitel\s").expect("valid regex"));
static NUMBER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\d+").expect("valid regex"));

const SEP: &str = " -–—:_.,/|";

pub fn is_generic(name: &str) -> bool {
    GENERIC.is_match(name)
}

/// True if chapter names carry no information ("Track 01", "1", "Kapitel 3").
pub fn looks_generic<S: AsRef<str>>(titles: &[S]) -> bool {
    titles.len() <= 1 || titles.iter().all(|x| is_generic(x.as_ref()))
}

fn stem(rel_path: &str) -> &str {
    let base = rel_path.rsplit('/').next().unwrap_or(rel_path);
    match base.rfind('.') {
        Some(i) if i > 0 && !base[..i].chars().all(|c| c == '.') => &base[..i],
        _ => base,
    }
}

/// Name for the chapter of one source file. `tag` prefers the title tag, `filename` the file name;
/// `auto` the tag when there is a real one, otherwise the cleaned file name.
pub fn chapter_title(rel_path: &str, tag_title: Option<&str>, mode: &str) -> String {
    let stem = stem(rel_path);
    let tag = tag_title.unwrap_or("").trim();
    if mode == "tag" && !tag.is_empty() {
        return tag.to_string();
    }
    if mode == "auto" && !tag.is_empty() && !is_generic(tag) {
        return tag.to_string();
    }
    if mode == "filename" {
        return stem.to_string();
    }
    let clean = LEADING_NUMBER.replace(stem, "").replace('_', " ").trim().to_string();
    let plain = stem.replace('_', " ").trim().to_string();
    let section = COUNTER.captures(&plain).is_some_and(|c| c.get(4).is_some());
    if NUMBERED_CHAPTER.is_match(&plain) || section || (!plain.starts_with('0') && measured(&clean)) {
        return plain; // "1. Kapitel – Der Anfang", "1.2 Grundlagen", "5 Uhr"
    }
    if clean.is_empty() || BARE_WORD.is_match(&clean) {
        return stem.replace('_', " ").trim().to_string(); // "01 Kapitel": the number is the information
    }
    clean
}

/// Does the text go on with what a number counts ("Uhr", "Mai")?
fn measured(rest: &str) -> bool {
    crate::words::match_words(rest)
        .first()
        .is_some_and(|w| MEASURED.contains(&w.as_str()))
}

/// Clean chapter names of one book together (only the book title known, language from the UI).
pub fn chapter_titles<S: AsRef<str>>(names: &[S], book_title: &str) -> Vec<String> {
    let known: Vec<String> = Some(book_title.trim())
        .filter(|x| !x.is_empty())
        .map(str::to_string)
        .into_iter()
        .collect();
    clean_once(names, &known, "").names
}

/// What the cleaning made of the names – and whether most of the raw names was repeated text.
pub struct Cleaned {
    pub names: Vec<String>,
    pub repetitive: bool,
    /// Per chapter, what was done to its name (codes, see `reason_text`); empty = left as it was.
    pub reasons: Vec<Vec<&'static str>>,
}

/// How many chapter names have something wrong with them: they repeat the book's title or a text every chapter has,
/// carry a catalogue id, or are only a track number. Not how today's rules would write them – "1. Kapitel",
/// "Kap. 6 Der Garten" or "Chapter 1" read well, the preview may offer another form, but they are no finding: else
/// every better rule puts books on the list again that were fine.
pub fn faults<S: AsRef<str>>(names: &[S], known: &[String], lang: &str) -> usize {
    let cleaned = clean_titles(names, known, lang);
    names
        .iter()
        .zip(cleaned.names.iter().zip(&cleaned.reasons))
        .filter(|(old, (new, why))| {
            let old = old.as_ref();
            old != new.as_str()
                && (why.iter().any(|c| matches!(*c, "book" | "shared" | "id"))
                    || (why.iter().any(|c| matches!(*c, "numbered" | "all_numbered")) && !names_a_chapter(old)))
        })
        .count()
}

/// A plain chapter number, however it is written: "Kapitel 3", "3. Kapitel", "Kap. 3", "Chapter Three", "Teil 2".
fn names_a_chapter(name: &str) -> bool {
    let form = chapter_form(&raw(name));
    CHAPTER_START.is_match(&form) && is_generic(&form)
}

/// The decision codes in words – for the log and the preview.
pub fn reason_text(code: &str) -> String {
    match code {
        "counter" => t("Zähler entfernt", &[]),
        "book" => t("Buchtitel/Autor entfernt", &[]),
        "shared" => t("wiederholter Text entfernt", &[]),
        "form" => t("Kapitelwort vereinheitlicht", &[]),
        "numbered" => t("nichts Aussagekräftiges – nummeriert", &[]),
        "all_numbered" => t("mehr als die Hälfte ohne Aussage – alle nummeriert", &[]),
        "double" => t("doppelter Name – Teil angehängt", &[]),
        "id" => t("Kennnummer entfernt", &[]),
        "shortened" => t("zu lang – gekürzt", &[]),
        "audible" => t("Name von Audible (Laufzeit und Kapitelzahl passen)", &[]),
        "applemusic" => t("Titelname der CD (Apple Music; Anzahl und Anfänge stimmen)", &[]),
        _ => String::new(),
    }
}

/// Audible's chapter names for a file – only when they surely belong to it: the length agrees within 2 % (at
/// least 2 s), there are as many chapters as the file has, and the names say something.
pub fn adopt_audible(
    file_chapters: usize,
    file_len: f64,
    shop_len: f64,
    shop_titles: &[String],
) -> Option<Vec<String>> {
    let titles: Vec<String> = shop_titles.iter().map(|x| x.trim().to_string()).collect();
    let same_length = shop_len > 0.0 && file_len > 0.0 && (file_len - shop_len).abs() <= (0.02 * shop_len).max(2.0);
    (same_length
        && file_chapters >= 2
        && titles.len() == file_chapters
        && titles.iter().all(|x| !x.is_empty())
        && !looks_generic(&titles))
    .then_some(titles)
}

/// The track names of a CD for a file's chapters – only when they surely belong to it: as many tracks as chapters,
/// the total length agrees within 3 %, and every chapter starts where the track before it ends.
pub fn adopt_tracks(starts: &[f64], file_len: f64, tracks: &[(String, f64)]) -> Option<Vec<String>> {
    let total: f64 = tracks.iter().map(|(_, s)| s).sum();
    if starts.len() < 2 || tracks.len() != starts.len() || total <= 0.0 || file_len <= 0.0 {
        return None;
    }
    if (file_len - total).abs() > (0.03 * total).max(5.0) {
        return None;
    }
    let near = (0.005 * total).max(3.0);
    let mut at = 0.0;
    for (start, (_, secs)) in starts.iter().zip(tracks) {
        if (start - at).abs() > near {
            return None;
        }
        at += secs;
    }
    let names: Vec<String> = tracks.iter().map(|(n, _)| n.trim().to_string()).collect();
    (names.iter().all(|x| !x.is_empty()) && !looks_generic(&names)).then_some(names)
}

/// Do the files' track lengths fit a book's chapters one by one? A fingerprint for works whose title says nothing
/// (a comedy CD under a wrong name, all albums of a series about as long): as many chapters as files, and nearly
/// every chapter as long as its file – to a second or two; the first and last carry the shop's intro and outro.
pub fn tracks_fit(files: &[f64], chapters: &serde_json::Value) -> bool {
    let starts: Vec<f64> = chapters["chapters"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|c| c["start"].as_f64())
        .collect();
    let runtime = chapters["runtime_ms"].as_f64().unwrap_or(0.0) / 1000.0;
    if files.len() < 4 || starts.len() != files.len() || runtime <= 0.0 {
        return false;
    }
    let intro = chapters["intro_ms"].as_f64().unwrap_or(0.0) / 1000.0;
    let outro = chapters["outro_ms"].as_f64().unwrap_or(0.0) / 1000.0;
    let n = files.len();
    let fits = (0..n)
        .filter(|&i| {
            let end = if i + 1 < n { starts[i + 1] } else { runtime };
            let len = end - starts[i];
            let extra = if i == 0 { intro } else { 0.0 } + if i == n - 1 { outro } else { 0.0 };
            (len - files[i]).abs() <= 2.0 + 0.01 * files[i] + extra
        })
        .count();
    fits * 10 >= n * 9
}

/// An episode's name without its counter and year: "Flg. 12 - Liebeszelle", "Folge 12: Liebeszelle",
/// "S01E12 Liebeszelle (2019)" are all "liebeszelle".
fn episode_key(name: &str) -> String {
    let n = name.to_lowercase();
    let n = crate::rx::sub(crate::rx!(r"[\(\[]\s*(?:19|20)\d\d\s*[\)\]]"), &n, " ");
    let n = crate::rx::sub(
        crate::rx!(
            r"^\s*(?:(?:flg|folge|episode|ep|teil|part|kapitel|chapter)\.?\s*\d+|s\d{1,2}\s*e\d{1,3}|#?\d{1,3})\s*[-–:.|]*\s*"
        ),
        &n,
        "",
    );
    crate::rx::findall(crate::rx!(r"[\wäöüß]+"), &n).join(" ")
}

/// How many of a file's chapter names are episodes of a podcast season (0.0 – 1.0): a season is told from the
/// others by the stories it holds, its length alone is often much like the next one's.
pub fn episodes_fit<S: AsRef<str>, T: AsRef<str>>(chapters: &[S], episodes: &[T]) -> f64 {
    let eps: Vec<String> = episodes
        .iter()
        .map(|e| episode_key(e.as_ref()))
        .filter(|e| e.chars().count() >= 4)
        .collect();
    let names: Vec<String> = chapters
        .iter()
        .map(|c| episode_key(c.as_ref()))
        .filter(|c| c.chars().count() >= 4)
        .collect();
    if names.len() < 3 || eps.is_empty() {
        return 0.0;
    }
    let same = |a: &str, b: &str| {
        a == b || {
            let (short, long) = if a.chars().count() <= b.chars().count() {
                (a, b)
            } else {
                (b, a)
            };
            short.chars().count() >= 6 && long.contains(short)
        }
    };
    let hits = names.iter().filter(|n| eps.iter().any(|e| same(n, e))).count();
    hits as f64 / names.len() as f64
}

/// The chapter names of one book, cleaned together. A chapter name keeps only what tells this chapter from
/// the others; the order of the chapters is never touched (it comes from the files before this).
///
/// 1. raw name: years in brackets go, "_" and dots between words of a scene-style name become spaces
/// 2. leading counters ("01 - ", "001.", "Track 3 -", "CD1-07") go – only when (nearly) every name has one
///    and they count up, so "1984" stays a title
/// 3. book title, series and author go from the start or end of a name (case, accents and "(Ungekürzt)",
///    "(Full-Cast Edition)" … don't matter)
/// 4. text most names repeat at their start or end goes – word by word, cut only at a separator
/// 5. "Chapter One - The Worst Birthday" becomes "Chapter 1: The Worst Birthday", "Erstes Kapitel" "Kapitel 1"
/// 6. what says nothing becomes "Kapitel N" / "Chapter N"; doubles get their number; very long names are cut;
///    when more than half is like that, every chapter is numbered
///
/// The result is final: cleaning it again changes nothing (else a book would never leave the "Kapitel" task). What
/// one pass uncovers for the next – a counter every name shares once an odd one is numbered – is done right here.
pub fn clean_titles<S: AsRef<str>>(names: &[S], known: &[String], lang: &str) -> Cleaned {
    let mut done = clean_once(names, known, lang);
    for _ in 0..5 {
        let next = clean_once(&done.names, known, lang);
        if next.names == done.names {
            break;
        }
        done.names = next.names;
        for (all, more) in done.reasons.iter_mut().zip(next.reasons) {
            for code in more {
                if !all.contains(&code) {
                    all.push(code);
                }
            }
        }
    }
    done
}

fn clean_once<S: AsRef<str>>(names: &[S], known: &[String], lang: &str) -> Cleaned {
    let names = without_group(names);
    let raw_names: Vec<String> = names.iter().map(|n| raw(n)).collect();
    let lang = if lang.is_empty() {
        guess_lang(&raw_names)
    } else {
        lang.to_string()
    };
    let mut out = raw_names;
    let mut reasons: Vec<Vec<&'static str>> = vec![vec![]; out.len()];
    // what a step changed is written down per chapter: the log and the preview say why a name became what it is
    let note = |reasons: &mut Vec<Vec<&'static str>>, before: &[String], after: &[String], code: &'static str| {
        for (i, (a, b)) in before.iter().zip(after).enumerate() {
            if a != b && !reasons[i].contains(&code) {
                reasons[i].push(code);
            }
        }
    };
    let title_words: std::collections::HashSet<String> =
        known.iter().flat_map(|k| crate::words::match_words(k)).collect();
    let start = out.clone();
    strip_own_index(&mut out);
    split_glued_numbers(&mut out, &title_words);
    split_glued_leads(&mut out);
    trailing_counters_first(&mut out);
    for n in out.iter_mut() {
        // "1. Kapitel – Der Anfang" before "1." is taken for a track number
        if let Some(c) = NUMBERED_CHAPTER.captures(n) {
            *n = format!("{} {}{}", &c[2], &c[1], &c[3]);
        }
    }
    let numbered_names = out.clone();
    // the leading counter of every name as it was written ("01.", "01-02."): it stays in front of what is left
    let (counters, leads) = strip_counters(&mut out);
    let stripped: Vec<bool> = out.iter().zip(&numbered_names).map(|(a, b)| a != b).collect();
    note(&mut reasons, &start, &out, "counter");
    let stage = out.clone();
    strip_ids(&mut out);
    note(&mut reasons, &stage, &out, "id");
    let length = |v: &[String]| v.iter().map(|n| n.chars().count()).sum::<usize>();
    let before = length(&out);
    let mut known: Vec<Vec<String>> = known
        .iter()
        .map(|k| crate::words::match_words(&without_brackets(k)))
        .filter(|k| !k.is_empty())
        .collect();
    known.sort_by_key(|k| std::cmp::Reverse(k.len()));
    known.dedup();
    let stage = out.clone();
    for n in out.iter_mut() {
        *n = strip_known(n, &known);
    }
    note(&mut reasons, &stage, &out, "book");
    // what the book's name hid is visible now: "01 - Dune II 01" is a stem with a counter
    let stage = out.clone();
    split_glued_numbers(&mut out, &title_words);
    note(&mut reasons, &stage, &out, "counter");
    let stage = out.clone();
    strip_shared(&mut out);
    note(&mut reasons, &stage, &out, "shared");
    let repetitive = before > 0 && (before - length(&out)) * 2 > before;
    let stage = out.clone();
    for n in out.iter_mut() {
        *n = chapter_form(n);
    }
    note(&mut reasons, &stage, &out, "form");
    // names that stay apart by their track numbers need no "(Teil 1)"
    let chapter_word = |n: &String| n.split(' ').next().is_some_and(|w| CHAPTER_WORD.is_match(w));
    let numbers_stay = !out.iter().any(|n| chapter_word(n) || says_nothing(n))
        && stripped.iter().all(|x| *x)
        && leads.iter().all(Option::is_some);
    let (mut names, last) = settle(out, &counters, &lang, numbers_stay);
    // a name that says something keeps its number in front: "01. Der Sammler" (what says nothing is numbered anyway)
    // – unless a name already carries its chapter ("Chapter 1: …"): then the track number is only ballast
    let own_chapters = names.iter().any(chapter_word);
    for (i, name) in names.iter_mut().enumerate() {
        if let (false, true, Some(Some(lead)), None | Some("shortened")) =
            (own_chapters, stripped[i], leads.get(i), last[i])
        {
            *name = shorten(&format!("{lead} {name}"));
        }
    }
    for (r, l) in reasons.iter_mut().zip(last) {
        if let Some(code) = l {
            r.push(code);
        }
    }
    Cleaned {
        names,
        repetitive,
        reasons,
    }
}

/// "101-das_paket_teil_1-grp": the release group at the end of every file name of a scene release.
fn without_group<S: AsRef<str>>(names: &[S]) -> Vec<String> {
    let group = |name: &str| -> Option<String> {
        let (head, tail) = name.trim().rsplit_once('-')?;
        let fits = (2..=12).contains(&tail.len())
            && tail.chars().all(|c| c.is_ascii_alphanumeric())
            && tail.chars().any(|c| c.is_ascii_alphabetic());
        (fits && head.contains('_') && !name.trim().contains(' ')).then(|| tail.to_lowercase())
    };
    let first = names.first().and_then(|n| group(n.as_ref()));
    let all = names.len() >= 3 && first.is_some() && names.iter().all(|n| group(n.as_ref()) == first);
    names
        .iter()
        .map(|n| match n.as_ref().rsplit_once('-') {
            Some((head, _)) if all => head.to_string(),
            _ => n.as_ref().to_string(),
        })
        .collect()
}

// -- rule 1: the raw name -------------------------------------------------------------------------

fn raw(name: &str) -> String {
    use unicode_normalization::UnicodeNormalization;
    // a Mac writes "ü" as two characters, a web page "&" as "&amp;", some taggers put the file name into the title
    let name: String = name.nfc().collect();
    let name = if name.contains('&') {
        crate::htmlent::unescape(&name)
    } else {
        name
    };
    let name = AUDIO_FILE
        .captures(name.trim())
        .map_or(name.clone(), |c| c[1].to_string());
    let mut n = YEAR.replace_all(&name, "").replace('_', " ");
    // only a scene-style name ("Harry.Potter.Kapitel.1", two or more dots between words): "MeinSchatz.ql" keeps its dot
    let inner_dots = n
        .trim()
        .char_indices()
        .filter(|(i, c)| {
            let chars: Vec<char> = n.trim().chars().collect();
            let k = n.trim()[..*i].chars().count();
            *c == '.'
                && *i > 0
                && k > 0
                && chars.get(k - 1).is_some_and(|x| x.is_alphanumeric())
                && chars.get(k + 1).is_some_and(|x| x.is_alphanumeric())
        })
        .count();
    if !n.trim().contains(' ') && inner_dots >= 2 && !TIME_OR_DATE.is_match(&n) {
        // "Harry.Potter.Kapitel.1": a scene-style name – dots between words are spaces
        let chars: Vec<char> = n.chars().collect();
        n = chars
            .iter()
            .enumerate()
            .map(|(i, c)| {
                let word = |j: Option<&char>| j.is_some_and(|c| c.is_alphanumeric());
                if *c == '.' && i > 0 && word(chars.get(i - 1)) && word(chars.get(i + 1)) {
                    ' '
                } else {
                    *c
                }
            })
            .collect();
    }
    SPACES.replace_all(n.trim(), " ").to_string()
}

/// "en" when most names say "Chapter", "de" when they say "Kapitel" – else unknown.
fn guess_lang(names: &[String]) -> String {
    let count = |rx: &Regex| names.iter().filter(|n| rx.is_match(n)).count();
    let (en, de) = (count(&ENGLISH_CHAPTER), count(&GERMAN_CHAPTER));
    if en > de && en * 2 >= names.len() {
        "en".into()
    } else if de > en && de * 2 >= names.len() {
        "de".into()
    } else {
        String::new()
    }
}

/// "Der Federmann002", "Der Federmann003" …: a number stuck to the last word is a counter, not part of the word.
/// Only when (nearly) every name has one and they count up – a single "Apollo 13" or "Catch-22" stays as it is.
fn split_glued_numbers(names: &mut [String], title_words: &std::collections::HashSet<String>) {
    /// (text before, digits) when 1–4 digits end the name right behind a letter.
    fn glued(name: &str) -> Option<(&str, &str)> {
        let digits = name.len() - name.trim_end_matches(|c: char| c.is_ascii_digit()).len();
        let (head, tail) = name.split_at(name.len() - digits);
        (1..=4).contains(&digits).then_some(())?;
        // "Federmann002" (stuck) and "Dune II 01" (a space between) alike
        let head = head.trim_end();
        head.chars()
            .last()
            .is_some_and(char::is_alphabetic)
            .then_some((head, tail))
    }
    /// "Federmann002" (stuck) or "Federmann 02" (with a zero): the counter of a file name.
    fn padded(name: &str) -> bool {
        glued(name).is_some_and(|(head, digits)| digits.starts_with('0') || name.len() == head.len() + digits.len())
    }
    let n = names.len();
    if n < 3 {
        return;
    }
    let found: Vec<Option<u64>> = names
        .iter()
        .map(|x| glued(x).and_then(|(_, d)| d.parse().ok()))
        .collect();
    if found.iter().flatten().count() * 10 < n * 9 {
        return;
    }
    let nums: Vec<u64> = found.iter().flatten().copied().collect();
    if !nums.windows(2).all(|w| w[1] > w[0]) {
        return;
    }
    // the same text in front of every counter is ballast whoever wrote it (title missing from the metadata, a typo
    // in it …): only the counter is left, and a bare counter becomes "Kapitel N" later
    let stems: std::collections::HashSet<String> = names
        .iter()
        .filter_map(|x| {
            glued(x).map(|(head, _)| {
                // numbers inside the stem do not count ("01 - Dune II" and "02 - Dune II" are one stem)
                crate::words::match_words(head)
                    .into_iter()
                    .map(|w| {
                        if w.chars().all(|c| c.is_ascii_digit()) {
                            "#".to_string()
                        } else {
                            w
                        }
                    })
                    .collect::<Vec<_>>()
                    .join(" ")
            })
        })
        .collect();
    // a stem that ends in "Kapitel" / "Teil" … is not ballast: the counter after it makes "Kapitel 3"
    let same_stem = stems.len() == 1
        && stems.iter().all(|s| !s.rsplit(' ').next().is_some_and(|w| CHAPTER_WORD.is_match(w) || COUNTED.contains(&w)))
        // "Level 1", "Level 2": one word the book's title does not know, counted without a leading zero – a name
        && !stems.iter().all(|s| !s.contains(' ') && !title_words.contains(s) && !names.iter().any(|n| padded(n)));
    for name in names.iter_mut() {
        if let Some((head, digits)) = glued(name) {
            *name = if same_stem {
                digits.to_string()
            } else {
                format!("{head} {digits}")
            };
        }
    }
}

/// "9: Doppel-D" at position 9: the position put in front of a name by an earlier tidy-up is not part of the name.
fn strip_own_index(names: &mut [String]) {
    for (i, name) in names.iter_mut().enumerate() {
        if let Some(rest) = name.strip_prefix(&format!("{}: ", i + 1))
            && !rest.trim().is_empty()
        {
            *name = rest.trim().to_string();
        }
    }
}

/// "Der Sammler 103545913": a long number after the title (a track or catalogue id) goes when nearly every name
/// has one.
fn strip_ids(names: &mut [String]) {
    static ID: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(.*\S)\s+\d{7,}$").expect("valid regex"));
    let n = names.len();
    let have = names.iter().filter(|x| ID.is_match(x)).count();
    if n < 2 || have * 10 < n * 9 {
        return;
    }
    for name in names.iter_mut() {
        if let Some(c) = ID.captures(name) {
            *name = c[1].trim().to_string();
        }
    }
}

// -- rule 2: counters -----------------------------------------------------------------------------

/// "01Prolog", "02Der Anruf": a counter stuck to the name, when (nearly) every name has one and they count up.
fn split_glued_leads(names: &mut [String]) {
    let glued = |name: &str| -> Option<(usize, u64)> {
        let digits = name.len() - name.trim_start_matches(|c: char| c.is_ascii_digit()).len();
        let next = name[digits..].chars().next()?;
        ((2..=4).contains(&digits) && next.is_alphabetic()).then_some((digits, name[..digits].parse().ok()?))
    };
    let found: Vec<Option<(usize, u64)>> = names.iter().map(|n| glued(n)).collect();
    let nums: Vec<u64> = found.iter().flatten().map(|x| x.1).collect();
    if names.len() < 3
        || nums.len() * 10 < names.len() * 9
        || !names.iter().any(|n| n.starts_with('0'))
        || !nums.windows(2).all(|w| w[1] > w[0])
    {
        return;
    }
    for (name, f) in names.iter_mut().zip(&found) {
        if let Some((at, _)) = f {
            name.insert(*at, ' ');
        }
    }
}

/// "Der Anfang - 01", "Die Mitte - 02": a counter behind the name goes to the front like any other – when every name
/// has one, they count 1, 2, 3 …, and the names in front of them differ (the same text is the book's title, see below).
fn trailing_counters_first(names: &mut [String]) {
    let found: Vec<Option<(String, String)>> = names
        .iter()
        .map(|n| {
            TRAILING_COUNTER
                .captures(n)
                .map(|c| (c[1].trim().to_string(), c[2].to_string()))
        })
        .collect();
    let Some(all) = found.into_iter().collect::<Option<Vec<_>>>() else {
        return;
    };
    let nums: Vec<u64> = all.iter().filter_map(|x| x.1.parse().ok()).collect();
    let word = |head: &str| head.split_whitespace().last().unwrap_or("").to_lowercase();
    if all.len() < 3
        || nums[0] > 1
        || !nums.windows(2).all(|w| w[1] == w[0] + 1)
        || all.iter().all(|x| x.0 == all[0].0)
        || all
            .iter()
            .any(|(head, _)| CHAPTER_WORD.is_match(&word(head)) || COUNTER.is_match(head))
    {
        return;
    }
    for (name, (head, num)) in names.iter_mut().zip(all) {
        *name = format!("{num}. {head}");
    }
}

/// The tracks of several discs one after the other: 1, 2, 3, 1, 2 – the disc of each, when every disc starts at 0 or 1
/// and counts on by one.
fn discs(nums: &[u64]) -> Option<Vec<usize>> {
    let mut out = Vec::with_capacity(nums.len());
    let (mut disc, mut length) = (1, 0);
    for (i, n) in nums.iter().enumerate() {
        if i == 0 || *n != nums[i - 1] + 1 {
            if *n > 1 || (i > 0 && length < 2) {
                return None;
            }
            disc += usize::from(i > 0);
            length = 0;
        }
        length += 1;
        out.push(disc);
    }
    (disc > 1 && length >= 2).then_some(out)
}

/// The counter of every name as a number (for "Kapitel N" later, only when they are plain numbers), and as it goes in
/// front of the name again ("01.", "1-02.", "1.2").
type Counters = (Vec<Option<u64>>, Vec<Option<String>>);

/// Leading counters go when at least 90 % of the names (two or more) have one and they count up.
fn strip_counters(names: &mut [String]) -> Counters {
    let n = names.len();
    let none = (vec![None; n], vec![None; n]);
    if n < 2 {
        return none;
    }
    struct Found {
        first: u64,
        second: Option<u64>,
        lead: String,
        end: usize,
    }
    let found: Vec<Option<Found>> = names
        .iter()
        .map(|name| {
            COUNTER.captures(name).map(|c| {
                let second = c.get(2).or(c.get(3)).or(c.get(4)).map(|m| m.as_str());
                Found {
                    first: c[1].parse().unwrap_or(0),
                    second: second.and_then(|x| x.parse().ok()),
                    lead: match (second, c.get(4)) {
                        (Some(b), Some(_)) => format!("{}.{b}", &c[1]),
                        (Some(b), None) => format!("{}-{b}.", &c[1]),
                        _ => format!("{}.", &c[1]),
                    },
                    end: c.get(0).map_or(0, |m| m.end()),
                }
            })
        })
        .collect();
    let have = found.iter().flatten().count();
    if have * 10 < n * 9 {
        return none;
    }
    // the number counts something in the story ("5 Uhr", "3. Mai") or is the name itself ("1848")
    let of_the_story = names
        .iter()
        .zip(&found)
        .filter(|(name, f)| {
            is_year(name)
                || TIME_OR_DATE.is_match(name)
                || f.as_ref()
                    .is_some_and(|f| !name.trim().starts_with('0') && measured(&name[f.end..]))
        })
        .count();
    if of_the_story * 2 >= n {
        return none;
    }
    let keys: Vec<(u64, u64)> = found
        .iter()
        .flatten()
        .map(|f| (f.first, f.second.unwrap_or(0)))
        .collect();
    let plain = found.iter().flatten().all(|f| f.second.is_none());
    let ascending = keys.windows(2).all(|w| w[1] > w[0]);
    // not counting up: the number belongs to the name ("1984") – or every disc starts at 1 again
    let disc = if ascending || !plain || have < n {
        None
    } else {
        discs(&keys.iter().map(|k| k.0).collect::<Vec<_>>())
    };
    if !ascending && disc.is_none() {
        return none;
    }
    for (name, f) in names.iter_mut().zip(&found) {
        if let Some(f) = f {
            *name = name[f.end..].trim().to_string();
        }
    }
    let numbers = found
        .iter()
        .map(|f| f.as_ref().filter(|_| plain && disc.is_none()).map(|f| f.first))
        .collect();
    let leads = found
        .iter()
        .enumerate()
        .map(|(i, f)| {
            f.as_ref().map(|f| match &disc {
                Some(d) => format!("{}-{}", d[i], f.lead),
                None => f.lead.clone(),
            })
        })
        .collect();
    (numbers, leads)
}

// -- word spans -----------------------------------------------------------------------------------

/// The words of a name with their byte range and whether they sit in brackets.
fn spans(name: &str) -> Vec<(String, usize, usize, bool)> {
    let mut out = Vec::new();
    let mut depth = 0i32;
    let mut start: Option<usize> = None;
    let push = |a: usize, b: usize, inside: bool, out: &mut Vec<(String, usize, usize, bool)>| {
        let w = crate::words::match_words(&name[a..b]).join("");
        if !w.is_empty() {
            out.push((w, a, b, inside));
        }
    };
    for (i, c) in name.char_indices() {
        if c.is_alphanumeric() {
            start.get_or_insert(i);
            continue;
        }
        if let Some(a) = start.take() {
            push(a, i, depth > 0, &mut out);
        }
        match c {
            '(' | '[' => depth += 1,
            ')' | ']' => depth = (depth - 1).max(0),
            _ => {}
        }
    }
    if let Some(a) = start {
        push(a, name.len(), depth > 0, &mut out);
    }
    out
}

fn without_brackets(text: &str) -> String {
    BRACKETS.replace_all(text, " ").to_string()
}

fn is_sep(c: char) -> bool {
    SEP.contains(c) || c.is_whitespace()
}

/// From `at` on: skip separators and whole bracket groups – where the rest of the name starts.
fn skip_filler(name: &str, mut at: usize) -> usize {
    loop {
        let rest = &name[at..];
        let trimmed = rest.trim_start_matches(is_sep);
        at += rest.len() - trimmed.len();
        let Some(open) = trimmed.chars().next().filter(|c| *c == '(' || *c == '[') else {
            return at;
        };
        let close = if open == '(' { ')' } else { ']' };
        match trimmed.find(close) {
            Some(i) => at += i + 1,
            None => return at,
        }
    }
}

// -- rule 3: known names --------------------------------------------------------------------------

/// The book title, series or author at the start or end of a name goes (also a name that is just that).
fn strip_known(name: &str, known: &[Vec<String>]) -> String {
    let mut name = name.to_string();
    for k in known {
        let words: Vec<(String, usize, usize, bool)> = spans(&name).into_iter().filter(|w| !w.3).collect();
        if words.len() < k.len() {
            continue;
        }
        let keys: Vec<&String> = words.iter().map(|w| &w.0).collect();
        if keys.iter().map(|x| x.as_str()).eq(k.iter().map(String::as_str)) {
            return String::new();
        }
        if keys[..k.len()]
            .iter()
            .map(|x| x.as_str())
            .eq(k.iter().map(String::as_str))
        {
            let cut = skip_filler(&name, words[k.len() - 1].2);
            name = name[cut..].trim().to_string();
            continue;
        }
        let tail = words.len() - k.len();
        if keys[tail..].iter().map(|x| x.as_str()).eq(k.iter().map(String::as_str)) {
            name = name[..words[tail].1].trim_end_matches(is_sep).to_string();
        }
    }
    name
}

// -- rule 4: shared text --------------------------------------------------------------------------

/// Where a name may be cut: (end of the part before, start of the part after) at every separator –
/// ":", "|", "/", "–", "—", " - " – and after a closing bracket.
fn cuts(name: &str) -> Vec<(usize, usize)> {
    let chars: Vec<(usize, char)> = name.char_indices().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let (pos, c) = chars[i];
        if SEP.contains(c) || c.is_whitespace() {
            let mut j = i;
            while j < chars.len() && (SEP.contains(chars[j].1) || chars[j].1.is_whitespace()) {
                j += 1;
            }
            let run: String = chars[i..j].iter().map(|x| x.1).collect();
            let strong = run.contains([':', '|', '/', '–', '—']) || run.contains(" -") || run.contains("- ");
            let end = chars.get(j).map_or(name.len(), |x| x.0);
            let after_bracket = i > 0 && matches!(chars[i - 1].1, ')' | ']');
            if (strong || after_bracket) && pos > 0 && end < name.len() {
                out.push((pos, end));
            }
            i = j;
        } else {
            i += 1;
        }
    }
    out
}

/// Text that most names (80 %, all when there are fewer than five) repeat at the start or end goes – cut
/// at a separator, never a bare chapter word, and something always stays.
fn strip_shared(names: &mut [String]) {
    let n = names.len();
    if n < 2 {
        return;
    }
    let need = if n >= 5 { (n * 4).div_ceil(5) } else { n };
    let key = |text: &str| crate::words::match_words(text).join(" ");
    let pick = |options: Vec<Vec<(String, usize)>>| -> Option<String> {
        let mut count: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
        for o in &options {
            let mut seen = std::collections::HashSet::new();
            for (k, _) in o {
                if seen.insert(k.as_str()) {
                    *count.entry(k.as_str()).or_default() += 1;
                }
            }
        }
        count
            .into_iter()
            .filter(|(k, c)| {
                let words: Vec<&str> = k.split(' ').collect();
                let only_chapter = words.iter().all(|w| CHAPTER_WORD.is_match(w));
                // a shared part ending in a number ("Teil 1") may only go when every name has it
                let numbered = words.last().is_some_and(|w| w.chars().all(|c| c.is_ascii_digit()));
                !k.is_empty() && *c >= need && !only_chapter && (!numbered || *c == n)
            })
            .max_by_key(|(k, c)| (k.split(' ').count(), *c))
            .map(|(k, _)| k.to_string())
    };
    // start
    let options: Vec<Vec<(String, usize)>> = names
        .iter()
        .map(|name| cuts(name).into_iter().map(|(a, b)| (key(&name[..a]), b)).collect())
        .collect();
    if let Some(best) = pick(options.clone()) {
        for (name, o) in names.iter_mut().zip(&options) {
            if let Some((_, b)) = o.iter().find(|(k, _)| *k == best) {
                *name = name[*b..].trim().to_string();
            }
        }
    }
    // end
    let options: Vec<Vec<(String, usize)>> = names
        .iter()
        .map(|name| {
            let mut v: Vec<(String, usize)> = cuts(name).into_iter().map(|(a, b)| (key(&name[b..]), a)).collect();
            // "… (Ungekürzt)": a trailing bracket is cut off as well
            if let Some(open) = name.rfind([' ']).filter(|i| name[i + 1..].starts_with(['(', '['])) {
                v.push((key(&name[open + 1..]), open));
            }
            v
        })
        .collect();
    if let Some(best) = pick(options.clone()) {
        for (name, o) in names.iter_mut().zip(&options) {
            if let Some((_, a)) = o.iter().find(|(k, _)| *k == best) {
                *name = name[..*a].trim_end_matches(is_sep).to_string();
            }
        }
    }
}

// -- rule 5: chapter numbers ----------------------------------------------------------------------

fn number_word(word: &str) -> Option<u32> {
    // "fünf" and "fuenf", "dreißig" and "dreissig" are the same
    let fold = |x: &str| {
        x.to_lowercase()
            .replace('ß', "ss")
            .replace("ü", "ue")
            .replace("ö", "oe")
            .replace("ä", "ae")
    };
    let w = fold(word);
    if let Ok(n) = w.parse::<u32>() {
        return Some(n);
    }
    // "one hundred and five", "hundertzwei", "einhundertfünfundzwanzig"
    for (hundred, and) in [("hundred", "and"), ("hundert", "und")] {
        if let Some((before, after)) = w.split_once(hundred) {
            let clean = |x: &str| x.trim_matches([' ', '-']).to_string();
            let (before, mut after) = (clean(before), clean(after));
            if let Some(rest) = after.strip_prefix(and) {
                after = clean(rest);
            }
            let n = match before.as_str() {
                "" | "ein" | "a" => 1,
                x => number_word(x).filter(|n| (1..10).contains(n))?,
            };
            let rest = if after.is_empty() {
                0
            } else {
                number_word(&after).filter(|r| *r < 100)?
            };
            return Some(n * 100 + rest);
        }
    }
    const EN: [&str; 20] = [
        "zero",
        "one",
        "two",
        "three",
        "four",
        "five",
        "six",
        "seven",
        "eight",
        "nine",
        "ten",
        "eleven",
        "twelve",
        "thirteen",
        "fourteen",
        "fifteen",
        "sixteen",
        "seventeen",
        "eighteen",
        "nineteen",
    ];
    const EN_TENS: [&str; 8] = [
        "twenty", "thirty", "forty", "fifty", "sixty", "seventy", "eighty", "ninety",
    ];
    const DE: [&str; 20] = [
        "null",
        "eins",
        "zwei",
        "drei",
        "vier",
        "fuenf",
        "sechs",
        "sieben",
        "acht",
        "neun",
        "zehn",
        "elf",
        "zwoelf",
        "dreizehn",
        "vierzehn",
        "fuenfzehn",
        "sechzehn",
        "siebzehn",
        "achtzehn",
        "neunzehn",
    ];
    const DE_TENS: [&str; 8] = [
        "zwanzig", "dreissig", "vierzig", "fuenfzig", "sechzig", "siebzig", "achtzig", "neunzig",
    ];
    let small = |x: &str| {
        EN.iter()
            .position(|e| *e == x)
            .or_else(|| DE.iter().position(|e| *e == x))
            .or_else(|| (x == "ein").then_some(1))
    };
    if let Some(n) = small(&w) {
        return Some(n as u32);
    }
    let tens = |x: &str| {
        EN_TENS
            .iter()
            .position(|e| *e == x)
            .or_else(|| DE_TENS.iter().position(|e| *e == x))
            .map(|i| (i as u32 + 2) * 10)
    };
    if let Some(n) = tens(&w) {
        return Some(n);
    }
    // "twenty-one", "twenty one"
    if let Some((a, b)) = w.split_once(['-', ' '])
        && let (Some(t), Some(u)) = (tens(a), small(b).filter(|u| (1..10).contains(u)))
    {
        return Some(t + u as u32);
    }
    // "einundzwanzig"
    if let Some((a, b)) = w.split_once("und")
        && let (Some(u), Some(t)) = (small(a).filter(|u| (1..10).contains(u)), tens(b))
    {
        return Some(t + u as u32);
    }
    None
}

/// "erstes", "zweite", "dritter", "zwanzigstes", "first", "second" … → 1, 2, 3, 20, 1, 2
fn ordinal_word(word: &str) -> Option<u32> {
    let w = word.to_lowercase();
    const SPECIAL: [(&str, u32); 10] = [
        ("erst", 1),
        ("dritt", 3),
        ("siebt", 7),
        ("acht", 8),
        ("first", 1),
        ("second", 2),
        ("third", 3),
        ("fifth", 5),
        ("eighth", 8),
        ("ninth", 9),
    ];
    let stem = w
        .trim_end_matches(['s', 'r', 'n', 'm'])
        .trim_end_matches('e')
        .to_string();
    if let Some((_, n)) = SPECIAL.iter().find(|(s, _)| stem == *s || w == *s) {
        return Some(*n);
    }
    for end in ["st", "t"] {
        if let Some(base) = stem.strip_suffix(end)
            && let Some(n) = number_word(base)
        {
            return Some(n);
        }
    }
    if let Some(base) = w.strip_suffix("th") {
        return number_word(base).or_else(|| number_word(&format!("{base}e")));
    }
    None
}

fn capitalized(word: &str) -> String {
    let mut c = word.chars();
    c.next()
        .map(|f| f.to_uppercase().collect::<String>() + &c.as_str().to_lowercase())
        .unwrap_or_default()
}

/// "Chapter One - The Worst Birthday" → "Chapter 1: The Worst Birthday"; "Erstes Kapitel" → "Kapitel 1".
fn chapter_form(name: &str) -> String {
    let rest_of = |r: &str| {
        r.trim_start_matches(|c: char| SEP.contains(c) || c.is_whitespace())
            .trim()
            .to_string()
    };
    let join = |word: &str, n: u32, after: &str| {
        let head = format!("{} {n}", capitalized(word));
        let after = after.trim();
        // "Kapitel 1 - 5": the chapters 1 to 5 (but "Kapitel 1 - 1984" is called 1984)
        if let Some(last) = UP_TO.captures(after).and_then(|c| c[1].parse::<u32>().ok())
            && last > n
            && last - n < 100
        {
            return format!("{head}-{last}");
        }
        if AND_MORE.is_match(after) {
            return format!("{head} {after}"); // "Kapitel 11 & 12"
        }
        // "Kapitel 3 von 45"
        let rest = rest_of(&OF_TOTAL.replace(after, ""));
        if rest.is_empty() || chapter_form(&rest) == head {
            head
        } else if ALL_IN_BRACKETS.is_match(&rest) {
            format!("{head} {rest}") // "Kapitel 2 (Teil 1)" – but "Kapitel 13: (Alp)Traumjob"
        } else {
            format!("{head}: {rest}")
        }
    };
    // "1. Kapitel – Der Anfang" behind a track number
    let turned = NUMBERED_CHAPTER
        .captures(name)
        .map(|c| format!("{} {}{}", &c[2], &c[1], &c[3]));
    let name = turned.as_deref().unwrap_or(name);
    let apart;
    let name = match CHAPTER_ABBR.captures(name) {
        Some(c) => {
            let word = match c[1].to_lowercase().as_str() {
                "kap" => "Kapitel".to_string(),
                "chap" | "ch" => "Chapter".to_string(),
                _ => c[1].to_string(),
            };
            apart = format!("{word} {}", &c[2]);
            apart.as_str()
        }
        None => name,
    };
    if let Some(c) = CHAPTER_START.captures(name) {
        let word = c.get(1).map_or("", |m| m.as_str());
        let after = c.get(2).map_or("", |m| m.as_str());
        // words with their end in `after`
        let mut tokens: Vec<(&str, usize)> = Vec::new();
        let mut from = 0;
        for tok in after.split_whitespace() {
            let at = after[from..].find(tok).map_or(from, |i| from + i);
            from = at + tok.len();
            tokens.push((tok, from));
        }
        // the number may be one or two words ("Twenty One"), a hyphenated word or digits – more only with "hundred"
        for take in [5usize, 4, 3, 2, 1] {
            if tokens.len() < take {
                continue;
            }
            let candidate = tokens[..take].iter().map(|t| t.0).collect::<Vec<_>>().join(" ");
            let clean = candidate.trim_end_matches(|c: char| SEP.contains(c));
            if (take > 2 && !clean.to_lowercase().contains("hundred")) || clean.eq_ignore_ascii_case("ein") {
                continue; // "Kapitel Ein Fall für zwei"
            }
            if let Some(n) = number_word(clean) {
                // the separator stays with what follows ("1 -" and "5")
                let end = tokens[take - 1].1 - (candidate.len() - clean.len());
                return join(word, n, &after[end..]);
            }
        }
        return name.to_string();
    }
    if let Some(c) = ORDINAL_CHAPTER.captures(name)
        && let Some(n) = c.get(1).and_then(|m| ordinal_word(m.as_str()))
    {
        let word = c.get(2).map_or("", |m| m.as_str());
        return join(word, n, c.get(3).map_or("", |m| m.as_str()));
    }
    name.to_string()
}

// -- rule 6: check and fall back ------------------------------------------------------------------

/// Junk: empty, only a number, "Track 3", a bare chapter word – counts towards "everything is junk".
fn junk(name: &str) -> bool {
    let n = name.trim();
    n.is_empty()
        || !n.chars().any(char::is_alphanumeric)
        || (MURK.is_match(n) && !is_year(n))
        || BARE_WORD.is_match(n)
        || NO_TITLE.is_match(n)
}

/// What rippers and players write when they know nothing.
static NO_TITLE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^\s*(?:unbekannter titel|ohne titel|kein titel|unknown(?: title)?|untitled|no title|audio\s?track|audio)[\s_.#-]*\d*\s*$")
        .expect("valid regex")
});

/// Says nothing beyond its number: junk, or a plain "Kapitel 3" / "Chapter 3" / "Teil 3" – these are named
/// "Kapitel N" in the book's language, but they are not junk.
static COUNTERS_ONLY: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\s*\d{1,4}(?:[\s\-_.:]+\d{1,4})+\s*$").expect("valid regex"));

fn says_nothing(name: &str) -> bool {
    junk(name)
        || (is_generic(name.trim()) && !is_year(name))
        || (COUNTERS_ONLY.is_match(name) && !TIME_OR_DATE.is_match(name))
}

const MAX_LEN: usize = 80;

/// The final names, and per chapter what `settle` itself did (numbered, doubled, shortened).
/// `numbers_stay`: every name gets its track number back in front, so equal names stay apart without "(Teil 1)".
fn settle(
    names: Vec<String>,
    counters: &[Option<u64>],
    lang: &str,
    numbers_stay: bool,
) -> (Vec<String>, Vec<Option<&'static str>>) {
    let n = names.len();
    let nums: Vec<Option<u128>> = names
        .iter()
        .enumerate()
        .map(|(i, name)| {
            NUMBER
                .find(name)
                .map(|m| m.as_str().parse().unwrap_or(u128::MAX))
                .or_else(|| counters.get(i).copied().flatten().map(u128::from))
        })
        .collect();
    let counted = nums.iter().all(Option::is_some) && nums.windows(2).all(|w| w[1] > w[0]);
    let number = |i: usize| if counted { nums[i].unwrap_or(0) as usize } else { i + 1 };
    let empty: Vec<bool> = names.iter().map(|x| says_nothing(x)).collect();
    let rubbish: Vec<bool> = names.iter().map(|x| junk(x)).collect();
    // the same name one after the other says nothing about the single chapter (or the chapter came in several files);
    // far apart it is a name of its own: "7 Uhr" on two days, "Der Junge" and "Bible John" taking turns
    let neighbours = |list: &[String], i: usize| {
        let same = |j: usize| list.get(j).is_some_and(|x| x.to_lowercase() == list[i].to_lowercase());
        (i > 0 && same(i - 1)) || same(i + 1)
    };
    let double: Vec<bool> = (0..n).map(|i| !empty[i] && neighbours(&names, i)).collect();
    let bad = (0..n).filter(|i| rubbish[*i] || double[*i]).count();
    if bad * 2 > n {
        let all = (0..n).map(|i| crate::encoder::chapter_name(number(i), lang)).collect();
        return (all, vec![Some("all_numbered"); n]);
    }
    // the parts of a book ("Teil 2" between chapters and names) are no chapters; when everything is a part, it is just
    // another word for chapter
    let part = |name: &str| ONLY_PART.is_match(name);
    let parts_stay = names.iter().any(|x| !part(x) && !junk(x));
    // one chapter in two files: "Kapitel 2", "Kapitel 2"
    let same_chapter = |i: usize, j: usize| {
        CHAPTER_START.is_match(&names[i]) && names.get(j).is_some_and(|x| x.eq_ignore_ascii_case(&names[i]))
    };
    let split: Vec<Option<usize>> = (0..n)
        .map(|i| {
            let before = (0..i).rev().take_while(|j| same_chapter(i, *j)).count();
            (empty[i] && (before > 0 || same_chapter(i, i + 1))).then_some(before + 1)
        })
        .collect();
    // two long names can be the same only once they are cut: they are told apart now, not by the next tidy-up
    let short: Vec<String> = names.iter().map(|x| shorten(&DOTS.replace_all(x, "…"))).collect();
    let mut taken: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    for (name, e) in short.iter().zip(&empty) {
        if !e {
            *taken.entry(name.to_lowercase()).or_default() += 1;
        }
    }
    // names that are the same only because they were cut are told apart wherever they stand
    let mut full: std::collections::HashMap<String, std::collections::HashSet<String>> =
        std::collections::HashMap::new();
    for (cut, name) in short.iter().zip(&names) {
        full.entry(cut.to_lowercase()).or_default().insert(name.to_lowercase());
    }
    let cut_alike: Vec<bool> = short
        .iter()
        .map(|cut| cut.chars().count() > 1 && full[&cut.to_lowercase()].len() > 1)
        .collect();
    let numbered: Vec<bool> = (0..n)
        .map(|i| {
            !empty[i] && !numbers_stay && !ENDS_IN_PART.is_match(&short[i]) && (cut_alike[i] || neighbours(&short, i))
        })
        .collect();
    // every run of one name counts on its own
    let starts: Vec<bool> = (0..n)
        .map(|i| !cut_alike[i] && (i == 0 || short[i - 1].to_lowercase() != short[i].to_lowercase()))
        .collect();
    let mut why = vec![None; n];
    let mut ordinal: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    let out = names
        .into_iter()
        .enumerate()
        .map(|(i, name)| {
            if parts_stay && part(&name) {
                let c = ONLY_PART.captures(&name).expect("just matched");
                format!("{} {}", capitalized(&c[1]), &c[2])
            } else if let Some(k) = split[i] {
                why[i] = Some("double");
                let own = NUMBER.find(&name).and_then(|m| m.as_str().parse().ok()).unwrap_or(0);
                format!("{} ({} {k})", crate::encoder::chapter_name(own, lang), part_word(lang))
            } else if empty[i] {
                // "Kapitel 36" already is a number the book gave itself: it stays 36 (only the wording follows the
                // language) – counting positions would turn it into "Kapitel 16" when other names are mixed in
                let own = is_generic(name.trim())
                    .then(|| NUMBER.find(&name).and_then(|m| m.as_str().parse::<usize>().ok()))
                    .flatten();
                if own.is_some() && crate::encoder::chapter_name(own.unwrap_or(0), lang) == name {
                    name
                } else {
                    why[i] = Some("numbered");
                    crate::encoder::chapter_name(own.unwrap_or_else(|| number(i)), lang)
                }
            } else if numbered[i] {
                why[i] = Some("double");
                let k = ordinal.entry(short[i].to_lowercase()).or_default();
                if starts[i] {
                    *k = 0;
                }
                loop {
                    *k += 1;
                    let numbered = with_suffix(&short[i], &format!(" ({} {k})", part_word(lang)));
                    if !taken.contains_key(&numbered.to_lowercase()) {
                        break numbered;
                    }
                }
            } else {
                if short[i] != name {
                    why[i] = Some("shortened");
                }
                short[i].clone()
            }
        })
        .collect();
    (out, why)
}

/// "Part" in the book's language, for names that occur more than once.
fn part_word(lang: &str) -> String {
    match lang.to_lowercase().chars().take(2).collect::<String>().as_str() {
        "en" => "Part".to_string(),
        "fr" => "Partie".to_string(),
        "es" | "it" => "Parte".to_string(),
        "nl" => "Deel".to_string(),
        _ => t("Teil", &[]),
    }
}

/// The part number at the end of a name, as `settle` writes it.
static PART_SUFFIX: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(.*\S)( \((?:Teil|Part|Partie|Parte|Deel) \d{1,4}\))$").expect("valid regex"));
static DOTS: LazyLock<Regex> = LazyLock::new(|| Regex::new("…{2,}").expect("valid regex"));

/// Longer than 80 characters: cut at the end of a word, with "…". A part number at the end stays: without it the
/// parts would have the same name again, and the next tidy-up would number them anew.
fn shorten(name: &str) -> String {
    if name.chars().count() <= MAX_LEN {
        return name.to_string();
    }
    match PART_SUFFIX.captures(name) {
        Some(c) => with_suffix(&c[1], &c[2]),
        None => cut_to(name, MAX_LEN),
    }
}

/// `name` followed by `suffix`, together never longer than 80 characters: the name makes room.
fn with_suffix(name: &str, suffix: &str) -> String {
    format!("{}{suffix}", cut_to(name, MAX_LEN - suffix.chars().count()))
}

fn cut_to(name: &str, max: usize) -> String {
    if name.chars().count() <= max {
        return name.to_string();
    }
    let cut: String = name.chars().take(max - 1).collect();
    let at = cut.rfind(' ').filter(|i| *i > max / 2).unwrap_or(cut.len());
    format!("{}…", cut[..at].trim_end_matches(|c| is_sep(c) || c == '…'))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    fn clean(names: &[&str], known: &[&str], lang: &str) -> Vec<String> {
        let known: Vec<String> = known.iter().map(|k| k.to_string()).collect();
        clean_titles(names, &known, lang).names
    }

    #[test]
    fn online_names_are_adopted_only_when_they_surely_fit() {
        let titles: Vec<String> = ["Prolog", "Der Anruf", "Mittwoch Vormittag", "Das Finale"]
            .map(String::from)
            .to_vec();
        // Audible: same length (±2 %), same number of chapters, real names
        assert_eq!(adopt_audible(4, 36_000.0, 36_300.0, &titles), Some(titles.clone()));
        assert_eq!(adopt_audible(4, 30_000.0, 36_300.0, &titles), None); // another recording
        assert_eq!(adopt_audible(5, 36_000.0, 36_300.0, &titles), None); // another chapter structure
        let numbered: Vec<String> = (1..=4).map(|i| format!("Kapitel {i}")).collect();
        assert_eq!(adopt_audible(4, 36_000.0, 36_300.0, &numbered), None); // nothing gained
        // CD: every chapter starts where the track before it ends
        let tracks: Vec<(String, f64)> = [
            ("Siehe", 600.0),
            ("Der Panther", 900.0),
            ("Herbsttag", 500.0),
            ("Abschied", 700.0),
        ]
        .map(|(n, s)| (n.to_string(), s))
        .to_vec();
        let starts = [0.0, 600.5, 1500.0, 2000.8];
        assert_eq!(
            adopt_tracks(&starts, 2700.0, &tracks).map(|n| n[1].clone()),
            Some("Der Panther".to_string())
        );
        assert_eq!(adopt_tracks(&[0.0, 700.0, 1500.0, 2000.0], 2700.0, &tracks), None); // starts do not fit
        assert_eq!(adopt_tracks(&starts, 3600.0, &tracks), None); // another length
        assert_eq!(adopt_tracks(&starts[..3], 2700.0, &tracks), None); // another number of chapters
    }

    #[test]
    fn a_seasons_episodes_are_found_among_the_chapters() {
        let season1 = [
            "Flg. 1 - Das Verlangen",
            "Flg. 2 - Tod im Moor",
            "Flg. 3 - Die Erbin",
            "Flg. 4 - In seinen Fängen",
        ];
        let season3 = [
            "Flg. 1 - Der Killer von St. Pauli",
            "Flg. 2 - Der Pate",
            "Flg. 3 - Schuss in der Nacht",
        ];
        let file = [
            "Das Verlangen (2019)",
            "Tod im Moor (2019)",
            "Die Erbin (2019)",
            "In seinen Fängen (2019)",
        ];
        assert_eq!(episodes_fit(&file, &season1), 1.0);
        assert_eq!(episodes_fit(&file, &season3), 0.0);
        // numbered chapters say nothing
        assert_eq!(episodes_fit(&["Kapitel 1", "Kapitel 2", "Kapitel 3"], &season1), 0.0);
        assert_eq!(super::episode_key("S01E12 Liebeszelle (2019)"), "liebeszelle");
        assert_eq!(super::episode_key("Folge 12: Bube. Dame. König."), "bube dame könig");
    }

    #[test]
    fn track_lengths_are_a_fingerprint_of_the_album() {
        // "Stenkelfeld" (1995): the CD's 23 tracks and Audible's chapters of B00VECKE4U (with intro and outro)
        let cd = [
            280.3, 137.8, 202.6, 170.9, 195.8, 138.2, 175.2, 163.0, 219.3, 212.7, 163.3, 177.4, 191.3, 123.1, 155.3,
            226.8, 184.1, 126.8, 198.9, 220.3, 158.3, 182.3, 178.2,
        ];
        let audible = [
            284.6, 137.9, 202.7, 171.0, 195.8, 138.3, 175.2, 163.1, 219.3, 212.7, 163.3, 177.5, 191.4, 123.2, 155.4,
            226.9, 184.2, 126.9, 199.0, 220.4, 158.4, 182.4, 181.0,
        ];
        let chapters = |lens: &[f64]| {
            let mut at = 0.0;
            let starts: Vec<serde_json::Value> = lens
                .iter()
                .map(|l| {
                    let c = serde_json::json!({"start": at, "title": "Kapitel"});
                    at += l;
                    c
                })
                .collect();
            serde_json::json!({"chapters": starts, "runtime_ms": at * 1000.0, "intro_ms": 4180, "outro_ms": 2694})
        };
        assert!(tracks_fit(&cd, &chapters(&audible)));
        // another album of the series, about as long overall: the tracks tell them apart
        let mut other = audible;
        other.swap(1, 5);
        other.swap(8, 14);
        other.swap(3, 19);
        assert!(!tracks_fit(&cd, &chapters(&other)));
        // a track more or less is another album; too few tracks say nothing
        assert!(!tracks_fit(&cd[..22], &chapters(&audible)));
        assert!(!tracks_fit(&cd[..3], &chapters(&audible[..3])));
    }

    #[test]
    fn numbers_the_book_gave_itself_are_kept() {
        crate::text::set_language("de");
        // a long book whose parts are named, with a stretch of plain "Kapitel N" in the middle: those stay what they are
        let mut names: Vec<String> = (1..=15).map(|i| format!("Der Weg des Soldaten, Teil {i}")).collect();
        names.extend((36..=56).map(|i| format!("Kapitel {i}")));
        names.extend((1..=28).map(|i| format!("Zentrale Intelligenz Agentur, Teil {i}")));
        let refs: Vec<&str> = names.iter().map(String::as_str).collect();
        assert_eq!(clean(&refs, &[], "de"), names);
    }

    #[test]
    fn a_counter_the_book_title_hid_is_found_afterwards() {
        crate::text::set_language("de");
        let names: Vec<String> = (1..=86)
            .map(|i| format!("Frank Herbert - Dune II-Der Herr Des Wüstenplaneten - {i:02} - Dune II {i:02}"))
            .collect();
        let want: Vec<String> = (1..=86).map(|i| format!("Kapitel {i}")).collect();
        let refs: Vec<&str> = names.iter().map(String::as_str).collect();
        assert_eq!(
            clean(&refs, &["Der Herr des Wüstenplaneten", "Frank Herbert"], "de"),
            want
        );
    }

    #[test]
    fn numbers_stuck_to_the_book_title_are_counters() {
        crate::text::set_language("de");
        let names: Vec<String> = (1..=13).map(|i| format!("Der Federmann{i:03}")).collect();
        let want: Vec<String> = (1..=13).map(|i| format!("Kapitel {i}")).collect();
        assert_eq!(
            clean(
                &names.iter().map(String::as_str).collect::<Vec<_>>(),
                &["Der Federmann"],
                "de"
            ),
            want
        );
        // without the title in the metadata the shared text still goes
        assert_eq!(
            clean(&names.iter().map(String::as_str).collect::<Vec<_>>(), &[], "de"),
            want
        );
        // a first chapter that is already "Kapitel 1" does not spoil the rest
        let mut mixed: Vec<&str> = names.iter().map(String::as_str).collect();
        mixed[0] = "Kapitel 1";
        assert_eq!(clean(&mixed, &["Der Federmann"], "de"), want);
        // one name alone, or numbers that do not count up, stay what they are
        assert_eq!(
            clean(&["Apollo13", "Prolog", "Epilog"], &[], "de"),
            ["Apollo13", "Prolog", "Epilog"]
        );
    }

    #[test]
    fn repeated_book_title_and_track_numbers_go() {
        crate::text::set_language("de");
        let hp = [
            "01 - Harry Potter and the Chamber of Secrets (Full-Cast Edition): Opening Credits",
            "02 - Harry Potter and the Chamber of Secrets (Full-Cast Edition): Chapter One - The Worst Birthday",
            "03 - Harry Potter and the Chamber of Secrets (Full-Cast Edition): Chapter Two - Dobby's Warning",
            "04 - Harry Potter and the Chamber of Secrets (Full-Cast Edition): Chapter Three - The Burrow",
            "05 - Harry Potter and the Chamber of Secrets (Full-Cast Edition): Chapter Twenty-One - Dumbledore's Return",
            "06 - Harry Potter and the Chamber of Secrets (Full-Cast Edition): End Credits",
        ];
        let want = [
            "Opening Credits",
            "Chapter 1: The Worst Birthday",
            "Chapter 2: Dobby's Warning",
            "Chapter 3: The Burrow",
            "Chapter 21: Dumbledore's Return",
            "End Credits",
        ];
        // without knowing the book (rule 4: the text every track repeats) …
        assert_eq!(clean(&hp, &[], ""), want);
        // … and with it (rule 3: the book title, whatever brackets it has)
        let cleaned = clean_titles(&hp, &["Harry Potter and the Chamber of Secrets".to_string()], "en");
        assert_eq!(cleaned.names, want);
        assert!(cleaned.repetitive);
        // most tracks share it, the credits don't (80 % is enough)
        let mut mixed: Vec<String> = (1..=9).map(|i| format!("{i:02} - Das Buch: Kapitel {i}")).collect();
        mixed.insert(0, "00 - Vorspann".into());
        let got = clean(&mixed.iter().map(String::as_str).collect::<Vec<_>>(), &[], "de");
        assert_eq!(got[0], "Vorspann");
        assert_eq!(got[3], "Kapitel 3");
    }

    #[test]
    fn counters_go_only_when_they_count() {
        crate::text::set_language("de");
        assert_eq!(
            clean(&["CD1-01 Anfang", "CD1-02 Mitte", "CD2-01 Ende"], &[], ""),
            ["1-01. Anfang", "1-02. Mitte", "2-01. Ende"]
        );
        assert_eq!(
            clean(&["Track 1 - Prolog", "Track 2 - Der Sturm"], &[], ""),
            ["1. Prolog", "2. Der Sturm"]
        );
        // a number that does not count up belongs to the name
        // (the shared "1984" goes; "Teil 1" alone says nothing and is named like every plain chapter)
        assert_eq!(
            clean(&["1984 - Teil Eins: Ankunft", "1984 - Teil Zwei: Flucht"], &[], ""),
            ["Teil 1: Ankunft", "Teil 2: Flucht"]
        );
        assert_eq!(
            clean(&["1984 - Teil Eins", "1984 - Teil Zwei"], &[], ""),
            ["Kapitel 1", "Kapitel 2"]
        );
        assert_eq!(
            clean(&["20.000 Meilen", "Die Nautilus"], &[], ""),
            ["20.000 Meilen", "Die Nautilus"]
        );
    }

    #[test]
    fn chapter_words_and_number_words() {
        crate::text::set_language("de");
        assert_eq!(chapter_form("Chapter Twenty One - Back"), "Chapter 21: Back");
        assert_eq!(chapter_form("Kapitel Einundzwanzig: Heimweg"), "Kapitel 21: Heimweg");
        assert_eq!(chapter_form("Erstes Kapitel – Die Ankunft"), "Kapitel 1: Die Ankunft");
        assert_eq!(chapter_form("Drittes Kapitel"), "Kapitel 3");
        assert_eq!(chapter_form("KAPITEL 12 - Ende"), "Kapitel 12: Ende");
        assert_eq!(chapter_form("Part One: The Boy Who Lived"), "Part 1: The Boy Who Lived");
        // no number after the word: unchanged
        assert_eq!(chapter_form("Kapitel der Wahrheit"), "Kapitel der Wahrheit");
        assert_eq!(chapter_form("Opening Credits"), "Opening Credits");
    }

    #[test]
    fn nothing_too_much_and_a_safe_fallback() {
        crate::text::set_language("de");
        // the same first words without a separator are part of the names
        let tag = ["Der Tag, an dem es regnete", "Der Tag, an dem es schneite"];
        assert_eq!(clean(&tag, &[], ""), tag);
        // collections with one-word titles stay
        assert_eq!(
            clean(&["Montag", "Dienstag", "Mittwoch"], &[], ""),
            ["Montag", "Dienstag", "Mittwoch"]
        );
        // a shared bare chapter word stays
        assert_eq!(
            clean(&["Kapitel 1: Anfang", "Kapitel 2: Ende"], &[], ""),
            ["Kapitel 1: Anfang", "Kapitel 2: Ende"]
        );
        // doubles get their number, nonsense falls back to numbers in the book's language
        assert_eq!(
            clean(&["Prolog", "Zwischenspiel", "Zwischenspiel", "Epilog"], &[], ""),
            ["Prolog", "Zwischenspiel (Teil 1)", "Zwischenspiel (Teil 2)", "Epilog"]
        );
        assert_eq!(
            clean(&["x", "x", "x"], &[], "en"),
            ["Chapter 1", "Chapter 2", "Chapter 3"]
        );
        assert_eq!(clean(&["Track 01", "Track 02"], &[], "en"), ["Chapter 1", "Chapter 2"]);
        assert_eq!(clean(&["Chapter 1", "Chapter 2"], &[], ""), ["Chapter 1", "Chapter 2"]); // language from the names
        // very long names are cut at a word
        let long = "Ein sehr langer Kapitelname der einfach nicht aufhören will und immer weiter geht bis zum Ende";
        let got = clean(&[long, "Kurz"], &[], "");
        assert!(got[0].ends_with('…') && got[0].chars().count() <= 80, "{}", got[0]);
        // the author at the start, "(Ungekürzt)" at the end
        assert_eq!(
            clean(
                &[
                    "Theodor Storm - Der Anfang (Ungekürzt)",
                    "Theodor Storm - Das Ende (Ungekürzt)"
                ],
                &["Theodor Storm"],
                ""
            ),
            ["Der Anfang", "Das Ende"]
        );
    }

    #[test]
    fn absurd_titles_do_no_harm() {
        let title = "Ä".repeat(200_000);
        assert_eq!(chapter_titles(&["01 - Anfang", "02 - Ende"], &title).len(), 2);
    }

    #[test]
    fn like_python() {
        crate::text::set_language("de");
        let g: Value = serde_json::from_str(include_str!("../../../contract/golden/words.json")).expect("words.json");
        for case in g["chapter_title"].as_array().unwrap() {
            let got = chapter_title(
                case[0].as_str().unwrap(),
                case[1]["title"].as_str(),
                case[2].as_str().unwrap(),
            );
            assert_eq!(got, case[3].as_str().unwrap(), "{case}");
        }
        for case in g["chapter_titles"].as_array().unwrap() {
            let names: Vec<&str> = case[0]
                .as_array()
                .unwrap()
                .iter()
                .map(|x| x.as_str().unwrap())
                .collect();
            let want: Vec<&str> = case[2]
                .as_array()
                .unwrap()
                .iter()
                .map(|x| x.as_str().unwrap())
                .collect();
            assert_eq!(chapter_titles(&names, case[1].as_str().unwrap()), want, "{case}");
        }
    }
}

#[cfg(test)]
pub(crate) mod rule_fixes {
    use super::*;
    fn clean(names: &[&str], known: &[&str], lang: &str) -> Vec<String> {
        let known: Vec<String> = known.iter().map(|k| k.to_string()).collect();
        clean_titles(names, &known, lang).names
    }

    /// Lists of names as files and tags really have them, and what they become. A list that came out wrong goes in
    /// here first. A second tidy-up must find nothing left to do.
    #[test]
    fn real_lists_of_names() {
        crate::text::set_language("de");
        let table: serde_json::Value =
            serde_json::from_str(include_str!("../../../contract/golden/chapter_names.json"))
                .expect("chapter_names.json");
        let list = |v: &serde_json::Value| {
            v.as_array()
                .into_iter()
                .flatten()
                .filter_map(|x| x.as_str().map(str::to_string))
                .collect::<Vec<String>>()
        };
        let mut wrong = Vec::new();
        for case in table.as_array().unwrap() {
            let (names, want, known) = (list(&case["names"]), list(&case["want"]), list(&case["known"]));
            let lang = case["lang"].as_str().unwrap_or("de");
            let got = clean_titles(&names, &known, lang).names;
            if got != want {
                wrong.push(format!("{}\n   {names:?}\n → {got:?}\n = {want:?}", case["why"]));
            } else if clean_titles(&got, &known, lang).names != got {
                wrong.push(format!(
                    "{} – not settled: {:?}",
                    case["why"],
                    clean_titles(&got, &known, lang).names
                ));
            }
        }
        assert!(
            wrong.is_empty(),
            "{} of {} wrong:\n{}",
            wrong.len(),
            table.as_array().unwrap().len(),
            wrong.join("\n")
        );
    }

    /// One file on its own: the number in front goes, unless it is part of what the name says.
    #[test]
    fn a_file_name_keeps_the_number_that_belongs_to_it() {
        for (file, want) in [
            ("01 - Der Sammler.mp3", "Der Sammler"),
            ("CD1/07 Der Turm.mp3", "Der Turm"),
            ("01 Kapitel.mp3", "01 Kapitel"),
            ("1. Kapitel - Der Anfang.mp3", "1. Kapitel - Der Anfang"),
            ("1.2 Grundlagen.mp3", "1.2 Grundlagen"),
            ("3. Mai.mp3", "3. Mai"),
            ("5 Uhr.mp3", "5 Uhr"),
            ("01 - 3. Mai.mp3", "3. Mai"),
            ("05 Tage im Juni.mp3", "Tage im Juni"),
        ] {
            assert_eq!(chapter_title(file, None, "auto"), want, "{file}");
        }
    }

    #[test]
    fn a_short_extension_keeps_its_dot() {
        // "MeinSchatz.ql" was "MeinSchatz ql": the dot became a space although the name is no scene name
        let out = clean(&["MeinSchatz.ql", "Zweites Kapitel", "Drittes Kapitel"], &[], "de");
        assert_eq!(out[0], "MeinSchatz.ql");
    }

    #[test]
    fn a_scene_name_still_loses_its_dots() {
        let out = clean(
            &[
                "Harry.Potter.Kapitel.1",
                "Harry.Potter.Kapitel.2",
                "Harry.Potter.Kapitel.3",
            ],
            &[],
            "de",
        );
        assert!(
            !out.iter().any(|n| n.contains('.') && n.contains("Harry.Potter")),
            "{out:?}"
        );
    }

    #[test]
    fn counters_only_are_numbered_not_shown_as_numbers() {
        // "Das Dorf der Mörder 01-01" after the book's title is cut: "01-01" says nothing, it is numbered
        let out = clean(
            &[
                "Das Dorf der Mörder 01-01",
                "Das Dorf der Mörder 01-02",
                "Das Dorf der Mörder 01-03",
            ],
            &["Das Dorf der Mörder"],
            "de",
        );
        assert_eq!(out, vec!["Kapitel 1", "Kapitel 2", "Kapitel 3"]);
    }

    #[test]
    fn a_series_name_and_dashes_before_the_counter_leave_numbers() {
        // "Sneijder & Nemez 6--0001": the series is cut, "6--0001" says nothing
        let names: Vec<String> = (1..=6).map(|i| format!("Sneijder & Nemez 6--{i:04}")).collect();
        let out = clean(
            &names.iter().map(String::as_str).collect::<Vec<_>>(),
            &["Todesschmerz", "Sneijder & Nemez"],
            "de",
        );
        assert_eq!(
            out,
            [
                "Kapitel 1",
                "Kapitel 2",
                "Kapitel 3",
                "Kapitel 4",
                "Kapitel 5",
                "Kapitel 6"
            ]
        );
    }

    #[test]
    fn a_domain_and_a_trailing_part_number_keep_their_dot() {
        let out = clean(&["Intro", "This-is-my-space-so-fuck-off.com", "Outro.2"], &[], "de");
        assert_eq!(out[1], "This-is-my-space-so-fuck-off.com");
        assert_eq!(out[2], "Outro.2");
    }

    #[test]
    fn doubles_get_a_part_number_not_their_position() {
        let mut names = vec!["Eins", "Zwei", "Drei", "Vier", "Fünf", "Sechs"];
        names.extend(["Woche 4 Raus aus dem Angstkreislauf…"; 3]);
        let out = clean(&names, &[], "de");
        assert_eq!(out[6], "Woche 4 Raus aus dem Angstkreislauf… (Teil 1)");
        assert_eq!(out[8], "Woche 4 Raus aus dem Angstkreislauf… (Teil 3)");
        assert_eq!(out[0], "Eins");
    }

    #[test]
    fn a_position_put_in_front_by_an_earlier_tidy_up_is_removed() {
        let out = clean(
            &[
                "Alpha",
                "Beta",
                "Gamma",
                "Delta",
                "Epsilon",
                "Zeta",
                "Eta",
                "Theta",
                "9: Doppel-D",
            ],
            &[],
            "de",
        );
        assert_eq!(out[8], "Doppel-D");
    }

    #[test]
    fn a_long_id_after_the_title_is_cut() {
        let out = clean(
            &[
                "01. Der Sammler 103545913",
                "02. Die Experten 103545924",
                "03. Der Journalist 103546031",
            ],
            &[],
            "de",
        );
        assert_eq!(out, ["01. Der Sammler", "02. Die Experten", "03. Der Journalist"]);
    }

    /// A second tidy-up finds nothing left to do – else the book never leaves the "Chapters" task.
    fn settled(names: &[&str]) -> Vec<String> {
        let once = clean(names, &[], "de");
        let refs: Vec<&str> = once.iter().map(String::as_str).collect();
        assert_eq!(clean(&refs, &[], "de"), once, "a second run changes the names again");
        assert!(once.iter().all(|n| n.chars().count() <= 80), "{once:?}");
        once
    }

    const LONG: &str =
        "Woche 4 Raus aus dem Angstkreislauf mit den Gedanken spielen, die Nerven beruhigen und den Alltag ordnen";
    const OTHERS: [&str; 6] = ["Alpha", "Beta", "Gamma", "Delta", "Epsilon", "Zeta"];

    #[test]
    fn long_names_that_repeat_are_numbered_once_and_for_all() {
        let mut names = OTHERS.to_vec();
        names.extend([LONG; 3]);
        let out = settled(&names);
        assert!(out[6].starts_with("Woche 4 Raus aus dem Angstkreislauf"), "{}", out[6]);
        assert!(
            out[6].ends_with("… (Teil 1)") && out[8].ends_with("… (Teil 3)"),
            "{out:?}"
        );
    }

    #[test]
    fn names_that_are_the_same_only_when_shortened_are_told_apart() {
        let names: Vec<String> = ["eins", "zwei"].iter().map(|x| format!("{LONG} {x}")).collect();
        let mut all = OTHERS.to_vec();
        all.extend(names.iter().map(String::as_str));
        let out = settled(&all);
        assert!(
            out[6].ends_with("… (Teil 1)") && out[7].ends_with("… (Teil 2)"),
            "{out:?}"
        );
    }

    #[test]
    fn what_renaming_back_and_forth_left_behind_is_repaired() {
        // both states a book was left in: cut to the same name, or numbered – with an "…" more every time
        let base = "Woche 4 Raus aus dem Angstkreislauf mit den Gedanken spielen, die Nerven";
        let (cut, one, two) = (
            format!("{base}………"),
            format!("{base}……… (Teil 1)"),
            format!("{base}……… (Teil 2)"),
        );
        for pair in [[&cut, &cut], [&one, &two]] {
            let mut names = OTHERS.to_vec();
            names.extend(pair.iter().map(|x| x.as_str()));
            let out = settled(&names);
            assert!(!out[6].contains("……"), "{}", out[6]);
            assert!(
                out[6].ends_with("… (Teil 1)") && out[7].ends_with("… (Teil 2)"),
                "{out:?}"
            );
        }
    }

    #[test]
    fn a_part_number_already_taken_is_not_given_again() {
        let mut names = OTHERS.to_vec();
        names.extend(["Der Weg", "Der Weg", "Der Weg (Teil 1)"]);
        let out = settled(&names);
        assert_eq!(out[6..], ["Der Weg (Teil 2)", "Der Weg (Teil 3)", "Der Weg (Teil 1)"]);
    }

    #[test]
    fn a_name_that_starts_with_a_number_or_is_long_keeps_its_track_number_once_and_for_all() {
        let out = settled(&["001 - Prolog", "002 - Epilog", "003. 3. Mai"]);
        assert_eq!(out, ["001. Prolog", "002. Epilog", "003. 3. Mai"]);
        let long = format!("003 - {LONG}");
        assert!(settled(&["001 - Alpha", "002 - Beta", &long])[2].starts_with("003. Woche 4 Raus"));
    }

    #[test]
    fn a_counter_that_shows_only_after_the_first_pass_goes_at_once() {
        let mut names: Vec<String> = (1..10).map(|i| format!("{i:02} Kapitel {}", i + 2)).collect();
        names[6] = "1848".into();
        names.push("10 Kaladin".into());
        let refs: Vec<&str> = names.iter().map(String::as_str).collect();
        settled(&refs);
    }

    /// 400 lists of names in every form that files and tags have, always the same ones, with what the book is called.
    pub(crate) fn corpus() -> (Vec<Vec<String>>, [String; 2]) {
        let words = [
            "Der Anruf",
            "Wien, 1848",
            "Prolog",
            "Intro",
            "Kapitel 3",
            "Teil 2",
            "1848",
            "Teil 1: Der Weg",
            "Kapitel 12 - Der Turm",
            LONG,
            "Zweiter Teil",
            "3. Mai",
            "Die Tat - Teil 2",
            "Kapitel Zwei",
            "Tag 1",
            "5 Uhr",
            "2. Kapitel - Der Sturm",
            "Kapitel 2 (Teil 1)",
            "CD 1 - Track 02",
            "Kapitel 3 von 9",
            "1.2 Grundlagen",
            "Der Anfang - 01",
        ];
        let book = "Der Kampf der Meister";
        let known = [book.to_string(), "Brandon Sanderson".to_string()];
        let mut seed = 42u64;
        let mut pick = |n: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % n as u64) as usize
        };
        let mut out = Vec::new();
        for _ in 0..FUZZ {
            let (count, form, mixed) = (3 + pick(12), pick(12), pick(3) == 0);
            let names: Vec<String> = (1..=count)
                .map(|k| {
                    let w = words[pick(words.len())];
                    match if mixed && pick(4) == 0 { pick(12) } else { form } {
                        0 => w.to_string(),
                        1 => format!("{k:02} - {w}"),
                        2 => format!("{book} - {w}"),
                        3 => format!("{book} {k:03}"),
                        4 => format!("{k:02}. {w}"),
                        5 => format!("Kapitel {k}: {w}"),
                        6 => format!("{book} - Kapitel {k} - {w}"),
                        7 => format!("{k:03} {book} - {w}"),
                        8 => format!("Brandon Sanderson - {w} ({k})"),
                        9 => format!("{w} - {k:02}"),
                        10 => format!("{:02} {w}", (k - 1) % 4 + 1),
                        _ => format!("{k:02} Kapitel {}", k + 2),
                    }
                })
                .collect();
            out.push(names);
        }
        (out, known)
    }

    #[test]
    fn cleaning_twice_changes_nothing_whatever_the_names() {
        let (lists, known) = corpus();
        for names in lists {
            let once = clean_titles(&names, &known, "de").names;
            assert_eq!(clean_titles(&once, &known, "de").names, once, "from {names:?}");
            // and what came out is no finding any more
            assert_eq!(faults(&once, &known, "de"), 0, "from {names:?}: {once:?}");
        }
    }

    const FUZZ: usize = 400;
}
