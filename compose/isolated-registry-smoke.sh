#!/bin/sh
# Run only in CI or an explicitly opted-in disposable environment.
set -eu
[ "${GITHUB_ACTIONS:-}" = true ] || [ "${COLLIE_PACK_ALLOW_ISOLATED_SMOKE:-}" = 1 ] || { echo "isolated smoke requires CI or explicit disposable environment opt-in" >&2; exit 1; }
for cmd in docker podman curl jq openssl; do
  command -v "$cmd" >/dev/null || { echo "missing required command: $cmd" >&2; exit 1; }
done
docker compose version >/dev/null
REPO_ROOT=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
cd "$REPO_ROOT"
export IMAGE_REGISTRY=127.0.0.1:5000 IMAGE_PULL_POLICY=always
TMP_DIR=""
TMP_ENV=""
PODMAN_BASE=""
EMPTY_ROOT=""
PODMAN_RUNROOT=""
REGISTRY_NAME=""
COMPOSE_PROJECT_STACK=""
COMPOSE_PROJECT_HEADLESS=""
registry_started=0
stack_started=0
headless_started=0
tags_owned=0
images='colliesocket:2f5a4afec798 whistle:50367c56edce barkup:5a8fc53fa070 caddy:2.10 tuns:1 headless:0.6.0'
base() { docker compose -p "$COMPOSE_PROJECT_STACK" -f compose/compose.yml --env-file "$TMP_ENV" --profile caddy --profile barkup "$@"; }
headless() { docker compose -p "$COMPOSE_PROJECT_HEADLESS" -f compose/compose.headless.yml --env-file "$TMP_ENV" "$@"; }
run_podman() {
  if [ "${GITHUB_ACTIONS:-}" = true ]; then
    sudo -n podman "$@"
  else
    podman "$@"
  fi
}
cleanup() {
  if [ "$stack_started" = 1 ]; then base down -v --remove-orphans || true; fi
  if [ "$headless_started" = 1 ]; then headless down -v --remove-orphans || true; fi
  if [ "$registry_started" = 1 ] || [ -n "$REGISTRY_NAME" ]; then docker rm -f "$REGISTRY_NAME" >/dev/null 2>&1 || true; fi
  if [ "$tags_owned" = 1 ]; then
    for image in $images; do docker rmi "$IMAGE_REGISTRY/collie-pack-$image" || true; done
  fi
  if [ -n "$PODMAN_BASE" ] && [ -e "$PODMAN_BASE" ]; then
    if [ "${GITHUB_ACTIONS:-}" = true ]; then
      sudo -n rm -rf "$PODMAN_BASE" || true
    else
      podman unshare rm -rf "$PODMAN_BASE" 2>/dev/null || rm -rf "$PODMAN_BASE" 2>/dev/null || true
    fi
  fi
  if [ -n "$TMP_DIR" ] && [ -e "$TMP_DIR" ]; then rm -rf "$TMP_DIR" || true; fi
}
trap cleanup EXIT
podman_parent=${RUNNER_TEMP:-/tmp}
podman_parent=${podman_parent%/}
if [ -z "$podman_parent" ] || [ ! -d "$podman_parent" ] || [ "$(( ${#podman_parent} + 12 ))" -gt 45 ]; then
  podman_parent=/tmp
