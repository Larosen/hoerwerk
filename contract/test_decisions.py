"""What a person decided about a book holds: a match chosen by hand is no open question again, "fine as it is" goes
along when the book is filed anew, a series is not silently lost, and nothing decided about a deleted book passes to
another one. Black-box like test_contract.py."""
from __future__ import annotations

import json
import os
import sqlite3
import subprocess
import time
import unittest

from mutagen.mp4 import MP4, MP4FreeForm

from harness import ADMIN, Client, Server, deliver, quote, tone

# no way out (also not with HW_LIVE): a correction looks its book up, and the answer must not depend on a shop
OFFLINE = {"HTTPS_PROXY": "http://127.0.0.1:9", "https_proxy": "http://127.0.0.1:9", "HTTP_PROXY": "http://127.0.0.1:9",
           "http_proxy": "http://127.0.0.1:9", "NO_PROXY": "127.0.0.1,localhost"}


def m4b(path: str, title: str, author: str, asin: str) -> None:
    os.makedirs(os.path.dirname(path), exist_ok=True)
    subprocess.run(["ffmpeg", "-nostdin", "-v", "error", "-y", "-f", "lavfi", "-i", "sine=f=440:d=1", "-c:a", "aac",
                    "-f", "mp4", path], check=True)
    tags = MP4(path)
    tags["\xa9alb"], tags["\xa9ART"] = [title], [author]
    tags["----:com.apple.iTunes:ASIN"] = [MP4FreeForm(asin.encode())]
    tags.save()


class Base(unittest.TestCase):
    env: dict = {}

    @classmethod
    def setUpClass(cls):
        cls.server = Server({**OFFLINE, **cls.env}).start()
        cls.admin = Client(cls.server, **ADMIN)

    @classmethod
    def tearDownClass(cls):
        cls.server.cleanup()

    def job(self, jid: str) -> dict:
        return self.admin.get(f"/api/audiobooks/{jid}")

    def books(self, query: str = "limit=200") -> list[dict]:
        return self.admin.get(f"/api/library/books?{query}")["books"]

    def book(self, path: str) -> dict | None:
        return next((b for b in self.books() if b["path"] == path), None)

    def open_under_match(self) -> list[str]:
        return [b["path"] for b in self.books("issue=match&limit=200")]

    def filed(self, title: str, author: str = "Anna Autorin", parts: int = 2, folder: str = "") -> str:
        deliver(self.server.inbox, folder or f"{author} - {title}",
                {f"{i + 1:02d}.mp3": {"artist": author, "album": title, "title": f"Teil {i}"} for i in range(parts)})
        path = f"{author}/{title}"
        self.admin.wait(lambda: self.book(path), what=path)
        return path

    def correct(self, path: str) -> str:
        jid = self.admin.call("POST", "/api/library/correct", {"path": path})["id"]
        self.admin.wait(lambda: self.job(jid)["status"] == "review", what="the review")
        return jid

    def done(self, jid: str) -> dict:
        self.admin.wait(lambda: self.job(jid)["status"] in ("done", "failed"), what="the filing")
        job = self.job(jid)
        self.assertEqual(job["status"], "done", job.get("error"))
        return job

    def manual(self, path: str, title: str, **data) -> dict:
        jid = self.correct(path)
        self.admin.call("POST", f"/api/audiobooks/{jid}/manual",
                        {"title": title, "authors": ["Anna Autorin"], "narrators": ["Nina Leserin"],
                         "release_date": "2020", **data})
        return self.done(jid)

    def settle(self, path: str, task: str) -> None:
        self.admin.call("POST", "/api/library/settle", {"paths": [path], "undo": False, "task": task})

    def restart(self, change) -> None:
        """Stop the server, change its database, start it again."""
        self.server.stop()
        con = sqlite3.connect(os.path.join(self.server.config, "hoerwerk.db"))
        change(con)
        con.commit()
        con.close()
        self.server.start()
        type(self).admin = Client(self.server, **ADMIN)


def edit_job(con: sqlite3.Connection, jid: str, change) -> None:
    data = json.loads(con.execute("SELECT data FROM jobs WHERE id=?", (jid,)).fetchone()[0])
    change(data)
    con.execute("UPDATE jobs SET data=?, status=? WHERE id=?", (json.dumps(data), data["status"], jid))


