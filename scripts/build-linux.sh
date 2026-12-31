#!/usr/bin/env bash
# Builds Fedchat on Linux and puts its four programs in dist/fedchat (or the folder given).
#   ./scripts/build-linux.sh [folder]
# Needs Node 20+, Rust, Go 1.26+, Python 3 and the packages listed in README.md.
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
out="${1:-$root/dist/fedchat}"
for tool in node npm cargo go python3 cc; do
  command -v "$tool" >/dev/null || { echo "$tool is missing. See README.md, Install." >&2; exit 1; }
done

echo "1/3 interface"
cd "$root/shuttle-app"
[ -d node_modules ] || npm ci
npm run build

echo "2/3 app"
cd src-tauri
cargo build --release --locked --features tauri/custom-protocol
target="${CARGO_TARGET_DIR:-$PWD/target}"

echo "3/3 Messenger, Instagram and Zalo"
# These share the encrypted SQLite the app was just built with.
lib="$(mktemp -d)"; trap 'rm -rf "$lib"' EXIT
"$root/scripts/cipher-lib.sh" "$lib"
export CGO_ENABLED=1 CGO_CFLAGS="-O2 -I$lib" CGO_LDFLAGS="-L$lib -lcrypto -lm -ldl -lpthread"
mkdir -p "$out"
for name in messenger instagram zalo; do
  (cd "$root/connectors/$name" && go build -trimpath -tags libsqlite3 -ldflags=-s -o "$out/hop-thu-$name" .)
done
# A running program cannot be written over, but it can be replaced.
cp "$target/release/shuttle" "$out/hop-thu.new" && mv "$out/hop-thu.new" "$out/hop-thu"
echo "Done. Start it with: $out/hop-thu"
