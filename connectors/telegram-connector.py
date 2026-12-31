#!/usr/bin/env python3
"""Telegram connector: Shuttle JSON protocol on stdin/stdout, TDLib (tdjson) locally."""

from __future__ import annotations

import asyncio
import base64
import concurrent.futures
import ctypes
import heapq
import inspect
import json
import os
import shutil
import sys
import tempfile
import threading
import time
from collections import deque
from dataclasses import dataclass
from enum import Enum
from pathlib import Path
from typing import Any, Optional

sys.path.insert(0, str(Path(__file__).resolve().parent))

from shuttle_ipc import (
    SESSION_FAILED,
    SESSION_REVOKED,
    account_media_dir,
    account_dir,
    creds,
    data_dir,
    emit_auth,
    emit_error,
    emit_event,
    emit_session_revoked,
    emit_status,
    log,
    now_iso,
    read_line,
    req_account_id,
    secure_mkdir,
    send,
    to_rfc3339,
)

CONNECTOR_ID = "telegram"
VERSION = "1.0.0"
CAPABILITIES = ["text", "media", "read_receipts", "groups", "channels", "calls:audio"]

SESSION_ALERT_ENDED = "telegram_session_ended"
SESSION_ALERT_MESSAGE = (
    "This Telegram login ended. If that was not you, sign out everywhere and check Active "
    "Sessions in Telegram."
)

# Messages read per chat in the background, newest first, one page at a time. Opening a chat
# reads it at once, and HISTORY_MORE further back each time after (see `load_more_history`).
HISTORY_PAGE = 100
HISTORY_CAP = 100
HISTORY_MORE = 200
# Where Telegram keeps the default notification setting of each kind of chat.
NOTIFY_SCOPES = {
    "direct": "notificationSettingsScopePrivateChats",
    "group": "notificationSettingsScopeGroupChats",
    "channel": "notificationSettingsScopeChannelChats",
}
# Rounds of `loadChats` per folder (100 chats each) before the folder is read as it stands.
FOLDER_LOAD_ROUNDS = 30
# This many of the newest chats are read before the rest of the chat list is even loaded.
RECENT_CHATS = 100
# Breathing room between background requests, and how long to wait for one before moving on.
BACKGROUND_PAUSE = 0.1
BACKGROUND_TIMEOUT = 30.0
# Chats fetched per background step when a folder names ones that are not loaded yet.
FOLDER_BATCH = 50
# Pictures fetched without being asked. The app asks for the others as their rows are shown.
EAGER_AVATARS = 200
# Seconds between saves of how far each chat has been read.
OUTBOX_KEEP_SECONDS = 24 * 3600
MARKS_SAVE_EVERY = 30.0


def own_photo_file(info: dict[str, Any]) -> Optional[dict[str, Any]]:
    """The picture file of a `userFullInfo`: the person's own, else the public one, else the shared one."""
    for field in ("personal_photo", "photo", "public_photo"):
        photo = info.get(field)
        sizes = [s for s in (photo or {}).get("sizes") or [] if isinstance(s.get("photo"), dict)]
        if sizes:
            sizes.sort(key=lambda s: int(s.get("width") or 0))
            pick = next((s for s in sizes if int(s.get("width") or 0) >= 160), sizes[-1])
            return pick["photo"]
    return None


def chat_in_list(chat: dict[str, Any]) -> bool:
    """True when the chat sits in the main list or the archive, as Telegram's apps show it."""
    for p in chat.get("positions") or []:
        if not isinstance(p, dict):
            continue
        if (p.get("list") or {}).get("@type") in ("chatListMain", "chatListArchive") and str(p.get("order") or "0") != "0":
            return True
    return False


def fill_colors(fill: Any) -> list[int]:
    """The colours of a `BackgroundFill`, first to last."""
    fill = fill if isinstance(fill, dict) else {}
    if isinstance(fill.get("colors"), list):  # backgroundFillFreeformGradient
        found = fill["colors"]
    elif "color" in fill:
        found = [fill["color"]]
    else:
        found = [fill.get("top_color"), fill.get("bottom_color")]
    return [int(c) & 0xFFFFFF for c in found if isinstance(c, int)]


def folder_list(folder_id: int) -> dict[str, Any]:
    return {"@type": "chatListFolder", "chat_folder_id": folder_id}


def folder_title(info: dict[str, Any]) -> str:
    name = info.get("name")
    if isinstance(name, dict):  # newer TDLib: a formatted text inside a folder name
        name = (name.get("text") or {}).get("text") if isinstance(name.get("text"), dict) else name.get("text")
    return str(name or "").strip() or "Folder"


def data_url(raw: bytes) -> str:
    if raw.startswith(b"\x89PNG"):
        mime = "image/png"
    elif raw[:4] == b"RIFF" and raw[8:12] == b"WEBP":
        mime = "image/webp"
    else:
        mime = "image/jpeg"
    return f"data:{mime};base64,{base64.b64encode(raw).decode()}"


VIEW_ONCE_TEXT = "View once photo, video or voice message. Open it on your phone."


def content_of(message: dict[str, Any]) -> dict[str, Any]:
    """What a message carries. One that disappears after it is opened stays in Telegram: neither
    its picture nor its tiny preview is taken, only a note that it is there."""
    content = message.get("content") or {}
    if content.get("is_secret") or (
        message.get("self_destruct_type") and content.get("@type") != "messageText"
    ):
        return {"@type": "viewOnce"}
    return content


def content_text(content: dict[str, Any]) -> str:
    """Text for a message: the words when there are any, else a short label for what it carries."""
    kind = content.get("@type") or ""
    if kind == "viewOnce" or content.get("is_secret"):
        return VIEW_ONCE_TEXT
    if kind == "messageText":
        return ((content.get("text") or {}).get("text")) or ""
    caption = ((content.get("caption") or {}).get("text")) or ""
    labels = {
        "messagePhoto": "Photo",
        "messageVideo": "Video",
        "messageVideoNote": "Video message",
        "messageVoiceNote": "Voice message",
        "messageAudio": "Audio",
        "messageAnimation": "GIF",
        "messageSticker": "Sticker",
        "messageLocation": "Location",
        "messageContact": "Contact",
        "messagePoll": "Poll",
        "messageCall": "Call",
    }
    if kind == "messageDocument":
        name = (content.get("document") or {}).get("file_name") or ""
        label = f"Document {name}".strip()
    elif kind == "messageSticker":
        emoji = (content.get("sticker") or {}).get("emoji") or ""
        label = f"{emoji} Sticker".strip()
    elif kind in labels:
        label = labels[kind]
    elif kind:
        label = "Message"
    else:
        return caption
    return f"{label}: {caption}" if caption else label


def full_name(user: dict[str, Any]) -> str:
    return " ".join(p for p in (user.get("first_name"), user.get("last_name")) if p).strip()


def last_message_facts(message: dict[str, Any]) -> dict[str, Any]:
    """When a chat last had a message and what it said, so the app can order the chat list
    before the chat's messages are read."""
    if not message or not message.get("date"):
        return {}
    return {
        "preview": content_text(content_of(message)) or None,
        "last_message_at": to_rfc3339(message["date"]),
    }


def load_marks(path: Path) -> dict[int, int]:
    try:
        return {int(k): int(v) for k, v in json.loads(path.read_text(encoding="utf-8")).items()}
    except (OSError, ValueError, AttributeError, TypeError):
        return {}


# Content type -> (field holding the media, key of its TDLib file, the app's media kind).
MEDIA_CONTENT = {
    "messageVideo": ("video", "video", "video"),
    "messageAnimation": ("animation", "animation", "video"),
    "messageVideoNote": ("video_note", "video", "video"),
    "messageVoiceNote": ("voice_note", "voice", "ptt"),
    "messageAudio": ("audio", "audio", "audio"),
    "messageDocument": ("document", "document", "document"),
    "messageSticker": ("sticker", "sticker", "sticker"),
}
DEFAULT_EXT = {"image": ".jpg", "video": ".mp4", "ptt": ".ogg", "audio": ".mp3", "sticker": ".webp"}


def message_media(content: dict[str, Any]) -> Optional[dict[str, Any]]:
    """The viewable or downloadable media of a message: its facts plus the TDLib file.

    None for anything else, including animated (Lottie / WebM) stickers, which keep their label.
    """
    kind = content.get("@type") or ""
    if content.get("is_secret"):
        return None
    if kind == "messagePhoto":
        holder = content.get("photo") or {}
        sizes = [s for s in holder.get("sizes") or [] if isinstance(s, dict) and s.get("photo")]
        if not sizes:
            return None
        best = max(sizes, key=lambda s: (s.get("width") or 0) * (s.get("height") or 0))
        file, media_type = best["photo"], "image"
    elif kind in MEDIA_CONTENT:
        field, file_key, media_type = MEDIA_CONTENT[kind]
        holder = content.get(field) or {}
        file = holder.get(file_key)
        if media_type == "sticker" and (holder.get("format") or {}).get("@type") != "stickerFormatWebp":
            return None
    else:
        return None
    if not isinstance(file, dict) or file.get("id") is None:
        return None
    facts: dict[str, Any] = {"media_type": media_type}
    if holder.get("file_name"):
        facts["filename"] = holder["file_name"]
    mime = "image/jpeg" if media_type == "image" else holder.get("mime_type")
    if mime:
        facts["mime"] = mime
    if holder.get("duration"):
        facts["duration"] = holder["duration"]
    size = file.get("size") or file.get("expected_size")
    if size:
        facts["file_length"] = size
    thumb = (holder.get("minithumbnail") or {}).get("data")
    return {"facts": facts, "file": file, "thumb": thumb}


def find_tdjson() -> Optional[Path]:
    env = os.environ.get("SHUTTLE_TDLIB")
    candidates: list[Path] = []
    if env:
        candidates.append(Path(env))
    here = Path(__file__).resolve().parent
    for name in ("libtdjson.so", "libtdjson.dylib", "tdjson.dll", "tdjson.so"):
        candidates.append(here / "tdlib" / name)
        candidates.append(here / "bin" / "tdlib" / name)
    for c in candidates:
        if c.is_file():
            return c
    return None


class TdJson:
    def __init__(self, lib_path: Path):
        lib = ctypes.CDLL(str(lib_path))
        lib.td_create_client_id.restype = ctypes.c_int
        lib.td_send.restype = None
        lib.td_send.argtypes = [ctypes.c_int, ctypes.c_char_p]
        lib.td_receive.restype = ctypes.c_char_p
        lib.td_receive.argtypes = [ctypes.c_double]
        lib.td_execute.restype = ctypes.c_char_p
        lib.td_execute.argtypes = [ctypes.c_char_p]
        self.lib = lib
        # TDLib logs every request at its default verbosity, and Shuttle forwards stderr to its log.
        lib.td_execute(json.dumps({"@type": "setLogVerbosityLevel", "new_verbosity_level": 1}).encode())
        self.client_id = lib.td_create_client_id()
        # A new client stays silent until its first request; this one makes TDLib start
        # reporting authorization states (waiting for parameters, phone number, ...).
        self.send({"@type": "getOption", "name": "version"})

    def send(self, obj: dict[str, Any]) -> None:
        self.lib.td_send(self.client_id, json.dumps(obj).encode())

    def receive(self, timeout: float = 1.0) -> Optional[dict[str, Any]]:
        raw = self.lib.td_receive(timeout)
        if not raw:
            return None
        return json.loads(raw.decode())

    def execute(self, obj: dict[str, Any]) -> Optional[dict[str, Any]]:
        raw = self.lib.td_execute(json.dumps(obj).encode())
        if not raw:
            return None
        return json.loads(raw.decode())


