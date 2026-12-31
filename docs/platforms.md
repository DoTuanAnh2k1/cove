# Platform and architecture support

Shuttle targets **64-bit desktop** on **amd64 (x86_64)** and **arm64 (aarch64)** across Windows, Linux, and macOS. Android is a possible future target but is **not** part of the current desktop build.

## Support matrix

| OS | amd64 / x86_64 | arm64 / aarch64 | Install formats |
| --- | --- | --- | --- |
| **Linux** | supported | supported | `.deb`, AppImage |
| **macOS** | supported (universal or Intel build) | supported (Apple Silicon) | `.dmg`, `.app` |
| **Windows** | supported | supported | `.msi`, `.exe` (NSIS) |
| **Android** | n/a | planned / future | not in scope yet |

Build each OS on a machine (or CI runner) with the matching CPU architecture. macOS can ship a **universal** `.app` that contains both Intel and Apple Silicon binaries in one bundle.

## What is portable vs native

| Layer | amd64 + arm64 | Notes |
| --- | --- | --- |
| Tauri shell + Rust core | yes | Built per target triple or macOS universal (~30 MB installer) |
| Svelte UI | yes | Same web assets everywhere |
| Connector sidecars + native helpers | per OS + arch | **Downloaded on demand** when you add an account (hosted on S3; see below) |
| Python runtime | per OS + arch | Downloaded when needed; system Python 3.12+ is used when compatible |

Release installers ship **core only**. Connector scripts, native binaries (GOWA, TDLib, signal-cli), slim CPython, and per-network Python deps are fetched lazily from a versioned manifest:

```
{SHUTTLE_COMPONENTS_BASE_URL}/v{app_version}/manifest.json
```

Installed under `~/.local/share/shuttle/components/` (or `$SHUTTLE_DATA_DIR/components/`).

Each install records its manifest version in `components/installed.json`, and Settings, About reads it back into a per-network list: installed or not, version, and the download size from the manifest. Nothing installs from that page; components still arrive only when you add or use an account on the network. When the manifest cannot be fetched the page shows sizes as unknown instead of failing.

The archives come from the Shuttle project. `./scripts/publish-components.sh` builds them; Fedchat does not publish its own.

`npm run tauri dev` (any debug build) runs the connector scripts in the repo's `connectors/`, even if an installed build has downloaded scripts into the same data directory.

| Component | Build / fetch helper |
| --- | --- |
| GOWA (WhatsApp) | `./connectors/gowa/fetch.sh` |
| TDLib (Telegram) | `./connectors/tdlib/fetch.sh` |
| signal-cli (Signal) | `./connectors/signal/fetch.sh` |
| Slim Python runtime | `SHUTTLE_PYTHON_SKIP_DEPS=1 ./scripts/fetch-python-runtime.sh` + `./scripts/slim-python-runtime.sh` |
| Messenger / Instagram deps | Built into separate tarballs during `./scripts/publish-components.sh` |
| Telegram call library (ntgcalls) | Built into `python-deps-telegram-calls.tar.gz` by `./scripts/publish-components.sh`; no pack on macOS Intel or Windows arm64 |

