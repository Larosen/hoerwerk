"""The task "Ordner" in a big library on a slow share: the plan is worked out once, not once per book; moving goes on in
the background when it takes longer than a page waits, survives a restart and never runs twice at once. Black-box like
test_contract.py."""
from __future__ import annotations

import json
import os
import shutil
import sqlite3
import subprocess
import time
import unittest

from harness import ADMIN, Client, Server, tone


def m4b(path: str, title: str, author: str) -> None:
    os.makedirs(os.path.dirname(path), exist_ok=True)
    subprocess.run(["ffmpeg", "-nostdin", "-v", "error", "-y", "-f", "lavfi", "-i", "sine=f=440:d=1", "-c:a", "aac",
                    "-metadata", f"album={title}", "-metadata", f"artist={author}", "-f", "mp4", path], check=True)


def moves(items) -> dict:
    return {"moves": [{"path": i["path"], "target": i["target"]} for i in items]}


class ManyWrongFolders(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.server = Server()
        for i in range(100):
            author = f"Vera Vorlage {i}, Uwe Umsetzer - Übersetzer"
            m4b(os.path.join(cls.server.library, author, f"Buch {i}", f"Buch {i}.m4b"), f"Buch {i}", author)
        for i in range(3000):                    # other authors: every wrong folder is compared with all of them
            os.makedirs(os.path.join(cls.server.library, f"Anna{i:04d} Autorin{i:04d}"))
        cls.server.start()
        cls.admin = Client(cls.server, **ADMIN)
        cls.admin.wait(lambda: cls.admin.get("/api/library/check")["books"] == 100, what="the library")

    @classmethod
    def tearDownClass(cls):
        cls.server.cleanup()

    def test_the_list_of_odd_folders_is_quick(self):
        """One look at the library folder is enough – not one question to the disk per author and book (100 x 3000)."""
        t = time.monotonic()
        self.assertEqual(self.admin.get("/api/library/books?issue=folders&limit=100")["total"], 100)
        self.assertLess(time.monotonic() - t, 1.0)

    def test_to_move_five_of_them_is_one_look_too(self):        # by its name the last one: the others count all 100
        """Every book moved was a plan for the whole library of its own: 72 books of 2 s each are more than the 90 s after
        which the page gives up – while the server goes on moving."""
        plan = self.admin.get("/api/library/folders")["items"][:5]
        t = time.monotonic()
        done = self.admin.call("POST", "/api/library/folders", moves(plan))
        took = time.monotonic() - t
        self.assertEqual((len(done["moved"]), done["failed"]), (5, []))
        self.assertEqual((done["running"], done["done"], done["total"]), (False, 5, 5))
        self.assertLess(took, 3.0)


class MovedInTheBackground(unittest.TestCase):
    def setUp(self):
        self.s = Server()

    def tearDown(self):
        self.s.cleanup()

    def library(self, n: int) -> list[dict]:
        one = os.path.join(self.s.dir, "one.m4b")
        tone(one, tags={"album": "Buch", "artist": "Vera Vorlage"})
        for i in range(n):
            folder = os.path.join(self.s.library, "Vera Vorlage, Uwe Umsetzer - Übersetzer", f"Buch {i:03d}")
            os.makedirs(folder)
            shutil.copy(one, os.path.join(folder, "Buch.m4b"))
        self.s.start()
        self.admin = Client(self.s, **ADMIN)
        self.admin.wait(lambda: self.admin.get("/api/library")["books"] == n, 60, what="the library")
        return self.admin.get("/api/library/folders")["items"]

    def status(self) -> dict:
        return self.admin.get("/api/library/check")["folders"]

    def test_long_moves_answer_early_go_on_and_never_run_twice(self):
        plan = self.library(200)
        done = self.admin.call("POST", "/api/library/folders", moves(plan))
        self.assertTrue(done["running"], done)
        self.assertEqual(done["total"], 200)
        self.assertLess(done["done"], 200)
        # no second run, no other job over many books, and the preview shows how far it is
        for path, body in [("/api/library/folders", moves(plan[-1:])),
                           ("/api/library/chapters/batch", {"paths": [plan[-1]["path"]]}),
                           ("/api/library/enrich/batch", {"items": [{"path": plan[-1]["path"]}]})]:
            status, data = self.admin.call("POST", path, body, expect=None)
            self.assertEqual(status, 409, (path, data))
            self.assertIn("Ordner", data["error"])
        preview = self.admin.get("/api/library/folders")
        self.assertEqual(preview["items"], [])
        self.assertEqual(preview["run"]["total"], 200)
        self.assertTrue(self.status()["running"])
        self.admin.wait(lambda: not self.status()["running"], 120, what="the moves")
        run = self.status()
        self.assertEqual((run["done"], run["total"], run["moved"], run["failed"], run["errors"]), (200, 200, 200, 0, []))
        self.assertEqual(self.admin.get("/api/library/folders")["items"], [])
        self.assertEqual(os.listdir(self.s.library), ["Vera Vorlage"])

    def test_a_restart_in_the_middle_loses_no_confirmed_book(self):
        plan = self.library(200)
        self.assertTrue(self.admin.call("POST", "/api/library/folders", moves(plan))["running"])
        self.s.stop()
        left = len(os.listdir(os.path.join(self.s.library, "Vera Vorlage, Uwe Umsetzer - Übersetzer")))
        self.assertGreater(left, 0, "stopped too late to prove anything")
        self.s.start()
        self.admin.wait(lambda: os.listdir(self.s.library) == ["Vera Vorlage"], 180, what="the rest of the moves")
        self.assertEqual(len(os.listdir(os.path.join(self.s.library, "Vera Vorlage"))), 200)
        self.admin.wait(lambda: not self.status()["running"], 30, what="the end")
        self.assertEqual(self.status()["failed"], 0)

    def test_what_was_confirmed_is_checked_again_after_a_restart(self):
        plan = {i["path"].split("/")[1]: i for i in self.library(3)}
        first, second, third = (plan[f"Buch {i:03d}"] for i in range(3))
        self.admin.call("POST", "/api/library/settle", {"paths": [first["path"]], "task": "details"})
        self.s.stop()
        # as if the server went down right after the first book's folder was renamed, the others still to do
        lib = self.s.library
        os.makedirs(os.path.join(lib, "Vera Vorlage"))
        os.rename(os.path.join(lib, first["path"]), os.path.join(lib, first["target"]))
        os.makedirs(os.path.join(lib, third["target"]))                       # something is in the way by now
        queue = [[first["path"], first["target"], 1], [second["path"], second["target"], 0],
                 [third["path"], third["target"], 0]]
        db = sqlite3.connect(os.path.join(self.s.config, "hoerwerk.db"))
        with db:
            db.execute("INSERT OR REPLACE INTO kv(key, value) VALUES('library_batch_folders', ?)", (json.dumps(queue),))
        db.close()
        self.s.start()
        self.admin.wait(lambda: self.status()["total"] == 3 and not self.status()["running"], 30, what="resumed")
        run = self.status()
        self.assertEqual((run["moved"], run["failed"]), (2, 1))
        self.assertEqual([e["path"] for e in run["errors"]], [third["path"]])
        self.assertTrue(os.path.isfile(os.path.join(lib, second["target"], "Buch.m4b")))
        books = {b["path"]: b for b in self.admin.get("/api/library/books")["books"]}
        self.assertTrue(books[first["target"]]["settled"], "what was decided about the book followed it")


class OddNames(unittest.TestCase):
    """Proposals that were wrong: author and title swapped in the tags, an editor's suffix."""

    def setUp(self):
        self.s = Server()
        lib = self.s.library
        m4b(os.path.join(lib, "Paul Autor - Der grüne Schlüssel", "a.m4b"), "Der grüne Schlüssel - CD 01",
            "Der grüne Schlüssel - Paul Autor")
        m4b(os.path.join(lib, "Erika Muster - editor", "Sammlung", "a.m4b"), "Sammlung", "Erika Muster - editor")
        self.s.start()
        self.admin = Client(self.s, **ADMIN)
        self.admin.wait(lambda: self.admin.get("/api/library")["books"] == 2, 30, what="the library")

    def tearDown(self):
        self.s.cleanup()

    def test_the_preview_says_what_it_cannot_know_and_names_folders_cleanly(self):
        plan = {i["path"]: i for i in self.admin.get("/api/library/folders")["items"]}
        swapped = plan["Paul Autor - Der grüne Schlüssel"]
        self.assertEqual((swapped["target"], swapped["conflict"]["code"]), ("", "swapped"))
        self.assertEqual(plan["Erika Muster - editor/Sammlung"]["target"], "Erika Muster/Sammlung")
        res = self.admin.call("POST", "/api/library/folders", moves([swapped]))
        self.assertEqual(res["moved"], [])
        self.assertIn("vertauscht", res["failed"][0]["error"])
        self.assertTrue(os.path.isdir(os.path.join(self.s.library, swapped["path"])))


if __name__ == "__main__":
    unittest.main()