class DecidedByHand(Base):
    """What an admin chose for a book is no open question any more."""

    def test_a_match_made_by_hand_does_not_come_back(self):
        path = self.filed("Eigene Wahl")
        # no ASIN: nobody has decided anything yet (looked at right after filing)
        self.admin.wait(lambda: path in self.open_under_match(), what="the open question")
        self.manual(path, "Eigene Wahl")
        self.assertNotIn(path, self.open_under_match())

    def test_fine_as_it_is_goes_along_to_the_new_folder(self):
        path = self.filed("Passt So")
        self.settle(path, "folders")
        self.settle(path, "match")
        self.assertNotIn(path, self.open_under_match())
        self.manual(path, "Passt So Neu")
        self.assertNotIn("Anna Autorin/Passt So Neu", self.open_under_match())
        self.assertTrue(self.book("Anna Autorin/Passt So Neu")["settled"])

    def test_by_hand_is_not_kept_when_the_book_is_taken_up_anew(self):
        path = self.filed("Nochmal Erkannt")
        jid = self.manual(path, "Nochmal Erkannt")["id"]
        self.assertTrue(self.job(jid).get("by_hand"))
        self.admin.call("POST", f"/api/audiobooks/{jid}/reopen", {})
        self.assertFalse(self.job(jid).get("by_hand"), "a later match is not a decision by itself")
        self.admin.call("POST", f"/api/audiobooks/{jid}/cancel", {})

    def test_a_restart_while_filing_keeps_the_decision_and_the_entry(self):
        path = self.filed("Stromausfall")
        jid = self.manual(path, "Stromausfall")["id"]
        dest = self.job(jid)["dest"]

        def cut_off(con):
            # the state a crash leaves once the M4B lies in the library and nothing after it was done
            def change(data):
                data.update(status="tagging", stage="finish", dest=None,
                            m4b=os.path.join(self.server.dir, "weg", "book.m4b"),
                            filing={"parked": [], "folder": os.path.dirname(dest), "file": os.path.basename(dest),
                                    "size": os.path.getsize(dest),
                                    "after": {"book": data["match"], "added": 1234567.0}})
            edit_job(con, jid, change)
            con.execute("DELETE FROM kv WHERE key IN ('library_settled', 'library_check', ?)", ("origin:" + path,))
        self.restart(cut_off)
        self.done(jid)
        self.assertNotIn(path, self.open_under_match())
        self.assertTrue(self.book(path)["settled"])
        self.restart(lambda con: self.assertTrue(
            con.execute("SELECT 1 FROM kv WHERE key=?", ("origin:" + path,)).fetchone(), "where it came from"))
        self.restart(lambda con: self.assertEqual(
            json.loads(con.execute("SELECT value FROM kv WHERE key='library_added'").fetchone()[0])[path], 1234567.0))


class TakenOut(Base):
    """A book Hörwerk takes out of the library takes what was decided about it along: the next one at its path is
    another book."""

    def test_deleted(self):
        path = self.filed("Weg Damit")
        self.settle(path, "match")
        self.assertNotIn(path, self.open_under_match())
        self.admin.call("DELETE", f"/api/library/book?path={quote(path)}")
        self.filed("Weg Damit", folder="Anna Autorin - Weg Damit (neu)", parts=3)
        self.admin.wait(lambda: path in self.open_under_match(), 10, what="the open question of the new book")

    def test_replaced_by_a_duplicate(self):
        path = self.filed("Ersetzt Mich")
        self.settle(path, "match")
        deliver(self.server.inbox, "Anna Autorin - Ersetzt Mich (neu)",
                {f"{i:02d}.mp3": {"artist": "Anna Autorin", "album": "Ersetzt Mich"} for i in range(1, 4)})

        def waiting():
            return next((j for j in self.admin.get("/api/audiobooks")["jobs"]
                         if j["name"] == "Anna Autorin - Ersetzt Mich (neu)" and j["status"] == "review"), None)
        jid = self.admin.wait(waiting, what="the duplicate")["id"]
        self.admin.call("POST", f"/api/audiobooks/{jid}/duplicate", {"action": "replace"})
        self.done(jid)
        self.assertIn(path, self.open_under_match())


