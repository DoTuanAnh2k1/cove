"""Unit tests for the Telegram connector (stdlib only)."""

from __future__ import annotations

import atexit
import base64
import importlib.util
import os
import shutil
import sys
import tempfile
import time
import unittest
from collections import namedtuple
from pathlib import Path
from types import SimpleNamespace
from unittest import mock

_TEST_DATA = tempfile.mkdtemp(prefix="shuttle-tg-tests-")
os.environ["SHUTTLE_DATA_DIR"] = _TEST_DATA
atexit.register(shutil.rmtree, _TEST_DATA, ignore_errors=True)

CONNECTORS = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(CONNECTORS))

_spec = importlib.util.spec_from_file_location("telegram_connector", CONNECTORS / "telegram-connector.py")
tg = importlib.util.module_from_spec(_spec)
# `dataclasses` resolves a class through `sys.modules`, so the module has to be registered
# before it runs.
sys.modules[_spec.name] = tg
_spec.loader.exec_module(tg)

import shuttle_ipc  # noqa: E402


class FakeTd:
    def __init__(self) -> None:
        self.sent: list[dict] = []

    def send(self, obj: dict) -> None:
        self.sent.append(obj)


def make_session(credentials: dict) -> tuple["tg.TelegramSession", FakeTd]:
    session = tg.TelegramSession("acc-1", credentials)
    session.td = FakeTd()
    return session, session.td


def pump(session) -> None:
    """Let the background queue take its next step, past its short pause."""
    session._pump(time.monotonic() + 1)


def forget_read_marks() -> None:
    """Remove what an earlier test saved about which chats are already read."""
    make_session({})[0]._marks_path.unlink(missing_ok=True)


def asked(td) -> list[tuple[int, int]]:
    """(chat, from message) of every history request sent."""
    return [(r["chat_id"], r["from_message_id"]) for r in td.sent if r["@type"] == "getChatHistory"]


class QrLoginTests(unittest.TestCase):
    def run_auth(self, session, state):
        out: list[dict] = []
        with mock.patch.object(shuttle_ipc, "send", side_effect=out.append):
            session._on_auth(state)
        return out

    def test_no_phone_asks_telegram_for_a_qr_login(self):
        session, td = make_session({"api_id": "1", "api_hash": "x", "login_method": "qr"})
        out = self.run_auth(session, {"@type": "authorizationStateWaitPhoneNumber"})
        self.assertEqual(td.sent, [{"@type": "requestQrCodeAuthentication", "other_user_ids": []}])
        self.assertEqual([m for m in out if m.get("type") == "auth_required"], [])

    def test_the_login_link_is_passed_on_for_drawing(self):
        session, _ = make_session({})
        link = "tg://login?token=abc"
        out = self.run_auth(session, {"@type": "authorizationStateWaitOtherDeviceConfirmation", "link": link})
        auth = [m for m in out if m.get("type") == "auth_required"]
        self.assertEqual(len(auth), 1)
        self.assertEqual((auth[0]["method"], auth[0]["url"]), ("qr_link", link))
        self.assertIn("awaiting_auth", [m.get("status") for m in out if m.get("type") == "status"])

    def test_a_refreshed_link_replaces_the_old_one(self):
        session, _ = make_session({})
        for token in ("one", "two"):
            out = self.run_auth(
                session,
                {"@type": "authorizationStateWaitOtherDeviceConfirmation", "link": f"tg://login?token={token}"},
            )
            self.assertEqual(out[0]["url"], f"tg://login?token={token}")

    def test_phone_login_still_uses_the_phone_number(self):
        session, td = make_session({"login_method": "phone", "phone": "+15551234567"})
        self.run_auth(session, {"@type": "authorizationStateWaitPhoneNumber"})
        self.assertEqual(
            td.sent, [{"@type": "setAuthenticationPhoneNumber", "phone_number": "+15551234567"}]
        )

    def test_phone_login_without_a_number_asks_for_it(self):
        session, td = make_session({"login_method": "phone"})
        out = self.run_auth(session, {"@type": "authorizationStateWaitPhoneNumber"})
        self.assertEqual(td.sent, [])
        self.assertEqual([m["method"] for m in out if m.get("type") == "auth_required"], ["phone"])


