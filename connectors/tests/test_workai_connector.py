"""Unit tests for the WorkAI connector (stdlib only). Nothing here reaches the network."""

from __future__ import annotations

import atexit
import base64
import importlib.util
import json
import os
import shutil
import socket
import struct
import sys
import tempfile
import threading
import time
import unittest
import urllib.parse
from pathlib import Path
from unittest import mock

_TEST_DATA = tempfile.mkdtemp(prefix="shuttle-workai-tests-")
os.environ["SHUTTLE_DATA_DIR"] = _TEST_DATA
os.environ["SHUTTLE_FILES_ROOT"] = str(Path(_TEST_DATA) / "files")
atexit.register(shutil.rmtree, _TEST_DATA, ignore_errors=True)

CONNECTORS = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(CONNECTORS))

_spec = importlib.util.spec_from_file_location("workai_connector", CONNECTORS / "workai-connector.py")
wa = importlib.util.module_from_spec(_spec)
sys.modules[_spec.name] = wa
_spec.loader.exec_module(wa)

import shuttle_ipc  # noqa: E402

ME, AN = "u-me", "u-an"
WHEN = "2026-12-29T03:00:00Z"


def jwt(**claims) -> str:
    return f"h.{wa.b64url(json.dumps(claims).encode())}.s"


def text(seq: int, body: str, sender: str = AN, **more) -> dict:
    return {"seq": seq, "kind": "text", "body": body, "senderId": sender, "senderName": "An", "createdAt": WHEN, **more}


class FakeServer:
    """Answers the connector's HTTP calls from memory."""

    def __init__(self) -> None:
        self.calls: list[tuple[str, str, object, dict]] = []
        self.convs: list[dict] = []
        self.details: dict[str, dict] = {}
        self.messages: dict[str, list[dict]] = {}
        self.access = jwt(user_id=ME, exp=time.time() + 3600)
        self.refresh_status = 200
        self.fail: dict[str, int] = {}

    def http(self, method, url, headers, body=None, timeout=60):
        parts = urllib.parse.urlsplit(url)
        query = dict(urllib.parse.parse_qsl(parts.query))
        self.calls.append((method, url, body, headers))
        if url == wa.REFRESH_URL:
            if self.refresh_status != 200:
                return self.refresh_status, b"{}"
            return self.reply({"accessToken": self.access, "refreshToken": "r2"})
        if url == wa.TOKEN_URL:
            return 200, json.dumps({"access_token": self.access, "refresh_token": "r1", "expires_in": 3600}).encode()
        path = parts.path.split("/work-core/api/v1.0/", 1)[-1]
        if headers.get("Authorization") != f"Bearer {self.access}":
            return 401, b"{}"
        if path in self.fail:
            return self.fail[path], json.dumps({"data": {"message": "refused here"}}).encode()
        bits = path.split("/")
        if path == "me":
            return self.reply({"id": ME, "fullName": "Myself"})
        if path == "directory/lookup":
            return self.reply([{"id": i, "avatarUrl": f"avatars/{i}"} for i in query["ids"].split(",")])
        if bits[0] == "avatars" or "files" in bits[2:]:
            return 200, b"\x89PNG data"
        if path == "files":
            return self.reply({"id": f"f{len(self.calls)}"})
        if path == "im/conversations":
            return self.reply(self.convs)
        if len(bits) == 3:
            return self.reply(self.details.get(bits[2], {"id": bits[2]}))
        if bits[3] == "messages" and method == "GET":
            rows = self.messages.get(bits[2], [])
            if "after" in query:
                rows = [m for m in rows if m["seq"] > int(query["after"])][: int(query["limit"])]
            elif "before" in query:
                rows = [m for m in rows if m["seq"] < int(query["before"])][-int(query["limit"]) :]
            else:
                rows = rows[-int(query["limit"]) :]
            return self.reply(rows)
        if bits[3] == "messages":
            return self.reply({"seq": 77})
        return self.reply(None)

    @staticmethod
    def reply(data):
        return 200, json.dumps({"data": data}).encode()

    def bodies(self, method: str, ending: str) -> list:
        return [b for m, u, b, _ in self.calls if m == method and urllib.parse.urlsplit(u).path.endswith(ending)]


