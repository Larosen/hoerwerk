"""With the internet (HW_LIVE=1), an addition to test_contract.Internet: does the real shop find a book by the search Hörwerk makes
from a file's tags – long subtitles, many authors, umlauts, series notes – and does it say when a book is gone?
Public-domain works, the co-authors are invented."""
from __future__ import annotations

import os
import subprocess
import unittest

from harness import ADMIN, Client, Server

MANY = "Anna Autorin, Bert Zweitautor, Cora Drittautorin, Dora Viertautorin"
# folder, album, authors, minutes, the search text, the work's title and author
BOOKS = [
    ("viele", "Der Schimmelreiter: Eine Novelle von der Nordseeküste in ungekürzter Lesung mit Begleitmaterial",
     f"Theodor Storm, {MANY}", 251, "Der Schimmelreiter Theodor Storm", "Der Schimmelreiter", "Theodor Storm"),
    ("umlaut", "Das Fräulein von Scuderi: Erzählung aus dem Zeitalter Ludwigs des Vierzehnten", "E.T.A. Hoffmann", 170,
     "Das Fräulein von Scuderi E.T.A. Hoffmann", "Das Fräulein von Scuderi", "E.T.A. Hoffmann"),
    ("reihe", "Die Verwandlung (Große Klassiker der Weltliteratur 7)", "Kafka, Franz", 125,
     "Die Verwandlung Kafka, Franz", "Die Verwandlung", "Franz Kafka"),
]


def silence(path: str, minutes: int, album: str, artist: str) -> None:
    """A file as long as the book: without its length no hit is plausible and every lookup would widen."""
    os.makedirs(os.path.dirname(path), exist_ok=True)
    subprocess.run(["ffmpeg", "-nostdin", "-v", "error", "-y", "-f", "lavfi", "-i", "anullsrc=r=8000:cl=mono",
                    "-t", str(minutes * 60), "-c:a", "libmp3lame", "-b:a", "8k", "-metadata", f"album={album}",
                    "-metadata", f"artist={artist}", path], check=True)


@unittest.skipUnless(os.environ.get("HW_LIVE"), "asks the real shops: HW_LIVE=1")
class SearchedAtTheRealShop(unittest.TestCase):
    def test_tags_with_many_authors_and_subtitles_find_the_work(self):
        s = Server({"MATCH_MODE": "review", "METADATA_FALLBACK": "false", "AUDIBLE_REGION": "de"})
        try:
            s.start()
            admin = Client(s, ADMIN["name"], ADMIN["password"])
            for folder, album, authors, minutes, *_ in BOOKS:
                stage = os.path.join(s.dir, ".incoming", folder)
                silence(os.path.join(stage, "01.mp3"), minutes, album, authors)
                os.rename(stage, os.path.join(s.inbox, folder))
            s.scan_now()

            def looked_up():
                jobs = {j["name"]: j for j in admin.get("/api/audiobooks")["jobs"]
                        if j["status"] in ("done", "review", "failed")}
                return jobs if len(jobs) == len(BOOKS) else None
            jobs = admin.wait(looked_up, 300, what="the shop answered: " + s.output()[-600:])
            for folder, _, authors, _, query, title, author in BOOKS:
                with self.subTest(folder):
                    job = jobs[folder]
                    self.assertEqual((job["hints"]["query"], job["hints"]["author"]), (query, authors))
                    first = job["candidates"][0] if job["candidates"] else {}
                    self.assertIn(title, first.get("title", ""), job["candidates"][:3])
                    spelled = [a.replace(" ", "") for a in first.get("authors", [])]           # "E. T. A." and "E.T.A."
                    self.assertIn(author.replace(" ", ""), spelled, job["candidates"][:3])
        finally:
            s.cleanup()

    def test_a_book_the_shop_does_not_have_is_gone(self):
        s = Server({"AUDIBLE_REGION": "de"})
        try:
            s.start()
            admin = Client(s, ADMIN["name"], ADMIN["password"])
            status, answer = admin.call("GET", "/api/book/detail?asin=B000000000", expect=None)
            self.assertEqual((status, answer.get("gone")), (404, True), answer)
        finally:
            s.cleanup()


if __name__ == "__main__":
    unittest.main()
