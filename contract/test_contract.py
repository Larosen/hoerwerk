"""The API contract of Hörwerk – black-box: only HTTP and the folders, no import of the application.

The server (rust/hoerwerk) must pass these unchanged:

    (cd rust && cargo build --release) && python3 -m unittest discover -s contract
    HW_SERVER_CMD=/path/to/hoerwerk python3 -m unittest discover -s contract      # another build
"""
from __future__ import annotations

import http.client
import json
import os
import pathlib
import re
import shutil
import signal
import sqlite3
import subprocess
import tempfile
import time
import unicodedata
import unittest
import urllib.parse
from typing import Optional

from harness import ADMIN, OWN, ROOT, Client, FakeAnswer, FakeIdP, FakeMediaServers, FakeTelegram, FakeUsenet, Server, deliver, quote, tone

ROUTES = json.load(open(os.path.join(os.path.dirname(__file__), "routes.json"), encoding="utf-8"))["routes"]
FIXTURE_DB = os.path.join(os.path.dirname(__file__), "fixtures", "hoerwerk-7.13.db")
FAMILY = {"name": "Eva", "password": "Kaffee Garten Hund Fahrrad"}


def concrete(path: str) -> str:
    return re.sub(r"\{(\w+)\}", lambda m: "0123456789abcdef" if m.group(1) == "uid" and "upload" in path else "1", path)



def age(folder, days=40):
    """Dates a book folder and everything in it back, as a book that has been in the library for a while."""
    old = int(time.time()) - days * 86400
    for root, dirs, files in os.walk(folder, topdown=False):
        for name in files + dirs:
            os.utime(os.path.join(root, name), (old, old))
    os.utime(folder, (old, old))
    return old


def kept_dates(test, folder, old):
    """Every file and the folder carry the date they had (a file that is new gets the book's date). A picture is the
    exception: it keeps the date of its change, which is what tells the page that the cover is new."""
    for root, dirs, files in os.walk(folder):
        for name in files + dirs:
            if name.startswith("cover."):
                continue
            test.assertAlmostEqual(os.stat(os.path.join(root, name)).st_mtime, old, delta=1, msg=name)
    test.assertAlmostEqual(os.stat(folder).st_mtime, old, delta=1, msg="the folder")

class ContractTest(unittest.TestCase):
    server: Server
    admin: Client

    @classmethod
    def setUpClass(cls):
        cls.server = Server().start()
        cls.admin = Client(cls.server, **ADMIN)

    @classmethod
    def tearDownClass(cls):
        cls.server.cleanup()

    def family(self) -> Client:
        users = self.admin.get("/api/users")["users"]
        if not any(u["name"] == FAMILY["name"] for u in users):
            self.admin.call("POST", "/api/users", {**FAMILY, "role": "user"})
        return Client(self.server, **FAMILY)


class Access(ContractTest):
    def test_routes_need_login(self):
        """Every route that is not public answers 401 without a session – before reading a body."""
        for r in ROUTES:
            if r["access"] == "public":
                continue
            headers = OWN if r["method"] != "GET" else {}
            status, _, body = self.server.request(r["method"], concrete(r["path"]), headers=headers,
                                                  body={} if r["method"] != "GET" and not r["raw_body"] else None)
            self.assertEqual(status, 401, f'{r["method"]} {r["path"]}: {body[:120]!r}')
            self.assertTrue(json.loads(body).get("login"), r["path"])

    def test_admin_routes_refuse_family_accounts(self):
        eva = self.family()
        for r in ROUTES:
            if r["access"] != "admin":
                continue
            status, _ = eva.call(r["method"], concrete(r["path"]), {} if r["method"] != "GET" and not r["raw_body"] else None,
                                 expect=None)
            self.assertEqual(status, 403, f'{r["method"]} {r["path"]}')

    def test_blocked_addresses_can_be_seen_and_freed(self):
        """After 5 failed logins the address is listed under Accounts and an admin can free it without a terminal."""
        s = Server().start()
        try:
            admin = Client(s, **ADMIN)
            self.assertEqual(admin.get("/api/security/blocked")["blocked"], [])
            for _ in range(5):
                s.request("POST", "/api/auth/login", {"name": ADMIN["name"], "password": "falsch-falsch"}, headers=OWN)
            self.assertEqual(s.request("POST", "/api/auth/login", ADMIN, headers=OWN)[0], 429)
            blocked = admin.get("/api/security/blocked")["blocked"]
            self.assertEqual([b["address"] for b in blocked], ["127.0.0.1"])
            self.assertEqual(blocked[0]["fails"], 5)
            self.assertGreater(blocked[0]["until"], time.time())
            admin.call("DELETE", "/api/security/blocked", {"address": "127.0.0.1"})
            admin.call("DELETE", "/api/security/blocked", {"address": "127.0.0.1"}, expect=404)
            self.assertEqual(admin.get("/api/security/blocked")["blocked"], [])
            Client(s, **ADMIN)          # signing in works again at once
            with open(os.path.join(s.config, "logs", "auth.log"), encoding="utf-8") as fh:
                self.assertIn("event=ip_unblocked", fh.read())
            # the help boxes: on by default, switched off for everybody in the settings
            self.assertIn(b'"help":true', admin.get("/me.js"))
            admin.call("PUT", "/api/settings", {"show_help": False})
            self.assertIn(b'"help":false', admin.get("/me.js"))
        finally:
            s.cleanup()

    def test_without_login_only_the_login_page(self):
        s = self.server
        self.assertEqual(s.request("GET", "/api/health")[0], 200)
        status, headers, _ = s.request("GET", "/")
        self.assertEqual((status, headers["location"]), (303, "/login"))
        self.assertEqual(s.request("GET", "/login")[0], 200)
        self.assertEqual(s.request("GET", "/me.js")[2], b"const ME = null;\n")
        self.assertEqual(s.request("GET", "/static/app.js")[0], 401)           # no app code before login
        self.assertEqual(s.request("GET", "/static/style.css")[0], 200)

    def test_the_sign_in_keeps_what_a_link_points_at(self):
        """A tapped push message on a phone that is not signed in any more: "/books?job=…" comes back after the sign-in."""
        status, headers, _ = self.server.request("GET", "/books?job=ab12cd34ef")
        self.assertEqual((status, headers["location"]), (303, "/login?next=/books%3Fjob%3Dab12cd34ef"))
        # nothing breaks out of the address, and a novel is no detail of a page
        status, headers, _ = self.server.request("GET", "/requests?id=7&next=//evil.example")
        self.assertEqual(headers["location"], "/login?next=/requests%3Fid%3D7%26next%3D//evil%2Eexample")
        self.assertEqual(self.server.request("GET", "/books?" + "x" * 300)[1]["location"], "/login?next=/books")

    def test_app_pages(self):
        """Every page of the app has its own address (deep links, back and forward) – only the known ones."""
        for path, want in (("/discover", 200), ("/settings", 200), ("/settings/general", 200), ("/settings/logs", 200),
                           ("/stats/7", 200), ("/books", 200), ("/settings/nope", 404), ("/settings/general/x", 404),
                           ("/stats/x", 404), ("/books/1", 404), ("/nirgends", 404)):
            status, data = self.admin.call("GET", path, expect=None)
            self.assertEqual(status, want, path)
            if want == 200:
                self.assertIn(b"<html", data)
        self.assertEqual(self.family().call("GET", "/settings/general", expect=None)[0], 303)   # admins only: back to the start

    def test_indexers_from_prowlarr(self):
        """Prowlarr: its Usenet indexers become indexers of their own (Prowlarr's address and key); torrents and
        switched-off ones stay out, known ones are not added twice."""
        fake = FakeUsenet([])
        try:
            self.admin.call("PUT", "/api/sources", {"indexers": [], "sab": {}})
            status, _ = self.admin.call("POST", "/api/sources/prowlarr", {"url": fake.url, "apikey": "falsch"}, expect=None)
            self.assertEqual(status, 400)
            self.assertEqual(self.family().call("POST", "/api/sources/prowlarr", {"url": fake.url, "apikey": "x"}, expect=None)[0], 403)
            got = self.admin.call("POST", "/api/sources/prowlarr", {"url": fake.url, "apikey": "prowlarrkey12345"})
            self.assertEqual(got["result"], {"added": 1, "known": 0, "skipped": 2})
            idx = got["sources"]["indexers"]
            self.assertEqual([i["name"] for i in idx], ["Prowlarr: Hörbuch-Index"])
            self.assertEqual(idx[0]["url"], f"{fake.url}/1")
            self.assertTrue(idx[0]["apikey_set"])
            self.assertNotIn("prowlarrkey12345", json.dumps(got))
            again = self.admin.call("POST", "/api/sources/prowlarr", {"url": fake.url, "apikey": "prowlarrkey12345"})
            self.assertEqual(again["result"], {"added": 0, "known": 1, "skipped": 2})
            self.assertEqual(len(again["sources"]["indexers"]), 1)
        finally:
            self.admin.call("PUT", "/api/sources", {"indexers": [], "sab": {}})
            fake.close()

    def test_settings_export_and_import(self):
        """Moving: settings and sources go out as a file (keys only when asked for) and come in on another server."""
        fake = FakeUsenet([])
        try:
            self.admin.call("PUT", "/api/sources", {
                "indexers": [{"name": "Fake", "url": fake.url, "apikey": "indexerkey123"}],
                "sab": {"url": fake.url, "apikey": "sabkey123456", "category": "hoerbuecher"}})
            self.admin.call("PUT", "/api/settings", {"bitrate": "96k"})
            plain = self.admin.get("/api/settings/export")
            self.assertEqual(plain["hoerwerk_export"], 1)
            self.assertEqual(plain["settings"]["bitrate"], "96k")
            self.assertEqual(plain["sources"]["indexers"][0]["name"], "Fake")
            self.assertNotIn("indexerkey123", json.dumps(plain))
            self.assertNotIn("sabkey123456", json.dumps(plain))
            full = self.admin.get("/api/settings/export?keys=1")
            self.assertEqual(full["sources"]["indexers"][0]["apikey"], "indexerkey123")
            self.assertEqual(full["sources"]["sab"]["apikey"], "sabkey123456")
            self.assertEqual(self.family().call("GET", "/api/settings/export", expect=None)[0], 403)
            # on another server (empty sources): the file with keys brings everything
            s = Server().start()
            try:
                other = Client(s, **ADMIN)
                self.assertEqual(other.call("POST", "/api/settings/import", {"nope": 1}, expect=None)[0], 400)
                done = other.call("POST", "/api/settings/import", full)
                self.assertEqual(done["indexers"], 1)
                self.assertEqual(other.get("/api/settings")["bitrate"], "96k")
                src = other.get("/api/sources")
                self.assertEqual(src["indexers"][0]["name"], "Fake")
                self.assertTrue(src["indexers"][0]["apikey_set"])
                self.assertTrue(src["sab"]["apikey_set"])
            finally:
                s.cleanup()
        finally:
            self.admin.call("PUT", "/api/sources", {"indexers": [], "sab": {}})
            self.admin.call("PUT", "/api/settings", {"bitrate": "auto"})
            fake.close()

    def test_metrics_only_with_the_token(self):
        """Prometheus metrics: off without METRICS_TOKEN, with it only for the bearer token; counts only."""
        self.assertEqual(self.server.request("GET", "/api/metrics")[0], 404)         # not switched on here
        s = Server(env={"METRICS_TOKEN": "prom-token-12345"}).start()
        try:
            self.assertEqual(s.request("GET", "/api/metrics")[0], 401)
            self.assertEqual(s.request("GET", "/api/metrics", headers={"Authorization": "Bearer falsch"})[0], 401)
            status, headers, body = s.request("GET", "/api/metrics", headers={"Authorization": "Bearer prom-token-12345"})
            self.assertEqual(status, 200)
            self.assertIn("text/plain", headers["content-type"])
            text = body.decode()
            for name in ("hoerwerk_info{version=", "hoerwerk_uptime_seconds ", "hoerwerk_jobs{status=\"done\"} 0",
                         "hoerwerk_queue_waiting{queue=", "hoerwerk_queue_steps_done_total ", "hoerwerk_library_books ",
                         "hoerwerk_locks_held "):
                self.assertIn(name, text)
            self.assertNotIn("prom-token-12345", text)
        finally:
            s.cleanup()

    def test_health_tells_the_version_only_after_login(self):
        self.assertNotIn("version", json.loads(self.server.request("GET", "/api/health")[2]))
        self.assertRegex(self.admin.get("/api/health")["version"], r"^\d+\.\d+\.\d+$")


class Security(ContractTest):
    def test_headers(self):
        _, h, _ = self.server.request("GET", "/login")
        self.assertIn("frame-ancestors 'none'", h["content-security-policy"])
        self.assertEqual((h["x-content-type-options"], h["x-frame-options"], h["referrer-policy"]),
                         ("nosniff", "DENY", "no-referrer"))

    def test_static_files_compressed_and_revalidated(self):
        import gzip as gz
        # style.css: in the repository (the scripts only exist after the TypeScript build)
        status, h, body = self.server.request("GET", "/static/style.css", headers={"Accept-Encoding": "gzip"})
        self.assertEqual((status, h.get("content-encoding"), h["cache-control"]), (200, "gzip", "private, no-cache"))
        self.assertIn(b":root", gz.decompress(body))
        status, _, body = self.server.request("GET", "/static/style.css", headers={"If-None-Match": h["etag"]})
        self.assertEqual((status, body), (304, b""))
        # app scripts stay behind the login; pages are never cached
        self.assertEqual(self.server.request("GET", "/static/books.js")[0], 401)
        self.assertEqual(self.server.request("GET", "/login")[1]["cache-control"], "no-store")

    def test_session_cookie(self):
        status, h, _ = self.server.request("POST", "/api/auth/login", ADMIN, headers=OWN)
        self.assertEqual(status, 200)
        cookie = h["set-cookie"]
        self.assertTrue(cookie.startswith("hw_session="))
        self.assertIn("HttpOnly", cookie)
        self.assertRegex(cookie, r"SameSite=(Strict|Lax)")

    def test_wrong_password(self):
        status, _, body = self.server.request("POST", "/api/auth/login", {"name": "admin", "password": "falsch-falsch"},
                                              headers=OWN)
        self.assertEqual(status, 401)
        self.assertIn("error", json.loads(body))

    def test_csrf_refused(self):
        change = {"language": "de"}
        status, _ = self.admin.call("PUT", "/api/settings", change, expect=None, headers={"X-Requested-With": ""})
        self.assertEqual(status, 403)
        status, _ = self.admin.call("PUT", "/api/settings", change, expect=None, headers={"Origin": "http://evil.example"})
        self.assertEqual(status, 403)
        status, _ = self.admin.call("PUT", "/api/settings", change, expect=None, headers={"Sec-Fetch-Site": "cross-site"})
        self.assertEqual(status, 403)

    def test_foreign_host_names(self):
        for host, want in (("evil.example", 421), ("tower:8080", 200), ("192.168.1.10", 200), ("nas.local", 200)):
            status, _, _ = self.server.request("GET", "/api/settings", cookie=self.admin.cookie, host=host)
            self.assertEqual(status, want, host)
        self.assertEqual(self.server.request("GET", "/api/health", host="evil.example")[0], 200)   # health checks

    def test_errors_are_json(self):
        status, h, body = self.server.request("GET", "/api/nothing-here", cookie=self.admin.cookie)
        self.assertEqual(status, 404)
        self.assertTrue(h["content-type"].startswith("application/json"))
        self.assertIn("error", json.loads(body))

    def test_body_limit(self):
        c = http.client.HTTPConnection("127.0.0.1", self.server.port, timeout=10)
        c.putrequest("POST", "/api/search/books")
        for k, v in {"Host": f"127.0.0.1:{self.server.port}", "Cookie": self.admin.cookie, **OWN,
                     "Content-Type": "application/json", "Content-Length": str(50 * 1024 * 1024)}.items():
            c.putheader(k, v)
        c.endheaders()
        self.assertEqual(c.getresponse().status, 413)
        c.close()

    def test_auth_log_for_crowdsec(self):
        """One logfmt line per login event in /config/logs/auth.log – the interface CrowdSec reads."""
        log = os.path.join(self.server.config, "logs", "auth.log")
        start = os.path.getsize(log) if os.path.exists(log) else 0
        for body in ({"name": ADMIN["name"], "password": "falsch-falsch"}, {"name": "Niemand\nevent=login_ok", "password": "x"}):
            self.server.request("POST", "/api/auth/login", body, headers=OWN)
        eva = self.family()
        eva.call("GET", "/api/users", expect=403)
        with open(log, encoding="utf-8") as fh:
            fh.seek(start)
            lines = [ln for ln in fh.read().splitlines() if ln]
        pattern = re.compile(r'^time=\d{4}-\d\d-\d\dT\d\d:\d\d:\d\dZ app=hoerwerk event=[a-z_]+( [a-z_]+=("[^"]*"|[A-Za-z0-9_.:/@-]+))*$')
        for ln in lines:
            self.assertRegex(ln, pattern)
        def has(*parts):
            return any(all(p in ln for p in parts) for ln in lines)
        self.assertTrue(has("event=login_failed", f"user={ADMIN['name']}", "ip=127.0.0.1", "reason=bad_password"), lines)
        self.assertTrue(has("event=login_failed", 'user="Niemand?event=login_ok"', "reason=unknown_user"), lines)
        self.assertTrue(has("event=login_ok", "ip=127.0.0.1"), lines)
        self.assertTrue(has("event=forbidden", "path=/api/users"), lines)
        self.assertFalse(any(ln.startswith("event=") for ln in lines), "no forged line")

    def test_paths_stay_inside_the_library(self):
        for bad in ("../config", "/etc", "x/../../config", ".."):
            status, _ = self.admin.call("GET", f"/api/library/tracks?path={quote(bad)}", expect=None)
            self.assertIn(status, (400, 404), bad)
        for bad in ("/static/../main.py", "/static/%2e%2e/main.py"):
            self.assertEqual(self.server.request("GET", bad, cookie=self.admin.cookie)[0], 404)


