#!/usr/bin/env bash
# Prints the Homebrew formula for a release.
#   scripts/homebrew-formula.sh <version> <folder with t3pt-<version>-*.tar.gz>
set -euo pipefail
version="${1#v}"; archives="$2"
sum() { sha256sum "$archives/t3pt-$version-$1-unknown-linux-gnu.tar.gz" | cut -d' ' -f1; }
base="https://github.com/t3ratech/t3rnel-power-testing/releases/download/v$version/t3pt-$version"
cat <<RUBY
class T3pt < Formula
  desc "Testing agents for your sites, apps and APIs, with evidence for every finding"
  homepage "https://power-testing.t3ratech.co.zw"
  version "$version"
  license "Apache-2.0"

  depends_on :linux

  on_intel do
    url "$base-x86_64-unknown-linux-gnu.tar.gz"
    sha256 "$(sum x86_64)"
  end
  on_arm do
    url "$base-aarch64-unknown-linux-gnu.tar.gz"
    sha256 "$(sum aarch64)"
  end

  def install
    bin.install Dir["bin/*"]
    (share/"t3pt").install "share/t3pt/console"
  end

  def caveats
    <<~EOS
      The server needs PostgreSQL 16 or newer and these settings:
        DATABASE_URL, T3PT_CONSOLE_DIR=#{opt_share}/t3pt/console
      The user guide lists the rest:
        https://github.com/t3ratech/t3rnel-power-testing/blob/v$version/docs/user-guide.md
    EOS
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/t3pt --version")
  end
end
RUBY
