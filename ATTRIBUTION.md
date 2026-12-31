# Attribution

Shuttle’s own source (the Tauri/Svelte app, Rust core, and Python connector wrappers) is licensed under the [GNU AGPL-3.0-or-later](LICENSE), and so are the changes that make it Fedchat. [NOTICE](NOTICE) names the copyright holders. Below, "Shuttle" also means Fedchat, unless it says otherwise.

This file credits the third-party software Shuttle talks to or optionally downloads. Those components keep their own licenses. Shuttle does **not** relicense them.

The installer ships only Shuttle itself plus license texts. Connector helpers (**signal-cli** (GPL-3.0), GOWA, TDLib `tdjson` and an embedded CPython runtime) are published as separate components on Shuttle's GitHub release and downloaded on demand when you add an account. Whoever hosts or redistributes those component files must satisfy their licenses; license texts ship in the app bundle under `licenses/` and in Settings → Attributions.

The Shuttle name and logo (`shuttle-logov1.1.*`, `shuttle-app/static/shuttle-logo.*`) are not licensed under the AGPL for use as a brand; see [docs/licensing.md](docs/licensing.md#names-and-logos).

Network names and logos (WhatsApp, Telegram, Signal, Messenger, Instagram, Facebook, and others) are trademarks of their respective owners. Shuttle is an independent project and is not affiliated with, endorsed by, or sponsored by those companies.

A network may limit, suspend or ban accounts that use third-party connectors. You connect accounts at your own risk; see [Third-party connectors and your accounts](README.md#your-messages).

## Connector backends

These are the libraries and binaries the sidecars use. Shuttle’s wrappers live in `connectors/` and speak a private stdin/stdout JSON protocol; they do not embed these projects’ source.

| Shuttle connector | Third-party software | Role | License | Source |
| --- | --- | --- | --- | --- |
| WhatsApp | **GOWA** (`go-whatsapp-web-multidevice`) | Local REST + WebSocket gateway, bound to `127.0.0.1` | MIT | [aldinokemal/go-whatsapp-web-multidevice](https://github.com/aldinokemal/go-whatsapp-web-multidevice) |
| WhatsApp | **SQLite3 Multiple Ciphers** | Encrypted SQLite (SQLCipher 4 format) linked into the patched GOWA | MIT (bundles public-domain SQLite and other permissive code) | [utelle/SQLite3MultipleCiphers](https://github.com/utelle/SQLite3MultipleCiphers) |
| WhatsApp | **whatsmeow** / **hypermeow** | WhatsApp Web multi-device protocol library used by GOWA; the hypermeow fork adds the exported call internals meowcaller uses | MPL-2.0 (hypermeow: MPL-2.0 upstream-derived files + MIT additions) | [tulir/whatsmeow](https://github.com/tulir/whatsmeow) · [polymorfa/hypermeow](https://github.com/polymorfa/hypermeow) |
| WhatsApp | **meowcaller** | WhatsApp VoIP call stack linked into the patched GOWA for native audio/video calls (MLow codec, RTP/SRTP, call signaling); built from a local copy with Shuttle's RFC 6184 video packetization and upgrade reject/cancel patch (`connectors/gowa/meowcaller-video-nal.patch`); browser audio/video media runs in the Shuttle webview | MIT | [purpshell/meowcaller](https://github.com/purpshell/meowcaller) |
| Telegram | **TDLib** (`tdjson`) | Official Telegram client library, loaded locally | Boost Software License 1.0 | [tdlib/td](https://github.com/tdlib/td) |
| Telegram | **aiotdlib** release assets | Optional source of prebuilt `tdjson` shared libraries (`./connectors/tdlib/fetch.sh`) | MIT | [pylakey/aiotdlib](https://github.com/pylakey/aiotdlib) |
| Telegram | **ntgcalls** | Telegram call engine, loaded by the connector for 1:1 audio and video calls | LGPL-3.0 | [pytgcalls/ntgcalls](https://github.com/pytgcalls/ntgcalls) |
| Signal | **signal-cli** | Local JSON-RPC client for Signal (separate sidecar, downloaded on demand) | GPL-3.0 | [AsamK/signal-cli](https://github.com/AsamK/signal-cli) |
| Messenger, Instagram | **mautrix-meta** (`pkg/messagix`, `pkg/instameow`) | Unofficial client for the web protocols of Facebook and Instagram, linked into both connectors | AGPL-3.0-or-later | [mautrix/meta](https://github.com/mautrix/meta) |
| Messenger themes | **Hermes** | How Messenger is asked for the theme of a chat. No code was copied | AGPL-3.0 | [gklka/Hermes](https://github.com/gklka/Hermes) |
| Messenger | **whatsmeow** | End-to-end encrypted chats | MPL-2.0 | [tulir/whatsmeow](https://github.com/tulir/whatsmeow) |
| Zalo | **zca-go** | Unofficial client for the protocol of Zalo Web, copied into `connectors/zalo/zca` | MIT | [panoti/zca-go](https://github.com/panoti/zca-go) |
| Email | Pimalaya IO and Stalwart mail-parser / mail-builder | Gmail, Microsoft Graph, IMAP, SMTP and MIME | MIT OR Apache-2.0 | [Pimalaya](https://github.com/pimalaya) · [Stalwart](https://github.com/stalwartlabs) |

### WhatsApp / GOWA

Downloaded by `./connectors/gowa/fetch.sh` into `connectors/gowa/whatsapp`. Shuttle starts GOWA as `whatsapp rest --host=127.0.0.1` with HTTP basic auth and never binds it to the LAN.

Shuttle builds GOWA from the pinned commit with the patches in `connectors/gowa/patches/` and links it against SQLite3 Multiple Ciphers (MIT). Patches 0001-0003 add no Go module. Patch 0004 (native WhatsApp calls) adds **meowcaller** (MIT; copied locally and patched by `connectors/gowa/meowcaller-video-nal.patch` for per-NAL video packetization and video-upgrade reject/cancel) and **hypermeow** (MPL-2.0 fork of whatsmeow, with Shuttle's build-time migration renumbering in `build.sh`), with their permissive transitive dependencies (pion, zerolog, protobuf, edwards25519 and go-mp3); it replaces GOWA's whatsmeow dependency with hypermeow and links the same GPL-3.0 libsignal-protocol-go library GOWA already used. The notices for the SQLite encryption code are in [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md), which also ships in the GOWA component package beside the executable and in the app bundle.

GOWA is MIT-licensed. It uses **whatsmeow** / **hypermeow** (MPL-2.0). MPL-2.0 is file-level copyleft: unmodified whatsmeow/hypermeow may be used in a larger work, but modifications to those files must stay under MPL-2.0.

### Telegram / TDLib

Downloaded by `./connectors/tdlib/fetch.sh` (prebuilt `tdjson` from aiotdlib releases) or built from [tdlib/td](https://github.com/tdlib/td). Telegram accounts also need your own `api_id` and `api_hash` from [my.telegram.org](https://my.telegram.org).

### Telegram calls / ntgcalls

**ntgcalls** (version 3.0.7, LGPL-3.0, [pytgcalls/ntgcalls](https://github.com/pytgcalls/ntgcalls)) is the call engine the Telegram connector loads for audio and video calls. It is a compiled Python extension module shipped as its own component, `python:deps:telegram-calls`, built by `./scripts/publish-components.sh` from the wheel PyPI publishes for each platform and CPython version. It is not linked into the Shuttle binary: it is downloaded on demand and loaded inside the connector process, which is a separate program that talks to the core over the stdin/stdout JSON protocol.

Because LGPL-3.0 asks that a user be able to replace the library, keep these facts with any redistribution of that component:

1. The library stays a separate, replaceable file in `components/python-deps/telegram-calls/`; nothing in Shuttle links it statically, and the connector imports it at runtime.
2. Upstream source for the exact version is [pytgcalls/ntgcalls](https://github.com/pytgcalls/ntgcalls) (tag `v3.0.7`), and the wheel is unmodified.
3. LGPL-3.0 requires the license text and copyright notices to travel with the library; the wheel ships `LICENSE` and `THIRD_PARTY_NOTICES.md` inside `ntgcalls-3.0.7.dist-info/licenses/`, which the pack keeps.

Republish the component with its `dist-info` folder intact so the notices stay with the binary. Anyone who re-hosts the pack takes on the same duties.

### Signal / signal-cli

Fetched by `./connectors/signal/fetch.sh`, published as a component on Shuttle's GitHub release, and downloaded when you add a Signal account. **signal-cli is GPL-3.0.** Shuttle’s wrappers talk to it as a separate process over JSON-RPC.

Whoever hosts or redistributes the signal-cli component (including the Shuttle project's own releases) must:

1. Include the GPL-3.0 license text (`licenses/signal-cli-GPL-3.0.txt` in the app bundle).
2. Preserve copyright notices and `SOURCE.json` metadata under `connectors/signal/`.
3. Offer corresponding source for signal-cli (upstream: [AsamK/signal-cli](https://github.com/AsamK/signal-cli)).

Shuttle is AGPL-3.0-or-later; signal-cli runs as a separate GPL-3.0 process that Shuttle talks to over JSON-RPC and is not linked into the app. Each license applies to its own program.

Developers can still point Shuttle at a system-installed binary with `SHUTTLE_SIGNAL_CLI`.

### Messenger / Instagram / Zalo

`mautrix-meta` and `zca-go` talk to unofficial private APIs. They are not affiliated with Meta or Zalo. Session cookies are as sensitive as a password; see [docs/storage.md](docs/storage.md). Using them may violate the networks’ terms of service.

The three connectors are Go programs (`hop-thu-messenger`, `hop-thu-instagram`, `hop-thu-zalo`) that ship beside the app. Their exact library versions are in each `go.mod`.

(or use the embedded runtime from `./scripts/fetch-python-runtime.sh`).

## Application stack

Major libraries used by the desktop app (not an exhaustive dependency list). Rust crates are recorded in `shuttle-app/src-tauri/Cargo.lock`; npm packages in `shuttle-app/package-lock.json`.

| Project | Used for | License | Source |
| --- | --- | --- | --- |
| Tauri 2 | Desktop shell, IPC, bundling | MIT OR Apache-2.0 | [tauri-apps/tauri](https://github.com/tauri-apps/tauri) |
| Svelte 5 / SvelteKit | UI | MIT | [sveltejs/svelte](https://github.com/sveltejs/svelte) |
| Vite | Frontend toolchain | MIT | [vitejs/vite](https://github.com/vitejs/vite) |
| emoji-picker-element | Emoji picker | Apache-2.0 | [nolanlawson/emoji-picker-element](https://github.com/nolanlawson/emoji-picker-element) |
| Giphy JS SDK (`@giphy/js-fetch-api`) | GIF and sticker search | MIT | [Giphy/giphy-js](https://github.com/Giphy/giphy-js) |
| SunCalc | Sunrise/sunset times for the automatic theme | BSD-2-Clause | [mourner/suncalc](https://github.com/mourner/suncalc) |
| qrcode-generator | Draws the Telegram login QR code | MIT | [kazuhikoarase/qrcode-generator](https://github.com/kazuhikoarase/qrcode-generator) |
| libphonenumber-js | Parses international phone numbers for the chat header's country | MIT | [catamphetamine/libphonenumber-js](https://github.com/catamphetamine/libphonenumber-js) |
| countries-and-timezones | Country names and IANA timezones for the chat header's local time | MIT | [manuelmhtr/countries-and-timezones](https://github.com/manuelmhtr/countries-and-timezones) |
| python-build-standalone | Embedded CPython for connector sidecars | MPL-2.0 (runtime) · PSF (CPython) | [astral-sh/python-build-standalone](https://github.com/astral-sh/python-build-standalone) |
| rusqlite (bundled SQLCipher) | Local message store, encrypted at rest | MIT (rusqlite); SQLCipher is BSD-3-Clause; OpenSSL 3.x is Apache-2.0; LibTomCrypt is public domain | [rusqlite](https://github.com/rusqlite/rusqlite) |
| RustCrypto (`chacha20poly1305`, `hkdf`, `zeroize`) and `getrandom` | Sealing files at rest with per-purpose subkeys | MIT OR Apache-2.0 | [RustCrypto](https://github.com/RustCrypto) |
| tokio | Async runtime, sidecar processes | MIT | [tokio-rs/tokio](https://github.com/tokio-rs/tokio) |
| serde / serde_json | Serialization | MIT OR Apache-2.0 | [serde-rs/serde](https://github.com/serde-rs/serde) |
| keyring | OS credential store | MIT OR Apache-2.0 | [hwchen/keyring-rs](https://github.com/hwchen/keyring-rs) |
| dirs | Per-user data directory | MIT OR Apache-2.0 | [dirs-dev/dirs-rs](https://github.com/dirs-dev/dirs-rs) |
| Playwright | Optional screenshot script (`scripts/screenshot.mjs`) | Apache-2.0 | [microsoft/playwright](https://github.com/microsoft/playwright) |

To dump a full crate license report from a machine with cargo-license:

```bash
cd shuttle-app/src-tauri && cargo license
```

## Notices that apply when redistributing

1. Include this file, [NOTICE](NOTICE) and [LICENSE](LICENSE) with source and binary distributions of Shuttle itself.
2. If you ship GOWA, tdjson, signal-cli, mautrix-meta, or zca-go, include their license texts as well. Ship [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md) with every Shuttle app build and with the patched GOWA package: it carries the SQLite3 Multiple Ciphers, SQLCipher, LibTomCrypt and OpenSSL notices.
3. **Shuttle (AGPL-3.0-or-later):** keep the copyright and license notice and offer the corresponding source. See [docs/licensing.md](docs/licensing.md).
4. **signal-cli (GPL-3.0):** published as a downloadable component; include GPL text and source availability as above.
5. **whatsmeow (MPL-2.0):** if you modify whatsmeow (including via a patched GOWA), publish those file-level changes under MPL-2.0.
6. Messenger, Instagram and Zalo connectors use unofficial APIs; redistribution does not grant any right to those services.

See also Settings → **Attributions** in the app.
