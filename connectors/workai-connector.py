#!/usr/bin/env python3
"""WorkAI connector (stdlib only).

WorkAI has no public API documentation: this speaks the same HTTPS calls its own web app makes.
Sign-in is OAuth with PKCE in a window the app opens; the connector never sees a password.
"""

from __future__ import annotations

import base64
import hashlib
import hmac
import json
import mimetypes
import os
import queue
import secrets
import socket
import ssl
import struct
import sys
import threading
import time
import urllib.error
import urllib.parse
import urllib.request
import uuid
from pathlib import Path
from typing import Any, Callable, Iterator, Optional

sys.path.insert(0, str(Path(__file__).resolve().parent))

from shuttle_ipc import (
    SESSION_FAILED,
    SESSION_REQUESTED,
    account_dir,
    account_media_dir,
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
    to_rfc3339_strict,
)

CONNECTOR_ID = "workai"
VERSION = "1.0.0"
CAPABILITIES = ["text", "media", "groups", "read_receipts"]

CORE_URL = "https://knm.work-api.kynguyen.io/work-core/api/v1.0"
AUTHORIZE_URL = "https://knm.id.kynguyen.io/openid-connect/api/v1.0/oauth2/p/authorize"
TOKEN_URL = "https://knm.id.kynguyen.io/openid-connect/api/v1.0/oauth2/token"
REFRESH_URL = "https://knm.id.kynguyen.io/openid/api/v1.0/oauth2/p/auth/token/refresh"
LOGOUT_URL = "https://knm.id.kynguyen.io/openid/api/v1.0/oauth2/auth/logout"
CLIENT_ID = "id_bHICQX1VjLb2Oc79oAJL"
REDIRECT_URI = "https://knm.kynguyen.io/callback"
SCOPE = "openid_oidc,profile_oidc"
MQTT_HOST, MQTT_PORT, MQTT_PATH = "mqtt.autotele.vn", 8084, "/mqtt"
MQTT_TOPIC = "knm_work/prod/notify/{user}"

PAGE = 40
CATCH_UP_PAGE = 100
POLL_SECONDS = 30
CHUNKED_FROM = 20 * 1024 * 1024
MAX_DOWNLOAD = 200 * 1024 * 1024
IMAGE_SUFFIXES = {".png", ".jpg", ".jpeg", ".gif", ".webp"}
PROTECTED_PREVIEW = "Saving is restricted for this chat, open WorkAI to read it"
EXPIRED = "Your WorkAI session expired. Sign in again."


class ApiError(Exception):
    def __init__(self, message: str, status: int = 0):
        super().__init__(message)
        self.status = status


class SignedOut(ApiError):
    """The network no longer accepts this login."""


# ---------------------------------------------------------------------------------- pure helpers


def b64url(raw: bytes) -> str:
    return base64.urlsafe_b64encode(raw).rstrip(b"=").decode("ascii")


def jwt_claims(token: str) -> dict[str, Any]:
    """The claims of a token this connector just got over TLS. Read, not verified."""
    try:
        part = token.split(".")[1]
        data = json.loads(base64.urlsafe_b64decode(part + "=" * (-len(part) % 4)))
    except (IndexError, ValueError):
        return {}
    return data if isinstance(data, dict) else {}


def authorize_url(challenge: str, state: str) -> str:
    return AUTHORIZE_URL + "?" + urllib.parse.urlencode(
        {
            "clientID": CLIENT_ID,
            "redirectURI": REDIRECT_URI,
            "responseType": "code",
            "clientType": "1",
            "accessType": "offline",
            "scope": SCOPE,
            "code_challenge": challenge,
            "code_challenge_method": "S256",
            "state": state,
        }
    )


def media_kind(file: dict[str, Any]) -> str:
    mime = str(file.get("mimeType") or "").lower()
    if mime.startswith("image/") or Path(str(file.get("fileName") or "")).suffix.lower() in IMAGE_SUFFIXES:
        return "image"
    if mime.startswith("video/"):
        return "video"
    if mime.startswith("audio/"):
        return "audio"
    return "document"


def part_id(seq: Any, index: int) -> str:
    """The app shows one file per message, so the files after the first get their own id."""
    return str(seq) if index == 0 else f"{seq}.{index}"


def split_part_id(message_id: str) -> tuple[int, int]:
    seq, _, index = str(message_id).partition(".")
    return int(seq), int(index or 0)


def message_parts(msg: dict[str, Any], me: str) -> list[dict[str, Any]]:
    """One WorkAI message as the rows the app stores: its text, then one row per further file."""
    kind = msg.get("kind") or "text"
    seq = msg.get("seq")
    when = to_rfc3339_strict(msg.get("createdAt"))
    if not seq or not when or kind == "system" or msg.get("recalledAt"):
        return []
    robot = kind in {"agent", "bot"}
    sender = f"__{kind}" if robot else str(msg.get("senderId") or "")
    from_me = bool(me) and not robot and sender == me
    body = str(msg.get("body") or "")
    if kind == "call" and not body:
        body = "WorkAI call"
    base: dict[str, Any] = {"sender_id": sender, "timestamp": when, "from_me": from_me}
    if not from_me:
        base["sender_name"] = str(msg.get("senderName") or ("WorkAI assistant" if robot else "Member"))
    if msg.get("forwarded"):
        base["forwarded"] = True
    reply = msg.get("reply")
    first = dict(base)
    if isinstance(reply, dict) and reply.get("seq"):
        first["reply_to"] = {
            "remote_id": str(reply["seq"]),
            "sender_name": reply.get("senderName"),
            "snippet": reply.get("body") or "",
        }
    files = [f for f in msg.get("files") or [] if isinstance(f, dict) and f.get("id")]
    if not files:
        return [{**first, "id": str(seq), "text": body}] if body.strip() else []
    rows = []
    for i, file in enumerate(files):
        media = media_kind(file)
        row = {
            **(first if i == 0 else base),
            "id": part_id(seq, i),
            "text": body if i == 0 and body.strip() else f"[{media}]",
            "media_type": media,
            "filename": file.get("fileName") or "file",
        }
        if file.get("mimeType"):
            row["mime"] = file["mimeType"]
        if file.get("size"):
            row["file_length"] = file["size"]
        rows.append(row)
    return rows


