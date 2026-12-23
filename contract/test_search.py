"""The text a shop is searched with, made from a file's tags: tidied title and the FIRST author. Black-box like
test_contract.py (no shop is asked: what is checked is the search the job carries and shows)."""
from __future__ import annotations

import unittest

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


if __name__ == "__main__":
    unittest.main()
