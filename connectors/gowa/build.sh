#!/usr/bin/env bash
# Build GOWA from the pinned upstream commit with Shuttle's patches applied, linked
# against SQLite3 Multiple Ciphers so whatsapp.db and chatstorage.db are encrypted.
#
# - patches/0001 adds the JPEG preview WhatsApp embeds in media messages to webhooks.
# - patches/0002 serves the session-store facts the connector reads (/shuttle/store).
# - patches/0003 keys every SQLite connection with the key the connector sends on stdin
#   (SHUTTLE_GOWA_SECRETS=stdin; SQLCipher v4 format, raw key), takes the REST password
#   the same way, refuses to start without a key, and adds `shuttle-encrypt-db`, which
#   migrates plaintext stores (with their -wal and -journal) and re-keys stores sealed under
#   the previous key (a backup restored from another install).
# - patches/0004 adds Shuttle's native WhatsApp call engine (meowcaller on the account's
#   existing whatsmeow device): /shuttle/call/* controls (including /video, /screen-share and
#   /active, which the connector reads to find calls that ended while it was not listening),
#   a per-call-token /shuttle/call/media websocket carrying audio PCM and video H.264, and
#   call.state events on the existing websocket hub. The Shuttle webview owns the microphone,
#   speaker, camera and screen capture (browser echo cancellation + WebCodecs), so GOWA opens
#   no audio device. A local meowcaller copy gets meowcaller-video-nal.patch (RFC 6184 per-NAL
#   packetization and video-upgrade reject/cancel).
# The 0004 patch switches GOWA's whatsmeow dependency to the hypermeow fork because
# meowcaller needs call internals upstream keeps private. Its imports are rewritten here,
# after patches, so future GOWA pins do not carry a 160-file diff.
# The SQLite amalgamation inside mattn/go-sqlite3 is swapped for the pinned sqlite3mc one,
# which carries its own crypto (no OpenSSL).
#
# Needs: git, go (1.27+ for hypermeow's call API; GOWA's go.mod says 1.26), curl, python3,
#        a C compiler (CGO for SQLite).
# Exit codes: 0 built and installed, 1 build failed, 2 go/git missing,
#             3 commit moved or the sqlite3mc archive failed its SHA-256 check.
set -euo pipefail
DIR="$(cd "$(dirname "$0")" && pwd)"
GOWA_REPO="aldinokemal/go-whatsapp-web-multidevice"
GOWA_TAG="$1"
GOWA_COMMIT="$2"
# Pinned sqlite3mc release. Its SHA-256 is in checksums.txt; move both together, and keep
# its SQLite version close to the one mattn/go-sqlite3 in GOWA's go.mod bundles.
SQLITE3MC_VERSION="2.7.1"
SQLITE3MC_ZIP="sqlite3mc-${SQLITE3MC_VERSION}-sqlite-3.54.1-amalgamation.zip"
SQLITE3MC_URL="https://github.com/utelle/SQLite3MultipleCiphers/releases/download/v${SQLITE3MC_VERSION}/${SQLITE3MC_ZIP}"

command -v go >/dev/null 2>&1 && command -v git >/dev/null 2>&1 || exit 2

src="$(mktemp -d)"
trap 'rm -rf "$src"' EXIT
# Windows git defaults to CRLF checkouts, and the patches and Go module sources are LF.
git clone -q -c core.autocrlf=false --depth 1 --branch "$GOWA_TAG" "https://github.com/$GOWA_REPO.git" "$src/gowa"
actual="$(git -C "$src/gowa" rev-parse HEAD)"
if [[ "$actual" != "$GOWA_COMMIT" ]]; then
  echo "error: GOWA $GOWA_TAG is $actual, expected $GOWA_COMMIT; refusing to build" >&2
  exit 3
