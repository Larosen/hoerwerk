"""Black-box tests for the ways in which audiobook files could be lost (deleting, correcting, cancelling, failing).

The rule all of them check: no audio file disappears without the person having asked for its deletion."""
from __future__ import annotations

import collections
import hashlib
import json
import os
import shutil
import sqlite3
import tempfile
import time
import unittest
import urllib.parse

from harness import ADMIN, Client, Server, deliver, tone

AUDIO = (".mp3", ".m4a", ".m4b", ".flac", ".ogg", ".opus", ".aac")


def inventory(root: str) -> collections.Counter:
    """Every audio file below ``root`` (hidden folders, bins and work folders included) by its content."""
    found: collections.Counter = collections.Counter()
    for base, _, files in os.walk(root):
        if os.path.relpath(base, root).split(os.sep)[0] == ".incoming":
            continue
        for name in files:
            if name.lower().endswith(AUDIO) and not name.startswith("._"):
                with open(os.path.join(base, name), "rb") as fh:
                    found[hashlib.sha256(fh.read()).hexdigest()] += 1
    return found


def digest(path: str) -> str:
    with open(path, "rb") as fh:
        return hashlib.sha256(fh.read()).hexdigest()


class FilesTest(unittest.TestCase):
    ENV: dict = {}

    def prepare(self, lib: str) -> None:
        """Books that are in the library before the server starts."""

    def setUp(self):
        self.s = Server(env=self.ENV)
        self.addCleanup(self.s.cleanup)
        self.prepare(self.s.library)
        self.s.start()
        self.admin = Client(self.s, ADMIN["name"], ADMIN["password"])

    def path(self, *parts: str) -> str:
        return os.path.join(self.s.library, *parts)

    def assertNothingLost(self, before: collections.Counter, asked: tuple = ()) -> None:
        """Every audio file that was there is still somewhere – except those in ``asked`` (digests)."""
        lost = before - inventory(self.s.dir) - collections.Counter(asked)
        self.assertFalse(lost, f"{sum(lost.values())} audio file(s) disappeared")

    def job(self, name: str, until=("done", "failed", "review", "cancelled"), seconds: float = 90) -> dict:
        def find():
            j = next((j for j in self.admin.get("/api/audiobooks")["jobs"] if j["name"] == name), None)
            return j if j and j["status"] in until else None
        return self.admin.wait(find, seconds, what=f"{name} in {until}")

    def job_by_id(self, jid: str, until=("done", "failed", "review", "cancelled"), seconds: float = 90) -> dict:
        def find():
            j = self.admin.get(f"/api/audiobooks/{jid}")
            return j if j["status"] in until else None
        return self.admin.wait(find, seconds, what=f"job in {until}")

    def scanned(self, n: int) -> None:
        self.admin.wait(lambda: self.admin.get("/api/library")["books"] == n, 30, what=f"{n} books read")

    def delete(self, rel: str, expect: int = 200):
        return self.admin.call("DELETE", "/api/library/book?path=" + urllib.parse.quote(rel), expect=expect)


