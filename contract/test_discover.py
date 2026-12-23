"""Entdecken and the listening history against the running server."""

import http.server
import json
import os
import threading
import time
import unittest
import urllib.parse

import test_contract
from harness import OWN, FakeMediaServers, quote
from test_contract import ContractTest, age


class Hidden(ContractTest):
    def hidden(self) -> list:
        return self.admin.get("/api/auth/prefs")["hidden"]

    def one(self, asin, hidden=True, expect=200):
        return self.admin.call("POST", "/api/auth/prefs/hidden", {"asin": asin, "hidden": hidden}, expect=expect)

    def test_one_entry_is_added_or_removed(self):
        """Two clicks in a row each send their own book: neither undoes the other. The whole list is still accepted."""
        self.one("B0TEST0001")
        self.assertEqual(self.one(" b0test0002 ")["hidden"], ["B0TEST0001", "B0TEST0002"])
        self.one("B0TEST0001")                                                # again: not twice in the list
        self.assertEqual(sorted(self.hidden()), ["B0TEST0001", "B0TEST0002"])
        self.assertEqual(self.one("B0TEST0001", hidden=False)["hidden"], ["B0TEST0002"])
        self.admin.call("PUT", "/api/auth/prefs", {"hidden": ["B0TEST0009", "nonsense!"]})     # an older page
        self.assertEqual(self.hidden(), ["B0TEST0009"])
        for asin, hidden in (("", True), ("nonsense!", True), (7, True), ("B0TEST0003", "yes")):
            status, data = self.one(asin, hidden, expect=None)
            self.assertEqual((status, data["error"]), (400, "Ungültige Daten"), (asin, hidden))
        self.assertEqual(self.hidden(), ["B0TEST0009"])


class MediaServers:
    """Audiobookshelf and Plex in one local server; notes what is asked."""

    def __init__(self):
        self.calls = []
        fake = self

        class Handler(http.server.BaseHTTPRequestHandler):
            def log_message(self, *a):
                pass

            def do_GET(self):
                url = urllib.parse.urlparse(self.path)
                query = urllib.parse.parse_qs(url.query)
                fake.calls.append(self.path)
                out = {}
                if url.path == "/accounts":
                    out = {"MediaContainer": {"Account": [{"id": 5, "name": "Testprofil"}]}}
                elif url.path == "/status/sessions/history/all":
                    # without a chosen library: whatever was played, films too
                    out = {"MediaContainer": {"Metadata": [
                        {"ratingKey": "11", "title": "Ein Film", "viewedAt": int(time.time())}]}}
                elif url.path == "/api/users":
                    out = {"users": [{"id": "abs-test", "username": "test"}]}
                elif url.path == "/api/users/abs-test":
                    out = {"mediaProgress": [{"libraryItemId": "li0", "progress": 0.5, "lastUpdate": time.time() * 1000}]}
                elif url.path == "/api/libraries/lib-books/items":
                    # as large as a real page of 500 books with their descriptions
                    out = {"results": [] if query.get("page") != ["0"] else [
                        {"id": f"li{n}", "media": {"duration": 60, "metadata": {
                            "title": f"Testbuch {n}", "authorName": "A", "description": "Lang. " * 1000}}}
                        for n in range(500)]}
                body = json.dumps(out).encode()
                self.send_response(200)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(body)))
                self.end_headers()
                self.wfile.write(body)

        self.server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self.url = f"http://127.0.0.1:{self.server.server_address[1]}"
        threading.Thread(target=self.server.serve_forever, daemon=True).start()

    def close(self):
        self.server.shutdown()


class History(ContractTest):
    def setUp(self):
        self.fake = MediaServers()
        self.addCleanup(self.fake.close)
        self.uid = self.admin.get("/api/users")["users"][0]["id"]

    def heard(self, kind, target, sources):
        """The admin's history after linking one account or profile."""
        self.admin.call("PUT", "/api/sources", sources)
        self.addCleanup(self.admin.call, "PUT", "/api/sources", {kind: {"url": ""}})
        self.admin.call("PUT", "/api/listening/link", {"kind": kind, "user_id": self.uid, "target_id": target})
        self.addCleanup(self.admin.call, "PUT", "/api/listening/link", {"kind": kind, "user_id": self.uid, "target_id": ""})
        return self.admin.get("/api/me/listening")["recent"]

    def test_plex_without_a_chosen_library_counts_nothing(self):
        """Without a library Plex answers with films and music too: nothing is taken, and the page says why."""
        recent = self.heard("plex", "5", {"plex": {"url": self.fake.url, "token": "geheim", "section": ""}})
        self.assertEqual((recent["books"], recent["finished"]), (0, 0), recent)
        self.assertEqual(len(recent["errors"]), 1, recent)
        self.assertIn("keine Mediathek gewählt", recent["errors"][0])
        self.assertIn(recent["errors"][0], self.admin.get("/api/stats?period=all")["listen_errors"])
        self.assertFalse([c for c in self.fake.calls if c.startswith("/status/")])

    def test_a_big_audiobookshelf_library_is_read(self):
        recent = self.heard("abs", "abs-test", {"abs": {"url": self.fake.url, "token": "geheim", "library": "lib-books"}})
        self.assertEqual((recent["errors"], recent["books"]), ([], 1), recent)


class PlexTrash(ContractTest):
    TAGS, job, book = test_contract.Processing.TAGS, test_contract.Processing.job, test_contract.Processing.book

    def test_a_refused_trash_does_not_keep_the_dates_back(self):
        """Plex reads the files, then refuses to empty its trash: the reworked book gets its file dates back all the
        same – Plex has read it, and the next scan would fail at the trash again."""
        fake = FakeMediaServers()
        self.addCleanup(fake.close)
        self.addCleanup(self.admin.call, "PUT", "/api/sources", {"plex": {"url": ""}})
        fake.broken.add("/library/sections/7/emptyTrash")
        self.admin.call("PUT", "/api/sources", {"plex": {"url": fake.url, "token": "geheim", "section": "7",
                                                         "empty_trash": True}})
        self.book("Anna Autorin - Papierkorb", "Papierkorb")
        job = self.job("Anna Autorin - Papierkorb")
        self.assertEqual(job["status"], "done", job)

        def tried():
            return sum(c[1] == "/library/sections/7/emptyTrash" for c in fake.calls)
        self.admin.wait(tried, 75, what="trash after filing")
        folder, before = os.path.dirname(job["dest"]), tried()
        old = age(folder)
        rel = os.path.relpath(folder, self.server.library)
        jpeg = b"\xff\xd8\xff\xe0" + b"\x00" * 64 + b"\xff\xd9"
        status, _, body = self.server.request("PUT", f"/api/library/cover?path={quote(rel)}", raw=jpeg,
                                              headers={**OWN, "Content-Type": "application/octet-stream"},
                                              cookie=self.admin.cookie)
        self.assertEqual(status, 200, body)
        self.admin.wait(lambda: tried() > before, 75, what="trash after the new cover")
        self.admin.wait(lambda: abs(os.stat(job["dest"]).st_mtime - old) < 1 or None, 30, what="dates put back on disk")
