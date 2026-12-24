"""When two things about the same book happen at once – a restart, a share that drops, a second copy, a new download under
the old name – the last copy of a book stays, and the right one lands at the right place. Black-box like test_files.py."""
from __future__ import annotations

import json
import os
import shutil
import signal
import sqlite3
import tempfile
import time

import unittest

from harness import ADMIN, Client, deliver, tone
from test_files import FilesTest, digest, inventory

AUTHOR = "Dora Autorin"


class Case(FilesTest):
    """An ffprobe that takes its time over the files whose path contains what `slow` names: a wide window to act in."""

    OTHERS = 0

    def setUp(self):
        self.tools = tempfile.mkdtemp(prefix="hw-slow-")
        self.addCleanup(shutil.rmtree, self.tools, True)
        probe = os.path.join(self.tools, "ffprobe")
        with open(probe, "w") as fh:
            fh.write(f"""#!/bin/sh
case "$*" in *-show_chapters*) if [ -f {self.tools}/slow ]; then
  case "$*" in *"$(cat {self.tools}/slow)"*) touch {self.tools}/there; sleep 3;; esac
fi;; esac
exec {shutil.which("ffprobe")} "$@"
""")
        os.chmod(probe, 0o755)
        self.ENV = {"FFPROBE": probe, "FFMPEG_SANDBOX": "off", **self.ENV}
        super().setUp()

    def prepare(self, lib: str) -> None:
        for i in range(self.OTHERS):
            tone(os.path.join(lib, "Vera Vogel", f"Buch {i:02}", "01.mp3"), 0.3, {"album": f"Buch {i:02}", "artist": "Vera Vogel"})

    def slow(self, part: str) -> None:
        with open(os.path.join(self.tools, "slow"), "w") as fh:
            fh.write(part)

    def there(self) -> None:
        self.admin.wait(lambda: os.path.exists(os.path.join(self.tools, "there")), 60, 0.05, what="the slow look")

    def filed(self, title: str, name: str = "", seconds: float = 1.0) -> dict:
        name = name or f"{AUTHOR} - {title}"
        tmp = os.path.join(self.s.dir, ".incoming", name)
        tone(os.path.join(tmp, "01.mp3"), seconds, {"artist": AUTHOR, "album_artist": AUTHOR, "album": title})
        os.rename(tmp, os.path.join(self.s.inbox, name))
        self.s.scan_now()
        job = self.job(name)
        self.assertEqual(job["status"], "done", job)
        return job

    def reopen(self, job: dict) -> str:
        url = f'/api/audiobooks/{job["id"]}'
        out = self.admin.call("POST", url + "/reopen")
        self.assertEqual(out["status"], "review", out)
        return url

    def pick(self, url: str, title: str, author: str = AUTHOR) -> None:
        self.admin.call("POST", url + "/manual", {"title": title, "authors": author})

    def start(self) -> None:
        self.s.start()
        self.admin = Client(self.s, ADMIN["name"], ADMIN["password"])

    def edit(self, change) -> None:
        """Changes the database of the stopped server; `change` gets the connection."""
        with sqlite3.connect(os.path.join(self.s.config, "hoerwerk.db")) as db:
            change(db)
        db.close()

    def edit_job(self, jid: str, change) -> None:
        def run(db):
            data = json.loads(db.execute("SELECT data FROM jobs WHERE id=?", [jid]).fetchone()[0])
            change(data)
            db.execute("UPDATE jobs SET data=? WHERE id=?", [json.dumps(data), jid])
        self.edit(run)


class StoppedWhileFilingAgain(Case):
    """A book taken back and matched anew: a restart in the middle of its tags files it as picked."""

    def interrupted(self, occupied: bool) -> None:
        wrong = self.filed("Buch", seconds=1.0)
        url = self.reopen(wrong)
        if occupied:
            right = self.filed("Buch", f"{AUTHOR} - Buch richtig", seconds=2.0)
            self.assertEqual(right["dest"], wrong["dest"])
            kept = digest(right["dest"])
        self.slow("tagged.m4b")
        self.pick(url, "Anderes")
        self.there()
        self.s.stop(signal.SIGKILL)  # (stopped politely, it is given a few seconds: enough for this small book)
        os.remove(os.path.join(self.tools, "slow"))
        self.start()
        done = self.job_by_id(wrong["id"], until=("done", "failed", "review"))
        self.assertEqual((done["status"], done["dest"]), ("done", self.path(AUTHOR, "Anderes", "Anderes.m4b")), done["log"])
        self.assertTrue(os.path.isfile(done["dest"]), "the only copy is gone")
        if occupied:
            self.assertEqual(digest(right["dest"]), kept)

    def test_with_the_right_book_at_its_old_place(self):
        self.interrupted(True)

    def test_with_its_old_place_free(self):
        self.interrupted(False)


