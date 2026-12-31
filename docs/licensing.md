# Licensing

Fedchat is free software under the [GNU AGPL-3.0-or-later](../LICENSE). Anyone may use, change and share it, also commercially. If you give a changed version to others, or let people use it over a network, you must offer them its complete source under the same license.

## Whose code it is

- **Shuttle**, the base: copyright Mohammed Sheese Sheikh and Shuttle contributors.
- **The changes that make it Fedchat**: copyright DoTuanAnh2k1 and Fedchat contributors. Each contributor keeps the copyright to their own work.

[NOTICE](../NOTICE) states both. Keep it and `LICENSE` with every copy.

Fedchat cannot be offered under another license, such as the plain GPL-3.0 or a commercial one. Shuttle and mautrix-meta, which the Messenger and Instagram connectors link, came to us under the AGPL. Shuttle's owner sells a commercial license for Shuttle itself; it does not cover Fedchat.

## Parts by others

| Component | License | Where it is |
| --- | --- | --- |
| mautrix-meta | AGPL-3.0-or-later | linked into the Messenger and Instagram connectors |
| whatsmeow | MPL-2.0 | linked into the Messenger connector and GOWA |
| zca-go | MIT | copied into the Zalo connector |
| GOWA | MIT | downloaded when you add WhatsApp |
| TDLib | BSL-1.0 | downloaded when you add Telegram |
| ntgcalls | LGPL-3.0 | downloaded when you add Telegram; loaded by the connector process, not linked into the app |
| signal-cli | GPL-3.0 | downloaded when you add Signal; a separate process |
| Embedded CPython | MPL-2.0 / PSF | downloaded when needed |

The downloads come from the server of the Shuttle project. Whoever hosts or passes on a component takes on the duties of its license. Full credits: [ATTRIBUTION.md](../ATTRIBUTION.md).

## New dependencies

They must be compatible with AGPL-3.0-or-later. CI checks the Rust crates against `shuttle-app/src-tauri/deny.toml`.

## Names and logos

The AGPL does not cover names or logos. Fedchat uses its own, as Shuttle asks of modified versions, and other modified versions should do the same. The names and logos of the networks belong to their owners.

This page is a summary, not legal advice.
