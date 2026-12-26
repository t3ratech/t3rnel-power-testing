#!/usr/bin/env bash
# Makes the npm packages from the released archives: one with the program for each computer, and the one people install.
#   scripts/package-npm.sh 0.1.6 <folder with t3pt-0.1.6-*.tar.gz> <output folder>
set -euo pipefail
version="$1"; archives="$2"; out="$3"
here="$(cd "$(dirname "$0")/.." && pwd)"
describe() { # name, description, extra JSON
  jq -n --arg name "$1" --arg version "$version" --arg description "$2" --argjson extra "$3" '{
    name: $name, version: $version, description: $description, license: "Apache-2.0",
    homepage: "https://power-testing.t3ratech.co.zw",
    repository: { type: "git", url: "git+https://github.com/t3ratech/t3rnel-power-testing.git", directory: "packaging/npm" },
    publishConfig: { access: "public" }
  } + $extra'
}
for pair in x64:x86_64 arm64:aarch64; do
  cpu="${pair%%:*}"; name="t3pt-$version-${pair##*:}-unknown-linux-gnu"; dir="$out/linux-$cpu"
  mkdir -p "$dir/bin"
  tar -xzf "$archives/$name.tar.gz" -C "$dir/bin" --strip-components=2 "$name/bin/t3pt-mcp"
  cp "$here/LICENSE" "$dir/"
  echo "The t3pt-mcp program for Linux on $cpu. Install \`@t3ratech/t3pt-mcp\` instead; it picks the right one." > "$dir/README.md"
  describe "@t3ratech/t3pt-mcp-linux-$cpu" "t3pt-mcp for Linux on $cpu" \
    "{\"os\":[\"linux\"],\"cpu\":[\"$cpu\"],\"libc\":[\"glibc\"],\"files\":[\"bin\"]}" > "$dir/package.json"
done
dir="$out/main"; mkdir -p "$dir"
cp "$here/packaging/npm/t3pt-mcp.js" "$here/packaging/npm/README.md" "$here/LICENSE" "$dir/"
chmod +x "$dir/t3pt-mcp.js"
describe "@t3ratech/t3pt-mcp" "MCP server for T3rnel Power Testing: start test runs in your own engine and read findings, the release decision and reports" "$(jq -n --arg v "$version" '{
  mcpName: "io.github.t3ratech/t3rnel-power-testing",
  keywords: ["mcp", "mcp-server", "testing", "qa", "security", "agents"],
  bin: { "t3pt-mcp": "t3pt-mcp.js" }, files: ["t3pt-mcp.js"], engines: { node: ">=18" },
  optionalDependencies: { "@t3ratech/t3pt-mcp-linux-x64": $v, "@t3ratech/t3pt-mcp-linux-arm64": $v }
}')" > "$dir/package.json"