class FromAnOlderVersion(Case):
    """Version 1.4.0 took books out of the library without a note that the job holds the only copy."""

    def older(self, forget: str = "", **state) -> None:
        job = self.filed("Buch")
        shutil.rmtree(os.path.join(self.s.inbox, "_fertig"))
        kept = digest(job["dest"])
        url = self.reopen(job)
        self.s.stop()

        def change(data):
            data.pop("taken")
            data.update(state)
            if forget:
                data["log"] = [line for line in data["log"] if forget not in line]
        self.edit_job(job["id"], change)
        os.remove(os.path.join(self.s.inbox, ".work", job["id"], "only-copy"))
        self.start()
        self.admin.call("POST", url + "/cancel")
        self.assertTrue(os.path.isfile(job["dest"]), "the only copy is gone: " + repr(inventory(self.s.dir)))
        self.assertEqual(digest(job["dest"]), kept)
        self.scanned(1)

    def test_goes_back_to_where_it_was(self):
        self.older()

    def test_goes_where_its_tags_say_when_the_log_no_longer_knows(self):
        self.older("Abgelegt")

    def test_goes_back_also_when_it_was_begun_anew(self):
        """"Try again" read the source again there, and that was long gone."""
        self.older(status="failed", stage="prepare", m4b=None)


class TwoCopies(Case):
    """One book as MP3 in two folders, both converted: each names the other as the one that stays."""

    def prepare(self, lib: str) -> None:
        for i, folder in enumerate(("Doppelt", "Doppelt (alt)")):
            tone(os.path.join(lib, AUTHOR, folder, "01.mp3"), 1.0 + i / 10,
                 {"album": "Doppelt", "album_artist": AUTHOR, "artist": AUTHOR})

    def discard_both(self, mode: str) -> None:
        self.scanned(2)
        self.admin.call("PUT", "/api/settings", {"ab_library_originals": mode})
        paths = [f"{AUTHOR}/Doppelt", f"{AUTHOR}/Doppelt (alt)"]
        self.admin.call("POST", "/api/library/convert", {"items": [{"path": p} for p in paths]})

        def waiting():
            jobs = [j for j in self.admin.get("/api/audiobooks")["jobs"] if j["status"] == "review" and j["duplicate"]]
            return jobs if len(jobs) == 2 else None
        jobs = self.admin.wait(waiting, 90, what="both ask")
        self.assertEqual(sorted(j["duplicate"]["path"] for j in jobs), sorted(paths))
        answers = [self.admin.call("POST", f'/api/audiobooks/{j["id"]}/duplicate', {"action": "discard"}, expect=None)
                   for j in jobs]
        self.assertEqual([a[0] for a in answers], [200, 400], answers)
        self.assertIn("nicht mehr in der Bibliothek", answers[1][1]["error"])
        last = self.job_by_id(jobs[1]["id"], until=("done", "failed", "cancelled"))
        self.assertEqual(last["status"], "done", last)
        self.assertEqual(sum(inventory(self.s.library).values()), 1, "one copy stays in the library")
        self.scanned(1)

    def test_deleting(self):
        self.discard_both("delete")

    def test_archiving(self):
        self.discard_both("archive")


class ShareDropsWhileFiling(Case):
    OTHERS = 12

    def test_the_book_waits_for_the_share(self):
        """What is written into the empty mount point is not in the library once the share is back."""
        job = self.filed("Buch")
        url = self.reopen(job)
        self.slow("tagged.m4b")
        self.pick(url, "Anderes")
        self.there()
        away = self.s.library + ".away"
        os.rename(self.s.library, away)
        os.mkdir(self.s.library)
        waiting = self.job_by_id(job["id"], until=("done", "failed", "queued"))
        self.assertEqual((waiting["status"], os.listdir(self.s.library)), ("queued", []), waiting)
        os.rmdir(self.s.library)
        os.rename(away, self.s.library)
        done = self.job_by_id(job["id"], until=("done", "failed"))
        self.assertEqual(done["status"], "done", done)
        self.assertTrue(os.path.isfile(self.path(AUTHOR, "Anderes", "Anderes.m4b")))


