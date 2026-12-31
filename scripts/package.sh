#!/usr/bin/env bash
# Pack one build into the archive a customer downloads: programs, console, installer, licence.
# Usage: scripts/package.sh <version> <target> <directory with the built programs> [output directory]
set -euo pipefail
version="${1#v}" target="$2" bins="$3" out="${4:-.}"
here="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
name="t3pt-${version}-${target}"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
mkdir -p "$work/$name/bin" "$work/$name/share/t3pt" "$out"
for b in t3pt t3pt-server t3pt-worker t3pt-mcp t3pt-plugin t3pt-runner t3pt-bugzoo; do
  install -m 0755 "$bins/$b" "$work/$name/bin/$b"
done
cp -r "$here/console/dist" "$work/$name/share/t3pt/console"
install -m 0755 "$here/scripts/install.sh" "$work/$name/install.sh"
cp "$here/LICENSE" "$here/NOTICE" "$work/$name/"
tar --numeric-owner -czf "$out/$name.tar.gz" -C "$work" "$name"
(cd "$out" && sha512sum "$name.tar.gz" > "$name.sha512" && sha256sum "$name.tar.gz" > "$name.sha256")
echo "$out/$name.tar.gz"
