#!/usr/bin/env bash
# Lays out the released archives as the build folder of the server image.
#   scripts/image-context.sh <version> <folder with t3pt-<version>-*.tar.gz> <output folder>
set -euo pipefail
version="${1#v}"; archives="$2"; out="$3"
here="$(cd "$(dirname "$0")/.." && pwd)"
for pair in amd64:x86_64 arm64:aarch64; do
  name="t3pt-$version-${pair#*:}-unknown-linux-gnu"; dir="$out/${pair%%:*}"
  mkdir -p "$dir"
  tar -xzf "$archives/$name.tar.gz" -C "$dir" --strip-components=1 "$name/bin" "$name/share/t3pt/console"
  mv "$dir/share/t3pt/console" "$dir/console"
  rm -r "$dir/share" "$dir/bin/t3pt-runner"
done
cp "$here/packaging/docker/mcp-server-playwright" "$out/"