class DatabaseEncryptionTests(unittest.TestCase):
    """A database key from the core, and a database that may predate it."""

    KEY = "c2VhbGVkLWtleQ=="
    PREVIOUS = "YmFja3VwLWtleQ=="
    KEY_CURRENT = {"type": "database_key_current", "account_id": "acc-1"}

    def setUp(self) -> None:
        self.session, self.td = make_session(
            {"api_id": "1", "api_hash": "x", "database_encryption_key": self.KEY}
        )
        self.marker = self.session._db_key_marker
        self.marker.unlink(missing_ok=True)
        self.store = self.session.dir / "td.bin"
        shutil.rmtree(self.store, ignore_errors=True)

    def tearDown(self) -> None:
        self.marker.unlink(missing_ok=True)
        shutil.rmtree(self.store, ignore_errors=True)

    def plain_store(self) -> None:
        """A database from before keys existed: a readable SQLite file."""
        self.store.mkdir(parents=True, exist_ok=True)
        (self.store / "db.sqlite").write_bytes(b"SQLite format 3\x00" + b"\x00" * 64)

    def seal(self) -> None:
        """What TDLib leaves after a key is set: no readable SQLite header."""
        self.store.mkdir(parents=True, exist_ok=True)
        (self.store / "db.sqlite").write_bytes(bytes(range(1, 81)))

    def params(self) -> dict:
        return [r for r in self.td.sent if r["@type"] == "setTdlibParameters"][-1]

    def key_requests(self) -> list[dict]:
        return [r for r in self.td.sent if r["@type"] == "setDatabaseEncryptionKey"]

    def ask_for_parameters(self) -> list[dict]:
        out: list[dict] = []
        with mock.patch.object(shuttle_ipc, "send", side_effect=out.append), mock.patch.object(
            tg, "send", side_effect=out.append
        ):
            self.session._on_auth({"@type": "authorizationStateWaitTdlibParameters"})
        return out

    def feed(self, event: dict) -> list[dict]:
        out: list[dict] = []
        with mock.patch.object(shuttle_ipc, "send", side_effect=out.append), mock.patch.object(
            tg, "send", side_effect=out.append
        ):
            self.session._handle(event)
        return out

    def refused(self) -> dict:
        return {"@type": "error", "message": "Wrong database encryption key", "@extra": {"tdlib_parameters": True}}

    def restored(self) -> None:
        """A database restored from another install: sealed under that install's key."""
        self.session, self.td = make_session(
            {
                "api_id": "1",
                "api_hash": "x",
                "database_encryption_key": self.KEY,
                "database_encryption_key_previous": self.PREVIOUS,
            }
        )
        self.marker.write_text("1", encoding="utf-8")
        self.seal()

    def ok(self, tag: str) -> dict:
        return {"@type": "ok", "@extra": {tag: True}}

    def ready(self) -> None:
        self.session._handle(
            {
                "@type": "updateAuthorizationState",
                "authorization_state": {"@type": "authorizationStateReady"},
            }
        )

    def test_a_new_database_is_created_with_the_key_from_the_first_start(self):
        self.ask_for_parameters()
        self.assertEqual(self.params()["database_encryption_key"], self.KEY)
        self.assertFalse(self.marker.exists())
        self.seal()
        self.feed(self.ok("tdlib_parameters"))
        self.assertTrue(self.marker.exists(), "sealed on disk under the key")
        self.assertEqual(self.key_requests(), [], "nothing to migrate")
        self.ready()
        self.assertTrue(self.session.ready)

    def test_a_new_database_that_is_not_sealed_is_not_marked_protected(self):
        self.ask_for_parameters()
        self.plain_store()
        self.feed(self.ok("tdlib_parameters"))
        self.assertFalse(self.marker.exists())

    def test_an_old_unencrypted_database_is_migrated_before_the_account_is_ready(self):
        self.plain_store()
        self.ask_for_parameters()
        self.assertNotIn("database_encryption_key", self.params())
        self.feed(self.ok("tdlib_parameters"))
        self.assertEqual(self.key_requests(), [], "TDLib refuses a key change before login (401)")
        self.ready()
        self.assertEqual(self.key_requests()[-1]["new_encryption_key"], self.KEY)
        self.assertFalse(self.session.ready, "not ready before the key is accepted")
        self.seal()
        self.feed(self.ok("db_key"))
        self.assertTrue(self.marker.exists(), "the key is recorded for the next start")
        self.assertTrue(self.session.ready)

    def test_a_migration_that_leaves_the_database_readable_is_not_protected(self):
        self.plain_store()
        self.ask_for_parameters()
        self.feed(self.ok("tdlib_parameters"))
        self.ready()
        out = self.feed(self.ok("db_key"))  # TDLib says ok, the file is still plain SQLite
        self.assertFalse(self.marker.exists())
        self.assertFalse(self.session.ready, "no syncing on an unprotected database")
        self.assertTrue([m for m in out if m.get("type") == "error"])

    def test_a_failed_migration_does_not_start_syncing_or_claim_protection(self):
        self.plain_store()
        self.ask_for_parameters()
        self.feed(self.ok("tdlib_parameters"))
        self.ready()
        out = self.feed({"@type": "error", "message": "disk full", "@extra": {"db_key": True}})
        self.assertFalse(self.session.ready)
        self.assertFalse(self.marker.exists())
        self.assertNotIn({"type": "status", "account_id": "acc-1", "status": "connected", "identity": None}, out)
        self.assertTrue([m for m in out if m.get("type") == "error"])

    def test_an_encrypted_database_opens_with_the_key_and_is_not_migrated(self):
        self.marker.write_text("1", encoding="utf-8")
        self.ask_for_parameters()
        self.assertEqual(self.params()["database_encryption_key"], self.KEY)
        self.feed(self.ok("tdlib_parameters"))
        self.assertEqual(self.key_requests(), [])

    def test_encryption_is_asked_for_once_and_the_marker_survives_a_restart(self):
        self.plain_store()
        self.ask_for_parameters()
        self.feed(self.ok("tdlib_parameters"))
        self.ready()
        self.seal()
        self.feed(self.ok("db_key"))

        again, td = make_session(
            {"api_id": "1", "api_hash": "x", "database_encryption_key": self.KEY}
        )
        with mock.patch.object(shuttle_ipc, "send", side_effect=lambda _m: None):
            again._on_auth({"@type": "authorizationStateWaitTdlibParameters"})
        params = [r for r in td.sent if r["@type"] == "setTdlibParameters"][-1]
        self.assertEqual(params["database_encryption_key"], self.KEY)
        self.assertEqual(
            [r for r in td.sent if r["@type"] == "setDatabaseEncryptionKey"],
            [],
            "a restart opens the encrypted database instead of migrating it again",
        )

    def test_a_database_with_a_lost_marker_is_opened_with_the_key_not_deleted(self):
        self.seal()
        self.ask_for_parameters()
        self.assertNotIn("database_encryption_key", self.params())
        self.feed({"@type": "error", "message": "Wrong database encryption key", "@extra": {"tdlib_parameters": True}})
        self.assertEqual(self.params()["database_encryption_key"], self.KEY)
        self.feed(self.ok("tdlib_parameters"))
        self.assertTrue(self.marker.exists())

    def test_a_wrong_key_is_a_clear_error_and_keeps_the_database(self):
        self.marker.write_text("1", encoding="utf-8")
        self.ask_for_parameters()
        self.td.sent.clear()
        out = self.feed(
            {"@type": "error", "message": "Wrong database encryption key", "@extra": {"tdlib_parameters": True}}
        )
        self.assertEqual(self.td.sent, [], "a wrong key is not retried over the same database")
        self.assertTrue(self.marker.exists(), "the database and its key are kept")
        errors = [m for m in out if m.get("type") == "error"]
        self.assertEqual(len(errors), 1)
        self.assertIn("database", errors[0]["message"])
        self.assertNotIn(self.KEY, errors[0]["message"])

    def test_a_restored_database_opens_with_the_backups_key_and_is_rekeyed_before_ready(self):
        self.restored()
        out = self.ask_for_parameters()
        self.assertEqual(self.params()["database_encryption_key"], self.KEY)
        out += self.feed(self.refused())
        self.assertEqual(self.params()["database_encryption_key"], self.PREVIOUS)
        out += self.feed(self.ok("tdlib_parameters"))
        self.assertEqual(self.key_requests(), [], "TDLib refuses a key change before login (401)")
        self.ready()
        self.assertEqual(self.key_requests()[-1]["new_encryption_key"], self.KEY)
        self.assertFalse(self.session.ready, "not ready while the old key still seals it")
        self.assertNotIn(self.KEY_CURRENT, out, "nothing is settled before TDLib accepts the new key")
        out += self.feed(self.ok("db_key"))
        self.assertIn(self.KEY_CURRENT, out)
        self.assertTrue(self.session.ready)
        self.assertTrue(self.marker.exists())

    def test_a_restored_database_already_under_the_current_key_is_reported_settled(self):
        self.restored()
        out = self.ask_for_parameters() + self.feed(self.ok("tdlib_parameters"))
        self.assertEqual(self.key_requests(), [])
        self.assertIn(self.KEY_CURRENT, out)

    def test_a_restored_database_neither_key_opens_is_kept_and_not_settled(self):
        self.restored()
        out = self.ask_for_parameters() + self.feed(self.refused())
        self.td.sent.clear()
        out += self.feed(self.refused())
        self.assertEqual(self.td.sent, [], "no third try, no new database over it")
        self.assertNotIn(self.KEY_CURRENT, out)
        [error] = [m for m in out if m.get("type") == "error"]
        self.assertNotIn(self.KEY, error["message"])
        self.assertNotIn(self.PREVIOUS, error["message"])

    def test_a_refused_rekey_keeps_the_backups_key_offered(self):
        self.restored()
        out = self.ask_for_parameters() + self.feed(self.refused()) + self.feed(self.ok("tdlib_parameters"))
        self.ready()
        out += self.feed({"@type": "error", "message": "disk full", "@extra": {"db_key": True}})
        self.assertNotIn(self.KEY_CURRENT, out)
        self.assertTrue([m for m in out if m.get("type") == "error"])

    def test_without_a_backups_key_nothing_is_settled(self):
        self.marker.write_text("1", encoding="utf-8")
        out = self.ask_for_parameters() + self.feed(self.ok("tdlib_parameters"))
        self.assertNotIn(self.KEY_CURRENT, out)


def page(chat_id, ids):
    """A getChatHistory answer: newest first, like TDLib."""
    return {"@type": "messages", "messages": [{"id": i, "chat_id": chat_id, "date": 1700000000 + i, "content": {"@type": "messageText", "text": {"text": f"m{i}"}}} for i in sorted(ids, reverse=True)]}


class HistoryTests(unittest.TestCase):
    def setUp(self):
        forget_read_marks()

    def feed(self, session, event):
        out: list[dict] = []
        with mock.patch.object(shuttle_ipc, "send", side_effect=out.append):
            session._handle(event)
        return out

    def reply(self, session, td, ids, request=None):
        """Answer a history request (the latest one by default)."""
        request = request or [r for r in td.sent if r["@type"] == "getChatHistory"][-1]
        out = self.feed(session, {**page(request["chat_id"], ids), "@extra": request["@extra"]})
        pump(session)
        return out

    def start(self, session, chat_id=7, newest=500):
        session._queue_history(chat_id, {"id": newest, "date": 1700000000 + newest})
        pump(session)

    def test_a_one_message_first_page_does_not_end_the_history(self):
        session, td = make_session({})
        self.start(session)
        out = self.reply(session, td, [500])
        self.assertEqual(len([m for m in out if m.get("event") == "message.received"]), 1)
        # TDLib often answers the first call with only the newest message: ask for older ones.
        self.assertEqual(asked(td), [(7, 0), (7, 500)])

    def test_paging_continues_until_a_page_brings_nothing_new(self):
        session, td = make_session({})
        self.start(session)
        self.reply(session, td, [500])
        self.reply(session, td, [500, 400, 300])
        self.assertEqual(asked(td), [(7, 0), (7, 500), (7, 300)])
        sent_before = len(td.sent)
        out = self.reply(session, td, [300])  # only what we already have: the start of the chat
        self.assertEqual([m for m in out if m.get("event")], [])
        self.assertEqual(len(td.sent), sent_before)

    def test_messages_are_not_sent_twice(self):
        session, _ = make_session({})
        first = self.feed(session, page(7, [500, 400]))
        again = self.feed(session, page(7, [500, 400]))
        self.assertEqual(len([m for m in first if m.get("event")]), 2)
        self.assertEqual(again, [])

    def test_media_messages_get_a_label_not_a_type_name(self):
        self.assertEqual(tg.content_text({"@type": "messagePhoto", "caption": {"text": "Beach"}}), "Photo: Beach")
        self.assertEqual(tg.content_text({"@type": "messageVoiceNote"}), "Voice message")
        self.assertEqual(tg.content_text({"@type": "messageText", "text": {"text": "hi"}}), "hi")

    def test_opening_a_chat_reads_further_back_until_the_start(self):
        session, td = make_session({})
        self.start(session, newest=1099)
        self.reply(session, td, list(range(1000, 1100)))  # one full page: stops at the cap
        self.assertEqual(asked(td), [(7, 0)])
        session.load_more_history("7")
        self.assertEqual(asked(td)[-1], (7, 1000))
        self.reply(session, td, [1000, 990])  # older messages arrive
        self.reply(session, td, [990])  # nothing older: the start of the chat
        td.sent.clear()
        session.load_more_history("7")
        self.assertEqual(td.sent, [])


MAIN = {"list": {"@type": "chatListMain"}, "order": "1", "is_pinned": False}


def chat_with_last(chat_id, date, message_id=None, text="hello"):
    return {
        "@type": "chat",
        "id": chat_id,
        "title": f"c{chat_id}",
        "type": {"@type": "chatTypePrivate"},
        "positions": [{"list": {"@type": "chatListMain"}, "order": "1", "is_pinned": False}],
        "last_message": {
            "id": message_id or date,
            "chat_id": chat_id,
            "date": date,
            "content": {"@type": "messageText", "text": {"text": text}},
        },
    }


