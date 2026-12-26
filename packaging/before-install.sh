#!/bin/sh
# fpm before-install for t3pt deb/rpm: create the service user if absent.
set -e
if ! getent group t3pt >/dev/null 2>&1; then
  groupadd --system t3pt 2>/dev/null || groupadd -r t3pt
fi
if ! id t3pt >/dev/null 2>&1; then
  useradd --system --gid t3pt --home-dir /var/lib/t3pt \
    --shell /usr/sbin/nologin t3pt 2>/dev/null || \
  useradd -r -g t3pt -d /var/lib/t3pt -s /sbin/nologin t3pt
fi
exit 0
