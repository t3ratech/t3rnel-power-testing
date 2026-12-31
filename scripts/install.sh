#!/usr/bin/env bash
# Install t3pt (T3rnel Power Testing).
#
# Inside an unpacked download it installs the files next to it; anywhere else it fetches a release.
#
# Usage:
#   curl -fsSL https://raw.githubusercontent.com/t3ratech/t3rnel-power-testing/main/scripts/install.sh | bash
#   ./install.sh --version 0.1.0 --prefix ~/.local
#
# Options:
#   --version X.Y.Z   Release version (default: latest)
#   --prefix DIR      Install root (default: $HOME/.local)
#   --no-service      Skip systemd user unit installation
#   --service         Install and enable the systemd user service
#   -y, --yes         Enable and start service without prompting
#   -h, --help        Show this help
set -euo pipefail

REPO="${T3PT_RELEASE_REPO:-t3ratech/t3rnel-power-testing}"
BINARIES=(t3pt t3pt-server t3pt-worker t3pt-mcp t3pt-plugin t3pt-runner)
# Programs that releases before 0.1.9 did not pack.
OPTIONAL_BINARIES=(t3pt-bugzoo)
# Pinned release signing public key (override only for test fixtures via T3PT_MINISIGN_PUBKEY)
MINISIGN_PUBKEY="${T3PT_MINISIGN_PUBKEY:-RWRpei7ou62l9bzsO8RFZgJUObPUkJY47NZuaV3A5ZMng/NYRVXq4Wag}"

VERSION=""
PREFIX="$HOME/.local"
SERVICE="auto"
ASSUME_YES=0

log() { printf '\033[1;34m==>\033[0m %s\n' "$*"; }
err() { printf '\033[1;31merror:\033[0m %s\n' "$*" >&2; }

# The same check minisign makes. A key is 2 bytes of algorithm, 8 of key number and 32 of Ed25519 key; a signature
# is 2 bytes of algorithm ("ED": of the file's BLAKE2b hash, "Ed": of the file itself), 8 of key number and 64 of signature.
signed_with_openssl() {
  local signed="$pkg"
  printf '%s' "$MINISIGN_PUBKEY" | base64 -d > sig.key && sed -n 2p "$pkg.minisig" | base64 -d > sig.raw || return 1
  [[ "$(wc -c < sig.key)" -eq 42 && "$(wc -c < sig.raw)" -eq 74 ]] || return 1
  cmp -s <(tail -c +3 sig.key | head -c 8) <(tail -c +3 sig.raw | head -c 8) || return 1
  { printf '\x30\x2a\x30\x05\x06\x03\x2b\x65\x70\x03\x21\x00'; tail -c 32 sig.key; } > sig.der
  tail -c 64 sig.raw > sig.bin
  case "$(head -c 2 sig.raw)" in
    ED) openssl dgst -blake2b512 -binary "$pkg" > sig.hash || return 1; signed=sig.hash ;;
    Ed) ;;
    *) return 1 ;;
  esac
  openssl pkeyutl -verify -pubin -inkey sig.der -keyform DER -rawin -in "$signed" -sigfile sig.bin >/dev/null 2>&1
}

usage() { sed -n '2,/^set -euo/p' "$0" | sed 's/^# \{0,1\}//;/^set -euo/d'; exit "${1:-0}"; }

while [[ $# -gt 0 ]]; do
  case "$1" in
    --version) VERSION="${2#v}"; shift 2 ;;
    --prefix) PREFIX="$2"; shift 2 ;;
    --no-service) SERVICE="no"; shift ;;
    --service) SERVICE="yes"; shift ;;
    -y|--yes) ASSUME_YES=1; shift ;;
    -h|--help) usage 0 ;;
    *) err "unknown argument: $1"; usage 1 ;;
  esac
done

os="$(uname -s | tr '[:upper:]' '[:lower:]')"
arch="$(uname -m)"
case "$arch" in
  x86_64|amd64) arch="x86_64" ;;
  aarch64|arm64) arch="aarch64" ;;
  *) err "unsupported architecture: $arch"; exit 1 ;;
esac
[[ "$os" == "linux" ]] || { err "only Linux is supported by install.sh right now (os=$os)"; exit 1; }
target="${arch}-unknown-linux-gnu"

here="$(cd "$(dirname "${BASH_SOURCE[0]:-$0}")" && pwd)"
if [[ -z "$VERSION" && -f "$here/bin/t3pt-server" ]]; then
  root="$here"
  log "installing from $here"
else
base="${T3PT_RELEASE_BASE:-https://github.com/$REPO/releases}"
if [[ -z "$VERSION" ]]; then
  resolved="$(curl -fsSL "$base/latest" -o /dev/null -w '%{url_effective}' | sed 's|.*/tag/||')"
  VERSION="${resolved#v}"
else
  VERSION="${VERSION#v}"
fi
[[ -n "$VERSION" ]] || { err "could not resolve latest release"; exit 1; }
log "installing t3pt v${VERSION} for $target"

tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
cd "$tmp"

pkg="t3pt-${VERSION}-${target}.tar.gz"
sums="t3pt-${VERSION}-${target}.sha512"
legacy_sums="t3pt-${VERSION}-${target}.sha256"

curl -fsSL --retry 3 -o "$pkg" "$base/download/v${VERSION}/$pkg" || {
  err "download failed: $base/download/v${VERSION}/$pkg"; exit 1; }