def multipart(filename: str, mime: str, raw: bytes) -> tuple[bytes, str]:
    boundary = "----shuttle" + secrets.token_hex(16)
    clean = "".join(c for c in filename if c not in '"\\\r\n') or "file"
    if any(c in mime for c in "\r\n"):
        mime = "application/octet-stream"
    head = (
        f"--{boundary}\r\n"
        f'Content-Disposition: form-data; name="file"; filename="{clean}"\r\n'
        f"Content-Type: {mime}\r\n\r\n"
    ).encode("utf-8")
    return head + raw + f"\r\n--{boundary}--\r\n".encode("ascii"), f"multipart/form-data; boundary={boundary}"


def data_url(raw: bytes) -> str:
    mime = "image/jpeg"
    for magic, found in ((b"\x89PNG", "image/png"), (b"GIF8", "image/gif"), (b"RIFF", "image/webp")):
        if raw.startswith(magic):
            mime = found
    return f"data:{mime};base64,{base64.b64encode(raw).decode('ascii')}"


# ------------------------------------------------------------------------------------------ HTTP


class _SafeRedirects(urllib.request.HTTPRedirectHandler):
    """urllib repeats every header after a redirect; the login must not follow to another host."""

    def redirect_request(self, req, fp, code, msg, headers, newurl):
        new = super().redirect_request(req, fp, code, msg, headers, newurl)
        if new is None:
            return None
        old, now = urllib.parse.urlsplit(req.full_url), urllib.parse.urlsplit(new.full_url)
        if now.scheme != "https":
            raise urllib.error.HTTPError(newurl, code, "insecure redirect", headers, fp)
        if (old.scheme, old.netloc) != (now.scheme, now.netloc):
            new.remove_header("Authorization")
        return new


_opener = urllib.request.build_opener(_SafeRedirects)


def http(
    method: str, url: str, headers: dict[str, str], body: Optional[bytes] = None, timeout: float = 60
) -> tuple[int, bytes]:
    """One request. HTTP errors come back as a status; only a missing connection raises."""
    req = urllib.request.Request(url, data=body, headers=headers, method=method)
    try:
        with _opener.open(req, timeout=timeout) as res:
            raw = res.read(MAX_DOWNLOAD + 1)
            if len(raw) > MAX_DOWNLOAD:
                raise ApiError("The file is too large to download")
            return res.status, raw
    except urllib.error.HTTPError as e:
        return e.code, e.read(65536)
    except (urllib.error.URLError, OSError) as e:
        raise ApiError(f"Could not reach WorkAI ({getattr(e, 'reason', e)})") from e


def error_text(status: int, raw: bytes) -> str:
    try:
        data = json.loads(raw)
        inner = data.get("data") if isinstance(data.get("data"), dict) else {}
        text = data.get("error_description") or inner.get("message") or data.get("message")
    except (ValueError, AttributeError):
        text = None
    return f"WorkAI returned error {status}" + (f": {text}" if text and text != "error" else "")