fi
PODMAN_BASE=$(mktemp -d "$podman_parent/cp-XXXXXX")
EMPTY_ROOT="$PODMAN_BASE/s"
PODMAN_RUNROOT="$PODMAN_BASE/r"
[ "${#PODMAN_RUNROOT}" -le 45 ] || { echo "Podman runroot too long: $PODMAN_RUNROOT" >&2; exit 1; }
RUN_ID="$$-$(openssl rand -hex 6)"
COMPOSE_PROJECT_STACK="collie-pack-smoke-$RUN_ID"
COMPOSE_PROJECT_HEADLESS="collie-pack-headless-smoke-$RUN_ID"
REGISTRY_NAME="collie-pack-smoke-reg-$RUN_ID"
TMP_DIR=$(mktemp -d "${RUNNER_TEMP:-${TMPDIR:-/var/tmp}}/collie-pack-smoke-$RUN_ID.XXXXXX")
TMP_ENV="$TMP_DIR/env"
WHISTLE_TOKEN=$(openssl rand -hex 32)
BARKUP_TOKEN=$(openssl rand -hex 32)
umask 077
printf 'IMAGE_REGISTRY=%s\nIMAGE_PULL_POLICY=always\nWHISTLE_TOKEN=%s\nBARKUP_TOKEN=%s\nPUSH_HOSTNAME=http://push.example.test\nHTTP_PORT=18080\nHTTPS_PORT=18443\n' "$IMAGE_REGISTRY" "$WHISTLE_TOKEN" "$BARKUP_TOKEN" > "$TMP_ENV"
test ! -e "$EMPTY_ROOT"
test ! -e "$PODMAN_RUNROOT"
existing_images=$(run_podman --root "$EMPTY_ROOT" --runroot "$PODMAN_RUNROOT" images -q)
test -z "$existing_images" || { echo "isolated Podman store is not empty" >&2; exit 1; }
docker run -d --name "$REGISTRY_NAME" -p 127.0.0.1:5000:5000 registry:2
registry_started=1
for n in $(seq 1 30); do curl --max-time 5 -fsS http://127.0.0.1:5000/v2/ >/dev/null && break; sleep 1; done
curl --max-time 5 -fsS http://127.0.0.1:5000/v2/ >/dev/null
for image in $images; do
  if docker image inspect "$IMAGE_REGISTRY/collie-pack-$image" >/dev/null 2>&1; then
    echo "refusing to overwrite existing image tag: $IMAGE_REGISTRY/collie-pack-$image" >&2; exit 1
  fi
done
tags_owned=1
# No-cache builds fetch upstream base images; the pull proof covers Collie Pack images.
docker compose -p "$COMPOSE_PROJECT_STACK" -f compose/compose.yml --env-file "$TMP_ENV" --profile provider --profile barkup --profile caddy --profile tuns build --no-cache
headless build --no-cache
for image in $images; do docker push "$IMAGE_REGISTRY/collie-pack-$image"; done
existing_images=$(run_podman --root "$EMPTY_ROOT" --runroot "$PODMAN_RUNROOT" images -q)
test -z "$existing_images" || { echo "isolated Podman store is not empty" >&2; exit 1; }
for image in $images; do
  run_podman --root "$EMPTY_ROOT" --runroot "$PODMAN_RUNROOT" pull --tls-verify=false "$IMAGE_REGISTRY/collie-pack-$image"
done
for image in $images; do docker rmi "$IMAGE_REGISTRY/collie-pack-$image"; done
docker compose -p "$COMPOSE_PROJECT_STACK" -f compose/compose.yml --env-file "$TMP_ENV" --profile provider --profile barkup --profile caddy --profile tuns pull colliesocket whistle barkup caddy tuns
headless pull
stack_started=1
base up -d --no-build
for n in $(seq 1 60); do
  if base exec -T colliesocket curl --max-time 5 -fsS http://127.0.0.1:18021/readyz >/dev/null && base exec -T barkup /collie-barkup healthcheck; then break; fi
  sleep 1
done
base exec -T colliesocket curl --max-time 5 -fsS http://127.0.0.1:18021/readyz >/dev/null || { base logs colliesocket >&2 || true; exit 1; }
base exec -T barkup /collie-barkup healthcheck || { base logs barkup >&2 || true; exit 1; }
test "$(curl --max-time 5 -s -o /dev/null -w '%{http_code}' http://127.0.0.1:18082/health)" = 200
for service in colliesocket whistle caddy barkup; do test "$(docker inspect -f '{{.State.Running}}' "$(base ps -q "$service")")" = true; done
for n in $(seq 1 30); do
  if base exec -T colliesocket curl --max-time 5 -fsS http://whistle:8080/v1/health >/dev/null; then break; fi
  sleep 1
