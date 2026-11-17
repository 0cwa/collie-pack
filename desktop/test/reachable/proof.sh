#!/usr/bin/env bash
# Isolated HTTPS-to-provider protocol proof. No external network or real credentials.
# Run through agent-heavy: proof.sh PROVIDER_BINARY PROVIDER_CONFORMANCE_DIR NEW_SCRATCH_DIR
set -euo pipefail
provider=${1:?provider binary}; suite=${2:?provider conformance directory}; work=${3:?new scratch directory}
mkdir -m 700 "$work"
work=$(cd "$work" && pwd)
provider=$(realpath "$provider")
suite=$(realpath "$suite")
umask 077
# Ports are allocated on loopback. A bind collision must fail rather than test another process.
read -r provider_port tls_port < <(python3 - <<'PY'
import socket
sockets = [socket.socket(), socket.socket()]
for s in sockets: s.bind(('127.0.0.1', 0))
print(*(s.getsockname()[1] for s in sockets))
PY
)
provider_pid= proxy_pid=
cleanup() {
  [ -z "$proxy_pid" ] || kill "$proxy_pid" 2>/dev/null || true
  [ -z "$provider_pid" ] || kill "$provider_pid" 2>/dev/null || true
  wait 2>/dev/null || true
}
trap cleanup EXIT
openssl req -x509 -newkey rsa:2048 -nodes -days 1 -subj /CN=localhost \
  -addext subjectAltName=DNS:localhost -keyout "$work/key.pem" -out "$work/cert.pem" > /dev/null 2>&1
start_provider() {
  : > "$work/provider.log"
  WHISTLE_LISTEN="127.0.0.1:$provider_port" "$provider" > "$work/provider.log" 2>&1 & provider_pid=$!
  for _ in {1..100}; do
    kill -0 "$provider_pid" 2>/dev/null || { cat "$work/provider.log" >&2; echo 'provider exited' >&2; return 1; }
    if grep -Fxq "collie-whistle: listening on 127.0.0.1:$provider_port" "$work/provider.log" && \
       curl --silent --fail "http://127.0.0.1:$provider_port/v1/health" >/dev/null && \
       kill -0 "$provider_pid" 2>/dev/null; then return; fi
    sleep 0.1
  done
  echo 'provider did not start' >&2; return 1
}
start_provider
socat "OPENSSL-LISTEN:$tls_port,bind=127.0.0.1,reuseaddr,fork,cert=$work/cert.pem,key=$work/key.pem,verify=0" "TCP:127.0.0.1:$provider_port" & proxy_pid=$!
for _ in {1..100}; do
  if curl --silent --fail --cacert "$work/cert.pem" "https://localhost:$tls_port/v1/health" >/dev/null; then break; fi
  kill -0 "$proxy_pid" 2>/dev/null || { echo 'TLS proxy exited' >&2; exit 1; }
  sleep 0.1
done
curl --silent --show-error --fail --cacert "$work/cert.pem" "https://localhost:$tls_port/v1/health" >/dev/null
if curl --silent --fail "https://localhost:$tls_port/v1/health" >/dev/null 2>&1; then
  echo 'untrusted certificate was accepted' >&2; exit 1
fi
printf '%s\n' 'Trusted HTTPS succeeds; the untrusted certificate fails.'
SSL_CERT_FILE="$work/cert.pem" WHISTLE_FAST=1 "$suite/run.sh" "https://localhost:$tls_port"
# A provider restart drops the in-memory cache. Never report a topic or message body.
python3 - "$tls_port" "$work/cert.pem" present <<'PY'
import json, ssl, sys, urllib.request
port, cert, mode = sys.argv[1:]
ctx = ssl.create_default_context(cafile=cert)
base = 'https://localhost:' + port + '/upsyntheticrestartproof'
if mode == 'present':
    urllib.request.urlopen(urllib.request.Request(base + '?up=1', data=b'local synthetic message'), context=ctx).read()
data = urllib.request.urlopen(base + '/json?poll=1&since=all', context=ctx).read()
messages = [json.loads(line) for line in data.splitlines() if line]
assert any(m.get('event') == 'message' for m in messages), 'pre-restart cache missing'
PY
kill "$provider_pid"; wait "$provider_pid" || true; provider_pid=
start_provider
python3 - "$tls_port" "$work/cert.pem" <<'PY'
import json, ssl, sys, urllib.request
port, cert = sys.argv[1:]
ctx = ssl.create_default_context(cafile=cert)
url = 'https://localhost:' + port + '/upsyntheticrestartproof/json?poll=1&since=all'
data = urllib.request.urlopen(url, context=ctx).read()
assert not any(json.loads(line).get('event') == 'message' for line in data.splitlines() if line), 'cache survived restart unexpectedly'
print('Provider restart discarded the synthetic cached message.')
PY
