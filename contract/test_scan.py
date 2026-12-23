"""The library scan when the share hiccups: a folder that is gone, empty or unreadable for a moment must not cost the
books their entries and the time they were first seen ("added"). Black-box like test_contract.py."""
from __future__ import annotations

import os
import shutil
import sqlite3
import subprocess
import glob
import json
import time
import unittest

from harness import ADMIN, Client, Server, deliver, quote, tone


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

    def test_a_book_that_comes_while_the_library_is_away_waits_for_it(self):
        away = self.server.library + ".away"
        os.rename(self.server.library, away)
        os.mkdir(self.server.library)
        deliver(self.server.inbox, "Nora Neu - Der Nachzügler",
                {f"{i + 1:02d}.mp3": {"artist": "Nora Neu", "album": "Der Nachzügler", "title": f"Teil {i + 1}"} for i in range(2)})

        def job() -> dict:
            return next((j for j in self.admin.get("/api/audiobooks")["jobs"] if j["name"] == "Nora Neu - Der Nachzügler"), {})
        self.admin.wait(lambda: "erreichbar" in job().get("message", "") or job().get("status") in ("done", "failed"), what="the job")
        self.assertEqual((job()["status"], os.listdir(self.server.library)), ("queued", []))
        time.sleep(1.5)                                     # another look at the inbox: still waiting
        self.assertEqual((job()["status"], self.scan()["books"]), ("queued", self.BOOKS))
        os.rmdir(self.server.library)
        os.rename(away, self.server.library)
        self.admin.wait(lambda: job()["status"] == "done", what="the filing")
        st = self.scan()
        self.assertEqual((st["books"], st.get("error")), (self.BOOKS + 1, None))
        self.assertLessEqual(self.before.items(), added(self.server).items())

    def test_nearly_empty_is_as_suspicious_as_empty(self):
        """Something was put into the empty mount point: that is not the library either."""
        away = self.server.library + ".away"
        os.rename(self.server.library, away)
        book(self.server, "Verirrt")
        st = self.scan()
        self.assertEqual(st["books"], self.BOOKS)
        self.assertIn("nur noch 1 von 12", st.get("error") or "")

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


class SmallCovers(unittest.TestCase):
    """The small copies of the covers are made after a scan, before anybody opens the library."""

    def test_the_copy_is_there_before_anybody_asks(self):
        server = Server()
        self.addCleanup(server.cleanup)
        folder = book(server, "Mit Bild")
        cover = os.path.join(folder, "cover.jpg")
        subprocess.run(["ffmpeg", "-nostdin", "-v", "error", "-y", "-f", "lavfi", "-i", "mandelbrot=s=900x900",
                        "-frames:v", "1", cover], check=True)
        book(server, "Ohne Bild")
        server.start()
        admin = Client(server, ADMIN["name"], ADMIN["password"])
        thumbs = os.path.join(server.config, "thumbs")
        copies = admin.wait(lambda: os.path.isdir(thumbs) and [f for f in os.listdir(thumbs) if not f.endswith(".tmp")],
                            30, what="the small copy")
        self.assertEqual(len(copies), 1)
        with open(os.path.join(thumbs, copies[0]), "rb") as fh:
            small = fh.read()
        self.assertLess(len(small), os.path.getsize(cover))
        # it is the one the page gets
        rel = os.path.relpath(folder, server.library)
        self.assertEqual(admin.get(f"/api/library/cover?path={quote(rel)}&w=300"), small)
        self.assertEqual(os.listdir(thumbs), copies)


if __name__ == "__main__":
    unittest.main()
