#!/usr/bin/env python3
"""Facebook Messenger connector via fbchat (isolated sidecar)."""

from __future__ import annotations

import os
import sys
import threading
from collections.abc import Mapping
from pathlib import Path
from typing import Any, Optional

sys.path.insert(0, str(Path(__file__).resolve().parent))

from shuttle_ipc import (
    SESSION_FAILED,
    SESSION_REQUESTED,
    creds,
    emit_auth,
    emit_error,
    emit_event,
    emit_session_revoked,
    emit_status,
    log,
    now_iso,
    read_line,
    req_account_id,
    save_session,
    send,
    session_credentials,
    session_from,
    to_rfc3339,
)

CONNECTOR_ID = "messenger"
VERSION = "1.0.0"
CAPABILITIES = ["text", "media", "groups"]

# Facebook answers a logout, but a replay of stolen cookies cannot be verified from here.
SESSION_REQUESTED_MESSAGE = (
    "Facebook accepted the sign-out request, but it cannot confirm that another copy of this "
    "login stops working. Check Meta Accounts Center > Password and security > Where you're "
    "logged in."
)
SESSION_FAILED_HINT = (
    "Check Meta Accounts Center > Password and security > Where you're logged in and end the "
    "session there."
)


def session_cookies(client: Any) -> Optional[dict[str, str]]:
    """Cookie dict from either fbchat API: 1.x `getSession()` returns one, 2.x `Session` has one."""
    getter = getattr(client, "getSession", None)
    raw: Any = getter() if callable(getter) else None
    if raw is None:
        session = getattr(client, "session", None)
        raw = session.get_cookies() if hasattr(session, "get_cookies") else None
    if hasattr(raw, "get_cookies"):
        raw = raw.get_cookies()
    if not isinstance(raw, Mapping):
        return None
    return {str(k): str(v) for k, v in raw.items()}


def _load_fbchat():
    try:
        import fbchat
    except ImportError as e:
        raise ImportError(
            "fbchat is not installed. Run ./scripts/fetch-python-runtime.sh or install connectors/requirements.txt"
        ) from e
    Client = getattr(fbchat, "Client", None)
    ThreadType = getattr(fbchat, "ThreadType", None)
    Message = getattr(fbchat, "Message", None)
    if Client is None or ThreadType is None or Message is None:
        # fbchat 2.x replaced this API; saying "not installed" would send the user to reinstall a
        # package that is already there.
        raise ImportError(
            "this Messenger connector needs fbchat 1.9, but a different fbchat API is installed"
        )
    return fbchat, Client, ThreadType, Message