fi
for patch in "$DIR"/patches/*.patch; do
  git -C "$src/gowa" apply "$patch"
done

# Shuttle's call engine (patch 0004) imports hypermeow, the call-capable whatsmeow fork.
# Patch 0004 already carries the go.mod/go.sum dependency change; rewrite GOWA's own
# imports after the patches so the patch stays limited to the call changes. Python does
# the rewrite because `sed -i` differs between GNU and macOS and grep -Z varies too.
python3 -I - "$src/gowa/src" <<'PY'
import pathlib, sys
root = pathlib.Path(sys.argv[1])
for path in root.rglob("*.go"):
    text = path.read_text(encoding="utf-8")
    new = text.replace("go.mau.fi/whatsmeow", "github.com/polymorfa/hypermeow")
    new = new.replace('"go.mau.fi/libsignal/logger"', '"github.com/polymorfa/libsignal-protocol-go/logger"')
    if new != text:
        path.write_text(new, encoding="utf-8", newline="\n")
PY

# Hypermeow renumbered upstream's migration 16 (wasa root secret) to 19 and put three
# fork migrations before it. An existing upstream whatsmeow DB at v16 therefore hit
# "duplicate column name: wasa_root_secret_id" and could not start. Patch a local copy
# of hypermeow: keep wasa at 16, number the fork upgrades 17+, and make the username
# upgrade tolerant of a database that already has the column (a failed old-numbering
# start leaves the DB at v18 with the column present). This touches only migrations,
# not the call API.
(cd "$src/gowa/src" && go mod download github.com/polymorfa/hypermeow)
hypermeow_src="$(cd "$src/gowa/src" && go list -m -f '{{.Dir}}' github.com/polymorfa/hypermeow)"
if command -v cygpath >/dev/null 2>&1; then hypermeow_src="$(cygpath -u "$hypermeow_src")"; fi
cp -R "$hypermeow_src" "$src/hypermeow"
chmod -R u+w "$src/hypermeow"
(cd "$src/gowa/src" && go mod edit -replace github.com/polymorfa/hypermeow=../../hypermeow)
python3 -I - "$src/hypermeow/store/sqlstore/upgrades" <<'PY'
import pathlib, sys
root = pathlib.Path(sys.argv[1])
original = {p.name: p.read_text(encoding="utf-8") for p in root.glob("*.sql")}
# Read every file before deleting so the renames never overwrite an unread file.
for path in root.glob("*.sql"):
    path.unlink()
renames = {
    "16-sender-key-migration-index.sql": ("17-sender-key-migration-index.sql", "-- v16", "-- v17"),
    "17-pn-migration-pattern-indexes.sql": ("18-pn-migration-pattern-indexes.sql", "-- v17", "-- v18"),
    "19-wasa-root-secret.sql": ("16-wasa-root-secret.sql", "-- v19", "-- v16"),
}
skip = {"18-contact-username.sql"}
# The replacement below only covers this layout. An added or renumbered migration would be
# skipped or misnumbered, and that damages the account's store instead of failing here.
numbered = sorted(int(name.split("-")[0]) for name in original if name.split("-")[0].isdigit())
missing = (set(renames) | skip) - set(original)
if missing or numbered != [0, *range(3, 23)]:
    sys.exit(f"hypermeow's migrations changed (missing {sorted(missing)}, numbers {numbered}); "
             "review the renumbering in build.sh before moving the pin")
for name, text in original.items():
    if name in skip:
        continue
    if name in renames:
        new_name, old_header, new_header = renames[name]
        lines = text.split("\n")
        assert lines[0].startswith(old_header), (name, lines[0])
        lines[0] = new_header + lines[0][len(old_header):]
        (root / new_name).write_text("\n".join(lines), encoding="utf-8", newline="\n")
    else:
        (root / name).write_text(text, encoding="utf-8", newline="\n")
# v19 added contact username; tolerate a DB that already applied it under the old
# numbering (old v18) so the failed run recovers instead of stopping again.
upgrades_go = root / "upgrades.go"
upgrades_go.write_text('''// Copyright (c) 2025 Tulir Asokan
//
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at http://mozilla.org/MPL/2.0/.

package upgrades

import (
	"context"
	"embed"

	"go.mau.fi/util/dbutil"
)

//go:embed *.sql
var upgrades embed.FS

var Table = buildTable()

func buildTable() dbutil.UpgradeTable {
	ut := dbutil.BuildUpgradeTable().WithFS(upgrades)
	// Patched for Shuttle: hypermeow's v19 was renamed from upstream's v16
	// wasa-root-secret; a DB from the old numbering may already have username.
	ut = ut.WithRaw(18, 19, 8,
		"v19 (compatible with v8+): Persist the optional WhatsApp username alongside the LID-keyed contact.",
		dbutil.TxnModeOn,
		func(ctx context.Context, db *dbutil.Database) error {
			exists, err := db.ColumnExists(ctx, "whatsmeow_contacts", "username")
			if err != nil {
				return err
			}
			if exists {
				// A database from the old hypermeow numbering (v18) skipped the
				// renumbered sender-key index; recreate it idempotently.
				_, err = db.Exec(ctx, "CREATE INDEX IF NOT EXISTS whatsmeow_sender_keys_sender_idx ON whatsmeow_sender_keys (our_jid, sender_id)")
				return err
			}
			if _, err = db.Exec(ctx, "ALTER TABLE whatsmeow_contacts ADD COLUMN username TEXT"); err != nil {
				return err
			}
			_, err = db.Exec(ctx, "CREATE INDEX IF NOT EXISTS whatsmeow_sender_keys_sender_idx ON whatsmeow_sender_keys (our_jid, sender_id)")
			return err
		})
	return ut.Finish()
}
''', encoding="utf-8", newline="\n")
PY

# Shuttle's call video sends a WebCodecs H.264 access unit that can contain several slice
# NALs (WebKitGTK emits four). Upstream meowcaller wrapped the whole Annex-B access unit as
# one RTP NAL and exposed no way to decline a peer's audio→video upgrade; copy the module,
# apply our small MIT-licensed patch (RFC 6184 per-NAL packetization + RejectVideo), and
# point GOWA at the local copy.
(cd "$src/gowa/src" && go mod download github.com/purpshell/meowcaller)
meowcaller_src="$(cd "$src/gowa/src" && go list -m -f '{{.Dir}}' github.com/purpshell/meowcaller)"
if command -v cygpath >/dev/null 2>&1; then meowcaller_src="$(cygpath -u "$meowcaller_src")"; fi
cp -R "$meowcaller_src" "$src/meowcaller"
chmod -R u+w "$src/meowcaller"
git -C "$src/meowcaller" apply "$DIR/meowcaller-video-nal.patch"
(cd "$src/gowa/src" && go mod edit -replace github.com/purpshell/meowcaller=../../meowcaller)

expected="$(awk -v name="$SQLITE3MC_ZIP" '$2 == name { print tolower($1) }' "$DIR/checksums.txt")"
curl -fsSL -o "$src/$SQLITE3MC_ZIP" "$SQLITE3MC_URL"
actual="$(python3 -I -c '
import hashlib, sys
print(hashlib.sha256(open(sys.argv[1], "rb").read()).hexdigest())
' "$src/$SQLITE3MC_ZIP")"
if [[ -z "$expected" || "$actual" != "$expected" ]]; then
  echo "error: $SQLITE3MC_ZIP SHA-256 is $actual, checksums.txt has '${expected}'; refusing to build" >&2
  exit 3
fi
python3 -I -c '
import sys, zipfile
zipfile.ZipFile(sys.argv[1]).extractall(sys.argv[2])
' "$src/$SQLITE3MC_ZIP" "$src/sqlite3mc"

# mattn/go-sqlite3 at the version GOWA requires, with the SQLite it bundles replaced.
gosrc="$src/gowa/src"
(cd "$gosrc" && go mod download github.com/mattn/go-sqlite3)
mattn="$(cd "$gosrc" && go list -m -f '{{.Dir}}' github.com/mattn/go-sqlite3)"
if command -v cygpath >/dev/null 2>&1; then mattn="$(cygpath -u "$mattn")"; fi
cp -R "$mattn" "$src/go-sqlite3"
chmod -R u+w "$src/go-sqlite3"
mc="$src/sqlite3mc"
{ echo '#ifndef USE_LIBSQLITE3'; cat "$mc/sqlite3mc_amalgamation.c"; printf '\n#endif\n'; } > "$src/go-sqlite3/sqlite3-binding.c"
{ echo '#ifndef USE_LIBSQLITE3'; cat "$mc/sqlite3mc_amalgamation.h"; printf '\n#else\n#include <sqlite3.h>\n#endif\n'; } > "$src/go-sqlite3/sqlite3-binding.h"
cp "$mc/sqlite3ext.h" "$src/go-sqlite3/sqlite3ext.h"
(cd "$gosrc" && go mod edit -replace github.com/mattn/go-sqlite3=../../go-sqlite3)

# The call engine's own tests, against the exact dependency copies the binary is built from.
# Skipped when cross-compiling, because the test binary could not run here.
if [[ "$(go env GOOS)/$(go env GOARCH)" == "$(go env GOHOSTOS)/$(go env GOHOSTARCH)" ]]; then
  (cd "$gosrc" && CGO_ENABLED=1 go test -run 'Call|Microphone' ./infrastructure/whatsapp)
fi

exe=""
if [[ "$(go env GOOS)" == "windows" ]]; then exe=".exe"; fi
built="$src/whatsapp$exe"
(cd "$gosrc" && CGO_ENABLED=1 go build -ldflags "-s -w" -o "$built" .)

# A binary that cannot encrypt must never replace a working one. shuttle-encrypt-db on a
# missing file only checks the key and that SQLite links sqlite3mc.
if [[ "$(go env GOOS)/$(go env GOARCH)" == "$(go env GOHOSTOS)/$(go env GOHOSTARCH)" ]]; then
  if ! SHUTTLE_GOWA_DB_KEY="$(python3 -I -c 'import secrets; print(secrets.token_hex(32))')" \
      "$built" shuttle-encrypt-db "$src/self-test.db" >/dev/null; then
    echo "error: the built GOWA cannot encrypt its stores; not installing it" >&2
    exit 1
  fi
fi

out="$DIR/whatsapp$exe"
mv -f "$built" "$out"
chmod +x "$out"
echo "Built GOWA $GOWA_TAG ($GOWA_COMMIT) with Shuttle patches and sqlite3mc $SQLITE3MC_VERSION to $out"
