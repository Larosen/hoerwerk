"""The server answers whatever else it is doing. Found in production on 2026-12-23 (a big library on a NAS share, behind a
reverse proxy with a health check): one list held up the whole server, the health check got no answer, and the proxy took
the service off the net for 20 s. Black-box like test_contract.py."""
from __future__ import annotations

import http.client
import os
import re
import socket
import subprocess
import threading
import time
import unittest

from harness import ADMIN, Client, Server


def m4b(path: str, title: str, author: str) -> None:
    os.makedirs(os.path.dirname(path), exist_ok=True)
    subprocess.run(["ffmpeg", "-nostdin", "-v", "error", "-y", "-f", "lavfi", "-i", "sine=f=440:d=1", "-c:a", "aac",
                    "-metadata", f"album={title}", "-metadata", f"artist={author}", "-f", "mp4", path], check=True)


def slow_senders(server: Server, how_many: int, address: str = "") -> list:
    """Connections from nobody in particular that announce a body and never send it."""
    via = f"X-Forwarded-For: {address}\r\n" if address else ""
    held = []
    for _ in range(how_many):
        place = socket.create_connection(("127.0.0.1", server.port), timeout=5)
        held.append(place)
        place.sendall(f"POST /api/auth/login HTTP/1.1\r\nHost: 127.0.0.1:{server.port}\r\nContent-Type: application/json\r\n"
                      f"{via}X-Requested-With: Hoerwerk\r\nContent-Length: 60\r\n\r\n{{".encode())
    time.sleep(1)
    return held


class NobodyWaitsForAList(unittest.TestCase):
    """While one page is put together, every other request is answered – above all /api/health."""

    @classmethod
    def setUpClass(cls):
        # one worker: whatever blocks it blocks everybody, every time (with more of them it depends on the moment)
        cls.server = Server(env={"TOKIO_WORKER_THREADS": "1"})
        for i in range(60):
            author = f"Vera Vorlage {i}, Uwe Umsetzer - Übersetzer"
            m4b(os.path.join(cls.server.library, author, f"Buch {i}", f"Buch {i}.m4b"), f"Buch {i}", author)
        for i in range(3000):                    # other authors: every wrong folder is compared with all of them
            os.makedirs(os.path.join(cls.server.library, f"Anna{i:04d} Autorin{i:04d}"))
        cls.server.start()
        cls.admin = Client(cls.server, **ADMIN)
        cls.admin.wait(lambda: cls.admin.get("/api/library/check")["books"] == 60, what="the library")

    @classmethod
    def tearDownClass(cls):
        cls.server.cleanup()

    def test_the_list_of_odd_folders(self):
        stop, waited = threading.Event(), []

        def knock():
            while not stop.is_set():
                t = time.monotonic()
                self.server.request("GET", "/api/health")
                waited.append(time.monotonic() - t)
                time.sleep(0.01)

        knocking = threading.Thread(target=knock)
        knocking.start()
        time.sleep(0.2)
        t = time.monotonic()
        self.admin.get("/api/library/books?issue=folders&limit=100")
        took = time.monotonic() - t
        time.sleep(0.05)
        stop.set()
        knocking.join()
        self.assertLess(max(waited), 0.5, f"/api/health waited {max(waited):.2f} s for a list that took {took:.2f} s")


class EveryPlaceTaken(unittest.TestCase):
    """Requests share a limited number of places. Who does not finish sending holds none that somebody else needs."""

    @classmethod
    def setUpClass(cls):
        cls.server = Server().start()
        cls.admin = Client(cls.server, **ADMIN)
        cls.held = slow_senders(cls.server, 120)

    @classmethod
    def tearDownClass(cls):
        for place in cls.held:
            place.close()
        cls.server.cleanup()

    def test_health_is_answered(self):
        status, _, body = self.server.request("GET", "/api/health")
        self.assertEqual((status, body), (200, b'{"ok":true}'))

    def test_who_is_signed_in_can_go_on(self):
        self.assertIn("books", self.admin.get("/api/library/books"))
        self.admin.call("PUT", "/api/auth/prefs", {"theme": "dark"})


