#!/usr/bin/env bash
# Build connector component archives and manifest.json for S3 publishing.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
OUT="${SHUTTLE_COMPONENTS_OUT:-$ROOT/dist/components}"
VERSION="${SHUTTLE_COMPONENTS_VERSION:-$(node -p "require('$ROOT/shuttle-app/package.json').version")}"
BASE_URL="${SHUTTLE_COMPONENTS_BASE_URL:-https://a.shuttle.shee.se/components}"
PLATFORM="${SHUTTLE_COMPONENTS_PLATFORM:-}"

platform_key() {
  if [[ -n "$PLATFORM" ]]; then
    echo "$PLATFORM"
    return
  fi
  local os arch
  os="$(uname -s)"
  arch="$(uname -m)"
  case "$os-$arch" in
    Linux-x86_64|Linux-amd64) echo "linux-x86_64" ;;
    Linux-aarch64|Linux-arm64) echo "linux-arm64" ;;
    Darwin-x86_64) echo "macos-x86_64" ;;
    Darwin-arm64) echo "macos-arm64" ;;
    MINGW*-x86_64|MSYS*-x86_64|CYGWIN*-x86_64) echo "windows-x86_64" ;;
    MINGW*-aarch64|MSYS*-aarch64|CYGWIN*-aarch64|MINGW*-arm64|MSYS*-arm64|CYGWIN*-arm64) echo "windows-arm64" ;;
    *) echo "unsupported-$os-$arch" >&2; exit 1 ;;
  esac
}

pack_dir() {
  tar -czf "$2" -C "$(dirname "$1")" "$(basename "$1")"
}

pack_file() {
  tar -czf "$2" -C "$(dirname "$1")" "$(basename "$1")"
}

PLATFORM_KEY="$(platform_key)"
STAGE="$OUT/staging/$VERSION/$PLATFORM_KEY"
PUBLISH="$OUT/publish/v$VERSION"
PLATFORM_DIR="$PUBLISH/$PLATFORM_KEY"
SCRIPTS_DIR="$PUBLISH/scripts"
MANIFEST="$PUBLISH/manifest.json"
TMP="$STAGE/tmp"

mkdir -p "$STAGE" "$PLATFORM_DIR" "$SCRIPTS_DIR" "$TMP"
rm -rf "$TMP"/*
MANIFEST_ENTRIES="$STAGE/entries.jsonl"
: > "$MANIFEST_ENTRIES"

add_entry() {
  local key="$1"
  local file="$2"
  local url_path="$3"
  local component_version="${4:-}"
  local payload_file="${5:-}"
  node - "$MANIFEST_ENTRIES" "$key" "$file" "$BASE_URL" "$VERSION" "$url_path" "$component_version" "$payload_file" <<'NODE'
const fs = require('fs');
const crypto = require('crypto');
const [,, out, key, file, baseUrl, version, urlPath, componentVersion, payloadFile] = process.argv;
const buf = fs.readFileSync(file);
const sha256 = crypto.createHash('sha256').update(buf).digest('hex');
const url = `${baseUrl.replace(/\/$/, '')}/v${version}/${urlPath}`;
const entry = { key, url, sha256, size: buf.length };
if (componentVersion) entry.version = componentVersion;
if (payloadFile) {
  entry.payload_sha256 = crypto.createHash('sha256').update(fs.readFileSync(payloadFile)).digest('hex');
}
fs.appendFileSync(out, JSON.stringify(entry) + '\n');
NODE
}

# The file the app runs inside a native archive, hashed so a release that repacks the same
# binary is not downloaded again. Names are in the order components/install.rs looks for them.
primary_payload() {
  local dir="$1"
  shift
  local name found
  for name in "$@"; do
    found="$(find "$dir" -type f -path "*/$name" -print -quit)"
    if [[ -n "$found" ]]; then
      echo "$found"
      return 0
    fi
  done
  return 0
}

echo "==> Staging connector components for $PLATFORM_KEY (v$VERSION)"