class SeriesKept(Base):
    """A correction does not lose the series and volume unless the person wants that."""

    @staticmethod
    def series(title: str) -> str:
        return f"Die Reihe {title.split()[-1]}"    # (one each: two volume 3 of one series are a duplicate)

    def of_a_series(self, title: str) -> tuple[str, str]:
        """A book filed as volume 3 of „Die Reihe“, taken up for a correction; a hit without a series waits for it."""
        path = self.filed(title)
        self.manual(path, title, series=self.series(title), series_position="3")
        path = self.admin.wait(lambda: next((b["path"] for b in self.books() if b["title"] == title), None), what=title)
        self.assertIn(self.series(title), path)
        jid = self.correct(path)
        hit = {"id": "hit-1", "asin": None, "source": "dnb", "title": title + " neu", "authors": ["Anna Autorin"],
               "narrators": ["Nina Leserin"], "release_date": "2021"}
        self.restart(lambda con: edit_job(con, jid, lambda d: d.update(candidates=[hit])))
        return path, jid

    def test_the_review_card_knows_the_old_series(self):
        _, jid = self.of_a_series("Band Karte")
        job = next(j for j in self.admin.get("/api/audiobooks")["jobs"] if j["id"] == jid)
        self.assertEqual(job["series_before"], {"series": self.series("Band Karte"), "series_position": "3"})
        self.admin.call("POST", f"/api/audiobooks/{jid}/cancel", {})

    def test_kept(self):
        _, jid = self.of_a_series("Band Bleibt")
        self.admin.call("POST", f"/api/audiobooks/{jid}/choose", {"id": "hit-1", "keep_series": True})
        job = self.done(jid)
        book = self.book(os.path.relpath(os.path.dirname(job["dest"]), self.server.library))
        self.assertEqual((book["series"], str(book["series_position"]).lstrip("0")), (self.series("Band Bleibt"), "3"))
        self.assertIn(f"/{self.series('Band Bleibt')}/", job["dest"])

    def test_not_kept(self):
        _, jid = self.of_a_series("Band Geht")
        self.admin.call("POST", f"/api/audiobooks/{jid}/choose", {"id": "hit-1", "keep_series": False})
        job = self.done(jid)
        book = self.book(os.path.relpath(os.path.dirname(job["dest"]), self.server.library))
        self.assertIsNone(book["series"])
        self.assertNotIn("Die Reihe", job["dest"])

    def test_the_ticked_series_wins_over_the_hits_own(self):
        _, jid = self.of_a_series("Band Gewinnt")
        self.restart(lambda con: edit_job(con, jid, lambda d: d["candidates"][0].update(
            series="Andere Reihe", series_position="9", series_asin="B0SERIES99")))
        self.admin.call("POST", f"/api/audiobooks/{jid}/choose", {"id": "hit-1", "keep_series": True})
        job = self.done(jid)
        self.assertEqual((job["match"]["series"], job["match"]["series_position"]), (self.series("Band Gewinnt"), "3"))

    def test_the_tick_must_be_yes_or_no(self):
        _, jid = self.of_a_series("Band Falsch")
        status, body = self.admin.call("POST", f"/api/audiobooks/{jid}/choose", {"id": "hit-1", "keep_series": "ja"},
                                       expect=None)
        self.assertEqual(status, 400, body)
        self.assertEqual(self.job(jid)["status"], "review")
        self.admin.call("POST", f"/api/audiobooks/{jid}/cancel", {})


class SameAsin(Base):
    """Two books with other titles under one ASIN: each finding names the other, and a book found to be matched
    rightly is left alone."""
    env = {"MATCH_MODE": "auto"}
    paths = ["Vera Vorlage/Wanderjahre", "Vera Vorlage/Wanderjahre 2"]

    @classmethod
    def setUpClass(cls):
        cls.server = Server({**OFFLINE, **cls.env})
        for rel in cls.paths:
            title = rel.split("/")[1]
            m4b(os.path.join(cls.server.library, rel, f"{title}.m4b"), title, "Vera Vorlage", "B0CLASHAAA")
        cls.server.start()
        cls.admin = Client(cls.server, **ADMIN)

    def clashes(self) -> dict:
        return {b["path"]: b for b in self.books("issue=match&limit=50") if "asin_shared" in b["findings"]}

    def test_named_and_gone_after_unchanged(self):
        self.admin.wait(lambda: len(self.clashes()) == 2, what="both named")
        found = self.clashes()
        self.assertEqual([o["title"] for o in found[self.paths[0]]["clash"]], ["Wanderjahre 2"])
        self.assertEqual([(o["path"], o["title"]) for o in found[self.paths[1]]["clash"]],
                         [(self.paths[0], "Wanderjahre")])
        plan = self.admin.call("POST", "/api/library/enrich", {"path": self.paths[0], "apply": False}, expect=None)[1]
        if "findings" in plan:  # (the plan needs the shop; with it, it names the other book too)
            self.assertEqual([o["title"] for o in plan["clash"]], ["Wanderjahre 2"])

        # the shop's book under this ASIN is the first one (here: as a request knows it)
        book = {"asin": "B0CLASHAAA", "title": "Wanderjahre", "authors": ["Vera Vorlage"], "narrators": []}
        self.restart(lambda con: con.execute(
            "INSERT INTO requests(user_id, book_key, book, status, created, updated, data) VALUES(NULL,?,?,?,?,?,'{}')",
            ("asin:B0CLASHAAA", json.dumps(book), "searching", time.time(), time.time())))
        jid = self.correct(self.paths[0])
        self.admin.call("POST", "/api/audiobooks/rematch", {})
        job = self.done(jid)
        self.assertIn("Unverändert", job["message"])
        self.assertEqual(sorted(self.clashes()), [self.paths[1]])


