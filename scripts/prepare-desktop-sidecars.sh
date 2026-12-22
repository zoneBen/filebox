#!/usr/bin/env bash
# Prepare Tauri sidecar binaries on Windows targets (run from Git Bash/WSL with cargo target dir visible).
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
PROFILE="${1:-release}"
TARGET="${2:-x86_64-pc-windows-msvc}"
BIN="$ROOT/target/$PROFILE"
SIDECAR="$ROOT/apps/desktop/src-tauri/binaries"
mkdir -p "$SIDECAR"
for name in fileboxd fileboxctl; do
  if [[ "$name" == "fileboxd" ]]; then src="$BIN/fileboxd.exe"; else src="$BIN/fileboxctl.exe"; fi
  [[ -f "$src" ]] || { echo "Missing $src; build with: cargo build --profile $PROFILE -p filebox-daemon -p filebox-cli" >&2; exit 1; }
  cp "$src" "$SIDECAR/$name-$TARGET.exe"
done
echo "Prepared sidecars in $SIDECAR"
