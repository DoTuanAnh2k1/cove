#!/usr/bin/env bash
# Build GOWA from the pinned upstream commit with Shuttle's patches applied.
#
# Upstream webhooks leave out the JPEG preview WhatsApp embeds in image, video, video note
# and document messages. patches/0001 adds it as a base64 `thumbnail` field, which the
# WhatsApp connector shows as a blurred placeholder before the media is downloaded.
#
# Needs: git, go (see go.mod of the pinned tag), a C compiler (CGO, same as upstream releases).
# Exit codes: 0 built and installed, 1 build failed, 2 go/git missing, 3 commit mismatch.
set -euo pipefail
DIR="$(cd "$(dirname "$0")" && pwd)"
GOWA_REPO="aldinokemal/go-whatsapp-web-multidevice"
GOWA_TAG="$1"
GOWA_COMMIT="$2"

command -v go >/dev/null 2>&1 && command -v git >/dev/null 2>&1 || exit 2

src="$(mktemp -d)"
trap 'rm -rf "$src"' EXIT
git clone -q --depth 1 --branch "$GOWA_TAG" "https://github.com/$GOWA_REPO.git" "$src"
actual="$(git -C "$src" rev-parse HEAD)"
if [[ "$actual" != "$GOWA_COMMIT" ]]; then
  echo "error: GOWA $GOWA_TAG is $actual, expected $GOWA_COMMIT; refusing to build" >&2
  exit 3
fi
for patch in "$DIR"/patches/*.patch; do
  git -C "$src" apply "$patch"
done

out="$DIR/whatsapp"
if [[ "$(go env GOOS)" == "windows" ]]; then out="$DIR/whatsapp.exe"; fi
(cd "$src/src" && CGO_ENABLED=1 go build -ldflags "-s -w" -o "$out" .)
chmod +x "$out"
echo "Built GOWA $GOWA_TAG ($GOWA_COMMIT) with Shuttle patches to $out"