class SeriesInBulk(Base):
    """"Neu zuordnen" for several books takes sure hits by itself – not one that would drop the book's series."""
    env = {"MATCH_MODE": "auto"}
    path = "Vera Vorlage/Die Fernreihe/02 - Ostwind"
    loose = "Vera Vorlage/Die Fernreihe/03 - Westwind"

    @classmethod
    def setUpClass(cls):
        cls.server = Server({**OFFLINE, **cls.env})
        m4b(os.path.join(cls.server.library, cls.path, "Ostwind.m4b"), "Ostwind", "Vera Vorlage", "B0FERNALT1")
        for i in range(2):
            tone(os.path.join(cls.server.library, cls.loose, f"{i + 1:02d}.mp3"),
                 tags={"artist": "Vera Vorlage", "album": "Westwind", "title": f"Teil {i + 1}"})
        cls.server.start()
        cls.admin = Client(cls.server, **ADMIN)

    def sure_hit(self, asin: str, title: str, path: str) -> None:
        """Somebody asked for the book: with that the match is sure, and it names no series."""
        self.admin.wait(lambda: self.book(path), what="the library")
        book = {"asin": asin, "title": title, "authors": ["Vera Vorlage"], "narrators": []}
        self.restart(lambda con: con.execute(
            "INSERT INTO requests(user_id, book_key, book, status, created, updated, data) VALUES(NULL,?,?,?,?,?,'{}')",
            (f"asin:{asin}", json.dumps(book), "searching", time.time(), time.time())))

    def test_a_converted_book_stays_in_its_series(self):
        self.sure_hit("B0FERNNEU2", "Westwind", self.loose)
        self.admin.call("POST", "/api/library/convert", {"items": [{"path": self.loose}]})
        done = self.admin.wait(lambda: next((b for b in self.books() if b["title"] == "Westwind" and b["format"] == "m4b"), None),
                               what="the converted book")
        self.assertEqual((done["series"], str(done["series_position"]).lstrip("0")), ("Die Fernreihe", "3"), done["path"])

    def test_a_sure_hit_without_a_series_waits_for_a_person(self):
        self.sure_hit("B0FERNNEU1", "Ostwind", self.path)
        self.admin.call("POST", "/api/library/correct", {"paths": [self.path]})

        def settled_job():
            return next((j for j in self.admin.get("/api/audiobooks")["jobs"]
                         if j["rel"] == self.path and j["status"] in ("review", "done", "failed")), None)
        job = self.admin.wait(settled_job, what="the job")
        self.assertEqual(job["status"], "review", job["message"])
        self.assertIn("keine Reihe", "\n".join(self.job(job["id"])["log"]))
        self.assertIsNotNone(self.book(self.path), "the files stay where they are")


class Covers(Base):
    def test_a_cover_of_a_freshly_filed_book_has_a_version(self):
        """The page keeps a cover for a day by its address (…&v=<date>-<version>). A book filed anew keeps its date, so
        only the version can tell – and it was empty."""
        folder = os.path.join(self.server.dir, "stage", "Cora Cover - Bilderbuch")
        tone(os.path.join(folder, "01.mp3"), tags={"artist": "Cora Cover", "album": "Bilderbuch"})
        subprocess.run(["ffmpeg", "-nostdin", "-v", "error", "-y", "-f", "lavfi", "-i", "color=c=red:s=64x64",
                        "-frames:v", "1", os.path.join(folder, "cover.jpg")], check=True)
        os.rename(folder, os.path.join(self.server.inbox, "Cora Cover - Bilderbuch"))
        self.server.scan_now()
        book = self.admin.wait(lambda: self.book("Cora Cover/Bilderbuch"), what="the book")
        self.assertTrue(book["cover"])
        self.assertTrue(book.get("cover_v"), "a freshly filed book has a cover without a version")


if __name__ == "__main__":
    unittest.main()
