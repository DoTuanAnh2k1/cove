# Security policy

## Reporting a vulnerability

Please do not open a public issue for a security problem. Use GitHub's private vulnerability reporting on this repository (Security tab, "Report a vulnerability"). Include the Fedchat version, your OS, and the steps to reproduce.

You can expect an acknowledgement within a few days. Fixes ship in the next release, with credit if you want it.

## What not to send

Never attach session or credential files. That includes GOWA storage (`gowa/storages`), TDLib databases, signal-cli data, `config.json` with API keys, and backups. Redact phone numbers, tokens and keys from logs.

## Supported versions

Only the latest release receives fixes.

## Verifying downloads

Each [release](https://github.com/DoTuanAnh2k1/fedchat/releases) has a `SHA256SUMS` file. Run `sha256sum -c SHA256SUMS` next to the download. Releases are built by GitHub Actions from the tagged source, and are not signed. You can also build Fedchat yourself with `scripts/build-linux.sh`.

## How your messages are protected

Fedchat has no server and no account of its own. Your computer talks to each network directly.

**Protected**

- Messages, contacts and chat lists are stored in encrypted databases (SQLCipher, AES-256). Logins are encrypted too.
- The key is kept in your system keyring, not next to the data. Only if there is no keyring does it go into a file that only your user can read.
- The data folder can only be opened by your user.
- The WhatsApp helper listens on this computer only and refuses requests without its password.
- Usage statistics and crash reports are off, and Fedchat has no key to send them with. It only asks GitHub every few hours whether there is a new version.
- View-once photos and videos on Messenger, Instagram, WhatsApp and Telegram are not shown or stored. Fedchat tells you to open them on your phone.

**Not protected, so you know**

- **Pictures, videos, files, avatars and link previews you have loaded are stored unencrypted** in that folder, as are some chat ids, times and the WhatsApp helper's log. Turn on full-disk encryption if others can get at your disk.
- There is no app lock. Whoever uses your unlocked computer can read your chats, and so can any program running as your user.
- Link previews are on. When a message with a link appears, your computer visits that site, which then sees your IP address. Turn it off in **Settings → Privacy**.
- Encryption between people is up to each network. WhatsApp chats and encrypted Messenger chats are end-to-end encrypted with Fedchat as one of your devices. Ordinary Telegram, Instagram, Zalo and WorkAI chats can be read by the company that runs them, with or without Fedchat.
- Nobody independent has audited this code.

More detail: [docs/storage.md](docs/storage.md) and [PRIVACY.md](PRIVACY.md).
