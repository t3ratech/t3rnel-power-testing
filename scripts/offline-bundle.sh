#!/usr/bin/env bash
# Packs the engine for a network without internet access. Run it on a computer that has access and Docker:
#   scripts/offline-bundle.sh <version> [output folder]
# Carry the file it writes across, unpack it there and run ./start.sh.
set -euo pipefail
version="${1:?Usage: scripts/offline-bundle.sh <version> [output folder]}"; version="${version#v}"; out="${2:-.}"
here="$(cd "$(dirname "$0")/.." && pwd)"
name="t3pt-offline-$version"
work="$(mktemp -d)"; trap 'rm -r "$work"' EXIT
mkdir -p "$out" "$work/$name"
cp "$here/packaging/docker-compose.yml" "$work/$name/"
cp -r "$here/packaging/helm/t3pt" "$work/$name/helm-chart"
echo "T3PT_VERSION=$version" > "$work/$name/.env"

# The compose file is what says which images are needed. Its secrets are only placeholders here.
mapfile -t images < <(T3PT_VERSION="$version" T3PT_PG_PASSWORD=x T3PT_API_TOKEN=x T3PT_VAULT_MASTER_KEY=x \
  docker compose -f "$work/$name/docker-compose.yml" config --images | sort -u)
[ "${#images[@]}" -ge 2 ] || { echo "The compose file names no images" >&2; exit 1; }
for image in "${images[@]}"; do
  docker image inspect "$image" >/dev/null 2>&1 || docker pull "$image"
done
docker save "${images[@]}" | gzip > "$work/$name/images.tar.gz"

cat > "$work/$name/start.sh" <<'START'
#!/usr/bin/env bash
# Checks the files, loads the images and starts the engine with its database. Nothing is downloaded.
#   T3PT_PG_PASSWORD=... T3PT_API_TOKEN=... T3PT_VAULT_MASTER_KEY=... ./start.sh
set -euo pipefail
cd "$(dirname "$0")"
sha512sum --quiet --check SHA512SUMS
docker load --input images.tar.gz
docker compose up --detach --pull never "$@"
START
chmod +x "$work/$name/start.sh"
(cd "$work/$name" && find . -type f -print0 | sort -z | xargs -0 sha512sum) > "$work/sums"
mv "$work/sums" "$work/$name/SHA512SUMS"
tar -czf "$out/$name.tar.gz" -C "$work" "$name"
(cd "$out" && sha512sum "$name.tar.gz" | tee "$name.tar.gz.sha512")
