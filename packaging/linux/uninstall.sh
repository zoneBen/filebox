#!/bin/sh
# FileBox tar.gz uninstaller.
set -eu

DEFAULT_PREFIX="/opt/apps/filebox"
PREFIX="$DEFAULT_PREFIX"
PURGE=0
ASSUME_YES=0

usage() {
  cat <<EOF
Usage: sudo ./uninstall.sh [options]
  --prefix DIR   Install root (default: $DEFAULT_PREFIX)
  --purge        Also delete config/logs/data under prefix and remove filebox user/group
  --yes          Do not ask for confirmation
  -h, --help     Show this help
EOF
}

while [ $# -gt 0 ]; do
  case "$1" in
    --prefix) [ $# -ge 2 ] || { echo "--prefix requires a value" >&2; exit 2; }; PREFIX="$2"; shift 2 ;;
    --purge) PURGE=1; shift ;;
    --yes) ASSUME_YES=1; shift ;;
    -h|--help) usage; exit 0 ;;
    *) echo "Unknown option: $1" >&2; usage >&2; exit 2 ;;
  esac
done

if [ "$(id -u)" -ne 0 ]; then
  echo "This uninstaller must be run as root (use sudo)." >&2
  exit 1
fi

if [ "$ASSUME_YES" -ne 1 ] && [ -t 0 ]; then
  if [ "$PURGE" -eq 1 ]; then
    printf "Remove FileBox from %s AND delete all config/logs/data? [y/N] " "$PREFIX"
  else
    printf "Remove FileBox binaries/service from %s (keep config/logs/data)? [y/N] " "$PREFIX"
  fi
  read -r ans || ans="n"
  case "$ans" in y|Y|yes|YES) ;; *) echo "Aborted."; exit 0 ;; esac
fi

SERVICE_DEST="/etc/systemd/system/fileboxd.service"

if command -v systemctl >/dev/null 2>&1 && [ -d /run/systemd/system ]; then
  systemctl disable --now fileboxd.service >/dev/null 2>&1 || true
  rm -f "$SERVICE_DEST"
  systemctl daemon-reload || true
else
  rm -f "$SERVICE_DEST"
fi

rm -f "$PREFIX/bin/fileboxd" "$PREFIX/bin/fileboxctl"
rmdir "$PREFIX/bin" 2>/dev/null || true

if [ "$PURGE" -eq 1 ]; then
  rm -rf "$PREFIX"
  if command -v userdel >/dev/null 2>&1 && id -u filebox >/dev/null 2>&1; then
    userdel filebox >/dev/null 2>&1 || true
  fi
  if command -v groupdel >/dev/null 2>&1 && getent group filebox >/dev/null 2>&1; then
    groupdel filebox >/dev/null 2>&1 || true
  fi
  echo "FileBox removed and data purged."
else
  echo "FileBox binaries and service removed."
  echo "Preserved data/config/logs under: $PREFIX (run with --purge to delete them)."
fi
