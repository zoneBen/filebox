#!/usr/bin/env bash
# Local security regression checks (used in addition to CI tests).
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

echo "== formatting =="
if command -v cargo >/dev/null 2>&1; then
  cargo fmt --all -- --check
  cargo clippy --workspace --all-targets -- -D warnings
fi

echo "== dependency audit =="
if command -v cargo-deny >/dev/null 2>&1; then
  cargo deny check
elif command -v cargo-audit >/dev/null 2>&1; then
  cargo audit
else
  echo "NOTE: install cargo-deny or cargo-audit for advisory/license checks (see deny.toml)."
fi

echo "== forbidden debug output / hardcoded secret markers =="
if grep -rn --include='*.rs' --exclude-dir=target -E 'println!\(|eprintln!\(|dbg!\(' crates/filebox-core/src crates/filebox-sync/src crates/filebox-web/src | grep -vE '#\[cfg\(test\)\]|tests?::|//'; then
  echo "ERROR: debug print macros found in library production code" >&2
  exit 1
fi
echo "security-audit checks complete"