echo "==> Native helpers"
MAIL="$ROOT/connectors/email-native"
cargo build --locked --release --manifest-path "$MAIL/Cargo.toml" --target-dir "$MAIL/target"
MAIL_BIN=shuttle-email-connector
if [[ "$PLATFORM_KEY" == windows-* ]]; then MAIL_BIN+=.exe; fi
mkdir -p "$TMP/email"
cp "$MAIL/target/release/$MAIL_BIN" "$TMP/email/"
cp "$ROOT/THIRD-PARTY-NOTICES.md" "$TMP/email/"
OUT_FILE="$PLATFORM_DIR/native-email.tar.gz"
pack_dir "$TMP/email" "$OUT_FILE"
add_entry "native:email" "$OUT_FILE" "$PLATFORM_KEY-native-email.tar.gz" "$(awk -F'"' '/^version =/{print $2; exit}' "$MAIL/Cargo.toml")" "$TMP/email/$MAIL_BIN"
if [[ "${1:-}" != "--email-only" ]]; then
# GOWA is built from the commit pinned in connectors/gowa/fetch.sh with Shuttle's patches,
# which encrypt its stores. A checksum mismatch (exit 3) aborts the build; other failures
# leave GOWA out of this platform's components.
GOWA_RELEASE="$("$ROOT/connectors/gowa/fetch.sh" --print-version)"
GOWA_FETCHED=0
gowa_rc=0
"$ROOT/connectors/gowa/fetch.sh" || gowa_rc=$?
case "$gowa_rc" in
  0) GOWA_FETCHED=1 ;;
  3)
    echo "error: GOWA $GOWA_RELEASE failed its SHA-256 check; refusing to publish an unverified binary" >&2
    exit 1
    ;;
  *) echo "warn: GOWA build skipped (exit $gowa_rc); WhatsApp is not offered here" ;;
esac
"$ROOT/connectors/tdlib/fetch.sh" || echo "warn: TDLib fetch skipped"
"$ROOT/connectors/signal/fetch.sh" || echo "warn: signal-cli has no build for this platform; Signal is not offered here"

echo "==> Slim Python runtime (no connector deps)"
SHUTTLE_PYTHON_SKIP_DEPS=1 "$ROOT/scripts/fetch-python-runtime.sh"
"$ROOT/scripts/slim-python-runtime.sh" "$ROOT/connectors/python-runtime/current"

if [[ -d "$ROOT/connectors/python-runtime/current/python" ]]; then
  rm -rf "$TMP/python"
  cp -a "$ROOT/connectors/python-runtime/current/python" "$TMP/python"
  OUT_FILE="$PLATFORM_DIR/python-runtime.tar.gz"
  pack_dir "$TMP/python" "$OUT_FILE"
  add_entry "python-runtime" "$OUT_FILE" "$PLATFORM_KEY-python-runtime.tar.gz"
fi

# Only a binary this run built: one left over from an earlier run may be a stock GOWA,
# which the connector refuses because it cannot encrypt.
if [[ "$GOWA_FETCHED" == 1 ]]; then
  rm -rf "$TMP/gowa"
  mkdir -p "$TMP/gowa"
  for f in "$ROOT/connectors/gowa/whatsapp" "$ROOT/connectors/gowa/whatsapp.exe"; do
    [[ -f "$f" ]] && cp -a "$f" "$TMP/gowa/"
  done
  # The patched build statically links SQLite3 Multiple Ciphers (and its bundled code): its
  # license terms require the notice to travel with the binary, and the executable alone has none.
  cp -f "$ROOT/THIRD-PARTY-NOTICES.md" "$TMP/gowa/THIRD-PARTY-NOTICES.md"
  OUT_FILE="$PLATFORM_DIR/native-gowa.tar.gz"
  pack_dir "$TMP/gowa" "$OUT_FILE"
  add_entry "native:gowa" "$OUT_FILE" "$PLATFORM_KEY-native-gowa.tar.gz" "$GOWA_RELEASE" "$(primary_payload "$TMP/gowa" whatsapp whatsapp.exe)"
fi