class Api:
    """The signed-in HTTP client. Refreshes the token by itself and reports each new one."""

    def __init__(self, tokens: dict[str, Any], on_tokens: Callable[[dict[str, Any]], None]):
        self.tokens = dict(tokens)
        self._on_tokens = on_tokens
        self._lock = threading.Lock()

    @property
    def user_id(self) -> str:
        claims = jwt_claims(self.tokens.get("access") or "")
        return str(claims.get("user_id") or claims.get("sub") or "")

    def _token(self, rejected: Optional[str] = None) -> str:
        with self._lock:
            access = self.tokens.get("access") or ""
            fresh = float(self.tokens.get("expires_at") or 0) - time.time() > 60
            if access and access != rejected and fresh:
                return access
            refresh = self.tokens.get("refresh")
            if not refresh:
                if access and access != rejected:
                    return access
                raise SignedOut(EXPIRED)
            status, raw = http(
                "PUT", REFRESH_URL, {"Authorization": f"Bearer {refresh}", "ClientID": CLIENT_ID}, b"", 20
            )
            if status in (400, 401, 403):
                raise SignedOut(EXPIRED, status)
            try:
                data = json.loads(raw).get("data") or {}
            except (ValueError, AttributeError):
                data = {}
            if status >= 300 or not data.get("accessToken"):
                raise ApiError(error_text(status, raw), status)
            self.tokens = make_tokens(data["accessToken"], data.get("refreshToken") or refresh)
            self._on_tokens(self.tokens)
            return self.tokens["access"]

    def call(
        self,
        method: str,
        path: str,
        body: Any = None,
        query: Optional[dict[str, Any]] = None,
        raw_type: Optional[str] = None,
        blob: bool = False,
    ) -> Any:
        url = f"{CORE_URL}/{path}"
        if query:
            url += "?" + urllib.parse.urlencode({k: v for k, v in query.items() if v is not None})
        headers: dict[str, str] = {}
        data: Optional[bytes] = None
        if raw_type:
            headers["Content-Type"], data = raw_type, body
        elif body is not None:
            headers["Content-Type"], data = "application/json", json.dumps(body).encode("utf-8")
        elif method != "GET":
            data = b""
        token = self._token()
        status, raw = http(method, url, {**headers, "Authorization": f"Bearer {token}"}, data)
        if status == 401:
            token = self._token(rejected=token)
            status, raw = http(method, url, {**headers, "Authorization": f"Bearer {token}"}, data)
            if status == 401:
                raise SignedOut(EXPIRED, 401)
        if status >= 300:
            raise ApiError(error_text(status, raw), status)
        if blob:
            return raw
        try:
            return json.loads(raw).get("data") if raw else None
        except (ValueError, AttributeError) as e:
            raise ApiError("WorkAI sent an unreadable answer") from e

    def upload(self, filename: str, mime: str, raw: bytes) -> str:
        if len(raw) < CHUNKED_FROM:
            body, content_type = multipart(filename, mime, raw)
            done = self.call("POST", "files", body, raw_type=content_type)
        else:
            up = self.call("POST", "files/uploads", {"fileName": filename, "mimeType": mime, "size": len(raw)})
            size = int(up["chunkSize"])
            path = f"files/uploads/{quote(up['uploadId'])}"
            for n in range(int(up["chunks"])):
                self.call(
                    "PUT", f"{path}/chunks/{n}", raw[n * size : (n + 1) * size], raw_type="application/octet-stream"
                )
            state = self.call("POST", f"{path}/complete") or {}
            deadline = time.time() + 600
            while state.get("status") != "done":
                if state.get("status") == "conflict":
                    state = self.call("POST", f"{path}/complete", {"onConflict": "rename"}) or {}
                    if state.get("status") == "conflict":
                        raise ApiError("WorkAI already has a file with this name")
                    continue
                if state.get("status") == "failed" or time.time() > deadline:
                    raise ApiError(state.get("error") or "WorkAI could not save the file")
                time.sleep(2)
                state = self.call("GET", path) or {}
            done = state.get("file")
        file_id = (done or {}).get("id")
        if not file_id:
            raise ApiError("WorkAI did not return a file id")
        return str(file_id)


def quote(value: Any) -> str:
    return urllib.parse.quote(str(value), safe="")


def make_tokens(access: str, refresh: Optional[str], expires_in: Any = None) -> dict[str, Any]:
    try:
        expires_at = time.time() + float(expires_in)
    except (TypeError, ValueError):
        expires_at = float(jwt_claims(access).get("exp") or time.time() + 3600)
    return {"access": access, "refresh": refresh, "expires_at": expires_at}


# ---------------------------------------------------------------------------------- live updates


class MqttFeed:
    """Just enough MQTT 3.1.1 over a secure WebSocket to listen to one topic."""

    def __init__(self, sock: Any):
        self.sock = sock
        self._buf = b""  # bytes read from the socket
        self._mqtt = b""  # MQTT bytes unpacked from WebSocket frames

    @classmethod
    def connect(cls, topic: str) -> "MqttFeed":
        raw = socket.create_connection((MQTT_HOST, MQTT_PORT), timeout=15)
        try:
            feed = cls(ssl.create_default_context().wrap_socket(raw, server_hostname=MQTT_HOST))
            feed.open(topic)
        except BaseException:
            raw.close()
            raise
        return feed

    def open(self, topic: str) -> None:
        key = base64.b64encode(os.urandom(16)).decode("ascii")
        self.sock.sendall(
            (
                f"GET {MQTT_PATH} HTTP/1.1\r\nHost: {MQTT_HOST}:{MQTT_PORT}\r\nUpgrade: websocket\r\n"
                f"Connection: Upgrade\r\nSec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\n"
                "Sec-WebSocket-Protocol: mqtt\r\n\r\n"
            ).encode("ascii")
        )
        while b"\r\n\r\n" not in self._buf:
            if len(self._buf) > 16384:
                raise OSError("bad websocket answer")
            self._fill()
        head, self._buf = self._buf.split(b"\r\n\r\n", 1)
        if b" 101 " not in head.split(b"\r\n", 1)[0] + b" ":
            raise OSError("websocket refused")
        client = b"shuttle-" + secrets.token_hex(6).encode("ascii")
        self._packet(0x10, _mqtt_str(b"MQTT") + b"\x04\x02" + struct.pack(">H", 60) + _mqtt_str(client))
        kind, body = self._read_packet()
        if kind >> 4 != 2 or body[1:2] != b"\x00":
            raise OSError("mqtt refused the connection")
        self._packet(0x82, b"\x00\x01" + _mqtt_str(topic.encode("utf-8")) + b"\x01")

    def _fill(self) -> None:
        data = self.sock.recv(65536)
        if not data:
            raise OSError("connection closed")
        self._buf += data

    def _take(self, n: int) -> bytes:
        while len(self._buf) < n:
            self._fill()
        out, self._buf = self._buf[:n], self._buf[n:]
        return out

    def _frame(self, opcode: int, payload: bytes) -> None:
        n = len(payload)
        if n < 126:
            head = bytes([0x80 | opcode, 0x80 | n])
        elif n < 65536:
            head = bytes([0x80 | opcode, 0xFE]) + struct.pack(">H", n)
        else:
            head = bytes([0x80 | opcode, 0xFF]) + struct.pack(">Q", n)
        mask = os.urandom(4)
        self.sock.sendall(head + mask + bytes(b ^ mask[i % 4] for i, b in enumerate(payload)))

    def _packet(self, kind: int, body: bytes) -> None:
        size, n = b"", len(body)
        while True:
            n, digit = divmod(n, 128)
            size += bytes([digit | (0x80 if n else 0)])
            if not n:
                break
        self._frame(2, bytes([kind]) + size + body)

    def _more(self) -> None:
        # A read timeout may only fall between frames, or the stream would lose its place.
        first, second = self._peek_head()
        n = second & 0x7F
        if n == 126:
            n = struct.unpack(">H", self._take(2))[0]
        elif n == 127:
            n = struct.unpack(">Q", self._take(8))[0]
        if n > 4 * 1024 * 1024:
            raise OSError("frame too large")
        payload = self._take(n)
        opcode = first & 0x0F
        if opcode == 8:
            raise OSError("websocket closed")
        if opcode == 9:
            self._frame(10, payload)
        elif opcode in (0, 1, 2):
            self._mqtt += payload

    def _peek_head(self) -> tuple[int, int]:
        while len(self._buf) < 2:
            self._fill()
        self.sock.settimeout(15)
        first, second = self._take(2)
        return first, second

    def _read_packet(self) -> tuple[int, bytes]:
        while True:
            size, shift, at = 0, 0, 1
            while at < len(self._mqtt):
                digit = self._mqtt[at]
                size |= (digit & 0x7F) << shift
                shift, at = shift + 7, at + 1
                if not digit & 0x80:
                    if len(self._mqtt) >= at + size:
                        kind, body = self._mqtt[0], self._mqtt[at : at + size]
                        self._mqtt = self._mqtt[at + size :]
                        return kind, body
                    break
                if shift > 21:
                    raise OSError("bad mqtt length")
            self._more()

    def messages(self, stop: threading.Event) -> Iterator[bytes]:
        while not stop.is_set():
            self.sock.settimeout(30)
            try:
                kind, body = self._read_packet()
            except (TimeoutError, socket.timeout):
                if self._buf or self._mqtt:
                    raise OSError("connection stalled")
                self._packet(0xC0, b"")
                self.sock.settimeout(15)
                kind, body = self._read_packet()  # silence now means the link is dead
            if kind >> 4 != 3:
                continue
            at = 2 + struct.unpack(">H", body[:2])[0]
            if (kind >> 1) & 3:
                self._packet(0x40, body[at : at + 2])
                at += 2
            yield body[at:]

    def close(self) -> None:
        try:
            self.sock.close()
        except OSError:
            pass


