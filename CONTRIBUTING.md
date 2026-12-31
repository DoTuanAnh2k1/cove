# Contributing to Fedchat

Thank you for helping. Bug reports, fixes, translations of the README and new networks are all welcome.

## Before you start

- **Bug or idea:** open an [issue](https://github.com/DoTuanAnh2k1/fedchat/issues). For anything larger than a small fix, do that before writing code, so we can agree on the approach.
- **Security problem:** report it privately, as described in [SECURITY.md](SECURITY.md).
- **Bug that is also in Shuttle:** Fedchat is built on [Shuttle](https://github.com/smsheese/shuttle). If the original has the bug too, please tell them as well.

## Set up

You need [Rust](https://rustup.rs), [Node.js](https://nodejs.org) 20 or newer, [Go](https://go.dev/dl/) 1.26 or newer and Python 3. On Ubuntu, also install:

```bash
sudo apt install git build-essential pkg-config perl python3 ffmpeg \
  libgtk-3-dev libwebkit2gtk-4.1-dev libjavascriptcoregtk-4.1-dev libsoup-3.0-dev \
  librsvg2-dev libdbus-1-dev libssl-dev libayatana-appindicator3-dev libxdo-dev \
  gnome-keyring libsecret-1-0
```

Then:

```bash
git clone https://github.com/DoTuanAnh2k1/fedchat.git && cd fedchat
cd shuttle-app && npm ci && npm run dev      # the interface with made-up chats, no accounts needed
```

`./scripts/build-linux.sh` builds the whole app into `dist/fedchat`. On macOS and Windows (Git Bash, with MSYS2), `./scripts/build-installer.sh` builds the installer.

## Where things are

| Folder | What it holds |
| --- | --- |
| `shuttle-app/src` | The interface (Svelte 5, TypeScript) |
| `shuttle-app/src-tauri/src` | The app (Rust): storage, encryption, windows, starting the connectors |
| `connectors/messenger`, `instagram`, `zalo` | Connectors written in Go |
| `connectors/*.py` | Connectors for WhatsApp, Telegram and WorkAI, and the inherited ones |
| `docs` | How it works. Start with [overview.md](docs/overview.md); [core.md](docs/core.md) has the connector protocol |

Each network is its own small program that talks to the app in lines of JSON, so one that crashes does not take the rest down.

Many names still say Shuttle. Keep them: renaming files makes it harder to take fixes from the original.

## Test

Run the checks for the part you changed. CI runs all of them on every pull request.

```bash
cd shuttle-app && npm run check && npm test            # interface
cd shuttle-app && npm run build && cd src-tauri && cargo test --locked    # app
python3 -m unittest discover -s connectors/tests       # Python connectors
./scripts/build-linux.sh && ./scripts/test-connectors.sh    # Go connectors
```

## Rules

1. **Protect people's messages.** Never log message text, names, cookies, tokens or PINs. Use made-up data in tests and screenshots.
2. **One change per pull request**, with a test for new behaviour and a line in `CHANGELOG.md` when users will notice it.
3. **Write code, comments, interface text and commit messages in English.** Commit messages start with a type, such as `fix(zalo): ...` or `feat: ...`.
4. **Name your sources.** Say in the pull request where any copied code, icon or font comes from and what its license is. It must be compatible with AGPL-3.0-or-later, and it goes in [ATTRIBUTION.md](ATTRIBUTION.md).
5. **Be kind.** Discuss the code, not the person. Insults and harassment get you removed.

## License of your contribution

You keep the copyright to your work and license it under [AGPL-3.0-or-later](LICENSE), like the rest of Fedchat. There is no agreement to sign and nobody gets the right to sell your work under other terms.

Sign off each commit with `git commit -s`. This adds a `Signed-off-by` line, which certifies that you may contribute the code, as set out in the [Developer Certificate of Origin](https://developercertificate.org/). The line shows the name and email from your git settings. To keep your address private, use the one [GitHub gives you](https://docs.github.com/en/account-and-profile/setting-up-and-managing-your-personal-account-on-github/managing-email-preferences/setting-your-commit-email-address).

## Releases (maintainers)

Set the new version in `shuttle-app/package.json`, `tauri.conf.json` and `Cargo.toml`, update `CHANGELOG.md`, push, wait for the **Build** workflow to pass, and run the **Release** workflow from the Actions tab. It puts the files of that build in a draft release. Publishing the draft creates the tag.
