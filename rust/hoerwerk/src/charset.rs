//! Text that is not UTF-8: names and tags from old collections are often stored in Windows-1252 (an old share, a
//! ZIP made on Windows, ID3v1 tags, which are Latin-1 by definition) or in DOS code page 850 (old rippers, ZIPs
//! made by Explorer). Read as UTF-8 their umlauts become "�", which no shop finds – and a file whose name is not
//! UTF-8 cannot even be opened again by a name that went through such a replacement. Here such bytes are read as
//! what they most likely are, and names on disk get their UTF-8 spelling (the same letters, only stored as every
//! program today expects them).

use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use unicode_normalization::UnicodeNormalization;

/// Windows-1252, 0x80–0x9F (0xA0–0xFF are Latin-1); the five unassigned bytes keep their Latin-1 meaning.
const CP1252_HIGH: [char; 32] = [
    '€', '\u{81}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\u{8d}', 'Ž', '\u{8f}', '\u{90}', '‘', '’',
    '“', '”', '•', '–', '—', '˜', '™', 'š', '›', 'œ', '\u{9d}', 'ž', 'Ÿ',
];

/// DOS code page 850, 0x80–0xFF.
const CP850: [char; 128] = [
    'Ç', 'ü', 'é', 'â', 'ä', 'à', 'å', 'ç', 'ê', 'ë', 'è', 'ï', 'î', 'ì', 'Ä', 'Å', 'É', 'æ', 'Æ', 'ô', 'ö', 'ò', 'û',
    'ù', 'ÿ', 'Ö', 'Ü', 'ø', '£', 'Ø', '×', 'ƒ', 'á', 'í', 'ó', 'ú', 'ñ', 'Ñ', 'ª', 'º', '¿', '®', '¬', '½', '¼', '¡',
    '«', '»', '░', '▒', '▓', '│', '┤', 'Á', 'Â', 'À', '©', '╣', '║', '╗', '╝', '¢', '¥', '┐', '└', '┴', '┬', '├', '─',
    '┼', 'ã', 'Ã', '╚', '╔', '╩', '╦', '╠', '═', '╬', '¤', 'ð', 'Ð', 'Ê', 'Ë', 'È', 'ı', 'Í', 'Î', 'Ï', '┘', '┌', '█',
    '▄', '¦', 'Ì', '▀', 'Ó', 'ß', 'Ô', 'Ò', 'õ', 'Õ', 'µ', 'þ', 'Þ', 'Ú', 'Û', 'Ù', 'ý', 'Ý', '¯', '´', '\u{ad}', '±',
    '‗', '¾', '¶', '§', '÷', '¸', '°', '¨', '·', '¹', '³', '²', '■', '\u{a0}',
];

fn cp1252(b: u8) -> char {
    match b {
        0x80..=0x9F => CP1252_HIGH[(b - 0x80) as usize],
        _ => b as char,
    }
}

fn cp850(b: u8) -> char {
    if b < 0x80 {
        b as char
    } else {
        CP850[(b - 0x80) as usize]
    }
}

/// How much the stray bytes, read in one code page, look like a name or a title: umlauts and letters inside words,
/// quotation marks and dashes at their edges ("„Zitat“" in Windows-1252 is "äZitatô" in code page 850).
fn plausible(bytes: &[u8], stray: &[usize], read: fn(u8) -> char) -> i32 {
    let letter = |j: Option<usize>| {
        j.and_then(|j| bytes.get(j))
            .is_some_and(|b| b.is_ascii_alphabetic() || *b >= 0x80)
    };
    let mut score = 0;
    for &i in stray {
        let c = read(bytes[i]);
        let (before, after) = (letter(i.checked_sub(1)), letter(Some(i + 1)));
        score += if "äöüÄÖÜß".contains(c) {
            3
        } else if c.is_alphabetic() || "„“”‚‘’«»–—…".contains(c) {
            1
        } else {
            -2
        };
        if c.is_alphabetic() && !before && !after {
            score -= 2; // a letter standing alone
        }
        if !c.is_alphabetic() && before && after {
            score -= 3; // a sign inside a word
        }
        if c.is_lowercase() && bytes.get(i + 1).is_some_and(u8::is_ascii_uppercase) {
            score -= 3; // "äZitat"
        }
    }
    score
}

/// Bytes as text: what is UTF-8 stays as it is; every byte that is not is read as Windows-1252 – or as DOS code
/// page 850 where that reads clearly better (ä is 0xE4 in the one and 0x84 in the other). In canonical composed
/// form (NFC), so that a decomposed "a" + "¨" from a Mac is the same "ä" as everywhere else.
pub fn decode(bytes: &[u8]) -> String {
    let mut stray = Vec::new();
    let mut at = 0;
    for chunk in bytes.utf8_chunks() {
        at += chunk.valid().len();
        stray.extend(at..at + chunk.invalid().len());
        at += chunk.invalid().len();
    }
    let dos = !stray.is_empty() && plausible(bytes, &stray, cp850) > plausible(bytes, &stray, cp1252);
    let mut out = String::with_capacity(bytes.len());
    for chunk in bytes.utf8_chunks() {
        out.push_str(chunk.valid());
        out.extend(chunk.invalid().iter().map(|b| if dos { cp850(*b) } else { cp1252(*b) }));
    }
    nfc(&out)
}

/// Text in canonical composed form (a decomposed "a" + "¨" becomes "ä"); unchanged text is not copied twice.
pub fn nfc(text: &str) -> String {
    if unicode_normalization::is_nfc(text) {
        text.to_string()
    } else {
        text.nfc().collect()
    }
}

