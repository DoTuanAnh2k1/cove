"""Unit tests for the Messenger connector's session handoff (stdlib only)."""

from __future__ import annotations

import base64
import importlib.util
import json
import sys
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest import mock

CONNECTORS = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(CONNECTORS))

_spec = importlib.util.spec_from_file_location(
    "messenger_connector", CONNECTORS / "messenger-connector.py"
)
ms = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(ms)

import shuttle_ipc  # noqa: E402


def blob(data: dict) -> str:
    return base64.b64encode(json.dumps(data).encode("utf-8")).decode("ascii")


class SessionHandoffTest(unittest.TestCase):
    def sent(self, call) -> list[dict]:
        out: list[dict] = []
        with mock.patch.object(shuttle_ipc, "send", side_effect=out.append):
            call()
        return out

    def test_the_core_unsealed_session_is_loaded(self):
        credentials = shuttle_ipc.session_credentials(
            {
                "account_id": "a",
                "credentials": {"email": "e"},
                "session_blob": blob({"c_user": "42", "xs": "token"}),
            }
        )
        self.assertEqual(ms.session_from(credentials), {"c_user": "42", "xs": "token"})

    def test_no_session_means_signed_out(self):
        self.assertIsNone(ms.session_from({}))
        self.assertIsNone(ms.session_from({"session_blob": ""}))

    def test_a_damaged_session_is_treated_as_signed_out(self):
        for raw in ("not base64!", base64.b64encode(b"[1, 2]").decode(), base64.b64encode(b"nope").decode()):
            self.assertIsNone(ms.session_from({"session_blob": raw}), raw)

    def test_a_refreshed_session_is_handed_to_the_core_base64_encoded(self):
        out = self.sent(lambda: shuttle_ipc.save_session("a", {"c_user": "42", "xs": "token"}))
        self.assertEqual(len(out), 1)
        message = out[0]
        self.assertEqual((message["type"], message["account_id"]), ("session_save", "a"))
        self.assertEqual(
            json.loads(base64.b64decode(message["data_base64"])),
            {"c_user": "42", "xs": "token"},
        )

    def test_an_empty_session_is_not_handed_over(self):
        self.assertEqual(self.sent(lambda: shuttle_ipc.save_session("a", {})), [])


class CookieExtractionTest(unittest.TestCase):
    """fbchat 1.x hands back a cookie dict; 2.x hands back a Session."""

    class Session:
        def get_cookies(self) -> dict[str, str]:
            return {"c_user": "7"}

    class LegacyClient:
        def getSession(self) -> dict[str, str]:
            return {"c_user": "1", "xs": "old"}

    class ModernClient:
        def __init__(self) -> None:
            self.session = CookieExtractionTest.Session()

    class SessionReturningClient:
        def getSession(self) -> "CookieExtractionTest.Session":
            return CookieExtractionTest.Session()

    def test_legacy_dict(self) -> None:
        self.assertEqual(
            ms.session_cookies(self.LegacyClient()), {"c_user": "1", "xs": "old"}
        )

    def test_modern_session_object(self) -> None:
        self.assertEqual(ms.session_cookies(self.ModernClient()), {"c_user": "7"})

    def test_legacy_client_returning_session_object(self) -> None:
        self.assertEqual(ms.session_cookies(self.SessionReturningClient()), {"c_user": "7"})

    def test_client_with_no_session(self) -> None:
        self.assertIsNone(ms.session_cookies(object()))


class RevokeTests(unittest.TestCase):
    """Messenger answers a logout; a stolen cookie cannot be verified from here."""

    def revoke(self, client) -> dict:
        out: list[dict] = []
        with mock.patch.object(shuttle_ipc, "send", side_effect=out.append):
            session = ms.MessengerSession("acc", {})
            session.client = client
            session.revoke()
        replies = [m for m in out if m.get("type") == "session_revoked"]
        self.assertEqual(len(replies), 1, out)
        return replies[0]

    def test_an_accepted_logout_is_reported_as_requested_with_a_hint(self):
        reply = self.revoke(SimpleNamespace(logout=lambda: True))
        self.assertEqual((reply["status"], reply["account_id"]), ("requested", "acc"))
        self.assertIn("Meta Accounts Center", reply["message"])

    def test_a_refused_logout_is_reported_honestly(self):
        reply = self.revoke(SimpleNamespace(logout=lambda: False))
        self.assertEqual(reply["status"], "failed")

    def test_a_client_without_logout_never_claims_a_revoke(self):
        self.assertEqual(self.revoke(SimpleNamespace())["status"], "failed")

    def test_a_session_that_never_logged_in_cannot_revoke(self):
        self.assertEqual(self.revoke(None)["status"], "failed")


if __name__ == "__main__":
    unittest.main()
