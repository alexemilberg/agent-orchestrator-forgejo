#!/usr/bin/env bash
# Starts the image, waits for it to be healthy, and checks what a server
# needs: the tools are there, a device token works, a missing one is refused.
#
#   rust/docker/smoke-test.sh <image> [port]
set -euo pipefail

image="${1:?usage: smoke-test.sh <image> [port]}"
port="${2:-33011}"
name="orc-smoke-$$"

cleanup() {
  if [ "${failed:-0}" = 1 ]; then docker logs "$name" 2>&1 | tail -n 40 || true; fi
  docker rm -f "$name" > /dev/null 2>&1 || true
}
trap cleanup EXIT
fail() { failed=1; echo "smoke test: $*" >&2; exit 1; }

docker run -d --name "$name" -p "127.0.0.1:$port:3301" "$image" > /dev/null

for _ in $(seq 1 60); do
  status="$(docker inspect --format '{{.State.Health.Status}}' "$name" 2>/dev/null || echo missing)"
  [ "$status" = healthy ] && break
  [ "$status" = unhealthy ] && fail "the container became unhealthy"
  if ! docker exec "$name" true 2> /dev/null; then fail "the container stopped"; fi
  # The healthcheck runs every 30s; ask the daemon directly meanwhile.
  if docker exec "$name" orcd status > /dev/null 2>&1; then break; fi
  sleep 1
done
docker exec "$name" orcd status || fail "orcd is not running"

docker exec "$name" git --version > /dev/null || fail "git is missing"
docker exec "$name" ssh -V 2> /dev/null || fail "ssh is missing"
docker exec "$name" claude --version > /dev/null || fail "Claude Code is missing"
[ "$(docker exec "$name" id -u)" = 1000 ] || fail "the container does not run as uid 1000"

token="$(docker exec "$name" orcd token create smoke 2> /dev/null)"
case "$token" in orc_*) ;; *) fail "no device token: $token" ;; esac

base="http://127.0.0.1:$port"
code() { curl -s -o /dev/null -w '%{http_code}' "$@"; }
[ "$(code "$base/healthz")" = 200 ] || fail "/healthz did not answer from outside"
[ "$(code -H "Authorization: Bearer $token" "$base/api/v1/daemon")" = 200 ] \
  || fail "the device token was refused"
[ "$(code "$base/api/v1/daemon")" = 401 ] || fail "a request without a token was let in"

home="$(curl -s -H "Authorization: Bearer $token" "$base/api/v1/daemon")"
case "$home" in *'"home":"/data"'*) ;; *) fail "ORC_HOME is not /data: $home" ;; esac

echo "smoke test passed: $(docker exec "$name" orcd version), $(docker exec "$name" claude --version)"