class Accounts(ContractTest):
    def test_empty_password_change_is_no_attempt(self):
        """An empty field says so (400) and does not count as a wrong password: the address is not blocked."""
        user = self.admin.call("POST", "/api/users", {"name": "Leer", "password": "Kaffee Garten Hund Blume 8"})
        c = Client(self.server, "Leer", "Kaffee Garten Hund Blume 8")
        for body in ({}, {"old": "", "new": ""}, {"old": "Kaffee Garten Hund Blume 8", "new": ""}, {"old": "", "new": "Kaffee Garten Hund Blume 9"}):
            for _ in range(3):
                status, data = c.call("POST", "/api/auth/password", body, expect=None)
                self.assertEqual(status, 400)
                self.assertIn("Passwort", data["error"])
        Client(self.server, "Leer", "Kaffee Garten Hund Blume 8")           # 12 empty attempts: still not blocked
        self.admin.call("DELETE", f'/api/users/{user["id"]}')

    def test_password_change_keeps_the_length_of_the_session(self):
        """A session without "stay signed in" stays a session cookie; one with it stays a long one."""
        user = self.admin.call("POST", "/api/users", {"name": "Sitzung", "password": "Kaffee Garten Hund Blume 8"})
        for remember in (False, True):
            old = "Kaffee Garten Hund Blume 8" if not remember else "Kaffee Garten Hund Blume 9"
            new = "Kaffee Garten Hund Blume 9" if not remember else "Kaffee Garten Hund Blume 8"
            status, h, _ = self.server.request("POST", "/api/auth/login", {"name": "Sitzung", "password": old, "remember": remember},
                                               headers=OWN)
            self.assertEqual(status, 200)
            self.assertEqual("max-age" in h["set-cookie"].lower(), remember)
            status, h, _ = self.server.request("POST", "/api/auth/password", {"old": old, "new": new}, headers=OWN,
                                               cookie=h["set-cookie"].split(";")[0])
            self.assertEqual(status, 200)
            self.assertEqual("max-age" in h["set-cookie"].lower(), remember, h["set-cookie"])
        self.admin.call("DELETE", f'/api/users/{user["id"]}')

    def test_quota_must_be_a_whole_number(self):
        for bad in (1.7, "1.7", -5, 99999):
            status, data = self.admin.call("POST", "/api/users", {"name": "Quote", "password": "Kaffee Garten Hund Blume 8", "quota": bad}, expect=None)
            self.assertEqual(status, 400, bad)
            self.assertIn("Monatslimit", data["error"])
        self.assertNotIn("Quote", [u["name"] for u in self.admin.get("/api/users")["users"]])

    def test_a_person_can_be_without_a_limit(self):
        """-1 = no limit, for an account and for an invitation; empty stays the default, which both lists name."""
        self.admin.call("PUT", "/api/settings", {"public_url": "https://hoerbuecher.example.de"})
        self.addCleanup(self.admin.call, "PUT", "/api/settings", {"public_url": ""})
        self.assertEqual(self.admin.get("/api/invites")["default_quota"], self.admin.get("/api/users")["default_quota"])
        pw = "Kaffee Garten Hund Blume 8"
        inv = self.admin.call("POST", "/api/invites", {"note": "Frei", "quota": -1})
        self.assertEqual(inv["quota"], -1)
        status, _, _ = self.server.request("POST", f'/api/invite/{inv["token"]}', {"name": "Frei", "password": pw}, headers=OWN)
        self.assertEqual(status, 200)
        uid = next(u["id"] for u in self.admin.get("/api/users")["users"] if u["name"] == "Frei")
        self.addCleanup(self.admin.call, "DELETE", f"/api/users/{uid}")
        guest = Client(self.server, "Frei", pw)
        self.assertEqual(guest.get("/api/requests")["quota"], {"limit": None, "used": 0, "left": None})
        guest.call("POST", "/api/requests", {"book": {"asin": "B0FREI0001", "title": "Ohne Limit", "authors": ["Wanda Warte"]}})
        self.admin.call("PUT", f"/api/users/{uid}", {"quota": 1})
        self.assertEqual(guest.get("/api/requests")["quota"], {"limit": 1, "used": 1, "left": 0})
        self.admin.call("PUT", f"/api/users/{uid}", {"quota": -1})
        guest.call("POST", "/api/requests", {"book": {"asin": "B0FREI0002", "title": "Noch eins", "authors": ["Wanda Warte"]}})
        self.assertIsNone(guest.get("/api/requests")["quota"]["limit"])

    def test_invite_numbers_name_their_field(self):
        self.admin.call("PUT", "/api/settings", {"public_url": "https://hoerbuecher.example.de"})
        for body, word in (({"quota": 2.5}, "Monatslimit"), ({"quota": -5}, "Monatslimit"), ({"quota": 99999}, "Monatslimit"),
                           ({"days": 9999}, "Gültigkeit"), ({"days": 1.5}, "Gültigkeit"), ({"uses": 500}, "Personen")):
            status, data = self.admin.call("POST", "/api/invites", body, expect=None)
            self.assertEqual(status, 400, body)
            self.assertIn(word, data["error"], body)

    def test_empty_second_factor_code_is_asked_for(self):
        user = self.admin.call("POST", "/api/users", {"name": "Zweit", "password": "Kaffee Garten Hund Blume 8"})
        c = Client(self.server, "Zweit", "Kaffee Garten Hund Blume 8")
        c.call("POST", "/api/auth/totp/setup")
        status, data = c.call("POST", "/api/auth/totp/confirm", {"code": "  "}, expect=None)
        self.assertEqual(status, 400)
        self.assertNotIn("Uhrzeit", data["error"])
        self.admin.call("DELETE", f'/api/users/{user["id"]}')

    def test_admin_second_factor_rule_needs_an_own_factor_first(self):
        status, data = self.admin.call("PUT", "/api/settings", {"admin_totp_required": True}, expect=None)
        self.assertEqual(status, 400)
        self.assertEqual(data["field"], "admin_totp_required")
        self.assertIn("Zweitfaktor", data["error"])
        self.assertFalse(self.admin.get("/api/settings")["admin_totp_required"])

    def test_me_and_logout(self):
        c = Client(self.server, **ADMIN)
        me = c.get("/api/auth/me")
        self.assertEqual((me["name"], me["role"]), ("admin", "admin"))
        c.call("POST", "/api/auth/logout")
        status, _ = c.call("GET", "/api/auth/me", expect=None)
        self.assertEqual(status, 401)

    def test_family_account_lifecycle(self):
        user = self.admin.call("POST", "/api/users", {"name": "Ole", "password": "Kaffee Garten Hund Blume 7", "role": "user"})
        self.assertEqual(user["role"], "user")
        self.assertNotIn("pw", user)                                       # never the password hash
        names = [u["name"] for u in self.admin.get("/api/users")["users"]]
        self.assertIn("Ole", names)
        status, _ = self.admin.call("POST", "/api/users", {"name": "ole", "password": "Kaffee Garten Hund Blume 7"}, expect=None)
        self.assertEqual(status, 400)                                      # names are unique, any case
        status, _ = self.admin.call("POST", "/api/users", {"name": "Kurz", "password": "kurz"}, expect=None)
        self.assertEqual(status, 400)                                      # password rules
        self.admin.call("PUT", f'/api/users/{user["id"]}', {"disabled": True})
        with self.assertRaises(AssertionError):
            Client(self.server, "Ole", "Kaffee Garten Hund Blume 7")         # disabled: no login
        self.admin.call("DELETE", f'/api/users/{user["id"]}')
        self.assertNotIn("Ole", [u["name"] for u in self.admin.get("/api/users")["users"]])

    def test_display_choices_belong_to_each_account(self):
        """Colour scheme and paper tone are saved per account and known before the page is painted (/me.js)."""
        self.admin.call("POST", "/api/users", {"name": "Papier", "password": "Kaffee Garten Hund Blume 8", "role": "user"})
        family = Client(self.server, "Papier", "Kaffee Garten Hund Blume 8")
        self.assertEqual(family.get("/api/auth/prefs")["paper"], "warm")              # yellowed paper until chosen
        saved = family.call("PUT", "/api/auth/prefs", {"paper": "linen"})
        self.assertEqual((saved["paper"], saved["theme"]), ("linen", "auto"))      # the scheme stays as it was
        self.assertEqual(family.get("/api/auth/prefs")["paper"], "linen")
        self.assertIn(b'"paper":"linen"', family.get("/me.js"))
        self.assertEqual(self.admin.get("/api/auth/prefs")["paper"], "warm")         # another account keeps its own
        family.call("PUT", "/api/auth/prefs", {"theme": "dark"})
        self.assertEqual(family.get("/api/auth/prefs")["paper"], "linen")          # and the paper stays with a new scheme
        status, data = family.call("PUT", "/api/auth/prefs", {"paper": "rosa"}, expect=None)
        self.assertEqual((status, data["error"]), (400, "Unbekannter Papierton"))
        self.assertEqual(family.get("/api/auth/prefs")["paper"], "linen")

    def test_audiobookshelf_orphans_need_audiobookshelf(self):
        status, data = self.admin.call("GET", "/api/abs/orphans", expect=None)
        self.assertEqual(status, 502)                                      # not set up: said so, nothing removed
        self.assertIn("Audiobookshelf", data["error"])
        self.assertEqual(self.admin.call("POST", "/api/abs/orphans", {"ids": []}, expect=None)[0], 400)
        self.assertEqual(self.family().call("GET", "/api/abs/orphans", expect=None)[0], 403)
        self.assertEqual(self.admin.call("POST", "/api/abs/scan", {}, expect=None)[0], 400)
        self.assertEqual(self.family().call("POST", "/api/abs/scan", {}, expect=None)[0], 403)

    def test_last_admin_stays(self):
        me = self.admin.get("/api/auth/me")
        status, _ = self.admin.call("DELETE", f'/api/users/{me["id"]}', expect=None)
        self.assertEqual(status, 400)

    def test_own_account_stays(self):
        """Not even with a second admin: nobody deletes the account they are signed in with."""
        other = self.admin.call("POST", "/api/users", {"name": "Zweit-Admin", "password": "Lange-Leiter-Mond-47",
                                                       "role": "admin"})
        try:
            me = self.admin.get("/api/auth/me")
            status, data = self.admin.call("DELETE", f'/api/users/{me["id"]}', expect=None)
            self.assertEqual((status, data["error"]), (400, "Das eigene Konto kann nicht gelöscht werden"))
        finally:
            self.admin.call("DELETE", f'/api/users/{other["id"]}')

    def test_invitation(self):
        status, _ = self.admin.call("POST", "/api/invites", {"days": 1}, expect=None)
        self.assertEqual(status, 400)                                      # no public address yet: no link
        self.admin.call("PUT", "/api/settings", {"public_url": "https://hoerbuecher.example.de"})
        try:
            inv = self.admin.call("POST", "/api/invites", {"note": "Mama", "days": 7, "uses": 1})
            self.assertTrue(inv["link"].startswith("https://hoerbuecher.example.de/invite/"))
            token = inv["link"].rsplit("/", 1)[1]
            self.assertEqual(self.server.request("GET", f"/api/invite/{token}")[0], 200)
            status, _, _ = self.server.request("POST", f"/api/invite/{token}", {"name": "Mama", "password": "Kaffee Garten Hund Sonne"},
                                               headers=OWN)
            self.assertEqual(status, 200)
            Client(self.server, "Mama", "Kaffee Garten Hund Sonne")
            status, _, _ = self.server.request("POST", f"/api/invite/{token}", {"name": "Papa", "password": "Kaffee Garten Hund Regen"},
                                               headers=OWN)
            self.assertNotEqual(status, 200)                               # used up
        finally:
            self.admin.call("PUT", "/api/settings", {"public_url": ""})

    def test_second_factor(self):
        """TOTP: set up with a code, then every login needs one; a code works once; the admin can switch it off."""
        import base64
        import hashlib
        import hmac as hmaclib

        def code(secret: str, step: int) -> str:
            key = base64.b32decode(secret + "=" * (-len(secret) % 8), casefold=True)
            d = hmaclib.new(key, step.to_bytes(8, "big"), hashlib.sha1).digest()
            o = d[-1] & 15
            return f"{(int.from_bytes(d[o:o + 4], 'big') & 0x7FFFFFFF) % 1000000:06d}"

        name, pw = "Zweifaktor", "Kaffee Garten Hund Regen 9"
        self.admin.call("POST", "/api/users", {"name": name, "password": pw, "role": "user"})
        user = Client(self.server, name, pw)
        setup = user.call("POST", "/api/auth/totp/setup")
        self.assertTrue(setup["uri"].startswith("otpauth://totp/"))
        step = int(time.time() // 30)
        status, _ = user.call("POST", "/api/auth/totp/confirm", {"code": "000000" if code(setup["secret"], step) != "000000" else "111111"}, expect=None)
        self.assertEqual(status, 400)
        user.call("POST", "/api/auth/totp/confirm", {"code": code(setup["secret"], step)})
        status, _, body = self.server.request("POST", "/api/auth/login", {"name": name, "password": pw}, headers=OWN)
        first = json.loads(body)
        self.assertEqual((status, first["ok"], first["totp"]), (200, False, True))
        ticket = first["ticket"]
        status, h, body = self.server.request("POST", "/api/auth/login/totp", {"ticket": ticket, "code": code(setup["secret"], step)},
                                              headers=OWN)
        self.assertEqual(status, 401, "a code that was used once does not work again")
        status, h, body = self.server.request("POST", "/api/auth/login/totp",
                                              {"ticket": ticket, "code": code(setup["secret"], step + 1)}, headers=OWN)
        self.assertEqual(status, 200, body)
        self.assertIn("hw_session=", h.get("set-cookie", ""))
        status, _, _ = self.server.request("POST", "/api/auth/login/totp", {"ticket": ticket, "code": "123456"}, headers=OWN)
        self.assertEqual(status, 401, "a ticket ends with the login")
        uid = next(u["id"] for u in self.admin.get("/api/users")["users"] if u["name"] == name)
        self.assertTrue(next(u for u in self.admin.get("/api/users")["users"] if u["id"] == uid)["totp"])
        self.admin.call("PUT", f"/api/users/{uid}", {"totp": False})            # lost phone: the admin switches it off
        status, _, body = self.server.request("POST", "/api/auth/login", {"name": name, "password": pw}, headers=OWN)
        self.assertEqual((status, json.loads(body)["ok"]), (200, True))

    def test_second_factor_cannot_be_replaced_with_the_session_alone(self):
        """An existing second factor changes only with password and a current code – a stolen session is not enough."""
        import base64
        import hashlib
        import hmac as hmaclib

        def code(secret: str, step: int) -> str:
            key = base64.b32decode(secret + "=" * (-len(secret) % 8), casefold=True)
            d = hmaclib.new(key, step.to_bytes(8, "big"), hashlib.sha1).digest()
            o = d[-1] & 15
            return f"{(int.from_bytes(d[o:o + 4], 'big') & 0x7FFFFFFF) % 1000000:06d}"

        s = Server().start()                      # its own server: failed sign-ins of other tests count against an address
        try:
            admin = Client(s, **ADMIN)
            name, pw = "Faktorwechsel", "Kaffee Garten Hund Regen 7"
            admin.call("POST", "/api/users", {"name": name, "password": pw, "role": "user"})
            user, other = Client(s, name, pw), Client(s, name, pw)
            step = int(time.time() // 30)
            first = user.call("POST", "/api/auth/totp/setup")
            user.call("POST", "/api/auth/totp/confirm", {"code": code(first["secret"], step)})
            # session alone: refused, and a confirmation without the proof as well
            self.assertEqual(user.call("POST", "/api/auth/totp/setup", expect=None)[0], 400)   # asks for the password
            self.assertEqual(user.call("POST", "/api/auth/totp/confirm", {"code": "123456"}, expect=None)[0], 403)
            # right password, wrong code and wrong password with a right code: refused
            self.assertEqual(user.call("POST", "/api/auth/totp/setup", {"password": pw, "code": "000000"}, expect=None)[0], 403)
            self.assertEqual(user.call("POST", "/api/auth/totp/setup", {"password": "falsch", "code": code(first["secret"], step + 1)}, expect=None)[0], 403)
            # with both: a new key, and its first code is accepted at once
            new = user.call("POST", "/api/auth/totp/setup", {"password": pw, "code": code(first["secret"], step + 1)})
            self.assertNotEqual(new["secret"], first["secret"])
            user.call("POST", "/api/auth/totp/confirm", {"code": code(new["secret"], step + 1)})  # the confirmation has its own memory of used steps
            self.assertEqual(other.call("GET", "/api/requests", expect=None)[0], 401)           # other devices sign in again
            self.assertEqual(user.call("GET", "/api/requests", expect=None)[0], 200)           # this one stays
            # switching it off needs the same proof
            self.assertEqual(user.call("POST", "/api/auth/totp/disable", {"password": pw}, expect=None)[0], 400)
        finally:
            s.cleanup()

    def test_the_last_admin_survives_concurrent_changes(self):
        """Two admins demoting or locking each other at the same moment must leave one active admin."""
        import threading

        s = Server().start()
        try:
            root = Client(s, **ADMIN)
            pw = "Kaffee Garten Hund Regen 7"
            second = root.call("POST", "/api/users", {"name": "Zweiter Admin", "password": pw, "role": "admin"})
            first = next(u for u in root.call("GET", "/api/users")["users"] if u["name"] == ADMIN["name"])
            for change in ({"role": "user"}, {"disabled": True}):
                a, b = Client(s, **ADMIN), Client(s, "Zweiter Admin", pw)
                go = threading.Barrier(2)

                def act(who, target, body, gate):
                    gate.wait()
                    who.call("PUT", f"/api/users/{target}", body, expect=None)

                ts = [threading.Thread(target=act, args=(a, second["id"], change, go)),
                      threading.Thread(target=act, args=(b, first["id"], change, go))]
                [x.start() for x in ts]
                [x.join() for x in ts]
                # whoever is still an active admin can read the list; at least one of them is
                active = []
                for who, name in ((Client(s), ADMIN["name"]), (Client(s), "Zweiter Admin")):
                    try:
                        who.login(name, ADMIN["password"] if name == ADMIN["name"] else pw)
                    except AssertionError:
                        continue
                    if who.call("GET", "/api/users", expect=None)[0] == 200:
                        active.append(name)
                self.assertTrue(active, f"no admin left after {change}")
                # put both back for the next round
                keeper = Client(s, active[0], ADMIN["password"] if active[0] == ADMIN["name"] else pw)
                for uid in (first["id"], second["id"]):
                    keeper.call("PUT", f"/api/users/{uid}", {"role": "admin", "disabled": False}, expect=None)
        finally:
            s.cleanup()


class Settings(ContractTest):
    def test_read_change_refuse(self):
        s = self.admin.get("/api/settings")
        for key in ("language", "audio_quality", "ab_region", "public_url"):
            self.assertIn(key, s)
        changed = self.admin.call("PUT", "/api/settings", {"audio_quality": "original"})
        self.assertEqual(changed["audio_quality"], "original")
        self.assertEqual(self.admin.get("/api/settings")["audio_quality"], "original")
        status, _ = self.admin.call("PUT", "/api/settings", {"audio_quality": "laut"}, expect=None)
        self.assertEqual(status, 400)
        status, _ = self.admin.call("PUT", "/api/settings", {"public_url": "javascript:alert(1)"}, expect=None)
        self.assertEqual(status, 400)
        self.admin.call("PUT", "/api/settings", {"audio_quality": "high"})

    def test_inbox_line_follows_the_language(self):
        """What the last look at the inbox found is said in the language chosen now, not in the one of that look."""
        self.admin.call("POST", "/api/audiobooks/scan", {})
        self.admin.wait(lambda: self.admin.get("/api/audiobooks")["scan_note"], what="inbox looked at")
        try:
            self.admin.call("PUT", "/api/settings", {"language": "en"})
            note = self.admin.get("/api/audiobooks")["scan_note"]
            self.assertTrue(note in ("Nothing new",) or "new audiobook" in note, note)
        finally:
            self.admin.call("PUT", "/api/settings", {"language": "de"})
        note = self.admin.get("/api/audiobooks")["scan_note"]
        self.assertTrue(note == "Nichts Neues" or "neue" in note, note)

    def test_family_may_read_not_change(self):
        eva = self.family()
        self.assertIn("language", eva.get("/api/settings"))
        self.assertEqual(eva.call("PUT", "/api/settings", {"language": "en"}, expect=None)[0], 403)

    def test_keys_are_never_shown(self):
        self.admin.call("PUT", "/api/sources", {"indexers": [{"name": "Test", "url": "https://indexer.example",
                                                              "apikey": "geheim-123", "enabled": True}],
                                               "sab": {"url": "", "apikey": ""}})
        src = self.admin.get("/api/sources")
        self.assertTrue(src["indexers"][0]["apikey_set"])
        self.assertNotIn("geheim-123", json.dumps(src))


class SettingsSaves(ContractTest):
    """What a save of the settings pages does and refuses: the numbers of the form, the words of the refusals, a
    refused save stores nothing, the connection tests only believe what the service really answers."""

    NUMBERS = {  # key: (label in the form, values that are refused, a value that is fine)
        "ab_settle": ("Wartezeit, bis ein Ordner als fertig kopiert gilt", [-50, "-1"], 30),
        "ab_threshold": ("Mindest-Trefferquote", [80, 0.2, "x"], 0.9),
        "bin_days": ("Tage, bis Einträge im Papierkorb gelöscht werden", [-7, 4000], 14),
        "library_rescan_hours": ("Stunden zwischen zwei Durchläufen", [0, 169], 12),
        "library_autofix_min": ("Trefferquote in Prozent", [-1, 101], 90),
        "discover_min_rating": ("Mindestbewertung", [-0.5, 6], 4.0),
        "discover_min_count": ("Mindestanzahl Bewertungen", [-1], 10),
        "request_quota": ("Monatslimit", [-3, 1001], 8),
        "wanted_interval_hours": ("Anfragen ohne Fund erneut suchen (Stunden)", [0, 500], 24),
    }

    def put(self, body, expect=400):
        return self.admin.call("PUT", "/api/settings", body, expect=expect)

    def test_absurd_numbers_are_refused_by_the_label_and_the_same_in_the_import(self):
        before = self.admin.get("/api/settings")
        for key, (label, bad, good) in self.NUMBERS.items():
            for value in bad:
                status, body = self.put({key: value}, expect=None)
                self.assertEqual(status, 400, (key, value))
                self.assertEqual(body["field"], key)
                self.assertIn(label, body["error"], (key, value))
                self.assertNotIn(key, body["error"])                       # the label, never the internal key
                status, imported = self.admin.call("POST", "/api/settings/import",
                                                   {"hoerwerk_export": 1, "settings": {key: value}}, expect=None)
                self.assertEqual(status, 400, (key, value))
                self.assertEqual(imported["error"], body["error"], "the import says the same as the form")
            self.assertEqual(self.put({key: good}, expect=200)[key], good)
        self.assertEqual(self.put({"ab_threshold": 80}, expect=400)["error"],
                         "Mindest-Trefferquote: bitte einen Wert von 0,5 bis 1 angeben")
        self.assertEqual(self.put({"ab_settle": -1}, expect=400)["error"],
                         "Wartezeit, bis ein Ordner als fertig kopiert gilt: bitte mindestens 0 angeben")
        self.put({k: before[k] for k in self.NUMBERS}, expect=200)

    def test_import_with_a_wrong_value_names_the_field_in_words(self):
        status, body = self.admin.call("POST", "/api/settings/import",
                                       {"hoerwerk_export": 1, "settings": {"audio_quality": "nonsense"}}, expect=None)
        self.assertEqual(status, 400)
        self.assertEqual(body["error"], "Qualität: ungültiger Wert")

    def test_a_refused_import_stores_nothing(self):
        before = self.admin.get("/api/settings")
        status, _ = self.admin.call("POST", "/api/settings/import", {
            "hoerwerk_export": 1, "settings": {"bitrate": "64k", "bin_days": -7},
            "sources": {"indexers": [{"name": "Ohne Adresse", "url": "", "apikey": "k"}]}}, expect=None)
        self.assertEqual(status, 400)
        self.assertEqual(self.admin.get("/api/settings"), before)
        self.assertEqual(self.admin.get("/api/sources")["indexers"], [])

    def test_a_refused_save_stores_nothing_not_even_the_notifications(self):
        before = (self.admin.get("/api/settings"), self.admin.get("/api/notify"))
        status, body = self.admin.call("PUT", "/api/settings", {
            "bitrate": "64k", "ab_settle": "", "ntfy": {"url": "http://127.0.0.1:9", "topic": "halb-gespeichert"}}, expect=None)
        self.assertEqual(status, 400)
        self.assertEqual(body["field"], "ab_settle")
        self.assertEqual((self.admin.get("/api/settings"), self.admin.get("/api/notify")), before)
        # the other way round: a faulty ntfy part keeps the settings of the same save out too
        status, body = self.admin.call("PUT", "/api/settings", {
            "bitrate": "64k", "ntfy": {"url": "http://127.0.0.1:9", "topic": "mein topic!"}}, expect=None)
        self.assertEqual((status, body["field"]), (400, "ntfy_topic"))
        self.assertEqual((self.admin.get("/api/settings"), self.admin.get("/api/notify")), before)
        # and a good one stores both
        self.admin.call("PUT", "/api/settings", {"bitrate": "64k", "ntfy": {"url": "http://127.0.0.1:9", "topic": "gut"}})
        self.assertEqual(self.admin.get("/api/settings")["bitrate"], "64k")
        self.assertEqual(self.admin.get("/api/notify")["topic"], "gut")
        self.admin.call("PUT", "/api/settings", {"bitrate": "auto", "ntfy": {"url": "", "topic": ""}})

    def test_the_path_preview_of_an_empty_template_is_what_saving_does(self):
        try:
            self.admin.call("PUT", "/api/settings", {"ab_folder_template": "{author} - {title}", "ab_file_template": "{title}"})
            typed_empty = self.admin.get("/api/audiobooks/paths?folder=&file=")["examples"]
            saved_template = self.admin.get("/api/audiobooks/paths")["examples"]
            self.assertNotEqual(typed_empty, saved_template)
            self.admin.call("PUT", "/api/settings", {"ab_folder_template": "", "ab_file_template": ""})
            self.assertEqual(self.admin.get("/api/audiobooks/paths")["examples"], typed_empty)
        finally:
            self.admin.call("PUT", "/api/settings", {"ab_folder_template": "{author}/[{series}/][{series_position:2} - ]{title}", "ab_file_template": "{title}"})

    def test_only_the_sent_fields_change(self):
        """Two browser tabs: a save sends what was changed, the rest stays as the other tab saved it."""
        self.admin.call("PUT", "/api/settings", {"ab_settle": 300, "bitrate": "auto"})
        self.admin.call("PUT", "/api/settings", {"bitrate": "96k"})
        s = self.admin.get("/api/settings")
        self.assertEqual((s["ab_settle"], s["bitrate"]), (300, "96k"))
        self.admin.call("PUT", "/api/notify", {"url": "http://127.0.0.1:9", "topic": "tab-a", "token": "geheim-token"})
        self.admin.call("PUT", "/api/notify", {"events": {"filed": False}})
        n = self.admin.get("/api/notify")
        self.assertEqual((n["topic"], n["token_set"], n["events"]["filed"]), ("tab-a", True, False))
        self.admin.call("PUT", "/api/notify", {"url": "", "topic": "", "events": {"filed": True}})
        self.admin.call("PUT", "/api/settings", {"ab_settle": 120, "bitrate": "auto"})

    def test_sources_refused_stores_nothing_and_an_indexer_row_needs_an_address(self):
        fake = FakeMediaServers()
        try:
            status, body = self.admin.call("PUT", "/api/sources", {
                "abs": {"url": fake.url, "token": "abs-token"}, "plex": {"url": "http://exa mple:32400", "token": "p"}}, expect=None)
            self.assertEqual((status, body["field"]), (400, "plex_url"))
            self.assertEqual(self.admin.get("/api/sources")["abs"]["url"], "")
            status, body = self.admin.call("PUT", "/api/sources", {"indexers": [
                {"name": "Gut", "url": "https://gut.example", "apikey": "k1"},
                {"name": "Mein Indexer", "url": "", "apikey": "geheim-123"}]}, expect=None)
            self.assertEqual(status, 400)
            self.assertEqual(body["field"], "indexers.1.url")
            self.assertIn("Mein Indexer", body["error"])
            self.assertEqual(self.admin.get("/api/sources")["indexers"], [])
            # the empty row of a new form is nothing, not a mistake
            done = self.admin.call("PUT", "/api/sources", {"indexers": [{"name": "", "url": "", "apikey": "", "categories": "3030"}]})
            self.assertEqual(done["indexers"], [])
        finally:
            self.admin.call("PUT", "/api/sources", {"indexers": [], "sab": {}, "abs": {"url": ""}, "plex": {"url": ""}})
            fake.close()

    def test_a_capital_scheme_is_accepted_everywhere_and_stored_in_lower_case(self):
        fake = FakeMediaServers()
        port = fake.url.rsplit(":", 1)[1]
        try:
            saved = self.admin.call("PUT", "/api/sources", {
                "abs": {"url": f"Http://127.0.0.1:{port}", "token": "t"},
                "plex": {"url": f"HTTP://127.0.0.1:{port}", "token": "t"},
                "sab": {"url": f"Http://127.0.0.1:{port}", "apikey": "k"},
                "indexers": [{"name": "I", "url": f"Https://127.0.0.1:{port}/api", "apikey": "k"}]})
            self.assertEqual(saved["abs"]["url"], f"http://127.0.0.1:{port}")
            self.assertEqual(saved["plex"]["url"], f"http://127.0.0.1:{port}")
            self.assertEqual(saved["sab"]["url"], f"http://127.0.0.1:{port}")
            self.assertEqual(saved["indexers"][0]["url"], f"https://127.0.0.1:{port}/api")
            self.assertTrue(self.admin.call("POST", "/api/sources/test", {"kind": "plex"})["ok"])
            n = self.admin.call("PUT", "/api/notify", {"url": "Https://ntfy.example.org", "topic": "qa", "app_url": "Http://hoerwerk.example"})
            self.assertEqual((n["url"], n["app_url"]), ("https://ntfy.example.org", "http://hoerwerk.example"))
            self.assertEqual(self.admin.call("PUT", "/api/settings", {"public_url": "Https://HB.example.de/"})["public_url"],
                             "https://hb.example.de")
        finally:
            self.admin.call("PUT", "/api/sources", {"indexers": [], "sab": {}, "abs": {"url": ""}, "plex": {"url": ""}})
            self.admin.call("PUT", "/api/notify", {"url": "", "topic": "", "app_url": ""})
            self.admin.call("PUT", "/api/settings", {"public_url": ""})
            fake.close()

    def test_a_test_only_succeeds_when_the_service_answers_like_that_service(self):
        html = FakeAnswer()
        try:
            self.admin.call("PUT", "/api/sources", {
                "indexers": [{"name": "HTML", "url": html.url + "/api", "apikey": "k"}],
                "sab": {"url": html.url, "apikey": "k"}, "abs": {"url": html.url, "token": "t"},
                "plex": {"url": html.url, "token": "t"}})
            idx = self.admin.get("/api/sources")["indexers"][0]["id"]
            for kind, who in (("indexer", "HTML"), ("sab", "SABnzbd"), ("abs", "Audiobookshelf"), ("plex", "Plex")):
                r = self.admin.call("POST", "/api/sources/test", {"kind": kind, "id": idx})
                self.assertFalse(r["ok"], (kind, r))
                self.assertIn("antwortet nicht wie", r["message"], kind)
                self.assertTrue(r["message"].startswith(who + ": ") and not r["message"].startswith(f"{who}: {who}: "), r["message"])
            # plain JSON that is not what the service sends is no success either
            html.ctype, html.body = "application/json", b"{}"
            for kind in ("sab", "abs", "plex"):
                self.assertFalse(self.admin.call("POST", "/api/sources/test", {"kind": kind})["ok"], kind)
        finally:
            self.admin.call("PUT", "/api/sources", {"indexers": [], "sab": {}, "abs": {"url": ""}, "plex": {"url": ""}})
            html.close()

    def test_test_results_say_in_words_what_went_wrong(self):
        refused, broken = FakeAnswer(401, "text/plain", b""), FakeAnswer(500, "text/plain", b"")
        try:
            self.admin.call("PUT", "/api/sources", {
                "indexers": [{"name": "Indexer", "url": refused.url + "/api", "apikey": "k"}],
                "sab": {"url": refused.url, "apikey": "k"}, "abs": {"url": broken.url, "token": "t"},
                "plex": {"url": broken.url, "token": "t"}})
            idx = self.admin.get("/api/sources")["indexers"][0]["id"]
            said = {k: self.admin.call("POST", "/api/sources/test", {"kind": k, "id": idx})["message"]
                    for k in ("indexer", "sab", "abs", "plex")}
            self.assertEqual(said["sab"], "SABnzbd: Zugangsdaten falsch")
            self.assertEqual(said["indexer"], "Indexer: Zugangsdaten falsch")
            self.assertEqual(said["abs"], "Audiobookshelf: Serverfehler (500)")
            self.assertEqual(said["plex"], "Plex: Serverfehler (500)")
            for text in said.values():
                self.assertNotIn("HTTP", text)
        finally:
            self.admin.call("PUT", "/api/sources", {"indexers": [], "sab": {}, "abs": {"url": ""}, "plex": {"url": ""}})
            refused.close()
            broken.close()


class Telegram(unittest.TestCase):
    """Notifications over a Telegram bot, beside ntfy or alone."""

    @classmethod
    def setUpClass(cls):
        cls.fake = FakeTelegram()
        cls.server = Server(env={"TELEGRAM_API": cls.fake.url}).start()
        cls.admin = Client(cls.server, **ADMIN)
        cls.admin.call("POST", "/api/users", {**FAMILY, "role": "user"})
        cls.admin.call("PUT", "/api/settings", {"log_debug": True, "public_url": "https://hoerwerk.example.de",
                                                    "request_quota": 100})

    @classmethod
    def tearDownClass(cls):
        cls.server.cleanup()
        cls.fake.close()

    def setUp(self):
        self.put(url="", topic="", telegram_token=self.fake.TOKEN, telegram_chat="4711", priority=3)
        self.fake.calls.clear()
        self.fake.updates, self.fake.busy, self.fake.webhook, self.fake.page = [], 0, False, False

    def put(self, expect=200, **fields):
        return self.admin.call("PUT", "/api/notify", fields, expect=expect)

    def refused(self, **fields):
        status, body = self.put(expect=None, **fields)
        self.assertEqual(status, 400, body)
        return body["field"], body["error"]

    def try_it(self):
        r = self.admin.call("POST", "/api/notify/test", {"channel": "telegram"})
        return r["ok"], r["message"]

    def ask_for(self, who: Client, title: str) -> dict:
        return who.call("POST", "/api/requests", {"book": {"title": title, "authors": ["Theodor <Storm> & Co"], "language": "german"}})

    def test_a_message_arrives_with_its_link_and_only_text(self):
        """Names come from tags and shops: they must not become markup, and nothing in them may break the message."""
        self.ask_for(Client(self.server, **FAMILY), "Der <b>Schimmelreiter")
        body = self.admin.wait(self.fake.sent, 10, what="message about the new request")[0]
        self.assertEqual((body["chat_id"], body["parse_mode"], body["disable_notification"]), (4711, "HTML", False))
        self.assertIn("<b>", body["text"].split("\n")[0])
        self.assertIn("Der &lt;b&gt;Schimmelreiter", body["text"])
        self.assertIn("Theodor &lt;Storm&gt; &amp; Co", body["text"])
        self.assertRegex(body["text"], r'<a href="https://hoerwerk\.example\.de/requests\?id=\d+">In Hörwerk öffnen</a>$')
        self.assertTrue(body["link_preview_options"]["is_disabled"])

    def test_the_token_never_shows(self):
        """Telegram wants the token in the address: neither the log (debug on) nor an answer may repeat it."""
        self.assertEqual(self.try_it(), (True, "Testnachricht gesendet"))
        config = self.admin.get("/api/notify")
        self.assertEqual((config["telegram_token_set"], config["telegram_chat"], config["telegram_configured"]), (True, "4711", True))
        secret = self.fake.TOKEN.split(":")[1]
        for where in (json.dumps(config), json.dumps(self.admin.get("/api/logs")), self.server.output(),
                      json.dumps(self.admin.get("/api/settings/export?keys=1"))):
            self.assertNotIn(secret, where)
        self.assertIn("sendMessage", self.server.output(), "the debug log does list the call")

    def test_every_refusal_says_what_to_do(self):
        for chat, words in ((1, "Chat nicht gefunden"), (self.fake.BLOCKED, "darf dir nicht schreiben"), (self.fake.MOVED, "-1001234")):
            self.put(telegram_chat=str(chat))
            ok, message = self.try_it()
            self.assertFalse(ok)
            self.assertIn(words, message)
            self.assertNotIn("Bad Request", message)
        self.put(telegram_token="123456:ein-anderer-token-der-nicht-stimmt", telegram_chat="4711")
        self.assertEqual(self.try_it(), (False, "Telegram: Der Bot-Token stimmt nicht"))
        self.fake.page = True
        self.assertEqual(self.try_it()[0], False)

    def test_fields_are_checked_and_an_empty_chat_switches_it_off(self):
        for token in ("abc", "123456:zu kurz", "123456:../../getMe?x=aaaaaaaaaaaaaaaaaaaa"):
            self.assertEqual(self.refused(telegram_token=token)[0], "telegram_token")
        for chat in ("Anna", "12 34", "@x", "@ä-gruppe", "-"):
            self.assertEqual(self.refused(telegram_chat=chat)[0], "telegram_chat")
        self.assertEqual(self.admin.get("/api/notify")["telegram_chat"], "4711", "a refused change stores nothing")
        self.put(telegram_chat=" @hoerbuch_kanal ")
        self.assertEqual(self.try_it()[0], True)
        self.assertEqual(self.fake.sent()[-1]["chat_id"], "@hoerbuch_kanal")
        off = self.put(telegram_chat="")
        self.assertEqual((off["telegram_configured"], off["telegram_token_set"]), (False, False))
        self.assertEqual(self.refused(telegram_chat="4711")[0], "telegram_token")     # a chat alone reaches nobody
        half = self.put(telegram_token=self.fake.TOKEN)                                # the token first, the chat later
        self.assertEqual((half["telegram_configured"], half["telegram_token_set"]), (False, True))

    def test_finding_the_chat(self):
        person = {"id": 4711, "type": "private", "first_name": "Anna", "last_name": "Muster"}
        group = {"id": -100200, "type": "supergroup", "title": "Familie <3"}
        self.fake.updates = [{"update_id": 1, "message": {"chat": person, "text": "/start"}},
                             {"update_id": 2, "my_chat_member": {"chat": group}},
                             {"update_id": 3, "message": {"chat": person, "text": "Hallo"}},
                             {"update_id": 4, "poll": {}}]
        found = self.admin.call("POST", "/api/notify/telegram/chats", {})              # with the stored token
        self.assertEqual(found["bot"], "hoerwerk_test_bot")
        self.assertEqual(found["chats"], [{"id": "4711", "name": "Anna Muster", "group": False},
                                          {"id": "-100200", "name": "Familie <3", "group": True}])
        # a typed token counts before the stored one, and is not stored by looking
        status, body = self.admin.call("POST", "/api/notify/telegram/chats", {"telegram_token": "123456:ein-anderer-token-der-nicht-stimmt"},
                                       expect=None)
        self.assertEqual((status, body["field"]), (400, "telegram_token"))
        self.assertEqual(self.try_it()[0], True)
        self.fake.webhook = True
        status, body = self.admin.call("POST", "/api/notify/telegram/chats", {}, expect=None)
        self.assertEqual(status, 400)
        self.assertIn("anderes Programm", body["error"])

    def test_a_busy_telegram_loses_nothing(self):
        """Many books at once: Telegram asks for a pause – the messages come after it, in their order."""
        self.fake.busy = 2
        eva = Client(self.server, **FAMILY)
        for n in range(3):
            self.ask_for(eva, f"Wunsch Nummer {n}")
        self.admin.wait(lambda: len(self.fake.sent()) >= 5, 15, what="3 messages after 2 refusals")
        self.assertEqual([re.search(r"Wunsch Nummer \d", b["text"])[0] for b in self.fake.sent()[2:]],
                         [f"Wunsch Nummer {n}" for n in range(3)])

    def test_broken_ntfy_does_not_touch_telegram(self):
        ntfy = FakeAnswer(403)
        try:
            self.put(url=ntfy.url, topic="familie")
            self.ask_for(Client(self.server, **FAMILY), "Zwei Wege")
            self.admin.wait(lambda: self.fake.sent() and self.admin.get("/api/notify")["last_error"], 10, what="both ways tried")
            config = self.admin.get("/api/notify")
            self.assertEqual((config["last_error"], config["telegram_error"]),
                             ("ntfy: Zugang abgelehnt – Token oder Passwort prüfen", None))
            by = {c["id"]: c for c in self.admin.get("/api/diagnostics")["checks"]}
            self.assertEqual((by["ntfy"]["status"], by["ntfy"]["title"]), ("error", "ntfy: Zugang abgelehnt – Token oder Passwort prüfen"))
            self.assertEqual((by["telegram"]["status"], by["telegram"]["title"]), ("ok", "Telegram eingerichtet"))
        finally:
            ntfy.close()
        self.put(url="", topic="")
        ids = [c["id"] for c in self.admin.get("/api/diagnostics")["checks"]]
        self.assertNotIn("ntfy", ids, "Telegram alone is enough: no hint about a missing ntfy")

    def test_quiet_messages_and_a_link_in_the_home_network(self):
        self.put(priority=2, app_url="http://tower:8080")
        try:
            self.assertTrue(self.try_it()[0])
            self.ask_for(Client(self.server, **FAMILY), "Leise")
            body = self.admin.wait(lambda: [b for b in self.fake.sent() if "Leise" in b["text"]], 10, what="message")[0]
            self.assertTrue(body["disable_notification"])
            # Telegram makes no link of a name without a dot: the address stays readable instead
            self.assertRegex(body["text"], r"\nhttp://tower:8080/requests\?id=\d+$")
        finally:
            self.put(app_url="")

    def test_everyone_has_their_own_chat(self):
        eva = Client(self.server, **FAMILY)
        prefs = eva.get("/api/auth/prefs")
        self.assertEqual((prefs["telegram_chat"], prefs["telegram"], prefs["ntfy_server"]), ("", True, False))
        status, _ = eva.call("PUT", "/api/auth/prefs", {"telegram_chat": "mein chat"}, expect=None)
        self.assertEqual(status, 400)
        self.assertEqual(eva.call("PUT", "/api/auth/prefs", {"telegram_chat": "815"})["telegram_chat"], "815")
        tried = eva.call("POST", "/api/auth/prefs/test", {"telegram_chat": "816"})
        self.assertTrue(tried["ok"], tried)
        self.assertEqual(self.fake.sent()[-1]["chat_id"], 816)
        blocked = eva.call("POST", "/api/auth/prefs/test", {"telegram_chat": str(self.fake.BLOCKED)})
        self.assertFalse(blocked["ok"])
        rid = self.ask_for(eva, "Abgelehntes Buch")["id"]
        self.admin.call("POST", f"/api/requests/{rid}/decline", {"reason": "Haben wir schon"})
        own = self.admin.wait(lambda: [b for b in self.fake.sent() if b["chat_id"] == 815], 10, what="message to the requester")[0]
        self.assertIn("Abgelehntes Buch", own["text"])
        self.assertIn(f"/requests?id={rid}", own["text"])
        self.put(telegram_chat="")
        self.assertFalse(eva.get("/api/auth/prefs")["telegram"])


class System(ContractTest):
    def test_diagnostics_and_system(self):
        d = self.admin.get("/api/diagnostics")
        ids = [c["id"] for c in d["checks"]]
        for want in ("ip", "proxy", "public_url", "hosts", "totp", "totp_required", "authlog", "blocked",
                     "dir-Eingang", "dir-Bibliothek", "dir-Konfiguration", "indexers", "ntfy", "audible",
                     "version", "ffmpeg", "sandbox", "queues"):
            self.assertIn(want, ids)
        by = {c["id"]: c for c in d["checks"]}
        self.assertEqual(by["ip"]["title"], "Hörwerk sieht dich als 127.0.0.1")
        if not self.admin.get("/api/sources")["on"]:                        # downloads off: one line, no SABnzbd line
            self.assertEqual(by["indexers"]["status"], "info")
            self.assertNotIn("sab", ids)
        self.assertEqual((by["authlog"]["status"], by["blocked"]["status"]), ("ok", "ok"))
        self.assertEqual(by["totp"]["status"], "warn")                     # the admin has no second factor
        self.assertEqual(by["dir-Eingang"]["status"], "ok")
        self.assertEqual(by["ffmpeg"]["status"], "ok")
        for c in d["checks"]:
            self.assertEqual(sorted(k for k in c if k not in ("link", "link_text", "help")),
                             ["detail", "group", "hint", "id", "status", "title"])
            self.assertIn(c["status"], ("ok", "warn", "error", "info"))
        self.assertEqual(sorted(d["services"]), ["abs", "indexers", "plex", "sab"])
        # behind an untrusted proxy the HTTPS line points at the proxy error instead of a second warning
        behind = self.admin.call("GET", "/api/diagnostics", headers={"X-Forwarded-For": "203.0.113.9",
                                                                    "X-Forwarded-Proto": "https"})
        by = {c["id"]: c for c in behind["checks"]}
        self.assertEqual((by["proxy"]["status"], by["proxy"]["hint"]), ("error", "TRUSTED_PROXIES=127.0.0.1"))
        self.assertEqual((by["https"]["status"], by["https"]["hint"]), ("info", ""))
        self.assertEqual(d["version"], self.admin.get("/api/health")["version"])
        sysinfo = self.admin.get("/api/system")
        self.assertEqual(sorted(sysinfo), ["commit", "ffmpeg", "queues", "sandbox", "version"])
        self.assertIsNone(sysinfo["commit"])                                # only an image knows its commit
        self.assertTrue({"mode", "landlock_abi", "active", "network_blocked"} <= set(sysinfo["sandbox"]))
        self.assertEqual(sorted(sysinfo["queues"]), ["encode", "io"])
        self.assertEqual(self.family().call("GET", "/api/diagnostics", expect=None)[0], 403)

    def test_first_steps_for_the_admin(self):
        s = self.admin.get("/api/setup")
        steps = {x["id"]: x for x in s["steps"]}
        self.assertEqual(list(steps), ["folders", "media", "first_book", "totp", "family"])
        self.assertTrue(steps["folders"]["done"])                          # the test folders are there and writable
        self.assertFalse(steps["media"]["done"])                           # no Audiobookshelf, no Plex
        self.assertFalse(steps["totp"]["done"])
        self.assertEqual(steps["first_book"]["done"], s["books"] > 0)
        self.assertEqual([k for k, x in steps.items() if x["optional"]], ["family"])
        self.assertEqual(s["open"], sum(1 for x in steps.values() if not x["done"] and not x["optional"]))
        self.assertFalse(s["hidden"])
        # folded away per account, and back
        self.admin.call("PUT", "/api/auth/prefs", {"setup_hidden": True})
        self.assertTrue(self.admin.get("/api/setup")["hidden"])
        self.admin.call("PUT", "/api/auth/prefs", {"setup_hidden": False})
        self.assertFalse(self.admin.get("/api/setup")["hidden"])
        self.assertEqual(self.family().call("GET", "/api/setup", expect=None)[0], 403)

    def test_bin_shows_its_size_and_empties_on_request(self):
        """_fertig and _ersetzt are the bin: 30 days on a new install, its size in the health check, emptied by hand."""
        self.assertEqual(self.admin.get("/api/settings")["bin_days"], 30)
        inbox = self.server.inbox
        for rel, size in (("_fertig/Anna Autorin - Alt/01.mp3", 1500), ("_ersetzt/Anna Autorin/Alt/Alt.m4b", 2500)):
            os.makedirs(os.path.dirname(os.path.join(inbox, rel)), exist_ok=True)
            with open(os.path.join(inbox, rel), "wb") as f:
                f.write(b"x" * size)
        b = self.admin.get("/api/bin")
        self.assertEqual((b["items"], b["bytes"], b["days"]), (2, 4000, 30))
        self.assertEqual([x["name"] for x in b["bins"]], ["_fertig", "_ersetzt"])
        check = next(c for c in self.admin.get("/api/diagnostics")["checks"] if c["id"] == "bin")
        self.assertEqual(check["group"], "storage")
        self.assertIn("30", check["detail"])
        self.assertTrue(check["link"].startswith("/settings/library"))
        fam = self.family()
        self.assertEqual(fam.call("GET", "/api/bin", expect=None)[0], 403)
        self.assertEqual(fam.call("POST", "/api/bin/empty", expect=None)[0], 403)
        self.assertTrue(os.path.isfile(os.path.join(inbox, "_fertig/Anna Autorin - Alt/01.mp3")))
        out = self.admin.call("POST", "/api/bin/empty")
        self.assertEqual((out["removed"], out["freed"]), (2, 4000))
        self.assertEqual(self.admin.get("/api/bin")["items"], 0)
        self.assertTrue(os.path.isdir(os.path.join(inbox, "_fertig")))   # the folders stay, only their content goes
        self.assertIn("bin_emptied", [e["action"] for e in self.admin.get("/api/audit")["entries"]])
        self.admin.call("PUT", "/api/settings", {"bin_days": "7"})
        self.assertEqual(self.admin.get("/api/bin")["days"], 7)
        self.admin.call("PUT", "/api/settings", {"bin_days": 30})
        # a NAS share with its own recycle bin (Synology): old files go there, no second bin
        self.assertEqual(self.admin.get("/api/bin")["nas"], [])
        os.makedirs(os.path.join(inbox, "#recycle"))
        try:
            self.assertEqual(self.admin.get("/api/bin")["nas"], [os.path.join(inbox, "#recycle")])
            ids = {c["id"] for c in self.admin.get("/api/diagnostics")["checks"]}
            self.assertIn("nas-bin", ids)
            self.assertNotIn("bin", ids)                                    # ours is empty: not shown
            self.admin.call("PUT", "/api/settings", {"bin_nas": False})
            self.assertEqual(self.admin.get("/api/bin")["nas"], [])
        finally:
            self.admin.call("PUT", "/api/settings", {"bin_nas": True})
            os.rmdir(os.path.join(inbox, "#recycle"))

    def test_discover_refuses_odd_requests(self):
        """Entdecken: only its three sections, only store genres (digits) – nothing is looked up for the rest.
        No genre at all on "Nach Genre" is the list across the whole catalogue."""
        fam = self.family()
        self.assertEqual(fam.call("GET", "/api/discover?section=everything", expect=None)[0], 400)
        self.assertEqual(fam.get("/api/discover?section=genre&genre=abc"),
                         {"items": [], "updated": None, "error": None, "running": False})
        everything = fam.get("/api/discover?section=genre")
        self.assertIsInstance(everything["items"], list)
        self.assertIn("running", everything)
        self.assertEqual(self.admin.call("POST", "/api/discover/refresh", {"section": "nope"}, expect=None)[0], 400)
        self.assertEqual(self.admin.call("POST", "/api/discover/refresh", {"section": "genre", "genre": "../1"},
                                         expect=None)[0], 400)
        self.assertEqual(fam.call("POST", "/api/discover/refresh", {"section": "foryou"}, expect=None)[0], 403)


    def test_cover_cache_and_book_detail_refuse_odd_requests(self):
        """Covers: only https addresses of public hosts (never the LAN or this machine), only real pictures. Details: only a real ASIN."""
        fam = self.family()
        for bad in ("", "http://example.org/a.jpg", "ftp://x/y.jpg", "https://127.0.0.1/a.jpg", "https://localhost/a.png",
                    "https://10.0.0.5/a.jpg", "https://user:pw@example.org/a.jpg", "https://example.org/a b.jpg"):
            status = fam.call("GET", "/api/cover?u=" + urllib.parse.quote(bad, safe=""), expect=None)[0]
            self.assertIn(status, (400, 502), bad)
        self.assertEqual(fam.call("GET", "/api/cover", expect=None)[0], 400)
        for q in ("", "?asin=abc", "?asin=B0TEST0001&region=xx", "?asin=B0TEST00%2F1"):
            self.assertEqual(fam.call("GET", "/api/book/detail" + q, expect=None)[0], 400, q)


class Requests(ContractTest):
    BOOK = {"asin": "B0VERTRAG1", "title": "Der Vertrag", "authors": ["Anna Autorin"], "language": "german",
            "runtime_min": 300}

    def test_family_asks_admin_declines(self):
        eva = self.family()
        item = eva.call("POST", "/api/requests", {"book": self.BOOK})
        self.assertEqual(item["book"]["title"], "Der Vertrag")
        self.assertIn(item["status"], ("pending", "searching"))
        self.assertIn(item["id"], [r["id"] for r in eva.get("/api/requests")["items"]])
        self.assertEqual(eva.get("/api/requests/keys")["keys"] and True, True)
        status, _ = eva.call("POST", "/api/requests", {"book": self.BOOK}, expect=None)
        self.assertIn(status, (400, 409))                                  # the same book twice
        self.admin.call("POST", f'/api/requests/{item["id"]}/decline', {"reason": "gibt es schon"})
        self.assertEqual(eva.get(f'/api/requests/{item["id"]}')["status"], "declined")
        # a declined request is counted as declined only – not as a book asked for (the month chart leaves it out too)
        before = eva.get("/api/stats?period=all")["me"]
        other = eva.call("POST", "/api/requests", {"book": {**self.BOOK, "asin": "B0VERTRAG9", "title": "Die Absage"}})
        self.admin.call("POST", f'/api/requests/{other["id"]}/decline', {})
        stats = eva.get("/api/stats?period=all")
        self.assertEqual([stats["me"][k] - before[k] for k in ("books", "declined", "minutes")], [0, 1, 0])
        self.assertEqual(stats["total"]["books"], sum(m["books"] for m in stats["months"]))

    def test_a_request_refuses_nonsense(self):
        base = {"title": "Unsinn", "authors": ["Anna Autorin"]}
        for extra in ({"asin": "<b>X</b>"}, {"runtime_min": -5}, {"runtime_min": "lang"}):
            status, body = self.admin.call("POST", "/api/requests", {"book": {**base, **extra}}, expect=None)
            self.assertEqual(status, 400, (extra, body))
            self.assertTrue(body["error"], body)
        item = self.admin.call("POST", "/api/requests", {"book": {**base, "asin": "B0UNSINN01", "authors": "Bob"}})
        self.assertEqual(item["book"]["authors"], ["Bob"])                  # a name, not its letters

    def test_a_request_waiting_for_approval_is_fulfilled_when_its_book_is_filed(self):
        eva = self.family()
        book = {"asin": "B0SCHONDA1", "title": "Schon Da", "authors": ["Anna Autorin"], "language": "german", "runtime_min": 1}
        item = eva.call("POST", "/api/requests", {"book": book})
        self.assertEqual(item["status"], "pending")
        deliver(self.server.inbox, "Anna Autorin - Schon Da",
                {"01.mp3": {"artist": "Anna Autorin", "album_artist": "Anna Autorin", "album": "Schon Da", "title": "Eins",
                            "track": "1", "genre": "Hörbuch"}})
        done = self.admin.wait(lambda: (lambda r: r if r["status"] == "available" else None)(eva.get(f'/api/requests/{item["id"]}')),
                               60, what="the request fulfilled without an approval")
        self.assertEqual(done["status"], "available")

    def test_deleting_an_account_takes_its_recent_requests_along(self):
        pw = "Spam Dose Keller Lampe 9"
        uid = self.admin.call("POST", "/api/users", {"name": "Spammer", "password": pw, "role": "user"})["id"]
        spam = Client(self.server, "Spammer", pw)
        ids = [spam.call("POST", "/api/requests", {"book": {**self.BOOK, "asin": f"B0SPAM000{n}", "title": f"Mist {n}"}})["id"]
               for n in range(2)]
        # nothing goes without asking: "keep" counts nothing, the plan names what would go
        self.assertEqual(self.admin.get(f"/api/users/{uid}/purge")["requests"], 0)
        plan = self.admin.get(f"/api/users/{uid}/purge?requests=recent&days=1")
        self.assertEqual((plan["requests"], plan["books"]), (2, 0))
        self.assertIn("Mist 1", plan["titles"])
        for bad in ("requests=recent", "requests=recent&days=0", "requests=recent&days=x", "requests=bogus"):
            self.assertEqual(self.admin.call("GET", f"/api/users/{uid}/purge?{bad}", expect=None)[0], 400, bad)
            self.assertEqual(self.admin.call("DELETE", f"/api/users/{uid}?{bad}", expect=None)[0], 400, bad)
        out = self.admin.call("DELETE", f"/api/users/{uid}?requests=all&files=1")
        self.assertEqual((out["requests"], out["books"]), (2, 0))
        left = [r["id"] for r in self.admin.get("/api/requests")["items"]]
        self.assertFalse(set(ids) & set(left))

    def test_following_authors_and_narrators(self):
        """Every account follows for itself; books of a person are requested together and count once."""
        eva = self.family()
        f = eva.call("POST", "/api/follows", {"kind": "author", "name": "  Klara   Klang ", "language": "de"})
        self.assertEqual((f["name"], f["kind"], f["language"], f["auto"]), ("Klara Klang", "author", "de", True))
        again = eva.call("POST", "/api/follows", {"kind": "author", "name": "Klara Klang"})
        self.assertEqual(again["id"], f["id"])                                     # no second follow
        n = eva.call("POST", "/api/follows", {"kind": "narrator", "name": "Rudi Ruhig", "auto": False})
        eva.call("POST", "/api/follows", {"kind": "publisher", "name": "Verlag"}, expect=400)
        eva.call("PUT", f'/api/follows/{n["id"]}', {"auto": True})
        mine = {x["name"]: x for x in eva.get("/api/follows")["follows"]}
        self.assertEqual(set(mine), {"Klara Klang", "Rudi Ruhig"})
        self.assertTrue(mine["Rudi Ruhig"]["auto"])
        self.assertNotIn("seen", mine["Klara Klang"])                              # internals stay on the server
        self.assertEqual(self.admin.get("/api/follows")["follows"], [])           # the admin's own list
        self.admin.call("DELETE", f'/api/follows/{f["id"]}', expect=404)           # not theirs to remove
        eva.call("DELETE", f'/api/follows/{f["id"]}')
        self.assertEqual([x["name"] for x in eva.get("/api/follows")["follows"]], ["Rudi Ruhig"])
        # books of a person as one request: one group, counted once for the monthly limit
        books = [{"asin": f"B0KLANG00{i}", "title": f"Klang {i}", "authors": ["Klara Klang"], "language": "german"} for i in (1, 2)]
        before = eva.get("/api/requests")["quota"]["used"]
        out = self.admin.call("POST", "/api/requests/series", {"series": {"kind": "author", "title": "Klara Klang"}, "books": books})
        self.assertEqual(out["group"]["kind"], "author")
        self.assertEqual(len(out["items"]), 2)
        self.assertTrue(all(not i["book"].get("series") for i in out["items"]))   # no made-up series
        out = eva.call("POST", "/api/requests/series", {"series": {"kind": "narrator", "title": "Rudi Ruhig"},
                                                        "books": [{**books[0], "asin": "B0RUHIG001", "title": "Ruhig 1"},
                                                                  {**books[1], "asin": "B0RUHIG002", "title": "Ruhig 2"}]})
        self.assertEqual(eva.get("/api/requests")["quota"]["used"], before + 1)

    def test_search_finds_the_book_and_sends_it_to_sabnzbd(self):
        """Indexer and SABnzbd (a local fake): the request finds the right release; keys never reach the browser."""
        size = 300 * 60 * 128000 // 8
        fake = FakeUsenet([{"title": "Bert.Andere-Der.Vertrag.German.M4B", "size": size},          # other author
                           {"title": "Anna.Autorin-Der.Vertrag.German.M4B", "size": size},
                           {"title": "Anna.Autorin-Der.Vertrag.English.M4B", "size": size}])       # other language
        try:
            saved = self.admin.call("PUT", "/api/sources", {
                "indexers": [{"name": "Fake", "url": fake.url, "apikey": "indexerkey123"}],
                "sab": {"url": fake.url, "apikey": "sabkey123456", "category": "hoerbuecher"}})
            self.assertEqual(saved["configured"], {"indexers": 1, "sab": True})
            self.assertTrue(saved["sab"]["apikey_set"])
            idx = saved["indexers"][0]
            self.assertEqual(self.admin.call("POST", "/api/sources/test", {"kind": "sab"}),
                             {"ok": True, "message": "SABnzbd 4.5.0"})
            self.assertTrue(self.admin.call("POST", "/api/sources/test", {"kind": "indexer", "id": idx["id"]})["ok"])
            book = {**self.BOOK, "asin": "B0VERTRAG2"}
            item = self.admin.call("POST", "/api/requests", {"book": book})
            self.assertEqual(item["status"], "searching")                     # admins need no approval

            def sent():
                r = self.admin.get(f'/api/requests/{item["id"]}')
                return r if r["status"] == "downloading" else None
            r = self.admin.wait(sent, 30, what="release sent")
            self.assertEqual(r["release"], "Anna.Autorin-Der.Vertrag.German.M4B")
            self.assertEqual(len(fake.added), 1)
            self.assertTrue(fake.added[0]["name"].endswith("/getnzb/1?r=secretkey123"))
            self.assertEqual((fake.added[0]["cat"], fake.added[0]["apikey"]), ("hoerbuecher", "sabkey123456"))
            mine = next(x for x in self.admin.get("/api/requests")["items"] if x["id"] == item["id"])
            self.assertEqual(mine["live"], {"kind": "download", "state": "Downloading", "done": False, "progress": 0.42,
                                            "mb": 500.0, "mbleft": 290.0, "left": "0:12:30", "speed": 5120.0,
                                            "paused": False})
            downloads = self.admin.get("/api/downloads")
            self.assertEqual([d["name"] for d in downloads["items"]], ["Anna.Autorin-Der.Vertrag.German.M4B"])
            found = self.admin.call("POST", f'/api/requests/{item["id"]}/releases', {})
            verdicts = {x["title"]: x["verdict"]["ok"] for x in found["results"]}
            self.assertEqual(verdicts, {"Anna.Autorin-Der.Vertrag.German.M4B": True,
                                        "Bert.Andere-Der.Vertrag.German.M4B": False,
                                        "Anna.Autorin-Der.Vertrag.English.M4B": False})
            for path in ("/api/sources", f'/api/requests/{item["id"]}', "/api/requests", "/api/downloads"):
                body = json.dumps(self.admin.get(path))
                for secret in ("indexerkey123", "sabkey123456", "secretkey123"):
                    self.assertNotIn(secret, body, path)
            self.assertNotIn("secretkey123", json.dumps(found))
        finally:
            self.admin.call("PUT", "/api/sources", {"indexers": [], "sab": {}})
            fake.close()


    def usenet(self, *releases, size=300 * 60 * 128000 // 8) -> FakeUsenet:
        """An indexer that finds like a real one, and a SABnzbd, set up until the end of the test."""
        fake = FakeUsenet([{"title": r, "size": size} for r in releases], strict=True)
        self.addCleanup(fake.close)
        self.addCleanup(self.admin.call, "PUT", "/api/sources", {"indexers": [], "sab": {}})
        self.admin.call("PUT", "/api/sources", {
            "indexers": [{"name": "Fake", "url": fake.url, "apikey": "indexerkey123"}],
            "sab": {"url": fake.url, "apikey": "sabkey123456", "category": "hoerbuecher"}})
        return fake

    def searched(self, book: dict) -> dict:
        """Asks for the book and waits for the end of its first search."""
        item = self.admin.call("POST", "/api/requests", {"book": {**self.BOOK, **book}})

        def done():
            r = self.admin.get(f'/api/requests/{item["id"]}')
            return r if r.get("last_search") and len(r["history"]) > len(item["history"]) else None
        return self.admin.wait(done, 30, what="first search")

    def test_a_reviewed_download_thrown_out_of_the_inbox_tells_its_request_at_once(self):
        """Deleted or ignored while it waits for a decision: that release is blocked and the search goes on –
        not six hours later with "never arrived in the inbox"."""
        for action, title, said in (("delete-source", "Der Löschfall", "gelöscht"), ("ignore", "Der Ignorierfall", "ignoriert")):
            with self.subTest(action):
                release = f"Anna Autorin - {title}"
                self.usenet(release)
                r = self.searched({"asin": f"B0{action[:6].upper()}1", "title": title, "authors": ["Anna Autorin"]})
                self.assertEqual((r["status"], r["release"]), ("downloading", release))
                # track numbers against the order of the file names: a person looks first
                deliver(self.server.inbox, release, {"01.mp3": {"track": "2"}, "02.mp3": {"track": "1"}})

                def in_review(name=release):
                    return next((j for j in self.admin.get("/api/audiobooks")["jobs"]
                                 if j["name"] == name and j["status"] == "review"), None)
                job = self.admin.wait(in_review, 60, what="the download waiting for a decision")
                self.assertEqual(job["hints"]["request_id"], r["id"])
                self.admin.call("POST", f'/api/audiobooks/{job["id"]}/{action}')
                after = self.admin.get(f'/api/requests/{r["id"]}')
                self.assertIn(after["status"], ("searching", "pending"), after["history"])
                texts = " ".join(h["text"] for h in after["history"])
                self.assertIn(f"Download von Hand {'aus dem' if action == 'delete-source' else 'im'} Eingang {said}", texts)

    def test_the_release_is_found_by_the_title_proper(self):
        """The shop's title is a whole sentence, the release carries only its beginning."""
        fake = self.usenet("James Clear - Atomic Habits English", "James Clear - Die 1% Methode (ungekuerzt) MP3")
        r = self.searched({"asin": "B0METHODE1", "authors": ["James Clear"],
                           "title": "Die 1%-Methode – Minimale Veränderung, maximale Wirkung"})
        self.assertEqual((r["status"], r["release"]), ("downloading", "James Clear - Die 1% Methode (ungekuerzt) MP3"))
        self.assertEqual(len(fake.searches()), 1, fake.searches())             # and with the first search

    def test_a_release_that_may_be_another_book_waits_for_a_person(self):
        fake = self.usenet("Anna Autorin - Nachtzug - Weihnachtsfolge")
        r = self.searched({"asin": "B0NACHTZUG", "title": "Nachtzug"})
        self.assertEqual((r["status"], fake.added), ("searching", []))
        self.assertIn("1 mögliches Release", r["history"][-1]["text"])
        self.assertIn("„Weihnachtsfolge“ im Namen", r["history"][-1]["text"])
        found = self.admin.call("POST", f'/api/requests/{r["id"]}/releases', {})
        verdict = found["results"][0]["verdict"]
        self.assertEqual((verdict["ok"], verdict["doubt"]), (True, "„Weihnachtsfolge“ im Namen"))
        self.assertIsInstance(found["editions"], list)                          # the window shows the other recordings
        # picked by hand it is loaded
        got = self.admin.call("POST", f'/api/requests/{r["id"]}/grab', {"release_id": found["results"][0]["id"],
                                                                         "title": found["results"][0]["title"]})
        self.assertEqual(got["status"], "downloading")

    def test_the_search_goes_on_until_a_release_is_certain(self):
        """The first round finds only a doubtful one – the next round finds the right one, under the second author."""
        self.usenet("Anna Autorin - Nachtfahrt - Weihnachtsfolge", "Bert Beispiel - Nachtfahrt - German - MP3")
        r = self.searched({"asin": "B0NACHTFA1", "title": "Nachtfahrt", "authors": ["Anna Autorin", "Bert Beispiel"]})
        self.assertEqual((r["status"], r.get("release")), ("downloading", "Bert Beispiel - Nachtfahrt - German - MP3"))

    def test_an_uploaded_nzb_is_sent_for_the_request(self):
        """An NZB file found by hand: uploaded for the request, it goes to SABnzbd and the request follows it."""
        fake = FakeUsenet([])
        nzb = ('<?xml version="1.0"?><nzb xmlns="http://www.newzbin.com/DTD/2003/nzb"><head>'
               '<meta type="name">Anna Autorin - Die Datei</meta></head><file subject="x"><segments>'
               '<segment bytes="1" number="1">abc@example</segment></segments></file></nzb>')
        try:
            self.admin.call("PUT", "/api/sources", {
                "indexers": [], "sab": {"url": fake.url, "apikey": "sabkey123456", "category": "hoerbuecher"}})
            item = self.admin.call("POST", "/api/requests", {"book": {**self.BOOK, "asin": "B0NZBDATEI", "title": "Die Datei"}})
            status, body = self.admin.call("POST", f'/api/requests/{item["id"]}/nzb', {"name": "x.nzb", "nzb": "kein xml"}, expect=None)
            self.assertEqual(status, 400, body)
            status, _ = self.family().call("POST", f'/api/requests/{item["id"]}/nzb', {"name": "a.nzb", "nzb": nzb}, expect=None)
            self.assertIn(status, (403, 404))                                 # only who may search
            r = self.admin.call("POST", f'/api/requests/{item["id"]}/nzb', {"name": "Anna.Autorin-Die.Datei.German.nzb", "nzb": nzb})
            self.assertEqual(r["status"], "downloading", r)
            self.assertEqual(r["release"], "Anna.Autorin-Die.Datei.German")
            self.assertEqual(len(fake.added), 1)
            added = fake.added[0]
            self.assertEqual((added["mode"], added["cat"], added["nzbname"]), ("addfile", "hoerbuecher", "Anna.Autorin-Die.Datei.German"))
            self.assertIn("<segment", added["file"])
            self.assertIn("NZB hochgeladen", r["history"][-1]["text"])
            status, _ = self.admin.call("POST", f'/api/requests/{item["id"]}/nzb', {"name": "b.nzb", "nzb": nzb}, expect=None)
            self.assertEqual(status, 409)                                     # one download per request
            self.assertNotIn("sabkey123456", json.dumps(r))
        finally:
            self.admin.call("PUT", "/api/sources", {"indexers": [], "sab": {}})
            fake.close()

    def test_better_release_replaces_a_book_that_is_there(self):
        """A book that is there can be searched again: automatically only a clearly better release is taken,
        in the release window any pick counts; the download replaces the book (the old copy is archived)."""
        tags = {"artist": "Ulla Umbau", "album_artist": "Ulla Umbau", "album": "Altes Hoerbuch", "title": "Teil 1"}
        deliver(self.server.inbox, "Ulla Umbau - Altes Hoerbuch", {"01.mp3": tags})

        def filed(name):
            def check():
                j = next((j for j in self.admin.get("/api/audiobooks")["jobs"] if j["name"] == name), None)
                return j if j and j["status"] in ("done", "failed", "review") else None
            return self.admin.wait(check, 90, what=f"{name} filed")
        old = filed("Ulla Umbau - Altes Hoerbuch")
        self.assertEqual(old["status"], "done", old)
        rel = os.path.relpath(os.path.dirname(old["dest"]), self.server.library)
        release = "Ulla.Umbau-Altes.Hoerbuch.German.M4B"
        fake = FakeUsenet([{"title": release, "size": 300 * 60 * 128000 // 8}])
        try:
            self.admin.call("PUT", "/api/sources", {
                "indexers": [{"name": "Fake", "url": fake.url, "apikey": "indexerkey123"}],
                "sab": {"url": fake.url, "apikey": "sabkey123456", "category": "hoerbuecher"}})
            item = self.admin.call("POST", "/api/library/upgrade", {"path": rel})
            self.assertEqual(item["upgrade"]["path"], rel)
            self.assertGreater(item["upgrade"]["have"]["kbps"], 0)
            status, _ = self.admin.call("POST", "/api/library/upgrade", {"path": rel}, expect=None)
            self.assertEqual(status, 409)                                    # one search per book at a time
            status, _ = self.family().call("POST", "/api/library/upgrade", {"path": rel}, expect=None)
            self.assertEqual(status, 403)

            # automatically: the release fits, but without a runtime nobody can tell it is better – not taken
            def searched():
                r = self.admin.get(f'/api/requests/{item["id"]}')
                return r if r.get("last_search") else None
            r = self.admin.wait(searched, 30, what="first search")
            self.assertEqual(r["status"], "searching")
            self.assertIn("keins besser als das vorhandene", r["history"][-1]["text"])
            self.assertEqual(fake.added, [])
            # by hand: the release window says how it compares, and the pick is taken
            found = self.admin.call("POST", f'/api/requests/{item["id"]}/releases', {})
            self.assertEqual(found["results"][0]["verdict"]["notes"][0], "nicht besser als vorhanden")
            got = self.admin.call("POST", f'/api/requests/{item["id"]}/grab',
                                  {"release_id": found["results"][0]["id"], "title": release})
            self.assertEqual(got["status"], "downloading")
            self.assertEqual(len(fake.added), 1)
            # the download arrives: it replaces the book, the old copy steps aside
            deliver(self.server.inbox, release, {"01.mp3": tags, "02.mp3": {**tags, "title": "Teil 2"}})
            new = filed(release)
            self.assertEqual(new["status"], "done", new)
            self.assertEqual(new["duplicate"]["why"], "upgrade")
            self.assertTrue(os.path.isfile(new["dest"]))
            archived = os.path.join(self.server.inbox, "_ersetzt", rel, os.path.basename(old["dest"]))
            self.assertTrue(os.path.isfile(archived), "the old copy is archived")
            books = self.admin.get("/api/library/books?q=umbau")["books"]
            self.assertEqual(len(books), 1)

            def done():
                r = self.admin.get(f'/api/requests/{item["id"]}')
                return r if r["status"] == "available" else None
            self.admin.wait(done, 30, what="request available")
        finally:
            self.admin.call("PUT", "/api/sources", {"indexers": [], "sab": {}})
            fake.close()


class Pipeline(ContractTest):
    """The core promise: a download in the inbox becomes a tagged M4B with chapters in the library."""

    def library_files(self):
        out = []
        for base, _, files in os.walk(self.server.library):
            out += [os.path.relpath(os.path.join(base, f), self.server.library) for f in files]
        return sorted(out)

    def test_inbox_to_library(self):
        tags = {"artist": "Theodor Storm", "album_artist": "Theodor Storm", "album": "Der Schimmelreiter",
                "genre": "Hörbuch", "date": "1888"}
        deliver(self.server.inbox, "Theodor Storm - Der Schimmelreiter", {
            "01.mp3": {**tags, "title": "Teil 1", "track": "1"}, "02.mp3": {**tags, "title": "Teil 2", "track": "2"}})
        self.admin.call("POST", "/api/audiobooks/scan")

        def filed():
            jobs = self.admin.get("/api/audiobooks")["jobs"]
            job = next((j for j in jobs if j["name"] == "Theodor Storm - Der Schimmelreiter"), None)
            if job and job["status"] in ("failed", "review"):
                raise AssertionError(job)
            return job if job and job["status"] == "done" else None
        job = self.admin.wait(filed, 90, what="job done")
        m4b = [f for f in self.library_files() if f.endswith(".m4b")]
        self.assertEqual(m4b, ["Theodor Storm/Der Schimmelreiter/Der Schimmelreiter.m4b"])
        probe = json.loads(subprocess.run(
            ["ffprobe", "-v", "error", "-print_format", "json", "-show_format", "-show_chapters",
             os.path.join(self.server.library, m4b[0])], capture_output=True, text=True, check=True).stdout)
        self.assertEqual(len(probe["chapters"]), 2)
        tags = {k.lower(): v for k, v in probe["format"]["tags"].items()}
        self.assertEqual(tags.get("album"), "Der Schimmelreiter")
        self.assertIn("Theodor Storm", tags.get("artist", ""))
        self.assertTrue(os.path.isfile(os.path.join(self.server.library, os.path.dirname(m4b[0]), "metadata.json")))
        self.assertFalse(os.path.exists(os.path.join(self.server.inbox, "Theodor Storm - Der Schimmelreiter")))
        books = self.admin.get("/api/library/books?q=Schimmelreiter")
        self.assertEqual([b["title"] for b in books["books"]], ["Der Schimmelreiter"])
        self.assertEqual(job["dest"], os.path.join(self.server.library, m4b[0]))

    def test_upload_lands_in_the_inbox(self):
        src = os.path.join(self.server.dir, "upload.mp3")
        tone(src, tags={"artist": "Max Muster", "album": "Hochgeladen"})
        data = open(src, "rb").read()
        uid = self.admin.call("POST", "/api/upload")["id"]
        status, _, body = self.server.request("PUT", f"/api/upload/{uid}?path={quote('Max Muster - Hochgeladen/01.mp3')}",
                                              raw=data, headers={**OWN, "Content-Type": "application/octet-stream"},
                                              cookie=self.admin.cookie)
        self.assertEqual(status, 200, body)
        status, _, _ = self.server.request("PUT", f"/api/upload/{uid}?path={quote('A/run.sh')}", raw=b"#!/bin/sh",
                                           headers=OWN, cookie=self.admin.cookie)
        self.assertEqual(status, 400)                                     # only audio, covers, Hörwerk's text files
        names = self.admin.call("POST", f"/api/upload/{uid}/finish")["names"]
        self.assertEqual(names, ["Max Muster - Hochgeladen"])
        self.admin.wait(lambda: any(j["name"] == "Max Muster - Hochgeladen" for j in self.admin.get("/api/audiobooks")["jobs"]),
                        30, what="upload becomes a job")


class Processing(ContractTest):
    """The pipeline's other paths: duplicates, broken downloads, packs, own data, taking a book back."""

    TAGS = {"artist": "Anna Autorin", "album_artist": "Anna Autorin", "genre": "Hörbuch"}

    def job(self, name: str, until=("done", "failed", "review", "cancelled"), seconds: float = 90) -> dict:
        def find():
            j = next((j for j in self.admin.get("/api/audiobooks")["jobs"] if j["name"] == name), None)
            return j if j and j["status"] in until else None
        return self.admin.wait(find, seconds, what=f"{name} in {until}")

    def book(self, name: str, album: str, n: int = 1, extra: dict = None) -> None:
        deliver(self.server.inbox, name, {f"{i + 1:02d}.mp3": {**self.TAGS, "album": album, "title": f"Teil {i + 1}",
                                                               "track": str(i + 1), **(extra or {})} for i in range(n)})

    def test_duplicate_is_asked_then_replaced(self):
        self.book("Anna Autorin - Doppelt", "Doppelt")
        first = self.job("Anna Autorin - Doppelt")
        self.assertEqual(first["status"], "done", first)
        self.book("Anna Autorin - Doppelt (neu)", "Doppelt", n=2)
        second = self.job("Anna Autorin - Doppelt (neu)")
        self.assertEqual(second["status"], "review")
        self.assertEqual(second["duplicate"]["path"], "Anna Autorin/Doppelt")
        self.assertEqual(second["duplicate"]["why"], "title")
        self.assertEqual(sorted(second["duplicate"]["quality"]), ["new", "old"])
        self.admin.call("POST", f'/api/audiobooks/{second["id"]}/duplicate', {"action": "replace"})
        done = self.job("Anna Autorin - Doppelt (neu)", until=("done", "failed"))
        self.assertEqual(done["status"], "done", done)
        self.assertEqual(done["dest"], os.path.join(self.server.library, "Anna Autorin", "Doppelt", "Doppelt.m4b"))
        moved = os.path.join(self.server.inbox, "_ersetzt", "Anna Autorin", "Doppelt", "Doppelt.m4b")
        self.assertTrue(os.path.isfile(moved), "the old copy is kept in _ersetzt")
        with open(os.path.join(self.server.inbox, "_ersetzt", ".hoerwerk-bin.json"), encoding="utf-8") as f:
            noted = json.load(f)["items"]
        self.assertIn(os.path.join("Anna Autorin", "Doppelt"), noted, "noted with the time it arrived")

    def test_duplicate_can_be_discarded(self):
        self.book("Anna Autorin - Einmal", "Einmal")
        self.assertEqual(self.job("Anna Autorin - Einmal")["status"], "done")
        self.book("Anna Autorin - Einmal (2)", "Einmal")
        second = self.job("Anna Autorin - Einmal (2)")
        self.assertEqual(second["status"], "review")
        out = self.admin.call("POST", f'/api/audiobooks/{second["id"]}/duplicate', {"action": "discard"})
        self.assertEqual(out["status"], "cancelled")
        self.assertTrue(os.path.isdir(os.path.join(self.server.inbox, "_fertig", "Anna Autorin - Einmal (2)")))
        with open(os.path.join(self.server.inbox, "_fertig", ".hoerwerk-bin.json"), encoding="utf-8") as f:
            self.assertIn("Anna Autorin - Einmal (2)", json.load(f)["items"])
        status, _ = self.admin.call("POST", f'/api/audiobooks/{second["id"]}/duplicate', {"action": "wegwerfen"},
                                    expect=None)
        self.assertEqual(status, 400)

    def test_a_discarded_duplicate_does_not_block_the_same_folder_dropped_again(self):
        self.book("Anna Autorin - Wiederholt", "Wiederholt")
        self.assertEqual(self.job("Anna Autorin - Wiederholt")["status"], "done")
        self.book("Anna Autorin - Wiederholt (Rip)", "Wiederholt")
        second = self.job("Anna Autorin - Wiederholt (Rip)")
        self.assertEqual(second["status"], "review")
        # what the search box and the own data say about odd input (the job waits under "Zu prüfen")
        status, body = self.admin.call("POST", f'/api/audiobooks/{second["id"]}/search',
                                       {"query": "https://example.invalid/kein-hoerbuch"}, expect=None)
        self.assertIn(status, (400, 502))
        self.assertNotIn("Rust-Backend", json.dumps(body, ensure_ascii=False), body)
        for field, value in (("release_date", "31.12.2020"), ("series_position", "-3")):
            status, body = self.admin.call("POST", f'/api/audiobooks/{second["id"]}/manual',
                                           {"title": "Wiederholt", field: value}, expect=None)
            self.assertEqual(status, 400, (field, body))
            self.assertTrue(body["error"], body)
        self.assertEqual(self.job("Anna Autorin - Wiederholt (Rip)", until=("review",))["status"], "review")
        self.admin.call("POST", f'/api/audiobooks/{second["id"]}/duplicate', {"action": "discard"})
        self.assertEqual(self.job("Anna Autorin - Wiederholt (Rip)", until=("cancelled",))["status"], "cancelled")
        self.assertTrue(os.path.isdir(os.path.join(self.server.inbox, "_fertig", "Anna Autorin - Wiederholt (Rip)")))
        # the same folder arrives again: a new job, not silence
        self.book("Anna Autorin - Wiederholt (Rip)", "Wiederholt")

        def again():
            return next((j for j in self.admin.get("/api/audiobooks")["jobs"]
                         if j["name"] == "Anna Autorin - Wiederholt (Rip)" and j["id"] != second["id"]), None)
        self.assertNotEqual(self.admin.wait(again, 60, what="the folder dropped again")["status"], "cancelled")

    def test_a_failed_download_is_deleted_from_the_inbox_for_good(self):
        folder = os.path.join(self.server.dir, ".incoming", "Kaputt - Loeschen")
        os.makedirs(folder)
        with open(os.path.join(folder, "01.mp3"), "wb") as fh:
            fh.write(b"ID3" + b"\x00" * 4000)
        os.rename(folder, os.path.join(self.server.inbox, "Kaputt - Loeschen"))
        job = self.job("Kaputt - Loeschen")
        self.assertEqual(job["status"], "failed")
        failed = os.path.join(self.server.inbox, "_failed", "Kaputt - Loeschen")
        self.assertTrue(os.path.isdir(failed))
        self.admin.call("POST", f'/api/audiobooks/{job["id"]}/delete-source')
        self.assertFalse(os.path.exists(failed), "the files in _failed are gone, not only the entry")
        self.assertNotIn(job["id"], [j["id"] for j in self.admin.get("/api/audiobooks")["jobs"]])

    def test_broken_download_fails_and_comes_back_on_retry(self):
        folder = os.path.join(self.server.dir, ".incoming", "Kaputt - Buch")
        os.makedirs(folder)
        with open(os.path.join(folder, "01.mp3"), "wb") as fh:
            fh.write(b"ID3" + b"\x00" * 4000)                               # looks like MP3, holds no audio
        os.rename(folder, os.path.join(self.server.inbox, "Kaputt - Buch"))
        job = self.job("Kaputt - Buch")
        self.assertEqual(job["status"], "failed")
        self.assertTrue(job["error"])
        failed = os.path.join(self.server.inbox, "_failed", "Kaputt - Buch")
        self.assertTrue(os.path.isfile(os.path.join(failed, "FEHLER.txt")))
        self.assertEqual(job["dest"], failed)
        detail = self.admin.get(f'/api/audiobooks/{job["id"]}')
        self.assertTrue(any("Fehler" in line for line in detail["log"]))
        again = self.admin.call("POST", f'/api/audiobooks/{job["id"]}/retry')
        self.assertEqual(again["status"], "queued")
        # back in the inbox – checked on the answer, not on disk: the broken file fails again within
        # milliseconds and its folder moves straight back to _failed
        self.assertEqual(again["source"], os.path.join(self.server.inbox, "Kaputt - Buch"))
        self.assertIsNone(again["dest"])
        redo = self.admin.wait(lambda: next((j for j in self.admin.get("/api/audiobooks")["jobs"]
                                             if j["id"] == job["id"] and j["dest"]), None), 90, what="failed again")
        self.assertEqual(redo["status"], "failed")
        self.assertEqual(redo["dest"], failed)
        self.assertFalse(os.path.exists(os.path.join(self.server.inbox, "Kaputt - Buch")))
        self.assertTrue(os.path.isfile(os.path.join(failed, "FEHLER.txt")))
        detail = self.admin.get(f'/api/audiobooks/{job["id"]}')
        self.assertTrue(any("Erneut eingereiht" in line for line in detail["log"]))
        self.admin.call("DELETE", f'/api/audiobooks/{job["id"]}')
        self.assertNotIn(job["id"], [j["id"] for j in self.admin.get("/api/audiobooks")["jobs"]])

    def test_a_failed_download_is_reported_once_it_lies_in_its_new_place(self):
        """"Failed" without the new place would offer "try again" for a folder that is just being moved."""
        away = tempfile.mkdtemp(prefix="hw-failed-", dir="/dev/shm")             # another disk: moving takes a moment
        bin_ = os.path.join(self.server.inbox, "_failed")
        kept = os.path.join(self.server.dir, "failed-before")
        os.makedirs(bin_, exist_ok=True)
        os.rename(bin_, kept)
        os.symlink(away, bin_)
        try:
            folder = os.path.join(self.server.dir, ".incoming", "Kaputt - Langsam")
            os.makedirs(folder)
            with open(os.path.join(folder, "01.mp3"), "wb") as fh:
                fh.write(b"ID3" + b"\x00" * 4000)
            for n in range(3000):
                with open(os.path.join(folder, f"{n:04d}.txt"), "w") as fh:
                    fh.write("x")
            os.rename(folder, os.path.join(self.server.inbox, "Kaputt - Langsam"))
            first = self.admin.wait(lambda: next((j for j in self.admin.get("/api/audiobooks")["jobs"]
                                                  if j["name"] == "Kaputt - Langsam" and j["status"] == "failed"), None),
                                    90, step=0.01, what="failed")
            self.assertEqual(first["dest"], os.path.join(bin_, "Kaputt - Langsam"))
            self.assertTrue(first["error"])
            self.assertTrue(os.path.isfile(os.path.join(first["dest"], "FEHLER.txt")))
            self.admin.call("DELETE", f'/api/audiobooks/{first["id"]}')
        finally:
            os.unlink(bin_)
            os.rename(kept, bin_)
            shutil.rmtree(away)

    def test_chapter_names_lose_what_every_track_repeats(self):
        """Track titles like "01 - Book (Edition): Chapter One - Name": the M4B's chapters keep only the name;
        the library button tidies a filed book; track numbers against the file order mean a look first."""
        tags = {"artist": "Ella Echo", "album_artist": "Ella Echo", "album": "Das lange Buch", "genre": "Hörbuch"}
        titles = ["Das lange Buch (Ungekürzt): Vorspann", "Das lange Buch (Ungekürzt): Kapitel Eins - Der Anfang",
                  "Das lange Buch (Ungekürzt): Kapitel Zwei - Die Mitte"]
        deliver(self.server.inbox, "Ella Echo - Das lange Buch",
                {f"{i + 1:02d}.mp3": {**tags, "title": f"{i + 1:02d} - {x}", "track": str(i + 1)}
                 for i, x in enumerate(titles)})
        job = self.job("Ella Echo - Das lange Buch")
        self.assertEqual(job["status"], "done", job)
        probe = json.loads(subprocess.run(["ffprobe", "-v", "error", "-print_format", "json", "-show_chapters", job["dest"]],
                                          capture_output=True, text=True, check=True).stdout)
        self.assertEqual([c["tags"]["title"] for c in probe["chapters"]],
                         ["Vorspann", "Kapitel 1: Der Anfang", "Kapitel 2: Die Mitte"])
        rel = os.path.relpath(os.path.dirname(job["dest"]), self.server.library)
        self.assertEqual(self.admin.call("POST", "/api/library/chapters", {"path": rel}), {"changed": 0})
        status, _ = self.admin.call("POST", "/api/library/chapters", {"path": "../etc"}, expect=None)
        self.assertIn(status, (400, 403, 404))
        # Audiobookshelf reads metadata.json first: an older one with the long names is brought in line
        side = os.path.join(os.path.dirname(job["dest"]), "metadata.json")
        meta = json.load(open(side, encoding="utf-8"))
        self.assertEqual([c["title"] for c in meta["chapters"]], ["Vorspann", "Kapitel 1: Der Anfang", "Kapitel 2: Die Mitte"])
        for c in meta["chapters"]:
            c["title"] = "01 - Das lange Buch (Ungekürzt): " + c["title"]
        json.dump(meta, open(side, "w", encoding="utf-8"))
        out = self.admin.call("POST", "/api/library/chapters", {"path": rel})
        self.assertEqual((out["changed"], out["metadata_json"]), (3, True))
        meta = json.load(open(side, encoding="utf-8"))
        self.assertEqual([c["title"] for c in meta["chapters"]], ["Vorspann", "Kapitel 1: Der Anfang", "Kapitel 2: Die Mitte"])
        # the library can be sorted
        newest = self.admin.get("/api/library/books?sort=new&limit=1")["books"][0]
        self.assertEqual(newest["title"], "Das lange Buch")
        # badly named files: the tags count the other way – nothing is filed before a look
        deliver(self.server.inbox, "Ella Echo - Verdreht",
                {"Teil 10.mp3": {**tags, "album": "Verdreht", "title": "Anfang", "track": "1"},
                 "Teil 9.mp3": {**tags, "album": "Verdreht", "title": "Ende", "track": "2"}})
        twisted = self.job("Ella Echo - Verdreht")
        self.assertEqual(twisted["status"], "review", twisted)
        detail = self.admin.get(f'/api/audiobooks/{twisted["id"]}')
        self.assertTrue(any("Reihenfolge der Dateinamen" in line for line in detail["log"]), detail["log"])

    def test_library_chapters_preview_then_apply(self):
        """A filed M4B whose chapters are the book title plus a glued number: the preview shows "now" and "new" with
        the reason and writes nothing; applying renames them; the decisions reach the log."""
        tags = {"artist": "Ella Echo", "album_artist": "Ella Echo", "album": "Der Zaehler", "genre": "Hörbuch"}
        deliver(self.server.inbox, "Ella Echo - Der Zaehler",
                {f"{i + 1:02d}.mp3": {**tags, "title": f"Teil {i + 1}", "track": str(i + 1)} for i in range(4)})
        job = self.job("Ella Echo - Der Zaehler")
        self.assertEqual(job["status"], "done", job)
        dest = job["dest"]
        rel = os.path.relpath(os.path.dirname(dest), self.server.library)
        # give the file ugly chapter names, as a badly tagged download would have
        meta = os.path.join(self.server.dir, "ugly.ffmeta")
        with open(meta, "w", encoding="utf-8") as fh:
            fh.write(";FFMETADATA1\n")
            for i in range(4):
                fh.write(f"[CHAPTER]\nTIMEBASE=1/1000\nSTART={i * 1000}\nEND={(i + 1) * 1000}\ntitle=Der Zaehler{i + 1:03d}\n")
        ugly = dest + ".ugly.m4b"
        subprocess.run(["ffmpeg", "-v", "error", "-y", "-i", dest, "-i", meta, "-map", "0", "-map_metadata", "0",
                        "-map_chapters", "1", "-c", "copy", "-f", "mp4", ugly], check=True)
        os.replace(ugly, dest)
        old = age(os.path.dirname(dest))
        before = pathlib.Path(dest).read_bytes()
        pre = self.admin.call("POST", "/api/library/chapters", {"path": rel, "apply": False})
        self.assertEqual((pre["changed"], pre["total"]), (4, 4), pre)
        self.assertEqual([r["from"] for r in pre["rows"]], [f"Der Zaehler{i:03d}" for i in range(1, 5)])
        self.assertEqual([r["to"] for r in pre["rows"]], [f"Kapitel {i}" for i in range(1, 5)])
        self.assertTrue(all(r["why"] for r in pre["rows"]), pre)
        self.assertEqual(pathlib.Path(dest).read_bytes(), before)             # the preview wrote nothing
        out = self.admin.call("POST", "/api/library/chapters", {"path": rel})
        self.assertEqual(out["changed"], 4, out)
        probe = json.loads(subprocess.run(["ffprobe", "-v", "error", "-print_format", "json", "-show_chapters", dest],
                                          capture_output=True, text=True, check=True).stdout)
        self.assertEqual([c["tags"]["title"] for c in probe["chapters"]], [f"Kapitel {i}" for i in range(1, 5)])
        # new names, same dates – and what is read afterwards is the new file, not a copy kept by its date
        kept_dates(self, os.path.dirname(dest), old)
        self.assertEqual(self.admin.call("POST", "/api/library/chapters", {"path": rel, "apply": False})["changed"], 0)
        book = next(b for b in self.admin.get("/api/library/books?limit=500")["books"] if b["path"] == rel)
        self.assertAlmostEqual(book["mtime"], old, delta=1)
        # the decision is in the log: how many names, and why
        log = self.admin.get("/api/logs?after=0&level=info")
        self.assertIn("Kapitelnamen geändert", json.dumps(log, ensure_ascii=False))

    def test_library_chapters_batch_runs_on_the_server(self):
        """Renaming the chapters of many books is one call: the server works through them on its own (a phone may lock
        its screen meanwhile), the check status shows how far it is, and each book leaves the "Kapitel" tile when done."""
        tags = {"artist": "Ella Echo", "album_artist": "Ella Echo", "album": "Der Stapel", "genre": "Hörbuch"}
        deliver(self.server.inbox, "Ella Echo - Der Stapel",
                {f"{i + 1:02d}.mp3": {**tags, "title": f"Teil {i + 1}", "track": str(i + 1)} for i in range(3)})
        job = self.job("Ella Echo - Der Stapel")
        self.assertEqual(job["status"], "done", job)
        dest = job["dest"]
        rel = os.path.relpath(os.path.dirname(dest), self.server.library)
        meta = os.path.join(self.server.dir, "stapel.ffmeta")
        with open(meta, "w", encoding="utf-8") as fh:
            fh.write(";FFMETADATA1\n")
            for i in range(3):
                fh.write(f"[CHAPTER]\nTIMEBASE=1/1000\nSTART={i * 1000}\nEND={(i + 1) * 1000}\ntitle=Der Stapel{i + 1:03d}\n")
        ugly = dest + ".ugly.m4b"
        subprocess.run(["ffmpeg", "-v", "error", "-y", "-i", dest, "-i", meta, "-map", "0", "-map_metadata", "0",
                        "-map_chapters", "1", "-c", "copy", "-f", "mp4", ugly], check=True)
        os.replace(ugly, dest)
        self.admin.call("POST", "/api/library/scan")                     # the library notices the changed file …
        self.admin.wait(lambda: not self.admin.get("/api/library/books?limit=1").get("scanning"), what="library scan")
        self.admin.call("POST", "/api/library/check", {"on": True})      # … and the check finds the long names
        self.admin.wait(lambda: rel in [b["path"] for b in self.admin.get("/api/library/books?issue=chapters&limit=500")["books"]],
                        seconds=90, what="the book on the chapters tile")
        # what is not a library book, or nothing at all, is refused before anything starts
        status, _ = self.admin.call("POST", "/api/library/chapters/batch", {"paths": [rel, "../etc"]}, expect=None)
        self.assertIn(status, (400, 403, 404))
        self.admin.call("POST", "/api/library/chapters/batch", {"paths": []}, expect=400)
        self.family().call("POST", "/api/library/chapters/batch", {"paths": [rel]}, expect=403)
        out = self.admin.call("POST", "/api/library/chapters/batch", {"paths": [rel, rel]})
        self.assertEqual(out["added"], 1, out)                              # each book once
        done = self.admin.wait(lambda: (lambda c: c if not c["running"] and c["done"] >= 1 else None)(
            self.admin.get("/api/library/check")["chapters"]), seconds=90, what="the chapter rename")
        self.assertEqual((done["done"], done["total"], done["changed"], done["failed"]), (1, 1, 3, 0), done)
        probe = json.loads(subprocess.run(["ffprobe", "-v", "error", "-print_format", "json", "-show_chapters", dest],
                                          capture_output=True, text=True, check=True).stdout)
        self.assertEqual([c["tags"]["title"] for c in probe["chapters"]], [f"Kapitel {i}" for i in range(1, 4)])
        self.assertNotIn(rel, [b["path"] for b in self.admin.get("/api/library/books?issue=chapters&limit=500")["books"]])

    def test_chapters_of_a_book_in_two_m4bs_with_a_bonus_track(self):
        """What the check reports the button can also tidy up: a book in two M4Bs, with an MP3 beside them. (It said
        "only for a single M4B", and the book stayed under "Kapitel" for good.)"""
        tags = {"artist": "Zoe Zwei", "album_artist": "Zoe Zwei", "album": "Zwei Teile", "genre": "Hörbuch"}
        deliver(self.server.inbox, "Zoe Zwei - Zwei Teile",
                {f"{i + 1:02d}.mp3": {**tags, "title": f"Teil {i + 1}", "track": str(i + 1)} for i in range(3)})
        job = self.job("Zoe Zwei - Zwei Teile")
        self.assertEqual(job["status"], "done", job)
        folder = os.path.dirname(job["dest"])
        rel = os.path.relpath(folder, self.server.library)
        files = [os.path.join(folder, f"Zwei Teile {n}.m4b") for n in (1, 2)]
        for n, file in enumerate(files):
            meta = os.path.join(self.server.dir, f"zwei{n}.ffmeta")
            with open(meta, "w", encoding="utf-8") as fh:
                fh.write(";FFMETADATA1\n")
                for i in range(3):
                    fh.write(f"[CHAPTER]\nTIMEBASE=1/1000\nSTART={i * 1000}\nEND={(i + 1) * 1000}\ntitle=Zwei Teile{n * 3 + i + 1:03d}\n")
            subprocess.run(["ffmpeg", "-v", "error", "-y", "-i", job["dest"], "-i", meta, "-map", "0:a", "-map_metadata", "0",
                            "-map_chapters", "1", "-c:a", "aac", "-b:a", f"{64 + 32 * n}k", "-f", "mp4", file], check=True)
        os.remove(job["dest"])
        tone(os.path.join(folder, "00 Bonus.mp3"), seconds=2, tags={**tags, "title": "Bonus"})
        self.admin.call("POST", "/api/library/scan")
        self.admin.wait(lambda: not self.admin.get("/api/library/books?limit=1").get("scanning"), what="library scan")
        self.admin.call("POST", "/api/library/check", {"on": True})
        listed = lambda: [b["path"] for b in self.admin.get("/api/library/books?issue=chapters&limit=500")["books"]]   # noqa: E731
        self.admin.wait(lambda: rel in listed(), seconds=90, what="the book on the chapters tile")
        pre = self.admin.call("POST", "/api/library/chapters", {"path": rel, "apply": False})
        self.assertEqual([c["to"] for c in pre["rows"]], [f"Kapitel {i}" for i in range(1, 7)], pre)
        out = self.admin.call("POST", "/api/library/chapters", {"path": rel})
        self.assertEqual(out["changed"], 6, out)
        for n, file in enumerate(files):
            probe = json.loads(subprocess.run(["ffprobe", "-v", "error", "-print_format", "json", "-show_chapters", file],
                                              capture_output=True, text=True, check=True).stdout)
            self.assertEqual([c["tags"]["title"] for c in probe["chapters"]], [f"Kapitel {n * 3 + i}" for i in (1, 2, 3)])
        self.assertNotIn(rel, listed())

    def test_library_enrich_and_correct_take_many_books_in_one_call(self):
        """Adding details to many books is one call, worked through by the server (status in the check); several books
        go back for a correction in one call too, and what cannot be queued is named."""
        tags = {"artist": "Ella Echo", "album_artist": "Ella Echo", "album": "Der Ergaenzer", "genre": "Hörbuch"}
        deliver(self.server.inbox, "Ella Echo - Der Ergaenzer", {"01.mp3": {**tags, "title": "Eins", "track": "1"}})
        job = self.job("Ella Echo - Der Ergaenzer")
        self.assertEqual(job["status"], "done", job)
        rel = os.path.relpath(os.path.dirname(job["dest"]), self.server.library)
        # refused before anything starts
        self.admin.call("POST", "/api/library/enrich/batch", {"items": []}, expect=400)
        self.admin.call("POST", "/api/library/enrich/batch", {"items": [{"path": rel, "pick": 7}]}, expect=400)
        status, _ = self.admin.call("POST", "/api/library/enrich/batch", {"items": [{"path": "../etc"}]}, expect=None)
        self.assertIn(status, (400, 403, 404))
        self.family().call("POST", "/api/library/enrich/batch", {"items": [{"path": rel}]}, expect=403)

        def finished():
            e = self.admin.get("/api/library/check")["enrich"]
            return e if not e["running"] and e["done"] >= 1 else None
        # a proposal that is gone by now: that book fails, the run ends all the same
        out = self.admin.call("POST", "/api/library/enrich/batch", {"items": [{"path": rel, "pick": "B0NICHTDA1"}, {"path": rel}]})
        self.assertEqual(out["added"], 1, out)                              # each book once
        done = self.admin.wait(finished, 60, what="enrich batch")
        self.assertEqual((done["done"], done["total"], done["failed"]), (1, 1, 1), done)
        # nothing sure to add without the shops: done, nothing changed, nothing failed
        self.admin.call("POST", "/api/library/enrich/batch", {"items": [{"path": rel}]})
        done = self.admin.wait(finished, 60, what="enrich batch")
        self.assertEqual((done["done"], done["total"], done["changed"], done["failed"]), (1, 1, 0, 0), done)
        # back for a correction, several in one call: a folder without audio is named, the book is queued
        empty = os.path.join(self.server.library, "Ella Echo", "Leerer Ordner")
        os.makedirs(empty, exist_ok=True)
        gone = os.path.relpath(empty, self.server.library)
        self.admin.call("POST", "/api/library/correct", {"paths": []}, expect=400)
        self.family().call("POST", "/api/library/correct", {"paths": [rel]}, expect=403)
        res = self.admin.call("POST", "/api/library/correct", {"paths": [rel, gone]})
        self.assertEqual(res["count"], 1, res)
        self.assertEqual([f["path"] for f in res["failed"]], [gone], res)

        def settled():
            j = [j for j in self.admin.get("/api/audiobooks")["jobs"] if "Ergaenzer" in j["name"] and j["id"] != job["id"]]
            return j if j and all(x["status"] in ("review", "done", "failed") for x in j) else None
        for j in self.admin.wait(settled, 90, what="correction queued"):
            if j["status"] == "review":
                self.admin.call("POST", f'/api/audiobooks/{j["id"]}/cancel', expect=None)
        shutil.rmtree(empty, ignore_errors=True)

    def test_one_vanished_book_does_not_stop_a_batch(self):
        """The books that are there are taken, the missing one is named in `failed`; an author folder is no book;
        a path out of the library is refused as a whole."""
        tags = {"artist": "Ella Echo", "album_artist": "Ella Echo", "genre": "Hörbuch"}
        rels = []
        for name in ("Stapel Eins", "Stapel Zwei"):
            deliver(self.server.inbox, f"Ella Echo - {name}",
                    {"01.mp3": {**tags, "album": name, "title": "Eins", "track": "1"}})
            job = self.job(f"Ella Echo - {name}")
            self.assertEqual(job["status"], "done", job)
            rels.append(os.path.relpath(os.path.dirname(job["dest"]), self.server.library))
        here, gone = rels
        shutil.rmtree(os.path.join(self.server.library, gone))
        author = os.path.dirname(here)
        for path, body in (("/api/library/chapters/batch", {"paths": [here, gone, author]}),
                           ("/api/library/enrich/batch", {"items": [{"path": here}, {"path": gone}]}),
                           ("/api/library/correct", {"paths": [here, gone]})):
            out = self.admin.call("POST", path, body)
            named = [f["path"] for f in out["failed"]]
            self.assertIn(gone, named, (path, out))
            self.assertNotIn(here, named, (path, out))
            self.assertTrue(all(f["error"] for f in out["failed"]), out)
            self.assertEqual(out.get("added", out.get("count")), 1, (path, out))
        out = self.admin.call("POST", "/api/library/chapters/batch", {"paths": [here, author]})
        self.assertEqual([f["path"] for f in out["failed"]], [author], out)       # a folder with books in it is no book
        status, _ = self.admin.call("POST", "/api/library/chapters/batch", {"paths": [here, "../etc"]}, expect=None)
        self.assertIn(status, (400, 403, 404))
        self.admin.wait(lambda: not self.admin.get("/api/library/check")["chapters"]["running"], 60, what="batch done")

    def test_library_check_finds_what_could_be_better(self):
        """The library check looks at every book once (nothing is changed); the tidy-up tasks (chapters, details, match,
        lowrated) count books, filter the library and are for admins only."""
        tags = {"artist": "Ella Echo", "album_artist": "Ella Echo", "album": "Das Pruefbuch", "genre": "Hörbuch"}
        deliver(self.server.inbox, "Ella Echo - Das Pruefbuch",
                {f"{i + 1:02d}.mp3": {**tags, "title": f"Das Pruefbuch{i + 1:03d}", "track": str(i + 1)} for i in range(3)})
        job = self.job("Ella Echo - Das Pruefbuch")
        self.assertEqual(job["status"], "done", job)
        status = self.admin.call("POST", "/api/library/check", {"on": True})
        self.assertIn("running", status)
        status = self.admin.wait(lambda: (lambda s: s if not s["running"] and s["checked"] >= 1 else None)(
            self.admin.get("/api/library/check")), seconds=90, what="library check")
        self.assertGreaterEqual(status["checked"], 1)
        tiles = {x["key"]: x["count"] for x in status["tiles"]}
        self.assertEqual(sorted(tiles), ["chapters", "details", "duplicates", "folders", "lowrated", "match"])
        self.assertGreaterEqual(tiles["match"], 1)                          # a book without an ASIN is not matched to Audible
        # a tidy-up task keeps only the books that have it – and no scores are sent
        only = self.admin.get("/api/library/books?issue=match&limit=500")["books"]
        self.assertIn("Das Pruefbuch", [b["title"] for b in only])
        self.assertTrue(all("score" not in b and "issues" not in b for b in only), only)
        self.assertEqual(len(only), tiles["match"])
        # the order by condition (worst first) puts that book before the untouched ones
        ordered = [b["title"] for b in self.admin.get("/api/library/books?sort=health&limit=500")["books"]]
        self.assertLess(ordered.index("Das Pruefbuch"), len(ordered))
        # these are for admins only: the others get the plain library (filter and order are ignored)
        plain = [b["path"] for b in self.family().get("/api/library/books?limit=500")["books"]]
        self.assertEqual([b["path"] for b in self.family().get("/api/library/books?issue=match&limit=500")["books"]], plain)
        self.assertEqual([b["path"] for b in self.family().get("/api/library/books?sort=health&limit=500")["books"]],
                         [b["path"] for b in self.family().get("/api/library/books?sort=author&limit=500")["books"]])
        self.family().call("GET", "/api/library/check", expect=403)
        self.family().call("POST", "/api/library/delete", {"paths": ["x"]}, expect=403)
        self.family().call("DELETE", "/api/library/book?path=x", expect=403)
        # a family account may not start it
        self.family().call("POST", "/api/library/check", {"on": True}, expect=403)
        # Audible's ratings: the status is there (nothing fetched without a network), the sort orders exist
        rate = self.admin.get("/api/library/ratings")
        self.assertEqual((rate["running"], rate["rated"]), (False, 0))
        for sort in ("rating", "rating_best"):
            self.assertTrue(self.admin.get(f"/api/library/books?sort={sort}&limit=5")["books"])
        self.family().call("POST", "/api/library/ratings", {"on": True}, expect=403)

    def test_season_folder_is_searched_as_the_season(self):
        """Tags of one episode ("S03E01 …") in a folder of a whole season: the folder name is what is looked for."""
        name = "Wahre_Verbrechen_Der_Stern-Crime-Podcast_Staffel_3"
        tags = {"artist": "Stern Crime", "album": "S03E01 Der Killer von St. Pauli", "genre": "Podcast"}
        deliver(self.server.inbox, name, {f"{i + 1:02d}.mp3": {**tags, "title": f"Teil {i + 1}", "track": str(i + 1)} for i in range(2)})
        job = self.job(name)
        self.assertEqual(job["hints"].get("title"), "Wahre Verbrechen Der Stern-Crime-Podcast Staffel 3", job["hints"])
        self.assertEqual(job["hints"].get("query"), "Wahre Verbrechen Der Stern Crime Podcast Staffel 3")

    def test_library_check_finds_copies_and_suggests_one(self):
        """A recording twice in its folder and the leftovers of tools are found by the library check (and offered for
        tidying up); of a book twice in the library the weaker copy (MP3 beside an M4B) is suggested for deleting."""
        tags = {"artist": "Ella Echo", "album_artist": "Ella Echo", "album": "Das Doppelbuch", "genre": "Hörbuch"}
        deliver(self.server.inbox, "Ella Echo - Das Doppelbuch", {"01.mp3": {**tags, "title": "Eins", "track": "1"}})
        job = self.job("Ella Echo - Das Doppelbuch")
        self.assertEqual(job["status"], "done", job)
        filed = os.path.relpath(os.path.dirname(job["dest"]), self.server.library)
        # an old copy of it as MP3 elsewhere: the same file twice (a sync tool's "(1)"), and what tools left behind
        old_rel = os.path.join("Alte Sammlung", "Ella Echo - Das Doppelbuch")
        old = os.path.join(self.server.library, old_rel)
        os.makedirs(old)
        first = os.path.join(old, "Das Doppelbuch.mp3")
        meta = [x for k, v in tags.items() for x in ("-metadata", f"{k}={v}")]
        # big enough to count as a whole book (20 MB): noise at a high bit rate is written in a few seconds
        subprocess.run(["ffmpeg", "-nostdin", "-v", "error", "-y", "-f", "lavfi", "-i", "anoisesrc=d=560:a=0.3",
                        "-ar", "44100", "-ac", "2", "-b:a", "320k", *meta, first], check=True)
        shutil.copyfile(first, os.path.join(old, "Das Doppelbuch (1).mp3"))
        open(os.path.join(old, "accessTest"), "w").close()
        open(os.path.join(old, "desc.txt"), "w").close()      # an empty sidecar of another tool: no leftover
        with open(os.path.join(old, "Das Doppelbuch.tmp.m4b"), "wb") as f:
            f.write(b"\0" * 1000)
        self.admin.call("POST", "/api/library/scan")
        self.admin.wait(lambda: any(b["path"] == old_rel for b in self.admin.get("/api/library/books?limit=2000")["books"]),
                        30, what="old copy in the library")
        self.admin.call("POST", "/api/library/check", {"on": True})

        def listed():
            res = self.admin.get("/api/library/books?issue=duplicates&limit=2000")
            mine = {b["path"]: b for b in res["books"]}
            return res if old_rel in mine and mine[old_rel].get("file_copies") else None
        res = self.admin.wait(listed, 90, what="copies found by the library check")
        mine = {b["path"]: b for b in res["books"]}
        self.assertEqual(mine[old_rel]["file_copies"], [["Das Doppelbuch (1).mp3", "Das Doppelbuch.mp3"]])
        self.assertEqual(sorted(mine[old_rel]["leftovers"]), ["Das Doppelbuch.tmp.m4b", "accessTest"])
        # the MP3 folder is the weaker copy of the filed M4B: it is suggested, the M4B is not
        self.assertIn(filed, mine)
        self.assertTrue(mine[old_rel].get("spare"), mine[old_rel])
        self.assertFalse(mine[filed].get("spare"), mine[filed])
        self.assertIn(old_rel, res["spares"])
        self.assertNotIn(filed, res["spares"])
        want = sorted(os.path.join(old_rel, f) for f in ("Das Doppelbuch (1).mp3", "accessTest", "Das Doppelbuch.tmp.m4b"))
        self.assertEqual(sorted(x for x in res["cleanup"] if x.startswith(old_rel)), want)
        # the tile counts it; the second file is no part of the book (not counted, not converted)
        tiles = {x["key"]: x["count"] for x in self.admin.get("/api/library/check")["tiles"]}
        self.assertGreaterEqual(tiles["duplicates"], 2)
        # tidying up takes the copy and the leftovers out of the folder – the book itself stays
        out = self.admin.call("POST", "/api/library/delete", {"paths": want})
        self.assertEqual((out["deleted"], out["failed"]), (3, []))
        self.assertEqual(sorted(os.listdir(old)), ["Das Doppelbuch.mp3", "desc.txt"])
        res = self.admin.get("/api/library/books?issue=duplicates&limit=2000")
        again = {b["path"]: b for b in res["books"]}
        self.assertFalse(again.get(old_rel, {}).get("file_copies"), again.get(old_rel))
        self.assertFalse([x for x in res["cleanup"] if x.startswith(old_rel)])
        # family accounts see none of it
        plain = self.family().get("/api/library/books?issue=duplicates&limit=2000")
        self.assertNotIn("spares", plain)
        self.assertNotIn("cleanup", plain)

    def test_tidying_up_what_is_gone_already_clears_the_list(self):
        """A leftover that was removed behind the app's back (by hand, by another tool) is no failure to tidy up: the
        list forgets it at once instead of offering the same click again and again."""
        old_rel = os.path.join("Alte Sammlung", "Ella Echo - Das Verschwundene")
        old = os.path.join(self.server.library, old_rel)
        tone(os.path.join(old, "01.mp3"), tags={"artist": "Ella Echo", "album": "Das Verschwundene", "title": "Eins", "track": "1"})
        open(os.path.join(old, "accessTest"), "w").close()
        self.admin.call("POST", "/api/library/scan")
        self.admin.wait(lambda: any(b["path"] == old_rel for b in self.admin.get("/api/library/books?limit=2000")["books"]),
                        30, what="the folder in the library")
        self.admin.call("POST", "/api/library/check", {"on": True})
        gone = os.path.join(old_rel, "accessTest")
        self.admin.wait(lambda: gone in self.admin.get("/api/library/books?issue=duplicates&limit=2000").get("cleanup", []),
                        90, what="the leftover found by the library check")
        os.remove(os.path.join(self.server.library, gone))
        out = self.admin.call("POST", "/api/library/delete", {"paths": [gone]})
        self.assertEqual((out["deleted"], out["failed"]), (0, []))
        self.assertEqual(out.get("gone"), 1)
        res = self.admin.get("/api/library/books?issue=duplicates&limit=2000")
        self.assertNotIn(gone, res.get("cleanup", []))
        self.assertNotIn(old_rel, [b["path"] for b in res["books"]])

    def test_own_cover_for_a_library_book(self):
        """A cover uploaded for a book lands as cover.png beside it and inside the M4B; the book keeps its folder and
        file name, a non-image is refused, and only admins may."""
        import struct
        import zlib

        def png(w=8, h=8):
            raw = b"".join(b"\x00" + b"\x40\x80\xc0" * w for _ in range(h))
            def chunk(k, d):
                return struct.pack(">I", len(d)) + k + d + struct.pack(">I", zlib.crc32(k + d) & 0xFFFFFFFF)
            return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0)) + chunk(b"IDAT", zlib.compress(raw)) + chunk(b"IEND", b"")

        tags = {"artist": "Ella Echo", "album_artist": "Ella Echo", "album": "Das Coverbuch", "genre": "Hörbuch"}
        deliver(self.server.inbox, "Ella Echo - Das Coverbuch", {"01.mp3": {**tags, "title": "Eins", "track": "1"}})
        job = self.job("Ella Echo - Das Coverbuch")
        self.assertEqual(job["status"], "done", job)
        rel = os.path.relpath(os.path.dirname(job["dest"]), self.server.library)
        folder = os.path.dirname(job["dest"])
        before = sorted(os.listdir(folder))

        def put(body, cookie=None, path=rel):
            return self.server.request("PUT", f"/api/library/cover?path={quote(path)}", raw=body,
                                       headers={**OWN, "Content-Type": "application/octet-stream"},
                                       cookie=self.admin.cookie if cookie is None else cookie)

        self.assertEqual(put(b"not an image")[0], 400)
        self.assertEqual(put(png(), cookie=self.family().cookie)[0], 403)
        self.assertEqual(put(png(), path="../etc")[0], 404)
        old = age(folder)
        status, _, body = put(png())
        self.assertEqual(status, 200, body)
        self.assertIn("cover.png", os.listdir(folder))
        kept_dates(self, folder, old)                                   # a new cover is no new book
        # the same file name and place; only the cover file is new
        self.assertEqual(sorted(set(os.listdir(folder)) - {"cover.png"}), [f for f in before if f != "cover.png"])
        shown = self.server.request("GET", f"/api/library/cover?path={quote(rel)}", cookie=self.admin.cookie)
        self.assertEqual((shown[0], shown[1]["content-type"]), (200, "image/png"))
        # inside the M4B as well
        probe = json.loads(subprocess.run(["ffprobe", "-v", "error", "-print_format", "json", "-show_streams", job["dest"]],
                                          capture_output=True, text=True, check=True).stdout)
        self.assertTrue(any(s.get("codec_type") == "video" for s in probe["streams"]), probe)
        book = next(b for b in self.admin.get("/api/library/books?limit=500")["books"] if b["path"] == rel)
        self.assertTrue(book["cover"])
        self.assertAlmostEqual(book["mtime"], old, delta=1)
        # the cover's address changes with the picture although the book keeps its date: the browser keeps covers
        # for a day, so a new picture under the old address would not show (milliseconds: two pictures in one second differ)
        self.assertGreater(book["cover_v"], (old + 86400) * 1000, book)

    def test_select_all_and_delete_several_books(self):
        """"Select all" gets the paths of every match (not only the shown ones); several books go in one call."""
        tags = {"artist": "Ella Echo", "album_artist": "Ella Echo", "genre": "Hörbuch"}
        rels = []
        for name in ("Loeschtest Eins", "Loeschtest Zwei"):
            deliver(self.server.inbox, f"Ella Echo - {name}", {"01.mp3": {**tags, "album": name, "title": "Kapitel", "track": "1"}})
            job = self.job(f"Ella Echo - {name}")
            self.assertEqual(job["status"], "done", job)
            rels.append(os.path.relpath(os.path.dirname(job["dest"]), self.server.library))
        found = self.admin.get("/api/library/books?q=Loeschtest&ids=1&limit=1")
        self.assertEqual(sorted(found["paths"]), sorted(rels))         # all matches, whatever the page size
        self.assertEqual(found["total"], 2)
        self.family().call("POST", "/api/library/delete", {"paths": rels}, expect=403)
        self.admin.call("POST", "/api/library/delete", {"paths": []}, expect=400)
        res = self.admin.call("POST", "/api/library/delete", {"paths": [*rels, "gibt/es/nicht"]})
        self.assertEqual(res["deleted"], 2)
        self.assertEqual((res["failed"], res["gone"]), ([], 1))        # not there: nothing to delete, no failure
        self.assertEqual(self.admin.get("/api/library/books?q=Loeschtest&ids=1")["paths"], [])
        for rel in rels:
            self.assertFalse(os.path.exists(os.path.join(self.server.library, rel)))

    def test_a_stub_without_sound_does_not_stop_the_book(self):
        """A split download can start with a file that has no sound (an empty "Opening Credits"): it is left out."""
        tags = {"artist": "Ella Echo", "album_artist": "Ella Echo", "album": "Das Stummbuch", "genre": "Hörbuch"}
        # the whole download is built beside the inbox and moved in at once – the stub must be there when it is read
        tmp = os.path.join(self.server.dir, ".incoming", "Ella Echo - Das Stummbuch")
        tone(os.path.join(tmp, "01 - Erstes.mp3"), tags={**tags, "title": "Erstes", "track": "1"})
        tone(os.path.join(tmp, "02 - Zweites.mp3"), tags={**tags, "title": "Zweites", "track": "2"})
        with open(os.path.join(tmp, "00 - Opening Credits.mp3"), "wb") as fh:
            fh.write(b"ID3\x03\x00\x00\x00\x00\x00\x00")             # tags only, not one frame of sound
        os.rename(tmp, os.path.join(self.server.inbox, "Ella Echo - Das Stummbuch"))
        self.server.scan_now()
        job = self.job("Ella Echo - Das Stummbuch")
        self.assertEqual(job["status"], "done", job)
        probe = json.loads(subprocess.run(["ffprobe", "-v", "error", "-print_format", "json", "-show_chapters", job["dest"]],
                                          capture_output=True, text=True, check=True).stdout)
        self.assertEqual([c["tags"]["title"] for c in probe["chapters"]], ["Erstes", "Zweites"])
        detail = self.admin.get(f'/api/audiobooks/{job["id"]}')
        self.assertTrue(any("Ohne Ton übersprungen" in line for line in detail["log"]), detail["log"])

    def test_the_book_twice_in_its_folder_is_read_once(self):
        """The book a second time in its folder – its MP3s beside the M4A, a sync tool's "(1)" of a track – is read once:
        the M4A stays, the copies are left out and named on the job."""
        tags = {"artist": "Ella Echo", "album_artist": "Ella Echo", "album": "Das Zwillingsbuch", "genre": "Hörbuch"}
        name = "Ella Echo - Das Zwillingsbuch"
        tmp = os.path.join(self.server.dir, ".incoming", name)
        tone(os.path.join(tmp, "01.mp3"), 310, {**tags, "title": "Eins", "track": "1"})
        tone(os.path.join(tmp, "02.mp3"), 310, {**tags, "title": "Zwei", "track": "2"})
        shutil.copyfile(os.path.join(tmp, "02.mp3"), os.path.join(tmp, "02 (1).mp3"))
        meta = [x for k, v in tags.items() for x in ("-metadata", f"{k}={v}")]
        subprocess.run(["ffmpeg", "-nostdin", "-v", "error", "-y", "-f", "lavfi", "-i", "sine=f=330:d=620",
                        "-ac", "1", "-b:a", "32k", *meta, os.path.join(tmp, "Das Zwillingsbuch.m4a")], check=True)
        os.rename(tmp, os.path.join(self.server.inbox, name))
        self.server.scan_now()
        job = self.job(name)
        detail = self.admin.get(f'/api/audiobooks/{job["id"]}')
        self.assertEqual(detail["files"], ["Das Zwillingsbuch.m4a"], detail["log"])
        self.assertAlmostEqual(detail["duration"], 620, delta=3)
        log = "\n".join(detail["log"])
        self.assertIn("Doppelte Datei übersprungen: 02 (1).mp3", log)
        self.assertIn("Doppelte Datei übersprungen: 01.mp3 (gleich wie Das Zwillingsbuch.m4a)", log)

    def test_pack_becomes_one_job_per_volume(self):
        tmp = os.path.join(self.server.dir, ".incoming", "Paula Pack - Reihe 01-02")
        for vol, title in ((1, "Erster Fall"), (2, "Zweiter Fall")):
            tone(os.path.join(tmp, f"0{vol} - {title}", "01.mp3"),
                 tags={"artist": "Paula Pack", "album": title, "title": "Teil 1"})
        os.rename(tmp, os.path.join(self.server.inbox, "Paula Pack - Reihe 01-02"))
        self.server.scan_now()
        a, b = self.job("01 - Erster Fall"), self.job("02 - Zweiter Fall")
        self.assertEqual((a["status"], b["status"]), ("done", "done"), (a, b))
        self.assertEqual((a["pack"]["volume"], b["pack"]["volume"]), (1, 2))
        self.assertEqual(a["pack"]["series"], "Reihe")
        m4b = sorted(os.path.relpath(os.path.join(r, f), self.server.library)
                     for r, _, fs in os.walk(self.server.library) for f in fs if f.endswith(".m4b") and "Paula" in r)
        self.assertEqual(m4b, ["Paula Pack/Erster Fall/Erster Fall.m4b", "Paula Pack/Zweiter Fall/Zweiter Fall.m4b"])

    def test_metadata_file_wins_and_book_can_be_taken_back(self):
        tmp = os.path.join(self.server.dir, ".incoming", "Unbekannt - Eigenes")
        tone(os.path.join(tmp, "01.mp3"), tags={"artist": "Irgendwer", "album": "Falscher Titel"})
        with open(os.path.join(tmp, "metadata.json"), "w", encoding="utf-8") as fh:
            json.dump({"title": "Richtiger Titel", "authors": ["Ruth Richtig"], "series": ["Meine Reihe #2"],
                       "narrators": "Sina Sprecherin, Sven Sprecher", "publishedYear": 2001}, fh)
        os.rename(tmp, os.path.join(self.server.inbox, "Unbekannt - Eigenes"))
        self.server.scan_now()
        job = self.job("Unbekannt - Eigenes")
        self.assertEqual(job["status"], "done", job)
        self.assertEqual(job["match"]["source"], "metadata.json")
        self.assertEqual(job["match"]["series_position"], "2")
        self.assertEqual(job["match"]["narrators"], ["Sina Sprecherin", "Sven Sprecher"])
        self.assertEqual(job["dest"], os.path.join(self.server.library, "Ruth Richtig", "Meine Reihe",
                                                   "02 - Richtiger Titel", "Richtiger Titel.m4b"))
        meta = json.load(open(os.path.join(os.path.dirname(job["dest"]), "metadata.json"), encoding="utf-8"))
        self.assertEqual((meta["series"], meta["publishedYear"]), (["Meine Reihe #2"], "2001"))
        back = self.admin.call("POST", f'/api/audiobooks/{job["id"]}/reopen')
        self.assertEqual(back["status"], "review")
        self.assertFalse(os.path.exists(job["dest"]))
        self.assertFalse(os.path.exists(os.path.join(self.server.library, "Ruth Richtig")))   # empty folders go
        # own data on top of the file's tags: an empty field keeps what the tags say (here: the series)
        self.admin.call("POST", f'/api/audiobooks/{job["id"]}/manual',
                        {"title": "Neuer Titel", "authors": "Ruth Richtig, Rolf Richtig", "series": ""})
        again = self.job("Unbekannt - Eigenes", until=("done", "failed"))
        self.assertEqual(again["status"], "done", again)
        self.assertEqual(again["match"]["authors"], ["Ruth Richtig", "Rolf Richtig"])
        self.assertEqual(again["dest"], os.path.join(self.server.library, "Ruth Richtig", "Meine Reihe",
                                                     "02 - Neuer Titel", "Neuer Titel.m4b"))
        books = self.admin.get("/api/library/books?q=richtig")["books"]
        self.assertEqual([b["title"] for b in books], ["Neuer Titel"])

    def test_everything_waiting_for_a_match_is_recognised_again(self):
        """ "Alle neu erkennen": the books under review without a match are looked up again in the background –
        what is sure now goes on by itself; family members may not start it."""
        self.book("Rita Rasch - Nochmal", "Nochmal")
        job = self.job("Rita Rasch - Nochmal")
        self.assertEqual(job["status"], "done", job)
        back = self.admin.call("POST", f'/api/audiobooks/{job["id"]}/reopen')
        self.assertEqual((back["status"], back["match"]), ("review", None))
        self.assertEqual(self.family().call("POST", "/api/audiobooks/rematch", expect=None)[0], 403)
        out = self.admin.call("POST", "/api/audiobooks/rematch")
        self.assertGreaterEqual(out["count"], 1)   # other tests on this server may leave books under review too
        again = self.job("Rita Rasch - Nochmal", until=("done", "failed"))
        self.assertEqual(again["status"], "done", again)
        self.assertTrue(os.path.isfile(again["dest"]))
        # a book that is filed is not among the waiting ones any more: a second round leaves it where it is
        self.admin.wait(lambda: self.admin.call("POST", "/api/audiobooks/rematch", expect=None)[0] == 200, 60, what="round over")
        self.assertEqual(self.job("Rita Rasch - Nochmal")["dest"], again["dest"])

    def test_any_library_book_can_be_corrected(self):
        """Correcting works without the job that filed the book; a missing file says where it was looked for;
        "wrong edition" brings a filed book back for a new assignment."""
        self.book("Klara Klang - Erste Fassung", "Erste Fassung")
        job = self.job("Klara Klang - Erste Fassung")
        self.assertEqual(job["status"], "done", job)
        old = job["dest"]
        # "wrong edition" on the filed book: back under review, the file leaves the library
        back = self.admin.call("POST", f'/api/audiobooks/{job["id"]}/wrong-edition')
        self.assertEqual(back["status"], "review")
        self.assertFalse(os.path.exists(old))
        self.admin.call("POST", f'/api/audiobooks/{job["id"]}/manual', {"title": "Erste Fassung"})
        job = self.job("Klara Klang - Erste Fassung", until=("done", "failed"))
        self.assertEqual(job["status"], "done", job)
        old = job["dest"]
        # the job is gone from the list – the book can still be corrected from the library
        self.admin.call("DELETE", f'/api/audiobooks/{job["id"]}')
        rel = os.path.relpath(os.path.dirname(old), self.server.library)
        png = b"\x89PNG\r\n\x1a\n" + b"\0" * 64
        with open(os.path.join(os.path.dirname(old), "cover.png"), "wb") as f:
            f.write(png)                                                       # the book's own cover
        aged = age(os.path.dirname(old))
        ino = os.stat(os.path.dirname(old)).st_ino
        fix = self.admin.call("POST", "/api/library/correct", {"path": rel})

        def waiting():
            j = next((j for j in self.admin.get("/api/audiobooks")["jobs"] if j["id"] == fix["id"]), None)
            return j if j and j["status"] in ("review", "done", "failed") else None
        self.assertEqual(self.admin.wait(waiting, 60, what="correction in review")["status"], "review")
        self.assertTrue(os.path.isfile(old), "the old files stay until the corrected book is filed")
        # the cover the book came with is shown beside the choices
        self.assertEqual(self.admin.call("GET", f'/api/audiobooks/{fix["id"]}/cover', expect=None)[0], 200)
        self.assertEqual(self.family().call("GET", f'/api/audiobooks/{fix["id"]}/cover', expect=None)[0], 403)
        self.assertEqual(self.admin.call("GET", "/api/audiobooks/nichtda/cover", expect=None)[0], 404)
        self.admin.call("POST", f'/api/audiobooks/{fix["id"]}/manual', {"title": "Zweite Fassung", "keep_cover": True})

        def filed():
            j = next((j for j in self.admin.get("/api/audiobooks")["jobs"] if j["id"] == fix["id"]), None)
            return j if j and j["status"] in ("done", "failed") else None
        done = self.admin.wait(filed, 90, what="corrected book filed")
        self.assertEqual(done["status"], "done", done)
        self.assertTrue(done["dest"].endswith(os.path.join("Zweite Fassung", "Zweite Fassung.m4b")), done["dest"])
        self.assertFalse(os.path.exists(old))
        # renamed, not made anew: media servers know the book by its folder and keep it (nothing "new")
        self.assertEqual(os.stat(os.path.dirname(done["dest"])).st_ino, ino)
        with open(os.path.join(os.path.dirname(done["dest"]), "cover.png"), "rb") as f:
            self.assertEqual(f.read(), png, "the own cover was kept")
        # filed anew, still the book it was: its files and folder keep their dates (the new M4B gets the book's)
        kept_dates(self, os.path.dirname(done["dest"]), aged)
        archived = os.path.join(self.server.inbox, "_ersetzt", rel)
        self.assertTrue(os.path.isfile(os.path.join(archived, "Erste Fassung.m4b")), os.listdir(os.path.dirname(archived)))
        self.assertEqual([b["title"] for b in self.admin.get("/api/library/books?q=fassung")["books"]], ["Zweite Fassung"])
        status, _ = self.admin.call("POST", "/api/library/correct", {"path": rel}, expect=None)
        self.assertEqual(status, 404)                                          # nothing left in the old folder
        status, _ = self.admin.call("POST", "/api/library/correct", {"path": "../etc"}, expect=None)
        self.assertIn(status, (400, 403, 404))
        # the file was moved away by hand: the answer says where it was looked for
        os.remove(done["dest"])
        status, body = self.admin.call("POST", f'/api/audiobooks/{fix["id"]}/reopen', expect=None)
        self.assertEqual(status, 409)
        self.assertIn("liegt nicht mehr unter", body["error"])

    def test_media_servers_are_asked_to_scan_after_filing(self):
        """Audiobookshelf and Plex (a local fake): connection test picks the library, tokens stay on the server,
        one scan each after a book was filed."""
        fake = FakeMediaServers()
        try:
            saved = self.admin.call("PUT", "/api/sources", {
                "abs": {"url": fake.url, "token": "abs-geheim-123"},
                "plex": {"url": fake.url + "/web/index.html", "token": "plex-geheim-456"}})
            self.assertEqual((saved["abs"]["token_set"], saved["plex"]["token_set"]), (True, True))
            self.assertEqual(saved["plex"]["url"], fake.url)
            abs_test = self.admin.call("POST", "/api/sources/test", {"kind": "abs"})
            plex_test = self.admin.call("POST", "/api/sources/test", {"kind": "plex"})
            self.assertTrue(abs_test["ok"] and "Hörbücher" in abs_test["message"], abs_test)
            self.assertTrue(plex_test["ok"] and "Hörbücher" in plex_test["message"], plex_test)
            sources = self.admin.get("/api/sources")
            self.assertEqual((sources["abs"]["library"], sources["abs"]["configured"]), ("lib-books", True))
            self.assertEqual((sources["plex"]["section"], sources["plex"]["configured"]), ("7", True))
            self.assertNotIn("geheim", json.dumps(sources))
            self.book("Anna Autorin - Gescannt", "Gescannt")
            self.assertEqual(self.job("Anna Autorin - Gescannt")["status"], "done")

            def scanned():
                paths = [c[1] for c in fake.calls]
                return "/api/libraries/lib-books/scan" in paths and "/library/sections/7/refresh" in paths
            self.admin.wait(scanned, 75, what="scans after filing")
            scan = next(c for c in fake.calls if c[1] == "/api/libraries/lib-books/scan")
            self.assertEqual((scan[0], scan[2]), ("POST", "Bearer abs-geheim-123"))
            refresh = next(c for c in fake.calls if c[1] == "/library/sections/7/refresh")
            self.assertEqual(refresh[3], "plex-geheim-456")
            # the book is deleted from the library: its Audiobookshelf entry goes too (only the entry, not "hard"),
            # instead of staying behind as "missing" – and no other entry is touched
            rel = os.path.relpath(os.path.dirname(self.job("Anna Autorin - Gescannt")["dest"]), self.server.library)
            entry = {"id": "li-gescannt", "relPath": rel, "path": "/audiobooks/" + rel, "isMissing": False,
                     "media": {"duration": 60, "metadata": {"title": "Gescannt", "authorName": "Anna Autorin"}}}
            fake.extra_items.append(entry)
            scans = sum(c[1] == "/api/libraries/lib-books/scan" for c in fake.calls)
            res = self.admin.call("POST", "/api/library/delete", {"paths": [rel]})
            self.assertEqual(res["deleted"], 1, res)
            # Audiobookshelf has not called it missing yet (its scan is still running, or it followed a renamed
            # folder): the entry stays – removing it would make the book a new one under "recently added"
            self.admin.wait(lambda: sum(c[1] == "/api/libraries/lib-books/scan" for c in fake.calls) > scans, 75,
                            what="scan after deleting")
            time.sleep(2)
            self.assertFalse([c for c in fake.calls if c[0] == "DELETE"])
            # once it does, the entry goes (looked at again a little later)
            entry["isMissing"] = True
            self.admin.wait(lambda: any(c[:2] == ("DELETE", "/api/items/li-gescannt") for c in fake.calls) or None, 75,
                            what="Audiobookshelf entry removed")
            gone = [c for c in fake.calls if c[0] == "DELETE"]
            self.assertEqual([(c[1], c[2]) for c in gone], [("/api/items/li-gescannt", "Bearer abs-geheim-123")])
            # another server: the stored token does not go there
            moved = self.admin.call("PUT", "/api/sources", {"abs": {"url": "http://127.0.0.2:9", "library": "x"}})
            self.assertFalse(moved["abs"]["token_set"])
        finally:
            self.admin.call("PUT", "/api/sources", {"abs": {"url": ""}, "plex": {"url": ""}})
            fake.close()

    def test_a_rewritten_book_keeps_its_date_in_plex(self):
        """Plex dates a book whose file Hörwerk rewrote (here: a new cover) as just added: after the scan the book
        and its track get back the time Hörwerk first saw it. A book that really is new keeps Plex's date."""
        import struct
        import zlib

        def png(w=8, h=8):
            raw = b"".join(b"\x00" + b"\x40\x80\xc0" * w for _ in range(h))
            def chunk(k, d):
                return struct.pack(">I", len(d)) + k + d + struct.pack(">I", zlib.crc32(k + d) & 0xFFFFFFFF)
            return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0)) + chunk(b"IDAT", zlib.compress(raw)) + chunk(b"IEND", b"")

        fake = FakeMediaServers()
        try:
            started = time.time()
            self.admin.call("PUT", "/api/sources", {"plex": {"url": fake.url, "token": "plex-geheim-456", "section": "7"}})
            self.book("Anna Autorin - Wiedergelesen", "Wiedergelesen")
            job = self.job("Anna Autorin - Wiedergelesen")
            self.assertEqual(job["status"], "done", job)
            rel = os.path.relpath(os.path.dirname(job["dest"]), self.server.library)

            def refreshes():
                return sum(c[1] == "/library/sections/7/refresh" for c in fake.calls)
            self.admin.wait(refreshes, 75, what="scan after filing")
            later, now = time.time() + 7200, time.time()
            fake.plex_albums[:] = [
                {"ratingKey": "a-wieder", "addedAt": int(later), "tracks": [
                    {"ratingKey": "t-wieder", "addedAt": int(later), "file": f"/audiobooks/{rel}/{os.path.basename(job['dest'])}"}]},
                {"ratingKey": "a-neu", "addedAt": int(later) + 60, "tracks": [
                    {"ratingKey": "t-neu", "addedAt": int(later) + 60, "file": "/audiobooks/Bert Neu/Ganz neu/Ganz neu.m4b"}]},
                {"ratingKey": "a-alt", "addedAt": int(now) - 30 * 86400, "tracks": [
                    {"ratingKey": "t-alt", "addedAt": int(now) - 30 * 86400, "file": "/audiobooks/Alt/Alt/Alt.m4b"}]}]
            before = refreshes()
            folder = os.path.dirname(job["dest"])
            old = age(folder)
            seen = []                                   # the M4B's date at the moment Plex is asked to read the files
            fake.on_refresh = lambda: seen.append(os.stat(job["dest"]).st_mtime)
            status, _, body = self.server.request("PUT", f"/api/library/cover?path={quote(rel)}", raw=png(),
                                                  headers={**OWN, "Content-Type": "application/octet-stream"},
                                                  cookie=self.admin.cookie)
            self.assertEqual(status, 200, body)
            self.admin.wait(lambda: refreshes() > before, 75, what="scan after the new cover")

            def edits():
                found = [urllib.parse.parse_qs(urllib.parse.urlparse(c[1]).query) for c in fake.calls
                         if c[0] == "PUT" and c[1].startswith("/library/sections/7/all")]
                return [e for e in found if "addedAt.value" in e]      # not the cover's lock
            self.admin.wait(lambda: len(edits()) >= 2, 30, what="dates put back")
            time.sleep(1)
            got = sorted((e["type"][0], e["id"][0]) for e in edits())
            self.assertEqual(got, [("10", "t-wieder"), ("9", "a-wieder")])
            for e in edits():
                self.assertTrue(started - 5 <= int(e["addedAt.value"][0]) <= time.time(), e)
                self.assertEqual(e["addedAt.locked"], ["1"])
            self.assertTrue(all(c[3] == "plex-geheim-456" for c in fake.calls if c[0] == "PUT"))
            # Plex skips folders whose date did not change: it reads the new files first, then the dates go back
            self.assertTrue(seen and seen[0] > old + 3600, (seen, old))
            self.admin.wait(lambda: abs(os.stat(job["dest"]).st_mtime - old) < 1 or None, 30, what="dates put back on disk")
            kept_dates(self, folder, old)
        finally:
            self.admin.call("PUT", "/api/sources", {"plex": {"url": ""}})
            fake.close()

    def test_an_own_cover_reaches_audiobookshelf(self):
        """Audiobookshelf keeps its resized copies of a cover until the cover is set anew through its API – a
        cover.jpg rewritten in place goes unnoticed and the old picture stays in the library. After its scan the
        cover is set again (taken off first when it is the same path, so the copies go), so the new one shows."""
        jpeg = b"\xff\xd8\xff\xe0" + b"\x00" * 64 + b"\xff\xd9"
        fake = FakeMediaServers()
        try:
            self.admin.call("PUT", "/api/sources", {"abs": {"url": fake.url, "token": "abs-geheim-123", "library": "lib-books"}})
            self.book("Anna Autorin - Neu bebildert", "Neu bebildert")
            job = self.job("Anna Autorin - Neu bebildert")
            self.assertEqual(job["status"], "done", job)
            rel = os.path.relpath(os.path.dirname(job["dest"]), self.server.library)
            path = "/audiobooks/" + rel
            entry = {"id": "li-bild", "relPath": rel, "path": path, "isMissing": False,
                     "media": {"coverPath": path + "/cover.jpg", "metadata": {"title": "Neu bebildert", "authorName": "Anna Autorin"}},
                     "libraryFiles": [{"metadata": {"path": path + "/" + os.path.basename(job["dest"])}}]}
            fake.extra_items.append(entry)
            status, _, body = self.server.request("PUT", f"/api/library/cover?path={quote(rel)}", raw=jpeg,
                                                  headers={**OWN, "Content-Type": "application/octet-stream"},
                                                  cookie=self.admin.cookie)
            self.assertEqual(status, 200, body)

            def cover_calls():
                return [(c[0], c[1]) for c in fake.calls if c[1].startswith("/api/items/li-bild/cover")]
            # Audiobookshelf's scan has not read the file yet: the cover is left alone (no book without a picture)
            self.admin.wait(lambda: any(c[1] == "/api/items/li-bild" for c in fake.calls) or None, 75,
                            what="item looked at after the scan")
            self.assertEqual(cover_calls(), [])
            # once it has: taken off (the resized copies go) and set again
            entry["libraryFiles"].append({"metadata": {"path": path + "/cover.jpg"}})
            self.admin.wait(lambda: ("PATCH", "/api/items/li-bild/cover") in cover_calls() or None, 75,
                            what="cover set again in Audiobookshelf")
            self.assertEqual(cover_calls(), [("DELETE", "/api/items/li-bild/cover"), ("PATCH", "/api/items/li-bild/cover")])
            self.assertIn(("PATCH", "/api/items/li-bild/cover", {"cover": path + "/cover.jpg"}), fake.bodies)
            self.assertEqual(entry["media"]["coverPath"], path + "/cover.jpg")
            self.assertTrue(all(c[2] == "Bearer abs-geheim-123" for c in fake.calls if c[1].startswith("/api/items/")))
        finally:
            self.admin.call("PUT", "/api/sources", {"abs": {"url": ""}})
            fake.close()

    def test_an_own_cover_reaches_plex(self):
        """Plex keeps every picture it once had and shows the one chosen: the new cover is uploaded to the book's
        album after the scan (Plex shows an uploaded picture) and locked, so a refresh does not swap it back."""
        jpeg = b"\xff\xd8\xff\xe0" + b"\x01" * 64 + b"\xff\xd9"
        fake = FakeMediaServers()
        try:
            self.admin.call("PUT", "/api/sources", {"plex": {"url": fake.url, "token": "plex-geheim-456", "section": "7"}})
            self.book("Anna Autorin - Neues Bild", "Neues Bild")
            job = self.job("Anna Autorin - Neues Bild")
            self.assertEqual(job["status"], "done", job)
            rel = os.path.relpath(os.path.dirname(job["dest"]), self.server.library)
            old = int(time.time()) - 30 * 86400
            album = {"ratingKey": "a-bild", "title": "Neues Bild", "addedAt": old, "thumb": b"alt", "tracks": [
                {"ratingKey": "t-bild", "addedAt": old, "file": f"/audiobooks/{rel}/{os.path.basename(job['dest'])}"}]}
            # another book of the same name elsewhere is left alone
            other = {"ratingKey": "a-anders", "title": "Neues Bild", "addedAt": old, "thumb": b"anders", "tracks": [
                {"ratingKey": "t-anders", "addedAt": old, "file": "/audiobooks/Bert Neu/Neues Bild/Neues Bild.m4b"}]}
            fake.plex_albums[:] = [other, album]
            status, _, body = self.server.request("PUT", f"/api/library/cover?path={quote(rel)}", raw=jpeg,
                                                  headers={**OWN, "Content-Type": "application/octet-stream"},
                                                  cookie=self.admin.cookie)
            self.assertEqual(status, 200, body)

            def locked():
                return [urllib.parse.parse_qs(urllib.parse.urlparse(c[1]).query) for c in fake.calls
                        if c[0] == "PUT" and c[1].startswith("/library/sections/7/all") and "thumb.locked" in c[1]]
            self.admin.wait(lambda: locked() or None, 75, what="cover locked in Plex")
            self.assertEqual(album["thumb"], jpeg)
            self.assertEqual(other["thumb"], b"anders")
            self.assertEqual([(e["type"], e["id"], e["thumb.locked"]) for e in locked()], [(["9"], ["a-bild"], ["1"])])
            uploads = [c for c in fake.calls if c[0] == "POST" and c[1].endswith("/posters")]
            self.assertEqual([(c[1], c[3]) for c in uploads], [("/library/metadata/a-bild/posters", "plex-geheim-456")])
        finally:
            self.admin.call("PUT", "/api/sources", {"plex": {"url": ""}})
            fake.close()

    def test_reconciliation_shows_books_audiobookshelf_does_not_know(self):
        """Both ways: a filed book Audiobookshelf has no item for is listed, and goes from the list once it has."""
        fake = FakeMediaServers()
        try:
            self.admin.call("PUT", "/api/sources", {"abs": {"url": fake.url, "token": "abs-geheim-123", "library": "lib-books"}})
            self.book("Anna Autorin - Ungesehen", "Ungesehen")
            rel = os.path.relpath(os.path.dirname(self.job("Anna Autorin - Ungesehen")["dest"]), self.server.library)
            paths = self.admin.get("/api/library/books?ids=1")["paths"]
            self.assertIn(rel, paths)

            def item(p):
                return {"id": "li-" + p, "relPath": p, "path": "/audiobooks/" + p,
                        "media": {"duration": 60, "metadata": {"title": p, "authorName": "A"}}}
            fake.extra_items[:] = [item(p) for p in paths if p != rel]
            res = self.admin.get("/api/abs/orphans")
            self.assertEqual(([u["path"] for u in res["unseen"]], res["orphans"], res["note"]), ([rel], [], None), res)
            fake.extra_items.append(item(rel))
            self.assertEqual(self.admin.get("/api/abs/orphans")["unseen"], [])
            # Audiobookshelf knows nearly nothing: said once, instead of every book listed
            if len(paths) > 5:
                fake.extra_items.clear()
                res = self.admin.get("/api/abs/orphans")
                self.assertEqual(res["unseen"], [])
                self.assertIn("Audiobookshelf", res["note"])
            self.assertEqual(self.admin.call("POST", "/api/abs/scan", {}), {"ok": True})
            self.assertIn(("POST", "/api/libraries/lib-books/scan"), [c[:2] for c in fake.calls])
        finally:
            self.admin.call("PUT", "/api/sources", {"abs": {"url": ""}})
            fake.close()

    def test_family_links_audiobookshelf_and_sees_what_they_heard(self):
        fake = FakeMediaServers()
        try:
            self.admin.call("PUT", "/api/sources", {"abs": {"url": fake.url, "token": "abs-geheim-123", "library": "lib-books"}})
            eva = Client(self.server, *self._family())
            mine = eva.get("/api/me/listening")
            self.assertEqual((mine["available"]["abs"], mine["links"]["abs"], mine["recent"]), (True, None, None))
            status, _ = eva.call("POST", "/api/me/listening/abs", {"username": "eva", "password": "falsch"}, expect=None)
            self.assertEqual(status, 400)
            linked = eva.call("POST", "/api/me/listening/abs", {"username": "eva", "password": "richtig"})
            self.assertEqual(linked["links"]["abs"], {"id": "abs-eva", "name": "eva"})
            recent = eva.get("/api/me/listening")["recent"]
            self.assertEqual((recent["seconds"], recent["books"], recent["finished"]), (5400, 2, 1))
            accounts = self.admin.get("/api/listening/accounts")
            self.assertEqual([a["id"] for a in accounts["abs"]], ["abs-eva", "abs-max"])
            uid = next(u["id"] for u in accounts["users"] if u["links"]["abs"])
            stats = self.admin.get("/api/stats?period=30")
            self.assertEqual((stats["listen"]["seconds"], stats["listen"]["linked"]), (5400, 1))
            heard = self.admin.get(f"/api/stats/accounts/{uid}?period=30")["heard"]
            self.assertEqual(sorted(h["title"] for h in heard), ["Gehört", "Halb"])
            self.admin.call("PUT", "/api/listening/link", {"kind": "abs", "user_id": uid, "target_id": ""})
            self.assertIsNone(eva.get("/api/me/listening")["links"]["abs"])
            status, _ = self.admin.call("PUT", "/api/listening/link", {"kind": "abs", "user_id": uid, "target_id": "nicht-da"},
                                        expect=None)
            self.assertEqual(status, 400)
        finally:
            self.admin.call("PUT", "/api/sources", {"abs": {"url": ""}})
            fake.close()

    def _family(self):
        name, pw = "Familie Hören", "Kaffee Garten Hund Sonne 3"
        if not any(u["name"] == name for u in self.admin.get("/api/users")["users"]):
            self.admin.call("POST", "/api/users", {"name": name, "password": pw, "role": "user"})
        return name, pw


class JobList(unittest.TestCase):
    """The list of jobs is asked for all the time and pushed with every change: it stays small, however many books
    are finished. What only an opened job shows comes with the job itself."""

    @classmethod
    def setUpClass(cls):
        cls.s = Server({"METRICS_TOKEN": "prom-token-12345"}).start()
        cls.s.stop()
        db = sqlite3.connect(os.path.join(cls.s.config, "hoerwerk.db"))
        for i in range(200):
            db.execute("INSERT INTO jobs(id, kind, status, source, created, updated, data) VALUES(?,?,?,?,?,?,?)", cls.job(i, "done"))
        db.execute("INSERT INTO jobs(id, kind, status, source, created, updated, data) VALUES(?,?,?,?,?,?,?)", cls.job(200, "review"))
        db.execute("INSERT INTO jobs(id, kind, status, source, created, updated, data) VALUES(?,?,?,?,?,?,?)", cls.job(201, "failed"))
        db.commit()
        db.close()
        cls.s.start()
        cls.admin = Client(cls.s, ADMIN["name"], ADMIN["password"])

    @classmethod
    def tearDownClass(cls):
        cls.s.cleanup()

    @staticmethod
    def job(i, status):
        """One as it is stored after a real run: five hits with their descriptions, a folder of forty files. Finished in
        the order of their numbers, but queued the other way round."""
        text = "Ein Roman über eine lange Reise, die anders endet, als alle gedacht haben. " * 8
        book = {"asin": f"B0{i:08d}", "title": f"Das Buch Nummer {i}", "subtitle": "Roman", "authors": ["Anna Autorin"],
                "narrators": ["Sven Sprecher"], "series": "Die Reihe", "series_position": str(i), "runtime_min": 600,
                "release_date": "2020-01-01", "cover_url": f"https://images.example/{i}.jpg", "match": {"score": 0.97},
                "region": "de", "url": "https://shop.example/x", "publisher": "Verlag", "language": "german",
                "genres": ["Belletristik", "Roman"], "description": text, "source": "audible", "isbn": None}
        ident, source = f"{i:010x}", f"/inbox/Anna Autorin - Das Buch Nummer {i}"
        data = {"id": ident, "source": source, "rel": source[7:], "name": source[7:], "origin": "inbox", "status": status,
                "message": "Abgelegt", "progress": 1.0, "files": [f"CD {n // 10 + 1}/{n:02d} - Das Buch Nummer {i}.mp3" for n in range(40)],
                "duration": 36000.0, "hints": {"query": f"Das Buch Nummer {i}", "title": f"Das Buch Nummer {i}", "author": "Anna Autorin"},
                "candidates": [{**book, "asin": f"B{n}{i:08d}"} for n in range(5)], "match": None if status == "review" else book,
                "region": "de", "dest": f"/library/Anna Autorin/Das Buch Nummer {i}" if status == "done" else None,
                "error": "Kaputt" if status == "failed" else None, "log": ["10:00:00 Abgelegt"], "created": 5000.0 - i,
                "updated": 10000.0 + i, "converted_info": {"bitrate": "64k", "chapters": 40}, "stage": "done"}
        return ident, "audiobook", status, source, data["created"], data["updated"], json.dumps(data)

    def raw(self, path, **headers):
        status, h, body = self.s.request("GET", path, headers=headers, cookie=self.admin.cookie)
        self.assertEqual(status, 200)
        return h, body

    def test_the_list_is_small(self):
        _, body = self.raw("/api/audiobooks")
        self.assertLess(len(body), 100_000)
        d = json.loads(body)
        self.assertEqual((d["done"], d["review"]), (200, 1))
        done = [j for j in d["jobs"] if j["status"] == "done"]
        self.assertEqual([j["name"][-3:] for j in done[:3]], ["199", "198", "197"])       # finished last comes first
        self.assertLess(len(done), 50)
        self.assertEqual([j["status"] for j in d["jobs"][:2]], ["review", "failed"])      # what is open stands above
        # what the card shows is there, the rest only with the job itself
        self.assertEqual((done[0]["match"]["title"], done[0]["file_count"]), ("Das Buch Nummer 199", 40))
        for key in ("candidates", "files", "log"):
            self.assertNotIn(key, done[0])
        self.assertNotIn("description", done[0]["match"])
        failed = d["jobs"][1]
        self.assertEqual((failed["candidate_count"], "candidates" in failed), (5, False))
        self.assertEqual(len(self.admin.get(f"/api/audiobooks/{failed['id']}")["candidates"]), 5)
        # a decision needs the hits at once
        self.assertEqual(len(d["jobs"][0]["candidates"]), 5)
        self.assertIn("description", d["jobs"][0]["candidates"][0])

    def test_the_finished_ones_page_by_page(self):
        jobs = [j for j in self.admin.get("/api/audiobooks")["jobs"] if j["status"] == "done"]
        while True:
            page = self.admin.get(f"/api/audiobooks/finished?after={jobs[-1]['id']}&limit=60")
            self.assertEqual(page["done"], 200)
            self.assertLessEqual(len(page["jobs"]), 60)
            if not page["jobs"]:
                break
            jobs += page["jobs"]
        self.assertEqual([int(j["id"], 16) for j in jobs], list(range(199, -1, -1)))      # each one once, none missing
        # the job is gone meanwhile: from the start, nobody misses one
        page = self.admin.get("/api/audiobooks/finished?after=weg&limit=2")
        self.assertEqual([int(j["id"], 16) for j in page["jobs"]], [199, 198])
        self.assertEqual(self.admin.call("GET", "/api/audiobooks/finished?limit=x", expect=None)[0], 400)

    def test_answers_are_compressed(self):
        import gzip as gz
        h, plain = self.raw("/api/audiobooks")
        self.assertIsNone(h.get("content-encoding"))
        h, packed = self.raw("/api/audiobooks", **{"Accept-Encoding": "gzip, deflate, br"})
        self.assertEqual((h.get("content-encoding"), h.get("vary")), ("gzip", "Accept-Encoding"))
        self.assertEqual(json.loads(gz.decompress(packed))["done"], json.loads(plain)["done"])
        self.assertLess(len(packed), 20_000)
        # not worth it for a few bytes – and refused is refused
        self.assertIsNone(self.raw("/api/health", **{"Accept-Encoding": "gzip"})[0].get("content-encoding"))
        self.assertIsNone(self.raw("/api/audiobooks", **{"Accept-Encoding": "gzip;q=0"})[0].get("content-encoding"))

    def test_the_numbers_still_count_every_job(self):
        _, body = self.raw("/api/metrics", Authorization="Bearer prom-token-12345")
        self.assertIn('hoerwerk_jobs{status="done"} 200\n', body.decode())
        self.assertIn('hoerwerk_jobs{status="failed"} 1\n', body.decode())


class Live(ContractTest):
    def test_events_stream(self):
        c = http.client.HTTPConnection("127.0.0.1", self.server.port, timeout=10)
        c.request("GET", "/api/events?topics=audiobooks,library,progress",
                  headers={"Host": f"127.0.0.1:{self.server.port}", "Cookie": self.admin.cookie})
        r = c.getresponse()
        self.assertEqual(r.status, 200)
        self.assertTrue(r.getheader("Content-Type").startswith("text/event-stream"))
        seen = set()
        for _ in range(40):
            line = r.fp.readline().decode()
            if line.startswith("event:"):
                seen.add(line.split(":", 1)[1].strip())
            if line.startswith("data:") and seen:
                json.loads(line[5:])                                       # every event carries JSON
            if seen >= {"audiobooks", "library", "progress"}:
                break
        self.assertEqual(seen, {"audiobooks", "library", "progress"})
        c.close()

    def test_logs(self):
        res = self.admin.get("/api/logs?after=0&level=info")
        self.assertIn("entries", res)
        self.assertIsInstance(res["last"], int)


class SingleSignOn(unittest.TestCase):
    """Sign in with an OpenID Connect provider (Authelia, Authentik, Keycloak …) – the whole way through a browser,
    and every way it must not work: replayed or injected answers, forged tokens, another provider, wrong groups."""

    def setUp(self):
        self.s = Server().start()
        self.idp = FakeIdP()
        self.admin = Client(self.s, **ADMIN)

    def tearDown(self):
        self.idp.close()
        self.s.cleanup()

    def configure(self, **extra):
        return self.admin.call("PUT", "/api/sso", {"issuer": self.idp.issuer, "client_id": "hoerwerk",
                                                   "client_secret": "geheim-1234", "name": "Authelia", **extra})

    def start(self, link: Optional[Client] = None, nxt: str = "/requests"):
        """The button: (address of the provider's sign-in page, the flow cookie)."""
        if link:
            status, headers, body = self.s.request("POST", "/api/auth/sso/link", {}, headers=OWN, cookie=link.cookie)
            self.assertEqual(status, 200, body)
            url = json.loads(body)["url"]
        else:
            status, headers, _ = self.s.request("GET", f"/api/auth/sso/start?next={urllib.parse.quote(nxt)}")
            self.assertEqual(status, 303)
            url = headers["location"]
        self.assertTrue(url.startswith(self.idp.url + "/authorize?"), url)
        cookie = headers["set-cookie"]
        self.assertIn("HttpOnly", cookie)
        self.assertIn("SameSite=Lax", cookie)
        return url, cookie.split(";")[0]

    def sign_in(self, sub: str, info: Optional[dict] = None, amr=("pwd",), link: Optional[Client] = None, nxt="/requests"):
        url, flow = self.start(link, nxt)
        back = self.idp.authorize(url, sub, info, amr)
        cookies = "; ".join(c for c in (flow, link.cookie if link else "") if c)
        status, headers, _ = self.s.request("GET", back, cookie=cookies)
        self.assertEqual(status, 303)
        return headers["location"], headers.get("set-cookie", "")

    def test_link_then_sign_in_and_everything_that_must_fail(self):
        # not set up: the button leads back to the login page
        self.assertEqual(self.s.request("GET", "/api/auth/sso/start")[1]["location"], "/login?sso_error=unreachable")
        self.assertIsNone(json.loads(self.s.request("GET", "/api/auth/status")[2])["sso"])
        # a provider whose document names another issuer (mix-up) is not taken
        status, data = self.admin.call("PUT", "/api/sso", {"issuer": self.idp.issuer + "/other", "client_id": "hoerwerk"},
                                       expect=None)
        self.assertEqual(status, 400, data)
        cfg = self.configure()
        self.assertTrue(cfg["configured"])
        self.assertTrue(cfg["secret_set"])
        self.assertNotIn("geheim", json.dumps(self.admin.get("/api/sso")))                  # the secret never comes back
        self.assertTrue(cfg["redirect_uri"].endswith("/api/auth/sso/callback"))
        self.assertEqual(json.loads(self.s.request("GET", "/api/auth/status")[2])["sso"], {"name": "Authelia", "only": False})

        # an identity that belongs to no account gets none (no account is made, none is taken by its name)
        self.admin.call("POST", "/api/users", {**FAMILY, "role": "user"})
        self.assertEqual(self.sign_in("s-eva", {"preferred_username": "Eva"})[0], "/login?sso_error=nouser")

        # Eva links her account under "Konto" (signed in with her password) …
        eva = Client(self.s, **FAMILY)
        self.assertEqual(self.sign_in("s-eva", {"preferred_username": "eva"}, link=eva)[0], "/account?sso=linked")
        self.assertEqual(eva.get("/api/auth/me")["sso"], {"name": "Authelia", "linked": True, "made": False})
        # … the provider got the client secret (basic) and the PKCE verifier
        self.assertTrue(self.idp.token_calls[-1]["code_verifier"])
        self.assertNotIn("client_secret", self.idp.token_calls[-1])
        # … and from now on signs in without a password, landing where she wanted to go
        where, cookie = self.sign_in("s-eva")
        self.assertEqual(where, "/requests")
        browser = Client(self.s)
        browser.cookie = cookie.split(";")[0]
        self.assertEqual(browser.get("/api/auth/me")["name"], "Eva")
        with open(os.path.join(self.s.config, "logs", "auth.log"), encoding="utf-8") as fh:
            self.assertIn("via=sso", fh.read())
        # someone else cannot link the same identity to their account
        self.assertEqual(self.sign_in("s-eva", link=self.admin)[0], "/account?sso_error=taken")
        self.assertEqual([u["sso"] for u in self.admin.get("/api/users")["users"] if u["name"] == "Eva"], [True])

        # the same answer twice (a replayed code): the sign-in is used up
        url, flow = self.start()
        back = self.idp.authorize(url, "s-eva")
        self.assertEqual(self.s.request("GET", back, cookie=flow)[0], 303)
        self.assertEqual(self.s.request("GET", back, cookie=flow)[1]["location"], "/login?sso_error=expired")
        # an answer opened in a browser that did not start it (login CSRF): no flow cookie, nothing happens
        url, flow = self.start()
        back = self.idp.authorize(url, "s-eva")
        status, headers, _ = self.s.request("GET", back)
        self.assertEqual((status, headers["location"]), (303, "/login?sso_error=expired"))
        self.assertNotIn("hw_session", headers.get("set-cookie", ""))
        # another state, another issuer in the answer (RFC 9207)
        url, flow = self.start()
        back = self.idp.authorize(url, "s-eva")
        self.assertEqual(self.s.request("GET", re.sub("state=[^&]+", "state=x", back), cookie=flow)[1]["location"],
                         "/login?sso_error=state")
        url, flow = self.start()
        back = self.idp.authorize(url, "s-eva").replace(urllib.parse.quote(self.idp.issuer, safe=""), "https%3A%2F%2Fevil.example")
        self.assertEqual(self.s.request("GET", back, cookie=flow)[1]["location"], "/login?sso_error=issuer")
        # forged ID tokens: another key, a replayed nonce, for another client, expired
        for forge in ("key", "nonce", "aud", "expired"):
            self.idp.forge = forge
            self.assertEqual(self.sign_in("s-eva")[0], "/login?sso_error=token", forge)
        self.idp.forge = ""
        # the person said no at the provider
        url, flow = self.start()
        q = dict(urllib.parse.parse_qsl(urllib.parse.urlparse(url).query))
        denied = f"/api/auth/sso/callback?error=access_denied&state={q['state']}"
        self.assertEqual(self.s.request("GET", denied, cookie=flow)[1]["location"], "/login?sso_error=denied")
        # only own pages after the sign-in
        self.assertEqual(self.sign_in("s-eva", nxt="//evil.example")[0], "/")

        # "only via the provider": the password no longer works for family accounts – for admins it stays
        self.configure(only=True)
        status, _, body = self.s.request("POST", "/api/auth/login", FAMILY, headers=OWN)
        self.assertEqual(status, 403, body)
        self.assertIn("Authelia", json.loads(body)["error"])
        Client(self.s, **ADMIN)
        # the secret stays when the settings are saved again without it
        self.admin.call("PUT", "/api/sso", {"issuer": self.idp.issuer, "client_id": "hoerwerk", "name": "Authelia"})
        self.assertEqual(self.sign_in("s-eva")[0], "/requests")
        # Eva unlinks: the identity no longer opens her account
        eva.call("DELETE", "/api/auth/sso/link")
        self.assertEqual(self.sign_in("s-eva")[0], "/login?sso_error=nouser")

    def test_settings_name_the_field_look_the_issuer_up_and_keep_the_details_when_off(self):
        """Saving says which field is missing or wrong (and never "saved" for an empty form), the issuer is looked up
        while it is typed, switching off keeps the details for switching on again – deleting them is its own step."""
        def refused(body, path="/api/sso", method="PUT"):
            status, data = self.admin.call(method, path, body, expect=None)
            self.assertEqual(status, 400, data)
            return data.get("field")

        self.assertEqual(refused({"name": "Authelia"}), "issuer")                         # nothing entered
        self.assertEqual(refused({"issuer": self.idp.issuer, "name": "Authelia"}), "client_id")
        self.assertEqual(refused({"issuer": self.idp.issuer + "/nothing", "client_id": "hoerwerk"}), "issuer")
        self.assertEqual(refused({"issuer": "ftp://auth.example", "client_id": "hoerwerk"}), "issuer")
        self.assertFalse(self.admin.get("/api/sso")["configured"])
        # looked up while typing – the document's own address pasted is tidied; nothing is saved by it
        found = self.admin.call("POST", "/api/sso/check", {"issuer": self.idp.issuer + "/.well-known/openid-configuration"})
        self.assertEqual((found["issuer"], found["product"], found["client_id"]), (self.idp.issuer, "", ""))
        self.assertEqual(refused({"issuer": self.idp.issuer + "/nothing"}, "/api/sso/check", "POST"), "issuer")
        self.assertEqual(refused({"issuer": ""}, "/api/sso/check", "POST"), "issuer")
        self.assertFalse(self.admin.get("/api/sso")["configured"])

        # switched off: no button on the login page, the details (and the secret) stay …
        self.configure()
        off = self.admin.call("PUT", "/api/sso", {"off": True})
        self.assertEqual((off["configured"], off["off"], off["issuer"], off["client_id"], off["name"], off["secret_set"]),
                         (False, True, self.idp.issuer, "hoerwerk", "Authelia", True))
        self.assertIsNone(json.loads(self.s.request("GET", "/api/auth/status")[2])["sso"])
        self.assertEqual(self.s.request("GET", "/api/auth/sso/start")[1]["location"], "/login?sso_error=unreachable")
        # … so one save switches it on again, with the stored secret
        on = self.admin.call("PUT", "/api/sso", {"issuer": off["issuer"], "client_id": off["client_id"], "name": off["name"]})
        self.assertEqual((on["configured"], on["off"], on["secret_set"]), (True, False, True))
        self.admin.call("POST", "/api/users", {**FAMILY, "role": "user"})
        self.assertEqual(self.sign_in("s-eva", link=Client(self.s, **FAMILY))[0], "/account?sso=linked")
        self.assertNotIn("client_secret", self.idp.token_calls[-1])                       # sent as basic auth again
        # deleted: nothing of the provider stays
        gone = self.admin.call("PUT", "/api/sso", {"off": True, "forget": True})
        self.assertEqual((gone["configured"], gone["issuer"], gone["client_id"], gone["secret_set"]), (False, "", "", False))

    def test_accounts_from_the_provider_with_groups(self):
        self.configure(create=True, admin_group="hoerwerk-admins", allowed_group="familie")
        # not in the allowed group: no account
        self.assertEqual(self.sign_in("s-x", {"preferred_username": "fremd", "groups": ["gäste"]})[0],
                         "/login?sso_error=group")
        self.assertNotIn("fremd", [u["name"] for u in self.admin.get("/api/users")["users"]])
        # in the group: an account is made on the first sign-in, the admin group makes it an admin
        where, _ = self.sign_in("s-max", {"preferred_username": "max", "groups": ["familie", "hoerwerk-admins"]})
        self.assertEqual(where, "/requests")
        users = {u["name"]: u for u in self.admin.get("/api/users")["users"]}
        self.assertEqual((users["max"]["role"], users["max"]["sso"]), ("admin", True))
        self.assertIn("Authelia", users["max"]["origin"])
        # out of the admin group at the provider: no admin any more after the next sign-in
        self.sign_in("s-max", {"preferred_username": "max", "groups": ["familie"]})
        self.assertEqual({u["name"]: u["role"] for u in self.admin.get("/api/users")["users"]}["max"], "user")
        # a second person with the same user name gets an own account, never max's
        self.sign_in("s-other", {"preferred_username": "max", "groups": ["familie"]})
        names = [u["name"] for u in self.admin.get("/api/users")["users"]]
        self.assertIn("max2", names)
        # an account the provider made cannot unlink itself (it has no password to sign in with)
        _, cookie = self.sign_in("s-max", {"preferred_username": "max", "groups": ["familie"]})
        mx = Client(self.s)
        mx.cookie = cookie.split(";")[0]
        self.assertEqual(mx.call("DELETE", "/api/auth/sso/link", expect=None)[0], 400)
        # an admin can take a link away
        uid = {u["name"]: u["id"] for u in self.admin.get("/api/users")["users"]}["max2"]
        self.admin.call("DELETE", f"/api/users/{uid}/sso")
        self.assertFalse({u["name"]: u["sso"] for u in self.admin.get("/api/users")["users"]}["max2"])
        # the family account cannot change the settings
        self.assertEqual(mx.call("PUT", "/api/sso", {"issuer": ""}, expect=None)[0], 403)

    def test_own_second_factor_is_still_asked_after_the_provider(self):
        """The provider saw only a password and the account has a Hörwerk second factor: no session before the code."""
        import base64
        import hashlib
        import hmac as hmaclib

        def code(secret: str, step: int) -> str:
            key = base64.b32decode(secret + "=" * (-len(secret) % 8), casefold=True)
            d = hmaclib.new(key, step.to_bytes(8, "big"), hashlib.sha1).digest()
            o = d[-1] & 15
            return f"{(int.from_bytes(d[o:o + 4], 'big') & 0x7FFFFFFF) % 1000000:06d}"

        self.configure()
        name, pw = "Zweifaktor", "Kaffee Garten Hund Regen 9"
        self.admin.call("POST", "/api/users", {"name": name, "password": pw, "role": "user"})
        user = Client(self.s, name, pw)
        setup = user.call("POST", "/api/auth/totp/setup")
        step = int(time.time() // 30)
        user.call("POST", "/api/auth/totp/confirm", {"code": code(setup["secret"], step)})
        self.assertEqual(self.sign_in("s-z", link=user)[0], "/account?sso=linked")

        where, cookie = self.sign_in("s-z", amr=("pwd",), nxt="/requests")
        self.assertTrue(where.startswith("/login#sso_totp="), where)
        self.assertNotIn("hw_session=", cookie, "no session before the second factor")
        fragment = dict(urllib.parse.parse_qsl(where.split("#", 1)[1]))
        self.assertEqual(fragment["next"], "/requests")
        status, _, _ = self.s.request("POST", "/api/auth/login/totp", {"ticket": fragment["sso_totp"], "code": "000000"
                                      if code(setup["secret"], step + 1) != "000000" else "111111"}, headers=OWN)
        self.assertEqual(status, 401)
        status, headers, body = self.s.request("POST", "/api/auth/login/totp",
                                               {"ticket": fragment["sso_totp"], "code": code(setup["secret"], step + 1)},
                                               headers=OWN)
        self.assertEqual(status, 200, body)
        self.assertIn("hw_session=", headers.get("set-cookie", ""))

        # the provider reports a second factor of its own (amr): it is not asked twice
        where, cookie = self.sign_in("s-z", amr=("pwd", "otp"))
        self.assertEqual(where, "/requests")
        self.assertIn("hw_session=", cookie)


class Lifecycle(unittest.TestCase):
    def test_sigterm_ends_in_order(self):
        s = Server().start()
        try:
            t0 = time.monotonic()
            code = s.stop(signal.SIGTERM, timeout=10)
            self.assertLess(time.monotonic() - t0, 9)                     # within Docker's grace time
            self.assertEqual(code, 0, s.output())
            wal = os.path.join(s.config, "hoerwerk.db-wal")
            self.assertTrue(not os.path.exists(wal) or os.path.getsize(wal) == 0)
        finally:
            s.cleanup()

    def test_the_log_page_holds_the_3000_entries_it_promises(self):
        s = Server()
        os.makedirs(os.path.join(s.config, "logs"))
        with open(os.path.join(s.config, "logs", "hoerwerk.log"), "w", encoding="utf-8") as fh:
            fh.writelines(json.dumps({"time": time.time(), "level": "info", "source": "Start", "text": f"Zeile {i}"}) + "\n"
                          for i in range(4000))
        s.start()
        try:
            entries = Client(s, ADMIN["name"], ADMIN["password"]).get("/api/logs?after=0&level=info")["entries"]
            self.assertEqual(len(entries), 3000)
            self.assertIn("Zeile 3999", [e["text"] for e in entries])
        finally:
            s.cleanup()

    def test_failed_first_admin_leaves_no_open_setup(self):
        """AUTH_USER/AUTH_PASS could not be stored (database busy or broken at the start): the first account must
        still need the setup code from the log – an empty code must not make anyone on the network the admin."""
        s = Server(env={"AUTH_USER": "", "AUTH_PASS": ""}).start()
        try:
            self.assertEqual(s.stop(signal.SIGTERM), 0, s.output())
            db = os.path.join(s.config, "hoerwerk.db")
            with sqlite3.connect(db) as c:
                c.execute("CREATE TRIGGER no_users BEFORE INSERT ON users BEGIN SELECT RAISE(ABORT, 'busy'); END")
            s.env.update({"AUTH_USER": ADMIN["name"], "AUTH_PASS": ADMIN["password"]})
            s.start()
            with sqlite3.connect(db) as c:
                c.execute("DROP TRIGGER no_users")
            for code in ("", "   "):
                status, _, body = s.request("POST", "/api/auth/setup",
                                            {"code": code, "name": "mallory", "password": "Fremder-Zugriff-Kaffee-9"},
                                            headers=OWN)
                self.assertEqual(status, 403, body)
        finally:
            s.stop()
            s.cleanup()

    def test_renaming_many_books_goes_on_after_a_restart(self):
        """An update (docker stop, new image) in the middle of "rename the chapters of all these books": what was not
        done yet is done after the next start – without anyone asking again."""
        s = Server(env={"FFMPEG_SANDBOX": "off"})
        # while the file "slow" is there, looking at the chapters of a book takes a moment: the batch lasts for seconds,
        # however fast the server is and however long signing in takes on a busy machine
        slow, probe = os.path.join(s.dir, "slow"), os.path.join(s.dir, "ffprobe")
        with open(probe, "w", encoding="utf-8") as fh:
            fh.write(f'#!/bin/sh\ncase "$*" in *-show_chapters*) [ -f {slow} ] && sleep 0.5;; esac\nexec {shutil.which("ffprobe")} "$@"\n')
        os.chmod(probe, 0o755)
        s.env["FFPROBE"] = probe
        try:
            meta = os.path.join(s.dir, "kapitel.txt")
            with open(meta, "w", encoding="utf-8") as fh:
                fh.write(";FFMETADATA1\nalbum=Stapel\nartist=Anna Autorin\n" + "".join(
                    f"[CHAPTER]\nTIMEBASE=1/1000\nSTART={i * 1000}\nEND={(i + 1) * 1000}\ntitle=Stapel - Kapitel {i + 1}\n" for i in range(3)))
            one = os.path.join(s.dir, "one.m4b")
            subprocess.run(["ffmpeg", "-nostdin", "-v", "error", "-y", "-f", "lavfi", "-i", "sine=f=440:d=3", "-i", meta, "-map", "0:a",
                            "-map_metadata", "1", "-map_chapters", "1", "-c:a", "aac", "-f", "mp4", one], check=True)
            for i in range(20):
                folder = os.path.join(s.library, "Anna Autorin", f"Buch {i:02d}")
                os.makedirs(folder)
                shutil.copyfile(one, os.path.join(folder, "Buch.m4b"))
            s.start()
            admin = Client(s, ADMIN["name"], ADMIN["password"])
            todo = lambda: admin.get("/api/library/books?issue=chapters&limit=100")["total"]      # noqa: E731
            admin.wait(lambda: todo() == 20, 60, what="the check to find all books")
            paths = [b["path"] for b in admin.get("/api/library/books?issue=chapters&limit=100")["books"]]
            open(slow, "w").close()
            admin.call("POST", "/api/library/chapters/batch", {"paths": paths})
            self.assertEqual(s.stop(signal.SIGTERM), 0, s.output())
            s.start()
            admin = Client(s, ADMIN["name"], ADMIN["password"])
            self.assertGreater(todo(), 0)                                       # stopped in the middle
            os.remove(slow)
            admin.wait(lambda: todo() == 0, 60, what="the rest to be renamed after the restart")
            # done is done: another start begins nothing
            self.assertEqual(s.stop(signal.SIGTERM), 0, s.output())
            s.start()
            admin = Client(s, ADMIN["name"], ADMIN["password"])
            time.sleep(1)
            self.assertEqual(admin.get("/api/library/check")["chapters"]["total"], 0)
        finally:
            s.stop()
            s.cleanup()

    def test_fine_as_it_is_settles_the_chapters_for_good(self):
        """"Passt so" under "Kapitel" takes a book off that list – and only there: also after a restart, after a new check
        and when the rules change (a new version of the check). An own cover says nothing about the chapters."""
        s = Server()
        try:
            meta = os.path.join(s.dir, "kapitel.txt")
            with open(meta, "w", encoding="utf-8") as fh:
                fh.write(";FFMETADATA1\nartist=Anna Autorin\n" + "".join(
                    f"[CHAPTER]\nTIMEBASE=1/1000\nSTART={i * 1000}\nEND={(i + 1) * 1000}\ntitle=Track {i + 1:02d}\n" for i in range(3)))
            for name in ("Eins", "Zwei"):
                folder = os.path.join(s.library, "Anna Autorin", name)
                os.makedirs(folder)
                subprocess.run(["ffmpeg", "-nostdin", "-v", "error", "-y", "-f", "lavfi", "-i", "sine=f=440:d=3", "-i", meta, "-map", "0:a",
                                "-map_metadata", "1", "-map_chapters", "1", "-metadata", f"album={name}", "-c:a", "aac", "-f", "mp4",
                                os.path.join(folder, name + ".m4b")], check=True)
            s.start()
            admin = Client(s, ADMIN["name"], ADMIN["password"])
            one, two = "Anna Autorin/Eins", "Anna Autorin/Zwei"
            on = lambda task: {b["path"] for b in admin.get(f"/api/library/books?issue={task}&limit=100")["books"]}     # noqa: E731

            def again():
                admin.call("POST", "/api/library/check", {"on": True})
                admin.wait(lambda: not admin.get("/api/library/check")["running"], 60, what="the check")
            admin.wait(lambda: on("chapters") == {one, two}, 60, what="both books under chapters")
            self.assertEqual(admin.call("POST", "/api/library/settle", {"paths": [one], "task": "chapters"})["changed"], 1)
            self.assertEqual(on("chapters"), {two})
            self.assertIn(one, on("match"))                                    # nothing was said about the match
            png = subprocess.run(["ffmpeg", "-nostdin", "-v", "error", "-f", "lavfi", "-i", "color=red:s=64x64", "-frames:v", "1", "-f",
                                  "image2pipe", "-c:v", "png", "-"], capture_output=True, check=True).stdout
            status, _, body = s.request("PUT", "/api/library/cover?path=" + quote(two), raw=png,
                                        headers={**OWN, "Content-Type": "image/png"}, cookie=admin.cookie)
            self.assertEqual(status, 200, body)
            self.assertNotIn(two, on("match"))                                 # an own cover settles the match …
            self.assertEqual(on("chapters"), {two})                            # … but not the chapters
            again()
            self.assertEqual(on("chapters"), {two})
            # a restart, and an update whose check starts over
            self.assertEqual(s.stop(signal.SIGTERM), 0, s.output())
            for db in pathlib.Path(s.config).glob("*.db"):
                with sqlite3.connect(db) as c:
                    c.execute("UPDATE kv SET value=json_set(value,'$.v',1) WHERE key='library_check'")
            s.start()
            admin = Client(s, ADMIN["name"], ADMIN["password"])
            admin.wait(lambda: on("chapters") == {two}, 60, what="the list after the update")
            # taken back: looked at like any other book
            admin.call("POST", "/api/library/settle", {"paths": [one], "undo": True})
            self.assertEqual(on("chapters"), {one, two})
            # said without a task open (the menu of a book): everything is fine
            admin.call("POST", "/api/library/settle", {"paths": [one]})
            self.assertEqual((on("chapters"), one in on("match")), ({two}, False))
        finally:
            s.stop()
            s.cleanup()

    def test_the_check_notices_files_that_are_gone(self):
        """MP3s beside a newer M4B are found as its second copy. Moved away by something else than the button, the date
        of the book stays the same – the next check must notice all the same, also for a leftover (no audio file)."""
        s = Server()
        try:
            folder = os.path.join(s.library, "Anna Autorin", "Doppelt")
            os.makedirs(folder)
            tags = ["-metadata", "album=Doppelt", "-metadata", "artist=Anna Autorin"]
            mp3s = [os.path.join(folder, f"0{i} - Kapitel {i}.mp3") for i in (1, 2)]
            for f in mp3s:
                subprocess.run(["ffmpeg", "-nostdin", "-v", "error", "-y", "-f", "lavfi", "-i", "sine=f=440:d=310", "-b:a", "32k", *tags, f], check=True)
                os.utime(f, (1_600_000_000, 1_600_000_000))
            subprocess.run(["ffmpeg", "-nostdin", "-v", "error", "-y", "-f", "lavfi", "-i", "sine=f=440:d=620", "-c:a", "aac", "-b:a", "32k",
                            *tags, "-f", "mp4", os.path.join(folder, "Doppelt.m4b")], check=True)
            left = os.path.join(folder, "accessTest")
            open(left, "w").close()
            s.start()
            admin = Client(s, ADMIN["name"], ADMIN["password"])
            cleanup = lambda: admin.get("/api/library/books?issue=duplicates&limit=100")["cleanup"]      # noqa: E731

            def again():
                admin.call("POST", "/api/library/scan")
                admin.call("POST", "/api/library/check", {"on": True})
                return cleanup()
            admin.wait(lambda: len(cleanup()) == 3, 60, what="the copies and the leftover")
            for f in mp3s:
                os.remove(f)
            admin.wait(lambda: len(again()) == 1, 15, what="the check to notice that the MP3s are gone")
            os.remove(left)
            admin.wait(lambda: not again(), 15, what="the check to notice that the leftover is gone")
        finally:
            s.stop()
            s.cleanup()

    def test_interrupted_job_is_finished_after_a_restart(self):
        """docker stop during the conversion: the job goes back to the queue, and after the next start it is filed –
        exactly once (docs/JOBS.md)."""
        s = Server().start()
        try:
            folder = os.path.join(s.dir, "lang")
            tone(os.path.join(folder, "01.mp3"), seconds=300, tags={"artist": "Anna Autorin", "album": "Lang"})
            os.rename(folder, os.path.join(s.inbox, "Anna Autorin - Lang"))
            s.scan_now()
            admin = Client(s, ADMIN["name"], ADMIN["password"])
            jobs = lambda: admin.get("/api/audiobooks")["jobs"]                 # noqa: E731
            admin.wait(lambda: [j for j in jobs() if j["status"] == "converting"], 120, step=0.1, what="converting")
            self.assertEqual(s.stop(signal.SIGTERM), 0, s.output())
            s.start()
            admin = Client(s, ADMIN["name"], ADMIN["password"])
            done = admin.wait(lambda: [j for j in jobs() if j["status"] in ("done", "failed")], 180, what="filed")[0]
            self.assertEqual(done["status"], "done", done.get("error"))
            self.assertEqual(len(jobs()), 1)
            log = admin.get(f'/api/audiobooks/{done["id"]}')["log"]
            self.assertTrue(any("unterbrochen" in line for line in log), log)
            m4bs = [f for _, _, files in os.walk(s.library) for f in files if f.endswith(".m4b")]
            self.assertEqual(m4bs, ["Lang.m4b"])
            leftovers = [f for _, _, files in os.walk(s.library) for f in files if f.startswith(".")]
            self.assertEqual(leftovers, [])                                     # no half copy left behind
        finally:
            s.cleanup()

    def test_many_books_at_once(self):
        """Eight folders land in the inbox together while the list is polled: every one is filed, the server
        keeps answering (the scanner adding jobs and the workers starting them once blocked each other forever)."""
        s = Server().start()
        try:
            admin = Client(s, ADMIN["name"], ADMIN["password"])
            stage = os.path.join(s.dir, "stage")
            for i in range(8):
                tone(os.path.join(stage, f"Autor {i} - Buch {i}", "01.mp3"), seconds=20,
                     tags={"artist": f"Autor {i}", "album": f"Buch {i}", "title": "Kapitel 1"})
            for name in os.listdir(stage):
                os.rename(os.path.join(stage, name), os.path.join(s.inbox, name))
            s.scan_now()

            def filed():
                jobs = admin.get("/api/audiobooks")["jobs"]
                return jobs if len(jobs) == 8 and all(j["status"] in ("done", "failed", "review") for j in jobs) else None
            jobs = admin.wait(filed, 90, step=0.05, what="eight books filed")
            self.assertEqual({j["status"] for j in jobs}, {"done"})
            self.assertEqual(s.stop(signal.SIGTERM), 0, s.output())
        finally:
            s.cleanup()

    def test_library_is_converted_bit_by_bit(self):
        """The gentle conversion: MP3 books of the library become M4Bs one after the other, each as a job of its
        own with one core at the lowest priority; when nothing is left it switches itself off."""
        s = Server(env={"TRICKLE_SECONDS": "1"})
        for i in (1, 2):
            tone(os.path.join(s.library, "Lena Langsam", f"Altes Buch {i}", "01.mp3"),
                 tags={"artist": "Lena Langsam", "album": f"Altes Buch {i}", "title": "Teil 1"})
        s.start()
        try:
            admin = Client(s, ADMIN["name"], ADMIN["password"])
            admin.wait(lambda: admin.get("/api/library")["other"] == 2 or None, 30, what="library scanned")
            self.assertEqual(admin.get("/api/library")["trickle"], {"on": False, "left": 2})
            time.sleep(2.5)
            self.assertEqual(admin.get("/api/audiobooks")["jobs"], [])           # nothing happens unasked
            self.assertEqual(admin.call("POST", "/api/library/trickle", {"on": True})["on"], True)
            status, _ = admin.call("POST", "/api/library/trickle", {"on": "ja"}, expect=None)
            self.assertEqual(status, 400)

            def finished():
                st = admin.get("/api/library")
                return st if st["other"] == 0 and not st["trickle"]["on"] else None
            admin.wait(finished, 120, what="both books converted, trickle off")
            jobs = admin.get("/api/audiobooks")["jobs"]
            self.assertEqual(sorted(j["status"] for j in jobs), ["done", "done"])
            log = admin.get(f'/api/audiobooks/{jobs[0]["id"]}')["log"]
            self.assertTrue(any("Schonende Umwandlung" in line for line in log), log)
            m4bs = sorted(f for _, _, files in os.walk(s.library) for f in files if f.endswith(".m4b"))
            self.assertEqual(m4bs, ["Altes Buch 1.m4b", "Altes Buch 2.m4b"])
        finally:
            s.cleanup()

    def test_crash_while_filing_loses_nothing(self):
        """The server dies in the middle of filing (power cut, kill -9) – on the next start the journal decides:
        the new M4B is not in the library → the old copy goes back to its place; it is there → the old copy is
        archived and the job is done. Half copies are removed, nothing is lost or filed twice (docs/JOBS.md)."""
        s = Server().start()
        try:
            admin = Client(s, ADMIN["name"], ADMIN["password"])
            tags = {"artist": "Karl Krach", "album_artist": "Karl Krach", "album": "Stromausfall"}
            deliver(s.inbox, "Karl Krach - Stromausfall", {"01.mp3": tags})
            jobs = lambda: admin.get("/api/audiobooks")["jobs"]                 # noqa: E731
            job = admin.wait(lambda: [j for j in jobs() if j["status"] in ("done", "failed")], 90, what="filed")[0]
            self.assertEqual(job["status"], "done", job)
            dest = job["dest"]
            folder, parent = os.path.dirname(dest), os.path.dirname(os.path.dirname(dest))
            hidden = os.path.join(parent, f'.br-alt-{job["id"]}-{os.path.basename(folder)}')
            db = os.path.join(s.config, "hoerwerk.db")

            def crash(change) -> None:
                """Stop, put the job's row into the state a crash would have left, start again."""
                s.stop(signal.SIGKILL)
                con = sqlite3.connect(db)
                data = json.loads(con.execute("SELECT data FROM jobs WHERE id=?", (job["id"],)).fetchone()[0])
                change(data)
                con.execute("UPDATE jobs SET data=?, status=? WHERE id=?", (json.dumps(data), data["status"], job["id"]))
                con.commit()
                con.close()
                s.start()

            # 1) the old copy was put aside, the new one never arrived
            def parked_only(data):
                os.rename(folder, hidden)
                data["filing"] = {"parked": [[hidden, folder, "archive"]]}
            crash(parked_only)
            admin = Client(s, ADMIN["name"], ADMIN["password"])
            self.assertTrue(os.path.isfile(dest), "the old copy is back at its place")
            self.assertFalse(os.path.exists(hidden))
            log = admin.get(f'/api/audiobooks/{job["id"]}')["log"]
            self.assertTrue(any("wieder an ihren Platz" in line for line in log), log)

            # 2) the new copy arrived, the crash came before the old one was archived – and a half copy lies around
            old_copy = os.path.join(hidden, "alt.m4b")
            part = os.path.join(folder, ".hw-part-Rest.m4b")

            def placed_not_settled(data):
                os.makedirs(hidden)
                with open(old_copy, "wb") as fh:
                    fh.write(b"alte Fassung")
                with open(part, "wb") as fh:
                    fh.write(b"halb")
                data.update(status="tagging", stage="finish", dest=None,
                            m4b=os.path.join(s.dir, "weg", "book.m4b"),
                            filing={"parked": [[hidden, folder + " (alt)", "archive"]], "folder": folder,
                                    "file": os.path.basename(dest), "size": os.path.getsize(dest)})
            crash(placed_not_settled)
            admin = Client(s, ADMIN["name"], ADMIN["password"])
            again = admin.wait(lambda: [j for j in jobs() if j["id"] == job["id"] and j["status"] == "done"], 30,
                               what="done after the restart")[0]
            self.assertEqual(again["dest"], dest)
            self.assertFalse(os.path.exists(part), "half copies are removed")
            self.assertFalse(os.path.exists(hidden))
            archived = [os.path.join(d, f) for d, _, files in os.walk(os.path.join(s.inbox, "_ersetzt")) for f in files
                        if not f.startswith(".")]  # without the bin's ledger
            self.assertEqual([os.path.basename(a) for a in archived], ["alt.m4b"], "the old copy is archived, not lost")
            m4bs = [f for _, _, files in os.walk(s.library) for f in files if f.endswith(".m4b")]
            self.assertEqual(m4bs, [os.path.basename(dest)])                     # filed exactly once
            self.assertEqual(len(jobs()), 1)
        finally:
            s.cleanup()

    def test_schema(self):
        """A fresh database has exactly the schema of contract/schema.sql (tables, indexes, user_version)."""
        s = Server().start()
        try:
            s.stop()
            con = sqlite3.connect(os.path.join(s.config, "hoerwerk.db"))
            have = [r[0].strip() + ";" for r in con.execute(
                "SELECT sql FROM sqlite_master WHERE sql IS NOT NULL AND name NOT LIKE 'sqlite_%' ORDER BY type, name")]
            version = con.execute("PRAGMA user_version").fetchone()[0]
            con.close()
            spec = open(os.path.join(os.path.dirname(__file__), "schema.sql"), encoding="utf-8").read()
            body = "\n".join(line for line in spec.splitlines() if not line.startswith("--"))
            norm = lambda x: re.sub(r"\s+", " ", x).strip().rstrip(";")      # noqa: E731
            self.assertEqual([norm(x) for x in have], [norm(x) for x in body.split(";\n") if x.strip()])
            self.assertEqual(version, int(re.search(r"user_version = (\d+)", spec).group(1)))
        finally:
            s.cleanup()

    def test_invalid_setting_stops_the_start(self):
        s = Server(env={"ALLOWED_HOSTS": "https://hoerbuecher.example.de/"})
        try:
            with self.assertRaises(RuntimeError):
                s.start()
            self.assertIn("ALLOWED_HOSTS", s.output())
        finally:
            s.cleanup()

    @unittest.skipUnless(os.path.exists(FIXTURE_DB), "fixture missing")
    def test_guessing_invite_links_is_braked(self):
        """Dead invite links count on their own brake (10): they stop the invite links, never the sign-in."""
        s = Server()
        try:
            s.start()
            codes = []
            for i in range(12):
                status, _, _ = s.request("GET", f"/api/invite/{'x' * 30}{i:02d}", headers=OWN)
                codes.append(status)
            self.assertEqual(codes[:10], [404] * 10)
            self.assertEqual(codes[10:], [429, 429])
            status, _, _ = s.request("POST", f"/api/invite/{'y' * 32}", {"name": "a", "password": "b"}, headers=OWN)
            self.assertEqual(status, 429)
            # the household can still sign in from the same address
            status, _, _ = s.request("POST", "/api/auth/login", ADMIN, headers=OWN)
            self.assertEqual(status, 200)
            with open(os.path.join(s.config, "logs", "auth.log"), encoding="utf-8") as fh:
                text = fh.read()
            self.assertEqual(text.count("reason=bad_invite"), 10)
            self.assertIn("event=login_blocked ip=127.0.0.1 reason=ip_blocked", text)
        finally:
            s.cleanup()

    def test_takes_over_an_existing_database(self):
        """A database written by Hörwerk 7.13 (the Python version): accounts, settings, requests and library survive."""
        s = Server(env={"AUTH_USER": "", "AUTH_PASS": ""})
        shutil.copy(FIXTURE_DB, os.path.join(s.config, "hoerwerk.db"))
        try:
            s.start()
            admin = Client(s, "Alt-Admin", "Schimmelreiter-Kaffee-713")
            self.assertEqual(admin.get("/api/settings")["audio_quality"], "original")
            users = {u["name"]: u for u in admin.get("/api/users")["users"]}
            self.assertEqual(users["Eva"]["role"], "user")
            Client(s, "Eva", "Kaffee Garten Hund Fahrrad")                # her password still works
            titles = [r["book"]["title"] for r in admin.get("/api/requests")["items"]]
            self.assertIn("Aus der alten Datenbank", titles)
            version = sqlite3.connect(os.path.join(s.config, "hoerwerk.db")).execute("PRAGMA user_version").fetchone()[0]
            self.assertGreaterEqual(version, 5)
        finally:
            s.cleanup()


class Library(unittest.TestCase):
    """An existing collection is read the same way: folder layouts, tags, CD folders, M4B, covers."""

    def test_reads_an_existing_collection(self):
        s = Server()
        lib = s.library
        tone(os.path.join(lib, "Theodor Storm", "Der Schimmelreiter", "01.mp3"),
             tags={"artist": "Gert Westphal", "album": "Der Schimmelreiter"})                   # artist = narrator
        tone(os.path.join(lib, "Anna Autorin", "Die Reihe", "03 - Dritter Band", "01.mp3"))
        tone(os.path.join(lib, "Max Muster - Hörbuch", "CD1", "01.mp3"))
        tone(os.path.join(lib, "Max Muster - Hörbuch", "CD2", "01.mp3"))
        tone(os.path.join(lib, "Erika Beispiel", "Eigenes", "Eigenes.m4b"),
             tags={"album": "Mein Titel", "album_artist": "Erika Beispiel", "artist": "Erika Beispiel"})
        tone(os.path.join(lib, ".versteckt", "x.mp3"))
        tone(os.path.join(lib, "_geparkt", "x.mp3"))
        shutil.copy(os.path.join(os.path.dirname(__file__), "golden", "cover.jpg"),
                    os.path.join(lib, "Theodor Storm", "Der Schimmelreiter", "cover.jpg"))
        try:
            s.start()
            admin = Client(s, ADMIN["name"], ADMIN["password"])
            admin.wait(lambda: admin.get("/api/library")["books"] == 4, 30, what="library read")
            keys = ("path", "title", "authors", "series", "series_position", "format", "files", "cover")
            books = [{k: b[k] for k in keys} for b in admin.get("/api/library/books")["books"]]
            self.assertEqual(books, [
                {"path": "Anna Autorin/Die Reihe/03 - Dritter Band", "title": "Dritter Band", "authors": ["Anna Autorin"],
                 "series": "Die Reihe", "series_position": "03", "format": "mp3", "files": 1, "cover": False},
                {"path": "Erika Beispiel/Eigenes", "title": "Mein Titel", "authors": ["Erika Beispiel"], "series": None,
                 "series_position": None, "format": "m4b", "files": 1, "cover": False},
                {"path": "Max Muster - Hörbuch", "title": "Hörbuch", "authors": ["Max Muster"], "series": None,
                 "series_position": None, "format": "mp3", "files": 2, "cover": False},
                {"path": "Theodor Storm/Der Schimmelreiter", "title": "Der Schimmelreiter", "authors": ["Theodor Storm"],
                 "series": None, "series_position": None, "format": "mp3", "files": 1, "cover": True},
            ])
            found = admin.get("/api/library/books?q=westphal")["books"]              # narrators are found too
            self.assertEqual([b["path"] for b in found], ["Theodor Storm/Der Schimmelreiter"])
            status, h, body = s.request("GET", "/api/library/cover?path=" + quote("Theodor Storm/Der Schimmelreiter"),
                                        cookie=admin.cookie)
            self.assertEqual((status, h["content-type"]), (200, "image/jpeg"))
            tracks = admin.get("/api/library/tracks?path=" + quote("Max Muster - Hörbuch"))
            self.assertEqual([t["file"] for t in tracks["tracks"]], ["CD1/01.mp3", "CD2/01.mp3"])
            self.assertEqual(admin.get("/api/library/unconverted")["books"][0]["path"],
                             "Anna Autorin/Die Reihe/03 - Dritter Band")
            self.assertEqual(admin.get("/api/library/books?q=westphal")["books"][0]["narrators"], ["Gert Westphal"])

            # another edition of a book you have (a new recording, other narrators) can be requested – the same
            # recording, or one whose narrators are unknown, is refused as before
            book = {"title": "Der Schimmelreiter", "authors": ["Theodor Storm"], "language": "german"}
            for extra, want in (({"narrators": ["Gert Westphal"]}, 409), ({"narrators": []}, 409),
                                ({"narrators": ["Erika Muster", "Max Muster"], "asin": "B0EDITION1"}, 200),
                                ({"series": "Novellen (Hörbücher mit voller Besetzung)", "series_position": "1",
                                  "asin": "B0EDITION2"}, 200)):
                status, data = admin.call("POST", "/api/requests", {"book": {**book, **extra}}, expect=None)
                self.assertEqual(status, want, (extra, data))
        finally:
            s.cleanup()


class FolderTidy(unittest.TestCase):
    """The "Ordner" task: folders that are wrong because of how a tool named them – seen in a preview, moved only for the
    books that are confirmed, and never over anything that is there."""

    def book(self, rel: str, album: str, artist: str) -> str:
        folder = os.path.join(self.s.library, rel)
        tone(os.path.join(folder, album + ".m4b"), tags={"album": album, "album_artist": artist, "artist": artist})
        return folder

    def setUp(self):
        self.s = Server()
        lib = self.s.library
        translated = "Benedict Jacka, Michelle Gyo - Übersetzer"
        self.book(translated + "/Alex Verus/01 - Fatum", "Fatum", translated)
        shutil.copy(os.path.join(os.path.dirname(__file__), "golden", "cover.jpg"),
                    os.path.join(lib, translated, "Alex Verus", "01 - Fatum", "cover.jpg"))
        self.book(translated + "/Alex Verus/02 - Fluch", "Fluch", translated)
        self.book("Benedict Jacka/Alex Verus/02 - Fluch", "Fluch", "Benedict Jacka")       # the target is taken
        self.book("Anna Autorin, Ute Ton - Übersetzer/Buch", "Buch", "Anna Autorin")       # two books, one target
        self.book("Anna Autorin, Kai Klang - Übersetzer/Buch", "Buch", "Anna Autorin")
        self.book("Bernd Autor, Ute Ton - Übersetzer/Gone", "Gone", "Bernd Autor")
        self.book("Karl - Heinz Ott/Ein Buch", "Ein Buch", "Karl - Heinz Ott")             # nothing to do
        os.makedirs(os.path.join(lib, "Carla Autor"))
        with open(os.path.join(lib, "Carla Autor", "Datei"), "w") as fh:                   # a file where a folder goes
            fh.write("x")
        self.book("Carla Autor, Ute Ton - Übersetzer/Datei", "Datei", "Carla Autor")
        self.s.start()
        self.admin = Client(self.s, **ADMIN)
        self.admin.wait(lambda: self.admin.get("/api/library")["books"] == 8, 30, what="library read")

    def tearDown(self):
        self.s.cleanup()

    def plan(self):
        return {i["path"]: i for i in self.admin.get("/api/library/folders")["items"]}

    def tile(self) -> int:
        """How many books the tile "Ordner" counts."""
        return next(t["count"] for t in self.admin.get("/api/library/check")["tiles"] if t["key"] == "folders")

    def move(self, *items):
        return self.admin.call("POST", "/api/library/folders", {"moves": [{"path": i["path"], "target": i["target"]} for i in items]})

    def test_preview_then_move_only_what_was_confirmed(self):
        lib = self.s.library
        translated = "Benedict Jacka, Michelle Gyo - Übersetzer"
        authors = {b["path"]: b["authors"] for b in self.admin.get("/api/library/books")["books"]}
        self.assertEqual(authors[translated + "/Alex Verus/01 - Fatum"], ["Benedict Jacka"])
        self.assertEqual(authors["Karl - Heinz Ott/Ein Buch"], ["Karl - Heinz Ott"])
        plan = self.plan()
        first = plan[translated + "/Alex Verus/01 - Fatum"]
        self.assertEqual((first["target"], first["conflict"], first["reasons"]),
                         ("Benedict Jacka/Alex Verus/01 - Fatum", None, ["translator"]))
        self.assertEqual(plan[translated + "/Alex Verus/02 - Fluch"]["conflict"]["code"], "exists")
        self.assertEqual({plan["Anna Autorin, Ute Ton - Übersetzer/Buch"]["conflict"]["code"],
                          plan["Anna Autorin, Kai Klang - Übersetzer/Buch"]["conflict"]["code"]}, {"same"})
        self.assertEqual(plan["Carla Autor, Ute Ton - Übersetzer/Datei"]["conflict"]["code"], "exists")
        self.assertNotIn("Karl - Heinz Ott/Ein Buch", plan)
        self.assertEqual(self.tile(), len(plan))
        listed = self.admin.get("/api/library/books?issue=folders")["books"]
        self.assertEqual({b["path"] for b in listed}, set(plan))
        self.assertTrue(listed[0]["findings"])
        # nothing has moved yet
        self.assertTrue(os.path.isdir(os.path.join(lib, translated, "Alex Verus", "01 - Fatum")))

        # one book gone from the disk since the preview, one conflict asked for anyway
        gone = plan["Bernd Autor, Ute Ton - Übersetzer/Gone"]
        shutil.rmtree(os.path.join(lib, os.path.dirname(gone["path"])))
        self.admin.call("POST", "/api/library/settle", {"paths": [first["path"]], "task": "details"})
        taken = plan[translated + "/Alex Verus/02 - Fluch"]
        twin = plan["Anna Autorin, Ute Ton - Übersetzer/Buch"]
        res = self.move(first, gone, taken, twin)
        self.assertEqual([m["path"] for m in res["moved"]], [first["path"]])
        self.assertEqual(sorted(f["path"] for f in res["failed"]), sorted([gone["path"], taken["path"], twin["path"]]))
        target = os.path.join(lib, "Benedict Jacka", "Alex Verus", "01 - Fatum")
        self.assertEqual(sorted(os.listdir(target)), ["Fatum.m4b", "cover.jpg"])
        self.assertFalse(os.path.exists(os.path.join(lib, translated, "Alex Verus", "01 - Fatum")))
        self.assertTrue(os.path.exists(os.path.join(lib, translated, "Alex Verus", "02 - Fluch", "Fluch.m4b")))
        self.assertTrue(os.path.exists(os.path.join(lib, "Benedict Jacka", "Alex Verus", "02 - Fluch", "Fluch.m4b")))
        # the index and what was decided about the book followed it
        books = {b["path"]: b for b in self.admin.get("/api/library/books")["books"]}
        self.assertNotIn(first["path"], books)
        self.assertTrue(books["Benedict Jacka/Alex Verus/01 - Fatum"]["settled"])
        self.assertTrue(books["Benedict Jacka/Alex Verus/01 - Fatum"]["cover"])

        # the same click again: nothing is moved twice, nothing breaks
        again = self.move(first)
        self.assertEqual((again["moved"], len(again["failed"])), ([], 1))
        self.assertEqual(sorted(os.listdir(target)), ["Fatum.m4b", "cover.jpg"])
        # a target that is no longer what was shown is refused
        other = plan["Carla Autor, Ute Ton - Übersetzer/Datei"]
        res = self.move({**other, "target": "../weg"})
        self.assertEqual(res["moved"], [])

        # the file that was in the way is removed: the rest moves, and a second run finds nothing left
        os.remove(os.path.join(lib, "Carla Autor", "Datei"))
        shutil.rmtree(os.path.join(lib, "Benedict Jacka", "Alex Verus", "02 - Fluch"))
        shutil.rmtree(os.path.join(lib, "Anna Autorin, Kai Klang - Übersetzer"))
        self.admin.call("POST", "/api/library/scan", {})
        self.admin.wait(lambda: not any(i["conflict"] for i in self.plan().values()), 30, what="rescan")
        res = self.move(*self.plan().values())
        self.assertEqual(res["failed"], [])
        self.assertEqual(self.plan(), {})
        self.assertEqual(self.tile(), 0)
        self.assertEqual(sorted(os.listdir(lib)),
                         ["Anna Autorin", "Benedict Jacka", "Carla Autor", "Karl - Heinz Ott"])     # emptied folders are gone

    def test_a_folder_called_fine_is_not_offered_again(self):
        """Also said of the folder only: nothing else about the book is settled with it."""
        plan = self.plan()
        path = "Bernd Autor, Ute Ton - Übersetzer/Gone"
        self.assertEqual(self.tile(), len(plan))
        self.assertEqual(self.admin.call("POST", "/api/library/settle", {"paths": [path], "task": "folders"})["changed"], 1)
        self.assertEqual(set(self.plan()), set(plan) - {path})
        self.assertEqual(self.tile(), len(plan) - 1)
        self.assertEqual({b["path"] for b in self.admin.get("/api/library/books?issue=folders")["books"]}, set(plan) - {path})
        self.assertEqual(self.move(plan[path])["moved"], [])
        book = {b["path"]: b for b in self.admin.get("/api/library/books")["books"]}[path]
        self.assertEqual(book["settled"], "folders")
        self.s.stop()                                                                       # it lasts
        self.s.start()
        self.assertEqual(set(self.plan()), set(plan) - {path})
        self.admin.call("POST", "/api/library/settle", {"paths": [path], "undo": True})
        self.assertEqual(set(self.plan()), set(plan))

    def test_family_accounts_cannot_use_it(self):
        self.admin.call("POST", "/api/users", {**FAMILY, "role": "user"})
        family = Client(self.s, **FAMILY)
        self.assertEqual(family.call("GET", "/api/library/folders", expect=None)[0], 403)
        self.assertEqual(family.call("POST", "/api/library/folders", {"moves": []}, expect=None)[0], 403)


class OddFolders(unittest.TestCase):
    """Library entries another tool left odd: a Windows short name, a backslash from an unresolved tag separator, a heap
    folder, author and title in one folder, "(Ungekürzt)" in a title, two titles under one ASIN."""

    def book(self, rel: str, album: str, artist: str, file: str = "audio.m4b", **tags) -> None:
        tone(os.path.join(self.s.library, rel, file), tags={"album": album, "album_artist": artist, **tags})

    def setUp(self):
        self.s = Server()
        self.book("Benjamin von Stuckrad-Barre/NEBOA1~T", "Noch wach? (Ungekürzt)", "Benjamin von Stuckrad-Barre")
        self.book("Camilla Läckberg\\/Die Eishexe", "Die Eishexe", "Camilla Läckberg\\")
        self.book("Div/Irgendwas", "Der Titel (Teil eins)", "Anna Autorin")
        self.book("Andreas Gruber - Rachefrühling", "Rachefrühling", "Andreas Gruber")
        self.s.start()
        self.admin = Client(self.s, **ADMIN)
        self.admin.wait(lambda: self.admin.get("/api/library")["books"] == 4, 30, what="library read")

    def tearDown(self):
        self.s.cleanup()

    def books(self, query=""):
        return {b["path"]: b for b in self.admin.get("/api/library/books" + query)["books"]}

    def test_odd_entries_are_shown_cleanly_and_moved_after_a_preview(self):
        books = self.books()
        short = books["Benjamin von Stuckrad-Barre/NEBOA1~T"]
        self.assertEqual((short["title"], short["unabridged"]), ("Noch wach?", True))
        self.assertEqual(books["Div/Irgendwas"]["title"], "Der Titel (Teil eins)")
        self.assertEqual(books["Camilla Läckberg\\/Die Eishexe"]["authors"], ["Camilla Läckberg"])
        plan = self.admin.get("/api/library/folders")["items"]
        self.assertEqual(
            {i["path"]: (i["target"], i["reasons"], i["conflict"]) for i in plan},
            {"Benjamin von Stuckrad-Barre/NEBOA1~T": ("Benjamin von Stuckrad-Barre/Noch wach", ["shortname"], None),
             "Camilla Läckberg\\/Die Eishexe": ("Camilla Läckberg/Die Eishexe", ["separator"], None),
             "Div/Irgendwas": ("Anna Autorin/Der Titel (Teil eins)", ["catchall"], None),
             "Andreas Gruber - Rachefrühling": ("Andreas Gruber/Rachefrühling", ["flat"], None)})
        res = self.admin.call("POST", "/api/library/folders",
                              {"moves": [{"path": i["path"], "target": i["target"]} for i in plan]})
        self.assertEqual(res["failed"], [])
        self.assertEqual(self.admin.get("/api/library/folders")["items"], [])
        self.assertEqual(sorted(os.listdir(self.s.library)),
                         ["Andreas Gruber", "Anna Autorin", "Benjamin von Stuckrad-Barre", "Camilla Läckberg"])

    def test_one_asin_on_two_titles_is_reported_until_called_fine(self):
        for n in ("", " 2"):
            self.book("Tom Autor/True Crime" + n, "True Crime" + n, "Tom Autor", file="audio.mp3",
                      asin="B0DBMGW97D")
        self.admin.call("POST", "/api/library/scan", {})
        both = {"Tom Autor/True Crime", "Tom Autor/True Crime 2"}
        self.admin.wait(lambda: both <= set(self.books()), 30, what="rescan")

        def shared():
            return {p for p, b in self.books("?issue=match").items() if "asin_shared" in b["findings"]}

        def reported():
            self.admin.call("POST", "/api/library/check", {"on": True})     # looks at what is not looked at yet
            return shared() == both
        self.admin.wait(reported, 60, what="both reported")
        self.admin.call("POST", "/api/library/settle", {"paths": sorted(both), "task": "match"})
        self.assertEqual(shared(), set())


def bare_mp3(seconds: float = 1.5) -> bytes:
    """MPEG audio without any tag, to put hand-made tags around it."""
    return subprocess.run(["ffmpeg", "-nostdin", "-v", "error", "-f", "lavfi", "-i", f"sine=f=440:d={seconds}", "-ar", "22050",
                           "-ac", "1", "-c:a", "libmp3lame", "-b:a", "32k", "-map_metadata", "-1", "-id3v2_version", "0",
                           "-f", "mp3", "-"], check=True, capture_output=True).stdout


def id3v2(frames: list, version: int = 4) -> bytes:
    """An ID3v2 tag from (frame id, text encoding byte, raw text) – the bytes exactly as given, right or wrong."""
    def syncsafe(n: int) -> bytes:
        return bytes([(n >> 21) & 127, (n >> 14) & 127, (n >> 7) & 127, n & 127])
    body = b""
    for fid, encoding, text in frames:
        data = bytes([encoding]) + text
        body += fid.encode() + (syncsafe(len(data)) if version == 4 else len(data).to_bytes(4, "big")) + b"\0\0" + data
    return b"ID3" + bytes([version, 0, 0]) + syncsafe(len(body)) + body


def id3v1(artist: bytes, album: bytes) -> bytes:
    def pad(b: bytes, n: int) -> bytes:
        return b[:n].ljust(n, b"\0")
    return b"TAG" + pad(b"Kapitel 1", 30) + pad(artist, 30) + pad(album, 30) + b"2009" + pad(b"", 30) + bytes([255])


class Encodings(unittest.TestCase):
    """Umlauts as old collections store them: names and tags in Windows-1252 or DOS code page 850 instead of UTF-8,
    and macOS's decomposed letters ("a" + combining diaeresis). Every book is found, and its search term carries the
    umlaut itself – not "�", which no shop finds."""

    def test_umlauts_in_old_encodings_reach_the_search(self):
        s = Server()
        inbox, library = os.fsencode(s.inbox), os.fsencode(s.library)
        audio = bare_mp3()

        def put(path: bytes, data: bytes) -> None:
            os.makedirs(os.path.dirname(path), exist_ok=True)
            with open(path, "wb") as fh:
                fh.write(data)
        # a folder copied from an old share or unpacked from a Windows ZIP: name and files in Windows-1252
        put(library + b"/Patrick S\xfcskind/Das Parf\xfcm/01 - Gr\xfc\xdfe.mp3", audio)
        try:
            s.start()
            admin = Client(s, ADMIN["name"], ADMIN["password"])
            admin.wait(lambda: admin.get("/api/library")["books"] == 1, 30, what="the Windows-1252 folder is read")
            self.assertEqual([b["path"] for b in admin.get("/api/library/books")["books"]], ["Patrick Süskind/Das Parfüm"])
            self.assertEqual(sorted(os.listdir(os.path.join(s.library, "Patrick Süskind", "Das Parfüm"))), ["01 - Grüße.mp3"])

            incoming = os.path.join(os.fsencode(s.dir), b".incoming")
            # copied from a Mac: "a" + combining diaeresis; the job keeps the name the folder has on disk
            mac = unicodedata.normalize("NFD", "Marc-Uwe Kling - Die Känguru-Offenbarung")
            books = {
                b"Marc-Uwe Kling - Die K\xe4nguru-Chroniken": (b"01 - Gr\xfc\xdfe.mp3", audio),
                b"tagged-utf8-but-latin1": (b"01.mp3", id3v2([("TALB", 3, "Das Känguru-Manifest".encode("cp1252")),
                                                              ("TPE1", 3, b"Marc-Uwe Kling")]) + audio),
                b"id3v1-windows": (b"01.mp3", audio + id3v1(b"Marc-Uwe Kling", "Die Känguru-Apokryphen".encode("cp1252"))),
                b"id3v1-dos": (b"01.mp3", audio + id3v1(b"Marc-Uwe Kling", "Die Känguru-Rebellion".encode("cp850"))),
                mac.encode(): (b"01.mp3", audio),
            }
            for folder, (file, data) in books.items():
                put(incoming + b"/" + folder + b"/" + file, data)
                os.rename(incoming + b"/" + folder, inbox + b"/" + folder)
            s.scan_now()
            want = {"Marc-Uwe Kling - Die Känguru-Chroniken": "Marc Uwe Kling Die Känguru Chroniken",
                    "tagged-utf8-but-latin1": "Das Känguru Manifest Marc Uwe Kling",
                    "id3v1-windows": "Die Känguru Apokryphen Marc Uwe Kling",
                    "id3v1-dos": "Die Känguru Rebellion Marc Uwe Kling",
                    mac: "Marc Uwe Kling Die Känguru Offenbarung"}

            def settled():
                jobs = {j["name"]: j for j in admin.get("/api/audiobooks")["jobs"]}
                if all(jobs.get(n, {}).get("status") in ("done", "failed", "review") for n in want):
                    return jobs
                return None
            jobs = admin.wait(settled, 90, what="all five books read")
            self.assertEqual({n: jobs[n]["hints"]["query"] for n in want}, want)
            for name in want:
                self.assertEqual(jobs[name]["status"], "done", jobs[name])
            filed = sorted(b["path"] for b in admin.get("/api/library/books")["books"])
            # no tags and no lookup (matching is off here): filed under the folder's name – with its umlaut
            self.assertIn("Unbekannt/Marc-Uwe Kling - Die Känguru-Chroniken", filed)
            self.assertIn("Unbekannt/Marc-Uwe Kling - Die Känguru-Offenbarung", filed)
            self.assertFalse(any("�" in p or "̈" in p for p in filed), filed)
            logs = " ".join(e["text"] for e in admin.get("/api/logs?after=0&level=info")["entries"])
            self.assertIn("3 Namen in UTF-8 umgeschrieben", logs, "the renames are noted in the log")
        finally:
            s.cleanup()


@unittest.skipUnless(os.environ.get("HW_LIVE") == "1", "asks the real shops – HW_LIVE=1 (weekly in CI, and by hand)")
class Internet(unittest.TestCase):
    """With the internet, as at home: what no stand-in can show – the shops' real answers to the texts of real files.
    Every other test runs offline on purpose (the same result on every run, no load on the shops)."""

    def test_old_tags_find_the_book_at_audible(self):
        s = Server({"MATCH_MODE": "auto", "METADATA_FALLBACK": "true", "AUDIBLE_REGION": "de"})
        try:
            s.start()
            admin = Client(s, ADMIN["name"], ADMIN["password"])
            found = admin.call("POST", "/api/search/books", {"query": "Die Känguru-Chroniken", "language": "de"})["books"]
            self.assertEqual((found[0]["title"], found[0]["authors"]), ("Die Känguru-Chroniken", ["Marc-Uwe Kling"]))
            # an MP3 whose only tag is ID3v1 (Latin-1 by definition): the umlaut has to reach the shop
            folder = os.path.join(s.dir, ".incoming", "alt")
            os.makedirs(folder)
            with open(os.path.join(folder, "01.mp3"), "wb") as fh:
                fh.write(bare_mp3() + id3v1(b"Marc-Uwe Kling", "Die Känguru-Chroniken".encode("cp1252")))
            os.rename(folder, os.path.join(s.inbox, "alt"))
            s.scan_now()

            def looked_up():
                job = next((j for j in admin.get("/api/audiobooks")["jobs"] if j["name"] == "alt"), None)
                return job if job and job["status"] in ("done", "review", "failed") else None
            job = admin.wait(looked_up, 180, what="the shops answered: " + s.output()[-600:])
            self.assertEqual(job["hints"]["query"], "Die Känguru Chroniken Marc Uwe Kling")
            # Audible found the book (for "K\ufffdnguru" it finds nothing); which candidate comes first is up to the
            # runtime, and this file lasts a second and a half
            audible = [c for c in job["candidates"] if c["source"] == "audible"]
            self.assertTrue(audible, job["candidates"][:3])
            self.assertEqual((audible[0]["title"], audible[0]["authors"]), ("Die Känguru-Chroniken", ["Marc-Uwe Kling"]))
        finally:
            s.cleanup()


class Robustness(unittest.TestCase):
    """Every route, fed what a broken client, an old page or a curious person might send: never an internal error,
    every refusal a JSON message in words, and the server stays up and keeps its admin."""

    # names that forms and pages send – each one gets values of the wrong kind
    FIELDS = ("name", "password", "current", "query", "url", "apikey", "id", "ids", "path", "paths", "role", "enabled",
              "title", "author", "authors", "asin", "isbn", "region", "language", "note", "uses", "quota", "perms",
              "kind", "target_id", "user_id", "token", "code", "issuer", "client_id", "client_secret", "indexers", "sab",
              "action", "choice", "release", "guid", "series", "book", "books", "works", "auto", "reason", "text",
              "address", "category", "nzb", "files", "size", "offset", "limit", "keys", "settings", "sources", "theme", "paper",
              "moves", "target", "telegram_token", "telegram_chat", "channel")
    WRONG = ([], {}, 12345678901234567890, -1, True, None, 1.5, "x")
    ODD = ("", "\u0000", "../../../etc/passwd", "<script>alert(1)</script>", "ä😀\u202e", " " * 50, "%00", "-1", "1e309")
    IDS = ("0", "-1", "99999999999999999999", "abc", "%2e%2e", "%00", "%C3%A4", "x" * 300)
    QUERY = ("?path=..%2F..%2Fconfig&id=abc&limit=-5&offset=1e99&q=%00&query=" + "a" * 3000
             + "&asin=%3Cx%3E&region=zz&kind=nope&uid=-1&keys=ja&page=-1&year=x&length=x")
    SKIP = {("GET", "/api/events")}          # the live connection stays open on purpose

    @classmethod
    def setUpClass(cls):
        # no way out to the internet: whatever a route asks outside fails at once, as on a server without one
        dead = "http://127.0.0.1:9"
        cls.server = Server(env={"HTTPS_PROXY": dead, "HTTP_PROXY": dead, "https_proxy": dead, "http_proxy": dead,
                                 "NO_PROXY": "127.0.0.1,localhost", "no_proxy": "127.0.0.1,localhost"}).start()
        cls.admin = Client(cls.server, **ADMIN)
        # something behind the ids (all number 1, the family account 2), so odd input reaches the real work
        cls.admin.call("POST", "/api/users", {**FAMILY, "role": "user"})
        cls.admin.call("PUT", "/api/settings", {"public_url": "https://hoerwerk.example.de"})
        cls.admin.call("POST", "/api/invites", {"note": "Mama", "days": 7, "uses": 1})
        cls.admin.call("POST", "/api/requests", {"book": {"title": "Der Schimmelreiter", "authors": ["Theodor Storm"],
                                                          "language": "german"}})
        tone(os.path.join(cls.server.library, "Anna Autorin", "Ein Buch", "01.mp3"),
             tags={"album": "Ein Buch", "artist": "Anna Autorin"})
        deliver(cls.server.inbox, "Max Muster - Hörbuch", {"01.mp3": {"album": "Hörbuch", "artist": "Max Muster"}})
        cls.admin.call("POST", "/api/library/scan", {})
        cls.admin.wait(lambda: cls.admin.get("/api/audiobooks")["jobs"], what="the delivered book as job 1")

    @classmethod
    def tearDownClass(cls):
        cls.server.cleanup()

    def bodies(self, route: dict):
        if route["method"] == "GET":
            return [("query", None, None)]
        if route["raw_body"]:
            return [("empty", None, b""), ("bytes", None, bytes(range(256)) * 8)]
        wrong = {f: self.WRONG[i % len(self.WRONG)] for i, f in enumerate(self.FIELDS)}
        odd = {f: self.ODD[i % len(self.ODD)] for i, f in enumerate(self.FIELDS)}
        return [("no body", None, None), ("not JSON", None, b"{nicht json"), ("array", None, b"[1,2]"),
                ("null", None, b"null"), ("string", None, b'"x"'), ("empty object", {}, None),
                ("wrong types", wrong, None), ("odd values", odd, None),
                ("huge values", {f: "x" * 20000 for f in self.FIELDS[:20]}, None),
                ("deep", {"book": json.loads("[" * 200 + "]" * 200)}, None)]

    def paths(self, route: dict):
        if "{" not in route["path"]:
            return [route["path"]]
        return [concrete(route["path"])] + [re.sub(r"\{\w+\}", i, route["path"]) for i in self.IDS]

    def send(self, who: Client, account: dict, route: dict, path: str, body, raw):
        if route["method"] == "GET":
            path += self.QUERY
        headers = {**OWN, "Content-Type": "application/octet-stream"} if route["raw_body"] else OWN
        status, h, data = self.server.request(route["method"], path, body, headers=headers, cookie=who.cookie, raw=raw)
        if status == 401 and route["access"] != "public":
            who.login(**account)            # a route that signs out (on purpose): sign in again and send it once more
            status, h, data = self.server.request(route["method"], path, body, headers=headers, cookie=who.cookie,
                                                  raw=raw)
        return status, h, data

    def test_odd_input_never_breaks_a_route(self):
        self.sweep(self.admin, ADMIN, ROUTES)

    def test_odd_input_from_a_family_account(self):
        self.admin.call("POST", "/api/users", {**FAMILY, "role": "user"}, expect=None)    # again, if a sweep removed it
        self.sweep(Client(self.server, **FAMILY), FAMILY, [r for r in ROUTES if r["access"] in ("user", "public")])

    def sweep(self, who: Client, account: dict, routes: list):
        found = []
        for route in routes:
            if (route["method"], route["path"]) in self.SKIP:
                continue
            for path in self.paths(route):
                for what, body, raw in self.bodies(route):
                    where = f'{route["method"]} {path[:70]} ({what})'
                    try:
                        status, h, data = self.send(who, account, route, path, body, raw)
                    except OSError as e:
                        found.append(f"{where}: no answer ({e})")
                        if self.server.proc.poll() is not None:
                            self.fail(f"{where}: the server ended\n{self.server.output()}")
                        continue
                    # 502/503/504: an outside service that cannot be reached – fine, when it is said in words
                    if status >= 500 and status not in (502, 503, 504):
                        found.append(f"{where}: {status} {data[:160]!r}")
                    if status >= 400 and route["path"] not in ("/api/metrics",):
                        error = json.loads(data).get("error") if h.get("content-type", "").startswith("application/json") else None
                        if not (isinstance(error, str) and error.strip()):
                            found.append(f"{where}: {status} without a message in words: {data[:120]!r}")
            # after each route: still up, and the admin still in (the failed sign-ins it caused are forgiven)
            after = f'after {route["method"]} {route["path"]}'
            self.assertEqual(self.server.request("GET", "/api/health")[0], 200, after)
            for client, creds in ((self.admin, ADMIN), (who, account)):
                if client.call("GET", "/api/auth/me", expect=None)[0] == 401:
                    client.login(**creds)
            self.admin.call("DELETE", "/api/security/blocked", {"address": "127.0.0.1"}, expect=None)
            self.assertEqual(self.admin.get("/api/auth/me")["role"], "admin", after)
        with open(self.server.log, encoding="utf-8", errors="replace") as fh:
            panics = [ln for ln in fh if "panicked" in ln or "Interner Fehler" in ln]
        self.assertEqual(found, [])
        self.assertEqual(panics, [])


if __name__ == "__main__":
    unittest.main()

_ = ROOT
