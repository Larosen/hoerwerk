"""Own data typed in for a book ("Selbst eintragen"), the pictures of jobs, and a library that is away. Black-box."""
from __future__ import annotations

import json
import os
import subprocess
import unittest

from harness import tone
from test_files import FilesTest

AUTHOR = "Dora Autorin"


def picture(path: str, colour: str) -> bytes:
    subprocess.run(["ffmpeg", "-nostdin", "-v", "error", "-y", "-f", "lavfi", "-i", f"color={colour}:s=400x400", "-frames:v", "1", path],
                   check=True)
    with open(path, "rb") as fh:
        return fh.read()


class OwnData(FilesTest):
    """"Ohne Vorlage werden leere Felder aus den Tags der Dateien übernommen": what the form does not show is not lost."""

    TAGS = {"artist": AUTHOR, "album_artist": AUTHOR, "date": "2011", "genre": "Krimi"}

    def prepare(self, lib: str) -> None:
        tone(os.path.join(lib, AUTHOR, "Die Reihe", "02 - Fertig", "Fertig.m4b"), 1.0, {**self.TAGS, "album": "Fertig"})
        for i in (1, 2):
            tone(os.path.join(lib, AUTHOR, "Stücke", f"{i:02}.mp3"), 1.0, {**self.TAGS, "album": "Stücke", "title": f"Teil {i}"})

    def correct(self, path: str, **typed) -> tuple[dict, dict]:
        """Corrects a book by hand; the job and what stands in its metadata.json then."""
        job = self.admin.call("POST", "/api/library/correct", {"path": path})
        job = self.job_by_id(job["id"], until=("review",))
        self.admin.call("POST", f'/api/audiobooks/{job["id"]}/manual', {
            "title": os.path.basename(path).split(" - ")[-1], "authors": AUTHOR, "narrators": "", "release_date": "", "genres": "",
            "publisher": "", "language": "", "description": "", "base_id": "", **typed})
        done = self.job_by_id(job["id"], until=("done", "failed"))
        self.assertEqual(done["status"], "done", done)
        with open(os.path.join(os.path.dirname(done["dest"]), "metadata.json"), encoding="utf-8") as fh:
            return done, json.load(fh)

    def test_year_and_genre_of_the_files_stay(self):
        self.scanned(2)
        for path in (f"{AUTHOR}/Die Reihe/02 - Fertig", f"{AUTHOR}/Stücke"):
            with self.subTest(path):
                _, meta = self.correct(path)
                self.assertEqual((meta["publishedYear"], meta["genres"]), ("2011", ["Krimi"]), meta)

    def test_a_book_filed_by_its_tags_keeps_them_too(self):
        tmp = os.path.join(self.s.dir, ".incoming", "x")
        tone(os.path.join(tmp, "01.mp3"), 1.0, {**self.TAGS, "album": "Neu", "genre": "Hörbuch; Krimi", "date": "2011-05-03"})
        os.rename(tmp, os.path.join(self.s.inbox, f"{AUTHOR} - Neu"))
        self.s.scan_now()
        done = self.job(f"{AUTHOR} - Neu")
        self.assertEqual(done["status"], "done", done)
        with open(os.path.join(os.path.dirname(done["dest"]), "metadata.json"), encoding="utf-8") as fh:
            meta = json.load(fh)
        self.assertEqual((meta["publishedYear"], meta["genres"]), ("2011", ["Krimi"]), meta)

    def test_what_is_typed_wins_and_an_emptied_series_stays_empty(self):
        self.scanned(2)
        self.assertEqual(self.correct(f"{AUTHOR}/Stücke", release_date="2020", genres="Drama")[1]["publishedYear"], "2020")
        job, meta = self.correct(f"{AUTHOR}/Die Reihe/02 - Fertig", series=None, series_position="")
        self.assertEqual((job["match"].get("series"), meta["series"]), (None, []), meta)

    def test_a_series_field_left_empty_is_taken_from_the_tags(self):
        self.scanned(2)
        path = f"{AUTHOR}/Die Reihe/02 - Fertig"
        self.correct(path, series="Die Reihe", series_position="2")
        self.assertEqual(self.correct(path, series="", series_position="")[1]["series"], ["Die Reihe #2"])


class Pictures(FilesTest):
    def prepare(self, lib: str) -> None:
        folder = os.path.join(lib, AUTHOR, "Buch")
        tone(os.path.join(folder, "Buch.m4b"), 1.0, {"artist": AUTHOR, "album_artist": AUTHOR, "album": "Buch"})
        self.cover = picture(os.path.join(folder, "cover.jpg"), "red")

    def test_the_picture_of_a_job_outlives_its_work_folder(self):
        self.scanned(1)
        for end in ("cancelled", "done"):
            job = self.admin.call("POST", "/api/library/correct", {"path": f"{AUTHOR}/Buch"})
            url = f'/api/audiobooks/{job["id"]}'
            self.job_by_id(job["id"], until=("review",))
            if end == "done":
                self.admin.call("POST", url + "/manual", {"title": "Buch", "authors": AUTHOR, "keep_cover": True})
            else:
                self.admin.call("POST", url + "/cancel")
            self.job_by_id(job["id"], until=(end,))
            self.assertFalse(os.path.exists(os.path.join(self.s.inbox, ".work", job["id"])))
            status, headers, body = self.s.request("GET", url + "/cover", cookie=self.admin.cookie)
            self.assertEqual((status, headers.get("content-type")), (200, "image/jpeg"), end)
            self.assertGreater(len(body), 300)


class Away(FilesTest):
    def prepare(self, lib: str) -> None:
        tone(os.path.join(lib, "Div", "Buch", "Buch.m4b"), 1.0, {"artist": AUTHOR, "album_artist": AUTHOR, "album": "Buch"})

    def test_nothing_is_said_to_be_gone_while_the_library_is_away(self):
        self.scanned(1)
        plan = [{"path": i["path"], "target": i["target"]} for i in self.admin.get("/api/library/folders")["items"]]
        self.assertEqual(len(plan), 1)
        away = self.s.library + ".away"
        os.rename(self.s.library, away)
        for method, path, body, code in (("POST", "/api/library/folders", {"moves": plan}, 503),
                                         ("DELETE", "/api/library/book?path=Div/Buch", None, 400)):
            status, answer = self.admin.call(method, path, body, expect=None)
            self.assertEqual((status, "nicht erreichbar" in answer.get("error", "")), (code, True), answer)
        os.rename(away, self.s.library)
        self.assertEqual(len(self.admin.call("POST", "/api/library/folders", {"moves": plan})["moved"]), 1)


if __name__ == "__main__":
    unittest.main()
