# Licensing

Shuttle is **free and open source** under the [GNU AGPL-3.0-or-later](../LICENSE), and also offered under a separate paid [commercial license](../COMMERCIAL-LICENSE.md).

## Why AGPL plus a commercial license

The goal is that the community can read, run, change and build on Shuttle for free, while anyone who builds a paid product on it either shares their changes or pays.

- **Free path (AGPL-3.0-or-later).** Use, modify and redistribute Shuttle at no cost, including selling it or running it as a paid service. If you distribute a modified version, or let people use one over a network, you must publish the complete source of your version under the AGPL.
- **Paid path (commercial license).** If you cannot or will not publish your source (a closed product, a proprietary fork, an embedded or white-label build), you buy a commercial license from the project owner, Mohammed Sheese Sheikh (iam@shee.se). Terms are in [COMMERCIAL-LICENSE.md](../COMMERCIAL-LICENSE.md). Fees can be a flat fee or a revenue share.

The AGPL on its own cannot force anyone to pay. Money comes only from the commercial license, which companies buy so they do not have to share their code.

Shuttle is a **local-first desktop app**, and the connectors it talks to are separate programs under their own licenses.

## Third-party components

Shuttle integrates with separate connector backends (GOWA, TDLib, signal-cli, Python libraries, etc.). Those projects keep their own licenses. Shuttle does not relicense them.

| Component | License | Shipped with installer? |
| --- | --- | --- |
| Shuttle app + wrappers | AGPL-3.0-or-later (or commercial) | yes (this repo) |
| signal-cli | GPL-3.0 | downloaded on demand when adding Signal |
| Embedded CPython (python-build-standalone) | MPL-2.0 / PSF | downloaded on demand when needed |
| GOWA / TDLib | MIT / BSL-1.0 | downloaded on demand when adding WhatsApp / Telegram |
| mautrix-meta, whatsmeow | AGPL-3.0 / MPL-2.0 | yes, in the Messenger and Instagram connectors |
| zca-go | MIT | yes, in the Zalo connector |
| ntgcalls | LGPL-3.0 | downloaded on demand when adding Telegram; loaded by the connector process, not linked into the app |

Full credits: [ATTRIBUTION.md](../ATTRIBUTION.md) and **Settings → Attributions** in the app.

**Commercial license limit:** the commercial license covers only code the maintainers own or may relicense (see the CLA). It cannot cover third-party components. Their licenses still apply to whoever ships them.

## Account risk

Connectors are third-party software, and most use unofficial interfaces. A network may limit, suspend or ban an account that uses one. Users connect accounts at their own risk, and to the extent the law allows the maintainers are not responsible for the result. The full notice is in the [README](../README.md#third-party-connectors-and-your-accounts). Sections 15 and 16 of the AGPL disclaim warranty and limit liability for Shuttle itself.

## signal-cli (GPL-3.0)

There is no better maintained open option for Signal in a local sidecar today, so Shuttle **downloads signal-cli on demand** when you add a Signal account. The app shows a GPL acknowledgment before download. Shuttle talks to signal-cli over JSON-RPC; it is not linked into the Rust binary.

Shuttle's own GitHub releases host the signal-cli component, so the project is a distributor and must meet GPL-3.0: keep the license text and copyright notices, and make the corresponding source for the exact version shipped available. Upstream source: [github.com/AsamK/signal-cli](https://github.com/AsamK/signal-cli). License text is included in the Shuttle installer under `licenses/signal-cli-GPL-3.0.txt`. Anyone who re-hosts the component takes on the same duties.

Shuttle and the GPL signal-cli sidecar stay separate programs that talk over JSON-RPC; each license applies to its own program.

## WhatsApp calls (GOWA patch 0004)

The patched GOWA binary links **meowcaller** (MIT, [purpshell/meowcaller](https://github.com/purpshell/meowcaller)), a pure-Go WhatsApp VoIP library, on **hypermeow** (MPL-2.0 fork of whatsmeow with MIT additions, [polymorfa/hypermeow](https://github.com/polymorfa/hypermeow)). Its transitive dependencies include pion RTP/DTLS/SCTP/Opus packages (MIT), `go-mp3` (MIT), `zerolog` (MIT), `protobuf` (BSD-3-Clause), `edwards25519` (BSD-3-Clause) and the libsignal-protocol-go fork (GPL-3.0, the same Signal protocol library GOWA already linked through `go.mau.fi/libsignal`). It is built from source into the same MIT-licensed GOWA component; the GOWA binary is distributed separately from Shuttle, like TDLib and signal-cli. The build copies meowcaller locally and applies Shuttle's small MIT-licensed patch `connectors/gowa/meowcaller-video-nal.patch` (RFC 6184 per-NAL H.264 packetization and explicit video-upgrade reject/cancel methods). Audio capture/playback and video encoding/decoding happen in the Shuttle webview with standard browser APIs, not a linked native audio library. Screen-sharing fallback runs `ffmpeg` as a separate downloaded/installed helper process, not linked into Shuttle or GOWA. See `connectors/gowa/patches/0004-shuttle-calls.patch`.

## ntgcalls (LGPL-3.0)

Telegram audio and video calls use **ntgcalls** (LGPL-3.0, [pytgcalls/ntgcalls](https://github.com/pytgcalls/ntgcalls)). It is a compiled Python extension module, so it cannot be linked into the Rust binary, and it is not: it ships as its own component (`python:deps:telegram-calls`), is downloaded on demand for the platform and CPython version that needs it, and is loaded inside the connector process. That process is a separate program that talks to the core over a stdin/stdout JSON protocol.

LGPL-3.0 permits this because the library stays a separate, replaceable file in `components/python-deps/telegram-calls/` with its own license text, and upstream source for the exact version is public. The commercial license does not cover it; whoever redistributes that component keeps the LGPL-3.0 duties. Details and the redistribution checklist are in [ATTRIBUTION.md](../ATTRIBUTION.md#telegram-calls--ntgcalls).

## Contributing

Contributions need a signed [CLA](../CLA.md) so the project can keep offering the commercial license. You keep your copyright. The maintainers record each signature (GitHub user, name, date, CLA version) before merging. See [CONTRIBUTING.md](../CONTRIBUTING.md).

New source files may carry `SPDX-License-Identifier: AGPL-3.0-or-later`; files without a header are covered by the root [LICENSE](../LICENSE).

## Dependencies

Linked dependencies must be compatible with AGPL-3.0 **and** with relicensing under the commercial license. Avoid GPL-only, LGPL-only, AGPL, SSPL, BUSL and proprietary code in the binary; MPL-2.0 is fine when unmodified. Run `cargo deny check licenses` before releases.

Last manual check (2026-11-19, from `Cargo.lock` and `package-lock.json`): every Rust crate and npm runtime package is under MIT, Apache-2.0, BSD, ISC, Zlib, BSL-1.0, Unicode-3.0, CDLA-Permissive-2.0, Unlicense or CC0, or offers one of those as an option. The MPL-2.0 crates (`cssparser`, `selectors`, `dtoa-short`, `option-ext`) are used unmodified.

## Name and logo

The AGPL covers Shuttle's code, not its name or logo (`shuttle-logov1.1.*`, `shuttle-app/static/shuttle-logo.*`, `shuttle-app/src-tauri/icons/`). Forks may keep the notices but should use their own name and icon so users can tell them apart from official Shuttle builds. A commercial license includes the name or logo only if the agreement says so.

## Not legal advice

This document summarizes project intent. For compliance questions about your specific distribution or product, consult a lawyer.