if compgen -G "$ROOT/connectors/tdlib/"'tdjson*' >/dev/null || compgen -G "$ROOT/connectors/tdlib/libtdjson*" >/dev/null; then
  rm -rf "$TMP/tdlib"
  mkdir -p "$TMP/tdlib"
  cp -a "$ROOT/connectors/tdlib/"* "$TMP/tdlib/" 2>/dev/null || true
  OUT_FILE="$PLATFORM_DIR/native-tdlib.tar.gz"
  pack_dir "$TMP/tdlib" "$OUT_FILE"
  add_entry "native:tdlib" "$OUT_FILE" "$PLATFORM_KEY-native-tdlib.tar.gz" "" "$(primary_payload "$TMP/tdlib" libtdjson.so tdjson.so libtdjson.dylib tdjson.dll)"
fi

if [[ -d "$ROOT/connectors/signal" ]]; then
  rm -rf "$TMP/signal"
  mkdir -p "$TMP/signal"
  cp -a "$ROOT/connectors/signal/signal-cli"* "$TMP/signal/" 2>/dev/null || true
  [[ -d "$ROOT/connectors/signal/runtime" ]] && cp -a "$ROOT/connectors/signal/runtime" "$TMP/signal/"
  OUT_FILE="$PLATFORM_DIR/native-signal-cli.tar.gz"
  pack_dir "$TMP/signal" "$OUT_FILE"
  add_entry "native:signal-cli" "$OUT_FILE" "$PLATFORM_KEY-native-signal-cli.tar.gz" "" "$(primary_payload "$TMP/signal" signal-cli signal-cli.exe runtime/bin/signal-cli)"
fi

pack_python_deps() {
  local name="$1"
  local requirement="$2"
  local dest="$TMP/$name"
  rm -rf "$dest"
  mkdir -p "$dest"
  # A venv, because Homebrew and Debian Pythons refuse system-wide pip installs (PEP 668).
  local venv="$TMP/pip-venv"
  if [[ ! -d "$venv" ]]; then
    python3 -m venv "$venv"
  fi
  local vpy="$venv/bin/python"
  [[ -x "$vpy" ]] || vpy="$venv/Scripts/python.exe"
  "$vpy" -m pip install --disable-pip-version-check --upgrade pip wheel >/dev/null
  "$vpy" -m pip install --disable-pip-version-check "$requirement" -t "$dest" >/dev/null
  local out="$PLATFORM_DIR/python-deps-$name.tar.gz"
  # Pack the contents, not the folder: the app extracts straight into python-deps/<name>.
  # NOTE: build this with the same Python minor version as the shipped python-runtime, or compiled
  # wheels (pydantic_core, curl_cffi) fail to import with the bundled interpreter.
  tar -czf "$out" -C "$dest" .
  add_entry "python:deps:$name" "$out" "$PLATFORM_KEY-python-deps-$name.tar.gz"
}

# The bundled interpreter a compiled wheel must match, read from the runtime that ships with
# this build rather than from the host's python3.
runtime_python_minor() {
  local candidate
  for candidate in \
    "$ROOT/connectors/python-runtime/current/python/bin/python3" \
    "$ROOT/connectors/python-runtime/current/python/bin/python" \
    "$ROOT/connectors/python-runtime/current/python/python.exe"; do
    if [[ -x "$candidate" ]]; then
      if "$candidate" -c 'import sys; print(f"{sys.version_info[0]}.{sys.version_info[1]}")' 2>/dev/null; then
        return 0
      fi
    fi
  done
  return 1
}

# The ntgcalls wheel tag this platform installs. PyPI publishes macOS arm64 (14.0 and later),
# Linux x86_64 and arm64, and Windows amd64 only, so a platform with no wheel publishes no pack
# and Telegram starts without calls there.
ntgcalls_wheel_tags() {
  case "$PLATFORM_KEY" in
    linux-x86_64) echo "manylinux_2_28_x86_64" ;;
    linux-arm64) echo "manylinux_2_28_aarch64" ;;
    macos-arm64) echo "macosx_14_0_arm64" ;;
    windows-x86_64) echo "win_amd64" ;;
    *) return 1 ;;
  esac
}

