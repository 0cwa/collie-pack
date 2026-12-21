#!/bin/sh
# Run only on an isolated CI runner: the image and builder cleanup is global.
set -eu
export IMAGE_REGISTRY=127.0.0.1:5000 IMAGE_PULL_POLICY=always
TMP_ENV="$RUNNER_TEMP/collie-pack-smoke.env"
WHISTLE_TOKEN=$(openssl rand -hex 32)
BARKUP_TOKEN=$(openssl rand -hex 32)
umask 077
printf 'IMAGE_REGISTRY=%s\nIMAGE_PULL_POLICY=always\nWHISTLE_TOKEN=%s\nBARKUP_TOKEN=%s\n' "$IMAGE_REGISTRY" "$WHISTLE_TOKEN" "$BARKUP_TOKEN" > "$TMP_ENV"
base() { docker compose -f compose/compose.yml --env-file "$TMP_ENV" --profile provider --profile barkup "$@"; }
headless() { docker compose -f compose/compose.headless.yml --env-file "$TMP_ENV" "$@"; }
cleanup() {
  base down -v --remove-orphans || true
  headless down -v --remove-orphans || true
  docker rm -f collie-pack-test-registry || true
  sudo rm -rf "$RUNNER_TEMP/empty-storage" "$RUNNER_TEMP/empty-runroot"
  rm -f "$TMP_ENV"
}
trap cleanup EXIT
docker run -d --name collie-pack-test-registry -p 127.0.0.1:5000:5000 registry:2
for n in $(seq 1 30); do curl -fsS http://127.0.0.1:5000/v2/ >/dev/null && break; sleep 1; done
curl -fsS http://127.0.0.1:5000/v2/ >/dev/null
docker compose -f compose/compose.yml --env-file "$TMP_ENV" --profile provider --profile barkup --profile caddy --profile tuns build
headless build
images='colliesocket:f58a2a8421d2 whistle:aa672a84b0d1 barkup:e43686c2f6a8 caddy:2.10 tuns:1 headless:0.3.0'
for image in $images; do docker push "$IMAGE_REGISTRY/collie-pack-$image"; done
for image in $images; do docker rmi "$IMAGE_REGISTRY/collie-pack-$image"; done
docker builder prune -af
test "$(docker images --format '{{.Repository}}' | grep -c 'collie-pack' || true)" = 0
command -v podman >/dev/null
test ! -e "$RUNNER_TEMP/empty-storage"
test ! -e "$RUNNER_TEMP/empty-runroot"
for image in $images; do
  sudo podman --root "$RUNNER_TEMP/empty-storage" --runroot "$RUNNER_TEMP/empty-runroot" pull --tls-verify=false "$IMAGE_REGISTRY/collie-pack-$image"
done
docker compose -f compose/compose.yml --env-file "$TMP_ENV" --profile provider --profile barkup --profile caddy --profile tuns pull colliesocket whistle barkup caddy tuns
headless pull
base up -d --no-build
for n in $(seq 1 60); do
  if base exec -T colliesocket curl -fsS http://127.0.0.1:18021/readyz >/dev/null && base exec -T barkup /collie-barkup healthcheck; then break; fi
  sleep 1
done
base exec -T colliesocket curl -fsS http://127.0.0.1:18021/readyz >/dev/null
base exec -T barkup /collie-barkup healthcheck
curl -fsS http://127.0.0.1:18082/ >/dev/null || test "$(curl -s -o /dev/null -w '%{http_code}' http://127.0.0.1:18082/)" != 000
for service in colliesocket whistle barkup; do test "$(docker inspect -f '{{.State.Running}}' "$(base ps -q "$service")")" = true; done
for n in $(seq 1 30); do
  if base exec -T colliesocket curl -fsS http://whistle:8080/v1/health >/dev/null; then break; fi
  sleep 1
done
base exec -T colliesocket curl -fsS http://whistle:8080/v1/health >/dev/null
for expected in '403:' '401:wrong' '200:correct'; do
  code=${expected%%:*}; mode=${expected#*:}; token=''
  case "$mode" in wrong) token=wrong;; correct) token=$WHISTLE_TOKEN;; esac
  if [ -z "$token" ]; then actual=$(base exec -T colliesocket curl -s -o /dev/null -w '%{http_code}' 'http://whistle:8080/smoke/json?poll=1');
  else actual=$(base exec -T colliesocket curl -s -o /dev/null -w '%{http_code}' -H "Authorization: Bearer $token" 'http://whistle:8080/smoke/json?poll=1'); fi
  test "$actual" = "$code"
done
docker run --rm "$IMAGE_REGISTRY/collie-pack-caddy:2.10" caddy version
docker run --rm --entrypoint ssh "$IMAGE_REGISTRY/collie-pack-tuns:1" -V
base down -v
headless up -d --no-build
docker inspect "$(headless ps -q pack-headless)" | jq -e '(.[0].HostConfig.PortBindings // {}) | length == 0' >/dev/null
for n in $(seq 1 30); do
  if headless exec -T pack-headless collie-pack-headless status --json | jq -e '.supervisor_pid == 1 and (.colliesocket | type == "object") and (.whistle | type == "object")' >/dev/null; then ready=1; break; fi
  sleep 1
done
test "${ready:-0}" = 1
if headless logs 2>&1 | grep -Fq 'Session token:'; then exit 1; fi
headless down -v
