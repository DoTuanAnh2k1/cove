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