class BackfillTests(unittest.TestCase):
    def setUp(self):
        forget_read_marks()
        self.session, self.td = make_session({})
        self.out: list[dict] = []

    def feed(self, event, session=None):
        with mock.patch.object(shuttle_ipc, "send", side_effect=self.out.append):
            (session or self.session)._handle(event)

    def answer(self, ids):
        request = [r for r in self.td.sent if r["@type"] == "getChatHistory"][-1]
        self.feed({**page(request["chat_id"], ids), "@extra": request["@extra"]})

    def test_the_chat_list_is_ordered_before_any_message_is_read(self):
        self.feed(chat_with_last(1, 1700000000, text="latest words"))
        [chat] = [m["payload"] for m in self.out if m.get("event") == "conversation.updated"]
        self.assertEqual(chat["preview"], "latest words")
        self.assertTrue(chat["last_message_at"].startswith("2023-11-14"))
        self.assertEqual(asked(self.td), [])  # listing a chat does not read it yet

    def test_newest_chats_are_read_first_one_request_at_a_time(self):
        for chat_id, date in ((1, 100), (2, 300), (3, 200)):
            self.feed(chat_with_last(chat_id, date))
        pump(self.session)
        pump(self.session)  # still unanswered: nothing more goes out
        self.assertEqual(asked(self.td), [(2, 0)])
        self.answer([300])
        pump(self.session)
        self.assertEqual(asked(self.td), [(2, 0), (2, 300)])  # finish it before older chats
        self.answer([300])
        pump(self.session)
        self.assertEqual(asked(self.td)[-1], (3, 0))

    def test_a_request_that_is_never_answered_does_not_stall_the_queue(self):
        self.feed(chat_with_last(1, 200))
        self.feed(chat_with_last(2, 100))
        pump(self.session)
        self.session._pump(time.monotonic() + tg.BACKGROUND_TIMEOUT + 1)
        self.assertEqual(asked(self.td), [(1, 0), (2, 0)])

    def test_the_rest_of_the_chat_list_loads_after_the_recent_chats(self):
        with mock.patch.object(tg, "RECENT_CHATS", 1):
            self.session._load_chat_list("chatListMain")
            self.feed(chat_with_last(1, 200))
            self.feed(chat_with_last(2, 100))
            pump(self.session)
            self.assertEqual(asked(self.td), [(1, 0)])
            self.answer([])
            pump(self.session)
            load = self.td.sent[-1]
            self.assertEqual((load["@type"], load["chat_list"]), ("loadChats", {"@type": "chatListMain"}))
            self.feed({"@type": "ok", "@extra": load["@extra"]})  # more chats exist: ask again
            pump(self.session)
            self.assertEqual(self.td.sent[-1]["@type"], "loadChats")
            self.feed({"@type": "error", "code": 404, "message": "Not Found", "@extra": self.td.sent[-1]["@extra"]})
            pump(self.session)
            self.assertEqual(asked(self.td)[-1], (2, 0))  # list complete: back to older chats

    def test_a_new_message_moves_a_waiting_chat_to_the_front(self):
        self.feed(chat_with_last(1, 300))
        self.feed(chat_with_last(2, 100))
        message = {"id": 900, "chat_id": 2, "date": 900, "content": {"@type": "messageText", "text": {"text": "x"}}}
        self.feed({"@type": "updateNewMessage", "message": message})
        pump(self.session)
        self.assertEqual(asked(self.td), [(2, 0)])

    def test_opening_a_waiting_chat_reads_it_ahead_of_the_queue(self):
        self.feed(chat_with_last(1, 300))
        self.feed(chat_with_last(2, 100))
        pump(self.session)
        self.session.load_more_history("2")
        self.assertEqual(asked(self.td), [(1, 0), (2, 0)])
        self.answer([100])
        self.assertEqual(asked(self.td)[-1], (2, 100))  # keeps going without waiting its turn

    def test_a_late_answer_to_an_older_request_does_not_end_the_history(self):
        self.feed(chat_with_last(1, 500))
        pump(self.session)
        self.answer([500, 400])
        self.feed({**page(1, [500, 400]), "@extra": {"history": 1, "from": 0}})
        self.assertNotIn(1, self.session._history_done)

    def test_a_restart_reads_only_what_is_new(self):
        self.feed(chat_with_last(1, 500))
        pump(self.session)
        self.answer([500, 400])
        pump(self.session)
        self.answer([400])
        self.session.shutdown()

        again, td = make_session({})
        self.td = td
        self.feed(chat_with_last(1, 500), again)  # unchanged: nothing to read
        pump(again)
        self.assertEqual(asked(td), [])
        newer, td = make_session({})
        self.feed(chat_with_last(1, 700), newer)
        pump(newer)
        request = td.sent[-1]
        self.feed({**page(1, [700, 600, 500]), "@extra": request["@extra"]}, newer)
        pump(newer)
        self.assertEqual(asked(td), [(1, 0)])  # reached what was already read: stop

    def test_a_new_last_message_does_not_fetch_a_known_chat_again(self):
        self.feed(chat_with_last(1, 100))
        self.td.sent.clear()
        self.out.clear()
        last = chat_with_last(1, 200, text="newer")["last_message"]
        self.feed({"@type": "updateChatLastMessage", "chat_id": 1, "last_message": last, "positions": []})
        self.assertEqual(self.td.sent, [])
        [chat] = [m["payload"] for m in self.out if m.get("event") == "conversation.updated"]
        self.assertEqual((chat["title"], chat["preview"]), ("c1", "newer"))
        self.assertNotIn("archived", chat)

    def test_only_the_first_pictures_are_fetched_unasked(self):
        photo = lambda n: {"small": {"id": n, "local": {"is_downloading_completed": False}}}
        with mock.patch.object(tg, "EAGER_AVATARS", 2):
            for chat_id in (1, 2, 3):
                self.session._on_chat_photo(chat_id, photo(chat_id))
        downloads = lambda: [r["file_id"] for r in self.td.sent if r["@type"] == "downloadFile"]
        self.assertEqual(downloads(), [1, 2])
        self.session.emit_avatar("3")  # its row is on screen
        self.assertEqual(downloads(), [1, 2, 3])


PHOTO = {
    "@type": "messagePhoto",
    "caption": {"text": "Beach"},
    "photo": {
        "minithumbnail": {"data": "aGk="},
        "sizes": [
            {"width": 90, "height": 60, "photo": {"id": 1}},
            {"width": 1280, "height": 853, "photo": {"id": 2, "size": 5000}},
        ],
    },
}


class MediaTests(unittest.TestCase):
    def events(self, run):
        out: list[dict] = []
        with mock.patch.object(shuttle_ipc, "send", side_effect=out.append):
            run()
        return [m["payload"] for m in out if m.get("type") == "event"]

    def test_a_photo_is_reported_as_media_with_its_caption(self):
        session, _ = make_session({})
        msg = {"id": 7, "chat_id": 5, "date": 1700000000, "content": PHOTO}
        [payload] = self.events(lambda: session._on_message(msg, history=True))
        message = payload["message"]
        self.assertEqual((message["text"], message["media_type"]), ("Beach", "image"))
        self.assertEqual(Path(message["thumbnail_path"]).read_bytes(), b"hi")

    def test_a_download_asks_for_the_largest_size_and_copies_it_into_the_cache(self):
        session, td = make_session({})
        session.ready = True
        session.download_media("5", "7")
        tag = td.sent[-1]["@extra"]
        session._handle({"@type": "message", "content": PHOTO, "@extra": tag})
        self.assertEqual(td.sent[-1]["file_id"], 2)
        source = Path(_TEST_DATA) / "tdlib-file.jpg"
        source.write_bytes(b"jpeg")
        done = {
            "@type": "file",
            "id": 2,
            "local": {"is_downloading_completed": True, "path": str(source)},
            "@extra": td.sent[-1]["@extra"],
        }
        [payload] = self.events(lambda: session._handle(done))
        self.assertEqual(Path(payload["media_path"]).read_bytes(), b"jpeg")
        self.assertEqual(Path(payload["media_path"]).parts[-3:-1], ("acc-1", "media"))
        self.assertEqual(payload["message_id"], "7")

    def test_a_view_once_photo_stays_in_telegram(self):
        immediately = {"self_destruct_type": {"@type": "messageSelfDestructTypeImmediately"}}
        for n, (extra, secret) in enumerate(((immediately, False), ({}, True))):
            session, td = make_session({})
            session.ready = True
            msg = {"id": 70 + n, "chat_id": 5, "date": 1700000000, "content": {**PHOTO, "is_secret": secret}, **extra}
            [payload] = self.events(lambda: session._on_message(msg, history=True))
            message = payload["message"]
            self.assertIn("View once", message["text"])
            self.assertNotIn("Beach", message["text"])
            self.assertFalse(message.get("media_type") or message.get("thumbnail_path"))
            sent = len(td.sent)
            [payload] = self.events(lambda: session._handle({"@type": "message", **msg, "@extra": {"media": [5, 70 + n]}}))
            self.assertIn("error", payload)
            self.assertEqual(len(td.sent), sent)

    def test_a_failed_download_reports_an_error(self):
        session, _ = make_session({})
        reply = {"@type": "error", "message": "gone", "@extra": {"media": [5, 7]}}
        [payload] = self.events(lambda: session._handle(reply))
        self.assertEqual(payload["error"], "gone")