class Case(unittest.TestCase):
    def setUp(self) -> None:
        self.server, self.out = FakeServer(), []
        for patch in (
            mock.patch.object(wa, "http", side_effect=self.server.http),
            mock.patch.object(shuttle_ipc, "send", side_effect=self.out.append),
            mock.patch.object(wa, "send", side_effect=self.out.append),
        ):
            patch.start()
            self.addCleanup(patch.stop)
        self.account = f"acc-{self.id().rsplit('.', 1)[-1]}"

    def session(self, connected: bool = True) -> "wa.WorkAISession":
        session = wa.WorkAISession(self.account, {})
        self.addCleanup(session.shutdown)
        # Jobs run in place, so a test sees their result at once.
        for name in ("_outbox", "_sync", "_media"):
            getattr(session, name).stop()
            setattr(session, name, mock.Mock(put=lambda job: job()))
        session._listen = lambda: None
        if connected:
            session.api = wa.Api(wa.make_tokens(self.server.access, "r1"), lambda t: None)
            session.me = ME
        return session

    def events(self, *names: str) -> list[dict]:
        return [m["payload"] for m in self.out if m.get("type") == "event" and m["event"] in names]

    def bodies_stored(self) -> list[str]:
        return [p["message"]["text"] for p in self.events("message.received", "message.sent")]


class PartsTests(unittest.TestCase):
    def test_a_message_with_pictures_becomes_one_row_per_picture(self):
        files = [
            {"id": "a", "fileName": "1.png", "mimeType": "image/png", "size": 9},
            {"id": "b", "fileName": "2.JPG"},
            {"id": "c", "fileName": "x.pdf", "mimeType": "application/pdf"},
        ]
        rows = wa.message_parts(text(5, "have a look", files=files), ME)
        self.assertEqual([r["id"] for r in rows], ["5", "5.1", "5.2"])
        self.assertEqual([r["media_type"] for r in rows], ["image", "image", "document"])
        self.assertEqual([r["text"] for r in rows], ["have a look", "[image]", "[document]"])
        self.assertEqual([wa.split_part_id(r["id"]) for r in rows], [(5, 0), (5, 1), (5, 2)])

    def test_who_wrote_it(self):
        mine, theirs = wa.message_parts(text(1, "a", ME), ME)[0], wa.message_parts(text(2, "b"), ME)[0]
        self.assertEqual((mine["from_me"], theirs["from_me"], theirs["sender_name"]), (True, False, "An"))
        robot = wa.message_parts(text(3, "c", ME, kind="agent", senderName=None), ME)[0]
        self.assertEqual((robot["from_me"], robot["sender_id"]), (False, "__agent"))

    def test_nothing_is_stored_for_recalled_system_empty_or_undated_messages(self):
        for more in ({"recalledAt": WHEN}, {"kind": "system"}, {"body": " "}, {"createdAt": None}):
            self.assertEqual(wa.message_parts({**text(1, "x"), **more}, ME), [], more)

    def test_a_reply_names_the_message_it_answers(self):
        row = wa.message_parts(text(9, "yes", reply={"seq": 4, "senderName": "Ben", "body": "coming?"}), ME)[0]
        self.assertEqual(row["reply_to"], {"remote_id": "4", "sender_name": "Ben", "snippet": "coming?"})

    def test_a_file_name_cannot_break_out_of_the_upload_form(self):
        body, _ = wa.multipart('a"\r\nX-Bad: 1.png', "image/png\r\nX: y", b"raw")
        self.assertNotIn(b"\r\nX-Bad", body)
        self.assertNotIn(b"\r\nX: y", body)