class Mixed(FilesTest):
    """A loose file beside book folders: the folder is a book of its own – but not the books in it."""

    def prepare(self, lib: str) -> None:
        tags = {"artist": "Anna Autorin", "album_artist": "Anna Autorin"}
        tone(os.path.join(lib, "Anna Autorin", "lose.mp3"), 1.0, {**tags, "album": "Lose"})
        tone(os.path.join(lib, "Anna Autorin", "Titel A", "a.mp3"), 1.2, {**tags, "album": "Titel A"})
        tone(os.path.join(lib, "Anna Autorin", "Titel B", "b.mp3"), 1.4, {**tags, "album": "Titel B"})
        tone(os.path.join(lib, "wurzel.mp3"), 1.6, {"album": "Wurzel", "artist": "Bernd Autor"})

    def setUp(self):
        super().setUp()
        self.scanned(4)
        self.loose = digest(self.path("Anna Autorin", "lose.mp3"))
        self.rootfile = digest(self.path("wurzel.mp3"))
        self.before = inventory(self.s.dir)

    def others_stay(self):
        for rel in ("Anna Autorin/Titel A/a.mp3", "Anna Autorin/Titel B/b.mp3"):
            self.assertTrue(os.path.isfile(self.path(rel)), f"{rel} is gone from its place")

    def test_deleting_the_loose_book_keeps_the_others(self):
        self.delete("Anna Autorin")
        self.others_stay()
        self.assertFalse(os.path.exists(self.path("Anna Autorin", "lose.mp3")))
        self.assertTrue(os.path.isfile(self.path("wurzel.mp3")))
        self.assertNothingLost(self.before)  # archived, not deleted
        self.scanned(3)

    def test_deleting_for_good_takes_only_the_loose_file(self):
        self.admin.call("PUT", "/api/settings", {"ab_library_originals": "delete"})
        self.delete("Anna Autorin")
        self.others_stay()
        self.assertNothingLost(self.before, (self.loose,))

    def test_a_folder_that_only_holds_books_is_not_deleted_as_one(self):
        os.remove(self.path("Anna Autorin", "lose.mp3"))
        before = inventory(self.s.dir)
        status, body = self.admin.call("DELETE", "/api/library/book?path=Anna%20Autorin", expect=None)
        self.assertEqual(status, 400, body)
        self.assertTrue(body["error"])
        self.others_stay()
        self.assertNothingLost(before)

    def test_correcting_the_loose_book_takes_only_its_own_files(self):
        job = self.admin.call("POST", "/api/library/correct", {"path": "Anna Autorin"})
        job = self.job_by_id(job["id"], until=("review", "failed"))
        self.assertEqual(job["files"], ["lose.mp3"], job)
        self.admin.call("POST", f'/api/audiobooks/{job["id"]}/manual', {"title": "Lose", "authors": "Anna Autorin"})
        done = self.job_by_id(job["id"], until=("done", "failed"))
        self.assertEqual(done["status"], "done", done)
        self.others_stay()
        self.assertNothingLost(self.before)

    def test_correcting_the_loose_file_in_the_root_takes_only_it(self):
        job = self.admin.call("POST", "/api/library/correct", {"path": "."}, expect=None)
        status, job = job
        if status != 200:  # refusing in words is fine too, losing or moving anything is not
            self.assertTrue(job["error"])
            self.assertNothingLost(self.before)
            return
        job = self.job_by_id(job["id"], until=("review", "failed"))
        self.assertEqual(job["files"], ["wurzel.mp3"], job)
        self.admin.call("POST", f'/api/audiobooks/{job["id"]}/manual', {"title": "Wurzel", "authors": "Bernd Autor"})
        done = self.job_by_id(job["id"], until=("done", "failed"))
        self.assertEqual(done["status"], "done", done)
        self.others_stay()
        self.assertTrue(os.path.isfile(self.path("Anna Autorin", "lose.mp3")))
        self.assertFalse(os.path.exists(self.path("wurzel.mp3")), "the filed book replaces the loose file")
        self.assertNothingLost(self.before)

    def test_deleting_the_root_takes_only_its_loose_file(self):
        status, body = self.admin.call("DELETE", "/api/library/book?path=.", expect=None)
        if status != 200:
            self.assertTrue(body["error"])
        self.others_stay()
        self.assertTrue(os.path.isfile(self.path("Anna Autorin", "lose.mp3")))
        self.assertTrue(os.path.isdir(self.s.library))
        self.assertNothingLost(self.before)

    def test_replacing_the_loose_book_keeps_the_others(self):
        deliver(self.s.inbox, "Anna Autorin - Lose", {"01.mp3": {"artist": "Anna Autorin", "album_artist": "Anna Autorin",
                                                                  "album": "Lose"}})
        job = self.job("Anna Autorin - Lose")
        self.assertEqual(job["status"], "review", job)
        self.assertEqual(job["duplicate"]["path"], "Anna Autorin", job)
        self.admin.call("POST", f'/api/audiobooks/{job["id"]}/duplicate', {"action": "replace"})
        done = self.job("Anna Autorin - Lose", until=("done", "failed"))
        self.assertEqual(done["status"], "done", done)
        self.others_stay()
        self.assertNothingLost(self.before)


