"""The library scan when the share hiccups: a folder that is gone, empty or unreadable for a moment must not cost the
books their entries and the time they were first seen ("added"). Black-box like test_contract.py."""
from __future__ import annotations

import os
import shutil
import sqlite3
import glob
import json
import time
import unittest

from harness import ADMIN, Client, Server, tone


def added(server: Server) -> dict:
    """What the server remembers as the time each book was first seen."""
    for db in glob.glob(os.path.join(server.config, "*.db")) + glob.glob(os.path.join(server.config, "*.sqlite*")):
        with sqlite3.connect(db) as c:
            row = c.execute("SELECT value FROM kv WHERE key='library_added'").fetchone()
            if row:
                return json.loads(row[0])
    return {}


def book(server: Server, name: str) -> str:
    path = os.path.join(server.library, "Vera Vogel", name, "01.mp3")
    tone(path, 0.3, {"album": name, "artist": "Vera Vogel"})
    return os.path.dirname(path)


class ScanCase(unittest.TestCase):
    BOOKS = 12

    def setUp(self):
        self.server = s = Server()
        self.addCleanup(s.cleanup)
        for i in range(self.BOOKS):
            book(s, f"Buch {i:02}")
        s.start()
        self.admin = Client(s, ADMIN["name"], ADMIN["password"])
        self.admin.wait(lambda: self.state()["books"] == self.BOOKS and not self.state()["scanning"], what="first scan")
        self.before = added(s)
        self.assertEqual(len(self.before), self.BOOKS)

    def state(self) -> dict:
        return self.admin.get("/api/library")

    def scan(self) -> dict:
        """The button "scan now"; answers once the scan is through."""
        first = self.state()
        self.admin.call("POST", "/api/library/scan", {})
        # a scan of these few files is done in well under a second; wait for it to leave a trace
        time.sleep(1.0)
        self.admin.wait(lambda: not self.state()["scanning"], what="scan")
        return self.state() if first else first


class Unreachable(ScanCase):
    def test_a_missing_library_folder_changes_nothing_and_is_said(self):
        away = self.server.library + ".away"
        os.rename(self.server.library, away)
        st = self.scan()
        self.assertEqual(st["books"], self.BOOKS)
        self.assertIn("Nichts wurde geändert", st.get("error") or "")
        os.rename(away, self.server.library)
        st = self.scan()
        self.assertEqual((st["books"], st.get("error")), (self.BOOKS, None))
        self.assertEqual(added(self.server), self.before)

    def test_an_empty_mount_point_is_not_an_emptied_library(self):
        away = self.server.library + ".away"
        os.rename(self.server.library, away)
        os.mkdir(self.server.library)                       # what an unmounted share leaves behind
        st = self.scan()
        self.assertEqual(st["books"], self.BOOKS)
        self.assertIn("plötzlich leer", st.get("error") or "")
        os.rmdir(self.server.library)
        os.rename(away, self.server.library)
        st = self.scan()
        self.assertEqual((st["books"], st.get("error")), (self.BOOKS, None))
        self.assertEqual(added(self.server), self.before)

    def test_a_library_really_emptied_is_taken_over_when_the_scan_is_started_twice(self):
        shutil.rmtree(os.path.join(self.server.library, "Vera Vogel"))
        self.assertEqual(self.scan()["books"], self.BOOKS)
        st = self.scan()
        self.assertEqual((st["books"], st.get("error")), (0, None))
        self.assertEqual(added(self.server), {})

    def test_a_book_that_cannot_be_examined_stays_and_is_counted(self):
        folder = os.path.join(self.server.library, "Vera Vogel", "Buch 03")
        file = os.path.join(folder, "01.mp3")
        os.rename(file, file + ".away")
        os.symlink("01.mp3", file)                          # a link to itself: an error, not "not found"
        st = self.scan()
        self.assertEqual((st["books"], st.get("unreadable")), (self.BOOKS, 1))
        self.assertEqual(added(self.server), self.before)
        os.remove(file)
        os.rename(file + ".away", file)
        st = self.scan()
        self.assertEqual((st["books"], st.get("unreadable")), (self.BOOKS, 0))

    def test_one_deleted_folder_is_taken_out(self):
        shutil.rmtree(os.path.join(self.server.library, "Vera Vogel", "Buch 05"))
        st = self.scan()
        self.assertEqual((st["books"], st.get("error"), st.get("unreadable")), (self.BOOKS - 1, None, 0))
        self.assertEqual(sorted(added(self.server)), sorted(k for k in self.before if not k.endswith("Buch 05")))


if __name__ == "__main__":
    unittest.main()
