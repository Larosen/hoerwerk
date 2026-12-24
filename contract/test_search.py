"""The text a shop is searched with, made from a file's tags: tidied title and the FIRST author. Black-box like
test_contract.py (no shop is asked: what is checked is the search the job carries and shows)."""
from __future__ import annotations

import json
import os
import subprocess
import unittest

from mutagen.mp4 import MP4, MP4FreeForm

from harness import ADMIN, Client, Server, deliver

EVERYBODY = "Anna Autorin, Bert Zweitautor, Cora Drittautorin, Dora Viertautorin"


class SearchedByTheFirstAuthor(unittest.TestCase):
    """A podcast with eight authors in its tag was searched with all of them: the shop did not find it, while "Daten
    ergänzen" – title and first author – had it as the first hit."""

    @classmethod
    def setUpClass(cls):
        cls.server = Server().start()
        cls.admin = Client(cls.server, **ADMIN)

    @classmethod
    def tearDownClass(cls):
        cls.server.cleanup()

    def looked_up(self, name: str, author: str, album: str = "") -> tuple[str, str]:
        deliver(self.server.inbox, name, {"01.mp3": {"artist": author, "album": album or name}})
        self.server.scan_now()
        job = self.admin.wait(lambda: next((j for j in self.admin.get("/api/audiobooks")["jobs"]
                                            if j["name"] == name and j["hints"].get("query")), None), what=name)
        return job["hints"]["query"], job["hints"]["author"]       # the author: the form for own data offers all of them

    def test_a_book_of_many_authors(self):
        self.assertEqual(self.looked_up("Viele Namen", EVERYBODY), ("Viele Namen Anna Autorin", EVERYBODY))

    def test_one_person_with_the_surname_first(self):
        self.assertEqual(self.looked_up("Nur Einer", "Storm, Theodor"), ("Nur Einer Storm, Theodor", "Storm, Theodor"))

    def test_a_long_subtitle_stays_out_of_the_search_field(self):
        """What the review card offers for editing is short: title and first author, about 60 characters."""
        album = "Die Insel im Nebel: Wahre Begebenheiten und echte Fälle aus aller Welt, ganz neu erzählt"
        query, author = self.looked_up("Lang", EVERYBODY, album)
        self.assertEqual((query, author), ("Die Insel im Nebel Anna Autorin", EVERYBODY))

    def test_a_long_folder_name_is_cut(self):
        name = "Vera Vorlage - Die sehr lange Geschichte von den vielen Dingen die alle einen Namen haben und noch mehr"
        deliver(self.server.inbox, name, {"01.mp3": {}})
        self.server.scan_now()
        job = self.admin.wait(lambda: next((j for j in self.admin.get("/api/audiobooks")["jobs"]
                                            if j["name"] == name and j["hints"].get("query")), None), what=name)
        self.assertLessEqual(len(job["hints"]["query"]), 60)
        self.assertTrue(job["hints"]["query"].startswith("Vera Vorlage Die sehr lange Geschichte"), job["hints"]["query"])


class DetailsWithoutTheShop(unittest.TestCase):
    """The shop does not answer: what the files of a library book know is sent along, so the page still shows it."""

    ASIN = "B0EXAMPLE1"

    @classmethod
    def setUpClass(cls):
        dead = "http://127.0.0.1:9"      # no way out: the shop is away
        cls.server = Server(env={"HTTPS_PROXY": dead, "https_proxy": dead, "NO_PROXY": "127.0.0.1,localhost",
                                 "no_proxy": "127.0.0.1,localhost"})
        folder = os.path.join(cls.server.library, "Vera Vorlage", "Die Insel")
        os.makedirs(folder)
        subprocess.run(["ffmpeg", "-nostdin", "-v", "error", "-y", "-f", "lavfi", "-i", "anullsrc=r=8000:cl=mono",
                        "-t", "120", "-c:a", "aac", "-b:a", "8k", "-metadata", "album=Die Insel",
                        "-metadata", "artist=Vera Vorlage", "-metadata", "composer=Uwe Umsetzer",
                        "-metadata", "date=2019", "-metadata", "comment=Eine Insel taucht im Nebel auf.",
                        "-f", "mp4", os.path.join(folder, "Die Insel.m4b")], check=True)
        tagged = MP4(os.path.join(folder, "Die Insel.m4b"))       # the ASIN in the tags, as Hörwerk writes it
        tagged["----:com.apple.iTunes:ASIN"] = [MP4FreeForm(cls.ASIN.encode())]
        tagged.save()
        with open(os.path.join(folder, "metadata.json"), "w") as fh:
            json.dump({"title": "Die Insel", "authors": ["Vera Vorlage"], "asin": cls.ASIN, "publisher": "Nebelhorn"}, fh)
        cls.server.start()
        cls.admin = Client(cls.server, **ADMIN)
        cls.admin.call("POST", "/api/users", {"name": "kind", "password": "Regen-ueber-den-Bergen-7", "role": "user"})
        cls.admin.wait(lambda: cls.admin.get("/api/library/books?limit=10")["total"] == 1, what="the library")
        cls.path = cls.admin.get("/api/library/books?limit=10")["books"][0]["path"]

    @classmethod
    def tearDownClass(cls):
        cls.server.cleanup()

    def assert_known(self, client: Client, query: str) -> None:
        status, answer = client.call("GET", f"/api/book/detail?asin={self.ASIN}{query}", expect=None)
        self.assertEqual(status, 502, answer)
        self.assertNotIn("gone", answer)         # not reachable is not "no longer there"
        book = answer["book"]
        self.assertEqual((book["narrators"], book["publisher"], book["release_date"], book["runtime_min"]),
                         (["Uwe Umsetzer"], "Nebelhorn", "2019", 2))
        self.assertIn("Nebel", book["description"])
        self.assertNotIn(self.path, json.dumps(answer))

    def test_by_path_and_by_asin_for_everyone(self):
        kid = Client(self.server, "kind", "Regen-ueber-den-Bergen-7")
        for client in (self.admin, kid):
            self.assert_known(client, "&path=" + self.path.replace(" ", "%20"))
            self.assert_known(client, "")

    def test_a_book_that_is_not_in_the_library(self):
        status, answer = self.admin.call("GET", "/api/book/detail?asin=B0EXAMPLE2&path=..%2F..%2Fetc", expect=None)
        self.assertEqual((status, sorted(answer)), (502, ["error"]))


if __name__ == "__main__":
    unittest.main()
