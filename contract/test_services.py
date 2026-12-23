"""Addresses of the connected services and the keys stored with them. A password manager put the login name into the
address of Audiobookshelf: saved, the token was gone – even after the right address was typed again. So what is no
address is refused before anything is written, and the page can ask (``preview``) before a changed address takes a key
along. Black-box like test_contract.py."""
from __future__ import annotations

import unittest

from harness import ADMIN, Client, Server

BARE = "Anmeldename"                     # no scheme, no dot, no port: a name, not an address


def sources(**over) -> dict:
    """The whole sources form as the page sends it; services not given are empty."""
    return {"on": False, "indexers": [], "sab": {"url": "", "apikey": "", "category": ""},
            "abs": {"url": "", "token": "", "library": ""},
            "plex": {"url": "", "token": "", "section": "", "empty_trash": False}, **over}


def stored() -> dict:
    """Every service set up with a key."""
    return sources(
        indexers=[{"id": "idx1", "name": "Erfunden", "url": "https://indexer.example/api", "apikey": "key-idx"}],
        sab={"url": "http://sab.example:8080", "apikey": "key-sab", "category": "audiobooks"},
        abs={"url": "http://abs.example:13378", "token": "key-abs", "library": "lib1"},
        plex={"url": "http://plex.example:32400", "token": "key-plex", "section": "1", "empty_trash": False})


def typed_again(url_of) -> dict:
    """The stored form once more, keys left empty, every address rewritten by ``url_of(service, address)``."""
    body = stored()
    for name in ("sab", "abs", "plex"):
        body[name]["url"] = url_of(name, body[name]["url"])
    body["sab"]["apikey"] = body["abs"]["token"] = body["plex"]["token"] = ""
    body["indexers"][0]["url"] = url_of("indexers", body["indexers"][0]["url"])
    body["indexers"][0]["apikey"] = ""
    return body


