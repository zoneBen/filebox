#!/bin/sh
# FileBox deb/rpm postinstall scriptlet. Runs as root.
set -eu

PREFIX="/opt/apps/filebox"

ensure_user() {
  if ! getent group filebox >/dev/null 2>&1; then
    groupadd -r filebox 2>/dev/null || true
  fi
  if ! id -u filebox >/dev/null 2>&1; then
    useradd -r -g filebox -d "${PREFIX}" -s /usr/sbin/nologin filebox 2>/dev/null || true
  fi
}

ensure_dirs() {
  mkdir -p "${PREFIX}/bin" "${PREFIX}/config" "${PREFIX}/logs" "${PREFIX}/run" "${PREFIX}/data"
  chown -R filebox:filebox "${PREFIX}"
  chmod 0750 "${PREFIX}" "${PREFIX}/logs" "${PREFIX}/run"
  chmod 0700 "${PREFIX}/config" "${PREFIX}/data"
}

ensure_fuse_conf() {
  CONF="/etc/fuse.conf"
  if [ ! -f "${CONF}" ]; then
    printf 'user_allow_other\n' > "${CONF}"
    chmod 0644 "${CONF}"
  elif ! grep -Eq '^[[:space:]]*user_allow_other[[:space:]]*$' "${CONF}"; then
    printf '\nuser_allow_other\n' >> "${CONF}"
  fi
}

ensure_user
ensure_dirs

if [ -f /etc/fuse.conf ] || [ -d /etc ]; then
  ensure_fuse_conf || true
fi

if command -v systemctl >/dev/null 2>&1 && [ -d /run/systemd/system ]; then
  systemctl daemon-reload || true
  systemctl enable fileboxd.service || true
  if systemctl is-active --quiet fileboxd.service; then
    systemctl try-restart fileboxd.service || true
  else
    systemctl start fileboxd.service || true
  fi
else
  echo "filebox: systemd not detected; service file installed but not started." >&2
fi

echo "filebox: Web UI token / login URL: run 'fileboxctl web-url' (may require filebox group membership)." >&2
echo "filebox: to allow a login user to use fileboxctl, run: usermod -aG filebox <user> (then re-login)." >&2
exit 0