/// A file name as text: its UTF-8 spelling, also for a name stored in an old code page.
pub fn name(name: &OsStr) -> String {
    match name.to_str() {
        Some(s) => s.to_string(),
        None => decode(name.as_bytes()),
    }
}

/// Every name at and below `path` that is not UTF-8 gets its UTF-8 spelling, the deepest first; links are not
/// followed. Returns where `path` is now and the names that were changed (relative to `path`'s folder). A name
/// whose UTF-8 spelling is taken already stays as it is – nothing is overwritten.
pub fn utf8_names(path: &Path) -> (PathBuf, Vec<String>) {
    let mut changed = Vec::new();
    let now = fix(path, 0, &mut changed);
    let base = path.parent().unwrap_or(Path::new(""));
    let changed = changed
        .into_iter()
        .map(|p| name(p.strip_prefix(base).unwrap_or(&p).as_os_str()))
        .collect();
    (now, changed)
}

fn fix(path: &Path, depth: usize, changed: &mut Vec<PathBuf>) -> PathBuf {
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return path.to_path_buf();
    };
    if meta.is_dir() && depth < 12 {
        let children: Vec<PathBuf> = std::fs::read_dir(path)
            .map(|rd| rd.flatten().map(|e| e.path()).collect())
            .unwrap_or_default();
        for child in children {
            fix(&child, depth + 1, changed);
        }
    }
    let (Some(parent), Some(own)) = (path.parent(), path.file_name()) else {
        return path.to_path_buf();
    };
    if own.to_str().is_some() {
        return path.to_path_buf();
    }
    let target = parent.join(decode(own.as_bytes()));
    if std::fs::symlink_metadata(&target).is_ok() || std::fs::rename(path, &target).is_err() {
        return path.to_path_buf();
    }
    changed.push(target.clone());
    target
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_code_pages_are_read_as_letters() {
        // Windows-1252 / Latin-1, as an old share, a Windows ZIP or an ID3v1 tag holds it
        assert_eq!(decode(b"Die K\xe4nguru-Chroniken"), "Die Känguru-Chroniken");
        assert_eq!(decode(b"Gr\xfc\xdfe aus \xd6sterreich"), "Grüße aus Österreich");
        assert_eq!(decode(b"Caf\xe9 \x84Zitat\x93"), "Café „Zitat“");
        // DOS code page 850 (ä is 0x84 there – in Windows-1252 that is a quotation mark)
        assert_eq!(decode(b"Die K\x84nguru-Rebellion"), "Die Känguru-Rebellion");
        assert_eq!(decode(b"Gr\x81\xe1e aus \x99sterreich"), "Grüße aus Österreich");
        assert_eq!(decode(b"Der \x84Fall\x93 von M\xfcnchen"), "Der „Fall“ von München");
        assert_eq!(decode(b"\x8erger im B\x81ro"), "Ärger im Büro");
        // what is UTF-8 stays, also beside stray bytes
        assert_eq!(decode("Die Känguru-Chroniken".as_bytes()), "Die Känguru-Chroniken");
        assert_eq!(
            decode(
                "Größe – "
                    .as_bytes()
                    .iter()
                    .chain(b"M\xfcnchen")
                    .copied()
                    .collect::<Vec<_>>()
                    .as_slice()
            ),
            "Größe – München"
        );
        assert_eq!(decode(b"plain"), "plain");
        // a Mac's decomposed umlaut is the same letter
        assert_eq!(decode("Ka\u{308}nguru".as_bytes()), "Känguru");
        assert_eq!(nfc("Ka\u{308}nguru"), "Känguru");
    }

    #[test]
    fn names_get_their_utf8_spelling() {
        let root = std::env::temp_dir().join(format!("hw-charset-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let book = root.join(OsStr::from_bytes(b"Patrick S\xfcskind - Das Parf\xfcm"));
        std::fs::create_dir_all(book.join(OsStr::from_bytes(b"CD1"))).unwrap();
        std::fs::write(book.join(OsStr::from_bytes(b"CD1/01 - Gr\xfc\xdfe.mp3")), b"a").unwrap();
        std::fs::write(book.join("cover.jpg"), b"c").unwrap();
        // the UTF-8 spelling of this one exists already: it is left alone, nothing is overwritten
        std::fs::write(book.join(OsStr::from_bytes(b"Kapitel \xfc.txt")), b"old").unwrap();
        std::fs::write(book.join("Kapitel ü.txt"), b"new").unwrap();
        let (now, changed) = utf8_names(&book);
        assert_eq!(now, root.join("Patrick Süskind - Das Parfüm"));
        assert_eq!(std::fs::read(now.join("CD1/01 - Grüße.mp3")).unwrap(), b"a");
        assert_eq!(std::fs::read(now.join("cover.jpg")).unwrap(), b"c");
        assert_eq!(std::fs::read(now.join("Kapitel ü.txt")).unwrap(), b"new");
        assert_eq!(
            std::fs::read(now.join(OsStr::from_bytes(b"Kapitel \xfc.txt"))).unwrap(),
            b"old"
        );
        assert_eq!(
            changed,
            [
                "Patrick Süskind - Das Parfüm/CD1/01 - Grüße.mp3",
                "Patrick Süskind - Das Parfüm"
            ]
        );
        // UTF-8 already: nothing to do
        assert_eq!(utf8_names(&now), (now.clone(), Vec::new()));
        std::fs::remove_dir_all(&root).unwrap();
    }
}
