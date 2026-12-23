"""Covers for lists, shelf and detail view come small (`?w=300` / `?w=600`), made by the server and kept in its
config folder; the address with the current version may be kept by the browser for good. Black-box like
test_contract.py. Found in a big library: a page of 100 books loaded some 40 MB of pictures shown 135 px wide."""
from __future__ import annotations

import os
import struct
import subprocess
import threading
import unittest
import zlib

from harness import ADMIN, Client, Server, quote

OWN = {"X-Requested-With": "Hoerwerk"}


def picture(path: str, size: str = "3000x3000") -> bytes:
    """A busy picture (hard to compress) as JPEG or PNG, by the file name."""
    os.makedirs(os.path.dirname(path), exist_ok=True)
    subprocess.run(["ffmpeg", "-nostdin", "-v", "error", "-y", "-f", "lavfi", "-i", f"mandelbrot=s={size}", "-frames:v", "1", path],
                   check=True)
    with open(path, "rb") as fh:
        return fh.read()


def m4b(path: str, title: str, cover: str = "") -> None:
    os.makedirs(os.path.dirname(path), exist_ok=True)
    pic = ["-i", cover, "-map", "0:a", "-map", "1:v", "-c:v", "copy", "-disposition:v", "attached_pic"] if cover else []
    subprocess.run(["ffmpeg", "-nostdin", "-v", "error", "-y", "-f", "lavfi", "-i", "sine=f=440:d=1", *pic, "-c:a", "aac",
                    "-metadata", f"album={title}", "-metadata", "artist=Cora Cover", "-f", "mp4", path], check=True)


def chunk(kind: bytes, data: bytes) -> bytes:
    return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data) & 0xFFFFFFFF)


def png(width: int, height: int, pixel: bytes, color_type: int = 2, rows: int = -1) -> bytes:
    raw = (b"\x00" + pixel * width) * (height if rows < 0 else rows)
    head = struct.pack(">IIBBBBB", width, height, 8, color_type, 0, 0, 0)
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", head) + chunk(b"IDAT", zlib.compress(raw)) + chunk(b"IEND", b"")


def turned(jpeg: bytes) -> bytes:
    """The same JPEG with the EXIF note "show me turned by 90 degrees" (orientation 6), as phones write it."""
    tiff = b"MM\x00*" + struct.pack(">IH", 8, 1) + struct.pack(">HHIHH", 0x0112, 3, 1, 6, 0) + struct.pack(">I", 0)
    exif = b"Exif\x00\x00" + tiff
    return jpeg[:2] + b"\xff\xe1" + struct.pack(">H", len(exif) + 2) + exif + jpeg[2:]


def size_of(data: bytes) -> tuple:
    """(width, height) from the header of a PNG or JPEG."""
    if data.startswith(b"\x89PNG"):
        return struct.unpack(">II", data[16:24])
    i = 2
    while i < len(data):
        marker, length = data[i + 1], struct.unpack(">H", data[i + 2:i + 4])[0]
        if 0xC0 <= marker <= 0xCF and marker not in (0xC4, 0xC8, 0xCC):
            h, w = struct.unpack(">HH", data[i + 5:i + 9])
            return w, h
        i += 2 + length
    raise ValueError("no size found")


def number(x: float) -> str:
    return str(int(x)) if x == int(x) else repr(x)          # as the page writes it


