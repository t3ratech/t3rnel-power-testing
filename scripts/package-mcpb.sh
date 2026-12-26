#!/usr/bin/env bash
# Pack the MCP server alone into a bundle that MCP clients install with one click.
# Usage: scripts/package-mcpb.sh <version> <target> <directory with the built programs> [output directory]
set -euo pipefail
version="${1#v}" target="$2" bins="$3" out="${4:-.}"
here="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
case "$target" in
  *-linux-*) platform=linux ;;
  *-apple-darwin) platform=darwin ;;
  *) echo "no bundle for $target" >&2; exit 2 ;;
esac
mkdir -p "$out"
out="$(cd "$out" && pwd)"
bundle="$out/t3pt-mcp-${version}-${target}.mcpb"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
mkdir "$work/bin"
install -m 0755 "$bins/t3pt-mcp" "$work/bin/t3pt-mcp"
cp "$here/LICENSE" "$work/"
jq --arg v "$version" --arg p "$platform" '.version = $v | .compatibility = {platforms: [$p]}' \
  "$here/packaging/hosts/mcpb/manifest.json" > "$work/manifest.json"
(cd "$work" && zip -q -X "$bundle" manifest.json LICENSE bin/t3pt-mcp)
echo "$bundle"
