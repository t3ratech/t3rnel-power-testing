#!/bin/sh
# fpm after-install for t3pt deb/rpm: reload systemd, leave enabling to the admin.
set -e
if command -v systemctl >/dev/null 2>&1; then
  systemctl daemon-reload 2>/dev/null || true
fi
exit 0
