<div align="center">

<img src="shuttle-app/static/fedchat-logo.svg" width="96" alt="Fedchat logo">

# Fedchat

**Every chat app you use, in one small panel. Press Ctrl+Space, answer, press it again.**

[![CI](https://github.com/DoTuanAnh2k1/fedchat/actions/workflows/ci.yml/badge.svg)](https://github.com/DoTuanAnh2k1/fedchat/actions/workflows/ci.yml) [![License: AGPL-3.0-or-later](https://img.shields.io/badge/license-AGPL--3.0--or--later-blue)](LICENSE)

English | [Tiếng Việt](README.vi.md)

</div>

> Do you ever have the problem of switching between every single chat app while you are "working"?
> Here is the solution.

![Fedchat: one chat list for six apps, a group chat, and one search across all of them](docs/images/fedchat.png)

Messenger, WhatsApp, Telegram, Zalo, Instagram and WorkAI share one chat list. The panel slides in on the left of the screen, stays above your other windows, and gets out of the way when you are done. The people and messages in the pictures are made up.

The name is short for **Federation chat**: separate networks, one place to talk.

## What it does

- **One inbox.** Chats from all six apps in one list. Filter by app, pin the chats that matter, and search every app at once.
- **Made for the keyboard.** Open, reply and hide without touching the mouse.
- **Real messaging.** Text, several pictures at once, videos, files, voice messages, replies, reactions, and forwarding between apps. What works differs a little from app to app.
- **End-to-end encrypted Messenger chats**, including older messages once you enter your Messenger PIN.
- **Looks like your chats.** Themes from Messenger, Instagram and Telegram come along, and any chat can have its own background and nickname.
- **Quiet.** Mute one chat, one app or everything. Nothing pops up while the panel is already open. Read receipts stay off until you turn them on.

![Fedchat: a chat with its own colours, the chat menu, and the settings](docs/images/fedchat-more.png)

## Shortcuts

| Keys | What happens |
| --- | --- |
| `Ctrl+Space` | Show or hide the panel, from anywhere |
| `1` to `9` | Open that chat in the list |
| `Alt+1` to `Alt+9` | The same, while you are typing |
| `Ctrl+1` | Show all apps |
| `Ctrl+2` to `Ctrl+9` | Show one app |
| `Ctrl+V` | Attach copied pictures or files |
| `Esc` | Go back |

## What is Shuttle's and what is new

**You install one app: Fedchat.** Shuttle is not a service it logs in to, and you do not need to install it. Fedchat started as a copy of [Shuttle](https://github.com/smsheese/shuttle), an open-source chat app by Mohammed Sheese Sheikh, and was changed from there.

| Part | From Shuttle | New or rewritten in Fedchat |
| --- | --- | --- |
| The app | Shared inbox, search, encrypted storage, notifications, forwarding | A panel on the left edge that `Ctrl+Space` shows and hides, number keys, app filter, new look |
| WhatsApp | The connection | Unchanged |
| Telegram | The connection | Sending pictures, videos and files; themes; view-once media not kept |
| Messenger, Instagram | Older connections with a typed password | **Rewritten**: sign in on the network's own page, live messages, themes, and encrypted chats on Messenger |
| Zalo, WorkAI | None | **New** |
| Signal, email | The connections | Unchanged, and not tested in Fedchat |

**How it connects:** each network has its own small program on your computer that talks straight to that network. No chat passes through Shuttle or Fedchat servers. Fedchat contacts Shuttle's server only to download the helper programs for some networks, such as WhatsApp and Telegram.

## Install

Fedchat is built and used on **Ubuntu with GNOME** (Wayland). Other Linux desktops should run it, but there you have to bind a key to `hop-thu --toggle` yourself. There are also test builds for **macOS** and **Windows**: they start, but nobody has used them with real accounts yet, and they are not signed, so the system warns before opening them.

**1. Get the app**

Download the `.tar.gz` file and `SHA256SUMS` from the [latest release](https://github.com/DoTuanAnh2k1/fedchat/releases/latest). They are for 64-bit Intel and AMD computers with Ubuntu 24.04 or newer. If there is no release yet, build it yourself as shown below. In the folder you saved them to:

```bash
sudo apt install libwebkit2gtk-4.1-0 libayatana-appindicator3-1 libxdo3 gnome-keyring python3 ffmpeg
sha256sum -c SHA256SUMS
mkdir -p ~/.local/opt/fedchat
tar xzf fedchat-*-linux-x86_64.tar.gz -C ~/.local/opt/fedchat --strip-components=1
```

<details>
<summary>Or build it yourself</summary>

```bash
sudo apt install git build-essential pkg-config perl python3 ffmpeg \
  libgtk-3-dev libwebkit2gtk-4.1-dev libjavascriptcoregtk-4.1-dev libsoup-3.0-dev \
  librsvg2-dev libdbus-1-dev libssl-dev libayatana-appindicator3-dev libxdo-dev \
  gnome-keyring libsecret-1-0
```

You also need [Rust](https://rustup.rs), [Node.js](https://nodejs.org) 20 or newer and [Go](https://go.dev/dl/) 1.26 or newer.

```bash
git clone https://github.com/DoTuanAnh2k1/fedchat.git
cd fedchat
./scripts/build-linux.sh ~/.local/opt/fedchat
```

</details>

**2. Start**

```bash
~/.local/opt/fedchat/hop-thu
```

The first start adds Fedchat to the applications menu, sets `Ctrl+Space`, and makes Fedchat start hidden when you log in. You can change the last two in **Settings → Keyboard**. Keep the four programs in that folder together: each of the others runs one network.

**3. Add your accounts** in **Settings → Accounts → Add account**

| App | How you sign in |
| --- | --- |
| Messenger, Instagram, WorkAI | On the network's own page |
| WhatsApp, Zalo | Scan a QR code with your phone |
| Telegram | Scan a QR code, or phone number and code. Get your own free API id and hash at [my.telegram.org](https://my.telegram.org) first |

WhatsApp and Telegram need a helper program. Fedchat downloads it when you add the account, from the server of the Shuttle project, and checks its SHA-256.

**Update:** repeat step 1, then quit and start Fedchat. **Settings → About** tells you when there is a new version. **Remove:** delete `~/.local/opt/fedchat` and `~/.local/share/shuttle`. The second folder holds your messages and logins.

## What it uses

Measured on one laptop with Ubuntu 25.10, all six accounts connected (memory as PSS, which counts shared memory once):

| | Memory | CPU, share of one core |
| --- | --- | --- |
| Fedchat, panel hidden for a while | **about 350 MB** | not measured |
| Fedchat, panel loaded | about 550 to 690 MB | 0.3 to 0.9 % |
| Chrome, 15 processes, for scale | about 1150 MB | not measured |

After ten minutes out of sight, the panel gives its share of the memory back. It returns in about a second, and messages keep arriving meanwhile. On disk the app takes about 120 MB, plus your messages and pictures.

These are single measurements, not a benchmark. The Chrome figure is one ordinary browsing session, shown for scale only.

## Your messages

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

More detail: [docs/storage.md](docs/storage.md), [PRIVACY.md](PRIVACY.md), [SECURITY.md](SECURITY.md).

> [!WARNING]
> Except for Telegram's official library, Fedchat reaches these networks in ways they do not officially support. **They may limit or ban an account that uses it.** Do not start with an account you cannot afford to lose. Fedchat is not affiliated with Meta, WhatsApp, Telegram, Zalo or WorkAI. For a work account, check that your employer allows it.

## For developers

Contributions are welcome: [CONTRIBUTING.md](CONTRIBUTING.md) explains how to set up, test and send a change.

The app is Rust ([Tauri 2](https://tauri.app)) with a [Svelte 5](https://svelte.dev) interface. Each network is its own small program (Go or Python) that talks to the app in lines of JSON, so one that crashes does not take the rest down.

```bash
cd shuttle-app && npm ci && npm run dev    # the interface with made-up chats, in a browser
npm test && npm run check                  # interface tests
cd src-tauri && cargo test                 # app tests
python3 -m unittest discover -s connectors/tests    # from the top folder: Python connectors
```

Start reading at [docs/overview.md](docs/overview.md). Many documents, folders and file names still use the name Shuttle.

## Credits and license

Fedchat is a modified version of **[Shuttle](https://github.com/smsheese/shuttle)** by Mohammed Sheese Sheikh, whose work is the base of all this. It is a separate project, not an official Shuttle build. The networks are reached with [mautrix-meta](https://github.com/mautrix/meta), [GOWA](https://github.com/aldinokemal/go-whatsapp-web-multidevice), [TDLib](https://github.com/tdlib/td) and [zca-go](https://github.com/panoti/zca-go); [ATTRIBUTION.md](ATTRIBUTION.md) lists everything.

Copyright © 2026 [DoTuanAnh2k1](https://github.com/DoTuanAnh2k1) and Fedchat contributors.<br>
Copyright © 2026 Mohammed Sheese Sheikh and Shuttle contributors.

Free software under the [GNU AGPL-3.0-or-later](LICENSE), without any warranty. If you share a changed version, share its source too.
