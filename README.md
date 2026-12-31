<div align="center">

<img src="shuttle-app/static/fedchat-logo.svg" width="96" alt="Fedchat logo">

# Fedchat

**Every chat app you use, in one small panel.**

[![CI](https://github.com/DoTuanAnh2k1/fedchat/actions/workflows/ci.yml/badge.svg)](https://github.com/DoTuanAnh2k1/fedchat/actions/workflows/ci.yml) [![License: AGPL-3.0-or-later](https://img.shields.io/badge/license-AGPL--3.0--or--later-blue)](LICENSE)

English | [Tiếng Việt](README.vi.md)

</div>

> Do you ever have the problem of switching between every single chat app while you are "working"?
> Here is the solution.

![Fedchat: one chat list for six apps, a group chat, and one search across all of them](docs/images/fedchat.png)

Messenger, WhatsApp, Telegram, Zalo, Instagram and WorkAI in one list on the left of your screen. Press `Ctrl+Space`, answer, press it again. Fedchat is short for **Federation chat**.

- **One inbox:** filter by app, pin chats, search everything at once.
- **Full messaging:** pictures, videos, files, voice messages, replies, reactions, and forwarding between apps.
- **Your look:** themes from Messenger, Instagram and Telegram, plus your own backgrounds and nicknames.
- **Light:** about 350 MB of memory for all six apps while hidden, measured on one Ubuntu laptop.

![Fedchat: a chat with its own colours, the chat menu, and the settings](docs/images/fedchat-more.png)

## Quick install

Download the file for your system from [Releases](https://github.com/DoTuanAnh2k1/fedchat/releases).

**Linux** (Ubuntu 24.04 or newer, GNOME)

```bash
sudo apt install libwebkit2gtk-4.1-0 libayatana-appindicator3-1 libxdo3 gnome-keyring python3 ffmpeg
mkdir -p ~/.local/opt/fedchat
tar xzf fedchat-*-linux-x86_64.tar.gz -C ~/.local/opt/fedchat --strip-components=1
~/.local/opt/fedchat/hop-thu
```

**macOS** 13 or newer, Apple silicon (test build): open the `.dmg` and drag Fedchat to Applications. The first time, allow it under **System Settings → Privacy & Security → Open Anyway**.

**Windows** (test build): run the `-setup.exe`. If Windows warns you, choose **More info → Run anyway**.

The warnings appear because the builds are not signed. The macOS and Windows builds have not been used with real accounts yet.

Then add your accounts in **Settings → Accounts**. Telegram needs your own free API id and hash from [my.telegram.org](https://my.telegram.org).

## Shortcuts

| Keys | What happens |
| --- | --- |
| `Ctrl+Space` (macOS: `Option+Space`) | Show or hide the panel |
| `1` to `9` | Open that chat (`Alt` + number while typing) |
| `Ctrl+1` to `Ctrl+9` | All apps, or just one |
| `Esc` | Go back |

## Your messages

Your computer talks to each network directly; Fedchat has no server. Messages and logins are encrypted on your disk, but **downloaded pictures and files are not**, and there is no app lock. [SECURITY.md](SECURITY.md#how-your-messages-are-protected) has the details.

> [!WARNING]
> Most of these networks do not officially support apps like this and **may limit or ban your account**. Do not start with one you cannot afford to lose. Fedchat is not affiliated with any of them.

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md).

## Credits and license

The idea comes from [Shuttle](https://github.com/smsheese/shuttle) by Mohammed Sheese Sheikh. Fedchat builds on its open-source code and turns the idea into a panel for everyday use. Thanks also to [everyone whose work it uses](ATTRIBUTION.md).

© 2026 [DoTuanAnh2k1](https://github.com/DoTuanAnh2k1) and Fedchat contributors, © 2026 Mohammed Sheese Sheikh and Shuttle contributors. Free software under the [GNU AGPL-3.0-or-later](LICENSE).
