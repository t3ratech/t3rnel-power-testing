#!/usr/bin/env bash
# Starts the server image as people do: with the compose file, then with the Helm chart on a throwaway cluster.
#   tests/server_image_test.sh <image tag>      (needs docker, kind, kubectl and helm)
set -euo pipefail
tag="$1"; image="ghcr.io/t3ratech/t3pt:$tag"
root="$(cd "$(dirname "$0")/.." && pwd)"
export T3PT_VERSION="$tag" T3PT_PG_PASSWORD=for-this-test-only
T3PT_API_TOKEN="$(openssl rand -hex 32)"; T3PT_VAULT_MASTER_KEY="$(openssl rand -hex 32)"
export T3PT_API_TOKEN T3PT_VAULT_MASTER_KEY
compose() { docker compose -p t3pt-image-test -f "$root/packaging/docker-compose.yml" "$@"; }
finish() {
  code=$?
  if [ "$code" != 0 ]; then
    compose logs --tail 60 || true
    kubectl describe pods 2>/dev/null | tail -60 || true
    kubectl logs deployment/try-t3pt --tail 60 2>/dev/null || true
  fi
  compose down -v >/dev/null 2>&1 || true
  kind delete cluster --name t3pt-image-test >/dev/null 2>&1 || true
  exit "$code"
}
trap finish EXIT
answer() { curl -s -o /dev/null -w '%{http_code}' "$@" || true; }
check() { if [ "$2" = "$3" ]; then echo "ok   $1"; else echo "FAIL $1: expected $3, got $2"; exit 1; fi; }
healthy() { for _ in $(seq 90); do [ "$(answer "$1/api/v1/health")" = 200 ] && return 0; sleep 2; done; echo "FAIL $1 is not healthy"; return 1; }

compose up -d
healthy http://127.0.0.1:8080
echo "ok   the compose file starts the server"
check "it refuses a caller without the token" "$(answer http://127.0.0.1:8080/api/v1/projects)" 401
check "it answers a caller with the token" "$(answer -H "Authorization: Bearer $T3PT_API_TOKEN" http://127.0.0.1:8080/api/v1/projects)" 200
curl -fsS http://127.0.0.1:8080/ | grep -q '<div id="root"' && echo "ok   it serves the console"
check "the worker keeps running" "$(compose ps worker --format '{{.State}}')" running
page="$({
  echo '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26","capabilities":{},"clientInfo":{"name":"image-test","version":"1"}}}'
  echo '{"jsonrpc":"2.0","method":"notifications/initialized"}'
  echo '{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"browser_navigate","arguments":{"url":"http://127.0.0.1:8080/"}}}'
  sleep 25
} | compose exec -T server mcp-server-playwright --headless)"
if grep -q 'Page Title: T3rnel' <<<"$page"; then echo "ok   its browser opens a page"; else echo "FAIL its browser did not open the page: $page"; exit 1; fi
compose down -v

# The bundle for a network without internet: every image is removed first, and the containers cannot reach out.
bundle="$(mktemp -d)"
"$root/scripts/offline-bundle.sh" "$tag" "$bundle"
docker save "$image" --output "$bundle/keep.tar"
docker image rm --force "$image" postgres:16-alpine >/dev/null
tar -xzf "$bundle/t3pt-offline-$tag.tar.gz" -C "$bundle"
printf 'networks:\n  default:\n    internal: true\n' > "$bundle/isolated.yml"
export COMPOSE_PROJECT_NAME=t3pt-image-test COMPOSE_FILE="docker-compose.yml:$bundle/isolated.yml"
"$bundle/t3pt-offline-$tag/start.sh" --wait --wait-timeout 180
echo "ok   the offline bundle starts without a download"
inside() { (cd "$bundle/t3pt-offline-$tag" && docker compose exec -T server node -e "$1"); }
if inside "fetch('https://github.com', { signal: AbortSignal.timeout(5000) }).then(() => process.exit(0), () => process.exit(1))"; then
  echo "FAIL the containers can reach the internet, so this proves nothing"; exit 1
fi
inside "fetch('http://127.0.0.1:8080/api/v1/projects', { headers: { authorization: 'Bearer ' + process.env.T3PT_API_TOKEN } }).then(r => process.exit(r.status === 200 ? 0 : 1))"
echo "ok   it answers with no internet to reach"
echo changed >> "$bundle/t3pt-offline-$tag/docker-compose.yml"
if "$bundle/t3pt-offline-$tag/start.sh" >/dev/null 2>&1; then echo "FAIL a changed bundle was started"; exit 1; fi
echo "ok   a changed bundle is refused"
unset COMPOSE_PROJECT_NAME COMPOSE_FILE
compose down -v
docker image inspect "$image" >/dev/null 2>&1 || docker load --input "$bundle/keep.tar"

kind create cluster --name t3pt-image-test --wait 120s
kind load docker-image "$image" --name t3pt-image-test
kubectl create deployment postgres --image=postgres:16-alpine --dry-run=client -o yaml \
  | kubectl set env --local -f - POSTGRES_DB=t3pt POSTGRES_USER=t3pt "POSTGRES_PASSWORD=$T3PT_PG_PASSWORD" -o yaml | kubectl apply -f -
kubectl expose deployment postgres --port 5432
kubectl rollout status deployment/postgres --timeout 120s
kubectl create secret generic t3pt-secrets --from-literal "DATABASE_URL=postgres://t3pt:$T3PT_PG_PASSWORD@postgres:5432/t3pt" \
  --from-literal "T3PT_API_TOKEN=$T3PT_API_TOKEN" --from-literal "T3PT_VAULT_MASTER_KEY=$T3PT_VAULT_MASTER_KEY"
helm install try "$root/packaging/helm/t3pt" --set "image.tag=$tag"
kubectl rollout status deployment/try-t3pt --timeout 240s
kubectl port-forward service/try-t3pt 18080:8080 >/dev/null & forward=$!
healthy http://127.0.0.1:18080
kill "$forward"
kubectl exec deployment/try-t3pt -- node -e "fetch('http://try-t3pt:8080/api/v1/health').then(r => process.exit(r.ok ? 0 : 1), () => process.exit(1))"
echo "ok   the Helm chart starts the server"