class Backfill:
    """Everything still to be read from Telegram, newest chats first, one request at a time.

    The app handles connector events strictly in order, so whatever is written ahead of a new
    message delays it. Only one background request is out at any moment, and the next one goes
    after its answer has been written to the app. A large account therefore syncs in the
    background while new messages still arrive right away.
    """

    def __init__(self) -> None:
        self._order: list[tuple[int, int]] = []  # heap of (-last message date, chat id)
        self._chats: dict[int, tuple[int, int]] = {}  # chat id -> (date, read from message id)
        self._recent: set[int] = set()
        self._tasks: deque[Any] = deque()  # lists of TDLib requests, or callables
        self._token = 0
        self._inflight: Optional[int] = None
        self._deadline = 0.0
        self._ready_at = 0.0

    def history(self, chat_id: int, date: int, from_message_id: int = 0) -> None:
        self._chats[chat_id] = (date, from_message_id)
        heapq.heappush(self._order, (-date, chat_id))

    def bump(self, chat_id: int, date: int) -> None:
        """A newer message arrived: a chat still waiting moves up."""
        pending = self._chats.get(chat_id)
        if pending and date > pending[0]:
            self.history(chat_id, date, pending[1])

    def drop(self, chat_id: int) -> None:
        self._chats.pop(chat_id, None)

    def task(self, task: Any) -> None:
        self._tasks.append(task)

    def waiting(self) -> bool:
        return bool(self._chats or self._tasks or self._inflight is not None)

    def answered(self, token: Any, now: float) -> None:
        if token == self._inflight:
            self._inflight = None
            self._ready_at = now + BACKGROUND_PAUSE

    def _newest(self) -> Optional[int]:
        while self._order:
            key, chat_id = self._order[0]
            pending = self._chats.get(chat_id)
            if pending and -key == pending[0]:
                return chat_id
            heapq.heappop(self._order)  # dropped, or moved up since this entry was made
        return None

    def next(self, now: float) -> list[dict[str, Any]]:
        """The requests to send now: at most one step, and none while one is unanswered."""
        if self._inflight is not None and now < self._deadline:
            return []
        self._inflight = None
        if now < self._ready_at:
            return []
        while True:
            chat_id = self._newest()
            recent = chat_id is not None and (
                chat_id in self._recent or len(self._recent) < RECENT_CHATS
            )
            if self._tasks and not recent:
                task = self._tasks.popleft()
                if callable(task):
                    task()
                    continue
                requests = [dict(r) for r in task]
            elif chat_id is not None:
                _, from_id = self._chats.pop(chat_id)
                if len(self._recent) < RECENT_CHATS:
                    self._recent.add(chat_id)
                requests = [history_request(chat_id, from_id)]
            else:
                return []
            self._token += 1
            self._inflight = self._token
            self._deadline = now + BACKGROUND_TIMEOUT
            # The answer to the last request of a step frees the slot.
            requests[-1]["@extra"] = {**requests[-1].get("@extra", {}), "bg": self._token}
            return requests


def history_request(chat_id: int, from_message_id: int) -> dict[str, Any]:
    return {
        "@type": "getChatHistory",
        "chat_id": chat_id,
        "from_message_id": from_message_id,
        "offset": 0,
        "limit": HISTORY_PAGE,
        "only_local": False,
        "@extra": {"history": chat_id, "from": from_message_id},
    }


# ------------------------------------------------------------------- calls

# Telegram's own apps drop a call nobody answered at about this age.
CALL_RING_TIMEOUT = 45.0
# One engine step (opening a device, connecting) may take this long before the call fails.
CALL_MEDIA_TIMEOUT = 30.0
# Telegram voice is Opus: 48 kHz, one channel. The engine captures and plays it itself.
CALL_SAMPLE_RATE = 48000
CALL_CHANNELS = 1
NO_MEDIA_ENGINE = (
    "Telegram calls need the ntgcalls component, which is not installed on this system."
)
NO_VIDEO = (
    "Video calls are not ready in this build yet. An incoming video call can still be "
    "answered without video."
)

# What Telegram says ended a call, as the status the app shows.
DISCARD_STATUS = {
    "callDiscardReasonMissed": "missed",
    "callDiscardReasonDeclined": "rejected",
    "callDiscardReasonDisconnected": "ended",
    "callDiscardReasonHungUp": "ended",
    "callDiscardReasonEmpty": "ended",
}

# How many declined call ids are remembered, so a second update for one does not ring again.
DECLINED_CAP = 32


class CallPhase(str, Enum):
    """Where one call is. Every update moves it to exactly one of these, or it stays put."""

    RINGING_OUT = "ringing_out"
    RINGING_IN = "ringing_in"
    EXCHANGING_KEYS = "exchanging_keys"
    CONNECTING = "connecting"
    CONNECTED = "connected"
    ENDED = "ended"


@dataclass
class Call:
    call_id: int
    user_id: int
    direction: str  # "inbound" or "outbound"
    mode: str  # "audio" or "video"
    phase: CallPhase
    remote_name: Optional[str] = None
    connected_at: Optional[float] = None
    # Whether the engine was given this call, so only then is it told to stop.
    media_open: bool = False


class CallMediaError(RuntimeError):
    """The media engine refused or failed a step. The message is safe to show as it is."""


def find_ntgcalls() -> Any:
    """The ntgcalls engine, or None where it is not installed.

    It is an optional component: it ships wheels for Linux and Windows on x86_64 and for macOS
    on arm64 only, so a build must run without it and say so when a call is asked for.
    """
    try:
        import ntgcalls
    except Exception:
        return None
    return ntgcalls


def rtc_servers(module: Any, servers: list[dict[str, Any]]) -> list[Any]:
    """The call's servers as TDLib lists them, in the engine's own shape."""
    found = []
    for server in servers:
        if not isinstance(server, dict):
            continue
        kind = server.get("type") or {}
        webrtc = kind.get("@type") == "callServerTypeWebrtc"
        tag = base64.b64decode(kind.get("peer_tag") or "")
        found.append(
            module.RTCServer(
                int(server.get("id") or 0),
                str(server.get("ip_address") or ""),
                str(server.get("ipv6_address") or ""),
                int(server.get("port") or 0),
                (kind.get("username") or None) if webrtc else None,
                (kind.get("password") or None) if webrtc else None,
                bool(webrtc and kind.get("supports_turn")),
                bool(webrtc and kind.get("supports_stun")),
                bool(kind.get("is_tcp")),
                tag or None,
            )
        )
    return found


class CallMedia:
    """The ntgcalls engine, on a loop thread of its own.

    Every engine method hands back a future made for the loop that called it, so all of them run
    on this thread and `submit` carries the answer back to the connector's own thread.
    """

    def __init__(self, module: Any, on_signaling: Any, on_connection: Any):
        self.module = module
        self._on_signaling = on_signaling
        self._on_connection = on_connection
        self._loop: Optional[asyncio.AbstractEventLoop] = asyncio.new_event_loop()
        self._started = threading.Event()
        self._api: Any = None
        self._failure = ""
        self._thread: Optional[threading.Thread] = threading.Thread(
            target=self._run, name="telegram-call-media", daemon=True
        )
        self._thread.start()
        if not self._started.wait(10) or self._failure:
            message = self._failure or "The call engine did not start"
            self.close()
            raise CallMediaError(message)
        # What this engine can carry, as the call protocol TDLib negotiates with.
        self.protocol = module.NTgCalls.get_protocol()

    def _run(self) -> None:
        loop = self._loop
        assert loop is not None
        asyncio.set_event_loop(loop)
        try:
            api = self.module.NTgCalls()
            api.on_signaling_data(
                lambda user_id, data: self._on_signaling(int(user_id), bytes(data))
            )
            api.on_connection_change(
                lambda user_id, info: self._on_connection(int(user_id), info.state)
            )
        except Exception as e:
            self._failure = str(e) or e.__class__.__name__
            self._started.set()
            return
        self._api = api
        self._started.set()
        try:
            loop.run_forever()
        finally:
            loop.close()

    @staticmethod
    async def _awaited(step: Any) -> Any:
        result = step()
        if inspect.isawaitable(result):
            result = await result
        return result

    def submit(self, method: str, *args: Any, timeout: float = CALL_MEDIA_TIMEOUT) -> Any:
        """Run one engine method on its loop and wait for the answer."""
        loop, api = self._loop, self._api
        if loop is None or api is None:
            raise CallMediaError("The call engine is not running")
        pending = asyncio.run_coroutine_threadsafe(
            self._awaited(lambda: getattr(api, method)(*args)), loop
        )
        try:
            return pending.result(timeout)
        except concurrent.futures.TimeoutError as e:
            raise CallMediaError("The call engine stopped answering") from e
        except Exception as e:
            raise CallMediaError(str(e) or e.__class__.__name__) from e

    def versions(self) -> list[str]:
        return [str(v) for v in self.protocol.library_versions]

    def call_protocol(self) -> dict[str, Any]:
        """What this engine can carry, in the shape TDLib's call protocol wants."""
        return {
            "@type": "callProtocol",
            "udp_p2p": True,
            "udp_reflector": True,
            "min_layer": int(self.protocol.min_layer),
            "max_layer": int(self.protocol.max_layer),
            "library_versions": self.versions(),
        }

    def device_metadata(self) -> tuple[str, str]:
        """The engine's own microphone and speaker strings. A DEVICE source needs them as they are."""
        found = self.module.NTgCalls.get_media_devices()
        microphones = list(getattr(found, "microphone", None) or [])
        speakers = list(getattr(found, "speaker", None) or [])
        return (
            str(getattr(microphones[0], "metadata", "")) if microphones else "",
            str(getattr(speakers[0], "metadata", "")) if speakers else "",
        )

    def description(self) -> tuple[Any, Any]:
        """What the engine sends and what it plays, both from this computer's own devices."""
        module = self.module
        microphone, speaker = self.device_metadata()
        sent = module.AudioDescription(
            module.MediaSource.DEVICE, CALL_SAMPLE_RATE, CALL_CHANNELS, microphone, False
        )
        # The engine keys incoming audio to the microphone slot of a playback description and
        # reads the device's kind from its metadata, so the speaker sits in that slot.
        played = module.AudioDescription(
            module.MediaSource.DEVICE, CALL_SAMPLE_RATE, CALL_CHANNELS, speaker, False
        )
        return (
            module.MediaDescription(sent, None, None, None),
            module.MediaDescription(played, None, None, None),
        )

    def open(
        self,
        call: Call,
        servers: list[Any],
        key: bytes,
        allow_p2p: bool,
        custom_parameters: Optional[str],
    ) -> None:
        """Start the media for a call Telegram has made ready."""
        capture, playback = self.description()
        self.submit("create_p2p_call", call.user_id)
        self.submit("set_stream_sources", call.user_id, self.module.StreamMode.CAPTURE, capture)
        self.submit("set_stream_sources", call.user_id, self.module.StreamMode.PLAYBACK, playback)
        # TDLib did the key exchange itself and mentions the finished key, so the engine is told
        # to skip its own (that is what skip_exchange is for).
        self.submit("skip_exchange", call.user_id, key, call.direction == "outbound")
        self.submit(
            "connect_p2p",
            call.user_id,
            servers,
            self.versions(),
            allow_p2p,
            custom_parameters,
        )

    def stop(self, user_id: int) -> None:
        # Ending a call must not hold the connector's shutdown for the engine's full budget.
        self.submit("stop", user_id, timeout=5.0)

    def signaling(self, user_id: int, data: bytes) -> None:
        self.submit("send_signaling_data", user_id, data)

    def mute(self, user_id: int, muted: bool) -> None:
        self.submit("mute" if muted else "unmute", user_id)

    def close(self) -> None:
        """Stop the loop and wait for its thread, so nothing of the engine outlives this process."""
        loop, self._loop = self._loop, None
        self._api = None
        thread, self._thread = self._thread, None
        if loop is not None:
            loop.call_soon_threadsafe(loop.stop)
        if thread is not None:
            thread.join(5.0)


