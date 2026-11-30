#!/usr/bin/env bash
# Builds cleanpc-helper.exe and places it where Tauri expects the sidecar.
# NOTE: tauri-build requires the sidecar to exist, so run this (or `npm run helper:debug`) before
# `cargo xwin check/build -p clean-my-pc`; tauri:dev and beforeBuildCommand already do.
set -euo pipefail
PROFILE="${1:-release}"
TARGET=x86_64-pc-windows-msvc
cd "$(dirname "$0")/.."
if [ "$PROFILE" = "release" ]; then
  cargo xwin build -p cleanpc-helper --release --target "$TARGET"
else
  cargo xwin build -p cleanpc-helper --target "$TARGET"
fi
mkdir -p src-tauri/binaries
cp "target/$TARGET/$PROFILE/cleanpc-helper.exe" "src-tauri/binaries/cleanpc-helper-$TARGET.exe"
echo "helper -> src-tauri/binaries/cleanpc-helper-$TARGET.exe"