class LoginTests(Case):
    def ask(self):
        session = self.session(connected=False)
        session.start()
        auth = [m for m in self.out if m.get("type") == "auth_required"]
        self.assertEqual((len(auth), auth[0]["method"], auth[0]["account_id"]), (1, "web_login", self.account))
        return session, dict(urllib.parse.parse_qsl(urllib.parse.urlsplit(auth[0]["url"]).query))

    def test_login_exchanges_the_code_with_the_matching_verifier(self):
        session, asked = self.ask()
        self.assertEqual(asked["redirectURI"], wa.REDIRECT_URI)
        session.submit({"callback_url": f"{wa.REDIRECT_URI}?code=c1&state={asked['state']}"})
        form = dict(urllib.parse.parse_qsl(self.server.bodies("POST", "/oauth2/token")[0].decode()))
        challenge = wa.b64url(wa.hashlib.sha256(form["code_verifier"].encode()).digest())
        self.assertEqual((form["code"], challenge), ("c1", asked["code_challenge"]))
        self.assertIn("connected", [m.get("status") for m in self.out if m.get("type") == "status"])
        saved = [m for m in self.out if m.get("type") == "session_save"][0]
        self.assertEqual(json.loads(base64.b64decode(saved["data_base64"]))["refresh"], "r1")

    def test_a_wrong_state_or_a_closed_window_is_not_a_login(self):
        for answer in (f"{wa.REDIRECT_URI}?code=c1&state=other", ""):
            session, _ = self.ask()
            session.submit({"callback_url": answer})
            self.assertEqual(self.server.calls, [])
            self.assertEqual(self.out[-1]["type"], "error")
            self.out.clear()

    def test_an_expiring_token_is_refreshed_and_saved(self):
        saved = []
        api = wa.Api({"access": "old", "refresh": "r1", "expires_at": time.time() + 5}, saved.append)
        self.assertEqual(api.call("GET", "me")["id"], ME)
        self.assertEqual((saved[0]["access"], saved[0]["refresh"]), (self.server.access, "r2"))

    def test_a_refused_refresh_ends_the_login_and_the_next_start_asks_again(self):
        self.server.refresh_status = 401
        session = self.session(connected=False)
        session._saved = {"access": "old", "refresh": "dead", "expires_at": 0}
        session.start()
        saved = [m for m in self.out if m.get("type") == "session_save"][-1]
        self.assertEqual([m["message"] for m in self.out if m.get("type") == "error"], [wa.EXPIRED])
        self.out.clear()
        again = wa.WorkAISession(self.account, {"session_blob": saved["data_base64"]})
        self.addCleanup(again.shutdown)
        again.start()
        self.assertEqual(self.out[0]["type"], "auth_required")


