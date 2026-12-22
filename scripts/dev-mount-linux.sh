#!/bin/sh
# Development helper: mount an existing vault on Linux using FUSE.
#
# Usage: scripts/dev-mount-linux.sh <vault-root> <mount-point> [--read-only] [--allow-other]
# Requires: Linux with /dev/fuse and fuse3 (fusermount3) installed.
set -eu

if [ "$#" -lt 2 ]; then
  echo "Usage: $0 <vault-root> <mount-point> [--read-only] [--allow-other]" >&2
  exit 2
fi

if [ "$(uname -s)" != "Linux" ]; then
  echo "This helper only works on Linux." >&2
  exit 1
fi

if [ ! -e /dev/fuse ]; then
  echo "ERROR: /dev/fuse is not available. Install fuse3 and load the fuse module." >&2
  exit 1
fi

if ! command -v fusermount3 >/dev/null 2>&1; then
  echo "WARNING: fusermount3 not found; non-root FUSE mounts may fail." >&2
  echo "         Install fuse3 (Ubuntu: apt-get install fuse3; CentOS: EPEL fuse3)." >&2
fi

if [ -z "${FILEBOX_PASSWORD:-}" ]; then
  printf "Vault password: " >&2
  stty -echo 2>/dev/null || true
  IFS= read -r FILEBOX_PASSWORD
  stty echo 2>/dev/null || true
  printf "\n" >&2
  export FILEBOX_PASSWORD
fi

SCRIPT_DIR="$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)"
REPO_ROOT="$(CDPATH= cd -- "$SCRIPT_DIR/.." && pwd)"
cd "$REPO_ROOT"

exec cargo run --release -p filebox-mount-fuse --example mount_dev -- "$@"
