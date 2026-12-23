#!/usr/bin/env bash
# Build Linux release packages (deb / rpm / tar.gz) from prebuilt binaries.
# Usage: build-packages.sh --arch amd64|arm64|armv7 --version X.Y.Z --bin-dir DIR --out-dir DIR
set -euo pipefail

ARCH=""
VERSION=""
BIN_DIR=""
OUT_DIR=""

while [[ $# -gt 0 ]]; do
  case "$1" in
    --arch) ARCH="${2:?}"; shift 2 ;;
    --version) VERSION="${2:?}"; shift 2 ;;
    --bin-dir) BIN_DIR="${2:?}"; shift 2 ;;
    --out-dir) OUT_DIR="${2:?}"; shift 2 ;;
    *) echo "Unknown argument: $1" >&2; exit 2 ;;
  esac
done

[[ -n "$ARCH" && -n "$VERSION" && -n "$BIN_DIR" && -n "$OUT_DIR" ]] || {
  echo "Missing required arguments" >&2; exit 2;
}

SCRIPT_DIR="$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)"
REPO_ROOT="$(CDPATH= cd -- "$SCRIPT_DIR/../.." && pwd)"
cd "$REPO_ROOT"

BIN_DIR="$(cd "$BIN_DIR" && pwd)"
mkdir -p "$OUT_DIR"
OUT_DIR="$(cd "$OUT_DIR" && pwd)"

[[ -x "$BIN_DIR/fileboxd" && -x "$BIN_DIR/fileboxctl" ]] || {
  echo "Binaries not found or not executable in $BIN_DIR" >&2; exit 1;
}

case "$ARCH" in
  amd64)
    DEB_ARCH="amd64"; RPM_ARCH="x86_64"; GLIBC_MIN="2.17"; RPM_GLIBC_MIN="2.17"
    BUILD_DEB=1; BUILD_RPM=1
    ;;
  arm64)
    DEB_ARCH="arm64"; RPM_ARCH="aarch64"; GLIBC_MIN="2.17"; RPM_GLIBC_MIN="2.17"
    BUILD_DEB=1; BUILD_RPM=1
    ;;
  armv7)
    DEB_ARCH="armhf"; RPM_ARCH=""; GLIBC_MIN="2.27"; RPM_GLIBC_MIN=""
    BUILD_DEB=1; BUILD_RPM=0
    ;;
  *)
    echo "Unsupported arch: $ARCH (expected amd64|arm64|armv7)" >&2; exit 2 ;;
esac

tmpdir="$(mktemp -d)"
trap 'rm -rf "$tmpdir"' EXIT

render() {
  local src="$1" dst="$2"
  sed \
    -e "s|__VERSION__|${VERSION}|g" \
    -e "s|__DEB_ARCH__|${DEB_ARCH}|g" \
    -e "s|__RPM_ARCH__|${RPM_ARCH}|g" \
    -e "s|__GLIBC_MIN__|${GLIBC_MIN}|g" \
    -e "s|__BIN_DIR__|${BIN_DIR}|g" \
    "$src" > "$dst"
}

if [[ "$BUILD_DEB" == "1" ]]; then
  command -v nfpm >/dev/null 2>&1 || { echo "nfpm is required" >&2; exit 1; }
  render packaging/nfpm/deb.yaml.tmpl "$tmpdir/deb.yaml"
  nfpm package --packager deb --config "$tmpdir/deb.yaml" --target "$OUT_DIR"
fi

if [[ "$BUILD_RPM" == "1" ]]; then
  command -v nfpm >/dev/null 2>&1 || { echo "nfpm is required" >&2; exit 1; }
  sed \
    -e "s|__VERSION__|${VERSION}|g" \
    -e "s|__RPM_ARCH__|${RPM_ARCH}|g" \
    -e "s|__GLIBC_MIN__|${RPM_GLIBC_MIN}|g" \
    -e "s|__BIN_DIR__|${BIN_DIR}|g" \
    packaging/nfpm/rpm.yaml.tmpl > "$tmpdir/rpm.yaml"
  nfpm package --packager rpm --config "$tmpdir/rpm.yaml" --target "$OUT_DIR"
fi

# tar.gz generic package with install/uninstall scripts
TAR_NAME="filebox_${VERSION}_linux_${ARCH}"
STAGE="$tmpdir/$TAR_NAME"
mkdir -p "$STAGE/bin" "$STAGE/package/systemd" "$STAGE/config"
install -m 0755 "$BIN_DIR/fileboxd" "$STAGE/bin/fileboxd"
install -m 0755 "$BIN_DIR/fileboxctl" "$STAGE/bin/fileboxctl"
install -m 0644 packaging/systemd/fileboxd.service.in "$STAGE/package/systemd/fileboxd.service.in"
install -m 0644 packaging/linux/config.toml.example "$STAGE/config/config.toml.example"
install -m 0755 packaging/linux/install.sh "$STAGE/install.sh"
install -m 0755 packaging/linux/uninstall.sh "$STAGE/uninstall.sh"
if [[ -f docs/12-user-manual.md ]]; then install -m 0644 docs/12-user-manual.md "$STAGE/USER-GUIDE.md"; fi
if [[ -f SECURITY.md ]]; then install -m 0644 SECURITY.md "$STAGE/SECURITY.md"; fi
for f in README.md LICENSE LICENSE-MIT LICENSE-APACHE; do
  if [[ -f "$f" ]]; then install -m 0644 "$f" "$STAGE/$f"; fi
done
tar -C "$tmpdir" -czf "$OUT_DIR/${TAR_NAME}.tar.gz" "$TAR_NAME"

echo "Built packages for $ARCH in $OUT_DIR:"
ls -1 "$OUT_DIR" | grep -E "filebox.*(${ARCH}|${DEB_ARCH}|${RPM_ARCH})" || ls -1 "$OUT_DIR"
