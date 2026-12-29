#!/bin/sh
# Verify the caddy -> whistle reverse-proxy path: health, UnifiedPush discovery,
# subscriber auth (403/401/200), live unbuffered SSE streaming, and no secret logging.
#
# Required env:
#   CADDY_URL       Base URL to reach Caddy (e.g. http://127.0.0.1:18080)
#   PUSH_HOSTNAME   Host header matching Caddy's site block (e.g. push.example.test)
#   WHISTLE_TOKEN   Subscriber bearer token configured on Whistle
#   CADDY_CONTAINER Docker container ID or name to inspect for leaked secrets/topics
set -eu

: "${CADDY_URL:?CADDY_URL is required}"
: "${PUSH_HOSTNAME:?PUSH_HOSTNAME is required}"
: "${WHISTLE_TOKEN:?WHISTLE_TOKEN is required}"
: "${CADDY_CONTAINER:?CADDY_CONTAINER is required}"

CADDY_URL=${CADDY_URL%/}
TMP_DIR=$(mktemp -d "${RUNNER_TEMP:-${TMPDIR:-/tmp}}/collie-pack-sse-smoke.XXXXXX")
SSE_PID=""
cleanup() {
  if [ -n "$SSE_PID" ]; then
    kill "$SSE_PID" 2>/dev/null || true
    wait "$SSE_PID" 2>/dev/null || true
  fi
  rm -rf "$TMP_DIR" || true
}
trap cleanup EXIT

# 1. Wait for Caddy -> Whistle health endpoint.
health_ok=0
for _ in $(seq 1 30); do
  body=$(curl --max-time 5 -fsS -H "Host: $PUSH_HOSTNAME" "$CADDY_URL/v1/health" 2>/dev/null || true)
  if printf '%s' "$body" | grep -Eq '"healthy"[[:space:]]*:[[:space:]]*true'; then
    health_ok=1
    break
  fi
  sleep 1
done
if [ "$health_ok" != 1 ]; then
  echo "caddy -> whistle /v1/health did not become healthy at $CADDY_URL" >&2
  exit 1
fi

TOPIC="sse-smoke-$$-$(date +%s)"
PAYLOAD="caddy-whistle-sse-payload-$$"

# 2. Verify UnifiedPush discovery through Caddy (anonymous GET /<topic>?up=1).
discovery=$(curl --max-time 5 -fsS -H "Host: $PUSH_HOSTNAME" "$CADDY_URL/$TOPIC?up=1")
if ! printf '%s' "$discovery" | grep -Eq '"unifiedpush"[[:space:]]*:[[:space:]]*\{[[:space:]]*"version"[[:space:]]*:[[:space:]]*1[[:space:]]*\}'; then
  echo "unexpected UnifiedPush discovery response through Caddy: $discovery" >&2
  exit 1
fi

# 3. Verify subscriber auth enforcement through Caddy on /<topic>/sse.
code_anon=$(curl --max-time 5 -s -o /dev/null -w '%{http_code}' \
  -H "Host: $PUSH_HOSTNAME" -H 'Accept: text/event-stream' \
  "$CADDY_URL/$TOPIC/sse?poll=1")
if [ "$code_anon" != 403 ]; then
  echo "expected HTTP 403 for unauthenticated SSE through Caddy, got $code_anon" >&2
  exit 1
fi

code_wrong=$(curl --max-time 5 -s -o /dev/null -w '%{http_code}' \
  -H "Host: $PUSH_HOSTNAME" -H 'Authorization: Bearer wrong-token' -H 'Accept: text/event-stream' \
  "$CADDY_URL/$TOPIC/sse?poll=1")
if [ "$code_wrong" != 401 ]; then
  echo "expected HTTP 401 for wrong-token SSE through Caddy, got $code_wrong" >&2
  exit 1
fi

poll_headers="$TMP_DIR/poll.headers"
code_ok=$(curl --max-time 5 -s -D "$poll_headers" -o /dev/null -w '%{http_code}' \
  -H "Host: $PUSH_HOSTNAME" -H "Authorization: Bearer $WHISTLE_TOKEN" -H 'Accept: text/event-stream' \
  "$CADDY_URL/$TOPIC/sse?poll=1")