class MessengerSession:
    def __init__(self, account_id: str, credentials: dict[str, Any]):
        self.account_id = account_id
        self.credentials = dict(credentials)
        self.client = None
        self._fbchat = None
        self._history_done = False
        self._syncing = False

    def start(self) -> None:
        fbchat, Client, ThreadType, Message = _load_fbchat()
        self._fbchat = (Client, ThreadType, Message)
        email = self.credentials.get("email") or self.credentials.get("username")
        password = self.credentials.get("password")
        cookies = session_from(self.credentials)
        if not email or (not password and not cookies):
            emit_auth("password", message="Enter your Facebook email and password")
            emit_status(self.account_id, "awaiting_auth")
            return

        class ShuttleClient(Client):
            outer = self

            def onMessage(self, mid=None, author_id=None, message_object=None, thread_id=None, thread_type=None, **kwargs):
                text = getattr(message_object, "text", None) or ""
                from_me = str(author_id) == str(self.uid)
                emit_event(
                    self.outer.account_id,
                    "message.sent" if from_me else "message.received",
                    {
                        "conversation_id": str(thread_id),
                        "remote_id": str(thread_id),
                        "history": False,
                        "message": {
                            "id": str(mid),
                            "sender_id": str(author_id),
                            "text": text,
                            "timestamp": to_rfc3339(getattr(message_object, "timestamp", None)),
                            "from_me": from_me,
                        },
                    },
                )

        try:
            client = ShuttleClient(email, password or "", session_cookies=cookies)
        except Exception as e:
            msg = str(e).lower()
            if "checkpoint" in msg or "2fa" in msg or "approval" in msg:
                emit_auth("code", message="Facebook needs a login approval / 2FA code")
                emit_status(self.account_id, "awaiting_auth")
                return
            raise
        self.client = client
        try:
            save_session(self.account_id, session_cookies(client) or {})
        except Exception as e:
            log(CONNECTOR_ID, f"session save: {e}")
        uid = getattr(client, "uid", None)
        emit_status(self.account_id, "connected", str(uid) if uid else email)
        emit_event(self.account_id, "account.connected", {"identity": email})
        threading.Thread(target=self._listen, daemon=True).start()
        self._sync_threads()

    def _listen(self) -> None:
        try:
            self.client.listen()
        except Exception as e:
            log(CONNECTOR_ID, f"listen: {e}")

    def _sync_threads(self) -> None:
        if self._syncing or self._history_done or not self.client:
            return
        self._syncing = True
        emit_event(self.account_id, "history.sync.started", {})
        try:
            threads = self.client.fetchThreadList(limit=75)
        except Exception as e:
            log(CONNECTOR_ID, f"threads: {e}")
            emit_event(self.account_id, "history.sync.completed", {})
            self._syncing = False
            return
        _Client, ThreadType, _Message = self._fbchat
        for thread in threads or []:
            tid = getattr(thread, "uid", None)
            name = getattr(thread, "name", None) or str(tid)
            ttype = "group" if getattr(thread, "type", None) == ThreadType.GROUP else "direct"
            if not tid:
                continue
            emit_event(
                self.account_id,
                "conversation.updated",
                {
                    "remote_id": str(tid),
                    "title": name,
                    "conversation_type": ttype,
                },
            )
            self._sync_messages(str(tid))
        self._history_done = True
        self._syncing = False
        emit_event(self.account_id, "history.sync.completed", {})

    def _sync_messages(self, tid: str) -> None:
        fetched = 0
        before = None
        while fetched < 200:
            try:
                if before is None:
                    msgs = self.client.fetchThreadMessages(thread_id=tid, limit=50)
                else:
                    msgs = self.client.fetchThreadMessages(thread_id=tid, limit=50, before=before)
            except TypeError:
                try:
                    msgs = self.client.fetchThreadMessages(tid, 50)
                except Exception as e:
                    log(CONNECTOR_ID, f"messages {tid}: {e}")
                    return
            except Exception as e:
                log(CONNECTOR_ID, f"messages {tid}: {e}")
                return
            if not msgs:
                return
            for msg in reversed(list(msgs)):
                self._emit_stored_message(tid, msg)
            fetched += len(msgs)
            oldest = msgs[-1]
            before = getattr(oldest, "timestamp", None)
            if not before or len(msgs) < 20:
                return

    def _emit_stored_message(self, tid: str, msg: Any) -> None:
        mid = getattr(msg, "uid", None) or getattr(msg, "id", None)
        text = getattr(msg, "text", None) or ""
        author = getattr(msg, "author", None) or getattr(msg, "author_id", None)
        uid = str(getattr(self.client, "uid", "") or "")
        from_me = bool(uid and str(author) == uid)
        emit_event(
            self.account_id,
            "message.sent" if from_me else "message.received",
            {
                "conversation_id": str(tid),
                "remote_id": str(tid),
                "history": True,
                "message": {
                    "id": str(mid) if mid is not None else None,
                    "sender_id": str(author) if author is not None else None,
                    "text": text,
                    "timestamp": to_rfc3339(getattr(msg, "timestamp", None)),
                    "from_me": from_me,
                },
            },
        )

    def submit(self, credentials: dict[str, Any]) -> None:
        self.credentials.update(credentials)
        try:
            self.start()
        except Exception as e:
            emit_error(str(e))

    def send_text(self, remote_id: str, text: str) -> None:
        if not self.client:
            emit_error("not connected")
            return
        _Client, ThreadType, Message = self._fbchat
        self.client.send(Message(text=text), thread_id=remote_id, thread_type=ThreadType.USER)
        send({"type": "ok", "request_id": None})

    # ------------------------------------------------------ sign out everywhere

    def revoke(self) -> None:
        """Ask Facebook to end this login; a logout only reaches its server call."""
        if not self.client:
            emit_session_revoked(
                self.account_id,
                SESSION_FAILED,
                f"Messenger is not logged in here, so there is no session to end. {SESSION_FAILED_HINT}",
            )
            return
        logout = getattr(self.client, "logout", None)
        if not callable(logout):
            emit_session_revoked(
                self.account_id,
                SESSION_FAILED,
                f"This Messenger client cannot sign out. {SESSION_FAILED_HINT}",
            )
            return
        try:
            ended = bool(logout())
        except Exception as e:
            emit_session_revoked(
                self.account_id,
                SESSION_FAILED,
                f"Facebook could not be asked to end this session ({e}). {SESSION_FAILED_HINT}",
            )
            return
        if ended:
            # fbchat clears the in-memory session; the listener has nothing left to read.
            emit_session_revoked(self.account_id, SESSION_REQUESTED, SESSION_REQUESTED_MESSAGE)
        else:
            emit_session_revoked(
                self.account_id,
                SESSION_FAILED,
                f"Facebook refused the sign-out request. {SESSION_FAILED_HINT}",
            )

    def shutdown(self) -> None:
        try:
            if self.client:
                self.client.stopListening()
        except Exception:
            pass