class Covers(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.server = s = Server()
        cls.pictures = {}
        for name, file, size in [("Png", "cover.png", "3000x3000"), ("Jpeg", "cover.jpg", "3000x3000"),
                                 ("Ersetzt", "cover.png", "900x900"), ("Klein", "cover.jpg", "120x100"),
                                 ("Gedreht", "cover.jpg", "1200x800")]:
            folder = os.path.join(s.library, "Cora Cover", name)
            m4b(os.path.join(folder, f"{name}.m4b"), name)
            cls.pictures[name] = picture(os.path.join(folder, file), size)
        cls.write("Gedreht", "cover.jpg", turned(cls.pictures["Gedreht"]))
        for name, file, data in [
            ("Kaputt", "cover.jpg", b"\xff\xd8\xff\xe0" + b"kein Bild" * 200),
            # a small file whose header promises 900 million pixels
            ("Riesig", "cover.png", png(30000, 30000, b"\x40\x80\xc0", rows=1)),
            ("Durchsichtig", "cover.png", png(800, 800, b"\x00\x00\x00\x00", color_type=6)),
        ]:
            m4b(os.path.join(s.library, "Cora Cover", name, f"{name}.m4b"), name)
            cls.write(name, file, data)
        inside = os.path.join(s.dir, "inside.jpg")
        cls.pictures["Innen"] = picture(inside, "1000x1000")
        m4b(os.path.join(s.library, "Cora Cover", "Innen", "Innen.m4b"), "Innen", inside)
        s.start()
        cls.admin = Client(s, **ADMIN)
        cls.admin.wait(lambda: cls.admin.get("/api/library/books")["total"] == 9, what="the library")

    @classmethod
    def write(cls, name: str, file: str, data: bytes) -> None:
        cls.pictures[name] = data
        with open(os.path.join(cls.server.library, "Cora Cover", name, file), "wb") as fh:
            fh.write(data)

    @classmethod
    def tearDownClass(cls):
        cls.server.cleanup()

    # -- helpers ---------------------------------------------------------------
    def address(self, name: str, w=None, version=None) -> str:
        """The address the page uses: path, version (date of the book - version of its picture) and width."""
        book = next(b for b in self.admin.get("/api/library/books?limit=100")["books"] if b["path"] == f"Cora Cover/{name}")
        v = version if version is not None else f"{number(book.get('mtime') or 0)}-{book.get('cover_v') or 0}"
        return f"/api/library/cover?path={quote('Cora Cover/' + name)}&v={quote(v)}" + (f"&w={w}" if w else "")

    def fetch(self, url: str, who=None, **headers):
        return self.server.request("GET", url, headers=headers, cookie=(who or self.admin).cookie)

    # -- tests -----------------------------------------------------------------
    def test_large_pictures_come_small_and_are_kept_for_good(self):
        for name in ("Png", "Jpeg"):
            for w in (300, 600):
                status, head, body = self.fetch(self.address(name, w))
                self.assertEqual(status, 200, (name, w, body[:200]))
                self.assertEqual(size_of(body), (w, w), (name, w))
                self.assertEqual(head["content-type"], "image/jpeg")
                self.assertIn("immutable", head.get("cache-control", ""))
                self.assertIn("max-age=31536000", head["cache-control"])
                self.assertIn("private", head["cache-control"])
                if w == 300:
                    self.assertLess(len(body), 60_000, name)

    def test_without_a_width_the_original_comes_as_before(self):
        status, head, body = self.fetch(self.address("Png"))
        self.assertEqual((status, body), (200, self.pictures["Png"]))
        self.assertEqual(head["content-type"], "image/png")

    def test_other_widths_are_refused_in_words(self):
        for w in ("17", "0", "3000", "abc", "-300", "300.0"):
            status, _, body = self.fetch(self.address("Png") + f"&w={w}")
            self.assertEqual(status, 400, w)
            self.assertIn(b'"error"', body)

    def test_a_small_picture_is_not_enlarged(self):
        status, _, body = self.fetch(self.address("Klein", 300))
        self.assertEqual((status, size_of(body)), (200, (120, 100)))

    def test_a_picture_marked_as_turned_stands_upright(self):
        status, _, body = self.fetch(self.address("Gedreht", 300))
        self.assertEqual((status, size_of(body)), (200, (300, 450)))

    def test_transparency_gets_a_background(self):
        status, head, body = self.fetch(self.address("Durchsichtig", 300))
        self.assertEqual((status, head["content-type"], size_of(body)), (200, "image/jpeg", (300, 300)))

    def test_without_the_current_version_the_browser_asks_again(self):
        for url in (self.address("Jpeg", 300, version="1-1"), "/api/library/cover?path=Cora%20Cover/Jpeg&w=300",
                    "/api/library/cover?path=Cora%20Cover/Jpeg"):
            status, head, _ = self.fetch(url)
            self.assertEqual(status, 200, url)
            self.assertEqual(head.get("cache-control"), "private, no-cache", url)
            self.assertTrue(head.get("etag"), url)

    def test_an_unchanged_picture_is_not_sent_again(self):
        for w in (300, None):
            _, head, _ = self.fetch(self.address("Jpeg", w))
            status, again, body = self.fetch(self.address("Jpeg", w), **{"If-None-Match": head["etag"]})
            self.assertEqual((status, body), (304, b""), w)
            self.assertEqual(again.get("etag"), head["etag"])
        # another width is another picture
        status, _, _ = self.fetch(self.address("Jpeg", 600), **{"If-None-Match": head["etag"]})
        self.assertEqual(status, 200)

    def test_a_replaced_cover_has_a_new_address_and_a_new_picture(self):
        old_url = self.address("Ersetzt", 300)
        _, _, old = self.fetch(old_url)
        new = png(900, 450, b"\x10\xc0\x20")
        status, _, body = self.server.request("PUT", f"/api/library/cover?path={quote('Cora Cover/Ersetzt')}", raw=new,
                                              headers={**OWN, "Content-Type": "application/octet-stream"}, cookie=self.admin.cookie)
        self.assertEqual(status, 200, body)
        self.assertNotEqual(self.address("Ersetzt", 300), old_url)
        status, head, now = self.fetch(self.address("Ersetzt", 300))
        self.assertEqual((status, size_of(now)), (200, (300, 150)))
        self.assertNotEqual(now, old)
        self.assertIn("immutable", head["cache-control"])
        # the old address: the new picture, but never kept for good under a version it is not
        status, head, stale = self.fetch(old_url)
        self.assertEqual((status, stale, head["cache-control"]), (200, now, "private, no-cache"))

    def test_a_broken_picture_is_sent_as_it_is(self):
        status, head, body = self.fetch(self.address("Kaputt", 300))
        self.assertEqual((status, body), (200, self.pictures["Kaputt"]))
        self.assertNotIn("immutable", head["cache-control"])

    def test_a_huge_picture_is_not_unpacked(self):
        def peak() -> int:
            with open(f"/proc/{self.server.proc.pid}/status") as fh:
                return next(int(line.split()[1]) for line in fh if line.startswith("VmPeak:"))
        before = peak()
        status, head, body = self.fetch(self.address("Riesig", 300))
        self.assertEqual((status, body), (200, self.pictures["Riesig"]))
        self.assertNotIn("immutable", head["cache-control"])
        self.assertLess(peak() - before, 500_000, "kB of address space for a picture that must not be unpacked")

    def test_a_picture_inside_the_audio_file_comes_small_too(self):
        status, head, body = self.fetch(self.address("Innen", 300))
        self.assertEqual((status, size_of(body)), (200, (300, 300)))
        # nothing in the address tells for sure that this picture changed: kept for a day, not for good
        self.assertEqual(head["cache-control"], "private, max-age=86400")

    def test_family_accounts_see_the_same_and_strangers_nothing(self):
        self.admin.call("POST", "/api/users", {"name": "familie", "password": "Birke-Sommer-Wolke-7", "role": "user"})
        family = Client(self.server, "familie", "Birke-Sommer-Wolke-7")
        url = self.address("Jpeg", 300)
        self.assertEqual(self.fetch(url, family)[2], self.fetch(url)[2])
        self.assertEqual(self.server.request("GET", url)[0], 401)

    def test_damaged_cache_files_are_made_again(self):
        url = self.address("Png", 300)
        _, _, first = self.fetch(url)
        cache = os.path.join(self.server.config, "thumbs")
        files = os.listdir(cache)
        self.assertTrue(files)
        for damage in (b"", b"\xff\xd8\xff halb"):
            for f in files:
                with open(os.path.join(cache, f), "wb") as fh:
                    fh.write(damage)
            self.assertEqual(self.fetch(url)[2], first)

    def test_many_asking_at_once_get_the_same_picture(self):
        url, answers = self.address("Png", 600, version="x"), []
        asking = [threading.Thread(target=lambda: answers.append(self.fetch(url))) for _ in range(24)]
        for a in asking:
            a.start()
        for a in asking:
            a.join()
        self.assertEqual({a[0] for a in answers}, {200})
        self.assertEqual(len({a[2] for a in answers}), 1)
        self.assertEqual(len(answers), 24)


if __name__ == "__main__":
    unittest.main()
