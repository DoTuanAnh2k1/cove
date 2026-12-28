#!/usr/bin/env bash
# GOWA needs cgo (SQLite), and the gcc on GitHub's Windows arm64 runners only targets x86-64.
# Install the pinned llvm-mingw, the toolchain Go supports for windows/arm64, and point Go at it.
set -euo pipefail
VERSION=20261215
SHA256=229e7ee3a76c1a8a1814691508bbd1671976262f7b63b9c260aeac3bad047bc6
NAME="llvm-mingw-$VERSION-ucrt-aarch64"
cd "$RUNNER_TEMP"
curl -fsSL --retry 3 -o "$NAME.zip" "https://github.com/mstorsjo/llvm-mingw/releases/download/$VERSION/$NAME.zip"
echo "$SHA256  $NAME.zip" | sha256sum -c -
# These runners have no unzip; the tar that ships with Windows reads zip files.
/c/Windows/System32/tar.exe -xf "$NAME.zip"
# Only Go may see this compiler: a job-wide CC or PATH entry also reaches Rust's C builds (ring),
# which target MSVC and fail with it.
go env -w "CC=$(cygpath -m "$RUNNER_TEMP/$NAME/bin/aarch64-w64-mingw32-clang.exe")"
go env CC