class SenderNameTests(unittest.TestCase):
    def setUp(self):
        forget_read_marks()
        self.session, _ = make_session({})
        self.out: list[dict] = []

    def feed(self, event):
        with mock.patch.object(shuttle_ipc, "send", side_effect=self.out.append):
            self.session._handle(event)

    def message(self, sender, outgoing=False, chat_id=-100):
        self.out.clear()
        content = {"@type": "messageText", "text": {"text": "hi"}}
        msg = {"id": 1, "chat_id": chat_id, "date": 1700000000, "content": content,
               "sender_id": sender, "is_outgoing": outgoing}
        self.feed({"@type": "updateNewMessage", "message": msg})
        [payload] = [m["payload"] for m in self.out if str(m.get("event")).startswith("message.")]
        return payload["message"].get("sender_name")

    def test_a_message_names_the_person_who_wrote_it(self):
        self.feed({"@type": "updateUser", "user": {"id": 42, "first_name": "Sam", "last_name": "Lee"}})
        self.assertEqual(self.message({"@type": "messageSenderUser", "user_id": 42}), "Sam Lee")
        self.assertIsNone(self.message({"@type": "messageSenderUser", "user_id": 42}, outgoing=True))
        self.assertIsNone(self.message({"@type": "messageSenderUser", "user_id": 7}))

    def test_a_channel_posting_as_itself_names_nobody_else(self):
        self.feed({"@type": "chat", "id": -5, "title": "News", "type": {"@type": "chatTypeSupergroup"}, "positions": [MAIN]})
        self.assertEqual(self.message({"@type": "messageSenderChat", "chat_id": -5}), "News")
        self.assertIsNone(self.message({"@type": "messageSenderChat", "chat_id": -100}))


class AvatarTests(unittest.TestCase):
    def setUp(self):
        self.dir = tempfile.mkdtemp(prefix="tg-avatar-")
        self.addCleanup(shutil.rmtree, self.dir, ignore_errors=True)
        self.path = os.path.join(self.dir, "p.jpg")
        with open(self.path, "wb") as f:
            f.write(bytes([0xFF, 0xD8, 0xFF, 0xE0]) + b"photo")

    def run_with(self, session, fn):
        out: list[dict] = []
        with mock.patch.object(shuttle_ipc, "send", side_effect=out.append):
            fn()
        return out

    def test_a_downloaded_chat_picture_is_sent_right_away(self):
        session, td = make_session({})
        file = {"id": 9, "local": {"is_downloading_completed": True, "path": self.path}}
        out = self.run_with(session, lambda: session._want_chat_avatar(42, {"small": file}))
        ev = [m for m in out if m.get("event") == "avatar.updated"][0]["payload"]
        self.assertEqual(ev["remote_id"], "42")
        self.assertTrue(ev["avatar_data"].startswith("data:image/jpeg;base64,"))
        self.assertEqual(td.sent, [])

    def test_a_missing_picture_is_downloaded_then_sent_when_it_lands(self):
        session, td = make_session({})
        pending = {"id": 9, "local": {"is_downloading_completed": False, "path": ""}}
        out = self.run_with(session, lambda: session._want_chat_avatar(42, {"small": pending}))
        self.assertEqual(out, [])
        self.assertEqual(td.sent[0]["@type"], "downloadFile")
        done = {"id": 9, "local": {"is_downloading_completed": True, "path": self.path}}
        out = self.run_with(session, lambda: session._handle({"@type": "updateFile", "file": done}))
        self.assertEqual([m["payload"]["remote_id"] for m in out if m.get("event") == "avatar.updated"], ["42"])

    def test_the_account_picture_and_name_come_from_getme(self):
        session, _ = make_session({})
        file = {"id": 3, "local": {"is_downloading_completed": True, "path": self.path}}
        user = {"@type": "user", "first_name": "Sam", "last_name": "Lee", "profile_photo": {"small": file}}
        out = self.run_with(session, lambda: session._handle(user))
        self.assertIn("account.avatar", [m.get("event") for m in out])
        status = [m for m in out if m.get("type") == "status"][0]
        self.assertEqual((status["status"], status["identity"]), ("connected", "Sam Lee"))


class ErrorTests(unittest.TestCase):
    def errors(self, session, event):
        out: list[dict] = []
        with mock.patch.object(shuttle_ipc, "send", side_effect=out.append):
            session._handle(event)
        return [m for m in out if m.get("type") == "error"]

    def test_a_login_error_is_reported_for_the_account(self):
        session, _ = make_session({})
        errors = self.errors(session, {"@type": "error", "message": "PHONE_CODE_INVALID"})
        self.assertEqual([(e["message"], e["account_id"]) for e in errors], [("PHONE_CODE_INVALID", "acc-1")])

    def test_a_failed_request_after_login_does_not_break_the_account(self):
        session, _ = make_session({})
        session.ready = True
        self.assertEqual(self.errors(session, {"@type": "error", "message": "Chat not found"}), [])


class FolderTests(unittest.TestCase):
    def setUp(self):
        self.session, self.td = make_session({})
        self.out: list[dict] = []

    def feed(self, event):
        with mock.patch.object(shuttle_ipc, "send", side_effect=self.out.append):
            self.session._handle(event)

    def events(self, name):
        return [m["payload"] for m in self.out if m.get("event") == name]

    def folders_event(self, *names):
        return {
            "@type": "updateChatFolders",
            "chat_folders": [
                {"@type": "chatFolderInfo", "id": 10 + i, "name": {"text": {"text": n}}, "icon": {"name": "Work"}}
                for i, n in enumerate(names)
            ],
        }

    def chat(self, chat_id, positions=()):
        return {"@type": "chat", "id": chat_id, "title": f"c{chat_id}", "type": {"@type": "chatTypePrivate"}, "positions": [MAIN, *positions]}

    def test_folders_are_reported_with_their_names(self):
        self.feed(self.folders_event("Work", "Family"))
        listed = self.events("folders.updated")[0]["folders"]
        self.assertEqual([(f["id"], f["title"]) for f in listed], [("10", "Work"), ("11", "Family")])

    def test_an_older_tdlib_name_string_is_accepted(self):
        self.feed({"@type": "updateChatFolders", "chat_folders": [{"id": 3, "name": "Old"}]})
        self.assertEqual(self.events("folders.updated")[0]["folders"][0]["title"], "Old")

    def test_a_folder_is_loaded_until_telegram_has_no_more_then_listed(self):
        self.feed(self.folders_event("Work"))
        pump(self.session)
        sent = [r for r in self.td.sent if r["@type"] == "loadChats"]
        self.assertEqual(len(sent), 1)
        self.td.sent.clear()
        self.feed({"@type": "ok", "@extra": sent[0]["@extra"]})  # more were loaded: ask again
        pump(self.session)
        self.assertEqual([r["@type"] for r in self.td.sent], ["loadChats"])
        again = self.td.sent.pop()
        self.feed({"@type": "error", "code": 404, "message": "Not Found", "@extra": again["@extra"]})
        pump(self.session)
        self.assertEqual([r["@type"] for r in self.td.sent], ["getChats"])

    def test_chats_in_a_folder_are_told_to_the_app_once_their_row_exists(self):
        self.feed(self.folders_event("Work"))
        self.session._backfill = tg.Backfill()  # drop the folder load queued by the line above
        self.feed({"@type": "chats", "chat_ids": [1, 2], "@extra": {"folder": 10, "step": "list", "n": 1}})
        pump(self.session)
        # Neither chat is known yet: they are fetched, and nothing is announced before the row.
        self.assertEqual([r["chat_id"] for r in self.td.sent if r["@type"] == "getChat"], [1, 2])
        self.assertEqual(self.events("chat.folders"), [])
        self.assertEqual(self.events("folder.synced"), [{"folder_id": "10"}])
        self.feed(self.chat(1))
        self.assertEqual(self.events("chat.folders"), [{"remote_id": "1", "folder_ids": ["10"]}])

    def test_a_chat_moving_between_folders_is_announced_once_each_time(self):
        self.feed(self.folders_event("Work", "Family"))
        self.feed(self.chat(5))
        self.out.clear()
        move = lambda fid, order: {"@type": "updateChatPosition", "chat_id": 5, "position": {"list": {"@type": "chatListFolder", "chat_folder_id": fid}, "order": order}}
        self.feed(move(10, "999"))
        self.feed(move(10, "1000"))  # order changes with every message: no news for the app
        self.feed(move(11, "5"))
        self.feed(move(10, "0"))
        self.assertEqual([e["folder_ids"] for e in self.events("chat.folders")], [["10"], ["10", "11"], ["11"]])

    def test_archived_chats_are_reported_as_archived(self):
        arch = {"list": {"@type": "chatListArchive"}, "order": "7"}
        main = {"list": {"@type": "chatListMain"}, "order": "0"}
        self.feed(self.chat(8, [arch, main]))
        self.assertTrue(self.events("conversation.updated")[0]["archived"])
        self.out.clear()
        self.feed(self.chat(9, [{"list": {"@type": "chatListMain"}, "order": "4"}]))
        self.assertFalse(self.events("conversation.updated")[0]["archived"])