def main() -> None:
    sessions: dict[str, MessengerSession] = {}
    fallback_id = os.environ.get("SHUTTLE_ACCOUNT_ID")
    while True:
        req = read_line()
        if req is None:
            break
        rtype = req.get("type")
        account_id = req_account_id(req, fallback_id)
        session = sessions.get(account_id) if account_id else None
        if rtype == "handshake":
            send(
                {
                    "type": "handshake_ok",
                    "connector_id": CONNECTOR_ID,
                    "version": VERSION,
                    "capabilities": CAPABILITIES,
                }
            )
        elif rtype in {"authenticate", "connect"}:
            if not account_id:
                emit_error("missing account_id")
                continue
            try:
                old = sessions.pop(account_id, None)
                if old:
                    old.shutdown()
                session = MessengerSession(account_id, session_credentials(req))
                sessions[account_id] = session
                session.start()
            except Exception as e:
                log(CONNECTOR_ID, str(e))
                emit_error(str(e), account_id)
        elif rtype == "submit_auth":
            if session:
                session.submit(creds(req))
        elif rtype == "revoke_session":
            if session:
                session.revoke()
            else:
                emit_session_revoked(
                    account_id,
                    SESSION_FAILED,
                    "This Messenger account is not logged in here, so there is no session to end.",
                )
        elif rtype == "sync_history":
            if session:
                session._sync_threads()
            send({"type": "ok", "request_id": None})
        elif rtype == "send_message":
            if session:
                session.send_text(req.get("conversation_id") or "", req.get("text") or "")
            else:
                emit_error("not connected", account_id)
        elif rtype == "mark_read":
            send({"type": "ok", "request_id": None})
        elif rtype == "disconnect":
            if account_id:
                old = sessions.pop(account_id, None)
                if old:
                    old.shutdown()
        elif rtype == "shutdown":
            for old in sessions.values():
                old.shutdown()
            sessions.clear()
            break


if __name__ == "__main__":
    try:
        main()
    except Exception as e:
        emit_error(str(e))
        raise
