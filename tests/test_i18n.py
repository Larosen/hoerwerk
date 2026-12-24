"""Every German UI text has an English translation (and the catalog has no leftovers).

Collected like the app uses them:
* Rust and TypeScript: string literals in ``t("…")`` (Rust test modules are left out)
* index.html: text nodes (outside code/script/style) and placeholder/title/aria-label

German words that reach the page without ``t()`` are looked for in the TypeScript (``untranslated_literals``).

``python3 tests/test_i18n.py --missing`` prints the missing texts as JSON (for translating).
"""
import glob
import json
import os
import re
import sys
import unittest
from html.parser import HTMLParser

ROOT = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..")
CATALOG = os.path.join(ROOT, "static", "i18n", "en.json")
CALL = re.compile(r'(?<![\w.])t\(\s*"((?:[^"\\]|\\.)*)"')
BAD_CALL = re.compile(r'(?<![\w.])t\(\s*(f"|`|\'|[A-Za-z_])')


def _unescape(s: str) -> str:
    return json.loads(f'"{s}"')


def _sources() -> list:
    """(path, text) of the code that shows texts: the Rust backend without its test modules, the TypeScript UI."""
    out = []
    for path in sorted(glob.glob(os.path.join(ROOT, "rust", "hoerwerk", "src", "**", "*.rs"), recursive=True)):
        if path.endswith("text.rs"):
            continue
        text = open(path, encoding="utf-8").read()
        out.append((path, re.split(r"\n#\[cfg\(test\)\]\nmod ", text)[0]))
    for path in sorted(glob.glob(os.path.join(ROOT, "frontend", "src", "*.ts"))):
        out.append((path, open(path, encoding="utf-8").read()))
    return out


def code_keys() -> dict:
    keys = {}
    for path, text in _sources():
        for m in CALL.finditer(text):
            keys.setdefault(_unescape(m.group(1)), os.path.relpath(path, ROOT))
    return keys


def bad_calls() -> list:
    out = []
    for path, text in _sources():
        for n, line in enumerate(text.splitlines(), 1):
            m = BAD_CALL.search(line)
            if m and "fn t(" not in line and "function t(" not in line:
                out.append(f"{os.path.relpath(path, ROOT)}:{n}: {line.strip()}")
    return out


# what reads as German: an umlaut, a label with its colon, or one of the little words in a sentence
GERMAN = re.compile(r"[äöüÄÖÜß]|^[A-ZÄÖÜ][a-zäöüß]+: ?$|(?<!\w)(der|die|das|und|nicht|kein|ist|für|mit|von|wird|werden|bitte)(?!\w).* |"
                    r" .*(?<!\w)(der|die|das|und|nicht|kein|ist|für|mit|von|wird|werden|bitte)(?!\w)")
# names and words that are the same in every language (or are only compared, never shown)
SAME_EVERYWHERE = {"Der Audio Verlag", "Hörbuch Hamburg", "hörwerk", "hörbuch", "Audiobookshelf: ", "Plex: "}
TS_TOKEN = re.compile(r'''//[^\n]*|/\*.*?\*/|(?<=[(=,:&|?!] )/(?:\\.|\[(?:\\.|[^\]])*\]|[^/\\\n])+/|(?<=[(=,:&|?!])/(?:\\.|\[(?:\\.|[^\]])*\]|[^/\\\n])+/|"(?:\\.|[^"\\\n])*"|'(?:\\.|[^'\\\n])*'|`(?:\\.|\$\{(?:[^{}`]|`[^`]*`|\{[^{}]*\})*\}|[^`\\])*`''', re.S)


def untranslated_literals(text: str) -> list:
    """(line, literal) of the German strings in a TypeScript source that are not handed to ``t()``. Object keys (the
    names the server sends) are left alone."""
    out = []
    for m in TS_TOKEN.finditer(text):
        token = m.group(0)
        if token[0] not in "\"'`":
            continue
        word, inner = token[1:-1], 1
        while inner:                             # ${…} is code (braces in it included), not text
            word, inner = re.subn(r"\$?\{[^{}]*\}", "", word)
        word = word.replace("Hörwerk", "")
        before = text[:m.start()].rstrip()
        if re.search(r"(?<![\w.])t\($", before) or word in SAME_EVERYWHERE or not GERMAN.search(word):
            continue
        if before.endswith(("{", ",")) and text[m.end():].startswith(":"):
            continue
        out.append((text.count("\n", 0, m.start()) + 1, token))
    return out


class _Html(HTMLParser):
    SKIP = ("code", "script", "style")

    def __init__(self) -> None:
        super().__init__()
        self.depth = 0
        self.keys = set()

    def handle_starttag(self, tag, attrs):
        if tag in self.SKIP:
            self.depth += 1
        for k, v in attrs:
            if k in ("placeholder", "title", "aria-label") and v:
                self._add(v)

    def handle_endtag(self, tag):
        if tag in self.SKIP:
            self.depth -= 1

    def handle_data(self, data):
        if not self.depth:
            self._add(data)

    def _add(self, text: str) -> None:
        key = " ".join(text.split())
        if re.search(r"[A-Za-zÄÖÜäöüß]{2}", key):
            self.keys.add(key)


def html_keys() -> set:
    p = _Html()
    for page in ("index.html", "login.html"):
        p.feed(open(os.path.join(ROOT, "static", page), encoding="utf-8").read())
    return p.keys


def all_keys() -> set:
    return set(code_keys()) | html_keys()


def catalog() -> dict:
    with open(CATALOG, encoding="utf-8") as fh:
        return json.load(fh)


class I18nTest(unittest.TestCase):
    def test_every_text_is_translated(self):
        missing = sorted(all_keys() - set(catalog()))
        self.assertEqual(missing, [], f"{len(missing)} Texte ohne Übersetzung – python3 tests/test_i18n.py --missing")

    def test_no_leftover_translations(self):
        unused = sorted(set(catalog()) - all_keys())
        self.assertEqual(unused, [], "Übersetzungen, die nirgends mehr verwendet werden")

    def test_placeholders_survive(self):
        for de, en in catalog().items():
            self.assertEqual(sorted(re.findall(r"\{\w+\}", de)), sorted(re.findall(r"\{\w+\}", en)), de)
            self.assertTrue(en.strip(), de)

    def test_no_german_text_without_t(self):
        found = [f"{os.path.relpath(path, ROOT)}:{n}: {word}" for path, text in _sources() if path.endswith(".ts")
                 for n, word in untranslated_literals(text)]
        self.assertEqual(found, [], "deutscher Text ohne t() – er bliebe auf der englischen Seite deutsch")

    def test_the_search_for_german_text_finds_and_leaves_alone(self):
        source = """el("div", {}, "Originale: ", x); a = "Bitte warten und noch einmal"; b = `Über ${n}`;
            t("Über"); const K = { "Hörbücher": () => 1, "Wächter": 2 }; // "Fehler: "
            c = "Hörwerk"; d = ["und", "von"]; e = /[äöü]/; f = `${x} · Hörwerk`;"""
        self.assertEqual([w for _, w in untranslated_literals(source)], ['"Originale: "', '"Bitte warten und noch einmal"', "`Über ${n}`"])

    def test_only_literal_texts_are_translated(self):
        self.assertEqual(bad_calls(), [], "t() braucht einen festen Text (Werte über {name}-Platzhalter)")


if __name__ == "__main__":
    if "--missing" in sys.argv:
        cat = catalog()
        print(json.dumps({k: "" for k in sorted(all_keys() - set(cat))}, ensure_ascii=False, indent=1))
    else:
        unittest.main()