done
base exec -T colliesocket curl --max-time 5 -fsS http://whistle:8080/v1/health >/dev/null || { base logs whistle >&2 || true; exit 1; }
for expected in '403:' '401:wrong' '200:correct'; do
  code=${expected%%:*}; mode=${expected#*:}; token=''
  case "$mode" in wrong) token=wrong;; correct) token=$WHISTLE_TOKEN;; esac
  if [ -z "$token" ]; then actual=$(base exec -T colliesocket curl --max-time 5 -s -o /dev/null -w '%{http_code}' 'http://whistle:8080/smoke/json?poll=1');
  else actual=$(base exec -T colliesocket curl --max-time 5 -s -o /dev/null -w '%{http_code}' -H "Authorization: Bearer $token" 'http://whistle:8080/smoke/json?poll=1'); fi
  test "$actual" = "$code"
done
caddy_cid=$(base ps -q caddy)
test -n "$caddy_cid"
CADDY_URL=http://127.0.0.1:18080 \
PUSH_HOSTNAME=push.example.test \
WHISTLE_TOKEN="$WHISTLE_TOKEN" \
CADDY_CONTAINER="$caddy_cid" \
  sh compose/verify-caddy-whistle-sse.sh || { base logs colliesocket whistle >&2 || true; echo "caddy logs suppressed on smoke failure" >&2; exit 1; }
docker run --rm --read-only --tmpfs /tmp:rw,noexec,nosuid,nodev --cap-drop=ALL --security-opt=no-new-privileges:true "$IMAGE_REGISTRY/collie-pack-caddy:2.10" caddy version
docker run --rm --read-only --tmpfs /tmp:rw,noexec,nosuid,nodev --cap-drop=ALL --security-opt=no-new-privileges:true -e PUSH_HOSTNAME=push.example.test -v "$PWD/compose/Caddyfile:/etc/caddy/Caddyfile:ro" "$IMAGE_REGISTRY/collie-pack-caddy:2.10" caddy validate --config /etc/caddy/Caddyfile
docker run --rm --entrypoint ssh "$IMAGE_REGISTRY/collie-pack-tuns:1" -V
if docker run --rm "$IMAGE_REGISTRY/collie-pack-tuns:1"; then echo "tuns accepted missing key" >&2; exit 1; fi
base down -v
stack_started=0
headless_started=1
headless up -d --no-build
headless_cid=$(headless ps -q pack-headless)
test -n "$headless_cid"
docker inspect "$headless_cid" | jq -e '(.[0].HostConfig.PortBindings // {}) | length == 0' >/dev/null
ready=0
for n in $(seq 1 30); do
  logs=$(headless logs 2>&1)
  if printf '%s\n' "$logs" | grep -Fq 'Session token:'; then
    echo "unexpected Session token in pack-headless logs" >&2
    exit 1
  fi
  if headless exec -T pack-headless collie-pack-headless status --json | jq -e '.supervisor_pid == 1 and .colliesocket.state == "not-enrolled" and .whistle.state == "stopped"' >/dev/null; then
    ready=1
    break
  fi
  sleep 1
done
if [ "$ready" != 1 ]; then
  headless logs >&2 || true
  echo "pack-headless did not become ready" >&2
  exit 1
fi
headless exec -T pack-headless /usr/local/lib/collie-pack/bin/cloudflared --version
test "$(headless exec -T pack-headless collie-pack-headless healthcheck)" = ok
headless exec -T pack-headless collie-pack-headless status >/dev/null
logs=$(headless logs 2>&1)
if printf '%s\n' "$logs" | grep -Fq 'Session token:'; then
  echo "unexpected Session token in pack-headless logs" >&2
  exit 1
fi
headless down -v
headless_started=0
