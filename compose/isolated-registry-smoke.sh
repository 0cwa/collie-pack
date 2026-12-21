#!/bin/sh
# Run only in CI or an explicitly opted-in disposable environment.
set -eu
[ "${GITHUB_ACTIONS:-}" = true ] || [ "${COLLIE_PACK_ALLOW_ISOLATED_SMOKE:-}" = 1 ] || { echo "isolated smoke requires CI or explicit disposable environment opt-in" >&2; exit 1; }
export IMAGE_REGISTRY=127.0.0.1:5000 IMAGE_PULL_POLICY=always
TMP_DIR=""
TMP_ENV=""
EMPTY_ROOT=""
EMPTY_RUNROOT=""
REGISTRY_NAME=""
COMPOSE_PROJECT_STACK=""
COMPOSE_PROJECT_HEADLESS=""
registry_started=0
stack_started=0
headless_started=0
tags_owned=0
images='colliesocket:f58a2a8421d2 whistle:aa672a84b0d1 barkup:e43686c2f6a8 caddy:2.10 tuns:1 headless:0.3.0'
base() { docker compose -p "$COMPOSE_PROJECT_STACK" -f compose/compose.yml --env-file "$TMP_ENV" --profile provider --profile barkup "$@"; }
headless() { docker compose -p "$COMPOSE_PROJECT_HEADLESS" -f compose/compose.headless.yml --env-file "$TMP_ENV" "$@"; }
cleanup() {
  if [ "$stack_started" = 1 ]; then base down -v --remove-orphans || true; fi
  if [ "$headless_started" = 1 ]; then headless down -v --remove-orphans || true; fi
  if [ "$registry_started" = 1 ]; then docker rm -f "$REGISTRY_NAME" || true; fi
  if [ "$tags_owned" = 1 ]; then
    for image in $images; do docker rmi "$IMAGE_REGISTRY/collie-pack-$image" || true; done
  fi
  if [ -n "$EMPTY_ROOT" ] && [ -d "$EMPTY_ROOT" ]; then sudo rm -rf "$EMPTY_ROOT" || true; fi
  if [ -n "$EMPTY_RUNROOT" ] && [ -d "$EMPTY_RUNROOT" ]; then sudo rm -rf "$EMPTY_RUNROOT" || true; fi
  if [ -n "$TMP_DIR" ]; then rm -rf "$TMP_DIR"; fi
}
trap cleanup EXIT
RUN_ID="$$-$(openssl rand -hex 6)"
COMPOSE_PROJECT_STACK="collie-pack-smoke-$RUN_ID"
COMPOSE_PROJECT_HEADLESS="collie-pack-headless-smoke-$RUN_ID"
REGISTRY_NAME="collie-pack-smoke-reg-$RUN_ID"
TMP_DIR=$(mktemp -d "${RUNNER_TEMP:-${TMPDIR:-/var/tmp}}/collie-pack-smoke-$RUN_ID.XXXXXX")
TMP_ENV="$TMP_DIR/env"
EMPTY_ROOT="$TMP_DIR/storage"
EMPTY_RUNROOT="$TMP_DIR/runroot"
WHISTLE_TOKEN=$(openssl rand -hex 32)
BARKUP_TOKEN=$(openssl rand -hex 32)
umask 077
printf 'IMAGE_REGISTRY=%s\nIMAGE_PULL_POLICY=always\nWHISTLE_TOKEN=%s\nBARKUP_TOKEN=%s\n' "$IMAGE_REGISTRY" "$WHISTLE_TOKEN" "$BARKUP_TOKEN" > "$TMP_ENV"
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
command -v podman >/dev/null
test ! -e "$EMPTY_ROOT"
test ! -e "$EMPTY_RUNROOT"
for image in $images; do
  sudo podman --root "$EMPTY_ROOT" --runroot "$EMPTY_RUNROOT" pull --tls-verify=false "$IMAGE_REGISTRY/collie-pack-$image"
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
base exec -T colliesocket curl --max-time 5 -fsS http://127.0.0.1:18021/readyz >/dev/null
base exec -T barkup /collie-barkup healthcheck
test "$(curl --max-time 5 -s -o /dev/null -w '%{http_code}' http://127.0.0.1:18082/health)" = 200
for service in colliesocket whistle barkup; do test "$(docker inspect -f '{{.State.Running}}' "$(base ps -q "$service")")" = true; done
for n in $(seq 1 30); do
  if base exec -T colliesocket curl --max-time 5 -fsS http://whistle:8080/v1/health >/dev/null; then break; fi
  sleep 1
done
base exec -T colliesocket curl --max-time 5 -fsS http://whistle:8080/v1/health >/dev/null
for expected in '403:' '401:wrong' '200:correct'; do
  code=${expected%%:*}; mode=${expected#*:}; token=''
  case "$mode" in wrong) token=wrong;; correct) token=$WHISTLE_TOKEN;; esac
  if [ -z "$token" ]; then actual=$(base exec -T colliesocket curl --max-time 5 -s -o /dev/null -w '%{http_code}' 'http://whistle:8080/smoke/json?poll=1');
  else actual=$(base exec -T colliesocket curl --max-time 5 -s -o /dev/null -w '%{http_code}' -H "Authorization: Bearer $token" 'http://whistle:8080/smoke/json?poll=1'); fi
  test "$actual" = "$code"
done
docker run --rm "$IMAGE_REGISTRY/collie-pack-caddy:2.10" caddy version
docker run --rm -e PUSH_HOSTNAME=push.example.test -v "$PWD/compose/Caddyfile:/etc/caddy/Caddyfile:ro" "$IMAGE_REGISTRY/collie-pack-caddy:2.10" caddy validate --config /etc/caddy/Caddyfile
docker run --rm --entrypoint ssh "$IMAGE_REGISTRY/collie-pack-tuns:1" -V
if docker run --rm "$IMAGE_REGISTRY/collie-pack-tuns:1"; then echo "tuns accepted missing key" >&2; exit 1; fi
base down -v
headless_started=1
headless up -d --no-build
docker inspect "$(headless ps -q pack-headless)" | jq -e '(.[0].HostConfig.PortBindings // {}) | length == 0' >/dev/null
for n in $(seq 1 30); do
  if headless exec -T pack-headless collie-pack-headless status --json | jq -e '.supervisor_pid == 1 and .colliesocket.state == "not-enrolled" and .whistle.state == "stopped"' >/dev/null; then ready=1; break; fi
  sleep 1
done
test "${ready:-0}" = 1
logs=$(headless logs 2>&1)
if printf '%s\n' "$logs" | grep -Fq 'Session token:'; then exit 1; fi
headless down -v
