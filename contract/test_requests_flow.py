"""Book requests and downloads over HTTP: what a family account may do and sees, and what a delete leaves behind."""
from __future__ import annotations

import unittest

import test_contract as tc
from harness import Client, FakeUsenet, deliver

SIZE = 300 * 60 * 128000 // 8
NZB = ('<?xml version="1.0"?><nzb><file subject="x"><segments><segment bytes="1" number="1">a@b</segment>'
       '</segments></file></nzb>')


class RequestsFlow(tc.ContractTest):
    def sources(self, sab_url: str, index_url: str = "") -> None:
        self.addCleanup(self.admin.call, "PUT", "/api/sources", {"indexers": [], "sab": {}})
        self.admin.call("PUT", "/api/sources", {
            "indexers": [{"name": "Fake", "url": index_url, "apikey": "indexerkey123"}] if index_url else [],
            "sab": {"url": sab_url, "apikey": "sabkey123456", "category": "hoerbuecher"}})

    def person(self, name: str, perms: dict) -> Client:
        pw = "Kaffee Garten Hund Fahrrad"
        self.admin.call("POST", "/api/users", {"name": name, "password": pw, "role": "user", "perms": perms})
        return Client(self.server, name, pw)

    def test_a_family_account_loads_nothing_for_a_waiting_request(self):
        fake = FakeUsenet([])
        self.addCleanup(fake.close)
        self.sources(fake.url)
        ida = self.person("Ida", {"interactive_search": True})
        item = ida.call("POST", "/api/requests", {"book": {"asin": "B0FLOW0001", "title": "Wartend", "authors": ["Wanda Warte"]}})
        self.assertEqual(item["status"], "pending")
        for path, body in (("nzb", {"name": "x.nzb", "nzb": NZB}), ("grab", {"release_id": "abc", "title": "x"})):
            status, answer = ida.call("POST", f'/api/requests/{item["id"]}/{path}', body, expect=None)
            self.assertEqual(status, 403, answer)
            self.assertIn("Freigabe", answer["error"])
        self.assertEqual(fake.added, [])

    def test_a_download_sabnzbd_cannot_be_told_to_stop_is_said(self):
        fake = FakeUsenet([])
        self.sources(fake.url)
        item = self.admin.call("POST", "/api/requests", {"book": {"asin": "B0FLOW0002", "title": "Abbruch", "authors": ["Wanda Warte"]}})
        got = self.admin.call("POST", f'/api/requests/{item["id"]}/nzb', {"name": "Abbruch.nzb", "nzb": NZB})
        self.assertEqual(got["status"], "downloading")
        fake.close()
        fake.server.server_close()                                              # nobody answers at that address now
        out = self.admin.call("DELETE", f'/api/requests/{item["id"]}')
        self.assertEqual(out["deleted"], 1)
        self.assertIn("wird abgebrochen, sobald", out["warning"] or "")

    def test_family_accounts_get_no_paths_and_no_quota_back(self):
        tags = {"artist": "Paula Pfad", "album_artist": "Paula Pfad", "album": "Der Pfad", "title": "Teil 1"}
        lea = self.person("Lea", {"auto_approve": True, "see_all_requests": True})
        item = lea.call("POST", "/api/requests", {"book": {"asin": "B0FLOW0003", "title": "Der Pfad", "authors": ["Paula Pfad"]}})
        self.assertEqual(lea.get("/api/requests")["quota"]["used"], 1)
        # downloaded for this request, so the import tells it where the book went
        fake = FakeUsenet([])
        self.addCleanup(fake.close)
        self.sources(fake.url)
        self.admin.call("POST", f'/api/requests/{item["id"]}/nzb', {"name": "Paula Pfad - Der Pfad.nzb", "nzb": NZB})
        deliver(self.server.inbox, "Paula Pfad - Der Pfad", {"01.mp3": tags})

        def there():
            r = self.admin.get(f'/api/requests/{item["id"]}')
            return r if r["status"] == "available" else None
        full = self.admin.wait(there, 90, what="the book arrived")
        self.assertTrue(full["path"])
        self.assertIsNone(lea.get(f'/api/requests/{item["id"]}')["path"])
        rel = full["path"].split("/library/", 1)[1].rsplit("/", 1)[0]
        upgrade = self.admin.call("POST", "/api/library/upgrade", {"path": rel})
        self.assertEqual(upgrade["upgrade"]["path"], rel)
        seen = lea.get(f'/api/requests/{upgrade["id"]}')["upgrade"]
        self.assertNotIn("path", seen)
        lea.call("DELETE", f'/api/requests/{item["id"]}')
        self.assertEqual(lea.get("/api/requests")["quota"]["used"], 1)


if __name__ == "__main__":
    unittest.main()
