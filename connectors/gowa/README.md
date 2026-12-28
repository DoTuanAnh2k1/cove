# GOWA sidecar

Shuttle talks to WhatsApp through [GOWA](https://github.com/aldinokemal/go-whatsapp-web-multidevice) (`go-whatsapp-web-multidevice`). The WhatsApp connector process starts GOWA bound to `127.0.0.1`, authenticates with HTTP basic auth, and never exposes it on the LAN.

## Install the binary

```bash
./connectors/gowa/fetch.sh
```

That builds the pinned GOWA commit with Shuttle's patches into `connectors/gowa/whatsapp` (see [Patched build](#patched-build-and-encrypted-stores)). It needs `go`, `git`, `curl`, `python3` and a C compiler. `SHUTTLE_GOWA_BIN` points the connector at another binary, which must be a patched build: the connector refuses a stock GOWA.

Point Shuttle at an already-running instance with `SHUTTLE_GOWA_URL` (still must be loopback). That instance manages its own stores, so Shuttle does not encrypt them.

### Pinned version

`fetch.sh` does not follow GitHub's "latest" release. It fetches the exact tag in `GOWA_PINNED_VERSION` (currently `v9.12.4`, the newest release of the v9 line; v10 changes the device API and needs all four patches rewritten), so every build gets the same GOWA. Use `./connectors/gowa/fetch.sh --print-version` to see the tag it will fetch.

The release assets are the archives for `linux_amd64`, `linux_arm64`, `linux_armv7`, `darwin_amd64`, `darwin_arm64`, `windows_amd64` and `windows_arm64`. `v9.12.4` has no `windows_arm64` asset. Shuttle builds from source and does not use them (see below).

### Patched build and encrypted stores

`fetch.sh` runs [`build.sh`](build.sh), which clones the pinned tag, checks it is `GOWA_PINNED_COMMIT`, applies the patches, and does the same CGO build upstream releases use:

- [`patches/0001-webhook-media-thumbnail.patch`](patches/0001-webhook-media-thumbnail.patch) adds the small JPEG preview WhatsApp embeds in image, video, video note and document messages as a base64 `thumbnail` field on the webhook payload. The app shows it blurred before the media is downloaded.
- [`patches/0002-shuttle-store-view.patch`](patches/0002-shuttle-store-view.patch) serves the session-store facts the connector needs (`/shuttle/store`, `/shuttle/first-device`), so the connector never opens `whatsapp.db` itself.
- [`patches/0003-shuttle-sqlcipher.patch`](patches/0003-shuttle-sqlcipher.patch) encrypts `storages/whatsapp.db` (the WhatsApp device keys) and `storages/chatstorage.db` (chats and messages). It keys every SQLite connection with `SHUTTLE_GOWA_DB_KEY`, refuses to start without the key or with a build that cannot encrypt, and adds the `shuttle-encrypt-db` command that migrates plaintext stores.
- [`patches/0004-shuttle-calls.patch`](patches/0004-shuttle-calls.patch) adds Shuttle's native WhatsApp call engine: meowcaller runs on the account's existing whatsmeow device, with `/shuttle/call/{start,accept,reject,hangup,mute,video,screen-share}` controls, `/shuttle/call/active`, a per-call-token `/shuttle/call/media` websocket for audio PCM and video H.264 frames, and `call.state` events on the existing websocket hub. The Shuttle webview owns the microphone, speaker and camera over that socket (browser echo cancellation for audio, WebCodecs for video), so GOWA opens no audio device and no second linked device is needed. The same patch switches GOWA's whatsmeow dependency to the `polymorfa/hypermeow` fork (needed for meowcaller's call internals); `build.sh` rewrites GOWA's imports after patching, copies hypermeow to a local module and repairs its renumbered migrations (wasa-root-secret stays at upstream v16; the fork's migrations are v17+) so an existing upstream `whatsapp.db` upgrades without a duplicate-column failure. It does the same local-copy step for meowcaller with `meowcaller-video-nal.patch`. `go.mod` therefore also requires `github.com/purpshell/meowcaller`, and `go` 1.27+ is recommended. `build.sh` also copies meowcaller locally and applies [`meowcaller-video-nal.patch`](meowcaller-video-nal.patch): RFC 6184 NAL-by-NAL H.264 packetization (WebKitGTK emits multi-slice access units that native WhatsApp clients decoded as a broken strip when wrapped as one NAL) plus `RejectVideo`/`CancelVideo` for audio→video upgrades.