if curl -fsSL --retry 3 -o "$pkg.sums" "$base/download/v${VERSION}/$sums"; then
  expected="$(awk -v f="$pkg" '$2 == f || $2 == ("*" f) {print $1}' "$pkg.sums" | head -1)"
  [[ -z "$expected" ]] && expected="$(awk '{print $1}' "$pkg.sums" | head -1)"
  [[ -n "$expected" ]] || { err "checksum file is empty"; exit 1; }
  actual="$(sha512sum "$pkg" | awk '{print $1}')"
  [[ "$expected" == "$actual" ]] || { err "sha512 mismatch"; exit 1; }
  log "sha512 verified"
elif curl -fsSL --retry 3 -o "$pkg.sums" "$base/download/v${VERSION}/$legacy_sums"; then
  expected="$(awk -v f="$pkg" '$2 == f || $2 == ("*" f) {print $1}' "$pkg.sums" | head -1)"
  [[ -z "$expected" ]] && expected="$(awk '{print $1}' "$pkg.sums" | head -1)"
  [[ -n "$expected" ]] || { err "checksum file is empty"; exit 1; }
  actual="$(sha256sum "$pkg" | awk '{print $1}')"
  [[ "$expected" == "$actual" ]] || { err "sha256 mismatch"; exit 1; }
  log "sha256 verified"
else
  err "mandatory checksum download failed ($sums / $legacy_sums); aborting installation"
  exit 1
fi

curl -fsSL --retry 3 -o "$pkg.minisig" "$base/download/v${VERSION}/$pkg.minisig" || {
  err "failed to download release signature ($pkg.minisig)"; exit 1; }
if command -v minisign >/dev/null 2>&1; then
  minisign -Vm "$pkg" -P "$MINISIGN_PUBKEY" || { err "minisign signature verification failed"; exit 1; }
elif openssl version 2>/dev/null | grep -qE '^OpenSSL ([3-9]|[1-9][0-9])\.'; then
  signed_with_openssl || { err "signature verification failed"; exit 1; }
else
  err "cannot check the release signature: install minisign or OpenSSL 3, then run this again"; exit 1
fi
log "signature verified"

tar -xzf "$pkg"
root="$(find . -maxdepth 1 -type d -name 't3pt-*' | head -1)"
[[ -n "$root" ]] || { err "unexpected archive layout"; exit 1; }
fi

mkdir -p "$PREFIX/bin" "$PREFIX/share/t3pt"
for b in "${BINARIES[@]}"; do
  [[ -f "$root/bin/$b" ]] || { err "archive missing $b"; exit 1; }
  install -m 0755 "$root/bin/$b" "$PREFIX/bin/$b"
done
for b in "${OPTIONAL_BINARIES[@]}"; do
  if [[ -f "$root/bin/$b" ]]; then install -m 0755 "$root/bin/$b" "$PREFIX/bin/$b"; fi
done
if [[ -d "$root/share/t3pt/console" ]]; then
  mkdir -p "$PREFIX/share/t3pt/console"
  cp -r "$root/share/t3pt/console/." "$PREFIX/share/t3pt/console/"
fi
log "binaries installed to $PREFIX/bin"

have_systemd_user=0
if [[ "$SERVICE" != "no" ]] && command -v systemctl >/dev/null 2>&1 \
   && systemctl --user show-environment >/dev/null 2>&1; then
  have_systemd_user=1
fi
if [[ "$SERVICE" == "yes" && $have_systemd_user -eq 0 ]]; then
  err "systemd --user is not available; cannot install service"; exit 1
fi

if [[ $have_systemd_user -eq 1 ]]; then
  unit_dir="$HOME/.config/systemd/user"
  mkdir -p "$unit_dir"
  unit="$unit_dir/t3pt.service"
  cat > "$unit" <<EOF
[Unit]
Description=T3rnel Power Testing Server
After=network-online.target
Wants=network-online.target

[Service]
ExecStart="$PREFIX/bin/t3pt-server" --bind 127.0.0.1:8080 --console-dir "$PREFIX/share/t3pt/console"
Restart=on-failure
RestartSec=3
NoNewPrivileges=yes
PrivateTmp=yes
# Only this computer can reach the address above, so no token is asked for.
Environment=T3PT_LOCAL_ONLY=1
Environment=T3PT_HOME=%h/.t3pt
Environment=T3PT_ARTEFACT_DIR=%h/.t3pt/artefacts
EnvironmentFile=-%h/.config/t3pt/env

[Install]
WantedBy=default.target
EOF
  systemctl --user daemon-reload
  if [[ $ASSUME_YES -eq 1 ]]; then
    systemctl --user enable --now t3pt.service
    log "service enabled and started"
  else
    log "service unit written to $unit"
    printf 'Configure %s/.config/t3pt/env with DATABASE_URL and vault master key, then run:\n' "$HOME"
    printf '  systemctl --user enable --now t3pt.service\n'
  fi
else
  log "systemd --user not detected; configure DATABASE_URL and T3PT_VAULT_KEY_FILE (or keyring), then run:"
  printf '  T3PT_LOCAL_ONLY=1 "%s/bin/t3pt-server" --bind 127.0.0.1:8080 --console-dir "%s/share/t3pt/console"\n' "$PREFIX" "$PREFIX"
fi

cat <<EOF

Done. Console UI: http://127.0.0.1:8080/
Health check:  curl -s http://127.0.0.1:8080/health
CLI:           export PATH="$PREFIX/bin:\$PATH" && t3pt --help

Required before starting the server:
  1. Set DATABASE_URL (PostgreSQL 16+)
  2. Provide a vault key via OS keyring, ~/.t3pt/vault.key (mode 0600), or T3PT_VAULT_MASTER_KEY
EOF