class CallRegistry:
    """Every call this account has, folded from TDLib updates and the engine's callbacks.

    Telegram allows one call per account, so `_calls` holds at most one live call, and `_placing`
    covers the moment between `createCall` and the update that names its id. TDLib updates are
    folded on the session thread; the engine's callbacks arrive on other threads and are queued
    by `deliver`, then folded by `on_event` on that same session thread.
    """

    def __init__(self, session: "TelegramSession"):
        self.session = session
        self._calls: dict[int, Call] = {}
        self._placing: Optional[tuple[int, str]] = None  # (user id, mode) until TDLib names it
        self._declined: set[int] = set()
        self._events: deque[tuple[str, int, Any]] = deque()
        self._events_lock = threading.Lock()
        self._media: Optional[CallMedia] = None
        self._media_error = ""
        self._ring_timer: Optional[threading.Timer] = None

    # ---------------------------------------------------------------- public

    def live(self) -> bool:
        return bool(self._calls or self._placing)

    def waiting(self) -> bool:
        return bool(self._events)

    def deliver(self, kind: str, call_id: int, value: Any) -> None:
        """Queue one engine callback for the session thread. Safe from any thread."""
        with self._events_lock:
            self._events.append((kind, call_id, value))

    def take(self) -> Optional[tuple[str, int, Any]]:
        with self._events_lock:
            if not self._events:
                return None
            return self._events.popleft()

    def start(self, remote_id: str, mode: str) -> None:
        """Place a call to one chat."""
        if self.session.td is None or not self.session.ready:
            self._error("", remote_id, "outbound", mode, "Telegram is not connected")
            return
        try:
            user_id = int(remote_id)
        except (TypeError, ValueError):
            self._error("", remote_id, "outbound", mode, f"invalid telegram chat id: {remote_id}")
            return
        if mode == "video":
            self._error("", remote_id, "outbound", mode, NO_VIDEO)
            return
        if self.live():
            self._error("", remote_id, "outbound", mode, "Another call is already in progress")
            return
        media = self.media()
        if media is None:
            self._error("", remote_id, "outbound", mode, self._media_error or NO_MEDIA_ENGINE)
            return
        # The call id arrives with TDLib's first update, which is what rings for the person.
        self._placing = (user_id, mode)
        self.session.td.send(
            {
                "@type": "createCall",
                "user_id": user_id,
                "protocol": media.call_protocol(),
                "is_video": False,
                "@extra": {"call_create": user_id},
            }
        )

    def accept(self, call_id: str) -> None:
        live = self._find(call_id)
        if live is None or live.phase is not CallPhase.RINGING_IN:
            self._error(call_id, "", "inbound", "audio", "That call is no longer ringing")
            return
        media = self.media()
        if media is None or self.session.td is None:
            self._discard(live, is_disconnected=False)
            self._finish(live, "error", self._media_error or NO_MEDIA_ENGINE)
            return
        self.session.td.send(
            {
                "@type": "acceptCall",
                "call_id": live.call_id,
                "protocol": media.call_protocol(),
                "@extra": {"call_accept": live.call_id},
            }
        )
        self._enter(live, CallPhase.EXCHANGING_KEYS)

    def reject(self, call_id: str) -> None:
        live = self._find(call_id)
        if live is None:
            self._error(call_id, "", "inbound", "audio", "That call is no longer ringing")
            return
        self._discard(live, is_disconnected=False)
        self._finish(live, "rejected")

    def hangup(self, call_id: str) -> None:
        live = self._find(call_id)
        if live is None:
            # The call was asked for but Telegram has not named it yet: the update that does is
            # declined when it arrives.
            self._placing = None
            return
        self._discard(live, is_disconnected=True)
        self._finish(live, "ended")

    def mute(self, call_id: str, muted: bool) -> None:
        live = self._find(call_id)
        media = self._media
        if live is None or media is None or live.phase is not CallPhase.CONNECTED:
            return
        try:
            media.mute(live.user_id, muted)
        except CallMediaError as e:
            log(CONNECTOR_ID, f"call mute: {e}")

    def shutdown(self) -> None:
        self._placing = None
        for live in list(self._calls.values()):
            self._discard(live, is_disconnected=True)
            self._finish(live, "ended")
        media, self._media = self._media, None
        if media is not None:
            media.close()

    # ------------------------------------------------------ TDLib's updates

    def on_call(self, call: dict[str, Any]) -> None:
        """Fold one `updateCall`."""
        try:
            call_id = int(call.get("id"))
        except (TypeError, ValueError):
            return
        if call_id in self._declined:
            return
        state = call.get("state") or {}
        kind = state.get("@type") or ""
        live = self._calls.get(call_id)
        if live is None:
            # Only a call arriving now can be opened; anything else was named before this
            # process saw it (a call that outlived a restart) and has no state to fold.
            if kind != "callStatePending":
                return
            live = self._open(call, call_id)
            if live is None:
                return
        if kind == "callStateExchangingKeys":
            if live.phase in (CallPhase.RINGING_OUT, CallPhase.RINGING_IN, CallPhase.CONNECTING):
                self._enter(live, CallPhase.EXCHANGING_KEYS)
        elif kind == "callStateReady":
            if not live.media_open:
                self._connect(live, state)
        elif kind == "callStateDiscarded":
            reason = (state.get("reason") or {}).get("@type") or ""
            self._finish(live, DISCARD_STATUS.get(reason, "ended"))
        elif kind == "callStateError":
            message = (state.get("error") or {}).get("message") or "Telegram ended the call"
            self._finish(live, "error", message)
        # callStatePending only rings (the open above), and callStateHangingUp is a call already
        # on its way out, whose discard follows.

    def on_create_reply(self, event: dict[str, Any], user_id: int) -> None:
        if event.get("@type") == "ok":
            return
        placing, self._placing = self._placing, None
        message = str(event.get("message") or "Telegram refused the call")
        self._error("", str(user_id), "outbound", placing[1] if placing else "audio", message)

    def on_accept_reply(self, event: dict[str, Any], call_id: int) -> None:
        if event.get("@type") == "ok":
            return
        live = self._calls.get(call_id)
        message = str(event.get("message") or "Telegram refused the call")
        if live is None:
            self._error(str(call_id), "", "inbound", "audio", message)
            return
        self._discard(live, is_disconnected=False)
        self._finish(live, "error", message)

    def on_discard_reply(self, event: dict[str, Any]) -> None:
        # The call is already reported ended; a refusal here can only be logged.
        if event.get("@type") != "ok":
            log(CONNECTOR_ID, f"discard call: {event.get('message')}")

    def on_signaling(self, call_id: Any, payload: Any) -> None:
        """Fold one `updateNewCallSignalingData` into the engine."""
        try:
            live = self._calls.get(int(call_id))
        except (TypeError, ValueError):
            return
        media = self._media
        if live is None or media is None or live.phase not in (
            CallPhase.CONNECTING,
            CallPhase.CONNECTED,
        ):
            return
        try:
            media.signaling(live.user_id, base64.b64decode(payload or ""))
        except (CallMediaError, ValueError) as e:
            log(CONNECTOR_ID, f"call signaling in: {e}")

    # ----------------------------------------------------- engine's events

    def on_event(self, kind: str, call_id: int, value: Any) -> None:
        """Fold one queued engine callback, on the session thread."""
        if kind == "timeout":
            live = self._calls.get(call_id)
            if live is not None and live.phase in (CallPhase.RINGING_OUT, CallPhase.RINGING_IN):
                self._discard(live, is_disconnected=False)
                self._finish(live, "missed")
            return
        live = next(
            (call for call in self._calls.values() if call.user_id == call_id),
            None,
        )
        if live is None:
            return
        if kind == "signaling":
            if self.session.td is None:
                return
            self.session.td.send(
                {
                    "@type": "sendCallSignalingData",
                    "call_id": live.call_id,
                    "data": base64.b64encode(value).decode(),
                }
            )
        elif kind == "connection":
            self._on_connection(live, value)

    def _on_connection(self, live: Call, state: Any) -> None:
        name = getattr(state, "name", str(state))
        if name == "CONNECTED":
            if live.phase is CallPhase.CONNECTED:
                return
            live.connected_at = time.monotonic()
            self._enter(live, CallPhase.CONNECTED)
            emit_event(self.session.account_id, "call.connected", self._payload(live, "connected"))
            return
        if name in ("FAILED", "TIMEOUT", "CLOSED"):
            self._discard(live, is_disconnected=True)
            if live.phase is CallPhase.CONNECTED:
                self._finish(live, "ended")
            else:
                self._finish(live, "error", "The call could not connect. Check your network.")
            return
        self._enter(live, CallPhase.CONNECTING)

    # ------------------------------------------------------------- internals

    def media(self) -> Optional[CallMedia]:
        """The engine, started the first time a call needs it."""
        if self._media is not None or self._media_error:
            return self._media
        module = find_ntgcalls()
        if module is None:
            self._media_error = NO_MEDIA_ENGINE
            return None
        try:
            self._media = CallMedia(
                module,
                self.deliver_signaling,
                self.deliver_connection,
            )
        except Exception as e:
            self._media = None
            self._media_error = f"Telegram calls could not start ({e})"
        return self._media

    def deliver_signaling(self, user_id: int, data: bytes) -> None:
        self.deliver("signaling", user_id, data)

    def deliver_connection(self, user_id: int, state: Any) -> None:
        self.deliver("connection", user_id, state)

    def _open(self, call: dict[str, Any], call_id: int) -> Optional[Call]:
        """Register a call TDLib has just named, or decline it when one is already running."""
        user_id = int(call.get("user_id") or 0)
        mode = "video" if call.get("is_video") else "audio"
        name = self.session.remote_name(user_id)
        if call.get("is_outgoing"):
            placing = self._placing
            if placing is None or placing[0] != user_id:
                # Not a call this session placed: one that outlived a restart, or one the person
                # ended before Telegram named it. Either way this side cannot carry it.
                self._decline(call_id, mode == "video")
                return None
            self._placing = None
            live = Call(call_id, user_id, "outbound", mode, CallPhase.RINGING_OUT, name)
        else:
            if self.live():
                self._decline(call_id, mode == "video")
                return None
            if self.media() is None:
                self._decline(call_id, mode == "video")
                self._error(
                    str(call_id), str(user_id), "inbound", mode, self._media_error or NO_MEDIA_ENGINE
                )
                return None
            live = Call(call_id, user_id, "inbound", mode, CallPhase.RINGING_IN, name)
        self._calls[call_id] = live
        emit_event(self.session.account_id, "call.ringing", self._payload(live, "ringing"))
        self._ring_timer = threading.Timer(
            CALL_RING_TIMEOUT, self.deliver, args=("timeout", call_id, None)
        )
        self._ring_timer.daemon = True
        self._ring_timer.start()
        return live

    def _connect(self, live: Call, state: dict[str, Any]) -> None:
        """Telegram has a key and servers: hand them to the engine and connect."""
        media = self.media()
        if media is None or self.session.td is None:
            self._discard(live, is_disconnected=True)
            self._finish(live, "error", self._media_error or NO_MEDIA_ENGINE)
            return
        self._enter(live, CallPhase.CONNECTING)
        try:
            key = base64.b64decode(state.get("encryption_key") or "")
            if not key:
                raise CallMediaError("Telegram did not send the call's encryption key")
            # From here on the engine may hold a call context, even if a later step fails, so it
            # is the one to stop.
            live.media_open = True
            media.open(
                live,
                rtc_servers(media.module, list(state.get("servers") or [])),
                key,
                bool(state.get("allow_p2p")),
                state.get("custom_parameters") or None,
            )
        except (CallMediaError, ValueError) as e:
            self._discard(live, is_disconnected=True)
            self._finish(live, "error", f"Telegram could not start the call audio ({e})")

    def _find(self, call_id: str) -> Optional[Call]:
        """The call a request names: its id, or the one call this account is on.

        The core names the call it starts itself, and its own id reaches the connector before
        the one Telegram gave that call is known back. There is one call per account, so an id
        this connector has not issued can only mean that call.
        """
        try:
            found = self._calls.get(int(call_id))
        except (TypeError, ValueError):
            found = None
        if found is None and len(self._calls) == 1:
            return next(iter(self._calls.values()))
        return found

    def _enter(self, live: Call, phase: CallPhase) -> None:
        if phase is not CallPhase.CONNECTED:
            self._stop_timer()  # nobody is waiting to be answered once the call is under way
        live.phase = phase

    def _finish(self, live: Call, status: str, message: Optional[str] = None) -> None:
        """End one call once: forget it, stop the media, and say how it ended."""
        if self._calls.pop(live.call_id, None) is None:
            return
        live.phase = CallPhase.ENDED
        self._stop_timer()
        self._stop_media(live)
        if message is None:
            emit_event(self.session.account_id, "call.ended", self._payload(live, status))
            return
        payload = self._payload(live, "error")
        payload["message"] = message
        emit_event(self.session.account_id, "call.error", payload)

    def _stop_media(self, live: Call) -> None:
        media = self._media
        if media is None or not live.media_open:
            return
        live.media_open = False
        try:
            media.stop(live.user_id)
        except CallMediaError as e:
            log(CONNECTOR_ID, f"call stop: {e}")

    def _stop_timer(self) -> None:
        if self._ring_timer is not None:
            self._ring_timer.cancel()
            self._ring_timer = None

    def _discard(self, live: Call, is_disconnected: bool) -> None:
        """Tell Telegram the call is over (or that this side never took it)."""
        if self.session.td is None:
            return
        duration = 0
        if is_disconnected and live.connected_at is not None:
            duration = int(max(0.0, time.monotonic() - live.connected_at))
        self.session.td.send(
            {
                "@type": "discardCall",
                "call_id": live.call_id,
                "is_disconnected": is_disconnected,
                "duration": duration,
                "is_video": live.mode == "video",
                "connection_id": 0,
                "@extra": {"call_discard": live.call_id},
            }
        )

    def _decline(self, call_id: int, is_video: bool) -> None:
        """Refuse a call that arrived while this account is busy."""
        self._declined.add(call_id)
        if len(self._declined) > DECLINED_CAP:
            self._declined.pop()  # the oldest ids are the least likely to report back again
        if self.session.td is None:
            return
        self.session.td.send(
            {
                "@type": "discardCall",
                "call_id": call_id,
                "is_disconnected": False,
                "duration": 0,
                "is_video": is_video,
                "connection_id": 0,
                "@extra": {"call_discard": call_id},
            }
        )

    def _payload(self, live: Call, status: str) -> dict[str, Any]:
        return {
            "account_id": self.session.account_id,
            "call_id": str(live.call_id),
            "conversation_id": str(live.user_id),
            "direction": live.direction,
            "mode": live.mode,
            "status": status,
            "remote_id": str(live.user_id),
            "remote_name": live.remote_name,
        }

    def _error(
        self, call_id: str, conversation_id: str, direction: str, mode: str, message: str
    ) -> None:
        emit_event(
            self.session.account_id,
            "call.error",
            {
                "account_id": self.session.account_id,
                "call_id": call_id,
                "conversation_id": conversation_id,
                "direction": direction,
                "mode": mode,
                "status": "error",
                "message": message,
            },
        )