class Extras(FilesTest):
    """A book with a folder of extras in it: the extras are a book of their own in the list."""

    def prepare(self, lib: str) -> None:
        tags = {"artist": "Cara Autorin", "album_artist": "Cara Autorin"}
        tone(os.path.join(lib, "Cara Autorin", "Buch", "Buch.mp3"), 1.0, {**tags, "album": "Buch"})
        tone(os.path.join(lib, "Cara Autorin", "Buch", "Bonus", "b.mp3"), 1.2, {**tags, "album": "Bonus"})

    def test_a_correction_stays_in_its_folder_beside_the_extras(self):
        self.scanned(2)
        before = inventory(self.s.dir)
        job = self.admin.call("POST", "/api/library/correct", {"path": "Cara Autorin/Buch"})
        job = self.job_by_id(job["id"], until=("review", "failed"))
        self.assertEqual(job["files"], ["Buch.mp3"], job)
        self.admin.call("POST", f'/api/audiobooks/{job["id"]}/manual', {"title": "Buch", "authors": "Cara Autorin"})
        done = self.job_by_id(job["id"], until=("done", "failed"))
        self.assertEqual(done["dest"], self.path("Cara Autorin", "Buch", "Buch.m4b"), done)
        self.assertTrue(os.path.isfile(self.path("Cara Autorin", "Buch", "Bonus", "b.mp3")))
        self.assertNothingLost(before)


class TakenBack(FilesTest):
    """A filed book taken back ("Korrigieren"): the library's M4B is the only copy – whatever happens to the job,
    it ends up back in the library."""

    def setUp(self):
        super().setUp()
        deliver(self.s.inbox, "Dora Autorin - Zurueck", {
            "01.mp3": {"artist": "Dora Autorin", "album_artist": "Dora Autorin", "album": "Zurueck"}})
        self.filed = self.job("Dora Autorin - Zurueck")
        self.assertEqual(self.filed["status"], "done", self.filed)
        shutil.rmtree(os.path.join(self.s.inbox, "_fertig"))  # the originals are long gone
        self.m4b = self.filed["dest"]
        os.utime(self.m4b, (1_600_000_000, 1_600_000_000))
        self.digest = digest(self.m4b)
        self.before = inventory(self.s.dir)
        self.url = f'/api/audiobooks/{self.filed["id"]}'

    def reopen(self):
        out = self.admin.call("POST", self.url + "/reopen")
        self.assertEqual(out["status"], "review", out)
        self.assertFalse(os.path.exists(self.m4b))

    def assertBack(self):
        self.assertTrue(os.path.isfile(self.m4b), "the book is not back in the library: " + repr(inventory(self.s.dir)))
        self.assertEqual(digest(self.m4b), self.digest)
        self.assertEqual(int(os.path.getmtime(self.m4b)), 1_600_000_000, "it looks newly added")
        self.assertTrue(os.path.isfile(os.path.join(os.path.dirname(self.m4b), "metadata.json")))
        self.scanned(1)
        self.assertNothingLost(self.before)

    def test_cancel_puts_it_back(self):
        self.reopen()
        self.admin.call("POST", self.url + "/cancel")
        self.assertBack()
        self.assertEqual(self.admin.get(self.url)["status"], "done")

    def test_its_own_place_with_a_bonus_track_beside_is_not_taken(self):
        tone(os.path.join(os.path.dirname(self.m4b), "bonus.mp3"), 0.5)
        self.before = inventory(self.s.dir)
        self.reopen()
        self.admin.call("POST", self.url + "/cancel")
        self.assertBack()

    def test_remove_puts_it_back(self):
        self.reopen()
        self.admin.call("DELETE", self.url)
        self.assertBack()

    def test_ignore_puts_it_back_and_ignores_no_download(self):
        self.reopen()
        self.admin.call("POST", self.url + "/ignore", expect=None)
        self.assertBack()
        self.assertFalse(self.admin.get("/api/audiobooks").get("ignored"), "a later download of that name is ignored")

    def test_delete_download_puts_it_back(self):
        self.reopen()
        self.admin.call("POST", self.url + "/delete-source", expect=None)
        self.assertBack()

    def test_a_failed_filing_puts_it_back(self):
        with open(self.path("Sperre"), "w") as fh:
            fh.write("a file where the author's folder would go")
        self.reopen()
        self.admin.call("POST", self.url + "/manual", {"title": "Neu", "authors": "Sperre"})
        job = self.admin.wait(lambda: (j := self.admin.get(self.url))["error"] and j, 60, what="filing fails")
        self.assertTrue(job["error"], job)
        self.assertBack()

    def test_discard_as_a_duplicate_puts_it_back(self):
        self.reopen()
        tone(self.path("Emil Autor", "Anderes", "Anderes.m4b"), 2.0,
             {"album": "Anderes", "album_artist": "Emil Autor", "artist": "Emil Autor"})
        self.admin.call("POST", "/api/library/scan")
        self.scanned(1)
        self.before = inventory(self.s.dir)
        self.admin.call("POST", self.url + "/manual", {"title": "Anderes", "authors": "Emil Autor"})
        self.job_by_id(self.filed["id"], until=("review",))
        self.admin.wait(lambda: self.admin.get(self.url)["duplicate"], 60, what="duplicate")
        self.admin.call("POST", self.url + "/duplicate", {"action": "discard"})
        self.assertTrue(os.path.isfile(self.m4b), "the only copy was discarded")
        self.assertNothingLost(self.before)

    def test_cancel_after_a_restart_puts_it_back(self):
        self.reopen()
        self.s.stop()
        self.s.start()
        self.admin = Client(self.s, ADMIN["name"], ADMIN["password"])
        self.admin.call("POST", self.url + "/cancel")
        self.assertBack()


