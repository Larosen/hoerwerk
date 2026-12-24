"""Server messages a tester found unclear. Black-box like test_contract.py."""
from __future__ import annotations

import os
import unittest

from harness import ADMIN, Client, Server, quote, tone

OWN = {"X-Requested-With": "Hoerwerk"}


class Polish(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.server = s = Server()
        # the folder's name is not the book's title (a second copy of it)
        tone(os.path.join(s.library, "Nela Brink", "Die Kartografin (2)", "x.m4a"), tags={"artist": "Nela Brink", "album": "Die Kartografin"})
        os.rename(os.path.join(s.library, "Nela Brink", "Die Kartografin (2)", "x.m4a"),
                  os.path.join(s.library, "Nela Brink", "Die Kartografin (2)", "x.m4b"))
        s.start()
        cls.admin = Client(s, ADMIN["name"], ADMIN["password"])
        cls.admin.wait(lambda: cls.admin.get("/api/library/books")["total"] == 1, what="library read")

    @classmethod
    def tearDownClass(cls):
        cls.server.cleanup()

    def put(self, raw: bytes, headers: dict = None) -> str:
        uid = self.admin.call("POST", "/api/upload")["id"]
        status, _, body = self.server.request("PUT", f"/api/upload/{uid}?path={quote('Probe/leer.mp3')}", raw=raw,
                                              headers={**OWN, **(headers or {})}, cookie=self.admin.cookie)
        self.admin.call("DELETE", f"/api/upload/{uid}")
        self.assertIn(status, (400, 413), body)
        return body.decode()

    def test_an_empty_and_a_too_large_file_are_told_apart(self):
        empty = self.put(b"")
        self.assertIn("Datei ist leer: leer.mp3", empty)
        self.assertNotIn("groß", empty)
        large = self.put(b"", {"Content-Length": str((4 << 30) + 1)})
        self.assertIn("Datei ist zu groß (höchstens 4 GB)", large)
        self.assertNotIn("oder leer", large)

    def test_the_previews_name_the_book_by_its_title_not_its_folder(self):
        path = "Nela Brink/Die Kartografin (2)"
        enrich = self.admin.call("POST", "/api/library/enrich", {"path": path, "apply": False})
        self.assertEqual(enrich["title"], "Die Kartografin")


if __name__ == "__main__":
    unittest.main()