if [ "$code_ok" != 200 ]; then
  echo "expected HTTP 200 for authenticated SSE poll through Caddy, got $code_ok" >&2
  exit 1
fi
if ! grep -Eiq '^content-type:[[:space:]]*text/event-stream' "$poll_headers"; then
  echo "missing text/event-stream Content-Type on SSE poll through Caddy:" >&2
  cat "$poll_headers" >&2
  exit 1
fi

# 4. Verify live unbuffered SSE streaming delivery through Caddy -> Whistle.
sse_headers="$TMP_DIR/sse.headers"
sse_out="$TMP_DIR/sse.out"
: > "$sse_headers"
: > "$sse_out"

curl -sS -N --max-time 15 \
  -D "$sse_headers" \
  -H "Host: $PUSH_HOSTNAME" \
  -H "Authorization: Bearer $WHISTLE_TOKEN" \
  -H 'Accept: text/event-stream' \
  "$CADDY_URL/$TOPIC/sse" > "$sse_out" 2>"$TMP_DIR/sse.err" &
SSE_PID=$!

# Confirm Caddy flushes the initial `event: open` frame immediately while the stream stays open.
opened=0
for _ in $(seq 1 50); do
  if grep -Fq 'event: open' "$sse_out"; then
    opened=1
    break
  fi
  if ! kill -0 "$SSE_PID" 2>/dev/null; then
    break
  fi
  sleep 0.1
done
if [ "$opened" != 1 ]; then
  echo "SSE stream through Caddy did not receive flushed 'event: open'" >&2
  cat "$sse_headers" "$sse_out" "$TMP_DIR/sse.err" >&2 || true
  exit 1
fi
if ! grep -Eiq '^content-type:[[:space:]]*text/event-stream' "$sse_headers"; then
  echo "missing text/event-stream Content-Type on live SSE stream through Caddy:" >&2
  cat "$sse_headers" >&2
  exit 1
fi

# Publish a UnifiedPush message through Caddy while the SSE connection is live.
pub_code=$(curl --max-time 5 -s -o "$TMP_DIR/pub.out" -w '%{http_code}' \
  -X POST \
  -H "Host: $PUSH_HOSTNAME" \
  --data-binary "$PAYLOAD" \
  "$CADDY_URL/$TOPIC?up=1")
if [ "$pub_code" != 200 ]; then
  echo "expected HTTP 200 publishing through Caddy, got $pub_code" >&2
  cat "$TMP_DIR/pub.out" >&2 || true
  exit 1
fi

# Confirm the published message arrives live over the still-open SSE stream.
delivered=0
for _ in $(seq 1 50); do
  if grep -Fq -e "$PAYLOAD" -- "$sse_out" && grep -Fq '"event":"message"' "$sse_out"; then
    delivered=1
    break
  fi
  if ! kill -0 "$SSE_PID" 2>/dev/null; then
    break
  fi
  sleep 0.1
done
if [ "$delivered" != 1 ]; then
  echo "SSE stream through Caddy did not receive live published message" >&2
  cat "$sse_out" "$TMP_DIR/sse.err" >&2 || true
  exit 1
fi

# Stop the live stream cleanly.
kill "$SSE_PID" 2>/dev/null || true
wait "$SSE_PID" 2>/dev/null || true
SSE_PID=""

# 5. Confirm Caddy container logs can be retrieved and leaked no token, topic, or payload.
caddy_logs="$TMP_DIR/caddy.logs"
if ! docker logs "$CADDY_CONTAINER" > "$caddy_logs" 2>&1; then
  echo "failed to read Caddy container logs for $CADDY_CONTAINER" >&2
  exit 1
fi
for secret in "$WHISTLE_TOKEN" "$TOPIC" "$PAYLOAD"; do
  rc=0
  grep -Fq -e "$secret" -- "$caddy_logs" 2>/dev/null || rc=$?
  case "$rc" in
    0)
      echo "Caddy container logs unexpectedly contained sensitive smoke value" >&2
      exit 1
      ;;
    1)
      ;;
    *)
      echo "failed to scan Caddy container logs (grep exit $rc)" >&2
      exit 1
      ;;
  esac
done

echo "Verified caddy -> whistle health, discovery, SSE auth (403/401/200), live SSE delivery, and log suppression."