class SyncTests(Case):
    def setUp(self) -> None:
        super().setUp()
        self.server.convs = [
            {"id": "g1", "name": "Project", "kind": "group", "lastSeq": 2, "lastMessageAt": WHEN, "unread": 0},
        ]
        self.server.messages["g1"] = [text(1, "one"), text(2, "two", ME)]

    def test_the_first_sync_stores_chats_messages_and_the_senders_picture(self):
        self.session()._sync_all()
        chat = self.events("conversation.updated")[0]
        self.assertEqual((chat["remote_id"], chat["conversation_type"]), ("g1", "group"))
        self.assertEqual(self.bodies_stored(), ["one", "two"])
        received = self.events("message.received")[0]
        self.assertTrue(received["history"])
        self.assertEqual(Path(received["message"]["sender_avatar_path"]).read_bytes(), b"\x89PNG data")
        self.assertEqual(self.events("chat.read")[0]["remote_id"], "g1")

    def test_a_chat_muted_on_workai_is_told_when_it_changes(self):
        told = lambda: [p["muted"] for p in self.events("chat.muted")]
        self.session()._sync_all()
        self.assertEqual(told(), [])
        for muted in (False, True, True, False):
            self.server.convs[0]["isMuted"] = muted
            self.session()._poll()
        self.assertEqual(told(), [True, False])

    def test_a_restart_only_reads_what_is_new(self):
        self.session()._sync_all()
        self.out.clear()
        self.server.messages["g1"].append(text(3, "ba"))
        self.server.convs[0]["lastSeq"] = 3
        self.session()._sync_all()
        self.assertEqual(self.bodies_stored(), ["ba"])

    def test_a_chat_that_restricts_saving_is_listed_but_never_stored(self):
        self.server.details["g1"] = {"id": "g1", "protected": True}
        session = self.session()
        session._sync_all()
        session.sync_chat("g1")
        self.server.convs[0]["lastSeq"] = 3
        session._poll()
        self.assertEqual(self.bodies_stored(), [])
        self.assertEqual(self.events("conversation.updated")[-1]["preview"], wa.PROTECTED_PREVIEW)
        self.assertEqual(self.server.bodies("GET", "/messages"), [])

    def test_when_the_restriction_cannot_be_read_nothing_is_stored(self):
        self.server.fail["im/conversations/g1"] = 500
        self.session()._sync_all()
        self.assertEqual(self.bodies_stored(), [])

    def test_a_live_message_is_new_not_history(self):
        session = self.session()
        session._sync_all()
        self.out.clear()
        self.server.messages["g1"].append(text(3, "ba"))
        self.server.convs[0]["lastSeq"] = 3
        session._on_live(json.dumps({"kind": "im", "event": "message", "id": "g1", "seq": 3}).encode())
        self.assertEqual([(p["message"]["text"], p["history"]) for p in self.events("message.received")], [("ba", False)])

    def test_edits_and_recalls_change_the_stored_message(self):
        session = self.session()
        self.server.messages["g1"] = [text(1, "fixed now"), text(2, "x", recalledAt=WHEN)]
        for event, seq in (("edit", 1), ("recall", 2)):
            session._on_live(json.dumps({"kind": "im", "event": event, "id": "g1", "seq": seq}).encode())
        changes = [(p["message_id"], p["change"]["kind"]) for p in self.events("message.changed")]
        self.assertEqual(changes, [("1", "edited"), ("2", "revoked")])

    def test_garbage_from_the_live_feed_is_ignored(self):
        session = self.session()
        for raw in (b"", b"\xff", b"[]", b'{"kind":"notification"}'):
            session._on_live(raw)
        self.assertEqual(self.server.calls, [])

    def test_older_messages_come_when_a_chat_is_opened(self):
        session = self.session()
        self.server.messages["g1"] = [text(n, str(n)) for n in range(1, 101)]
        session.sync_chat("g1")
        self.assertEqual(self.bodies_stored(), [str(n) for n in [*range(61, 101), *range(21, 61)]])


class SendTests(Case):
    def test_text_is_confirmed_with_the_id_the_network_gave(self):
        self.session().send_text({"conversation_id": "g1", "text": "hello", "request_id": "r1", "reply_to_id": "5.1"})
        body = json.loads(self.server.bodies("POST", "/messages")[0])
        self.assertEqual((body["body"], body["replyToSeq"], body["clientMsgId"]), ("hello", 5, "r1"))
        self.assertEqual((self.out[-1]["type"], self.out[-1]["message_id"], self.out[-1]["request_id"]), ("ok", "77", "r1"))

    def test_several_pictures_are_uploaded_and_sent_in_order(self):
        session = self.session()
        for n in range(3):
            session.send_attachment(
                {"conversation_id": "g1", "kind": "image", "filename": f"{n}.png", "mime": "image/png",
                 "data_base64": base64.b64encode(f"pic{n}".encode()).decode(), "request_id": f"r{n}"}
            )
        uploads = self.server.bodies("POST", "/files")
        self.assertEqual([f"pic{n}".encode() in up for n, up in enumerate(uploads)], [True] * 3)
        sent = [json.loads(b)["fileIds"] for b in self.server.bodies("POST", "/messages")]
        self.assertEqual([len(ids) for ids in sent], [1, 1, 1])
        self.assertEqual([m["request_id"] for m in self.out if m["type"] == "ok"], ["r0", "r1", "r2"])

    def test_a_refused_send_fails_that_message_with_the_reason(self):
        self.server.fail["im/conversations/g1/messages"] = 403
        self.session().send_text({"conversation_id": "g1", "text": "x", "request_id": "r1"})
        self.assertEqual((self.out[-1]["type"], self.out[-1]["request_id"]), ("error", "r1"))
        self.assertIn("refused here", self.out[-1]["message"])

    def test_a_picture_is_downloaded_into_the_accounts_own_folder(self):
        self.server.messages["g1"] = [text(4, "", files=[{"id": "a", "fileName": "../../evil.png"}, {"id": "b", "fileName": "b.png"}])]
        self.session().download_media("g1", "4.1")
        done = self.events("media.downloaded")[0]
        path = Path(done["media_path"])
        self.assertEqual((done["message_id"], done["media_type"], path.suffix), ("4.1", "image", ".png"))
        self.assertEqual(path.parent, shuttle_ipc.account_media_dir(self.account, "media"))
        self.assertEqual(path.read_bytes(), b"\x89PNG data")

    def test_a_missing_file_is_reported(self):
        self.session().download_media("g1", "9")
        self.assertIn("error", self.events("media.downloaded")[0])