For 0003, `build.sh` swaps the SQLite amalgamation inside `mattn/go-sqlite3` (the driver GOWA already uses) for [SQLite3 Multiple Ciphers](https://github.com/utelle/SQLite3MultipleCiphers) `v2.7.1` (SQLite 3.54.1, MIT, crypto bundled, no OpenSSL), via a `replace` in `go.mod`. No Go module is added. The archive's SHA-256 is in `checksums.txt`. A mismatch stops the build with exit code `3`. The stores use the SQLCipher 4 format (AES-256-CBC, HMAC-SHA512 per page) with a raw 256-bit key, so opening a connection costs no key derivation. A native build runs `shuttle-encrypt-db` once as a self-test and is not installed if the self-test fails. It also runs the call engine's Go tests, and stops if hypermeow's migration files are not the set the renumbering was written for.

How the secrets travel: the core derives the key from Shuttle's data key (`crypto::subkey("gowa-db")`, so it lives in the OS keyring like the rest) and sends it to the WhatsApp connector with `authenticate` on stdin. The connector hands GOWA the key and the REST password as one JSON line on GOWA's own stdin pipe (`SHUTTLE_GOWA_SECRETS=stdin` tells GOWA to read it; the variable itself is not secret). Neither is in argv, in GOWA's environment (which would stay readable in `/proc/<pid>/environ`), in `runtime.json`, or in the logs. The pipe works the same on Linux, macOS and Windows. GOWA and `shuttle-encrypt-db` also get a minimal environment (search path, locale, TLS and proxy settings, the Windows system folders, and `APP_*` / `WHATSAPP_*` tuning), not a copy of the connector's. `SHUTTLE_GOWA_DB_KEY` in the environment still works when running GOWA by hand, but the connector never uses it. One key serves every account, because one GOWA serves them all.

Stopping GOWA: `runtime.json` is a plain file, so a pid read from it is never killed on its word. The connector stops a pid only after checking that it runs this GOWA binary and, when the record has a `start` token, that it is the process started then (a pid is reused after its process exits). Anything it cannot verify is left running.

Before every GOWA start, with GOWA stopped, the connector runs `whatsapp shuttle-encrypt-db storages/whatsapp.db storages/chatstorage.db`. It takes milliseconds when there is nothing to do. For a plaintext store it:

1. writes an encrypted copy (`*.shuttle-enc`) with `VACUUM INTO`, which reads the `-wal` too;
2. checks the copy with `integrity_check`, the table set, every table's row count and `user_version`;
3. moves the plaintext aside with its companions (`*.shuttle-plain`, `*.shuttle-plain-wal`, `*.shuttle-plain-journal`), renames the copy into place, and syncs the directory;
4. overwrites the plaintext and every companion with zeros, syncs, and removes them.

Before step 1 the plaintext store is opened once read-write so SQLite rolls back a hot journal and checkpoints the `-wal` into the main file. A persistent rollback journal (`-journal`, left by a `journal_mode=PERSIST` writer) keeps the old plaintext pages after a commit, so it is migrated and destroyed with the store, never left beside the encrypted file.

A run that stops at any point is finished or undone by the next one. The plaintext is never removed before a verified copy has replaced it. A store that is already encrypted is only checked against the key. A store that is neither plaintext SQLite nor opens with the key (a wrong key, or a damaged file) stops the start with an error. It is left untouched and never recreated, so the paired device is not lost. A stock GOWA lacks the command, and the connector refuses to start it.

There is no stock fallback. If the build cannot run, `fetch.sh` installs nothing and exits non-zero (2: `go`/`git` missing, 3: checksum or commit mismatch, 1: other build failure). `SHUTTLE_GOWA_UPSTREAM=1` still downloads the stock release for debugging GOWA itself, but the Shuttle connector will not start it. When moving the pin, rebase all four patches on the new tag, update `GOWA_PINNED_COMMIT` with `git rev-parse` of the tag, and keep the SQLite that sqlite3mc bundles close to the one `mattn/go-sqlite3` in the new `go.mod` bundles.

What encryption covers: a copy of the stores taken by a backup, another user or malware is useless without the key. It does not stop malware running as the same user on Linux or Windows, which can ask the OS keyring for Shuttle's data key, as Shuttle itself does. WhatsApp's `history-*.json` dumps under `storages/` are still plaintext. They exist from when GOWA writes them during a history sync until the connector imports and deletes them.

To build on CI, each runner needs Go (1.27+ for hypermeow's call API; the pinned GOWA `go.mod` says 1.26), a C compiler for the target (gcc or clang, MinGW gcc on Windows), `git`, `curl`, `python3`, and network access to GitHub. The binary links SQLite statically, with no runtime dependencies beyond upstream's.

### Checksum verification

`checksums.txt` (`sha256sum` format) lists the sqlite3mc archive the patched build links, checked by `build.sh`, and the SHA-256 of each pinned stock archive, used only by `SHUTTLE_GOWA_UPSTREAM=1`. After a stock download, `fetch.sh` hashes the archive and compares it with the entry for that archive's file name. Outcomes:

- **Match:** the archive is extracted and installed.
- **Mismatch:** the archive is deleted, nothing is installed, and the script exits with code `3`. `scripts/publish-components.sh` stops on exit code `3`, so a bad binary is never packaged. Any other failure (unsupported platform, no network) is skipped with a warning, as before.
- **No entry:** the download is installed but reported as `UNVERIFIED`. This happens for any tag other than the pinned one, because `checksums.txt` lists only the pinned release.

You can check the file yourself after downloading the release archives: `sha256sum -c connectors/gowa/checksums.txt`.

### Override the version

```bash
SHUTTLE_GOWA_UPSTREAM=1 SHUTTLE_GOWA_VERSION=v9.10.0 ./connectors/gowa/fetch.sh
```

An empty `SHUTTLE_GOWA_VERSION` means the pinned version. The patches apply to the pinned commit only, so without `SHUTTLE_GOWA_UPSTREAM=1` any other version is an error. With it, the stock release of that version is installed unverified (with a warning), to look at a newer GOWA before moving the pin. The connector will not start it.

`scripts/publish-components.sh` honours the same variable and records the GOWA tag it packaged as `version` on the `native:gowa` entry in `manifest.json`.

### Move the pin

1. Pick the new release tag and check its changelog for behaviour changes that could affect the connector.
2. Regenerate `checksums.txt` from that release's assets. Each entry is the asset's SHA-256, which GitHub's API reports in its `digest` field (if an asset has no `digest`, download it and run `sha256sum` instead):

   ```bash
   TAG=v9.10.0
   curl -fsSL -H "User-Agent: shuttle-gowa-fetch" \
     "https://api.github.com/repos/aldinokemal/go-whatsapp-web-multidevice/releases/tags/$TAG" \
     | python3 -c '
   import json, sys
   rel = json.load(sys.stdin)
   keep = ("linux_amd64", "linux_arm64", "linux_armv7", "darwin_amd64", "darwin_arm64", "windows_amd64", "windows_arm64")
   print("# GOWA pinned tag: " + rel["tag_name"] + " (aldinokemal/go-whatsapp-web-multidevice). sha256sum format; checked by fetch.sh.")
   for a in sorted(rel["assets"], key=lambda a: a["name"]):
       n = a["name"]
       if n.endswith((".zip", ".tar.gz")) and any(k in n for k in keep):
           print(a["digest"].removeprefix("sha256:") + "  " + n)
   ' > connectors/gowa/checksums.txt
   ```

   Then check the result against the upstream `checksums-*.txt` assets or by downloading the archives and running `sha256sum -c connectors/gowa/checksums.txt`. Remove any platform line that has no asset in that release. The script rewrites the whole file, so add the sqlite3mc lines back at the end.
3. Set `GOWA_PINNED_VERSION` in `fetch.sh` to the same tag.
4. Run `./connectors/gowa/fetch.sh` with no override. It should print `Built GOWA ... with Shuttle patches`. Then run the WhatsApp connector against a test account before shipping.
5. Commit `fetch.sh` and `checksums.txt` together, and note the GOWA bump in the changelog.

## What the connector does

1. Starts or reuses a local GOWA `rest` server (`--host=127.0.0.1`).
2. Registers a device per Shuttle account (`POST /devices`).
3. Fetches a QR image (`GET /devices/{id}/login`) and sends it over the connector protocol.
4. Listens on `/ws?device_id=…` for login and inbound messages.
5. Syncs the chat list (`GET /chats`) and message bodies already in GOWA sqlite (`GET /chat/{jid}/messages`), plus WhatsApp `history-*.json` dumps. Those REST message queries do not download on-demand history from the phone.
6. Sends text (`POST /send/message`, with `reply_message_id` for a reply) and marks read (`POST /message/{id}/read`).
