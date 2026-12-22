#!/usr/bin/env bash
# Runs inside the build container (mounted at /src).
# Builds fileboxd and fileboxctl for the given target triple and copies them to dist/bin/<target>.
set -euo pipefail

TARGET="${1:?usage: build-inside.sh <rust-target-triple>}"
export PATH="/root/.cargo/bin:${PATH}"

cargo build --release --locked --target "$TARGET" -p filebox-daemon -p filebox-cli

OUT="dist/bin/${TARGET}"
mkdir -p "$OUT"
cp "target/${TARGET}/release/fileboxd" "$OUT/fileboxd"
cp "target/${TARGET}/release/fileboxctl" "$OUT/fileboxctl"
chmod 0755 "$OUT/fileboxd" "$OUT/fileboxctl"
ls -la "$OUT"
