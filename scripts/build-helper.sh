#!/usr/bin/env bash
# Builds cleanpc-helper.exe and places it where Tauri expects the sidecar.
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