class PinnedTests(unittest.TestCase):
    def setUp(self):
        self.session, self.td = make_session({})
        self.out: list[dict] = []

    def feed(self, event):
        with mock.patch.object(shuttle_ipc, "send", side_effect=self.out.append):
            self.session._handle(event)

    def chat(self, chat_id, pinned):
        pos = {"list": {"@type": "chatListMain"}, "order": "50", "is_pinned": pinned}
        return {"@type": "chat", "id": chat_id, "title": "t", "type": {"@type": "chatTypePrivate"}, "positions": [pos]}

    def pinned_flags(self):
        return [m["payload"]["pinned"] for m in self.out if m.get("event") == "conversation.updated"]

    def test_pinned_chats_are_reported_as_pinned(self):
        self.feed(self.chat(1, True))
        self.feed(self.chat(2, False))
        self.assertEqual(self.pinned_flags(), [True, False])

    def test_pinning_a_chat_reads_it_again_but_new_messages_do_not(self):
        self.feed(self.chat(1, False))
        self.td.sent.clear()
        move = lambda order, pinned: {"@type": "updateChatPosition", "chat_id": 1, "position": {"list": {"@type": "chatListMain"}, "order": order, "is_pinned": pinned}}
        self.feed(move("60", False))  # a new message moved the chat: nothing to do
        self.assertEqual(self.td.sent, [])
        self.feed(move("70", True))  # pinned
        self.assertEqual([r["@type"] for r in self.td.sent], ["getChat"])

    def test_chats_in_no_list_are_not_shown_until_they_join_one(self):
        orphan = {"@type": "chat", "id": 9, "title": "Cinema discussion", "type": {"@type": "chatTypeSupergroup"}, "positions": []}
        self.feed(orphan)
        self.assertEqual(self.out, [])
        self.td.sent.clear()
        join = {"@type": "updateChatPosition", "chat_id": 9, "position": {"list": {"@type": "chatListMain"}, "order": "5", "is_pinned": False}}
        self.feed(join)
        self.assertEqual([r["@type"] for r in self.td.sent], ["getChat"])
        self.feed({**orphan, "positions": [join["position"]]})
        self.assertEqual(len(self.pinned_flags()), 1)


class MutedTests(unittest.TestCase):
    """Chats muted on Telegram raise no notification here either."""

    def setUp(self):
        self.out: list[dict] = []
        patcher = mock.patch.object(shuttle_ipc, "send", side_effect=self.out.append)
        patcher.start()
        self.addCleanup(patcher.stop)
        self.session, self.td = make_session({})
        self.session._muted_path.unlink(missing_ok=True)
        self.session._muted = set()
        self.addCleanup(self.session._muted_path.unlink, missing_ok=True)

    def chat(self, settings: dict, kind: str = "chatTypePrivate") -> None:
        position = {"list": {"@type": "chatListMain"}, "order": "5"}
        self.session._handle({"@type": "updateNewChat", "chat": {
            "id": 7, "title": "A", "type": {"@type": kind}, "positions": [position], "notification_settings": settings}})

    def told(self) -> list:
        return [m["payload"]["muted"] for m in self.out if m.get("kind", m.get("event")) == "chat.muted"]

    def test_a_muted_chat_is_told_once_and_again_when_it_changes(self):
        self.chat({"use_default_mute_for": False, "mute_for": 1000})
        self.chat({"use_default_mute_for": False, "mute_for": 900})
        self.assertEqual(self.told(), [True])
        self.assertEqual(self.session._load_muted(), {"7"})
        self.session._handle({"@type": "updateChatNotificationSettings", "chat_id": 7,
                              "notification_settings": {"use_default_mute_for": False, "mute_for": 0}})
        self.assertEqual(self.told(), [True, False])

    def test_a_chat_that_was_never_muted_says_nothing(self):
        self.chat({"use_default_mute_for": False, "mute_for": 0})
        self.assertEqual(self.told(), [])

    def test_a_kind_of_chat_muted_as_a_whole_mutes_its_chats(self):
        self.chat({"use_default_mute_for": True, "mute_for": 0}, "chatTypeBasicGroup")
        self.assertEqual(self.told(), [])
        private = "notificationSettingsScopePrivateChats"
        self.session._handle({"@type": "scopeNotificationSettings", "mute_for": 99, "@extra": {"scope": private}})
        self.assertEqual(self.told(), [])
        groups = {"@type": "notificationSettingsScopeGroupChats"}
        for mute_for in (99, 0):
            self.session._handle({"@type": "updateScopeNotificationSettings", "scope": groups,
                                  "notification_settings": {"mute_for": mute_for}})
        self.assertEqual(self.told(), [True, False])


class LookTests(unittest.TestCase):
    """The wallpaper and theme a chat has on Telegram."""

    def setUp(self):
        self.out: list[dict] = []
        patcher = mock.patch.object(shuttle_ipc, "send", side_effect=self.out.append)
        patcher.start()
        self.addCleanup(patcher.stop)
        self.session, self.td = make_session({})
        self.session._looks_path.unlink(missing_ok=True)
        self.session._looks = {}
        self.addCleanup(self.session._looks_path.unlink, missing_ok=True)

    def feed(self, event: dict) -> None:
        self.session._handle(event)

    def chat(self, **facts) -> None:
        position = {"list": {"@type": "chatListMain"}, "order": "5"}
        self.feed({"@type": "updateNewChat", "chat": {"id": 7, "title": "A", "type": {"@type": "chatTypePrivate"}, "positions": [position], **facts}})

    def looks(self) -> list:
        return [m["payload"]["theme"] for m in self.out if m.get("kind", m.get("event")) == "chat.theme"]

    THEMES = {
        "@type": "updateEmojiChatThemes",
        "chat_themes": [{"name": "X", "dark_settings": {"outgoing_message_fill": {"@type": "backgroundFillFreeformGradient", "colors": [0x112233, 5, 0x445566]}}}],
    }

    def test_a_theme_is_told_once_its_colours_are_known(self):
        self.chat(theme={"@type": "chatThemeEmoji", "name": "X"})
        self.assertEqual(self.looks(), [])
        self.feed(self.THEMES)
        self.feed(self.THEMES)
        self.assertEqual(self.looks(), [{"color": "#112233", "end": "#445566", "picture": ""}])
        self.feed({"@type": "updateChatTheme", "chat_id": 7, "theme": None})
        self.assertEqual(self.looks()[-1], None)
        self.assertEqual(len(self.looks()), 2)

    def test_a_chat_without_a_look_says_nothing(self):
        self.chat()
        self.feed(self.THEMES)
        self.assertEqual(self.looks(), [])

    def test_a_wallpaper_is_downloaded_and_then_shown(self):
        wallpaper = {
            "background": {
                "id": "991",
                "type": {"@type": "backgroundTypeWallpaper"},
                "document": {"document": {"id": 55, "local": {}}},
            }
        }
        self.chat(background=wallpaper)
        self.assertIn(55, [r.get("file_id") for r in self.td.sent if r["@type"] == "downloadFile"])
        source = Path(_TEST_DATA) / "wall.jpg"
        source.write_bytes(b"jpeg")
        self.feed({"@type": "updateFile", "file": {"id": 55, "local": {"is_downloading_completed": True, "path": str(source)}}})
        look = self.looks()[-1]
        self.assertEqual(look["color"], "")
        self.assertEqual(Path(look["picture"]).read_bytes(), b"jpeg")
        # The next run knows what was told.
        again, _ = make_session({})
        self.assertEqual(again._looks["7"], look)

    def test_colours_stand_in_for_a_pattern(self):
        fill = {"@type": "backgroundFillGradient", "top_color": 0x010203, "bottom_color": 0x040506}
        self.chat(background={"background": {"id": "1", "type": {"@type": "backgroundTypePattern", "fill": fill}}})
        self.assertEqual(self.looks(), [{"color": "#010203", "end": "#040506", "picture": ""}])


class OwnPhotoTests(unittest.TestCase):
    def test_the_account_picture_comes_from_the_full_user_info(self):
        info = {"photo": {"sizes": [{"width": 64, "photo": {"id": 1}}, {"width": 320, "photo": {"id": 2}}, {"width": 640, "photo": {"id": 3}}]}}
        self.assertEqual(tg.own_photo_file(info), {"id": 2})
        self.assertIsNone(tg.own_photo_file({}))

    def test_getme_without_a_profile_photo_asks_for_the_full_info(self):
        session, td = make_session({})
        with mock.patch.object(shuttle_ipc, "send", side_effect=lambda m: None):
            session._on_me({"id": 42, "first_name": "A"})
        self.assertEqual([r["@type"] for r in td.sent if r["@type"] == "getUserFullInfo"], ["getUserFullInfo"])


def signed_in() -> tuple["tg.TelegramSession", FakeTd]:
    """A session whose login reached Ready, with the connect chatter swallowed."""
    session, td = make_session({})
    with mock.patch.object(shuttle_ipc, "send", side_effect=lambda m: None):
        session._on_auth({"@type": "authorizationStateReady"})
    td.sent.clear()
    return session, td