def _mqtt_str(raw: bytes) -> bytes:
    return struct.pack(">H", len(raw)) + raw


# --------------------------------------------------------------------------------------- session


class Worker:
    """Runs jobs one after another on its own thread, so the command loop never waits."""

    def __init__(self, name: str):
        self._jobs: "queue.Queue[Optional[Callable[[], None]]]" = queue.Queue()
        threading.Thread(target=self._run, name=name, daemon=True).start()

    def put(self, job: Callable[[], None]) -> None:
        self._jobs.put(job)

    def stop(self) -> None:
        self._jobs.put(None)

    def _run(self) -> None:
        while (job := self._jobs.get()) is not None:
            try:
                job()
            except Exception as e:
                log(CONNECTOR_ID, f"job: {type(e).__name__}: {e}")


class WorkAISession:
    def __init__(self, account_id: str, credentials: dict[str, Any]):
        self.account_id = account_id
        self.api: Optional[Api] = None
        self.me = ""
        self.stop = threading.Event()
        self._saved = session_from(credentials) or {}
        self._login: Optional[dict[str, str]] = None
        self._convs: dict[str, dict[str, Any]] = {}
        self._protected: dict[str, bool] = {}
        self._reads: dict[str, str] = {}
        self._avatar_urls: dict[str, str] = {}
        self._avatar_files: dict[str, Optional[str]] = {}
        self._marks_path = account_dir(CONNECTOR_ID, account_id) / "marks.json"
        self._marks = self._load_marks()
        # Chats the app was last told are muted on WorkAI, kept between runs.
        self._muted_path = self._marks_path.with_name("muted.json")
        self._muted = self._load_muted()
        self._outbox = Worker("workai-send")
        self._sync = Worker("workai-sync")
        self._media = Worker("workai-media")
        self._feed: Optional[MqttFeed] = None

    # --------------------------------------------------------------------------------- sign in

    def start(self) -> None:
        if self._saved.get("access") or self._saved.get("refresh"):
            self._open(self._saved)
        else:
            self._ask_login()

    def _ask_login(self) -> None:
        verifier, state = b64url(os.urandom(48)), b64url(os.urandom(24))
        self._login = {"verifier": verifier, "state": state}
        challenge = b64url(hashlib.sha256(verifier.encode("ascii")).digest())
        emit_auth(
            "web_login",
            url=authorize_url(challenge, state),
            message="Sign in to WorkAI in the window that opened.",
            account_id=self.account_id,
        )
        emit_status(self.account_id, "awaiting_auth")

    def submit(self, credentials: dict[str, Any]) -> None:
        """The address the login window was sent back to, holding the one-time code."""
        login, self._login = self._login, None
        params = urllib.parse.parse_qs(urllib.parse.urlsplit(str(credentials.get("callback_url") or "")).query)
        code, state = (params.get("code") or [""])[0], (params.get("state") or [""])[0]
        if not login or not code or not hmac.compare_digest(state.encode(), login["state"].encode()):
            emit_error("WorkAI sign-in failed. Try again.", self.account_id)
            return

        def exchange() -> None:
            form = {
                "grant_type": "authorization_code",
                "client_id": CLIENT_ID,
                "redirect_uri": REDIRECT_URI,
                "code": code,
                "code_verifier": login["verifier"],
            }
            try:
                status, raw = http(
                    "POST",
                    TOKEN_URL,
                    {"Content-Type": "application/x-www-form-urlencoded"},
                    urllib.parse.urlencode(form).encode("ascii"),
                    30,
                )
                if status >= 300:
                    raise ApiError(error_text(status, raw), status)
                data = json.loads(raw)
                tokens = make_tokens(data["access_token"], data.get("refresh_token"), data.get("expires_in"))
            except (ApiError, ValueError, KeyError, TypeError) as e:
                emit_error(f"WorkAI sign-in failed. {e}", self.account_id)
                return
            save_session(self.account_id, tokens)
            self._open(tokens)

        self._sync.put(exchange)

    def _open(self, tokens: dict[str, Any]) -> None:
        self.api = Api(tokens, lambda t: save_session(self.account_id, t))
        self._sync.put(self._connect)

    def _connect(self) -> None:
        assert self.api
        delay = 5
        while not self.stop.is_set():
            try:
                me = self.api.call("GET", "me") or {}
                break
            except SignedOut:
                self._signed_out()
                return
            except ApiError as e:
                log(CONNECTOR_ID, f"connect: {e}")
                emit_status(self.account_id, "connecting")
                self.stop.wait(delay)
                delay = min(delay * 2, 120)
        else:
            return
        self.me = self.api.user_id or str(me.get("id") or "")
        name = me.get("fullName") or me.get("email") or "WorkAI"
        emit_status(self.account_id, "connected", str(name))
        emit_event(self.account_id, "account.connected", {"identity": str(name)})
        own = self._fetch_avatar(str(me.get("avatarUrl") or ""))
        if own:
            emit_event(self.account_id, "account.avatar", {"avatar_data": data_url(own)})
        self._sync_all()
        threading.Thread(target=self._listen, name="workai-live", daemon=True).start()

    def _signed_out(self) -> None:
        # Nothing usable is left, so the next start asks for a login instead of failing again.
        self.stop.set()
        save_session(self.account_id, {"signed_out": True})
        emit_error(EXPIRED, self.account_id)

    def _guard(self, job: Callable[[], None]) -> Callable[[], None]:
        def run() -> None:
            if self.stop.is_set():
                return
            try:
                job()
            except SignedOut:
                self._signed_out()
            except ApiError as e:
                log(CONNECTOR_ID, str(e))

        return run

    # ------------------------------------------------------------------------- chats and history

    def _load_marks(self) -> dict[str, dict[str, int]]:
        try:
            data = json.loads(self._marks_path.read_text("utf-8"))
            return {str(k): {"lo": int(v["lo"]), "hi": int(v["hi"])} for k, v in data.items()}
        except (OSError, ValueError, KeyError, TypeError, AttributeError):
            return {}

    def _save_marks(self) -> None:
        try:
            part = self._marks_path.with_suffix(".part")
            part.write_text(json.dumps(self._marks), "utf-8")
            part.replace(self._marks_path)
        except OSError as e:
            log(CONNECTOR_ID, f"marks: {e}")

    def _load_muted(self) -> set[str]:
        try:
            return {str(c) for c in json.loads(self._muted_path.read_text("utf-8"))}
        except (OSError, ValueError, TypeError):
            return set()

    def _tell_muted(self, cid: str, muted: bool) -> None:
        """Pass on a change made on WorkAI. A chat muted only in this app is left as it is."""
        if muted == (cid in self._muted):
            return
        (self._muted.add if muted else self._muted.discard)(cid)
        emit_event(self.account_id, "chat.muted", {"remote_id": cid, "muted": muted})
        try:
            part = self._muted_path.with_suffix(".part")
            part.write_text(json.dumps(sorted(self._muted)), "utf-8")
            part.replace(self._muted_path)
        except OSError as e:
            log(CONNECTOR_ID, f"muted chats: {e}")

    def _refresh_list(self) -> list[dict[str, Any]]:
        assert self.api
        rows = [c for c in self.api.call("GET", "im/conversations") or [] if isinstance(c, dict) and c.get("id")]
        rows.sort(key=lambda c: str(c.get("lastMessageAt") or ""), reverse=True)
        for conv in rows:
            self._convs[str(conv["id"])] = conv
            self._emit_conversation(conv)
        return rows

    def _emit_conversation(self, conv: dict[str, Any]) -> None:
        cid = str(conv["id"])
        payload = {
            "remote_id": cid,
            "title": conv.get("name") or cid,
            "retitle": True,
            "conversation_type": "group" if conv.get("kind") == "group" else "direct",
        }
        at = to_rfc3339_strict(conv.get("lastMessageAt"))
        if at:
            payload["last_message_at"] = at
        if self._protected.get(cid):
            payload["preview"] = PROTECTED_PREVIEW
        emit_event(self.account_id, "conversation.updated", payload)
        if "isMuted" in conv:
            self._tell_muted(cid, bool(conv["isMuted"]))
        if at and not conv.get("unread") and self._reads.get(cid) != at:
            self._reads[cid] = at
            emit_event(self.account_id, "chat.read", {"remote_id": cid, "read_through": at})

    def _is_protected(self, cid: str) -> bool:
        """Chats WorkAI marks as "do not save the content" are listed here but never stored."""
        assert self.api
        if cid not in self._protected:
            detail = self.api.call("GET", f"im/conversations/{quote(cid)}") or {}
            self._protected[cid] = bool(detail.get("protected"))
            if self._protected[cid] and cid in self._convs:
                self._emit_conversation(self._convs[cid])
        return self._protected[cid]

    def _sync_all(self) -> None:
        emit_event(self.account_id, "history.sync.started", {})
        try:
            for conv in self._refresh_list():
                if self.stop.is_set():
                    return
                cid = str(conv["id"])
                try:
                    self._emit_direct_avatar(conv)
                    mark = self._marks.get(cid)
                    if mark and int(conv.get("lastSeq") or 0) <= mark["hi"] > 0:
                        continue
                    self._catch_up(cid, history=True)
                except SignedOut:
                    raise
                except ApiError as e:
                    log(CONNECTOR_ID, f"chat: {e}")
                self.stop.wait(0.15)  # a full first sync is hundreds of calls: go easy on the server
        except SignedOut:
            self._signed_out()
        except ApiError as e:
            log(CONNECTOR_ID, f"sync: {e}")
        finally:
            emit_event(self.account_id, "history.sync.completed", {})

    def _page(self, cid: str, **query: Any) -> list[dict[str, Any]]:
        assert self.api
        rows = self.api.call("GET", f"im/conversations/{quote(cid)}/messages", query=query) or []
        return sorted((m for m in rows if isinstance(m, dict) and m.get("seq")), key=lambda m: int(m["seq"]))

    def _catch_up(self, cid: str, history: bool) -> None:
        """Store what is newer than the last message seen; the first time, the latest page."""
        if self._is_protected(cid):
            return
        mark = self._marks.get(cid)
        if not mark:
            rows = self._page(cid, limit=PAGE)
            self._store(cid, rows, history)
            return
        while not self.stop.is_set():
            before = mark["hi"]
            rows = [m for m in self._page(cid, after=before, limit=CATCH_UP_PAGE) if int(m["seq"]) > before]
            self._store(cid, rows, history)
            if len(rows) < CATCH_UP_PAGE:
                return

    def _store(self, cid: str, rows: list[dict[str, Any]], history: bool) -> None:
        if not rows:
            return
        self._learn_avatars({str(m.get("senderId")) for m in rows if m.get("senderId")} - {self.me})
        group = (self._convs.get(cid) or {}).get("kind") == "group"
        for msg in rows:
            for part in message_parts(msg, self.me):
                if group and not part["from_me"]:
                    path = self._sender_avatar(part["sender_id"])
                    if path:
                        part["sender_avatar_path"] = path
                emit_event(
                    self.account_id,
                    "message.sent" if part["from_me"] else "message.received",
                    {"conversation_id": cid, "remote_id": cid, "history": history, "message": part},
                )
        seqs = [int(m["seq"]) for m in rows]
        mark = self._marks.setdefault(cid, {"lo": seqs[0], "hi": seqs[-1]})
        mark["lo"], mark["hi"] = min(mark["lo"], seqs[0]), max(mark["hi"], seqs[-1])
        self._save_marks()

    def sync_chat(self, cid: str) -> None:
        def run() -> None:
            self._catch_up(cid, history=True)
            mark = self._marks.get(cid)
            if mark and mark["lo"] > 1 and not self._is_protected(cid):
                self._store(cid, self._page(cid, before=mark["lo"], limit=PAGE), True)
            emit_event(self.account_id, "chat.synced", {"remote_id": cid, "conversation_id": cid})

        if self.api:
            self._sync.put(self._guard(run))

    def sync_history(self) -> None:
        if self.api and self.me:
            self._sync.put(self._sync_all)

    # -------------------------------------------------------------------------------- live updates

    def _listen(self) -> None:
        assert self.api
        delay = 5
        while not self.stop.is_set():
            started = time.monotonic()
            try:
                self._feed = MqttFeed.connect(MQTT_TOPIC.format(user=self.me))
                self._sync.put(self._guard(self._poll))  # whatever arrived while not listening
                for raw in self._feed.messages(self.stop):
                    self._on_live(raw)
            except (OSError, struct.error, IndexError) as e:
                if not self.stop.is_set():
                    log(CONNECTOR_ID, f"live updates: {e}")
            finally:
                if self._feed:
                    self._feed.close()
                    self._feed = None
            if time.monotonic() - started > 60:
                delay = 5
            # Without the live feed, reading the chat list is how new messages are found.
            if not self.stop.is_set():
                self._sync.put(self._guard(self._poll))
            self.stop.wait(delay)
            delay = min(delay * 2, POLL_SECONDS)

    def _poll(self) -> None:
        for conv in self._refresh_list():
            cid = str(conv["id"])
            mark = self._marks.get(cid)
            if int(conv.get("lastSeq") or 0) > (mark["hi"] if mark else 0):
                self._catch_up(cid, history=not mark)

    def _on_live(self, raw: bytes) -> None:
        try:
            data = json.loads(raw)
        except ValueError:
            return
        if not isinstance(data, dict) or data.get("kind") != "im":
            return
        event, cid, seq = data.get("event"), str(data.get("id") or ""), data.get("seq")
        if event in {"message", "read"}:
            self._sync.put(self._guard(self._poll))
        elif event == "lock" or event is None:
            self._protected.pop(cid, None)
        elif event in {"edit", "recall", "hide"} and cid and seq:
            self._sync.put(self._guard(lambda: self._on_change(cid, int(seq))))

    def _on_change(self, cid: str, seq: int) -> None:
        if self._is_protected(cid):
            return
        rows = self._page(cid, after=seq - 1, limit=1)
        msg = rows[0] if rows and int(rows[0]["seq"]) == seq else None
        if msg and not msg.get("recalledAt"):
            parts = message_parts(msg, self.me)
            if parts and not parts[0]["text"].startswith("["):
                self._change(cid, part_id(seq, 0), {"kind": "edited", "text": parts[0]["text"], "at": now_iso()})
            return
        count = max(1, len((msg or {}).get("files") or []))
        change = {"kind": "revoked", "at": now_iso()} if msg else {"kind": "deleted_for_me"}
        for i in range(count):
            self._change(cid, part_id(seq, i), change)

    def _change(self, cid: str, message_id: str, change: dict[str, Any]) -> None:
        emit_event(
            self.account_id, "message.changed", {"remote_id": cid, "message_id": message_id, "change": change}
        )

    # ------------------------------------------------------------------------------------ avatars

    def _fetch_avatar(self, url: str) -> Optional[bytes]:
        """An avatar is either a public link or a path only this login may read."""
        if not url or not self.api:
            return None
        try:
            if url.startswith("avatars/"):
                raw = self.api.call("GET", url.split("?")[0], blob=True)
            elif url.startswith("https://"):
                status, raw = http("GET", url, {}, timeout=15)
                if status >= 300:
                    return None
            else:
                return None
        except SignedOut:
            raise
        except ApiError:
            return None
        return raw if raw and len(raw) < 2 * 1024 * 1024 else None

    def _learn_avatars(self, user_ids: set[str]) -> None:
        assert self.api
        missing = sorted(user_ids - self._avatar_urls.keys())
        for at in range(0, len(missing), 100):
            batch = missing[at : at + 100]
            try:
                people = self.api.call("GET", "directory/lookup", query={"ids": ",".join(batch)}) or []
            except SignedOut:
                raise
            except ApiError as e:
                log(CONNECTOR_ID, f"directory: {e}")
                return
            found = {str(p.get("id")): str(p.get("avatarUrl") or "") for p in people if isinstance(p, dict)}
            self._avatar_urls.update({uid: found.get(uid, "") for uid in batch})

    def _sender_avatar(self, user_id: str) -> Optional[str]:
        """The path of a group member's picture, kept once per person."""
        if user_id not in self._avatar_files:
            self._avatar_files[user_id] = None
            raw = self._fetch_avatar(self._avatar_urls.get(user_id, ""))
            if raw:
                name = hashlib.sha256(user_id.encode("utf-8")).hexdigest()[:24]
                try:
                    path = account_media_dir(self.account_id, "avatars") / f"{name}.jpg"
                    path.write_bytes(raw)
                    self._avatar_files[user_id] = str(path)
                except OSError as e:
                    log(CONNECTOR_ID, f"avatar: {e}")
        return self._avatar_files[user_id]

    def _emit_direct_avatar(self, conv: dict[str, Any]) -> None:
        if conv.get("kind") == "group":
            return
        url, peer = str(conv.get("peerAvatar") or ""), str(conv.get("peerId") or "")
        if not url and peer:
            self._learn_avatars({peer})
            url = self._avatar_urls.get(peer, "")
        raw = self._fetch_avatar(url)
        if raw:
            emit_event(
                self.account_id, "avatar.updated", {"remote_id": str(conv["id"]), "avatar_data": data_url(raw)}
            )

    def fetch_avatar(self, cid: str) -> None:
        conv = self._convs.get(cid)
        if conv and self.api:
            self._media.put(self._guard(lambda: self._emit_direct_avatar(conv)))

    # ------------------------------------------------------------------------ sending and reading

    def _reply_error(self, request_id: Optional[str], message: str) -> None:
        send({"type": "error", "message": message, "account_id": self.account_id, "request_id": request_id})

    def _post(self, cid: str, req: dict[str, Any], text: str, file_ids: list[str]) -> None:
        assert self.api
        reply = str(req.get("reply_to_id") or "").partition(".")[0]
        request_id = req.get("request_id")
        sent = self.api.call(
            "POST",
            f"im/conversations/{quote(cid)}/messages",
            {
                "body": text,
                "fileIds": file_ids,
                "mentions": [],
                "replyToSeq": int(reply) if reply.isdigit() else None,
                "clientMsgId": request_id or str(uuid.uuid4()),
                "silent": False,
            },
        )
        seq = (sent or {}).get("seq")
        send(
            {
                "type": "ok",
                "account_id": self.account_id,
                "request_id": request_id,
                "conversation_id": cid,
                "message_id": str(seq) if seq else None,
            }
        )

    def _queue_send(self, req: dict[str, Any], job: Callable[[], None]) -> None:
        request_id = req.get("request_id")
        if not self.api or self.stop.is_set():
            self._reply_error(request_id, "WorkAI is not connected")
            return

        def run() -> None:
            try:
                job()
            except SignedOut as e:
                self._reply_error(request_id, str(e))
                self._signed_out()
            except Exception as e:
                self._reply_error(request_id, str(e) or type(e).__name__)

        self._outbox.put(run)

    def send_text(self, req: dict[str, Any]) -> None:
        cid, text = str(req.get("conversation_id") or ""), str(req.get("text") or "")
        self._queue_send(req, lambda: self._post(cid, req, text, []))

    def send_attachment(self, req: dict[str, Any]) -> None:
        def run() -> None:
            assert self.api
            data, path = req.get("data_base64"), req.get("path")
            if data:
                raw = base64.b64decode(data)
            elif path:
                raw = Path(path).read_bytes()
            else:
                raise ApiError("WorkAI accepts only pictures and files")
            name = str(req.get("filename") or (Path(path).name if path else "file"))
            mime = str(req.get("mime") or mimetypes.guess_type(name)[0] or "application/octet-stream")
            file_id = self.api.upload(name, mime, raw)
            self._post(str(req.get("conversation_id") or ""), req, str(req.get("caption") or ""), [file_id])

        self._queue_send(req, run)

    def mark_read(self, cid: str, message_id: Any) -> None:
        mark = self._marks.get(cid)
        try:
            seq = split_part_id(message_id)[0] if message_id else 0
        except ValueError:
            seq = 0
        seq = seq or (mark["hi"] if mark else 0)
        if self.api and seq:
            api = self.api
            self._outbox.put(
                self._guard(lambda: api.call("POST", f"im/conversations/{quote(cid)}/read", {"seq": seq}))
            )

    def download_media(self, cid: str, message_id: str) -> None:
        def done(result: dict[str, Any]) -> None:
            emit_event(
                self.account_id, "media.downloaded", {"conversation_id": cid, "message_id": message_id, **result}
            )

        def run() -> None:
            try:
                assert self.api
                seq, index = split_part_id(message_id)
                rows = self._page(cid, after=seq - 1, limit=1)
                files = [f for f in (rows[0].get("files") or []) if f.get("id")] if rows else []
                if not rows or int(rows[0]["seq"]) != seq or index >= len(files) or self._is_protected(cid):
                    raise ApiError("This file is no longer on WorkAI")
                file = files[index]
                raw = self.api.call("GET", f"im/conversations/{quote(cid)}/files/{quote(file['id'])}", blob=True)
                suffix = Path(str(file.get("fileName") or "")).suffix[1:]
                letters = "".join(c for c in suffix if c.isascii() and c.isalnum())[:10]
                name = hashlib.sha256(f"{cid}/{message_id}".encode("utf-8")).hexdigest()[:32]
                target = account_media_dir(self.account_id, "media") / (f"{name}.{letters}" if letters else name)
                part = target.with_name(target.name + ".part")
                part.write_bytes(raw)
                part.replace(target)
                done({"media_type": media_kind(file), "media_path": str(target), "filename": file.get("fileName")})
            except SignedOut as e:
                done({"error": str(e)})
                self._signed_out()
            except OSError:
                done({"error": "Could not save the file. Check your disk space."})
            except (ApiError, ValueError) as e:
                done({"error": str(e)})

        if self.api:
            self._media.put(run)
        else:
            done({"error": "WorkAI is not connected"})

    # ----------------------------------------------------------------------------------- sign out

    def revoke(self) -> None:
        def run() -> None:
            hint = "Check your WorkAI account page."
            try:
                if not self.api:
                    raise ApiError("This account is not signed in here.")
                token = self.api._token()
                status, raw = http(
                    "PUT", LOGOUT_URL, {"Authorization": f"Bearer {token}", "ClientID": CLIENT_ID}, b"", 20
                )
                if status >= 300:
                    raise ApiError(error_text(status, raw), status)
            except ApiError as e:
                emit_session_revoked(self.account_id, SESSION_FAILED, f"{e} {hint}")
                return
            self.stop.set()
            emit_session_revoked(self.account_id, SESSION_REQUESTED, f"WorkAI received the sign-out request. {hint}")

        self._outbox.put(run)

    def shutdown(self) -> None:
        self.stop.set()
        feed = self._feed
        if feed:
            feed.close()
        for worker in (self._outbox, self._sync, self._media):
            worker.stop()


