#!/usr/bin/env bash
# Installs what build-installer.sh made, starts it, and checks that it is still running after 20
# seconds, and that each connector beside it can start. For CI only: it uses the real data folder.
set -euo pipefail
[ -n "${CI:-}" ] || { echo "This is for CI: it would open your own Fedchat data." >&2; exit 1; }
cd "$(dirname "$0")/../shuttle-app/src-tauri"
case "$(uname -s)" in
  Darwin)
    # Start it from the .dmg, as it reaches people.
    hdiutil attach -nobrowse -readonly -mountpoint /tmp/fedchat-dmg target/release/bundle/dmg/*.dmg
    cp -R /tmp/fedchat-dmg/Fedchat.app /tmp/Fedchat.app; hdiutil detach /tmp/fedchat-dmg
    codesign --verify --deep --strict /tmp/Fedchat.app
    dir="/tmp/Fedchat.app/Contents/MacOS"; exe=""; data="$HOME/Library/Application Support/shuttle"
    for program in "$dir"/*; do
      echo "$(basename "$program") needs macOS $(vtool -show-build "$program" | awk '$1 == "minos" { print $2 }')"
    done
    ;;
  *)
    # Install it without questions, as the setup program does for one person.
    MSYS2_ARG_CONV_EXCL='*' target/release/bundle/nsis/*-setup.exe /S
    dir="$(cygpath -u "$LOCALAPPDATA")/Fedchat"; exe=.exe; data="$(cygpath -u "$APPDATA")/shuttle"
    ls -l "$dir"
    ;;
esac
ls -l "$dir" | grep -iE 'fedchat|hop-thu'
for name in messenger instagram zalo; do
  # With no input a connector has nothing to do and ends. A missing library would make it fail.
  "$dir/hop-thu-$name$exe" < /dev/null
  echo "$name starts"
done
"$dir/fedchat$exe" --hidden > smoke.log 2>&1 &
app=$!
sleep 20
if ! kill -0 "$app" 2>/dev/null; then echo "The app ended:"; cat smoke.log; exit 1; fi
cat smoke.log; ls "$data"
test -f "$data/app.sqlite"
kill "$app"
