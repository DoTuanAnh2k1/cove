#!/usr/bin/env bash
# Builds the installer for the system it runs on: a .dmg on macOS, a setup program on Windows
# (from Git Bash). It ends up under shuttle-app/src-tauri/target/release/bundle.
# Linux uses build-linux.sh instead.
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
case "$(uname -s)" in
  # The oldest macOS that Go supports. Without it the programs only run on the version they were built on.
  Darwin) kind=dmg; exe=""; export MACOSX_DEPLOYMENT_TARGET=13.0 ;;
  MINGW* | MSYS*) kind=nsis; exe=.exe ;;
  *) echo "On Linux, use scripts/build-linux.sh." >&2; exit 1 ;;
esac

cd "$root/shuttle-app"
[ -d node_modules ] || npm ci
npm run build
cd src-tauri
cargo build --release --locked --features tauri/custom-protocol

triple="$(rustc -vV | sed -n 's/^host: //p')"
mkdir -p binaries
(
  source "$root/scripts/cgo-env.sh"
  for name in messenger instagram zalo; do
    cd "$root/connectors/$name"
    go build -trimpath -tags libsqlite3 -ldflags=-s -o "$root/shuttle-app/src-tauri/binaries/hop-thu-$name-$triple$exe" .
  done
)
cd "$root/shuttle-app"
npx tauri build --bundles "$kind" --config src-tauri/tauri.bundle.json -- --locked
ls -l "src-tauri/target/release/bundle/$kind"