class Broken(FilesTest):
    """A file that cannot be read, or that is less than it claims: the job fails and says which – it is never left
    out quietly while the originals are cleared away."""

    TAGS = {"artist": "Frida Autorin", "album_artist": "Frida Autorin", "album": "Kaputt", "genre": "Hörbuch"}

    def download(self, name: str, make) -> dict:
        tmp = os.path.join(self.s.dir, ".incoming", name)
        tone(os.path.join(tmp, "01.mp3"), tags=self.TAGS)
        make(tmp)
        self.before = inventory(tmp)
        os.rename(tmp, os.path.join(self.s.inbox, name))
        self.s.scan_now()
        return self.job(name)

    def assertKept(self, job: dict) -> None:
        self.assertEqual(job["status"], "failed", job)
        self.assertFalse(self.before - inventory(self.s.inbox), "originals are gone")
        self.assertFalse([f for _, _, files in os.walk(self.s.library) for f in files if f.endswith(".m4b")])

    def test_an_unreadable_file_fails_the_book(self):
        def junk(tmp):
            with open(os.path.join(tmp, "02.mp3"), "wb") as fh:
                fh.write(os.urandom(4000))
        job = self.download("Frida Autorin - Kaputt", junk)
        self.assertKept(job)
        self.assertIn("02.mp3", job["error"])

    def test_a_cut_off_file_fails_the_book(self):
        def cut(tmp):
            path = os.path.join(tmp, "02.mp3")
            tone(path, 60, self.TAGS)
            os.truncate(path, os.path.getsize(path) // 3)  # its header still promises a minute
        self.assertKept(self.download("Frida Autorin - Kurz", cut))


class Replace(FilesTest):
    """"Replace" that fails: the book that was there stays where it was."""

    def filed(self, name: str, seconds: float) -> dict:
        tmp = os.path.join(self.s.dir, ".incoming", name)
        tone(os.path.join(tmp, "01.mp3"), seconds,
             {"artist": "Gerd Autor", "album_artist": "Gerd Autor", "album": "Ersatz"})
        os.rename(tmp, os.path.join(self.s.inbox, name))
        self.s.scan_now()
        return self.job(name)

    def test_an_error_before_placing_leaves_the_old_book(self):
        old = self.filed("Gerd Autor - Ersatz", 1.0)
        self.assertEqual(old["status"], "done", old)
        kept = digest(old["dest"])
        new = self.filed("Gerd Autor - Ersatz neu", 2.0)
        self.assertEqual(new["status"], "review", new)
        with open(os.path.join(self.s.inbox, ".work", new["id"], "book.m4b"), "wb") as fh:
            fh.write(b"no audiobook any more")  # writing the tags fails
        self.admin.call("POST", f'/api/audiobooks/{new["id"]}/duplicate', {"action": "replace"})
        job = self.job("Gerd Autor - Ersatz neu", until=("done", "failed"))
        self.assertEqual(job["status"], "failed", job)
        self.assertTrue(os.path.isfile(old["dest"]), "the old book is gone from its place: " + repr(
            [os.path.join(b, f) for b, _, fs in os.walk(self.s.library) for f in fs]))
        self.assertEqual(digest(old["dest"]), kept)

    def test_an_old_copy_that_cannot_be_put_away_stays_in_sight(self):
        old = self.filed("Gerd Autor - Ersatz", 1.0)
        kept = digest(old["dest"])
        new = self.filed("Gerd Autor - Ersatz neu", 2.0)
        with open(os.path.join(self.s.inbox, "_ersetzt"), "w") as fh:
            fh.write("a file where the bin would go")
        self.admin.call("POST", f'/api/audiobooks/{new["id"]}/duplicate', {"action": "replace"})
        done = self.job("Gerd Autor - Ersatz neu", until=("done", "failed"))
        self.assertEqual(done["status"], "done", done)
        seen = [os.path.relpath(os.path.join(b, f), self.s.library) for b, _, fs in os.walk(self.s.library) for f in fs
                if f.endswith(".m4b") and digest(os.path.join(b, f)) == kept]
        self.assertTrue(seen, "the old copy is gone")
        self.assertFalse([p for p in seen[0].split(os.sep) if p.startswith(".")], "it is hidden: " + seen[0])


class Occupied(FilesTest):
    """A new book never goes into the folder of a book that is there – whatever its format or layout."""

    def prepare(self, lib: str) -> None:
        tags = {"artist": "Hanna Autorin", "album_artist": "Hanna Autorin", "album": "Ganz anders"}
        tone(os.path.join(lib, "Hanna Autorin", "Scheiben", "CD1", "01.mp3"), 1.0, tags)
        tone(os.path.join(lib, "Hanna Autorin", "Flach", "01.flac"), 1.2, tags)

    def test_a_book_on_discs_or_in_another_format_takes_its_folder(self):
        self.scanned(2)
        before = inventory(self.s.dir)
        for title in ("Scheiben", "Flach"):
            name = f"Hanna Autorin - {title}"
            deliver(self.s.inbox, name, {"01.mp3": {"artist": "Hanna Autorin", "album_artist": "Hanna Autorin",
                                                    "album": title}})
            job = self.job(name)
            if job["status"] == "review":
                self.admin.call("POST", f'/api/audiobooks/{job["id"]}/duplicate', {"action": "keep"})
                job = self.job(name, until=("done", "failed"))
            self.assertEqual(job["status"], "done", job)
            self.assertEqual(job["dest"], self.path("Hanna Autorin", f"{title} (2)", f"{title}.m4b"))
        shutil.rmtree(os.path.join(self.s.inbox, "_fertig"))
        self.assertNothingLost(before)


class Left(FilesTest):
    """The original cannot be cleared away after filing: said at the job, and not imported a second time."""

    def test_an_original_that_stays_is_not_imported_again(self):
        with open(os.path.join(self.s.inbox, "_fertig"), "w") as fh:
            fh.write("a file where the bin would go")
        name = "Ida Autorin - Liegen"
        deliver(self.s.inbox, name, {"01.mp3": {"artist": "Ida Autorin", "album_artist": "Ida Autorin",
                                                "album": "Liegen"}})
        job = self.job(name)
        self.assertEqual(job["status"], "done", job)
        self.assertTrue(os.path.isfile(os.path.join(self.s.inbox, name, "01.mp3")))
        self.assertIn("Original", job["message"])
        for _ in range(2):
            self.s.scan_now()
            time.sleep(2)
        self.admin.call("DELETE", "/api/audiobooks")  # "Remove finished": still remembered
        self.s.stop()
        self.s.start()
        self.admin = Client(self.s, ADMIN["name"], ADMIN["password"])
        for _ in range(2):
            self.s.scan_now()
            time.sleep(2)
        self.assertEqual(self.admin.get("/api/audiobooks")["jobs"], [], "imported again")


class AfterPlacing(FilesTest):
    """Once the book is in the library nothing fails the job any more."""

    def test_metadata_json_that_cannot_be_written_is_a_warning(self):
        os.makedirs(self.path("Jana Autorin", "Danach", "metadata.json"))
        deliver(self.s.inbox, "Jana Autorin - Danach", {"01.mp3": {"artist": "Jana Autorin",
                                                                   "album_artist": "Jana Autorin", "album": "Danach"}})
        job = self.job("Jana Autorin - Danach")
        self.assertEqual(job["status"], "done", job)
        self.assertTrue(os.path.isfile(job["dest"]))
        log = self.admin.get(f'/api/audiobooks/{job["id"]}')["log"]
        self.assertTrue(any("metadata.json" in line for line in log), log)


class ReadAgain(FilesTest):
    """A match chosen before the conversion: the files are read once more, what the person set stays."""

    def test_keeping_the_own_cover_survives_reading_the_files_again(self):
        tags = {"artist": "Kai Autor", "album_artist": "Kai Autor", "album": "Nochmal"}
        deliver(self.s.inbox, "Kai Autor - Nochmal", {"01.mp3": {**tags, "track": "2"}, "02.mp3": {**tags, "track": "1"}})
        job = self.job("Kai Autor - Nochmal")
        self.assertEqual((job["status"], job["stage"]), ("review", "convert"), job)  # the track order is in doubt
        self.admin.call("POST", f'/api/audiobooks/{job["id"]}/manual',
                        {"title": "Nochmal", "authors": "Kai Autor", "keep_cover": True})
        done = self.job("Kai Autor - Nochmal", until=("done", "failed"))
        self.assertEqual(done["status"], "done", done)
        self.assertIs(done["hints"].get("keep_cover"), True, done["hints"])


class Interrupted(FilesTest):
    """Stopped in the middle of filing: what the note says is undone after the start – also when that is stopped
    again, or the share is not there yet."""

    def prepare(self, lib: str) -> None:
        tone(os.path.join(lib, "Lea Autorin", "Buch", "Buch.m4b"), 1.0,
             {"album": "Buch", "album_artist": "Lea Autorin", "artist": "Lea Autorin"})

    def setUp(self):
        super().setUp()
        deliver(self.s.inbox, "Lea Autorin - Buch", {"01.mp3": {"artist": "Lea Autorin", "album_artist": "Lea Autorin",
                                                                "album": "Buch"}})
        self.jid = self.job("Lea Autorin - Buch")["id"]  # waits: "already there"
        self.old = self.path("Lea Autorin", "Buch")
        self.hidden = self.path("Lea Autorin", ".br-alt-x-Buch")
        self.s.stop()

    def note(self, filing: dict) -> None:
        """The job as it was saved when the server stopped while filing."""
        db = sqlite3.connect(os.path.join(self.s.config, "hoerwerk.db"))
        data = json.loads(db.execute("SELECT data FROM jobs WHERE id=?", [self.jid]).fetchone()[0])
        data.update(status="tagging", stage="finish", filing=filing)
        db.execute("UPDATE jobs SET data=?, status='tagging' WHERE id=?", [json.dumps(data), self.jid])
        db.commit()
        db.close()

    def restart(self) -> None:
        self.s.start()
        self.admin = Client(self.s, ADMIN["name"], ADMIN["password"])

    def test_recovering_a_second_time_removes_nothing(self):
        # the first recovery had brought the old M4B back and was stopped before the rest of the old folder
        os.makedirs(self.hidden)
        with open(os.path.join(self.hidden, "desc.txt"), "w") as fh:
            fh.write("the old description")
        before = inventory(self.s.dir)
        self.note({"parked": [[self.hidden, self.old, "in:archive"]], "folder": self.old, "file": "Buch.m4b",
                   "size": 1})
        shutil.rmtree(os.path.join(self.s.inbox, "Lea Autorin - Buch"))
        before = inventory(self.s.library)
        self.restart()
        self.assertEqual(inventory(self.s.library), before, "the restored book was removed again")

    def test_a_share_that_is_not_there_keeps_the_note(self):
        os.makedirs(self.hidden)
        for name in os.listdir(self.old):
            os.rename(os.path.join(self.old, name), os.path.join(self.hidden, name))
        self.note({"parked": [[self.hidden, self.old, "in:archive"]]})
        away = self.s.library + ".away"
        os.rename(self.s.library, away)
        os.mkdir(self.s.library)  # the empty mount point
        self.restart()
        time.sleep(2)
        self.assertEqual(os.listdir(self.s.library), [], "written into the mount point")
        os.rmdir(self.s.library)
        os.rename(away, self.s.library)
        self.admin.wait(lambda: os.path.isfile(os.path.join(self.old, "Buch.m4b")), 40, what="the old book comes back")


class CancelWhileFiling(FilesTest):
    """"Abbrechen" while the book is being filed: what the job says is what happened to the files."""

    def setUp(self):
        self.tools = tempfile.mkdtemp(prefix="hw-slow-")
        self.addCleanup(shutil.rmtree, self.tools, True)
        probe = os.path.join(self.tools, "ffprobe")
        with open(probe, "w") as fh:  # waits while chapters of the file named in "slow" are read
            fh.write(f"""#!/bin/sh
case "$*" in *-show_chapters*) if [ -f {self.tools}/slow ]; then
  case "$*" in *"$(cat {self.tools}/slow)"*) touch {self.tools}/there; sleep 3;; esac
fi;; esac
exec {shutil.which("ffprobe")} "$@"
""")
        os.chmod(probe, 0o755)
        self.ENV = {"FFPROBE": probe, "FFMPEG_SANDBOX": "off"}
        super().setUp()

    def cancel_at(self, part: str) -> dict:
        with open(os.path.join(self.tools, "slow"), "w") as fh:
            fh.write(part)
        name = "Mia Autorin - Halt"
        deliver(self.s.inbox, name, {"01.mp3": {"artist": "Mia Autorin", "album_artist": "Mia Autorin",
                                                "album": "Halt"}})
        jid = self.job(name, until=("tagging", "done", "failed"))["id"]
        self.admin.wait(lambda: os.path.exists(os.path.join(self.tools, "there")), 60, 0.05, what="filing")
        self.admin.call("POST", f"/api/audiobooks/{jid}/cancel")
        return self.job(name, until=("done", "cancelled", "failed"))

    def test_after_the_book_is_in_the_library_the_job_is_done(self):
        job = self.cancel_at(self.s.library)
        self.assertTrue(os.path.isfile(self.path("Mia Autorin", "Halt", "Halt.m4b")))
        self.assertEqual(job["status"], "done", job)

    def test_before_that_nothing_is_filed(self):
        job = self.cancel_at("book.m4b")
        self.assertEqual(job["status"], "cancelled", job)
        self.assertFalse(os.path.exists(self.path("Mia Autorin", "Halt")), "cancelled, and filed all the same")
        self.assertTrue(os.path.isfile(os.path.join(self.s.inbox, "Mia Autorin - Halt", "01.mp3")))


if __name__ == "__main__":
    unittest.main()
