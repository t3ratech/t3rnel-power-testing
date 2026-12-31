#!/usr/bin/env bash
# Offline regression tests for scripts/install.sh using a mocked curl + minisign harness.
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT

ARCH="$(uname -m)"
case "$ARCH" in
  x86_64|amd64) ARCH="x86_64" ;;
  aarch64|arm64) ARCH="aarch64" ;;
esac
TARGET="${ARCH}-unknown-linux-gnu"
VER="0.1.9"

# Build fake release directory
REL="$TMP/releases"
mkdir -p "$REL/download/v${VER}" "$TMP/src/t3pt-${VER}-${TARGET}/bin" "$TMP/src/t3pt-${VER}-${TARGET}/share/t3pt/console"
for b in t3pt t3pt-server t3pt-worker t3pt-mcp t3pt-plugin t3pt-runner t3pt-bugzoo; do
  printf '#!/bin/sh\necho %s\n' "$b" > "$TMP/src/t3pt-${VER}-${TARGET}/bin/$b"
  chmod +x "$TMP/src/t3pt-${VER}-${TARGET}/bin/$b"
done
echo "<html></html>" > "$TMP/src/t3pt-${VER}-${TARGET}/share/t3pt/console/index.html"

PKG="t3pt-${VER}-${TARGET}.tar.gz"
tar -czf "$REL/download/v${VER}/$PKG" -C "$TMP/src" "t3pt-${VER}-${TARGET}"
(cd "$REL/download/v${VER}" && sha512sum "$PKG" > "t3pt-${VER}-${TARGET}.sha512")

# Mock curl that serves local fixture files and simulates /releases/latest redirect
MOCK_BIN="$TMP/mock-bin"
mkdir -p "$MOCK_BIN"
cat > "$MOCK_BIN/curl" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
out=""
url=""
write_url=0
while [[ $# -gt 0 ]]; do
  case "$1" in
    -o) out="$2"; shift 2 ;;
    -w) write_url=1; shift 2 ;;
    --retry) shift 2 ;;
    -f|-s|-S|-L|-fsSL) shift ;;
    *) url="$1"; shift ;;
  esac
done
if [[ "$url" == *"/latest" && "$write_url" -eq 1 ]]; then
  printf '%s' "${T3PT_MOCK_LATEST_TAG_URL}"
  exit 0
fi
rel_path="${url#${T3PT_RELEASE_BASE}/}"
src="${T3PT_MOCK_REL_ROOT}/${rel_path}"
[[ -f "$src" ]] || exit 22
cp "$src" "$out"
EOF
# Mock minisign: a signature is good when its file says so and the pinned key was passed
cat > "$MOCK_BIN/minisign" <<'EOF'
#!/usr/bin/env bash
[[ "$1" == "-Vm" && "$3" == "-P" && -n "$4" ]] && grep -q '^good$' "$2.minisig"
EOF
chmod +x "$MOCK_BIN/curl" "$MOCK_BIN/minisign"
echo good > "$REL/download/v${VER}/$PKG.minisig"

export PATH="$MOCK_BIN:$PATH"
export T3PT_RELEASE_BASE="https://example.invalid/releases"
export T3PT_MOCK_REL_ROOT="$REL"
export T3PT_MOCK_LATEST_TAG_URL="${T3PT_RELEASE_BASE}/tag/v${VER}"

# 1. Latest resolution + valid sha512 passes
PREFIX1="$TMP/prefix1"
bash "$ROOT_DIR/scripts/install.sh" --no-service --prefix "$PREFIX1"
[[ -x "$PREFIX1/bin/t3pt" ]] || { echo "FAIL: binary missing"; exit 1; }
echo "PASS: latest resolution + valid sha512"

# 1a. The demo shop program is installed, and a release from before it was packed still installs
[[ -x "$PREFIX1/bin/t3pt-bugzoo" ]] || { echo "FAIL: the demo shop program is missing"; exit 1; }
OLD="$TMP/old/t3pt-${VER}-${TARGET}"
mkdir -p "$TMP/old" && cp -r "$TMP/src/t3pt-${VER}-${TARGET}" "$OLD" && rm "$OLD/bin/t3pt-bugzoo"
cp "$ROOT_DIR/scripts/install.sh" "$OLD/install.sh"
bash "$OLD/install.sh" --no-service --prefix "$TMP/prefix1a" >/dev/null
[[ -x "$TMP/prefix1a/bin/t3pt" && ! -e "$TMP/prefix1a/bin/t3pt-bugzoo" ]] || { echo "FAIL: an older release does not install"; exit 1; }
echo "PASS: installs with and without the demo shop program"

# 1b. An unpacked download installs itself, without fetching anything
UNPACKED="$TMP/unpacked/t3pt-${VER}-${TARGET}"
mkdir -p "$TMP/unpacked" && cp -r "$TMP/src/t3pt-${VER}-${TARGET}" "$UNPACKED"
cp "$ROOT_DIR/scripts/install.sh" "$UNPACKED/install.sh"
(cd / && T3PT_RELEASE_BASE="https://nowhere.invalid" T3PT_MOCK_REL_ROOT="$TMP/none" bash "$UNPACKED/install.sh" --no-service --prefix "$TMP/prefix1b" >"$TMP/printed")
[[ -x "$TMP/prefix1b/bin/t3pt-server" && -f "$TMP/prefix1b/share/t3pt/console/index.html" ]] || { echo "FAIL: unpacked install"; exit 1; }
echo "PASS: an unpacked download installs itself"

# 1c. Every option in the printed start command is one the server has
while read -r opt; do
  grep -qE "^ +${opt#--}: " <(sed 's/_/-/g' "$ROOT_DIR/bins/t3pt-server/src/main.rs") || { echo "FAIL: the server has no $opt"; exit 1; }
