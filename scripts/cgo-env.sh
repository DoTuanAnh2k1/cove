# Lets Go link the connectors with the same encrypted SQLite (SQLCipher) as the app.
# Source it after building the app, with $root set to the top folder. It sets $lib, a temporary
# folder that is removed when the calling script ends.
lib="$(mktemp -d)"; trap 'rm -rf "$lib"' EXIT
manifest="$root/shuttle-app/src-tauri/Cargo.toml"
source_dir="$(cargo metadata --format-version 1 --locked --manifest-path "$manifest" | node -e '
let text = ""; process.stdin.on("data", (d) => (text += d)).on("end", () => {
  const found = JSON.parse(text).packages.find((p) => p.name === "sqlcipher-src");
  console.log(require("path").dirname(found.manifest_path).replaceAll("\\", "/") + "/sqlcipher"); });')"
cp "$source_dir/sqlite3.h" "$lib/"
export CGO_ENABLED=1
case "$(uname -s)" in
  MINGW* | MSYS*)
    # Go uses GCC here and Rust uses Microsoft's compiler, so SQLCipher is compiled once more.
    # The defines are those of libsqlite3-sys. Needs MSYS2 with its ucrt64 gcc and openssl.
    msys="${MSYS2_ROOT:-C:/msys64}/ucrt64"; lib="$(cygpath -m "$lib")"
    export PATH="$(cygpath -u "$msys")/bin:$PATH" CC="$msys/bin/gcc.exe"
    "$CC" -O2 -w -c "$source_dir/sqlcipher.c" -o "$lib/sqlite3.o" -I"$msys/include" \
      -DSQLITE_CORE -DSQLITE_DEFAULT_FOREIGN_KEYS=1 -DSQLITE_ENABLE_API_ARMOR \
      -DSQLITE_ENABLE_COLUMN_METADATA -DSQLITE_ENABLE_DBSTAT_VTAB -DSQLITE_ENABLE_FTS3 \
      -DSQLITE_ENABLE_FTS3_PARENTHESIS -DSQLITE_ENABLE_FTS5 -DSQLITE_ENABLE_JSON1 \
      -DSQLITE_ENABLE_LOAD_EXTENSION=1 -DSQLITE_ENABLE_RTREE -DSQLITE_ENABLE_STAT4 -DSQLITE_SOUNDEX \
      -DSQLITE_THREADSAFE=1 -DSQLITE_USE_URI -DHAVE_USLEEP=1 -DHAVE_ISNAN -D_POSIX_THREAD_SAFE_FUNCTIONS \
      -DSQLITE_HAS_CODEC -DSQLITE_TEMP_STORE=2 -DSQLITE_EXTRA_INIT=sqlcipher_extra_init \
      -DSQLITE_EXTRA_SHUTDOWN=sqlcipher_extra_shutdown -DHAVE_STDINT_H=1
    "$msys/bin/ar.exe" rcs "$lib/libsqlite3.a" "$lib/sqlite3.o"
    cp "$msys/lib/libcrypto.a" "$lib/"
    system="-static -lws2_32 -lcrypt32 -lgdi32 -ladvapi32 -luser32 -lbcrypt"
    ;;
  *)
    built="${CARGO_TARGET_DIR:-$root/shuttle-app/src-tauri/target}/release/build"
    newest() { find "$built" -path "$1" -exec ls -t {} + | head -1; }
    cp "$(newest '*/libsqlite3-sys[-/]*/out/libsqlcipher.a')" "$lib/libsqlite3.a"
    cp "$(newest '*/openssl-sys[-/]*/out/*/libcrypto.a')" "$lib/"
    system="-lm -lpthread"
    if [ "$(uname -s)" = Darwin ]; then
      export MACOSX_DEPLOYMENT_TARGET=13.0 # as in build-installer.sh
    else
      system="$system -ldl"
    fi
    ;;
esac
export CGO_CFLAGS="-O2 -I$lib" CGO_LDFLAGS="-L$lib -lcrypto $system"