class RevokeTests(unittest.TestCase):
    """sign out everywhere for Telegram: logOut now, other sessions only when asked."""

    def replies(self, out: list[dict]) -> list[dict]:
        return [m for m in out if m.get("type") == "session_revoked"]

    def test_a_revoke_is_reported_only_once_telegram_closes_the_login(self):
        session, td = signed_in()
        out: list[dict] = []
        with mock.patch.object(shuttle_ipc, "send", side_effect=out.append):
            session.revoke()
            self.assertEqual([r["@type"] for r in td.sent], ["logOut"])
            session._on_logout_reply({"@type": "ok"})
            session._on_auth({"@type": "authorizationStateLoggingOut"})
            self.assertEqual(self.replies(out), [], "logOut's ok and LoggingOut are local, not done")
            session._on_auth({"@type": "authorizationStateClosed"})
            session._on_auth({"@type": "authorizationStateClosed"})
        self.assertEqual([m["status"] for m in self.replies(out)], ["revoked"])

    def test_a_logout_telegram_never_finishes_is_reported_failed_after_the_timeout(self):
        session, _ = signed_in()
        session.REVOKE_TIMEOUT = 0.05
        out: list[dict] = []
        with mock.patch.object(shuttle_ipc, "send", side_effect=out.append):
            session.revoke()
            session._on_logout_reply({"@type": "ok"})
            session._on_auth({"@type": "authorizationStateLoggingOut"})
            deadline = time.monotonic() + 5
            while not self.replies(out) and time.monotonic() < deadline:
                time.sleep(0.01)
            session._on_auth({"@type": "authorizationStateClosed"})
        [reply] = self.replies(out)
        self.assertEqual(reply["status"], "failed")
        self.assertIn("Active Sessions", reply["message"])

    def test_a_logout_with_no_answer_at_all_is_reported_failed(self):
        session, _ = signed_in()
        session.REVOKE_TIMEOUT = 0.05
        out: list[dict] = []
        with mock.patch.object(shuttle_ipc, "send", side_effect=out.append):
            session.revoke()
            deadline = time.monotonic() + 5
            while not self.replies(out) and time.monotonic() < deadline:
                time.sleep(0.01)
        self.assertEqual([m["status"] for m in self.replies(out)], ["failed"])

    def test_a_refusal_after_the_login_closed_does_not_add_a_second_reply(self):
        session, _ = signed_in()
        out: list[dict] = []
        with mock.patch.object(shuttle_ipc, "send", side_effect=out.append):
            session.revoke()
            session._on_logout_reply({"@type": "ok"})
            session._on_auth({"@type": "authorizationStateClosed"})
            session._on_logout_reply({"@type": "error", "message": "late"})
        self.assertEqual([m["status"] for m in self.replies(out)], ["revoked"])

    def test_a_local_close_before_logout_was_answered_is_not_reported_revoked(self):
        session, _ = signed_in()
        out: list[dict] = []
        with mock.patch.object(shuttle_ipc, "send", side_effect=out.append):
            session.revoke()
            session._on_auth({"@type": "authorizationStateClosed"})
        [reply] = self.replies(out)
        self.assertEqual(reply["status"], "failed")
        self.assertIn("Active Sessions", reply["message"])

    def test_a_close_while_the_other_sessions_request_is_pending_is_not_revoked(self):
        session, td = signed_in()
        out: list[dict] = []
        with mock.patch.object(shuttle_ipc, "send", side_effect=out.append):
            session.revoke(terminate_other_sessions=True)
            session._on_auth({"@type": "authorizationStateClosed"})
        self.assertEqual([r["@type"] for r in td.sent], ["terminateAllOtherSessions"])
        self.assertEqual([m["status"] for m in self.replies(out)], ["failed"])

    def test_other_sessions_go_first_and_only_when_asked(self):
        session, td = signed_in()
        with mock.patch.object(shuttle_ipc, "send", side_effect=lambda m: None):
            session.revoke(terminate_other_sessions=True)
            self.assertEqual(
                [r["@type"] for r in td.sent], ["terminateAllOtherSessions"]
            )
            self.assertNotIn("logOut", [r["@type"] for r in td.sent])
            session._on_revoke_other({"@type": "ok"})
        self.assertEqual([r["@type"] for r in td.sent], ["terminateAllOtherSessions", "logOut"])

    def test_a_refused_logout_is_reported_as_failed(self):
        session, _ = signed_in()
        out: list[dict] = []
        with mock.patch.object(shuttle_ipc, "send", side_effect=out.append):
            session.revoke()
            session._on_logout_reply({"@type": "error", "message": "FLOOD_WAIT"})
        reply = [m for m in out if m.get("type") == "session_revoked"][0]
        self.assertEqual(reply["status"], "failed")
        self.assertIn("FLOOD_WAIT", reply["message"])

    def test_a_session_that_never_logged_in_has_nothing_to_end(self):
        session, td = make_session({})
        out: list[dict] = []
        with mock.patch.object(shuttle_ipc, "send", side_effect=out.append):
            session.revoke()
        self.assertEqual(td.sent, [])
        self.assertEqual([m["status"] for m in out if m.get("type") == "session_revoked"], ["failed"])


class SessionEndedAlertTests(unittest.TestCase):
    def test_a_login_that_ends_is_reported_once(self):
        session, _ = signed_in()
        out: list[dict] = []
        with mock.patch.object(shuttle_ipc, "send", side_effect=out.append):
            session._on_auth({"@type": "authorizationStateClosed"})
            session._on_auth({"@type": "authorizationStateClosed"})
        alerts = [m for m in out if m.get("event") == "account.session.alert"]
        self.assertEqual(len(alerts), 1, out)
        self.assertEqual(alerts[0]["payload"]["kind"], "telegram_session_ended")
        self.assertIn("Active Sessions", alerts[0]["payload"]["message"])

    def test_our_own_logout_never_warns_about_itself(self):
        session, _ = signed_in()
        session._revoking = True
        out: list[dict] = []
        with mock.patch.object(shuttle_ipc, "send", side_effect=out.append):
            session._on_auth({"@type": "authorizationStateClosed"})
        self.assertEqual([m for m in out if m.get("event") == "account.session.alert"], [])

    def test_a_login_that_never_reached_ready_is_not_an_alert(self):
        session, _ = make_session({})
        out: list[dict] = []
        with mock.patch.object(shuttle_ipc, "send", side_effect=out.append):
            session._on_auth({"@type": "authorizationStateWaitPhoneNumber"})
        self.assertEqual([m for m in out if m.get("event") == "account.session.alert"], [])


# The engine's own shapes, with the fields the connector reads. A namedtuple stands in for the
# pybind11 classes so a test can look at what the connector passed without a media engine.
MEDIA_DESCRIPTION = namedtuple("MediaDescription", "microphone speaker camera screen")
AUDIO_DESCRIPTION = namedtuple(
    "AudioDescription", "media_source sample_rate channel_count input keep_open"
)
VIDEO_DESCRIPTION = namedtuple("VideoDescription", "media_source width height fps input keep_open")
RTC_SERVER = namedtuple(
    "RTCServer", "id ipv4 ipv6 port username password turn stun tcp peer_tag"
)

MIC_METADATA = '{"is_microphone":true,"id":"mic-1"}'
SPEAKER_METADATA = '{"is_microphone":false,"id":"speaker-1"}'


class _ConnectionState:
    def __init__(self, name: str):
        self.name = name

    def __repr__(self) -> str:
        return self.name


CONNECTED = _ConnectionState("CONNECTED")
FAILED = _ConnectionState("FAILED")


class FakeCallApi:
    """One ntgcalls engine: records every step the connector asks for."""

    def __init__(self) -> None:
        self.steps: list[tuple] = []
        self.signaling = None
        self.connection = None

    def create_p2p_call(self, user_id):
        self.steps.append(("create_p2p_call", user_id))

    def set_stream_sources(self, user_id, mode, media):
        self.steps.append(("set_stream_sources", user_id, mode, media))

    def skip_exchange(self, user_id, key, outgoing):
        self.steps.append(("skip_exchange", user_id, key, outgoing))

    def connect_p2p(self, user_id, servers, versions, allowed, custom):
        self.steps.append(("connect_p2p", user_id, servers, versions, allowed, custom))

    def send_signaling_data(self, user_id, data):
        self.steps.append(("send_signaling_data", user_id, data))

    def mute(self, user_id):
        self.steps.append(("mute", user_id))

    def unmute(self, user_id):
        self.steps.append(("unmute", user_id))

    def stop(self, user_id):
        self.steps.append(("stop", user_id))

    def on_signaling_data(self, callback):
        self.signaling = callback

    def on_connection_change(self, callback):
        self.connection = callback

    def names(self) -> list[str]:
        return [step[0] for step in self.steps]


class FakeEngine:
    """The shape of the ntgcalls module the connector imports, with real device facts."""

    def __init__(self) -> None:
        self.api = FakeCallApi()

    def module(self):
        return SimpleNamespace(
            NTgCalls=FakeNtgCalls(self.api),
            MediaSource=SimpleNamespace(DEVICE="device", EXTERNAL="external"),
            StreamMode=SimpleNamespace(CAPTURE="capture", PLAYBACK="playback"),
            MediaDescription=MEDIA_DESCRIPTION,
            AudioDescription=AUDIO_DESCRIPTION,
            VideoDescription=VIDEO_DESCRIPTION,
            RTCServer=RTC_SERVER,
        )


class FakeNtgCalls:
    """`ntgcalls.NTgCalls`: the engine factory and the static facts about this build."""

    def __init__(self, api: FakeCallApi) -> None:
        self._api = api

    def __call__(self) -> FakeCallApi:
        return self._api

    def get_protocol(self):
        return SimpleNamespace(library_versions=["13.0.0"], min_layer=92, max_layer=92)

    def get_media_devices(self):
        return SimpleNamespace(
            microphone=[SimpleNamespace(metadata=MIC_METADATA)],
            speaker=[SimpleNamespace(metadata=SPEAKER_METADATA)],
        )


def pending() -> dict:
    return {"@type": "callStatePending", "is_created": True, "is_received": False}


