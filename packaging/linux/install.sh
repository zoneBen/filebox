#!/bin/sh
# FileBox tar.gz installer.
# Default install root: /opt/apps/filebox (all runtime/log/config/data dirs live there).
set -eu

DEFAULT_PREFIX="/opt/apps/filebox"
PREFIX="$DEFAULT_PREFIX"
USE_SYSTEMD=1
START_SERVICE=1
CONFIGURE_FUSE_CONF=1

usage() {
  cat <<EOF
Usage: sudo ./install.sh [options]
  --prefix DIR       Install root (default: $DEFAULT_PREFIX)
  --no-systemd       Do not install or start the systemd service
  --no-start         Install and enable service but do not start it now
  --no-fuse-conf     Do not modify /etc/fuse.conf (user_allow_other)
  -h, --help         Show this help
EOF
}

while [ $# -gt 0 ]; do
  case "$1" in
    --prefix) [ $# -ge 2 ] || { echo "--prefix requires a value" >&2; exit 2; }; PREFIX="$2"; shift 2 ;;
    --no-systemd) USE_SYSTEMD=0; shift ;;
    --no-start) START_SERVICE=0; shift ;;
    --no-fuse-conf) CONFIGURE_FUSE_CONF=0; shift ;;
    -h|--help) usage; exit 0 ;;
    *) echo "Unknown option: $1" >&2; usage >&2; exit 2 ;;
  esac
done

if [ "$(id -u)" -ne 0 ]; then
  echo "This installer must be run as root (use sudo)." >&2
  exit 1
fi

SRC_DIR="$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)"
SERVICE_TEMPLATE="$SRC_DIR/package/systemd/fileboxd.service.in"
SERVICE_DEST="/etc/systemd/system/fileboxd.service"

echo "Installing FileBox to $PREFIX ..."

# 1. User / group (idempotent)
if ! getent group filebox >/dev/null 2>&1; then
  groupadd -r filebox 2>/dev/null || true
fi
if ! id -u filebox >/dev/null 2>&1; then
  useradd -r -g filebox -d "$PREFIX" -s /usr/sbin/nologin filebox 2>/dev/null || true
fi

# 2. Directories & binaries
mkdir -p "$PREFIX/bin" "$PREFIX/config" "$PREFIX/logs" "$PREFIX/run" "$PREFIX/data"
install -m 0755 "$SRC_DIR/bin/fileboxd" "$PREFIX/bin/fileboxd"
install -m 0755 "$SRC_DIR/bin/fileboxctl" "$PREFIX/bin/fileboxctl"

if [ ! -f "$PREFIX/config/config.toml" ]; then
  install -m 0640 -o filebox -g filebox "$SRC_DIR/config/config.toml.example" "$PREFIX/config/config.toml"
fi
if [ ! -f "$PREFIX/config/config.toml.example" ]; then
  install -m 0640 -o filebox -g filebox "$SRC_DIR/config/config.toml.example" "$PREFIX/config/config.toml.example"
fi
chown -R filebox:filebox "$PREFIX"
chmod 0750 "$PREFIX" "$PREFIX/logs" "$PREFIX/run"
chmod 0700 "$PREFIX/config" "$PREFIX/data"

# 3. FUSE configuration hint
if [ "$CONFIGURE_FUSE_CONF" -eq 1 ]; then
  if [ ! -f /etc/fuse.conf ]; then
    printf 'user_allow_other\n' > /etc/fuse.conf
    chmod 0644 /etc/fuse.conf
  elif ! grep -Eq '^[[:space:]]*user_allow_other[[:space:]]*$' /etc/fuse.conf; then
    printf '\nuser_allow_other\n' >> /etc/fuse.conf
  fi
fi
if ! command -v fusermount3 >/dev/null 2>&1; then
  echo "WARNING: fusermount3 not found. Install fuse3 (Ubuntu: apt-get install fuse3; CentOS: yum install fuse3 / EPEL)." >&2
fi

# 4. systemd service
if [ "$USE_SYSTEMD" -eq 1 ]; then
  if [ ! -d /run/systemd/system ]; then
    echo "systemd not detected; skipping service installation (use --no-systemd to silence)." >&2
  else
    sed "s|@PREFIX@|$PREFIX|g" "$SERVICE_TEMPLATE" > "$SERVICE_DEST"
    chmod 0644 "$SERVICE_DEST"
    systemctl daemon-reload
    systemctl enable fileboxd.service
    if [ "$START_SERVICE" -eq 1 ]; then
      systemctl restart fileboxd.service
    fi
  fi
fi

# 5. Optional: add invoking user to filebox group for CLI access
if [ -n "${SUDO_USER:-}" ] && [ "${SUDO_USER}" != "root" ]; then
  if command -v usermod >/dev/null 2>&1; then
    usermod -aG filebox "$SUDO_USER" 2>/dev/null || true
    echo "Added $SUDO_USER to group 'filebox' (re-login required for fileboxctl access)."
  fi
fi

echo
echo "FileBox installed."
echo "  Home:     $PREFIX"
echo "  Logs:     $PREFIX/logs"
echo "  Web UI:   run 'fileboxctl web-url' to get the localhost login URL (after unlocking/registering a vault)"
echo "  Service:  systemctl status fileboxd"
echo "  Uninstall: sudo $SRC_DIR/uninstall.sh --prefix '$PREFIX'"
