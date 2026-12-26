#!/usr/bin/env bash
# Print the MCP Registry entry for a release, the npm package and one package for each bundle given.
# Usage: scripts/server-json.sh <version> <bundle.mcpb>...
set -euo pipefail
version="${1#v}"; shift
base="https://github.com/t3ratech/t3rnel-power-testing/releases/download/v${version}"
variables='[
  {"name": "T3PT_API", "description": "Address of the running engine", "default": "http://127.0.0.1:8080"},
  {"name": "T3PT_TOKEN", "description": "Engine access token; not needed when the engine runs in local-only mode", "isSecret": true}
]'
packages="$(jq -nc --arg v "$version" --argjson e "$variables" '[{
  registryType: "npm", identifier: "@t3ratech/t3pt-mcp", version: $v, runtimeHint: "npx", transport: {type: "stdio"}, environmentVariables: $e}]')"
for bundle in "$@"; do
  sum="$(openssl dgst -sha256 -r "$bundle" | cut -d' ' -f1)"
  packages="$(jq -c --arg u "$base/$(basename "$bundle")" --arg s "$sum" --argjson e "$variables" '. + [{
    registryType: "mcpb", identifier: $u, fileSha256: $s, transport: {type: "stdio"},
    environmentVariables: $e}]' <<<"$packages")"
done
jq -n --arg v "$version" --argjson p "$packages" '{
  "$schema": "https://static.modelcontextprotocol.io/schemas/2025-12-11/server.schema.json",
  name: "io.github.t3ratech/t3rnel-power-testing",
  title: "T3rnel Power Testing",
  description: "Runs testing agents on your sites, apps and APIs, and reports findings with evidence.",
  repository: {url: "https://github.com/t3ratech/t3rnel-power-testing", source: "github"},
  websiteUrl: "https://power-testing.t3ratech.co.zw",
  version: $v, packages: $p}'