# ------------------------------------------------------------------------------------ command loop


def main() -> None:
    sessions: dict[str, WorkAISession] = {}
    fallback_id = os.environ.get("SHUTTLE_ACCOUNT_ID")
    while True:
        req = read_line()
        if req is None:
            break
        rtype = req.get("type")
        account_id = req_account_id(req, fallback_id)
        session = sessions.get(account_id) if account_id else None
        cid = str(req.get("conversation_id") or "")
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
            if session:
                session.shutdown()
            sessions[account_id] = session = WorkAISession(account_id, session_credentials(req))
            session.start()
        elif rtype == "shutdown":
            break
        elif session is None:
            if rtype in {"send_message", "send_attachment"}:
                send(
                    {
                        "type": "error",
                        "message": "WorkAI is not connected",
                        "account_id": account_id,
                        "request_id": req.get("request_id"),
                    }
                )
            elif rtype == "revoke_session":
                emit_session_revoked(account_id, SESSION_FAILED, "This account is not signed in here.")
        elif rtype == "submit_auth":
            session.submit(creds(req))
        elif rtype == "revoke_session":
            session.revoke()
        elif rtype == "sync_history":
            session.sync_history()
        elif rtype == "sync_chat":
            session.sync_chat(cid)
        elif rtype == "send_message":
            session.send_text(req)
        elif rtype == "send_attachment":
            session.send_attachment(req)
        elif rtype == "download_media":
            session.download_media(cid, str(req.get("message_id") or ""))
        elif rtype == "mark_read":
            session.mark_read(cid, req.get("message_id"))
        elif rtype == "fetch_avatar":
            session.fetch_avatar(cid)
        elif rtype == "disconnect":
            sessions.pop(account_id, None)
            session.shutdown()
    for session in sessions.values():
        session.shutdown()


if __name__ == "__main__":
    try:
        main()
    except Exception as e:
        emit_error(str(e))
        raise