class TelegramSession:
    def __init__(self, account_id: str, credentials: dict[str, Any]):
        self.account_id = account_id
        self.credentials = dict(credentials)
        self.stop = threading.Event()
        self.ready = False
        self.td: Optional[TdJson] = None
        self.dir = account_dir(CONNECTOR_ID, account_id)
        self._lock = threading.RLock()
        self._backfill = Backfill()
        # Newest message already read per chat, kept between runs so a restart only fetches
        # what is new. `_current` are the chats known to be complete up to now.
        self._marks_path = self.dir / "backfill.json"
        self._marks: dict[int, int] = load_marks(self._marks_path)
        self._marks_dirty = False
        self._marks_saved_at = time.monotonic()
        self._current: set[int] = set()
        self._urgent: set[int] = set()  # chats opened by the user: read without queueing
        self._dates: dict[int, int] = {}
        self._chat_facts: dict[int, dict[str, str]] = {}
        self._eager_avatars: set[int] = set()
        self._user_names: dict[int, str] = {}  # TDLib reports a user before any message of theirs
        self._user_phones: dict[int, str] = {}  # phone numbers TDLib exposes for users
        self._history_count: dict[int, int] = {}
        self._history_requested: set[int] = set()
        self._history_seen: dict[int, set[int]] = {}
        self._history_cap: dict[int, int] = {}
        # The database key the core derived. A fresh database starts unencrypted and is migrated
        # once the login is Ready: TDLib refuses setDatabaseEncryptionKey before that (401).
        self._db_key = str(self.credentials.get("database_encryption_key") or "")
        self._db_key_marker = self.dir / "db-encrypted"
        self._db_key_wanted = False
        self._db_key_pending = False
        self._db_key_deferred = False
        # A database restored from another install is sealed under that install's key until it is
        # re-keyed; the core sends it until this account reports `database_key_current`.
        self._db_key_previous = str(self.credentials.get("database_encryption_key_previous") or "")
        self._db_parameters_key = ""
        self._db_parameters_tried: set[str] = set()
        # A login that has been Ready once can end later: that transition is the alert below,
        # unless this process asked Telegram to log out.
        self._ever_ready = False
        self._revoking = False
        self._ended_alerted = False
        self._revoke_terminate = False
        self._revoke_other_error = ""
        self._revoke_lock = threading.Lock()
        self._revoke_done = False
        self._revoke_logging_out = False
        self._revoke_logout_acked = False
        self._revoke_timer: Optional[threading.Timer] = None
        # Telegram chat folders: folder id -> chat ids inside it, and what was last told to the app.
        self._folder_members: dict[int, set[int]] = {}
        self._folder_ids_sent: dict[int, tuple[str, ...]] = {}
        self._chats_emitted: set[int] = set()
        # Whether each chat is pinned at the top of Telegram's main list or archive.
        self._pinned: dict[int, bool] = {}
        self._history_done: set[int] = set()
        # TDLib file id -> what is waiting for that picture ("account" or "chat:<id>").
        self._avatar_wait: dict[int, list[str]] = {}
        self._user_photo: dict[int, dict[str, Any]] = {}
        self._sender_asked: set[int] = set()
        # Files handed to TDLib for upload, by the temporary id of their message.
        self._uploads: dict[int, Path] = {}
        self._sending: dict[int, dict[str, Any]] = {}
        self._sent_early: dict[int, dict[str, Any]] = {}
        self._chat_photo: dict[int, dict[str, Any]] = {}
        # The background and theme set for each chat, the settings of the themes Telegram names by
        # an emoji, and what the app was last told, kept between runs so nothing is told twice.
        self._backgrounds: dict[int, Any] = {}
        self._themes: dict[int, Any] = {}
        self._emoji_themes: dict[str, dict[str, Any]] = {}
        self._looks_path = self.dir / "looks.json"
        self._looks: dict[str, Any] = self._load_looks()
        # How each chat is muted on Telegram, how each kind of chat is by default, and the chats the
        # app was last told are muted, kept between runs.
        self._notify: dict[int, dict[str, Any]] = {}
        self._notify_default: dict[str, bool] = {}
        self._muted_path = self.dir / "muted.json"
        self._muted: set[str] = self._load_muted()
        self._calls = CallRegistry(self)

    def start(self) -> None:
        lib = find_tdjson()
        if lib is None:
            raise FileNotFoundError(
                "TDLib (tdjson) not found. Run ./connectors/tdlib/fetch.sh or set SHUTTLE_TDLIB."
            )
        self._clean_outbox()
        self.td = TdJson(lib)
        threading.Thread(target=self._loop, daemon=True).start()

    def _clean_outbox(self) -> None:
        """Drop upload copies a crash left behind. TDLib resumes recent uploads, so those stay."""
        try:
            for folder in (self.dir / "outbox").iterdir():
                if time.time() - folder.stat().st_mtime > OUTBOX_KEEP_SECONDS:
                    shutil.rmtree(folder, ignore_errors=True)
        except OSError:
            pass

    def _loop(self) -> None:
        assert self.td
        while not self.stop.is_set():
            # Wake up often while there is background work or a call, so it keeps moving when
            # quiet.
            busy = self._backfill.waiting() or self._calls.live() or self._calls.waiting()
            event = self.td.receive(0.05 if busy else 1.0)
            try:
                with self._lock:
                    if event:
                        self._handle(event)
                    else:
                        self._drain_calls()
                    now = time.monotonic()
                    if self.ready:
                        self._pump(now)
                    if self._marks_dirty and now - self._marks_saved_at >= MARKS_SAVE_EVERY:
                        self._save_marks()
            except Exception as e:
                log(CONNECTOR_ID, f"event error: {e}")

    def _pump(self, now: float) -> None:
        """Send the next background request, if it is time for one."""
        if not self.td:
            return
        for request in self._backfill.next(now):
            self.td.send(request)

    def _save_marks(self) -> None:
        self._marks_dirty = False
        self._marks_saved_at = time.monotonic()
        try:
            part = self._marks_path.with_name(self._marks_path.name + ".part")
            part.write_text(json.dumps({str(k): v for k, v in self._marks.items()}), encoding="utf-8")
            part.replace(self._marks_path)
        except OSError as e:
            log(CONNECTOR_ID, f"backfill state: {e}")

    def _handle(self, event: dict[str, Any]) -> None:
        tag = event.get("@extra")
        try:
            self._route(event, tag)
            self._drain_calls()
        finally:
            # Only now, with the answer written out, may the next background request go.
            if isinstance(tag, dict) and "bg" in tag:
                self._backfill.answered(tag["bg"], time.monotonic())

    def _drain_calls(self) -> None:
        """Fold the engine's queued callbacks here, on the session thread, never in the callback."""
        while True:
            item = self._calls.take()
            if item is None:
                return
            try:
                self._calls.on_event(*item)
            except Exception as e:
                log(CONNECTOR_ID, f"call event: {e}")

    def _route(self, event: dict[str, Any], tag: Any) -> None:
        extra = event.get("@type") or ""
        if isinstance(tag, dict) and "revoke_other" in tag:
            self._on_revoke_other(event)
            return
        if isinstance(tag, dict) and "revoke" in tag:
            self._on_logout_reply(event)
            return
        if isinstance(tag, dict) and "tdlib_parameters" in tag:
            self._on_tdlib_parameters(event)
            return
        if isinstance(tag, dict) and "db_key" in tag:
            self._on_db_key(event)
            return
        if isinstance(tag, dict) and "call_create" in tag:
            self._calls.on_create_reply(event, int(tag["call_create"]))
            return
        if isinstance(tag, dict) and "call_accept" in tag:
            self._calls.on_accept_reply(event, int(tag["call_accept"]))
            return
        if isinstance(tag, dict) and "call_discard" in tag:
            self._calls.on_discard_reply(event)
            return
        if isinstance(tag, dict) and "me_photo" in tag:
            if extra == "userFullInfo":
                self._want_avatar("account", own_photo_file(event))
            return
        if isinstance(tag, dict) and "chat_list" in tag:
            if extra == "ok":  # more chats were loaded; an error means the list is complete
                self._load_chat_list(tag["chat_list"])
            return
        if isinstance(tag, dict) and "history" in tag:
            if extra == "messages":
                self._on_history_page(event, tag)
                return
            self._urgent.discard(int(tag["history"]))  # failed: the error is handled below
        if isinstance(tag, dict) and "folder" in tag:
            self._on_folder_reply(event, tag)
            return
        if isinstance(tag, dict) and "outbox_read" in tag:
            if extra == "message" and event.get("date"):
                self._emit_outbox_read(int(tag["outbox_read"]), int(event["date"]))
            return  # an error means that message is gone: nothing to tick
        if isinstance(tag, dict) and "media" in tag:
            self._on_media_reply(event, tag)
            return
        if isinstance(tag, dict) and "send" in tag:
            self._on_send_reply(event, tag)
            return
        if extra == "updateAuthorizationState":
            self._on_auth(event.get("authorization_state") or {})
        elif extra == "updateCall":
            self._calls.on_call(event.get("call") or {})
        elif extra == "updateNewCallSignalingData":
            self._calls.on_signaling(event.get("call_id"), event.get("data"))
        elif extra == "updateNewMessage":
            message = event.get("message") or {}
            # Our own message is announced under a temporary id first; the final one follows.
            if not message.get("sending_state"):
                self._on_message(message)
        elif extra in {"updateMessageSendSucceeded", "updateMessageSendFailed"}:
            self._on_send_done(event)
        elif extra == "updateChatReadOutbox":
            # The other side read our messages up to this id: look its date up, since the
            # app matches by time and Telegram has no separate "delivered" tick.
            chat_id, up_to = event.get("chat_id"), event.get("last_read_outbox_message_id")
            if chat_id is not None and up_to and self.td:
                self.td.send(
                    {
                        "@type": "getMessage",
                        "chat_id": int(chat_id),
                        "message_id": int(up_to),
                        "@extra": {"outbox_read": int(chat_id)},
                    }
                )
        elif extra == "updateChatLastMessage":
            self._on_last_message(event)
        elif extra == "updateNewChat":
            chat = event.get("chat") or {}
            if isinstance(chat, dict) and chat.get("id") is not None:
                self._emit_chat(chat)
        elif extra == "chats":
            for cid in event.get("chat_ids") or []:
                try:
                    self._request_chat(int(cid))
                except (TypeError, ValueError):
                    continue
        elif extra == "chat":
            self._emit_chat(event)
        elif extra == "user":
            self._on_me(event)
        elif extra == "updateUser":
            self._on_user(event.get("user") or {})
        elif extra == "updateChatPhoto":
            chat_id = event.get("chat_id")
            photo = event.get("photo")
            if chat_id is not None and isinstance(photo, dict):
                self._on_chat_photo(int(chat_id), photo)
        elif extra == "updateChatBackground":
            self._on_look(event.get("chat_id"), self._backgrounds, event.get("background"))
        elif extra == "updateChatNotificationSettings":
            if event.get("chat_id") is not None:
                self._notify[int(event["chat_id"])] = event.get("notification_settings") or {}
                self._tell_muted(int(event["chat_id"]))
        elif extra == "updateScopeNotificationSettings":
            self._on_notify_default((event.get("scope") or {}).get("@type"), event.get("notification_settings"))
        elif extra == "scopeNotificationSettings":
            self._on_notify_default(tag.get("scope") if isinstance(tag, dict) else None, event)
        elif extra == "updateChatTheme":
            self._on_look(event.get("chat_id"), self._themes, event.get("theme"))
        elif extra == "updateEmojiChatThemes":
            self._on_emoji_themes(event.get("chat_themes") or [])
        elif extra == "updateChatFolders":
            self._on_folders(event)
        elif extra == "updateChatPosition":
            self._on_position(event.get("chat_id"), event.get("position") or {})
        elif extra == "updateChatAddedToList":
            self._set_member(event.get("chat_id"), event.get("chat_list") or {}, True)
        elif extra == "updateChatRemovedFromList":
            self._set_member(event.get("chat_id"), event.get("chat_list") or {}, False)
        elif extra == "updateFile":
            self._on_file(event.get("file") or {})
        elif extra == "file":
            self._on_file(event)
        elif extra == "messages":
            self._on_history_page(event, {})
        elif extra == "error":
            message = event.get("message") or json.dumps(event)
            if self.ready and "access the chat" in message:
                return  # a chat we are not a member of (for example in a shared folder): expected
            if self.ready:
                # One request failed (a chat we cannot read, a picture that is gone): the account
                # itself is fine, so do not flip it to an error state.
                log(CONNECTOR_ID, f"request failed: {message}")
            else:
                emit_error(message, self.account_id)

    def _send_tdlib_parameters(self, key: str) -> None:
        api_id = self.credentials.get("api_id") or os.environ.get("SHUTTLE_TELEGRAM_API_ID")
        api_hash = self.credentials.get("api_hash") or os.environ.get("SHUTTLE_TELEGRAM_API_HASH")
        assert self.td
        request: dict[str, Any] = {
            "@type": "setTdlibParameters",
            "database_directory": str(self.dir / "td.bin"),
            "files_directory": str(self.dir / "files"),
            "use_file_database": True,
            "use_chat_info_database": True,
            "use_message_database": True,
            "use_secret_chats": False,
            "api_id": int(api_id),
            "api_hash": str(api_hash),
            "system_language_code": "en",
            "device_model": "Fedchat",
            "system_version": "desktop",
            "application_version": VERSION,
            "@extra": {"tdlib_parameters": True},
        }
        if key:
            request["database_encryption_key"] = key
        self._db_parameters_key = key
        self._db_parameters_tried.add(key)
        self.td.send(request)

    def _store_is_fresh(self) -> bool:
        """True when TDLib has never written a database here: nothing to migrate, so key it at once."""
        folder = self.dir / "td.bin"
        try:
            return not folder.exists() or not any(folder.iterdir())
        except OSError:
            return False

    def _database_is_sealed(self) -> bool:
        """On-disk proof that the database is encrypted: a plain SQLite file starts with its magic.

        TDLib reports `ok` for a key change once it has rewritten the file, so this is what shows
        the rewrite really left no readable database behind.
        """
        try:
            with open(self.dir / "td.bin" / "db.sqlite", "rb") as f:
                head = f.read(16)
        except OSError:
            return False
        return len(head) == 16 and head != b"SQLite format 3\x00"

    def _mark_db_encrypted(self) -> None:
        try:
            self._db_key_marker.write_text("1", encoding="utf-8")
            self._db_key_marker.chmod(0o600)
        except OSError as e:
            log(CONNECTOR_ID, f"database encryption marker: {e}")

    def _request_db_key(self) -> None:
        """Encrypt a database created without a key, or re-key a restored one; wait for the ok."""
        assert self.td
        if not self._db_key:
            return
        self._db_key_pending = True
        self.td.send(
            {
                "@type": "setDatabaseEncryptionKey",
                "new_encryption_key": self._db_key,
                "@extra": {"db_key": True},
            }
        )

    def _report_db_key_current(self) -> None:
        """The database opens under the current key: the core can drop the backup's key."""
        if not self._db_key_previous:
            return
        self._db_key_previous = ""
        send({"type": "database_key_current", "account_id": self.account_id})

    def _on_tdlib_parameters(self, event: dict[str, Any]) -> None:
        if event.get("@type") == "ok":
            used = self._db_parameters_key
            if used and used == self._db_key:
                # TDLib opened the store with the key: a fresh store was created sealed, an older
                # one was opened by it. Only a sealed file on disk counts as protected.
                if self._database_is_sealed():
                    if not self._db_key_marker.exists():
                        self._mark_db_encrypted()
                    self._report_db_key_current()
                else:
                    log(CONNECTOR_ID, "database opened with the key but is not sealed on disk yet")
            elif used:
                log(CONNECTOR_ID, "database opened with the restored backup's key; re-keying it")
                self._db_key_wanted = True
            elif self._db_key and not self._db_key_marker.exists():
                self._db_key_wanted = True
            return
        message = str(event.get("message") or "the parameters were refused")
        # A database whose marker was lost is still encrypted, and a restored one is sealed under
        # the backup's key: try each key once, never delete it and never start over on top of it.
        for key in (self._db_key, self._db_key_previous):
            if key and key not in self._db_parameters_tried:
                log(CONNECTOR_ID, f"database refused; retrying with another key ({message})")
                self._send_tdlib_parameters(key)
                return
        emit_error(
            "Telegram could not open its local database. Shuttle kept it: sign in again, or "
            f"remove the account and add it back to start a new one. ({message})",
            self.account_id,
        )

    def _on_db_key(self, event: dict[str, Any]) -> None:
        self._db_key_pending = False
        deferred, self._db_key_deferred = self._db_key_deferred, False
        if event.get("@type") != "ok":
            # Not protected: say so, keep the marker and the backup's key as they were, and do not
            # start syncing on top of a database that is still readable.
            emit_error(
                "Telegram could not encrypt its local database, so its messages stay readable "
                f"on this computer. Sync is paused until it can. ({event.get('message') or 'the key was refused'})",
                self.account_id,
            )
            return
        if not self._database_is_sealed():
            emit_error(
                "Telegram accepted the database key but the local database is still readable on "
                "this computer, so Shuttle does not treat it as protected. Sync is paused.",
                self.account_id,
            )
            return
        self._mark_db_encrypted()
        self._report_db_key_current()
        if deferred:
            self._on_ready()

    def _on_ready(self) -> None:
        self.ready = True
        self._ever_ready = True
        self._ended_alerted = False
        emit_status(self.account_id, "connected")
        emit_event(self.account_id, "account.connected", {})
        assert self.td
        self.td.send({"@type": "getMe"})
        for scope in NOTIFY_SCOPES.values():
            self.td.send(
                {"@type": "getScopeNotificationSettings", "scope": {"@type": scope}, "@extra": {"scope": scope}}
            )
        self.td.send(
            {
                "@type": "loadChats",
                "chat_list": {"@type": "chatListMain"},
                "limit": 200,
            }
        )
        self.td.send(
            {
                "@type": "getChats",
                "chat_list": {"@type": "chatListMain"},
                "limit": 200,
            }
        )
        emit_event(self.account_id, "history.sync.started", {})
        # The rest of the chat list, and the archive, load after the newest chats are read.
        for name in ("chatListMain", "chatListArchive"):
            self._load_chat_list(name)
        threading.Thread(target=self._finish_history_later, daemon=True).start()

    def _on_auth(self, state: dict[str, Any]) -> None:
        kind = state.get("@type") or ""
        if kind == "authorizationStateWaitTdlibParameters":
            api_id = self.credentials.get("api_id") or os.environ.get("SHUTTLE_TELEGRAM_API_ID")
            api_hash = self.credentials.get("api_hash") or os.environ.get("SHUTTLE_TELEGRAM_API_HASH")
            if not api_id or not api_hash:
                emit_auth(
                    "credentials",
                    message="Telegram needs api_id and api_hash from https://my.telegram.org",
                )
                emit_status(self.account_id, "awaiting_auth")
                return
            # A store that already holds data without the marker is an unencrypted one from before
            # keys existed: open it as it is and migrate it at Ready. A new store gets the key now.
            keyed = self._db_key_marker.exists() or self._store_is_fresh()
            self._send_tdlib_parameters(self._db_key if keyed else "")
        elif kind == "authorizationStateWaitPhoneNumber":
            # A Ready login that falls back to the phone screen was ended elsewhere, or by this
            # process (suppressed in _alert_session_ended). A fresh login never reaches here first.
            self._alert_session_ended()
            phone = self.credentials.get("phone")
            if phone:
                assert self.td
                self.td.send(
                    {
                        "@type": "setAuthenticationPhoneNumber",
                        "phone_number": str(phone),
                    }
                )
            elif self.credentials.get("login_method") == "phone":
                emit_auth("phone", message="Enter the phone number for this Telegram account")
                emit_status(self.account_id, "awaiting_auth")
            else:
                # Same as Telegram Desktop: show a QR code the phone scans under
                # Settings > Devices > Link Desktop Device. No phone number or SMS needed.
                assert self.td
                self.td.send({"@type": "requestQrCodeAuthentication", "other_user_ids": []})
        elif kind == "authorizationStateWaitOtherDeviceConfirmation":
            # TDLib issues a new link about every 30 seconds until the phone confirms one.
            link = state.get("link")
            if link:
                emit_auth(
                    "qr_link",
                    url=str(link),
                    message="Scan the code with Telegram on your phone",
                )
                emit_status(self.account_id, "awaiting_auth")
        elif kind == "authorizationStateWaitCode":
            code = self.credentials.pop("code", None) or self.credentials.pop("verification_code", None)
            if code:
                assert self.td
                self.td.send({"@type": "checkAuthenticationCode", "code": str(code)})
            else:
                emit_auth("code", message="Enter the code Telegram sent you")
                emit_status(self.account_id, "awaiting_auth")
        elif kind == "authorizationStateWaitPassword":
            password = self.credentials.get("two_factor_password") or self.credentials.get("password")
            if password:
                assert self.td
                self.td.send({"@type": "checkAuthenticationPassword", "password": str(password)})
            else:
                emit_auth("password", message="Enter your Telegram two-step password")
                emit_status(self.account_id, "awaiting_auth")
        elif kind == "authorizationStateReady":
            if self._db_key_wanted:
                self._db_key_wanted = False
                self._request_db_key()
            if self._db_key_pending:
                # A new database is not usable until its key is set: hold the account back.
                self._db_key_deferred = True
                return
            self._on_ready()
        elif kind == "authorizationStateLoggingOut":
            self._revoke_logging_out = True
        elif kind == "authorizationStateClosed":
            if self._revoking:
                if self._revoke_logout_acked or self._revoke_logging_out:
                    self._finish_revoke(SESSION_REVOKED, self._revoked_message())
                else:
                    # The connection closed locally while a request was still pending: Telegram
                    # has not said the login is gone, so a copied session may still work.
                    self._finish_revoke(
                        SESSION_FAILED,
                        "Shuttle closed this Telegram login before Telegram confirmed it was "
                        "signed out, so a copy of it may still work. Check Active Sessions in "
                        "Telegram.",
                    )
            self._alert_session_ended()
            emit_status(self.account_id, "disconnected")

        if extra := state.get("@type"):
            log(CONNECTOR_ID, extra)

    def _alert_session_ended(self) -> None:
        if self._revoking or self._ended_alerted or not self._ever_ready:
            return
        self._ended_alerted = True
        emit_event(
            self.account_id,
            "account.session.alert",
            {
                "kind": SESSION_ALERT_ENDED,
                "message": SESSION_ALERT_MESSAGE,
                "connector_id": CONNECTOR_ID,
            },
        )

    def _finish_history_later(self) -> None:
        time.sleep(15)
        emit_event(self.account_id, "history.sync.completed", {})

    def submit(self, credentials: dict[str, Any]) -> None:
        self.credentials.update(credentials)
        if not self.td:
            return
        if credentials.get("phone"):
            self.td.send(
                {
                    "@type": "setAuthenticationPhoneNumber",
                    "phone_number": str(credentials["phone"]),
                }
            )
        if credentials.get("code") or credentials.get("verification_code"):
            self.td.send(
                {
                    "@type": "checkAuthenticationCode",
                    "code": str(credentials.get("code") or credentials.get("verification_code")),
                }
            )
        if credentials.get("two_factor_password") or (
            credentials.get("password") and not credentials.get("email")
        ):
            self.td.send(
                {
                    "@type": "checkAuthenticationPassword",
                    "password": str(
                        credentials.get("two_factor_password") or credentials.get("password")
                    ),
                }
            )
        if credentials.get("api_id") and credentials.get("api_hash"):
            # Parameters are sent from WaitTdlibParameters; nudge a dummy getAuthorizationState.
            self.td.send({"@type": "getAuthorizationState"})

    # ------------------------------------------------------ sign out everywhere

    REVOKE_TIMEOUT = 45.0

    def revoke(self, terminate_other_sessions: bool = False) -> None:
        """End this app's Telegram authorization, and optionally every other session.

        TDLib answers asynchronously, so the replies arrive as tagged updates in `_route`. TDLib's
        logOut is what invalidates a copied session: it closes this login on Telegram's side.
        """
        if not self.td or not self.ready:
            emit_session_revoked(
                self.account_id,
                SESSION_FAILED,
                "This Telegram account is not logged in here, so there is no session to end.",
            )
            return
        self._revoking = True
        self._revoke_terminate = bool(terminate_other_sessions)
        self._revoke_other_error = ""
        self._revoke_logout_acked = False
        with self._revoke_lock:
            self._revoke_done = False
            self._revoke_logging_out = False
            self._revoke_timer = threading.Timer(self.REVOKE_TIMEOUT, self._on_revoke_timeout)
            self._revoke_timer.daemon = True
            self._revoke_timer.start()
        if self._revoke_terminate:
            # Sends the person's phone and desktop sessions packing too. The UI says so plainly
            # before calling this; the logout below only runs once Telegram answers.
            self.td.send(
                {"@type": "terminateAllOtherSessions", "@extra": {"revoke_other": True}}
            )
        else:
            self._send_logout()

    def _on_revoke_other(self, event: dict[str, Any]) -> None:
        if event.get("@type") != "ok":
            self._revoke_other_error = str(event.get("message") or "Telegram refused it")
        self._send_logout()

    def _send_logout(self) -> None:
        if not self.td:
            return
        self.td.send({"@type": "logOut", "@extra": {"revoke": True}})

    def _on_logout_reply(self, event: dict[str, Any]) -> None:
        # logOut's ok means Telegram accepted it; the login is gone at authorizationStateClosed.
        if event.get("@type") == "ok":
            self._revoke_logout_acked = True
            return
        self._finish_revoke(
            SESSION_FAILED,
            "Telegram did not end this app's session "
            f"({event.get('message') or 'the request failed'}). Check Active Sessions in "
            "Telegram.",
        )

    def _revoked_message(self) -> str:
        message = "Telegram ended this app's session. A copy of it no longer works."
        if self._revoke_terminate and self._revoke_other_error:
            message += (
                " The other sessions could not all be ended ("
                f"{self._revoke_other_error}); check Active Sessions in Telegram."
            )
        return message

    def _on_revoke_timeout(self) -> None:
        started = "started signing out but did not finish" if self._revoke_logging_out else "did not answer"
        self._finish_revoke(
            SESSION_FAILED,
            f"Telegram {started} within {self.REVOKE_TIMEOUT:g} seconds, so this app's session may "
            "still work. Check Active Sessions in Telegram.",
        )

    def _finish_revoke(self, status: str, message: str) -> None:
        """Report one outcome per revoke: Telegram's answer or the timeout, whichever is first."""
        with self._revoke_lock:
            if self._revoke_done:
                return
            self._revoke_done = True
            if self._revoke_timer is not None:
                self._revoke_timer.cancel()
                self._revoke_timer = None
        emit_session_revoked(self.account_id, status, message)

    def _load_chat_list(self, name: str) -> None:
        self._backfill.task(
            [{"@type": "loadChats", "chat_list": {"@type": name}, "limit": 100, "@extra": {"chat_list": name}}]
        )

    def _request_chat(self, chat_id: int) -> None:
        assert self.td
        self.td.send({"@type": "getChat", "chat_id": chat_id})

    def _emit_chat(self, chat: dict[str, Any]) -> None:
        chat_id = chat.get("id")
        if chat_id is None:
            return
        # TDLib also reports chats that are in no list: the discussion group of a channel,
        # the source of a forwarded message. Telegram's own apps never show those.
        if not chat_in_list(chat) and int(chat_id) not in self._chats_emitted:
            return
        title = chat.get("title") or str(chat_id)
        ctype = "direct"
        kind = (chat.get("type") or {}).get("@type")
        if kind == "chatTypeSupergroup" and (chat.get("type") or {}).get("is_channel"):
            ctype = "channel"
        elif kind in {"chatTypeBasicGroup", "chatTypeSupergroup"}:
            ctype = "group"
        last = chat.get("last_message") or {}
        self._chat_facts[int(chat_id)] = {"title": title, "conversation_type": ctype}
        payload: dict[str, Any] = {
            "remote_id": str(chat_id),
            "title": title,
            "conversation_type": ctype,
            **last_message_facts(last),
        }
        positions = [p for p in (chat.get("positions") or []) if isinstance(p, dict)]
        in_list = {
            (p.get("list") or {}).get("@type"): str(p.get("order") or "0") != "0" for p in positions
        }
        # A chat sits in the main list or the archive; folders only add to that.
        if "chatListArchive" in in_list or "chatListMain" in in_list:
            payload["archived"] = bool(in_list.get("chatListArchive")) and not in_list.get("chatListMain")
            payload["pinned"] = any(
                p.get("is_pinned") and str(p.get("order") or "0") != "0"
                for p in positions
                if (p.get("list") or {}).get("@type") in ("chatListMain", "chatListArchive")
            )
            self._pinned[int(chat_id)] = payload["pinned"]
        emit_event(self.account_id, "conversation.updated", payload)
        for p in positions:
            self._on_position(chat_id, p, announce=False)
        self._chats_emitted.add(int(chat_id))
        self._announce_chat_folders(int(chat_id))
        cid = int(chat_id)
        if isinstance(chat.get("photo"), dict):
            self._on_chat_photo(cid, chat["photo"])
        self._backgrounds[cid] = chat.get("background")
        self._themes[cid] = chat.get("theme")
        self._tell_look(cid)
        if isinstance(chat.get("notification_settings"), dict):
            self._notify[cid] = chat["notification_settings"]
        self._tell_muted(cid)
        self._queue_history(cid, last)

    def _queue_history(self, chat_id: int, last: dict[str, Any]) -> None:
        """Put a chat in line for reading, unless it has nothing newer than was already read."""
        date = int(last.get("date") or 0)
        self._dates[chat_id] = max(date, self._dates.get(chat_id, 0))
        if chat_id in self._history_requested:
            self._backfill.bump(chat_id, date)
            return
        if last.get("id") and self._marks.get(chat_id, 0) >= int(last["id"]):
            self._current.add(chat_id)
            return
        self._current.discard(chat_id)
        self._history_requested.add(chat_id)
        self._backfill.history(chat_id, date)

    def _on_last_message(self, event: dict[str, Any]) -> None:
        chat_id = event.get("chat_id")
        if not chat_id:
            return
        cid = int(chat_id)
        if cid not in self._chats_emitted:
            self._request_chat(cid)
            return
        # The chat is known: report what changed without fetching the whole of it again.
        last = event.get("last_message") or {}
        if last:
            emit_event(
                self.account_id,
                "conversation.updated",
                {"remote_id": str(cid), **self._chat_facts.get(cid, {}), **last_message_facts(last)},
            )
            if cid not in self._current:
                self._queue_history(cid, last)
        for position in event.get("positions") or []:
            if isinstance(position, dict):
                self._on_position(cid, position)

    # ------------------------------------------------------------------ folders

    def _on_folders(self, event: dict[str, Any]) -> None:
        """The account's chat folders (names and order). Each one is then read for its chats."""
        folders = []
        for info in event.get("chat_folders") or []:
            if not isinstance(info, dict) or info.get("id") is None:
                continue
            icon = (info.get("icon") or {}).get("name") if isinstance(info.get("icon"), dict) else None
            folders.append({"id": str(info["id"]), "title": folder_title(info), "icon": icon})
        emit_event(self.account_id, "folders.updated", {"folders": folders})
        wanted = {int(f["id"]) for f in folders}
        for gone in set(self._folder_members) - wanted:
            for chat_id in self._folder_members.pop(gone):
                self._announce_chat_folders(chat_id)
        for fid in wanted:
            self._folder_members.setdefault(fid, set())
            self._read_folder(fid)

    def _read_folder(self, folder_id: int, step: str = "load", rounds: int = 1) -> None:
        """Ask TDLib for a folder's chats: load them from the server, then list what it has."""
        if not self.td:
            return
        tag = {"folder": folder_id, "step": step, "n": rounds}
        if step == "load":
            request = {"@type": "loadChats", "chat_list": folder_list(folder_id), "limit": 100, "@extra": tag}
        else:
            request = {"@type": "getChats", "chat_list": folder_list(folder_id), "limit": 10000, "@extra": tag}
        self._backfill.task([request])

    def _on_folder_reply(self, event: dict[str, Any], tag: dict[str, Any]) -> None:
        folder_id = int(tag["folder"])
        kind = event.get("@type")
        if tag.get("step") == "load":
            # `ok` means more chats were loaded; an error (404) means the folder is fully loaded.
            rounds = int(tag.get("n") or 1)
            if kind == "ok" and rounds < FOLDER_LOAD_ROUNDS:
                self._read_folder(folder_id, "load", rounds + 1)
            else:
                self._read_folder(folder_id, "list")
        elif kind == "chats":
            listed = [int(c) for c in event.get("chat_ids") or []]  # newest first
            ids = set(listed)
            before = self._folder_members.get(folder_id, set())
            self._folder_members[folder_id] = ids
            for chat_id in ids | before:
                if chat_id in self._chats_emitted:
                    self._announce_chat_folders(chat_id)

            def synced() -> None:
                emit_event(self.account_id, "folder.synced", {"folder_id": str(folder_id)})

            synced()
            # Chats not seen yet go out with their folders once fetched. A folder can name
            # thousands, so they are fetched a batch at a time.
            unknown = [c for c in listed if c not in self._chats_emitted]
            for start in range(0, len(unknown), FOLDER_BATCH):
                batch = unknown[start : start + FOLDER_BATCH]
                self._backfill.task([{"@type": "getChat", "chat_id": c} for c in batch])
            if unknown:
                self._backfill.task(synced)
        elif kind == "error":
            log(CONNECTOR_ID, f"folder {folder_id}: {event.get('message')}")

    def _on_position(self, chat_id: Any, position: dict[str, Any], announce: bool = True) -> None:
        chat_list = position.get("list") or {}
        if chat_id is not None and chat_list.get("@type") in ("chatListMain", "chatListArchive"):
            # The order changes with every message; only a pin or unpin needs the chat read again.
            cid = int(chat_id)
            if announce and cid not in self._chats_emitted and str(position.get("order") or "0") != "0":
                # A chat that was skipped for being in no list has just joined one.
                self._request_chat(cid)
            pinned = bool(position.get("is_pinned")) and str(position.get("order") or "0") != "0"
            if announce and cid in self._pinned and self._pinned[cid] != pinned and str(position.get("order") or "0") != "0":
                self._pinned[cid] = pinned
                self._request_chat(cid)
        self._set_member(chat_id, chat_list, str(position.get("order") or "0") != "0", announce)

    def _set_member(self, chat_id: Any, chat_list: dict[str, Any], inside: bool, announce: bool = True) -> None:
        if chat_id is None or chat_list.get("@type") != "chatListFolder":
            return
        folder_id = int(chat_list.get("chat_folder_id"))
        members = self._folder_members.setdefault(folder_id, set())
        cid = int(chat_id)
        if inside == (cid in members):
            return
        members.add(cid) if inside else members.discard(cid)
        if announce:
            self._announce_chat_folders(cid)

    def _announce_chat_folders(self, chat_id: int) -> None:
        """Tell the app which folders a chat is in, once its row exists and only when it changed."""
        if chat_id not in self._chats_emitted:
            return
        ids = tuple(sorted(str(f) for f, members in self._folder_members.items() if chat_id in members))
        if self._folder_ids_sent.get(chat_id, ()) == ids:
            return
        self._folder_ids_sent[chat_id] = ids
        emit_event(self.account_id, "chat.folders", {"remote_id": str(chat_id), "folder_ids": list(ids)})

    def _request_history(self, chat_id: int, from_message_id: int) -> None:
        assert self.td
        self.td.send(history_request(chat_id, from_message_id))

    def _on_history_page(self, event: dict[str, Any], tag: dict[str, Any]) -> None:
        """TDLib answers with however many messages it has at hand, often just the newest one,
        so keep asking from the oldest message seen until a page brings nothing new."""
        msgs = [m for m in (event.get("messages") or []) if isinstance(m, dict)]
        chat_id = tag.get("history") or (msgs[0].get("chat_id") if msgs else None)
        if chat_id is None:
            return
        cid = int(chat_id)
        asked_from = int(tag.get("from") or 0)
        seen = self._history_seen.setdefault(cid, set())
        fresh = [m for m in msgs if m.get("id") not in seen]
        if not fresh:
            # Nothing older than what was asked from: the start of the chat. An answer to an
            # earlier, overlapping request says nothing about that.
            if seen and asked_from and asked_from <= min(seen):
                self._history_done.add(cid)
                self._finish_history(cid)
            elif not seen:
                self._finish_history(cid)
            return
        seen.update(m.get("id") for m in fresh)
        for msg in reversed(fresh):
            self._on_message(msg, history=True)
        self._history_count[cid] = self._history_count.get(cid, 0) + len(fresh)
        oldest = min(int(m.get("id") or 0) for m in msgs)
        # Reached what an earlier run already read: only the gap was missing.
        caught_up = cid not in self._urgent and oldest <= self._marks.get(cid, 0)
        if not oldest or caught_up or self._history_count[cid] >= self._history_cap.get(cid, HISTORY_CAP):
            self._finish_history(cid)
        elif cid in self._urgent:
            self._request_history(cid, oldest)
        else:
            self._backfill.history(cid, self._dates.get(cid, 0), oldest)

    def _finish_history(self, chat_id: int) -> None:
        self._urgent.discard(chat_id)
        self._current.add(chat_id)
        self._mark(chat_id, max(self._history_seen.get(chat_id) or [0]))

    def _mark(self, chat_id: int, message_id: int) -> None:
        if message_id > self._marks.get(chat_id, 0):
            self._marks[chat_id] = message_id
            self._marks_dirty = True

    def load_more_history(self, remote_id: str) -> None:
        """A chat was opened: read it now, ahead of the queue, or another stretch further back."""
        try:
            cid = int(remote_id)
        except (TypeError, ValueError):
            return
        with self._lock:
            if not self.td or cid in self._history_done:
                return
            seen = self._history_seen.get(cid)
            self._backfill.drop(cid)
            self._history_requested.add(cid)
            self._urgent.add(cid)
            self._history_cap[cid] = self._history_count.get(cid, 0) + HISTORY_MORE
            self._request_history(cid, min(seen) if seen else 0)

    # ---------------------------------------------------------------- pictures

    def _on_me(self, user: dict[str, Any]) -> None:
        """The logged-in user (reply to getMe): name for the account, picture for the rail."""
        self._on_user(user)
        name = full_name(user)
        usernames = (user.get("usernames") or {}).get("active_usernames") or []
        phone = user.get("phone_number")
        identity = name or (f"@{usernames[0]}" if usernames else None) or (f"+{phone}" if phone else None)
        emit_status(self.account_id, "connected", identity)
        photo = user.get("profile_photo")
        if isinstance(photo, dict):
            self._want_avatar("account", photo.get("small"))
        elif user.get("id") is not None and self.td:
            # Newer TDLib keeps the picture on the full user info, not on the user.
            self.td.send({"@type": "getUserFullInfo", "user_id": int(user["id"]), "@extra": {"me_photo": True}})

    def _on_chat_photo(self, chat_id: int, photo: dict[str, Any]) -> None:
        """Fetch the pictures of the first chats; the rest wait until the app asks."""
        self._chat_photo[chat_id] = photo
        if chat_id in self._eager_avatars or len(self._eager_avatars) < EAGER_AVATARS:
            self._eager_avatars.add(chat_id)
            self._want_chat_avatar(chat_id, photo)

    def _load_looks(self) -> dict[str, Any]:
        try:
            looks = json.loads(self._looks_path.read_text("utf-8"))
        except (OSError, ValueError):
            return {}
        return looks if isinstance(looks, dict) else {}

    def _load_muted(self) -> set[str]:
        try:
            return {str(c) for c in json.loads(self._muted_path.read_text("utf-8"))}
        except (OSError, ValueError, TypeError):
            return set()

    def _on_notify_default(self, scope: Any, settings: Any) -> None:
        if not scope or not isinstance(settings, dict):
            return
        self._notify_default[str(scope)] = int(settings.get("mute_for") or 0) > 0
        for chat_id in list(self._notify):
            self._tell_muted(chat_id)

    def _tell_muted(self, chat_id: int) -> None:
        """Pass on a change made on Telegram. A chat muted only in this app is left as it is.

        TDLib reports the settings again when a mute with an end runs out.
        """
        settings = self._notify.get(chat_id)
        if settings is None or chat_id not in self._chats_emitted:
            return
        if settings.get("use_default_mute_for"):
            kind = self._chat_facts.get(chat_id, {}).get("conversation_type")
            muted = self._notify_default.get(NOTIFY_SCOPES.get(kind, ""))
            if muted is None:
                return
        else:
            muted = int(settings.get("mute_for") or 0) > 0
        key = str(chat_id)
        if muted == (key in self._muted):
            return
        (self._muted.add if muted else self._muted.discard)(key)
        emit_event(self.account_id, "chat.muted", {"remote_id": key, "muted": muted})
        try:
            part = self._muted_path.with_suffix(".part")
            part.write_text(json.dumps(sorted(self._muted)), "utf-8")
            part.replace(self._muted_path)
        except OSError as e:
            log(CONNECTOR_ID, f"muted chats: {e}")

    def _on_look(self, chat_id: Any, looks: dict[int, Any], look: Any) -> None:
        if chat_id is None:
            return
        looks[int(chat_id)] = look
        self._tell_look(int(chat_id))

    def _on_emoji_themes(self, themes: list[Any]) -> None:
        self._emoji_themes = {str(t.get("name")): t for t in themes if isinstance(t, dict)}
        for chat_id in {*self._themes, *self._backgrounds}:
            self._tell_look(chat_id)

    def _theme_settings(self, chat_id: int) -> Optional[dict[str, Any]]:
        """The dark settings of the chat's theme. None while Telegram has not described it yet."""
        theme = self._themes.get(chat_id)
        background = ((self._backgrounds.get(chat_id) or {}).get("background") or {}).get("type") or {}
        if isinstance(theme, dict) and isinstance(theme.get("gift_theme"), dict):
            found = theme["gift_theme"]
        else:
            name = (theme or {}).get("name") or background.get("theme_name")
            if not name:
                return {}
            found = self._emoji_themes.get(str(name))
            if found is None:
                return None
        return found.get("dark_settings") or found.get("light_settings") or {}

    def _tell_look(self, chat_id: int) -> None:
        """Tell the app the colours and picture of a chat whenever they change."""
        if chat_id not in self._chats_emitted:
            return
        settings = self._theme_settings(chat_id)
        if settings is None:
            return
        background = (self._backgrounds.get(chat_id) or {}).get("background") or {}
        kind = background.get("type") or {}
        colors = fill_colors(settings.get("outgoing_message_fill")) or fill_colors(kind.get("fill"))
        picture = ""
        if kind.get("@type") == "backgroundTypeWallpaper" and background.get("id") is not None:
            # A pattern is a drawing in Telegram's own format; its colours stand in for it.
            target = account_media_dir(self.account_id, "backgrounds") / f"{int(background['id'])}.jpg"
            if target.is_file():
                picture = str(target)
            else:
                file = (background.get("document") or {}).get("document")
                self._want_avatar(f"background:{chat_id}:{target.name}", file)
        look = None
        if colors or picture:
            color = lambda c: f"#{c:06x}"
            look = {
                "color": color(colors[0]) if colors else "",
                "end": color(colors[-1]) if colors else "",
                "picture": picture,
            }
        if look == self._looks.get(str(chat_id)):
            return
        if look:
            self._looks[str(chat_id)] = look
        else:
            self._looks.pop(str(chat_id), None)
        emit_event(self.account_id, "chat.theme", {"remote_id": str(chat_id), "theme": look})
        try:
            part = self._looks_path.with_suffix(".part")
            part.write_text(json.dumps(self._looks), "utf-8")
            part.replace(self._looks_path)
        except OSError as e:
            log(CONNECTOR_ID, f"chat looks: {e}")

    def _keep_background(self, key: str, raw: bytes) -> None:
        _, chat_id, name = key.split(":")
        target = account_media_dir(self.account_id, "backgrounds") / name
        try:
            part = target.with_name(target.name + ".part")
            part.write_bytes(raw)
            part.replace(target)
        except OSError as e:
            log(CONNECTOR_ID, f"chat background: {e}")
            return
        self._tell_look(int(chat_id))

    def _on_user(self, user: dict[str, Any]) -> None:
        name = full_name(user)
        if user.get("id") is not None:
            uid = int(user["id"])
            if name:
                self._user_names[uid] = name
            phone = user.get("phone_number")
            if isinstance(phone, str) and phone.strip():
                self._user_phones[uid] = phone.strip()
            photo = (user.get("profile_photo") or {}).get("small")
            if isinstance(photo, dict):
                self._user_photo[uid] = photo

    def _sender_name(self, chat_id: int, sender: dict[str, Any]) -> Optional[str]:
        """Who wrote a message: a person, or a chat posting as itself in another one."""
        if sender.get("user_id"):
            return self._user_names.get(int(sender["user_id"]))
        other = sender.get("chat_id")
        if other and int(other) != chat_id:
            return self._chat_facts.get(int(other), {}).get("title")
        return None

    def _want_chat_avatar(self, chat_id: int, photo: dict[str, Any]) -> None:
        self._chat_photo[chat_id] = photo
        self._want_avatar(f"chat:{chat_id}", photo.get("small"))

    def _want_avatar(self, key: str, file: Any) -> None:
        """Send the picture for `key` as soon as it is on disk, downloading it first if needed."""
        if not isinstance(file, dict) or not self.td:
            return
        local = file.get("local") or {}
        if local.get("is_downloading_completed") and local.get("path"):
            self._emit_avatar_file(key, str(local["path"]))
            return
        file_id = file.get("id")
        if file_id is None:
            return
        waiting = self._avatar_wait.setdefault(int(file_id), [])
        if key in waiting:
            return
        waiting.append(key)
        self.td.send(
            {
                "@type": "downloadFile",
                "file_id": int(file_id),
                "priority": 1,
                "offset": 0,
                "limit": 0,
                "synchronous": False,
            }
        )

    def _on_file(self, file: dict[str, Any]) -> None:
        local = file.get("local") or {}
        file_id = file.get("id")
        if file_id is None or not (local.get("is_downloading_completed") and local.get("path")):
            return
        for key in self._avatar_wait.pop(int(file_id), []):
            self._emit_avatar_file(key, str(local["path"]))

    def _emit_avatar_file(self, key: str, path: str) -> None:
        try:
            raw = Path(path).read_bytes()
        except OSError:
            return
        if not raw:
            return
        if key.startswith("background:"):
            self._keep_background(key, raw)
            return
        data = data_url(raw)
        if key == "account":
            emit_event(self.account_id, "account.avatar", {"avatar_data": data})
        elif key.startswith("sender:"):
            target = self._sender_avatar_path(int(key[len("sender:") :]))
            try:
                part = target.with_name(target.name + ".part")
                part.write_bytes(raw)
                part.replace(target)
            except OSError as e:
                log(CONNECTOR_ID, f"sender picture: {e}")
        elif key.startswith("chat:"):
            emit_event(
                self.account_id,
                "avatar.updated",
                {"remote_id": key[len("chat:") :], "avatar_data": data},
            )

    def _sender_avatar_path(self, user_id: int) -> Path:
        return account_media_dir(self.account_id, "avatars") / f"{user_id}.jpg"

    def _sender_avatar(self, chat_id: int, sender: dict[str, Any]) -> Optional[str]:
        """Where a group member's picture is, or will be once Telegram sends it."""
        uid = int(sender.get("user_id") or 0)
        photo = self._user_photo.get(uid)
        if not photo or self._chat_facts.get(chat_id, {}).get("conversation_type") != "group":
            return None
        path = self._sender_avatar_path(uid)
        if uid not in self._sender_asked:
            self._sender_asked.add(uid)
            self._want_avatar(f"sender:{uid}", photo)
        return str(path)

    def emit_avatar(self, remote_id: str) -> None:
        """Answer a request for one chat's picture."""
        try:
            chat_id = int(remote_id)
        except (TypeError, ValueError):
            return
        with self._lock:
            photo = self._chat_photo.get(chat_id)
            if photo:
                self._want_avatar(f"chat:{chat_id}", photo.get("small"))

    def _emit_outbox_read(self, chat_id: int, date: int) -> None:
        emit_event(
            self.account_id,
            "message.status",
            {
                "remote_id": str(chat_id),
                "message_ids": [],
                "status": "read",
                "through": to_rfc3339(date),
            },
        )

    def _on_message(self, msg: dict[str, Any], history: bool = False) -> None:
        chat_id = msg.get("chat_id")
        if chat_id is None:
            return
        content = content_of(msg)
        media = message_media(content)
        facts: dict[str, Any] = {}
        if media:
            facts = dict(media["facts"])
            thumb = self._save_thumbnail(chat_id, msg.get("id"), media["thumb"])
            if thumb:
                facts["thumbnail_path"] = thumb
            # The body is the caption; without one, the placeholder the app shows as media.
            kind = "audio" if facts["media_type"] == "ptt" else facts["media_type"]
            text = ((content.get("caption") or {}).get("text")) or f"[{kind}]"
        else:
            text = content_text(content)
        outgoing = bool(msg.get("is_outgoing"))
        timestamp = to_rfc3339(msg.get("date"))
        if not history:
            cid, date = int(chat_id), int(msg.get("date") or 0)
            self._dates[cid] = max(date, self._dates.get(cid, 0))
            self._backfill.bump(cid, date)
        sender_name = None if outgoing else self._sender_name(int(chat_id), msg.get("sender_id") or {})
        if sender_name:
            facts["sender_name"] = sender_name
        if not outgoing:
            picture = self._sender_avatar(int(chat_id), msg.get("sender_id") or {})
            if picture:
                facts["sender_avatar_path"] = picture
        emit_event(
            self.account_id,
            "message.sent" if outgoing else "message.received",
            {
                "conversation_id": str(chat_id),
                "remote_id": str(chat_id),
                "history": history,
                "message": {
                    "id": str(msg.get("id")),
                    "sender_id": str(((msg.get("sender_id") or {}).get("user_id")) or chat_id),
                    "text": text,
                    "timestamp": timestamp,
                    "from_me": outgoing,
                    **facts,
                },
            },
        )
        # A message still being sent has a temporary id, so only incoming ones count.
        if not history and not outgoing and int(chat_id) in self._current:
            self._mark(int(chat_id), int(msg.get("id") or 0))

    # ------------------------------------------------------------------ media

    def _save_thumbnail(self, chat_id: Any, message_id: Any, data: Optional[str]) -> Optional[str]:
        """Store the tiny preview Telegram sends inside the message (no download needed)."""
        if not data:
            return None
        try:
            path = account_media_dir(self.account_id, "thumbs") / f"{chat_id}_{message_id}.jpg"
            if not path.is_file():
                path.write_bytes(base64.b64decode(data))
            return str(path)
        except (OSError, ValueError) as e:
            log(CONNECTOR_ID, f"thumbnail: {e}")
            return None

    def download_media(self, remote_id: str, message_id: str) -> None:
        """Fetch one message's file. The answer is always a `media.downloaded` event."""
        try:
            chat_id, mid = int(remote_id), int(message_id)
        except (TypeError, ValueError):
            self._media_done(remote_id, message_id, {"error": "invalid message id"})
            return
        if not self.td or not self.ready:
            self._media_done(remote_id, message_id, {"error": "Telegram is not connected"})
            return
        self.td.send(
            {
                "@type": "getMessage",
                "chat_id": chat_id,
                "message_id": mid,
                "@extra": {"media": [chat_id, mid]},
            }
        )

    def _on_media_reply(self, event: dict[str, Any], tag: dict[str, Any]) -> None:
        """First the message (to learn its current file), then the finished download."""
        chat_id, mid = tag["media"]
        kind = event.get("@type")
        if kind == "message":
            media = message_media(content_of(event))
            if not media:
                self._media_done(chat_id, mid, {"error": "This message has no downloadable file"})
                return
            assert self.td
            self.td.send(
                {
                    "@type": "downloadFile",
                    "file_id": int(media["file"]["id"]),
                    "priority": 16,
                    "offset": 0,
                    "limit": 0,
                    "synchronous": True,
                    "@extra": {"media": [chat_id, mid], "facts": media["facts"]},
                }
            )
            return
        local = event.get("local") or {}
        if kind != "file" or not (local.get("is_downloading_completed") and local.get("path")):
            reason = event.get("message") if kind == "error" else None
            self._media_done(chat_id, mid, {"error": reason or "Telegram could not download this file"})
            return
        facts = tag.get("facts") or {}
        source = Path(str(local["path"]))
        media_type = facts.get("media_type") or "document"
        suffix = Path(str(facts.get("filename") or "")).suffix or source.suffix
        letters = "".join(c for c in suffix[1:] if c.isascii() and c.isalnum())[:10]
        ext = f".{letters}" if letters else DEFAULT_EXT.get(media_type, "")
        try:
            target = account_media_dir(self.account_id, "media") / f"{chat_id}_{mid}{ext}"
            part = target.with_name(target.name + ".part")
            shutil.copyfile(source, part)
            part.replace(target)
        except OSError as e:
            log(CONNECTOR_ID, f"media copy: {e}")
            self._media_done(chat_id, mid, {"error": "Could not save the file. Check free disk space."})
            return
        # The app's cache holds the file now; drop TDLib's copy so it is not stored twice.
        if self.td and event.get("id") is not None:
            self.td.send({"@type": "deleteFile", "file_id": int(event["id"])})
        self._media_done(
            chat_id,
            mid,
            {"media_type": media_type, "media_path": str(target), "filename": facts.get("filename")},
        )

    def _media_done(self, chat_id: Any, message_id: Any, result: dict[str, Any]) -> None:
        emit_event(
            self.account_id,
            "media.downloaded",
            {"conversation_id": str(chat_id), "message_id": str(message_id), **result},
        )

    def _reply_error(self, request_id: Optional[str], message: str) -> None:
        msg: dict[str, Any] = {"type": "error", "message": message, "account_id": self.account_id}
        if request_id:
            msg["request_id"] = request_id
        send(msg)

    def _send_content(
        self,
        req: dict[str, Any],
        content: dict[str, Any],
        upload: Optional[Path] = None,
        otherwise: Optional[dict[str, Any]] = None,
    ) -> None:
        remote_id, request_id = str(req.get("conversation_id") or ""), req.get("request_id")
        try:
            chat_id = int(remote_id)
        except ValueError:
            chat_id = 0
        if not self.td or not self.ready or not chat_id:
            self._drop_upload(upload)
            self._reply_error(request_id, "Telegram is not connected" if chat_id else "invalid Telegram chat")
            return
        request: dict[str, Any] = {
            "@type": "sendMessage",
            "chat_id": chat_id,
            "input_message_content": content,
            "@extra": {"send": request_id, "chat": remote_id, "upload": str(upload) if upload else None},
        }
        reply = str(req.get("reply_to_id") or "")
        if reply.isdigit():
            request["reply_to"] = {"@type": "inputMessageReplyToMessage", "message_id": int(reply)}
        if otherwise:
            retry = {**request, "input_message_content": otherwise, "@extra": dict(request["@extra"])}
            request["@extra"]["retry"] = retry
        self.td.send(request)

    def send_text(self, req: dict[str, Any]) -> None:
        text = {"@type": "formattedText", "text": str(req.get("text") or "")}
        self._send_content(req, {"@type": "inputMessageText", "text": text})

    def send_attachment(self, req: dict[str, Any]) -> None:
        """Send one picture, video, sound or file. TDLib uploads from disk, so it is staged there."""
        request_id = req.get("request_id")
        data, source = req.get("data_base64"), req.get("path")
        kind = str(req.get("kind") or "document").lower()
        if not data and not source:
            self._reply_error(request_id, "Telegram can send pictures and files from here, not this")
            return
        name = Path(str(req.get("filename") or source or "file")).name or "file"
        folder: Optional[Path] = None
        try:
            root = self.dir / "outbox"
            secure_mkdir(root)
            folder = Path(tempfile.mkdtemp(dir=root))
            staged = folder / name[-120:]
            if data:
                staged.write_bytes(base64.b64decode(data))
            else:
                shutil.copyfile(str(source), staged)
        except (OSError, ValueError) as e:
            self._drop_upload(folder / "x" if folder else None)
            self._reply_error(request_id, f"Could not prepare the file: {e}")
            return
        file = {"@type": "inputFileLocal", "path": str(staged)}
        caption = {"@type": "formattedText", "text": str(req.get("caption") or "")}
        # Telegram takes photos up to 10 MB; animated and larger ones go as files, uncompressed.
        photo = kind == "image" and staged.stat().st_size <= 10_000_000 and staged.suffix.lower() != ".gif"
        if photo:
            shape, field = "Photo", "photo"
        elif kind == "video":
            shape, field = "Video", "video"
        elif kind == "gif" or staged.suffix.lower() == ".gif":
            shape, field = "Animation", "animation"
        elif kind == "audio":
            shape, field = "Audio", "audio"
        elif kind == "ptt":
            shape, field = "VoiceNote", "voice_note"
        else:
            shape, field = "Document", "document"
        flat = {"@type": f"inputMessage{shape}", field: file, "caption": caption}
        # Newer TDLib builds wrap the file in its own object and refuse the flat form, older
        # ones the other way round. The refused try sends nothing, so the second one is safe.
        self._send_content(req, {**flat, field: {"@type": f"input{shape}", field: file}}, staged, flat)

    @staticmethod
    def _drop_upload(staged: Optional[Path]) -> None:
        if staged:
            shutil.rmtree(staged.parent, ignore_errors=True)

    def _on_send_reply(self, event: dict[str, Any], tag: dict[str, Any]) -> None:
        """TDLib took the message (it still has a temporary id) or refused it."""
        staged = Path(tag["upload"]) if tag.get("upload") else None
        if event.get("@type") != "message":
            if tag.get("retry") and event.get("code") == 400 and self.td:
                self.td.send(tag["retry"])
                return
            self._drop_upload(staged)
            self._reply_error(tag.get("send"), str(event.get("message") or "Telegram refused the message"))
            return
        temporary = int(event.get("id") or 0)
        self._sending[temporary] = {"send": tag.get("send"), "chat": tag["chat"]}
        if staged:
            self._uploads[temporary] = staged
        done = self._sent_early.pop(temporary, None)
        if done:
            self._on_send_done(done)

    def _on_send_done(self, event: dict[str, Any]) -> None:
        """The server's verdict on a message sent from here, matched by its temporary id."""
        old, message = int(event.get("old_message_id") or 0), event.get("message") or {}
        tag = self._sending.pop(old, None)
        if tag is None:
            if len(self._sent_early) < 200:
                self._sent_early[old] = event
            return
        self._drop_upload(self._uploads.pop(old, None))
        if event.get("@type") == "updateMessageSendSucceeded":
            send(
                {
                    "type": "ok",
                    "account_id": self.account_id,
                    "request_id": tag.get("send"),
                    "conversation_id": tag["chat"],
                    "message_id": str(message.get("id")),
                }
            )
            return
        reason = (event.get("error") or {}).get("message") or event.get("error_message")
        self._reply_error(tag.get("send"), str(reason or "Telegram could not send the message"))

    def fetch_contact_profile(self, remote_id: str) -> None:
        phone = None
        profile = {
            "username": remote_id,
            "phone": phone,
            "about": None,
            "business_name": None,
        }
        if self.td:
            try:
                chat_id = int(remote_id)
                phone = self._user_phones.get(chat_id)
                if phone and not phone.startswith("+"):
                    phone = f"+{phone}"
                profile["phone"] = phone
                self.td.send({"@type": "getChat", "chat_id": chat_id})
            except ValueError:
                pass
        send({"type": "contact_profile", "conversation_id": remote_id, "profile": profile})

    def remote_name(self, chat_id: int) -> Optional[str]:
        """Who a chat or user is called, as far as this session has learned."""
        return self._user_names.get(chat_id) or self._chat_facts.get(chat_id, {}).get("title")

    def start_call(self, remote_id: str, mode: str) -> None:
        with self._lock:
            self._calls.start(remote_id, mode)

    def accept_call(self, call_id: str) -> None:
        with self._lock:
            self._calls.accept(call_id)

    def reject_call(self, call_id: str) -> None:
        with self._lock:
            self._calls.reject(call_id)

    def hangup_call(self, call_id: str) -> None:
        with self._lock:
            self._calls.hangup(call_id)

    def set_call_muted(self, call_id: str, muted: bool) -> None:
        with self._lock:
            self._calls.mute(call_id, muted)

    def shutdown(self) -> None:
        self.stop.set()
        with self._lock:
            self._calls.shutdown()
            if self._marks_dirty:
                self._save_marks()
        if self.td:
            self.td.send({"@type": "close"})


