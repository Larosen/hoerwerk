"""Sign-in, sessions, single sign-on, settings import: black-box like test_contract.py."""
from __future__ import annotations

import base64
import hashlib
import hmac
import http.client
import json
import os
import socket
import threading
import time
import unittest
import urllib.parse
from concurrent.futures import ThreadPoolExecutor

from harness import ADMIN, OWN, Client, FakeIdP, Server

PASSWORD = "Kaffee Garten Hund Fahrrad"


def code(secret: str, step: int = 0) -> str:
    """The six digits of an authenticator app, `step` half minutes from now."""
    key = base64.b32decode(secret + "=" * (-len(secret) % 8), casefold=True)
    d = hmac.new(key, (int(time.time() // 30) + step).to_bytes(8, "big"), hashlib.sha1).digest()
    o = d[-1] & 15
    return f"{(int.from_bytes(d[o:o + 4], 'big') & 0x7FFFFFFF) % 1000000:06d}"


class OwnServer(unittest.TestCase):
    """A server of its own for every test: the brake against guessing counts per address."""

    def setUp(self):
        self.s = Server().start()
        self.admin = Client(self.s, **ADMIN)

    def tearDown(self):
        self.s.cleanup()

    def add(self, name, role="user"):
        self.admin.call("POST", "/api/users", {"name": name, "password": PASSWORD, "role": role})
        return next(u["id"] for u in self.admin.get("/api/users")["users"] if u["name"] == name)

    def post(self, path, body, cookie=""):
        status, _, raw = self.s.request("POST", path, body, headers=OWN, cookie=cookie)
        return status, json.loads(raw)


class Guessing(OwnServer):
    """The brake against password guessing: attempts sent at the same time count one by one."""

    def at_once(self, n, call):
        barrier = threading.Barrier(n)

        def one(i):
            barrier.wait()
            return call(i)

        with ThreadPoolExecutor(n) as pool:
            return list(pool.map(one, range(n)))

    def login(self, name=ADMIN["name"], password="falsch-falsch-falsch"):
        return self.post("/api/auth/login", {"name": name, "password": password})

    def test_wrong_passwords_sent_at_once_are_five_guesses(self):
        got = [status for status, _ in self.at_once(30, lambda _: self.login())]
        self.assertEqual((got.count(401), got.count(429)), (5, 25), got)

    def test_a_family_signing_in_at_once_is_not_blocked(self):
        for _ in range(4):
            self.assertEqual(self.login()[0], 401)
        got = [status for status, _ in self.at_once(6, lambda _: self.login(**ADMIN))]
        self.assertEqual(got, [200] * 6)

    def test_dead_invitation_links_tried_at_once(self):
        got = self.at_once(30, lambda i: self.s.request("GET", f"/api/invite/{'x' * 31}{i % 10}")[0])
        self.assertEqual((got.count(404), got.count(429)), (10, 20), got)

    def test_wrong_codes_under_the_account_count(self):
        self.add("Lotte")
        lotte = Client(self.s, "Lotte", PASSWORD)
        secret = lotte.call("POST", "/api/auth/totp/setup")["secret"]
        lotte.call("POST", "/api/auth/totp/confirm", {"code": code(secret)})
        wrong = next(c for c in ("000000", "111111", "222222") if c not in (code(secret, -1), code(secret), code(secret, 1)))
        for path in ("disable", "setup", "disable", "setup", "disable"):
            status, _ = lotte.call("POST", f"/api/auth/totp/{path}", {"password": PASSWORD, "code": wrong}, expect=None)
            self.assertEqual(status, 403)
        status, body = lotte.call("POST", "/api/auth/totp/disable", {"password": PASSWORD, "code": code(secret, 1)},
                                  expect=None)
        self.assertEqual(status, 429, body)

    def test_empty_fields_are_no_failed_sign_in(self):
        self.add("Lotte")
        lotte = Client(self.s, "Lotte", PASSWORD)
        secret = lotte.call("POST", "/api/auth/totp/setup")["secret"]
        lotte.call("POST", "/api/auth/totp/confirm", {"code": code(secret)})
        for _ in range(3):
            for path in ("disable", "setup"):
                for body, field in (({}, "password"), ({"password": PASSWORD, "code": " "}, "code"),
                                    ({"password": "", "code": "123456"}, "password")):
                    status, got = lotte.call("POST", f"/api/auth/totp/{path}", body, expect=None)
                    self.assertEqual((status, got.get("field")), (400, field), (path, body, got))
            for body, field in (({"name": "  ", "password": PASSWORD}, "name"), ({"name": "Lotte"}, "password")):
                status, got = self.post("/api/auth/login", body)
                self.assertEqual((status, got.get("field")), (400, field), (body, got))
        lotte.call("POST", "/api/auth/totp/disable", {"password": PASSWORD, "code": code(secret, 1)})


class Sessions(OwnServer):
    def cookie_of_a_page_load(self, remember):
        _, headers, _ = self.s.request("POST", "/api/auth/login", {**ADMIN, "remember": remember}, headers=OWN)
        cookie = headers["set-cookie"].split(";")[0]
        return cookie, self.s.request("GET", "/me.js", cookie=cookie)[1].get("set-cookie", "")

    def test_a_page_load_renews_the_cookie_of_stay_signed_in(self):
        """The server extends such a session while it is used – the browser's cookie has to live as long."""
        cookie, renewed = self.cookie_of_a_page_load(True)
        self.assertTrue(renewed.startswith(cookie + ";"), renewed)
        for part in ("Max-Age=2592000", "HttpOnly", "SameSite=Lax", "Path=/"):
            self.assertIn(part, renewed)
        self.assertEqual(self.cookie_of_a_page_load(False)[1], "", "a short session stays a session cookie")
        self.assertNotIn("set-cookie", self.s.request("GET", "/me.js", cookie="hw_session=unknown")[1])

    def stream(self, client):
        """The open event stream of a signed-in browser; the event is set when the server ends it."""
        c = http.client.HTTPConnection("127.0.0.1", self.s.port, timeout=40)
        c.request("GET", "/api/events?topics=library", headers={"Host": f"127.0.0.1:{self.s.port}", "Cookie": client.cookie})
        r = c.getresponse()
        self.assertEqual(r.status, 200)
        ended = threading.Event()

        def read():
            try:
                while r.read1(65536):
                    pass
                ended.set()
            except (OSError, http.client.HTTPException):
                pass

        threading.Thread(target=read, daemon=True).start()
        self.addCleanup(c.close)
        return ended

    def test_the_event_stream_ends_with_the_session(self):
        names = ("signs-out", "new-password", "disabled", "demoted", "stays")
        ids = {n: self.add(n, "admin") for n in names}
        clients = {n: Client(self.s, n, PASSWORD) for n in names}
        ended = {n: self.stream(c) for n, c in clients.items()}
        clients["signs-out"].call("POST", "/api/auth/logout")
        self.admin.call("PUT", f"/api/users/{ids['new-password']}", {"password": "Ganz neuer Satz fuer das Konto"})
        self.admin.call("PUT", f"/api/users/{ids['disabled']}", {"disabled": True})
        self.admin.call("PUT", f"/api/users/{ids['demoted']}", {"role": "user"})
        deadline = time.time() + 25                                       # the heartbeat comes every 15 s
        for n in names[:-1]:
            self.assertTrue(ended[n].wait(max(0.0, deadline - time.time())), n)
        self.assertFalse(ended["stays"].is_set())


class Import(OwnServer):
    def take(self, settings):
        return self.admin.call("POST", "/api/settings/import", {"hoerwerk_export": 1, "settings": settings})

    def test_import_checks_like_saving_and_says_what_it_left_out(self):
        got = self.take({"bitrate": "96k", "admin_totp_required": True, "public_url": "das ist keine Adresse"})
        self.assertEqual(sorted(r["field"] for r in got["refused"]), ["admin_totp_required", "public_url"], got)
        for r in got["refused"]:
            self.assertNotIn(r["field"], r["message"])                             # in words
        self.assertEqual(got["settings"], 1)
        now = self.admin.get("/api/settings")
        self.assertEqual((now["bitrate"], now["admin_totp_required"], now["public_url"]), ("96k", False, ""))
        Client(self.s, **ADMIN).get("/api/users")                                  # nobody is locked out

    def test_import_takes_effect_like_saving(self):
        got = self.take({"log_debug": True, "public_url": "HB.example.de/", "bin_nas": False})
        self.assertEqual((got["settings"], got["refused"]), (3, []))
        self.assertEqual(self.admin.get("/api/settings")["public_url"], "https://hb.example.de")
        self.admin.get("/api/users")
        later = self.admin.get("/api/logs?after=0&level=debug")["entries"]
        self.assertIn("debug", [e["level"] for e in later], "debug lines are recorded at once")

    def test_an_export_of_a_working_installation_comes_in_completely(self):
        self.admin.call("PUT", "/api/settings", {"public_url": "https://hb.example.de", "bitrate": "96k",
                                                 "log_debug": True, "request_quota": 7})
        secret = self.admin.call("POST", "/api/auth/totp/setup")["secret"]
        self.admin.call("POST", "/api/auth/totp/confirm", {"code": code(secret)})
        self.admin.call("PUT", "/api/settings", {"admin_totp_required": True})
        full = self.admin.get("/api/settings/export?keys=1")
        again = self.admin.call("POST", "/api/settings/import", full)
        self.assertEqual((again["settings"], again["refused"]), (len(full["settings"]), []))
        other = Server().start()
        try:
            fresh = Client(other, **ADMIN)
            got = fresh.call("POST", "/api/settings/import", full)
            # all but the rule that needs the admin's own second factor first
            self.assertEqual([r["field"] for r in got["refused"]], ["admin_totp_required"])
            settings = fresh.get("/api/settings")
            self.assertEqual({k: v for k, v in settings.items() if k != "admin_totp_required"},
                             {k: v for k, v in full["settings"].items() if k != "admin_totp_required"})
        finally:
            other.cleanup()


class Upload(OwnServer):
    def send(self, uid, path, data):
        status, _, raw = self.s.request("PUT", f"/api/upload/{uid}?path={urllib.parse.quote(path)}", raw=data,
                                        headers={**OWN, "Content-Type": "application/octet-stream"}, cookie=self.admin.cookie)
        return status, json.loads(raw)

    def start(self):
        return self.admin.call("POST", "/api/upload")["id"]

    def finish(self, uid):
        return self.admin.call("POST", f"/api/upload/{uid}/finish")["names"]

    def files(self, folder):
        root = os.path.join(self.s.inbox, folder)
        return sorted(os.path.relpath(os.path.join(d, f), root) for d, _, names in os.walk(root) for f in names)

    def test_names_a_share_cannot_hold_are_replaced(self):
        audio = b"ID3\x04" + bytes(2000)
        uid = self.start()
        for path in ('Die Eule ???/CD: 1/Wo? "Hier" *.mp3', 'Die Eule ???/CD: 1/Wo Hier.mp3', 'Die Eule <3|>/01.mp3',
                     'Die Eule/01.mp3', '???/??.mp3', 'Band 1.part/01.mp3'):
            status, body = self.send(uid, path, audio)
            self.assertEqual(status, 200, (path, body))
        names = self.finish(uid)
        self.assertEqual(sorted(names), sorted(["-", "Band 1.part", "Die Eule", "Die Eule (2)", "Die Eule 3"]))
        self.assertEqual(self.files("Die Eule"), ["CD - 1/Wo Hier (2).mp3", "CD - 1/Wo Hier.mp3"])
        self.assertEqual(self.files("-"), ["-.mp3"])
        self.assertEqual(self.files("Band 1.part"), ["01.mp3"])

    def test_no_way_out_of_the_upload(self):
        uid = self.start()
        for path in ("../x.mp3", "a/../../x.mp3", "..\\x.mp3", "a/..?/x.mp3/..", ".?./x.mp3", "a/.hidden.mp3", "a/x\x00.mp3"):
            status, body = self.send(uid, path, b"ID3\x04" + bytes(100))
            if status == 200:                                   # taken under a harmless name, inside the upload
                self.assertNotIn("..", path.split("/"), path)
            else:
                self.assertEqual(status, 400, (path, body))
        self.assertEqual(self.send(uid, "?../x.mp3", b"ID3\x04" + bytes(100))[0], 200)
        self.assertEqual(self.finish(uid), ["-"])
        self.assertEqual(sorted(os.listdir(self.s.inbox)), ["-"])

    def test_a_refused_file_says_why_while_it_is_still_on_its_way(self):
        uid = self.start()
        for path, data, why in (("Buch/01.mp3", b"MZ\x90\x00" + bytes(20 << 20), "Windows"),
                                ("Buch/run.sh", bytes(20 << 20), "run.sh")):
            status, body = self.send(uid, path, data)
            self.assertEqual(status, 400, body)
            self.assertIn(why, body["error"])


class Provider(OwnServer):
    """Single sign-on with a provider that keeps name and groups in the userinfo answer."""

    def setUp(self):
        super().setUp()
        self.idp = FakeIdP()
        self.broken = ""                                       # "500", "hang" or "": how userinfo answers
        handler = self.idp.server.RequestHandlerClass
        real, outer = handler.do_GET, self

        def do_GET(h):
            if outer.broken and h.path.startswith("/userinfo"):
                if outer.broken == "hang":
                    time.sleep(12)                             # the server waits 10 s
                return h.send(500, {"error": "server_error"})
            return real(h)

        handler.do_GET = do_GET

    def tearDown(self):
        self.idp.close()
        super().tearDown()

    def configure(self, **extra):
        self.admin.call("PUT", "/api/sso", {"issuer": self.idp.issuer, "client_id": "hoerwerk",
                                            "client_secret": "geheim-1234", "name": "Anbieter", **extra})

    def sign_in(self, sub, info=None):
        _, headers, _ = self.s.request("GET", "/api/auth/sso/start")
        back = self.idp.authorize(headers["location"], sub, info)
        status, headers, _ = self.s.request("GET", back, cookie=headers["set-cookie"].split(";")[0])
        self.assertEqual(status, 303)
        return headers["location"]

    def accounts(self):
        return {u["name"]: u["role"] for u in self.admin.get("/api/users")["users"]}

    def test_a_failed_userinfo_request_changes_nothing(self):
        self.configure(create=True, admin_group="chefs")
        info = {"preferred_username": "Lotte", "groups": ["chefs"]}
        self.assertEqual(self.sign_in("s-lotte", info), "/")
        self.assertEqual(self.accounts()["Lotte"], "admin")
        for broken in ("500", "hang"):
            self.broken = broken
            self.assertEqual(self.sign_in("s-lotte", info), "/login?sso_error=unreachable", broken)
            self.assertEqual(self.accounts()["Lotte"], "admin", "not demoted")
            # a first sign-in makes no account under a stand-in name
            before = self.accounts()
            self.assertEqual(self.sign_in("s-new", {"preferred_username": "Piet"}), "/login?sso_error=unreachable")
            self.assertEqual(self.accounts(), before, broken)
        with open(os.path.join(self.s.config, "logs", "auth.log"), encoding="utf-8") as fh:
            self.assertIn("userinfo", fh.read())
        self.broken = ""
        self.assertEqual(self.sign_in("s-lotte", info), "/")

    def through_the_provider(self, amr=("pwd",)):
        """Piet, signed in by the provider (with "otp" it has asked for a second factor of its own)."""
        _, headers, _ = self.s.request("GET", "/api/auth/sso/start")
        back = self.idp.authorize(headers["location"], "s-piet", {"preferred_username": "Piet"}, amr)
        _, headers, _ = self.s.request("GET", back, cookie=headers["set-cookie"].split(";")[0])
        piet = Client(self.s)
        piet.cookie = "hw_session=" + headers["set-cookie"].split("hw_session=")[1].split(";")[0]
        return piet

    def test_an_account_without_a_password_switches_the_second_factor_off_with_the_code(self):
        self.configure(create=True)
        piet = self.through_the_provider()
        self.assertFalse(piet.get("/api/auth/me")["own_password"])

        def set_up(step):
            secret = piet.call("POST", "/api/auth/totp/setup")["secret"]
            piet.call("POST", "/api/auth/totp/confirm", {"code": code(secret, step)})
            return secret

        secret = set_up(0)
        wrong = next(c for c in ("000000", "111111", "222222") if c not in (code(secret, -1), code(secret), code(secret, 1)))
        for path in ("disable", "setup"):
            status, got = piet.call("POST", f"/api/auth/totp/{path}", {"code": wrong}, expect=None)
            self.assertEqual(status, 403, got)
            status, got = piet.call("POST", f"/api/auth/totp/{path}", {}, expect=None)
            self.assertEqual((status, got.get("field")), (400, "code"), got)
        piet.call("POST", "/api/auth/totp/disable", {"code": code(secret, 1)})
        self.assertFalse(piet.get("/api/auth/me")["totp"])
        # once an admin has given it a password, that is asked for like everywhere
        secret = set_up(1)
        uid = next(u["id"] for u in self.admin.get("/api/users")["users"] if u["name"] == "Piet")
        self.admin.call("PUT", f"/api/users/{uid}", {"password": PASSWORD})
        piet = self.through_the_provider(("pwd", "otp"))
        self.assertTrue(piet.get("/api/auth/me")["own_password"])
        status, got = piet.call("POST", "/api/auth/totp/disable", {"code": code(secret)}, expect=None)
        self.assertEqual((status, got.get("field")), (400, "password"), got)


if __name__ == "__main__":
    unittest.main()