done < <(grep 't3pt-server"' "$TMP/printed" | grep -oE -- '--[a-z-]+')
if grep -rn -- '--local-only' "$ROOT_DIR/README.md" "$ROOT_DIR/docs/user-guide.md" "$ROOT_DIR/scripts/install.sh"; then echo "FAIL: --local-only does not exist"; exit 1; fi
grep -q "T3PT_LOCAL_ONLY=1.*t3pt-server" "$TMP/printed" || { echo "FAIL: the console would ask for a token nobody was given"; exit 1; }
echo "PASS: the printed command starts the server"

# 1d. A download whose signature is wrong or missing is refused
echo forged > "$REL/download/v${VER}/$PKG.minisig"
if bash "$ROOT_DIR/scripts/install.sh" --no-service --prefix "$TMP/prefix1d"; then echo "FAIL: forged signature accepted"; exit 1; fi
rm "$REL/download/v${VER}/$PKG.minisig"
if bash "$ROOT_DIR/scripts/install.sh" --no-service --prefix "$TMP/prefix1d"; then echo "FAIL: missing signature accepted"; exit 1; fi
[[ ! -e "$TMP/prefix1d/bin/t3pt" ]] || { echo "FAIL: installed despite the signature"; exit 1; }
echo good > "$REL/download/v${VER}/$PKG.minisig"
echo "PASS: forged and missing signatures refused"

# 1e. Without minisign, OpenSSL makes the same check on a real signature, and without both nothing is installed
KEYS="$TMP/keys"; mkdir -p "$KEYS" "$TMP/plain-bin" "$TMP/bare-bin"
cp "$MOCK_BIN/curl" "$TMP/plain-bin/"; cp "$MOCK_BIN/curl" "$TMP/bare-bin/"
for tool in bash uname tr sed awk head tail grep mktemp rm sha512sum sha256sum tar gzip find mkdir install cp cat base64 wc cmp dirname; do
  ln -s "$(PATH=/usr/bin:/bin command -v "$tool")" "$TMP/bare-bin/$tool"
done
ln -s "$TMP"/bare-bin/* "$TMP/plain-bin/" 2>/dev/null || true
ln -s "$(PATH=/usr/bin:/bin command -v openssl)" "$TMP/plain-bin/openssl"
openssl genpkey -algorithm ed25519 -out "$KEYS/key.pem"
raw_key() { openssl pkey -in "$KEYS/key.pem" -pubout -outform DER | tail -c 32; }
PUBKEY="$({ printf 'Ed12345678'; raw_key; } | base64 -w0)"
SIG="$REL/download/v${VER}/$PKG.minisig"
sign() { # sign <ED|Ed> <key number> <file to sign>
  local what="$3"
  if [[ "$1" == ED ]]; then openssl dgst -blake2b512 -binary "$3" > "$KEYS/hash"; what="$KEYS/hash"; fi
  openssl pkeyutl -sign -inkey "$KEYS/key.pem" -rawin -in "$what" -out "$KEYS/sig"
  { echo "untrusted comment: test"; { printf '%s%s' "$1" "$2"; cat "$KEYS/sig"; } | base64 -w0; echo; } > "$SIG"
}
try() { PATH="$1" T3PT_MINISIGN_PUBKEY="$PUBKEY" bash "$ROOT_DIR/scripts/install.sh" --no-service --prefix "$TMP/prefix1e"; }
for kind in ED Ed; do
  sign "$kind" 12345678 "$REL/download/v${VER}/$PKG"
  try "$TMP/plain-bin" >/dev/null || { echo "FAIL: a good $kind signature was refused"; exit 1; }
  [[ -x "$TMP/prefix1e/bin/t3pt" ]] || { echo "FAIL: not installed"; exit 1; }
  rm -r "$TMP/prefix1e"
  sign "$kind" 87654321 "$REL/download/v${VER}/$PKG"
  if try "$TMP/plain-bin" 2>/dev/null; then echo "FAIL: a signature by another key number was accepted"; exit 1; fi
  sign "$kind" 12345678 "$ROOT_DIR/README.md"
  if try "$TMP/plain-bin" 2>/dev/null; then echo "FAIL: a signature of another file was accepted"; exit 1; fi
done
sign ED 12345678 "$REL/download/v${VER}/$PKG"
if try "$TMP/bare-bin" 2>"$TMP/said"; then echo "FAIL: installed without checking the signature"; exit 1; fi
grep -q 'install minisign or OpenSSL 3' "$TMP/said" || { cat "$TMP/said"; echo "FAIL: it does not say what is missing"; exit 1; }
[[ ! -e "$TMP/prefix1e/bin/t3pt" ]] || { echo "FAIL: installed despite the signature"; exit 1; }
echo good > "$SIG"
echo "PASS: the signature is always checked, with minisign or with OpenSSL"

# 2. Wrong checksum fails
echo "deadbeef  $PKG" > "$REL/download/v${VER}/t3pt-${VER}-${TARGET}.sha512"
PREFIX2="$TMP/prefix2"
if bash "$ROOT_DIR/scripts/install.sh" --version "$VER" --no-service --prefix "$PREFIX2"; then
  echo "FAIL: wrong checksum should fail"; exit 1
fi
echo "PASS: wrong checksum refused"

# 3. Missing checksum fails
rm -f "$REL/download/v${VER}/t3pt-${VER}-${TARGET}.sha512"
PREFIX3="$TMP/prefix3"
if bash "$ROOT_DIR/scripts/install.sh" --version "v${VER}" --no-service --prefix "$PREFIX3"; then
  echo "FAIL: missing checksum should fail"; exit 1
fi
echo "PASS: missing checksum refused"