On Windows x86-64, `connectors/tdlib/fetch.sh` takes `tdjson.dll` and the OpenSSL, zlib and C++ runtime DLLs it needs from the `tdjson` wheel on PyPI (checked against PyPI's SHA-256), because the `aiotdlib` releases have no Windows build. PyPI has no Windows arm64 wheel, so Telegram is not offered on Windows arm64 until TDLib is built for it.

GOWA is pinned to one release (`GOWA_PINNED_VERSION` in `connectors/gowa/fetch.sh`), and each archive is checked against `connectors/gowa/checksums.txt`. `SHUTTLE_GOWA_VERSION` fetches another tag, which is installed without a checksum check. The pinned release has no Windows arm64 build, so `fetch.sh` cannot get GOWA on Windows arm64 and `publish-components.sh` skips it there. WhatsApp cannot run on Windows arm64 until the pin moves to a release that has that build.

## Instagram media and stories

The connector reports each shared or directly sent photo, video or voice message as media, with the share's permalink, author and caption (`share_url`, `share_kind`, `share_author`, `share_caption`). Previews download in the background, newest first. A shared post or reel downloads only on click, because it costs an Instagram API call; directly sent media follows the auto-download settings. `connectors/instagram/<account>/media_refs.json` remembers how to fetch each file across restarts. Files are only fetched over HTTPS from Instagram's CDNs into the account's media cache. Disappearing media is never downloaded.

Beside a shared post or reel, the details panel talks to the connector with `media_social` requests (`stats`, `like`, `collections`, `save`, `comments`, `replies`, `comment`, `share`), answered by `media.social` events. Counts are stored in the message's `social` metadata and are only those Instagram returned to the signed-in account; when the author hides public counts the panel says so. The connector logs the count fields of each answer (`[instagram] post counts: …`). Instagram has one level of replies, so answering a reply posts into its thread with a mention. Actions run only on a click and are never retried automatically. Reposting is not offered, because the Instagram library has no call for it.

When a request fails because Instagram wants a login, the connector checks the session; if that fails too, the account goes to `awaiting_auth`. "Log in again" sends `fresh_login` (used once, never stored) so the saved session is replaced, keeping the same device identity.

Stories use the same `status.feed` / `status.media` events as WhatsApp status: up to 40 authors, refreshed every 15 minutes, never marked as seen. Downloaded story files are removed after 48 hours. The behaviour is the same on Linux, Windows and macOS.

## Media, saving and file-manager integration

Telegram media is downloaded through TDLib, copied into the same per-account `media/` cache the other networks use (TDLib's own copy is then deleted), and follows the same auto-download and retention settings. The preview shown before a download is the small one Telegram sends inside the message.

| Concern | Linux | Windows | macOS |
| --- | --- | --- | --- |
| Media cache (`<data dir>/media_cache`) | `~/.local/share/shuttle` | `%APPDATA%\shuttle` (Roaming) | `~/Library/Application Support/shuttle` |
| Default save folder | `~/Documents/shuttle` (`XDG_DOCUMENTS_DIR`) | `Documents\shuttle` | `~/Documents/shuttle` |
| Reveal a saved file | `org.freedesktop.FileManager1.ShowItems` (D-Bus), fallback `xdg-open` on the folder | Explorer with the file selected (`explorer /select,`) | Finder reveal (`open -R`) |
| Save dialog (*Ask each time*) | native GTK/portal dialog | native Win32 dialog | native NSSavePanel |
| Retention timestamp | file mtime, touched on open | same (`SetFileTime` through `File::set_modified`) | same |

All three use the same Rust code (`media_store.rs`); only the reveal fallback differs by OS. Known gaps: on Windows the cache sits in the Roaming profile because that is where the app's data directory already lives, so a roaming-profile setup would sync it; on a Linux desktop with neither a FileManager1 service nor `xdg-open`, the reveal click shows an error toast instead. WhatsApp message previews exist only for messages that came in a history-sync dump (GOWA does not forward them live), see [storage.md](storage.md#media-cache-and-saved-media).

### Copying media to the clipboard

The media viewer's **Copy** button (also Ctrl/Cmd+C there), the message menu's **Copy** on a media message and its **Copy media** call the `copy_media_to_clipboard` command (`src-tauri/src/clipboard.rs`). It validates the path with `media_store::validated_media_path` (cache or legacy Documents root only), then writes through one long-lived `clipboard-rs` context. The webview clipboard is not used for files. A media message's body is a placeholder such as `[image]` when it has no caption, so **Copy** on it copies the file rather than that text; a caption is never added to the clipboard because a text target would make text fields paste the caption instead of the image.

**File names.** Cached files are named after the message id (older builds gave them no extension), so the clipboard never points at them. The copy stages a hard link (a copy where the filesystem cannot link, e.g. the legacy Documents folder) at `<data dir>/media_cache/clipboard/<n>/<name>` and references that. `<name>` is the document's own file name, or `<account>-<chat>-<yymmdd>-<hhmm>.<ext>` (e.g. `Work-Mum-261112-1325.jpg`) for photos, videos, stickers and audio. The account and chat halves are sanitised for every OS (no path separators, Windows-forbidden characters, reserved names, control characters, trailing dots or spaces; whitespace collapsed; capped at 40 characters each) and the date and time come from the message, in local time. The extension comes from the cached file's name, else its magic bytes (`media_store::effective_extension`), so extensionless files still paste as `.jpg` and are treated as images. Each copy prunes older staged folders (the newest 5 are kept) and startup keeps only the newest one; nothing else in that folder is touched. *Save media* uses the same naming.

### Dragging files onto a chat

The main window sets `dragDropEnabled: false` in `tauri.conf.json`, so the webview receives the OS drag events instead of Tauri's own drop handler. That is what lets one HTML5 `dragover`/`drop` path work on all three OSes and in `vite dev` with the mock data: Windows blocks HTML5 drag events while Tauri's handler is on, and `getCurrentWebview().onDragDropEvent` reports absolute paths, which the send path cannot take (it carries bytes, not a path). A dropped file is read in the webview and goes through the same `send_attachment` call as the file picker. Nothing in the chain limits the file size.

### Window and app icons

`bundle.icon` in `tauri.conf.json` lists `icons/icon.png` (512 px) first because Tauri's `default_window_icon()` is the *first* `.png` (Linux) or the first entry of the first `.ico` (Windows; `icon.ico` has its 256 px image first). On Linux the main window icon is additionally set from the embedded 512 px PNG, which is what X11 alt-tab switchers read (`_NET_WM_ICON`); macOS uses `icon.icns` (up to 1024 px) from the bundle. The `.deb` installs every listed PNG into the matching `hicolor/<size>/apps/` folder.

| | Linux (X11 and Wayland) | Windows | macOS |
|---|---|---|---|
| Image / sticker | `image/png` + `text/uri-list` + `x-special/gnome-copied-files` + KDE "copy, not cut" hint | DIB image + registered `PNG` format (keeps transparency) + `CF_HDROP` | PNG on the pasteboard + file URL |
| Video, audio, document | `text/uri-list` + `x-special/gnome-copied-files` + KDE hint + `text/plain` path | `CF_HDROP` + Unicode text path | file URL |
| Backend | X11: `x11rb` selection owner thread; Wayland: `wl-clipboard-rs` (wlr/ext data-control) | `clipboard-win` | `NSPasteboard` via `objc2` |

Behaviour notes:

- **Why `clipboard-rs`:** it is the small crate that can set image data, a file list and extra formats in one clipboard write on all three OSes (arboard can only set one kind at a time, and on Linux offers only `text/uri-list`, which Nautilus-style managers ignore). It is pure Rust on Linux (no GTK/xcb C libraries).
- **Memory:** nothing decoded is kept. PNG files are passed through as raw bytes; JPEG/WebP/GIF/BMP are decoded once and re-encoded to PNG inside the copy call; images over 64 megapixels are copied as a file only. On Linux the clipboard owner must keep the (compressed) PNG until another app replaces the clipboard, and the context is one idle thread created on first use.
- **Wayland:** the backend is chosen at runtime. Compositors without a data-control protocol (GNOME/Mutter) make `clipboard-rs` fall back to XWayland, which works for pasting into other apps while Shuttle runs.
- **Fallback:** if the native copy fails, only the file path is copied as text and the toast says so. The button never does nothing.
- **Windows paths:** `canonicalize` yields `\\?\C:\...`; the prefix is stripped before `CF_HDROP` because Explorer rejects it.
- **Unverified here:** Windows, macOS and native Wayland were written from the library sources and not run; the X11 path was checked with `xclip` (`cargo test live_ -- --ignored --nocapture` lists the targets and reads them back; on Wayland it uses `wl-paste`).

### Startup and idle cost

Shuttle opens **one** window and keeps one WebView process. The boot screen is inline HTML and CSS in `src/app.html` (`#boot-splash`), painted before any app CSS or JS runs and removed by `+layout.svelte` once the app config is applied (with a 15 s fallback if that round-trip hangs). There is no second transparent always-on-top window, which used to leave a second WebKitWebProcess running for the life of the app after the splash closed. The behaviour is the same on Linux, Windows and macOS.

Nothing animates while the app is idle: the sidebar's active-account ring is a static gradient, unread badges do not pulse, a chat preview scrolls its text only while its row is hovered or focused, and loading spinners run only while a real load is pending. `prefers-reduced-motion` stops the remaining transitions. The window title is set once at startup and again only when the unread count changes; there is no per-second redraw.

On Linux the WebView gets WebKit's smallest cache model (`DocumentViewer`), no page cache and no WebGL, since the UI draws 2D canvas only. `performance.low_memory_webview` in `config.json` (default `true`) turns that off when something needs WebGL (see [storage.md](storage.md#configjson)). Windows and macOS keep their engines' defaults, and the hardware-acceleration policy is unchanged on all three. Conversation rows carry `content-visibility: auto`, so rows below the fold skip layout and paint until they scroll into view.

Closing the window hides it to the tray, so for most of the day Shuttle's WebView is alive for a UI nobody is looking at. After `performance.unload_hidden_after_secs` hidden (default 120), `src-tauri/src/main_window.rs` destroys the window and its renderer process exits. The tray icon, a second launch and the macOS Dock icon all go through `main_window::show`, which rebuilds the window from the `main` entry in `tauri.conf.json` and re-runs the per-window setup (`prepare_main_window`). The frontend restores the open chat, its filters and each chat's unsent draft from one small `localStorage` key, and `current_call` puts a call panel back.

On Linux, destroying the window is not enough on its own: WebKitGTK keeps its `WebProcess` (the renderer) running, so the unload also calls `webkit_web_view_terminate_web_process`. Measured on this repo's dev build, a loaded window held about 137 MB of app PSS plus 191 MB of renderer and 40 MB of network process; with the window unloaded it was 165 MB of app PSS and 45 MB of network process, with no renderer process at all. A rebuild takes 0.1-0.2 s to map the window and about a second to paint the same chat. Windows (WebView2) and macOS (WKWebView) compile and follow the same lifecycle, but whether their renderer exits on unload was not measured here.

The unload is held off while a call is ringing or connected (`call.*` events tracked in Rust), and `RunEvent::ExitRequested` with no exit code is prevented, because losing the last window is not a quit: tray Quit and restart pass a code and still exit.

### Desktop notification identity

Notifications go through `notify-rust` (`src-tauri/src/notifications.rs`), and each OS decides the sender name differently. `register_app_identity` runs at startup.

- **Windows:** a toast is attributed to its AppUserModelID, and without one the library borrows PowerShell's. Shuttle sends `com.shuttle.app` (the `identifier` in `tauri.conf.json`) and writes `HKCU\Software\Classes\AppUserModelId\com.shuttle.app` with the display name and an icon copied to the data folder, so development builds are named correctly too. The uninstaller leaves that key behind.
- **macOS:** Shuttle asks for its bundle identifier. This only works for an installed bundle; a development build keeps the system default sender. Not run on macOS here.
- **Linux:** the name "Shuttle" travels with each notification.

A message notification has a title (the chat, or "Sender · Chat" outside direct chats), a context line ("Platform · Account") and the text. Windows and macOS show the context as the subtitle; the Linux notification spec has none, so there it is the first line of the body.

### Microphone and camera access

The recorder and native video calls call `navigator.mediaDevices.getUserMedia`, which every webview engine treats as a permission request. Shuttle answers it in `src-tauri/src/permissions.rs` (`install`, called from `setup` for the main window and when the legacy call window is built) and leaves every other request on the engine's default answer. The window label decides the grant, so no caller can hand the app UI another surface's permissions.

Shuttle grants the main UI both microphone (voice notes and WhatsApp calls) and camera (video calls in `CallPanel`); webview `getDisplayMedia` permission requests use the same camera grant where the engine asks, and screen sharing falls back to the ffmpeg frame stream in `screen_capture.rs` when the desktop has no screen-cast backend. The legacy embedded WhatsApp Web call window, kept as a fallback for an older connector, gets both grants only on `https://web.whatsapp.com`. Telegram calls capture audio in the connector process and play it in the connector; WhatsApp calls capture and play audio in the main webview over the call's token websocket, so the browser's `echoCancellation` applies, while the same socket carries WebCodecs video. See [WhatsApp calls](#whatsapp-calls-audio-and-video).

| | Linux (WebKitGTK) | Windows (WebView2) | macOS (WKWebView) |
| --- | --- | --- | --- |
| Why it was denied | nothing handled the webview's `permission-request` signal, and WebKit denies an unhandled one | wry only answers clipboard requests, so WebView2 fell back to its own browser prompt | not denied: wry's UI delegate already grants media capture |
| Caveat | none | none | wry's delegate grants the camera to every origin, and overriding it would drop its file picker and window handling |
| What Shuttle does | connects the signal and allows audio and video capture from the app origin, and audio plus video from `https://web.whatsapp.com` in the legacy call window; denies everything else | adds a `PermissionRequested` handler with the same two rules | nothing in code; the bundle needs usage descriptions |
| Packaging requirement | none; capture needs PipeWire or PulseAudio at runtime | none | `Info.plist` (`NSMicrophoneUsageDescription`, `NSCameraUsageDescription`) plus `entitlements.plist` (`com.apple.security.device.audio-input`, `com.apple.security.device.camera`, applied when the bundle is signed and hardened) |
| Verified | on Linux, by a real WebKitGTK webview: `cargo test --lib live_ -- --ignored --nocapture` (microphone only) | code review only | code review only |

The microphone and camera are granted to `tauri://localhost`, `http://tauri.localhost`, `https://tauri.localhost` and the Vite dev server on `localhost:1420`. A page served from anywhere else is refused, so a link opened inside the app cannot record. On macOS the first recording shows the macOS prompt once and never again. The dialog text names the macOS or Windows switch on a real OS denial (`src/lib/micErrors.ts`), and says nothing about settings on Linux, which has no such switch.

### WhatsApp calls (audio and video)

WhatsApp calls run inside the GOWA sidecar, on the **same linked device** the account already uses for messages. Patch `0004-shuttle-calls.patch` adds `meowcaller` (the WhatsApp VoIP stack: call keying, relay, MLow audio, H.264 video) on GOWA's whatsmeow client, so no second sign-in or embedded WhatsApp Web window is needed for new calls. The connector advertises `calls:audio` and `calls:video`; the core's existing call protocol, floating `CallPanel` and incoming-call card drive it.

- **Control path.** GOWA's authenticated, device-scoped REST routes are `POST /shuttle/call/{start,accept,reject,hangup,mute,video,screen-share}` and `GET /shuttle/call/active`. The connector asks `active` after every websocket reconnect and ends the calls GOWA no longer has. Call requests run on their own lanes in the connector, so a slow start never delays a message. The connector translates its `start_call`, `accept_call`, `reject_call`, `hangup_call`, `set_call_muted`, `set_call_video` and `set_call_screen_share` requests onto them and emits the core's `call.ringing`, `call.connected`, `call.ended` and `call.error` events from GOWA's `call.state` websocket events. Outbound calls carry Shuttle's core call id as `call_id` so events racing the HTTP response still map to the right chat; inbound calls use GOWA's call id.
- **Audio in the browser wins the echo fight.** Meowcaller still codes and schedules audio, but the microphone and speaker are the webview's (`getUserMedia({audio:{echoCancellation:true, noiseSuppression:true, autoGainControl:true}})`, played through the same 16 kHz `AudioContext`). The browser's echo canceller needs the local playback reference, so in addition to WebKit's `echoCancellation` constraint Shuttle runs its own software echo canceller (`src/lib/echoCancel.ts`) on the microphone frames: it records every remote frame in the playback timeline (`AudioContext` time × 16 kHz), finds the speaker-to-mic delay by block correlation, removes the echo with a partitioned-block frequency-domain Kalman filter, and turns down what is left using the filter's own estimate of the remaining echo. The filter learns more slowly while the local person speaks, so their voice is kept. In simulation it needs about 6 seconds of the other person's speech to pass 30 dB and gives roughly 11-16 dB before that. `CaptureClock` keeps the microphone aligned with playback after the page drops audio buffers. PCM travels as 60 ms s16le frames tagged `0x01` on the call's `/shuttle/call/media` websocket; GOWA's meowcaller Player pulls browser frames (sending silence when none are queued) and sends decoded peer frames back over the socket. Mute calls meowcaller's `SetMuted`. The shared `AudioContext` is resumed inside the call/answer click (`primeCallAudio`) so autoplay policy does not suspend it.
- **Video in the webview.** The same token websocket carries tagged `0x02` H.264 Annex-B. `CallMediaSession` (`src/lib/callMedia.ts`) captures the camera, encodes 640×480 landscape or 480×640 portrait at 15 fps with WebCodecs `VideoEncoder`, and decodes the peer's frames onto a canvas. WebKit's `VideoDecoder` rejects Annex-B without a codec description, so incoming access units are parsed for SPS/PPS, converted to AVCC length-prefixed frames with an `avcC` description, and decoded only from an IDR keyframe; Chrome accepted Annex-B directly, which hid this in the original example. Audio continues if the camera, WebCodecs or the video socket fails; the panel shows the note and keeps the call running with audio only. Outgoing H.264 is packetized NAL by NAL (RFC 6184): GOWA's build applies `connectors/gowa/meowcaller-video-nal.patch` to the local meowcaller copy because WebKitGTK's encoder emits several slice NALs per access unit and upstream wrapped the whole Annex-B unit as one RTP NAL.
- **Video upgrade, camera toggle and screen sharing.** A connected audio call can switch to video: `set_call_video` action `start` asks the peer to upgrade (meowcaller state 11), `accept`/`reject` answer a peer request (states 4/5), `cancel` withdraws a pending request, and `disable`/`enable` toggle the camera (states 0/1). The webview starts and stops the camera encoder on demand without recreating the media socket; peer video state arrives as `video.state` control messages and shows an Accept/Decline prompt when the peer requests an upgrade. Screen sharing replaces the camera source with the active display, encoded at 1280×720 with the source letterboxed, and announces `StartScreenShare`/`StopScreenShare` (best effort for 1:1 peers). `getDisplayMedia` is tried first; when the webview or desktop has no screen-capture backend (no ScreenCast portal, old WKWebView) the Tauri commands `start_screen_capture`/`stop_screen_capture` in `src-tauri/src/screen_capture.rs` stream JPEG frames from a separate `ffmpeg` process on the `screen-capture-frame` event (`x11grab` on Linux X11, `gdigrab` on Windows, `avfoundation` on macOS), primary monitor only; `screen-capture-ended` reports an ffmpeg that stopped. Wayland without a portal returns an error. If neither is available the panel shows an error and the call stays audio/video-only. Stopping a share returns to the camera if it was on.
- **Layout, fullscreen and detach.** The call controls are icon buttons (`CallIcon.svelte`) whose tooltip and accessible name say what a click does. The rectangle button switches how others see you, which reconfigures the encoder between horizontal and vertical (the center-4:3/3:4 crop is upright, so the peer does not need rotation metadata). The fullscreen button toggles a full-window overlay and asks Tauri to fullscreen the window (`core:window:allow-set-fullscreen`); the detach button turns the corner panel into a movable/resizable floating panel with dock, smaller and larger controls.
- **Incoming calls.** Meowcaller receives the offer; GOWA arms a 45-second ring timeout (rejecting an unanswered call), publishes `call.state` with the caller, mode and media token, and the connector emits `call.ringing`. Answer calls GOWA's accept route, which starts media and later publishes `call.connected`; Reject declines through meowcaller. Outbound calls also publish a connector `call.ringing` with the media URL so the browser can start capture while the call rings. An outbound call nobody answers ends after 60 seconds. Group offers are ignored by this call manager (1:1 only).
- **Ring tones.** `src/lib/callTones.ts` synthesizes both tones with Web Audio on the shared call `AudioContext` (no asset download): an outbound ringback of 440 + 480 Hz bursts every 3.2 s, and a brighter two-note incoming ring every 2.4 s. The tones stop as soon as a call connects, ends, or an incoming ring is answered. The context is unlocked on the first app gesture so an incoming call can ring before any call button was pressed.
- **Duration after the call.** `CallPanel` shows a live `m:ss` duration (or `h:mm:ss` past an hour) from the moment the call connected, using the core's `call.connected` timestamp. On `call.ended`/`call.error` the panel stays visible with the frozen duration for up to 10 seconds (with a **Close** button to dismiss it sooner) before the page clears it. The page keeps all call state in `src/lib/callSession.ts`, pure functions that give the same result whichever order events and replies arrive in.
- **Legacy fallback.** The old embedded WhatsApp Web window (`src-tauri/src/whatsapp_call.rs`, `open_whatsapp_call`) and its per-account `whatsapp-web/` browser profile remain only for an older connector that does not advertise `calls:`. New installs never open it or need a second linked device; existing profiles can still be removed from Linked devices on the phone.
- **Verification status:** live WhatsApp audio calls worked on Linux/WebKitGTK against an iPhone (bring-up, mute and hang-up verified on 2026-12-26); speaker echo cancellation was added afterwards. The RFC 6184 video packetization fix, software echo cancellation, call duration/10-second summary, camera upgrade/toggle and screen sharing still need live verification across Linux, Windows and macOS.
- **macOS gap (legacy window only):** WKWebView on macOS 13 and earlier cannot isolate a data store, so two legacy call-window accounts would share one WhatsApp Web session there. New native calls do not use that profile.

### Telegram calls (audio and video)

The Telegram connector places and receives 1:1 calls itself, inside the connector process, through [ntgcalls](https://github.com/pytgcalls/ntgcalls) (`ntgcalls==3.0.7`, LGPL-3.0). No web view is involved: the connector speaks Telegram's call protocol and captures the microphone from its own process, which keeps an idle Shuttle as light as it is without calls.

- **Audio first.** Outbound audio calls, incoming rings, accept, reject, hang up and mute are built. Video is not: an outbound video call answers with a message saying so, and an incoming video call can be answered with audio only. Telegram advertises `calls:audio` only, so the UI shows no video call button for it.
- **Packaging.** `ntgcalls` ships as its own component, `python:deps:telegram-calls`, extracted to `components/python-deps/telegram-calls/` and put on the connector's `PYTHONPATH` (`ComponentManager::pythonpath_for_connector`). `scripts/publish-components.sh` builds the pack against the bundled runtime's exact CPython minor version (`--python-version`, `--abi`) and this platform's wheel tag, because the extension module is compiled per CPython version. It is a best-effort component: a platform with no wheel publishes no pack, and a missing or failed download never stops Telegram from starting. The About page lists it as optional there, and a call button answers with a `call.error` naming what is missing.
- **Where it exists.** PyPI publishes ntgcalls wheels for Linux x86_64 and arm64 (glibc 2.28 or newer), Windows amd64, and macOS 14 and later on Apple Silicon. macOS Intel and Windows arm64 have no wheel, so Telegram calls are unavailable there.
- **Buttons.** A direct chat on a Telegram account shows the audio call button (`calls:audio`). Groups and channels do not: the call path is 1:1.
- **Call ids.** The core mints the id the UI carries and hands it to the connector in `start_call`. Telegram names a call with its own id, so `ntgcalls` events are translated: `call.*` payloads are rewritten to the core id and the local conversation, while accept, reject, hangup and mute travel to the connector under the id it knows (`CallLink` in `src-tauri/src/connectors/mod.rs`). Without that, hangup would reach the connector as an unknown call.
- **In a call.** The panel floats over the chat, so the rest of the app stays usable while the call runs. It carries mute (`set_call_muted`) and hang up (`hangup_call`), and it closes only when the person ends the call or the connector reports `call.ended`. An inbound ring shows the notification card with **Reject** (`reject_call`) and **Answer** (`accept_call`, then the call panel takes over).
- **Remote video is not built for Telegram.** Neither side's Telegram picture is carried: nothing moves frames from the connector to the UI. The call panel now has a video surface and `src/lib/callMedia.ts` (used by WhatsApp audio/video calls over the token websocket), but Telegram's connector still has no frame path to feed it.
- **Permissions.** The connector is a child process of Shuttle, so macOS attributes its capture to the app: the bundle needs `NSMicrophoneUsageDescription` and `NSCameraUsageDescription` (`Info.plist`), plus `com.apple.security.device.audio-input` and `com.apple.security.device.camera` when it is signed and hardened (`entitlements.plist`). Those keys are already there for voice notes and the WhatsApp call window, and their text now names Telegram. Linux needs PipeWire or PulseAudio; Windows needs the microphone privacy switch on, with no bundle change.
- **Unverified here.** No live Telegram call was placed or received. The core path, the id translation, the install gating, unit tests and type checks were run, and the wheel resolution was proven with `pip` for each supported platform tag. Audio, ringing, mute and hangup against a real Telegram account were not exercised.

### Voice notes need ffmpeg
The recorder produces a 16 kHz mono WAV and the WhatsApp gateway (GOWA) re-encodes it to Opus with `ffmpeg` before sending, so `ffmpeg` has to be on the machine. The `.deb` declares `Depends: ffmpeg` and the `.rpm` requires `/usr/bin/ffmpeg`, so the package manager installs it. An AppImage, macOS or Windows install does not: the connector (`find_ffmpeg` in `whatsapp-connector.py`) looks at `SHUTTLE_FFMPEG_BIN`, `PATH`, a copy in `components/native/ffmpeg/`, and the usual folders a GUI app does not see on `PATH` (`/opt/homebrew/bin`, `/usr/local/bin`), then puts its folder on GOWA's `PATH`. If none is found a voice note fails with a message naming the install command (`brew install ffmpeg`, `winget install ffmpeg`). Bundling static builds for macOS and Windows as a `native:ffmpeg` component is not done yet. The same binary provides the fallback screen-share capture (`ffmpeg` in `screen_capture.rs`, found from `SHUTTLE_FFMPEG_BIN`, `PATH`, `/opt/homebrew/bin`, `/usr/local/bin` or the WinGet link folder); without it, screen sharing still works where the webview's own `getDisplayMedia` picker does.

## Rust target triples

| Platform | Typical triple | Bundle command |
| --- | --- | --- |
| Linux amd64 | `x86_64-unknown-linux-gnu` | `npm run tauri build` |
| Linux arm64 | `aarch64-unknown-linux-gnu` | `npm run tauri build` (on arm64 runner) |
| macOS universal | `universal-apple-darwin` | `npm run tauri build -- --target universal-apple-darwin` |
| macOS Intel only | `x86_64-apple-darwin` | `npm run tauri build -- --target x86_64-apple-darwin` |
| macOS Apple Silicon | `aarch64-apple-darwin` | `npm run tauri build -- --target aarch64-apple-darwin` |
| Windows amd64 | `x86_64-pc-windows-msvc` | `npm run tauri build` |
| Windows arm64 | `aarch64-pc-windows-msvc` | `npm run tauri build` (on arm64 runner) |

On Windows, prefer the **MSVC** toolchain (Visual Studio Build Tools). Cross-compiling Windows arm64 from amd64 is possible but not the default CI path.

## Local release build

```bash
# From repo root — builds for the host OS/arch
./scripts/build-release.sh

# macOS fat binary (Intel + Apple Silicon)
./scripts/build-release.sh -- --target universal-apple-darwin
```

Artifacts land under `shuttle-app/src-tauri/target/release/bundle/`.

## CI

`.github/workflows/ci.yml` runs on every pull request and every push to `main`, on Linux (amd64): interface, Python and Rust tests, a full build with `scripts/build-linux.sh`, the Go connector tests, and checks for leaked secrets, licenses and known flaws. The build is kept for seven days so it can be tried out.

`.github/workflows/build.yml` builds Fedchat for Linux (x86_64), macOS (Apple silicon and Intel) and Windows (x86_64) when the code on `main` changes. On macOS and Windows it also starts the app once with an empty data folder. The builds are not signed, and nobody has used them with real accounts on macOS or Windows yet.

`.github/workflows/release.yml` is started by hand. It runs the builds and puts them in a draft release.

## Prerequisites by OS

### Linux (Debian / Mint / Ubuntu)

```bash
sudo apt install \
  build-essential pkg-config python3 \
  libglib2.0-dev libgtk-3-dev libwebkit2gtk-4.1-dev \
  libjavascriptcoregtk-4.1-dev libsoup-3.0-dev librsvg2-dev \
  libdbus-1-dev libssl-dev libayatana-appindicator3-dev libxdo-dev
```

### macOS

- Xcode Command Line Tools
- Rust via [rustup](https://rustup.rs)

### Windows

- [Visual Studio Build Tools](https://visualstudio.microsoft.com/visual-cpp-build-tools/) (MSVC, Windows SDK)
- [WebView2](https://developer.microsoft.com/microsoft-edge/webview2/) (usually preinstalled on Windows 11)
- Rust via rustup with `x86_64-pc-windows-msvc` or `aarch64-pc-windows-msvc`

## Android (future)

Shuttle is a **Tauri 2 desktop** app today. A future Android build would likely use [Tauri mobile](https://v2.tauri.app/start/) (or a companion app) and would require:

- Replacing or rethinking **sidecar connectors** (no arbitrary child processes on mobile)
- Network-specific **SDK integrations** instead of Python subprocesses
- Separate signing, Play Store policy, and background-sync constraints

Until that work lands, treat Android as **roadmap only**. The `cdylib` / `staticlib` crate types in `Cargo.toml` are kept compatible with a future mobile shell but nothing is wired up yet.

## Message actions

Reacting, editing, deleting and translating are the same on Linux, Windows and macOS: the rules live in Rust (`connectors/message_ops.rs`, `db/chat.rs`), the WhatsApp calls go through the shared GOWA HTTP API, and translation is a plain HTTPS request from the core to the server set in Settings (it honours the `HTTPS_PROXY` / `HTTP_PROXY` environment variables). Nothing here touches OS APIs or file paths. Which actions a network offers comes from its `actions` capabilities, so the menu is the same on every OS; today only WhatsApp has any.

## Known gaps

- **macOS 11 and earlier** cannot capture audio in WKWebView; WebKit only added `getUserMedia` on macOS 12. Everything newer works.
- **Telegram calls** need macOS 14 or later on Apple Silicon, or Linux (glibc 2.28+) or Windows on x86_64. The `ntgcalls` wheel does not exist for macOS Intel or Windows arm64, so calls are unavailable there while messaging works.
- **32-bit** (i686, armv7) is still out of scope. Tauri/WebKit packaging plus native helper coverage makes it non-trivial rather than a quick win.
- **Linux i386 / musl-only** distros are untested; glibc-based builds are the default.
- **GPL signal-cli** is downloaded on demand when you add a Signal account (license text ships with the app; see [licensing.md](licensing.md)).

Desktop unread badges use the operating system’s taskbar or Dock support. On Linux, badge visibility depends on the desktop shell and its launcher integration. The window title also shows the unread total; muted accounts and muted or archived chats are excluded, matching the sidebar count.
