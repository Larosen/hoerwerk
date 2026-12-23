"""The statistics page answers at once: sizes come from the library index instead of a walk over every folder, and a
media server that takes the connection and then says nothing is waited for once, not once per account."""
from __future__ import annotations

import glob
import http.server
import json
import os
import socket
import sqlite3
import threading
import time
import unittest

from harness import ADMIN, Client, Server, deliver, tone

FAMILY = {"name": "eva", "password": "Familie-Tisch-Kaffee-3"}


def request_row(server: Server, user_id, path: str, title: str) -> None:
    """A fulfilled request, as the request flow leaves it."""
    with sqlite3.connect(os.path.join(server.config, "hoerwerk.db"), timeout=10) as c:
        c.execute("INSERT INTO requests(user_id, book_key, book, status, created, updated, data) VALUES(?,?,?,?,?,?,?)",
                  (user_id, title, json.dumps({"title": title, "authors": ["Sina Summe"], "runtime_min": 60}), "available",
                   time.time() - 100, time.time(), json.dumps({"path": path})))


class StatsCase(unittest.TestCase):
    env: dict = {}

    def setUp(self):
        self.server = s = Server(env=self.env)
        self.addCleanup(s.cleanup)
        self.before_start()
        s.start()
        self.admin = Client(s, ADMIN["name"], ADMIN["password"])
        self.admin.call("POST", "/api/users", {**FAMILY, "role": "user"})
        users = {u["name"]: u["id"] for u in self.admin.get("/api/users")["users"]}
        self.uid, self.eva = users[ADMIN["name"]], users[FAMILY["name"]]

    def before_start(self):
        pass

    def bytes(self) -> int:
        return self.admin.get("/api/stats?period=all")["total"]["bytes"]


class Sizes(StatsCase):
    def before_start(self):
        self.folder = os.path.join(self.server.library, "Sina Summe", "Altbestand")
        self.file = os.path.join(self.folder, "01.mp3")
        tone(self.file, 1.0, {"album": "Altbestand", "artist": "Sina Summe"})

    def ready(self):
        self.admin.wait(lambda: self.admin.get("/api/library")["last_scan"], what="first scan")

    def test_the_size_is_known_without_looking_at_the_folder_again(self):
        self.ready()
        request_row(self.server, self.uid, self.folder, "Altbestand")
        size = os.path.getsize(self.file)
        away = os.path.join(self.server.dir, "weg.mp3")
        os.rename(self.file, away)                             # no scan since: the page does not go to the disk
        self.assertEqual(self.bytes(), size)
        os.rename(away, self.file)
        self.server.stop()
        self.server.start()
        self.admin = Client(self.server, ADMIN["name"], ADMIN["password"])
        self.assertEqual(self.bytes(), size)

    def test_right_after_filing(self):
        self.ready()
        deliver(self.server.inbox, "Sina Summe - Neuzugang", {"01.mp3": {"album": "Neuzugang", "artist": "Sina Summe"}})
        job = self.admin.wait(lambda: next((j for j in self.admin.get("/api/audiobooks")["jobs"] if j["status"] == "done"), None),
                              what="filing")
        request_row(self.server, self.uid, os.path.dirname(job["dest"]), "Neuzugang")
        size = os.path.getsize(job["dest"])
        os.rename(job["dest"], os.path.join(self.server.dir, "weg.m4b"))
        self.assertEqual(self.bytes(), size)

    def test_a_deleted_account_is_not_counted_as_an_account(self):
        request_row(self.server, None, self.folder, "Altbestand")
        eva = Client(self.server, FAMILY["name"], FAMILY["password"])
        self.assertEqual(eva.get("/api/stats?period=all")["accounts"], 2)


class MediaServers:
    """Audiobookshelf and Plex in one local server; `broken` paths answer 500."""

    def __init__(self):
        self.broken: set = set()
        self.silent = False
        fake = self

        class Handler(http.server.BaseHTTPRequestHandler):
            def log_message(self, *a):
                pass

            def do_GET(self):
                if fake.silent:
                    time.sleep(60)
                    return
                path = self.path.split("?")[0]
                out = {}
                if path == "/api/users":
                    out = {"users": [{"id": i, "username": i} for i in ("a", "b", "abs-test")]}
                elif path == "/accounts":
                    out = {"MediaContainer": {"Account": [{"id": 5, "name": "Testprofil"}]}}
                elif path == "/status/sessions/history/all":
                    out = {"MediaContainer": {"Metadata": [
                        {"ratingKey": "11", "title": "Kapitel 1", "parentTitle": "Buch", "viewedAt": int(time.time())}]}}
                elif path == "/library/metadata/11":
                    out = {"MediaContainer": {"Metadata": [{"duration": 3_600_000}]}}
                elif path == "/api/users/abs-test":
                    out = {"mediaProgress": [{"displayTitle": "Buch", "progress": 0.5, "lastUpdate": time.time() * 1000}]}
                body = json.dumps(out).encode()
                self.send_response(500 if path in fake.broken else 200)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(body)))
                self.end_headers()
                self.wfile.write(body)

        self.server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self.url = f"http://127.0.0.1:{self.server.server_address[1]}"
        threading.Thread(target=self.server.serve_forever, daemon=True).start()

    def close(self):
        self.server.shutdown()


class Silent(StatsCase):
    def test_a_silent_media_server_is_waited_for_once(self):
        fake = MediaServers()
        self.addCleanup(fake.close)
        self.admin.call("PUT", "/api/sources", {"abs": {"url": fake.url, "token": "geheim", "library": "lib"}})
        for uid, target in ((self.uid, "a"), (self.eva, "b")):
            self.admin.call("PUT", "/api/listening/link", {"kind": "abs", "user_id": uid, "target_id": target})
        fake.silent = True                                      # takes connections, never answers
        start = time.time()
        first = self.admin.get("/api/stats?period=all")
        self.assertLess(time.time() - start, 25)
        self.assertTrue(first["listen_errors"], first)
        start = time.time()
        second = self.admin.get("/api/stats?period=all")
        self.assertLess(time.time() - start, 3)
        self.assertTrue(second["listen_errors"], second)


class History(StatsCase):
    env = {"LISTEN_CACHE_SECONDS": "0"}                        # every look asks again

    def link(self, kind: str, target: str, config: dict):
        self.fake = MediaServers()
        self.addCleanup(self.fake.close)
        self.admin.call("PUT", "/api/sources", {kind: {"url": self.fake.url, "token": "geheim", **config}})
        self.admin.call("PUT", "/api/listening/link", {"kind": kind, "user_id": self.uid, "target_id": target})

    def recent(self) -> dict:
        return self.admin.get("/api/me/listening")["recent"]

    def test_a_source_that_fails_shows_what_was_known_with_its_date(self):
        self.link("abs", "abs-test", {"library": ""})
        self.assertEqual((self.recent()["books"], self.recent()["errors"]), (1, []))
        self.fake.broken.add("/api/users/abs-test")
        known = self.recent()
        self.assertEqual(known["books"], 1, known)
        self.assertRegex(" ".join(known["errors"]), r"Stand vom \d\d\.\d\d\.\d{4}, \d\d:\d\d")

    def test_a_track_length_that_could_not_be_read_is_asked_again(self):
        self.link("plex", "5", {"section": "7"})
        self.fake.broken.add("/library/metadata/11")
        self.assertEqual(self.recent()["seconds"], 0)
        self.fake.broken.clear()
        self.assertEqual(self.recent()["seconds"], 3600)


if __name__ == "__main__":
    unittest.main()
