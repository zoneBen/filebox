#!/bin/sh
# FileBox deb/rpm preremove scriptlet. Runs as root.
set -eu

if command -v systemctl >/dev/null 2>&1 && [ -d /run/systemd/system ]; then
  systemctl disable --now fileboxd.service >/dev/null 2>&1 || true
  systemctl daemon-reload || true
fi
exit 0