class PutBackAgain(Case):
    def test_trying_again_asks_what_it_is(self):
        """The library was away when the book was to go back: with nothing picked it is not filed as "Unbekannt"."""
        job = self.filed("Buch")
        kept = digest(job["dest"])
        url = self.reopen(job)
        away = self.s.library + ".away"
        os.rename(self.s.library, away)
        self.admin.call("POST", url + "/cancel")
        self.assertEqual(self.admin.get(url)["status"], "failed")
        os.rename(away, self.s.library)
        self.assertEqual(self.admin.call("POST", url + "/retry")["status"], "review")
        self.assertEqual(digest(os.path.join(self.s.inbox, ".work", job["id"], "book.m4b")), kept)
        self.admin.call("POST", url + "/cancel")
        self.assertEqual(digest(job["dest"]), kept)

    def test_it_waits_while_another_book_is_filed_at_its_place(self):
        old = self.filed("Buch", seconds=1.0)
        kept = digest(old["dest"])
        url = self.reopen(old)
        self.slow("book.m4b")
        name = f"{AUTHOR} - Buch richtig"
        deliver(self.s.inbox, name, {"01.mp3": {"artist": AUTHOR, "album_artist": AUTHOR, "album": "Buch"}})
        self.admin.wait(lambda: self.job(name, until=("tagging", "done", "failed")), 60, 0.05)
        self.admin.call("POST", url + "/cancel")
        new = self.job(name, until=("done", "failed"))
        self.assertEqual((new["status"], new["dest"]), ("done", old["dest"]), new)
        back = self.admin.get(url)
        self.assertEqual((back["status"], back["dest"]), ("done", self.path(AUTHOR, "Buch (2)", "Buch.m4b")), back)
        self.assertEqual(digest(back["dest"]), kept)
        self.assertNotEqual(digest(new["dest"]), kept)


class ForARequest(Case):
    """Books that came for a request."""

    def request(self, jid: str, status: str) -> int:
        """The job as one that was downloaded for a request."""
        self.s.stop()
        out = []

        def insert(db):
            book = {"title": "Buch", "authors": [AUTHOR]}
            out.append(db.execute(
                "INSERT INTO requests(user_id, book_key, book, status, created, updated, data) VALUES(NULL,?,?,?,?,?,?)",
                ("t:buch", json.dumps(book), status, time.time(), time.time(), json.dumps({"release": f"{AUTHOR} - Buch"}))).lastrowid)
        self.edit(insert)
        self.edit_job(jid, lambda data: data["hints"].update(request_id=out[0]))
        self.start()
        return out[0]

    def test_the_wrong_book_taken_back_costs_no_new_download_of_that_name(self):
        job = self.filed("Buch")
        rid = self.request(job["id"], "available")
        url = self.reopen(job)
        name = f"{AUTHOR} - Buch"
        # (its track order is in doubt: it waits for a look)
        tags = {"artist": AUTHOR, "album_artist": AUTHOR, "album": "Buch"}
        source = deliver(self.s.inbox, name, {"01.mp3": {**tags, "track": "2"}, "02.mp3": {**tags, "track": "1"}})

        def new_job():
            return next((j for j in self.admin.get("/api/audiobooks")["jobs"]
                         if j["name"] == name and j["id"] != job["id"] and j["status"] == "review"), None)
        self.admin.wait(new_job, 60, what="a job of its own for the new download")
        self.admin.call("POST", url + "/wrong-release")
        self.assertTrue(os.path.isfile(os.path.join(source, "01.mp3")), "somebody else's download is gone")
        self.assertEqual(self.admin.get(url)["status"], "review", "it is not known yet what it is")
        self.assertNotEqual(self.admin.get(f"/api/requests/{rid}")["status"], "available", "the request searches on")
        self.admin.call("POST", url + "/cancel")
        self.assertTrue(os.path.isfile(job["dest"]))

    def waiting_import(self) -> tuple[str, str]:
        tags = {"artist": AUTHOR, "album_artist": AUTHOR, "album": "Buch"}
        source = deliver(self.s.inbox, f"{AUTHOR} - Buch", {"01.mp3": {**tags, "track": "2"}, "02.mp3": {**tags, "track": "1"}})
        return self.job(f"{AUTHOR} - Buch")["id"], source

    def test_deleting_the_request_stops_its_import(self):
        for status in ("processing", "downloading"):
            with self.subTest(status):
                jid, source = self.waiting_import()
                rid = self.request(jid, status)
                self.admin.call("DELETE", f"/api/requests/{rid}")
                self.assertEqual(self.admin.get(f"/api/audiobooks/{jid}")["status"], "cancelled")
                self.assertFalse(os.path.exists(source), "the download stays in the inbox")
                self.admin.call("DELETE", f"/api/audiobooks/{jid}")