class AtTheDoor(unittest.TestCase):
    """The login has places of its own, and one address only some of them."""

    def setUp(self):
        self.server = Server(env={"TRUSTED_PROXIES": "127.0.0.1"}).start()
        self.held = []

    def tearDown(self):
        for place in self.held:
            place.close()
        self.server.cleanup()

    def login(self, address: str, name: str = ADMIN["name"], password: str = ADMIN["password"]):
        return self.server.request("POST", "/api/auth/login", {"name": name, "password": password},
                                   headers={"X-Requested-With": "Hoerwerk", "X-Forwarded-For": address})

    def test_one_address_does_not_keep_the_others_from_signing_in(self):
        self.held = slow_senders(self.server, 80, "203.0.113.7")
        t = time.monotonic()
        self.assertEqual(self.login("198.51.100.4")[0], 200)
        self.assertLess(time.monotonic() - t, 3)

    def five_wrong_ones(self):
        for _ in range(5):
            self.login("203.0.113.7", "x", "falsch")

    def test_a_blocked_address_is_turned_away_at_once(self):
        self.five_wrong_ones()
        t = time.monotonic()
        self.assertEqual(self.login("203.0.113.7", "x", "falsch")[0], 429)
        self.assertLess(time.monotonic() - t, 1)

    def test_failed_logins_keep_nobody_waiting_who_is_signed_in(self):
        cookie = {"cookie": self.login("198.51.100.4")[1]["set-cookie"].split(";")[0]}
        self.five_wrong_ones()                                   # from now on every try with this name is slowed down
        stop = threading.Event()

        def knock(n: int):
            while not stop.is_set():
                try:
                    self.login(f"203.0.113.{100 + n % 100}", "x", "falsch")
                except OSError:                                  # waited longer than the client does
                    pass

        knocking = [threading.Thread(target=knock, args=(n,)) for n in range(150)]
        for k in knocking:
            k.start()
        time.sleep(2)
        waited = []
        for _ in range(5):
            t = time.monotonic()
            self.assertEqual(self.server.request("GET", "/api/auth/me", **cookie)[0], 200)
            waited.append(time.monotonic() - t)
        stop.set()
        for k in knocking:
            k.join()
        self.assertLess(max(waited), 2, waited)


class ManyCovers(unittest.TestCase):
    def test_a_page_full_of_covers_is_not_refused(self):
        """Behind a proxy the browser asks for all covers of a page at once: they wait for each other, none is turned away,
        and the rest of the page does not wait for them."""
        s = Server()
        try:
            path = os.path.join(s.library, "Cora Cover", "Bilderbuch")
            m4b(os.path.join(path, "Bilderbuch.m4b"), "Bilderbuch", "Cora Cover")
            subprocess.run(["ffmpeg", "-nostdin", "-v", "error", "-y", "-f", "lavfi", "-i", "mandelbrot=s=1500x1500", "-frames:v", "1",
                            os.path.join(path, "cover.png")], check=True)
            s.start()
            admin = Client(s, **ADMIN)
            admin.wait(lambda: admin.get("/api/library/books")["total"] == 1, what="the library")
            answers = []

            def ask():
                c = http.client.HTTPConnection("127.0.0.1", s.port, timeout=60)
                c.request("GET", "/api/library/cover?path=Cora%20Cover/Bilderbuch", headers={"Cookie": admin.cookie})
                r = c.getresponse()
                answers.append((r.status, len(r.read())))
                c.close()

            asking = [threading.Thread(target=ask) for _ in range(250)]
            for a in asking:
                a.start()
            for a in asking:
                a.join()
            self.assertEqual({status for status, _ in answers}, {200})
            self.assertEqual(len(answers), 250)
        finally:
            s.cleanup()


class WhichVersion(unittest.TestCase):
    """An open page notices a new server by version and commit; who is not signed in learns neither."""

    def test_version_and_commit(self):
        s = Server(env={"HOERWERK_COMMIT": "abc1234def"}).start()
        try:
            admin = Client(s, **ADMIN)
            health = admin.get("/api/health")
            self.assertEqual((health["ok"], health["commit"]), (True, "abc1234"))
            me = s.request("GET", "/me.js", cookie=admin.cookie)[2].decode()
            self.assertIn('"commit":"abc1234"', me)
            self.assertIn(f'"version":"{health["version"]}"', me)
            for cookie in ("", "hw_session=" + "0" * 40):
                self.assertEqual(s.request("GET", "/api/health", cookie=cookie)[2], b'{"ok":true}')
            self.assertEqual(s.request("HEAD", "/api/health")[0], 200)       # some proxies ask with HEAD
            self.assertFalse(re.search(r"abc1234|\d+\.\d+\.\d+", s.request("GET", "/login")[2].decode()))
        finally:
            s.cleanup()


if __name__ == "__main__":
    unittest.main()