# Telegram calls only: the connector loads ntgcalls inside its own process, so the wheel has to
# match both the shipped interpreter's minor version and this CPU. A missing or failed pack is
# not an error, because messaging has to work without it.
pack_telegram_calls() {
  local requirement="ntgcalls==3.0.7"
  local tag minor dest venv vpy out
  if ! tag="$(ntgcalls_wheel_tags)"; then
    echo "warn: no ntgcalls wheel for $PLATFORM_KEY; Telegram audio and video calls stay off here"
    return 0
  fi
  if ! minor="$(runtime_python_minor)"; then
    echo "warn: bundled Python runtime missing; skipping the Telegram call pack"
    return 0
  fi
  dest="$TMP/telegram-calls"
  rm -rf "$dest"
  mkdir -p "$dest"
  venv="$TMP/pip-venv-telegram"
  [[ -d "$venv" ]] || python3 -m venv "$venv"
  vpy="$venv/bin/python"
  [[ -x "$vpy" ]] || vpy="$venv/Scripts/python.exe"
  "$vpy" -m pip install --disable-pip-version-check --upgrade pip wheel >/dev/null
  if ! "$vpy" -m pip install --disable-pip-version-check "$requirement" \
      --target "$dest" --only-binary=:all: --platform "$tag" \
      --python-version "$minor" --implementation cp --abi "cp${minor//./}" >/dev/null; then
    echo "warn: ntgcalls $requirement has no wheel for $PLATFORM_KEY cp$minor; Telegram calls stay off here"
    return 0
  fi
  out="$PLATFORM_DIR/python-deps-telegram-calls.tar.gz"
  tar -czf "$out" -C "$dest" .
  add_entry "python:deps:telegram-calls" "$out" "$PLATFORM_KEY-python-deps-telegram-calls.tar.gz"
}

if command -v python3 >/dev/null 2>&1; then
  echo "==> Python dependency packs"
  pack_python_deps messenger "fbchat>=1.9.7,<2"
  pack_python_deps instagram "instagrapi>=3.2.25"
  pack_telegram_calls
fi

echo "==> Connector scripts"
for script in shuttle_ipc.py whatsapp-connector.py telegram-connector.py signal-connector.py messenger-connector.py instagram-connector.py; do
  src="$ROOT/connectors/$script"
  [[ -f "$src" ]] || continue
  cp -f "$src" "$SCRIPTS_DIR/$script"
  if [[ "$script" == "shuttle_ipc.py" ]]; then
    key="script:shuttle_ipc"
  else
    key="script:${script%-connector.py}"
  fi
  OUT_FILE="$PLATFORM_DIR/${key//:/-}.tar.gz"
  pack_file "$src" "$OUT_FILE"
  add_entry "$key" "$OUT_FILE" "$PLATFORM_KEY-${key//:/-}.tar.gz"
done

fi

node - "$MANIFEST" "$MANIFEST_ENTRIES" "$VERSION" "$PLATFORM_KEY" <<'NODE'
const fs = require('fs');
const [,, manifestPath, entriesPath, version, platform] = process.argv;
let manifest = { schema: 1, shuttle_version: version, platforms: {} };
if (fs.existsSync(manifestPath)) {
  try { manifest = JSON.parse(fs.readFileSync(manifestPath, 'utf8')); } catch {}
}
manifest.schema = 1;
manifest.shuttle_version = version;
manifest.platforms[platform] = manifest.platforms[platform] || {};
delete manifest.platforms[platform]["script:email"];
const lines = fs.readFileSync(entriesPath, 'utf8').trim().split('\n').filter(Boolean);
for (const line of lines) {
  const entry = JSON.parse(line);
  const artifact = { url: entry.url, sha256: entry.sha256, size: entry.size };
  if (entry.version) artifact.version = entry.version;
  if (entry.payload_sha256) artifact.payload_sha256 = entry.payload_sha256;
  manifest.platforms[platform][entry.key] = artifact;
}
fs.mkdirSync(require('path').dirname(manifestPath), { recursive: true });
fs.writeFileSync(manifestPath, JSON.stringify(manifest, null, 2));
console.log('Wrote', manifestPath);
NODE

echo "==> Component staging complete"
echo "Publish root: $PUBLISH"
echo "Platform artifacts: $PLATFORM_DIR"
echo "Manifest: $MANIFEST"