def ready(servers=None, custom_parameters="") -> dict:
    if servers is None:
        servers = [
            {
                "@type": "callServer",
                "id": 1,
                "ip_address": "1.2.3.4",
                "ipv6_address": "",
                "port": 443,
                "type": {
                    "@type": "callServerTypeTelegramReflector",
                    "peer_tag": base64.b64encode(b"\xaa\xbb").decode(),
                    "is_tcp": True,
                },
            }
        ]
    return {
        "@type": "callStateReady",
        "protocol": {"@type": "callProtocol", "library_versions": ["13.0.0"]},
        "servers": servers,
        "config": "{}",
        "encryption_key": base64.b64encode(b"\x01" * 256).decode(),
        "emojis": ["A", "B", "C", "D"],
        "allow_p2p": True,
        "is_group_call_supported": True,
        "custom_parameters": custom_parameters,
    }


def update_call(call_id: int, user_id: int, state: dict, outgoing: bool = False, video: bool = False) -> dict:
    return {
        "@type": "updateCall",
        "call": {
            "id": call_id,
            "user_id": user_id,
            "is_outgoing": outgoing,
            "is_video": video,
            "state": state,
        },
    }


class CallTests(unittest.TestCase):
    def setUp(self):
        self.session, self.td = make_session({})
        self.session.ready = True
        self.session._user_names[42] = "Ana"
        self.engine = FakeEngine()
        self.out: list[dict] = []
        for patcher in (
            mock.patch.object(tg, "find_ntgcalls", return_value=self.engine.module()),
            mock.patch.object(shuttle_ipc, "send", side_effect=self.capture),
        ):
            patcher.start()
            self.addCleanup(patcher.stop)
        self.addCleanup(self.session._calls.shutdown)

    def capture(self, message: dict) -> None:
        self.out.append(message)

    def feed(self, event: dict) -> None:
        self.session._handle(event)

    def drain(self) -> None:
        with self.session._lock:
            self.session._drain_calls()

    def events(self, kind: str) -> list[dict]:
        return [m["payload"] for m in self.out if m.get("event") == kind]

    def last(self, kind: str) -> dict | None:
        found = self.events(kind)
        return found[-1] if found else None

    def sent(self, kind: str) -> list[dict]:
        return [r for r in self.td.sent if r.get("@type") == kind]

    def ring_out(self, call_id: int = 7, user_id: int = 42) -> None:
        self.session.start_call(str(user_id), "audio")
        self.feed(update_call(call_id, user_id, pending(), outgoing=True))

    def connect(self) -> None:
        self.ring_out()
        self.feed(update_call(7, 42, ready(), outgoing=True))
        self.engine.api.connection(42, SimpleNamespace(state=CONNECTED))
        self.drain()

    def wait_for(self, found, seconds: float = 3.0):
        deadline = time.monotonic() + seconds
        while time.monotonic() < deadline:
            self.drain()
            value = found()
            if value is not None:
                return value
            time.sleep(0.01)
        return found()

    # ---------------------------------------------------------------- outbound

    def test_an_outbound_call_rings_with_the_id_telegram_gave_it(self):
        self.session.start_call("42", "audio")
        create = self.sent("createCall")[0]
        self.assertEqual(create["user_id"], 42)
        self.assertTrue(create["protocol"]["udp_p2p"])
        self.assertTrue(create["protocol"]["udp_reflector"])
        self.assertEqual(create["protocol"]["library_versions"], ["13.0.0"])
        self.assertEqual(self.events("call.ringing"), [], "no id to name the call with yet")
        self.session.start_call("42", "audio")  # still placing: not a second call
        self.assertEqual(len(self.sent("createCall")), 1)

        self.feed(update_call(7, 42, pending(), outgoing=True))
        ringing = self.last("call.ringing")
        self.assertEqual(
            (ringing["call_id"], ringing["conversation_id"], ringing["direction"]),
            ("7", "42", "outbound"),
        )
        self.assertEqual((ringing["mode"], ringing["status"]), ("audio", "ringing"))
        self.assertEqual(ringing["remote_name"], "Ana")
        self.assertEqual(ringing["remote_id"], "42")

    def test_an_answered_call_opens_the_microphone_and_plays_the_speaker(self):
        self.ring_out()
        self.feed(update_call(7, 42, {"@type": "callStateExchangingKeys"}, outgoing=True))
        self.feed(update_call(7, 42, ready(), outgoing=True))

        api = self.engine.api
        self.assertEqual(
            api.names(),
            [
                "create_p2p_call",
                "set_stream_sources",
                "set_stream_sources",
                "skip_exchange",
                "connect_p2p",
            ],
        )
        self.assertEqual(api.steps[0], ("create_p2p_call", 42))
        capture, played = api.steps[1], api.steps[2]
        self.assertEqual((capture[1], capture[2]), (42, "capture"))
        self.assertEqual(capture[3].microphone.input, MIC_METADATA)
        # Incoming audio is keyed to the microphone slot, fed with the speaker's own metadata.
        self.assertEqual((played[1], played[2]), (42, "playback"))
        self.assertEqual(played[3].microphone.input, SPEAKER_METADATA)
        self.assertEqual(played[3].microphone.media_source, "device")
        self.assertIsNone(played[3].camera, "audio only")

        key = api.steps[3]
        self.assertEqual((key[1], key[2], key[3]), (42, b"\x01" * 256, True))
        connect = api.steps[4]
        self.assertEqual(connect[3], ["13.0.0"])
        self.assertEqual(connect[4], True)
        server = connect[2][0]
        self.assertEqual((server.ipv4, server.port, server.tcp, server.peer_tag), ("1.2.3.4", 443, True, b"\xaa\xbb"))

        self.engine.api.connection(42, SimpleNamespace(state=CONNECTED))
        self.drain()
        connected = self.last("call.connected")
        self.assertEqual((connected["call_id"], connected["status"]), ("7", "connected"))

    def test_a_video_call_is_refused_until_video_is_ready(self):
        self.session.start_call("42", "video")
        self.assertEqual(self.last("call.error")["message"], tg.NO_VIDEO)
        self.assertEqual(self.sent("createCall"), [])

    # ----------------------------------------------------------------- inbound

    def test_an_incoming_call_rings_and_answering_it_accepts_it_on_telegram(self):
        self.feed(update_call(9, 42, pending()))
        ringing = self.last("call.ringing")
        self.assertEqual(
            (ringing["call_id"], ringing["direction"], ringing["status"]), ("9", "inbound", "ringing")
        )

        self.session.accept_call("9")
        accept = self.sent("acceptCall")[0]
        self.assertEqual(accept["call_id"], 9)
        self.assertEqual(accept["protocol"]["library_versions"], ["13.0.0"])

        self.feed(update_call(9, 42, ready()))
        self.assertEqual(self.engine.api.steps[3], ("skip_exchange", 42, b"\x01" * 256, False))

    def test_rejecting_an_incoming_call_discards_it_on_telegram(self):
        self.feed(update_call(9, 42, pending()))
        self.session.reject_call("9")
        discard = self.sent("discardCall")[0]
        self.assertEqual((discard["call_id"], discard["is_disconnected"]), (9, False))
        ended = self.last("call.ended")
        self.assertEqual((ended["call_id"], ended["status"]), ("9", "rejected"))
        self.assertEqual(self.engine.api.steps, [], "no media was ever opened")

    def test_an_incoming_video_call_can_be_answered_without_video(self):
        self.feed(update_call(9, 42, pending(), video=True))
        self.assertEqual(self.last("call.ringing")["mode"], "video")
        self.session.accept_call("9")
        self.feed(update_call(9, 42, ready(), video=True))
        capture = self.engine.api.steps[1]
        self.assertEqual(capture[2], "capture")
        self.assertIsNone(capture[3].camera)

    # ------------------------------------------------------------- ending

    def test_the_other_side_hanging_up_ends_the_call(self):
        self.connect()
        self.feed(
            update_call(
                7,
                42,
                {"@type": "callStateDiscarded", "reason": {"@type": "callDiscardReasonHungUp"}},
                outgoing=True,
            )
        )
        ended = self.last("call.ended")
        self.assertEqual((ended["call_id"], ended["status"]), ("7", "ended"))
        self.assertEqual(self.engine.api.steps[-1], ("stop", 42))

    def test_a_call_nobody_answers_ends_after_the_ring_timeout(self):
        with mock.patch.object(tg, "CALL_RING_TIMEOUT", 0.05):
            self.feed(update_call(9, 42, pending()))
            ended = self.wait_for(lambda: self.last("call.ended"))
        self.assertEqual(ended["status"], "missed")
        self.assertEqual(self.sent("discardCall")[0]["is_disconnected"], False)

    def test_a_second_incoming_call_is_declined_while_one_is_ringing(self):
        self.feed(update_call(9, 42, pending()))
        self.feed(update_call(10, 43, pending()))
        declined = self.sent("discardCall")
        self.assertEqual([(d["call_id"], d["is_disconnected"]) for d in declined], [(10, False)])
        self.assertEqual([e["call_id"] for e in self.events("call.ringing")], ["9"])
        self.assertEqual(self.last("call.ended"), None, "the ringing call is untouched")

    def test_hanging_up_during_the_key_exchange_ends_the_call(self):
        self.ring_out()
        self.feed(update_call(7, 42, {"@type": "callStateExchangingKeys"}, outgoing=True))
        self.session.hangup_call("7")
        self.assertEqual(self.sent("discardCall")[0]["is_disconnected"], True)
        self.assertEqual(self.last("call.ended")["status"], "ended")
        self.assertEqual(self.engine.api.steps, [])

    def test_a_call_that_cannot_connect_is_reported_and_discarded(self):
        self.ring_out()
        self.feed(update_call(7, 42, ready(), outgoing=True))
        self.engine.api.connection(42, SimpleNamespace(state=FAILED))
        self.drain()
        self.assertIn("could not connect", self.last("call.error")["message"])
        self.assertTrue(self.sent("discardCall"))
        self.assertEqual(self.engine.api.steps[-1], ("stop", 42))

    def test_hanging_up_with_the_core_id_ends_the_one_live_call(self):
        self.ring_out()
        self.session.hangup_call("0f1e2d3c-4b5a-6978-8796-a5b4c3d2e1f0")
        self.assertEqual(self.sent("discardCall")[0]["call_id"], 7)

    def test_hanging_up_before_telegram_names_the_call_still_ends_it(self):
        self.session.start_call("42", "audio")
        self.session.hangup_call("anything")
        self.feed(update_call(7, 42, pending(), outgoing=True))
        self.assertEqual(self.sent("discardCall")[0]["call_id"], 7)
        self.assertEqual(self.events("call.ringing"), [])

    def test_a_connected_call_is_stopped_when_the_connector_shuts_down(self):
        self.connect()
        self.session._calls.shutdown()
        self.assertIn(("stop", 42), self.engine.api.steps)
        self.assertEqual(self.sent("discardCall")[-1]["is_disconnected"], True)
        self.assertFalse(self.session._calls.live())
        self.assertIsNone(self.session._calls._media)

    # -------------------------------------------------------------- signaling

    def test_call_signaling_goes_to_telegram_and_back(self):
        self.connect()
        self.engine.api.signaling(42, b"\x10\x20")
        self.drain()
        to_telegram = self.sent("sendCallSignalingData")[0]
        self.assertEqual(to_telegram["call_id"], 7)
        self.assertEqual(to_telegram["data"], base64.b64encode(b"\x10\x20").decode())

        self.feed(
            {
                "@type": "updateNewCallSignalingData",
                "call_id": 7,
                "data": base64.b64encode(b"\x30\x40").decode(),
            }
        )
        self.assertEqual(self.engine.api.steps[-1], ("send_signaling_data", 42, b"\x30\x40"))

    def test_muting_a_connected_call_mutes_the_microphone(self):
        self.connect()
        self.session.set_call_muted("7", True)
        self.session.set_call_muted("7", False)
        self.assertEqual(
            [step for step in self.engine.api.steps if step[0] in ("mute", "unmute")],
            [("mute", 42), ("unmute", 42)],
        )

    # ------------------------------------------------------- no media engine

    def test_a_call_without_the_media_engine_says_when(self):
        with mock.patch.object(tg, "find_ntgcalls", return_value=None):
            self.session.start_call("42", "audio")
            self.assertEqual(self.last("call.error")["message"], tg.NO_MEDIA_ENGINE)
            self.assertEqual(self.sent("createCall"), [])

            # An incoming call is declined, not left ringing for an answer that cannot work.
            self.feed(update_call(9, 42, pending()))
            self.assertEqual(self.sent("discardCall")[0]["call_id"], 9)
            self.assertEqual(self.last("call.error")["call_id"], "9")
            self.assertEqual(self.events("call.ringing"), [])


