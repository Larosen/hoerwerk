"""Entdecken against the running server: what an account hid from its suggestions."""

import unittest

from test_contract import ContractTest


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