def main() -> None:
    sessions: dict[str, TelegramSession] = {}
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
                session = TelegramSession(account_id, creds(req))
                sessions[account_id] = session
                session.start()
            except Exception as e:
                log(CONNECTOR_ID, str(e))
                emit_error(str(e), account_id)
        elif rtype == "submit_auth":
            if session:
                session.submit(creds(req))
            else:
                emit_error("not connected", account_id)
        elif rtype == "revoke_session":
            if session:
                session.revoke(bool(req.get("terminate_other_sessions")))
            else:
                emit_session_revoked(
                    account_id,
                    SESSION_FAILED,
                    "This Telegram account is not logged in here, so there is no session to end.",
                )
        elif rtype == "sync_history":
            if session and session.ready and session.td:
                session.td.send(
                    {
                        "@type": "loadChats",
                        "chat_list": {"@type": "chatListMain"},
                        "limit": 200,
                    }
                )
                session.td.send(
                    {
                        "@type": "getChats",
                        "chat_list": {"@type": "chatListMain"},
                        "limit": 200,
                    }
                )
            send({"type": "ok", "request_id": None})
        elif rtype == "send_message":
            if not session:
                emit_error("not connected", account_id)
                continue
            session.send_text(req)
        elif rtype == "send_attachment":
            if not session:
                emit_error("not connected", account_id)
                continue
            session.send_attachment(req)
        elif rtype == "download_media":
            if session:
                session.download_media(req.get("conversation_id") or "", req.get("message_id") or "")
            else:
                emit_error("not connected", account_id)
        elif rtype == "mark_read":
            send({"type": "ok", "request_id": None})
        elif rtype == "fetch_contact_profile":
            if session:
                session.fetch_contact_profile(req.get("conversation_id") or "")
            else:
                emit_error("not connected", account_id)
        elif rtype == "sync_chat":
            if session:
                session.load_more_history(req.get("conversation_id") or "")
            send({"type": "ok", "request_id": None})
        elif rtype == "fetch_avatar":
            if session:
                session.emit_avatar(req.get("conversation_id") or "")
            send({"type": "ok", "request_id": None})
        elif rtype == "start_call":
            if session:
                session.start_call(req.get("conversation_id") or "", req.get("mode") or "audio")
            else:
                emit_error("not connected", account_id)
        elif rtype == "accept_call":
            if session:
                session.accept_call(req.get("call_id") or "")
        elif rtype == "reject_call":
            if session:
                session.reject_call(req.get("call_id") or "")
        elif rtype == "hangup_call":
            if session:
                session.hangup_call(req.get("call_id") or "")
        elif rtype == "set_call_muted":
            if session:
                session.set_call_muted(req.get("call_id") or "", bool(req.get("muted")))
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

    for old in sessions.values():  # the app closed our input without asking us to shut down
        old.shutdown()


if __name__ == "__main__":
    try:
        main()
    except Exception as e:
        emit_error(str(e))
        raise