class RedirectTests(unittest.TestCase):
    def follow(self, target: str):
        req = wa.urllib.request.Request("https://a.example/x", headers={"Authorization": "Bearer t"})
        return wa._SafeRedirects().redirect_request(req, None, 302, "", {}, target)

    def test_the_login_stays_on_its_own_host(self):
        self.assertTrue(self.follow("https://a.example/y").has_header("Authorization"))
        self.assertFalse(self.follow("https://files.example/y").has_header("Authorization"))
        with self.assertRaises(wa.urllib.error.HTTPError):
            self.follow("http://a.example/y")


class MqttTests(unittest.TestCase):
    """The client against a tiny broker on a socket pair."""

    @staticmethod
    def frame(payload: bytes, opcode: int = 2) -> bytes:
        size = bytes([len(payload)]) if len(payload) < 126 else b"\x7e" + struct.pack(">H", len(payload))
        return bytes([0x80 | opcode]) + size + payload

    def setUp(self) -> None:
        ours, self.peer = socket.socketpair()
        self.feed = wa.MqttFeed(ours)
        self.addCleanup(self.feed.close)
        self.addCleanup(self.peer.close)

    def read_frame(self) -> tuple[int, bytes]:
        head = self.peer.recv(2, socket.MSG_WAITALL)
        mask = self.peer.recv(4, socket.MSG_WAITALL)
        data = self.peer.recv(head[1] & 0x7F, socket.MSG_WAITALL)
        return head[0] & 0x0F, bytes(b ^ mask[i % 4] for i, b in enumerate(data))

    def test_connects_subscribes_and_yields_messages(self):
        seen = {}

        def broker():
            seen["http"] = self.peer.recv(4096)
            self.peer.sendall(b"HTTP/1.1 101 Switching Protocols\r\n\r\n" + b"")
            seen["connect"] = self.read_frame()[1]
            self.peer.sendall(self.frame(b"\x20\x02\x00\x00"))
            seen["subscribe"] = self.read_frame()[1]
            self.peer.sendall(self.frame(b"\x90\x03\x00\x01\x01") + self.frame(b"hi", 9))
            seen["pong"] = self.read_frame()
            body = b"\x00\x01t" + b"\x00\x07" + b"x" * 200
            packet = b"\x32" + bytes([len(body) % 128 | 0x80, len(body) // 128]) + body
            # One MQTT packet over two frames, the second one arriving in pieces.
            self.peer.sendall(self.frame(packet[:3]))
            rest = self.frame(packet[3:])
            for at in range(0, len(rest), 50):
                self.peer.sendall(rest[at : at + 50])
                time.sleep(0.005)
            seen["ack"] = self.read_frame()[1]

        thread = threading.Thread(target=broker, daemon=True)
        thread.start()
        self.feed.open("room/1")
        self.assertEqual(next(self.feed.messages(threading.Event())), b"x" * 200)
        thread.join(3)
        self.assertIn(b"Sec-WebSocket-Protocol: mqtt", seen["http"])
        self.assertEqual(seen["connect"][2:8], b"\x00\x04MQTT")
        self.assertEqual(seen["subscribe"], b"\x82\x0b\x00\x01\x00\x06room/1\x01")
        self.assertEqual(seen["pong"], (10, b"hi"))
        self.assertEqual(seen["ack"], b"\x40\x02\x00\x07")

    def test_a_refused_upgrade_is_an_error(self):
        self.peer.sendall(b"HTTP/1.1 403 Forbidden\r\n\r\n")
        with self.assertRaises(OSError):
            self.feed.open("t")


if __name__ == "__main__":
    unittest.main()