class SendTests(unittest.TestCase):
    def setUp(self) -> None:
        self.session, self.td = make_session({})
        self.session.ready = True
        self.out: list[dict] = []
        for patch in (
            mock.patch.object(shuttle_ipc, "send", side_effect=self.out.append),
            mock.patch.object(tg, "send", side_effect=self.out.append),
        ):
            patch.start()
            self.addCleanup(patch.stop)
        self.addCleanup(shutil.rmtree, self.session.dir / "outbox", True)

    def picture(self, **more) -> dict:
        data = base64.b64encode(b"pixels").decode()
        return {"conversation_id": "7", "kind": "image", "filename": "a.png", "data_base64": data, "request_id": "r1", **more}

    def answer(self, reply: dict, at: int = -1) -> None:
        """What TDLib says to the request it was sent."""
        self.session._handle({**reply, "@extra": self.td.sent[at]["@extra"]})

    def finish(self, old: int, new: int) -> None:
        event = {"@type": "updateMessageSendSucceeded", "old_message_id": old, "message": {"id": new, "chat_id": 7}}
        self.session._handle(event)

    def staged(self) -> list[Path]:
        return [p for p in (self.session.dir / "outbox").rglob("*") if p.is_file()]

    def test_text_is_confirmed_only_with_its_final_id(self):
        self.session.send_text({"conversation_id": "7", "text": "hello", "request_id": "r1", "reply_to_id": "55"})
        self.assertEqual(self.td.sent[0]["reply_to"]["message_id"], 55)
        self.answer({"@type": "message", "id": 100})
        self.assertEqual(self.out, [])
        self.finish(100, 101)
        self.assertEqual((self.out[0]["type"], self.out[0]["request_id"], self.out[0]["message_id"]), ("ok", "r1", "101"))

    def test_the_verdict_may_come_before_the_reply(self):
        self.session.send_text({"conversation_id": "7", "text": "a", "request_id": "r1"})
        self.finish(100, 101)
        self.answer({"@type": "message", "id": 100})
        self.assertEqual([m["message_id"] for m in self.out], ["101"])

    def test_a_picture_is_uploaded_from_a_copy_that_goes_away_afterwards(self):
        self.session.send_attachment(self.picture(caption="xem"))
        content = self.td.sent[0]["input_message_content"]
        self.assertEqual((content["@type"], content["caption"]["text"]), ("inputMessagePhoto", "xem"))
        self.assertEqual(self.staged()[0].read_bytes(), b"pixels")
        self.answer({"@type": "message", "id": 100})
        self.assertEqual(len(self.staged()), 1)
        self.finish(100, 101)
        self.assertEqual(self.staged(), [])

    def test_the_other_tdlib_spelling_is_tried_once(self):
        self.session.send_attachment(self.picture())
        self.answer({"@type": "error", "code": 400, "message": "bad"})
        self.assertEqual(self.out, [])
        self.assertEqual(self.td.sent[1]["input_message_content"]["photo"]["@type"], "inputFileLocal")
        self.answer({"@type": "error", "code": 400, "message": "bad"})
        self.assertEqual(len(self.td.sent), 2)
        self.assertEqual([(m["type"], m["request_id"], m["message"]) for m in self.out], [("error", "r1", "bad")])
        self.assertEqual(self.staged(), [])

    def test_several_pictures_each_get_their_own_answer(self):
        for n in range(3):
            self.session.send_attachment(self.picture(request_id=f"r{n}"))
            self.answer({"@type": "message", "id": 100 + n})
        for n in (2, 0, 1):
            self.finish(100 + n, 200 + n)
        self.assertEqual([(m["request_id"], m["message_id"]) for m in self.out], [("r2", "202"), ("r0", "200"), ("r1", "201")])

    def test_a_file_name_stays_inside_the_outbox(self):
        self.session.send_attachment(self.picture(filename="../../evil.png"))
        self.assertEqual(self.staged()[0].name, "evil.png")

    def test_a_failed_send_gives_the_reason(self):
        self.session.send_text({"conversation_id": "7", "text": "a", "request_id": "r1"})
        self.answer({"@type": "message", "id": 100})
        self.session._handle(
            {"@type": "updateMessageSendFailed", "old_message_id": 100, "message": {"id": 1}, "error": {"message": "CHAT_WRITE_FORBIDDEN"}}
        )
        self.assertEqual((self.out[0]["type"], self.out[0]["message"]), ("error", "CHAT_WRITE_FORBIDDEN"))

    def test_nothing_is_sent_or_kept_while_logged_out(self):
        self.session.ready = False
        self.session.send_attachment(self.picture())
        self.assertEqual((self.td.sent, self.staged()), ([], []))
        self.assertEqual(self.out[0]["request_id"], "r1")

    def test_only_old_leftovers_are_removed_at_start(self):
        root = self.session.dir / "outbox"
        for name, age in (("old", 2 * tg.OUTBOX_KEEP_SECONDS), ("new", 0)):
            (root / name).mkdir(parents=True)
            os.utime(root / name, (time.time() - age,) * 2)
        self.session._clean_outbox()
        self.assertEqual([p.name for p in root.iterdir()], ["new"])


class GroupSenderPictureTests(unittest.TestCase):
    def test_a_group_members_picture_is_asked_for_once(self):
        session, _ = make_session({})
        session._user_photo[5] = {"id": 9}
        session._chat_facts = {7: {"conversation_type": "group"}, 5: {"conversation_type": "direct"}}
        with mock.patch.object(session, "_want_avatar") as want:
            paths = {session._sender_avatar(7, {"user_id": 5}) for _ in range(3)}
            self.assertEqual(paths, {str(session._sender_avatar_path(5))})
            want.assert_called_once_with("sender:5", {"id": 9})
            self.assertIsNone(session._sender_avatar(5, {"user_id": 5}))
            self.assertIsNone(session._sender_avatar(7, {"user_id": 6}))


if __name__ == "__main__":
    unittest.main()