class Services(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.server = Server().start()
        cls.admin = Client(cls.server, **ADMIN)

    @classmethod
    def tearDownClass(cls):
        cls.server.cleanup()

    def setUp(self):
        self.admin.call("PUT", "/api/sources", sources())
        self.admin.call("PUT", "/api/sources", stored())
        self.admin.call("PUT", "/api/notify", {"url": "", "topic": "", "token": "", "password": "", "user": ""})
        self.admin.call("PUT", "/api/notify", {"url": "https://ntfy.example:8443", "topic": "familie", "token": "key-ntfy"})

    def keys(self) -> dict:
        s, n = self.admin.get("/api/sources"), self.admin.get("/api/notify")
        return {"Audiobookshelf": s["abs"]["token_set"], "Plex": s["plex"]["token_set"], "SABnzbd": s["sab"]["apikey_set"],
                "Erfunden": s["indexers"][0]["apikey_set"], "ntfy": n["token_set"]}

    def state(self):
        s = self.admin.get("/api/sources")
        for server in ("abs", "plex"):
            s[server].pop("last", None)
        return s, self.admin.get("/api/notify")

    def refused(self, method: str, path: str, body: dict, field: str, example: str):
        before = self.state()
        status, answer = self.admin.call(method, path, body, expect=None)
        self.assertEqual((status, answer.get("field")), (400, field), answer)
        self.assertEqual(answer["error"], f"Bitte die ganze Adresse angeben, zum Beispiel {example}")
        self.assertEqual(self.state(), before, "a refused save changes nothing")

    def test_what_is_no_address_is_refused_and_nothing_is_stored(self):
        for bad in (BARE, "tower", "http://", "two words.example", "ftp://tower.example", "name@tower.example"):
            for name, field, example in (("abs", "abs_url", "http://tower:13378"), ("plex", "plex_url", "http://tower:32400"),
                                         ("sab", "sab_url", "http://tower:8080")):
                with self.subTest(service=name, address=bad):
                    body = stored()
                    body[name]["url"] = bad
                    body["sab"]["category"] = "other"          # would be stored if the save were not refused as a whole
                    body["abs"]["library"] = "lib2"
                    self.refused("PUT", "/api/sources", body, field, example)
            with self.subTest(service="indexer", address=bad):
                body = stored()
                body["indexers"].append({"name": "Zweiter", "url": bad, "apikey": "x"})
                self.refused("PUT", "/api/sources", body, "indexers.1.url", "https://indexer.example/api")
            with self.subTest(service="ntfy", address=bad):
                self.refused("PUT", "/api/notify", {"url": bad, "topic": "andere"}, "ntfy_url", "https://ntfy.sh")
                self.refused("PUT", "/api/settings", {"ab_settle": 77, "ntfy": {"url": bad}}, "ntfy_url", "https://ntfy.sh")
            with self.subTest(service="prowlarr", address=bad):
                self.refused("POST", "/api/sources/prowlarr", {"url": bad, "apikey": "x"}, "prowlarr_url", "http://tower:9696")

    def test_a_name_with_a_scheme_a_dot_or_a_port_is_an_address(self):
        for address in ("http://tower", "tower:13378", "tower.lan", "192.168.1.10", "[::1]:80", "Http://Tower.Example/path/"):
            with self.subTest(address):
                body = stored()
                for name in ("sab", "abs", "plex"):
                    body[name]["url"] = address
                self.admin.call("PUT", "/api/sources", body)
                self.admin.call("PUT", "/api/notify", {"url": address, "topic": "familie"})

    def test_another_way_to_write_the_same_server_keeps_the_keys(self):
        everything = dict.fromkeys(self.keys(), True)
        for label, rewrite in (
                ("slash", lambda n, u: u + "/"),
                ("capitals", lambda n, u: u.replace(".example", ".EXAMPLE").replace("http", "Http")),
                ("path", lambda n, u: u + "/web/index.html"),
                ("no scheme", lambda n, u: u.removeprefix("http://"))):
            with self.subTest(label):
                body = typed_again(rewrite)
                self.assertEqual(self.admin.call("PUT", "/api/sources", {**body, "preview": True}), {"dropped": []})
                self.admin.call("PUT", "/api/sources", body)
                self.assertEqual(self.keys(), everything)
        # the scheme added where it was left out before, and a default port spelled out
        self.admin.call("PUT", "/api/sources", {**stored(), "abs": {"url": "abs.example:13378", "token": "key-abs"}})
        self.admin.call("PUT", "/api/sources", typed_again(lambda n, u: u.replace("indexer.example", "indexer.example:443")))
        self.assertEqual(self.keys(), everything)
        for url in ("https://NTFY.example:8443/", "ntfy.example:8443", "https://ntfy.example:8443/familie"):
            with self.subTest(ntfy=url):
                self.assertEqual(self.admin.call("PUT", "/api/notify", {"url": url, "preview": True}), {"dropped": []})
                self.admin.call("PUT", "/api/notify", {"url": url})
                self.assertEqual(self.keys(), everything)

    def test_a_preview_names_the_keys_a_changed_address_takes_along_and_stores_nothing(self):
        before = self.state()
        moved = typed_again(lambda n, u: u.replace("example", "invalid"))
        self.assertEqual(self.admin.call("PUT", "/api/sources", {**moved, "preview": True}),
                         {"dropped": ["Audiobookshelf", "Plex", "Erfunden", "SABnzbd"]})
        self.assertEqual(self.admin.call("PUT", "/api/notify", {"url": "https://ntfy.invalid", "preview": True}),
                         {"dropped": ["ntfy"]})
        self.assertEqual(self.state(), before)
        # a new key typed in along with the address: nothing to ask about
        moved["abs"]["token"] = moved["plex"]["token"] = moved["sab"]["apikey"] = moved["indexers"][0]["apikey"] = "new"
        self.assertEqual(self.admin.call("PUT", "/api/sources", {**moved, "preview": True}), {"dropped": []})
        self.assertEqual(self.admin.call("PUT", "/api/notify", {"url": "https://ntfy.invalid", "token": "new", "preview": True}),
                         {"dropped": []})
        # an address taken away takes its key, too
        gone = typed_again(lambda n, u: u if n == "indexers" else "")
        self.assertEqual(self.admin.call("PUT", "/api/sources", {**gone, "preview": True}),
                         {"dropped": ["Audiobookshelf", "Plex", "SABnzbd"]})
        # a preview refuses what a save would refuse
        self.refused("PUT", "/api/sources", {**typed_again(lambda n, u: BARE), "preview": True}, "abs_url", "http://tower:13378")
        # and saving does what the preview said
        self.admin.call("PUT", "/api/sources", typed_again(lambda n, u: u.replace("example", "invalid")))
        self.admin.call("PUT", "/api/notify", {"url": "https://ntfy.invalid"})
        self.assertEqual(self.keys(), dict.fromkeys(self.keys(), False))

    def test_the_client_secret_of_the_sign_in_provider(self):
        # nothing stored: nothing to lose (no provider is asked for a preview)
        self.assertEqual(self.admin.call("PUT", "/api/sso", {"issuer": "https://auth.invalid", "client_id": "a", "preview": True}),
                         {"dropped": []})


if __name__ == "__main__":
    unittest.main()
