#!/usr/bin/env bash
# Copies the encrypted SQLite the app was built with to a folder, for the Go connectors to link.
#   ./scripts/cipher-lib.sh <folder>      (build the app first)
set -euo pipefail
cd "$(dirname "$0")/../shuttle-app/src-tauri"
target="${CARGO_TARGET_DIR:-$PWD/target}"
newest() { find "$target/release/build" -path "$1" -printf '%T@ %p\n' | sort -rn | head -1 | cut -d' ' -f2-; }
mkdir -p "$1"
cp "$(newest '*/libsqlite3-sys[-/]*/out/libsqlcipher.a')" "$1/libsqlite3.a"
cp "$(newest '*/openssl-sys[-/]*/out/*/libcrypto.a')" "$1/"
cp "$(cargo metadata --format-version 1 --locked | python3 -c '
import json, os, sys
for p in json.load(sys.stdin)["packages"]:
    if p["name"] == "sqlcipher-src": print(os.path.dirname(p["manifest_path"]) + "/sqlcipher/sqlite3.h")')" "$1/"
