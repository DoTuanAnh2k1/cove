#!/usr/bin/env bash
# Checks the Go connectors: formatting, vet, and the tests with the race detector.
#   ./scripts/test-connectors.sh [messenger|instagram|zalo ...]      (run build-linux.sh first)
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
lib="$(mktemp -d)"; trap 'rm -rf "$lib"' EXIT
"$root/scripts/cipher-lib.sh" "$lib"
export CGO_ENABLED=1 CGO_CFLAGS="-O2 -I$lib" CGO_LDFLAGS="-L$lib -lcrypto -lm -ldl -lpthread"
[ $# -gt 0 ] || set -- messenger instagram zalo
for name in "$@"; do
  cd "$root/connectors/$name"
  loose="$(gofmt -l ./*.go)"
  [ -z "$loose" ] || { echo "$name: run gofmt -w on: $loose" >&2; exit 1; }
  go vet -tags libsqlite3 ./...
  go test -tags libsqlite3 -race -timeout 90s ./...
done