class MovedMeanwhile(Case):
    def prepare(self, lib: str) -> None:
        tone(os.path.join(lib, "Div", "Doppelt", "Doppelt.m4b"), 1.0,
             {"album": "Doppelt", "album_artist": AUTHOR, "artist": AUTHOR})

    def test_replace_finds_the_book_at_its_new_place(self):
        self.scanned(1)
        old = digest(self.path("Div", "Doppelt", "Doppelt.m4b"))
        name = f"{AUTHOR} - Doppelt"
        deliver(self.s.inbox, name, {"01.mp3": {"artist": AUTHOR, "album_artist": AUTHOR, "album": "Doppelt"}})
        job = self.job(name)
        self.assertEqual((job["status"], job["duplicate"]["path"]), ("review", "Div/Doppelt"), job)
        plan = self.admin.get("/api/library/folders")["items"]
        moved = self.admin.call("POST", "/api/library/folders",
                                {"moves": [{"path": i["path"], "target": i["target"]} for i in plan]})
        self.assertEqual(moved["failed"], [], moved)
        self.assertEqual(self.job(name)["duplicate"]["path"], f"{AUTHOR}/Doppelt")
        self.admin.call("POST", f'/api/audiobooks/{job["id"]}/duplicate', {"action": "replace"})
        done = self.job(name, until=("done", "failed"))
        self.assertEqual((done["status"], done["dest"]), ("done", self.path(AUTHOR, "Doppelt", "Doppelt.m4b")), done)
        self.assertNotIn(old, inventory(self.s.library))
        self.assertIn(old, inventory(os.path.join(self.s.inbox, "_ersetzt")))
        self.scanned(1)


class StillListed(Case):
    def prepare(self, lib: str) -> None:
        tone(os.path.join(lib, AUTHOR, "Buch", "Buch.m4b"), 1.0, {"album": "Buch", "album_artist": AUTHOR, "artist": AUTHOR})

    def test_a_filing_that_fails_takes_no_book_out_of_the_list(self):
        self.scanned(1)
        with open(self.path("Sperre"), "w") as fh:
            fh.write("a file where the author's folder would go")
        job = self.admin.call("POST", "/api/library/correct", {"path": f"{AUTHOR}/Buch"})
        self.job_by_id(job["id"], until=("review",))
        self.pick(f'/api/audiobooks/{job["id"]}', "Neu", "Sperre")
        failed = self.job_by_id(job["id"], until=("done", "failed"))
        self.assertEqual(failed["status"], "failed", failed)
        self.assertTrue(os.path.isfile(self.path(AUTHOR, "Buch", "Buch.m4b")))
        self.assertEqual([b["path"] for b in self.admin.get("/api/library/books?limit=10")["books"]], [f"{AUTHOR}/Buch"])


class DecidedAboutTheBook(Case):
    """"Passt so" is about a book, not about its folder."""

    def settled(self, path: str):
        books = {b["path"]: b for b in self.admin.get("/api/library/books?limit=50")["books"]}
        self.assertIn(path, books)
        return books[path].get("settled")

    def settle(self, path: str) -> None:
        self.admin.call("POST", "/api/library/settle", {"paths": [path], "undo": False, "task": "match"})
        self.assertIs(self.settled(path), True)

    def test_it_goes_with_the_book_that_is_taken_back(self):
        place = f"{AUTHOR}/Buch"
        wrong = self.filed("Buch", seconds=1.0)
        self.settle(place)
        url = self.reopen(wrong)
        self.admin.call("POST", url + "/cancel")
        self.assertIs(self.settled(place), True, "back at its place it is decided as before")
        url = self.reopen(wrong)
        self.filed("Buch", f"{AUTHOR} - Buch richtig", seconds=2.0)
        self.assertFalse(self.settled(place), "nobody has looked at this one")
        self.settle(place)
        self.pick(url, "Anderes")
        self.job_by_id(wrong["id"], until=("done",))
        self.assertIs(self.settled(f"{AUTHOR}/Anderes"), True)
        self.assertIs(self.settled(place), True, "the decision about the other book is gone")


if __name__ == "__main__":
    unittest.main()
