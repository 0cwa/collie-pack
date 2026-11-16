#!/bin/bash
# Wake demo through stock ntfy: CollieSocket -> ntfy 2.37.2 -> ntfy Android -> Collie IM on an emulator.
# Pack PR #7 records the demo result and scope. Needs the emulator booted with ntfy Android and the Collie IM apk plus its
# instrumentation apk installed (see NtfyRealChainTest.kt), and the ntfy server running on 127.0.0.1:$NTFY_PORT.
# Run it with: agent-heavy -- ./run.sh   (it touches only the emulator $SERIAL and the ports below)
set -euo pipefail
: "${W:?scratch work dir, e.g. ~/agent-scratch/collie-pack/issue-5}"
: "${SOCKET_BIN:?path to the built mollysocket binary (CollieSocket)}"
SERIAL=${SERIAL:-emulator-5560}; NTFY_PORT=${NTFY_PORT:-13587}
NTFY_APP=io.heckel.ntfy.debug; PKG=im.collie.app
RUNNER=$PKG.test/org.thoughtcrime.securesms.testing.SignalTestRunner
DEV=/sdcard/Android/data/$PKG/files/
OUT=$W/run; rm -rf "$OUT"; mkdir -p "$OUT/state"; chmod 700 "$OUT" "$OUT/state"
ADB() { adb -s "$SERIAL" "$@"; }

# The emulator reaches the host as 10.0.2.2. CollieSocket posts to the endpoint host exactly as registered, so it
# runs in a private network namespace where 10.0.2.2:$NTFY_PORT is a bridge to the host's ntfy over a unix socket.
socat UNIX-LISTEN:"$OUT/ntfy.sock",fork TCP:127.0.0.1:"$NTFY_PORT" & BRIDGE=$!
trap 'kill $BRIDGE $INSTR 2>/dev/null || true' EXIT

ADB shell am force-stop im.collie.app; ADB shell "rm -f ${DEV}ready.txt ${DEV}stop.txt ${DEV}state.txt ${DEV}colliesocket-enrollment.json"
ADB logcat -c
ADB shell am instrument -w -r -e class im.molly.unifiedpush.receiver.NtfyRealChainTest \
  -e distributor "$NTFY_APP" "$RUNNER" > "$OUT/instrument.log" 2>&1 & INSTR=$!
for _ in $(seq 120); do ADB shell cat ${DEV}ready.txt 2>/dev/null | grep -q ready && break; sleep 2; done
ADB pull ${DEV}colliesocket-enrollment.json "$OUT/enrollment.json" >/dev/null; chmod 600 "$OUT/enrollment.json"
ENDPOINT=$(python3 -I -c 'import json,sys;print(json.load(open(sys.argv[1]))["subscription"]["endpoint"])' "$OUT/enrollment.json")
ACCOUNT=$(python3 -I -c 'import json,sys;print(json.load(open(sys.argv[1]))["account_id"])' "$OUT/enrollment.json")
TOPIC=$(echo "$ENDPOINT" | sed 's#.*/\(up[^/?]*\).*#\1#')
echo "registered endpoint (from the real ntfy registration): ${ENDPOINT%/*}/<topic>?up=1 topic=$TOPIC"

cat > "$OUT/config.toml" <<CFG
db = "$OUT/state/mollysocket.db"
host = "127.0.0.1"
port = 8030
ready_port = 8031
webserver = false
push_only = true
signal_env = "Staging"
allowed_uuids = ["*"]
allowed_endpoints = ["http://10.0.2.2:$NTFY_PORT"]
legacy_wake_until = 0
CFG
chmod 600 "$OUT/config.toml"

# Everything CollieSocket does runs inside the namespace.
unshare -rn bash -c '
  set -euo pipefail
  ip addr add 10.0.2.2/32 dev lo; ip link set lo up
  socat TCP-LISTEN:'$NTFY_PORT',bind=10.0.2.2,fork,reuseaddr UNIX-CONNECT:'"$OUT"'/ntfy.sock & B=$!
  trap "kill $B" EXIT
  export RUST_LOG=${RUST_LOG:-mollysocket=debug}; unset ROCKET_ADDRESS
  cd '"$OUT"'; M() { '"$SOCKET_BIN"' -c config.toml "$@"; }
  M migrate; M enrollment import --file enrollment.json
  M push test '"$ACCOUNT"' | tee queued.json; M push drain --once
' > "$OUT/colliesocket.log" 2>&1
cat "$OUT/colliesocket.log"

sleep 6
echo "--- ntfy: the stored message (encoding and decoded length)"
curl -s "http://127.0.0.1:$NTFY_PORT/$TOPIC/json?poll=1&since=all" | tee "$OUT/ntfy-poll.json" |
  python3 -I -c 'import sys,json,base64
for l in sys.stdin:
    m=json.loads(l); print({"id":m["id"],"time":m["time"],"event":m["event"],"encoding":m.get("encoding"),"decoded_bytes":len(base64.b64decode(m["message"])) if m.get("encoding")=="base64" else len(m["message"].encode())})'
echo "--- app state after the valid push"; ADB shell cat ${DEV}state.txt | tee "$OUT/state-valid.txt"

echo "--- tamper: flip one ciphertext byte of the stored message and post it to the same topic"
python3 -I - "$OUT/ntfy-poll.json" "$OUT/tampered.bin" <<'PY'
import sys,json,base64
m=[json.loads(l) for l in open(sys.argv[1])][-1]
b=bytearray(base64.b64decode(m["message"])); b[200]^=1
open(sys.argv[2],"wb").write(b); print("tampered", len(b), "bytes")
PY
curl -s -X POST --data-binary @"$OUT/tampered.bin" -H 'Content-Type: application/octet-stream' -o /dev/null -w 'ntfy answered %{http_code}\n' "http://127.0.0.1:$NTFY_PORT/$TOPIC?up=1"
sleep 6
echo "--- replay: the identical valid body again"
python3 -I - "$OUT/ntfy-poll.json" "$OUT/replay.bin" <<'PY'
import sys,json,base64
m=[json.loads(l) for l in open(sys.argv[1])][0]
open(sys.argv[2],"wb").write(base64.b64decode(m["message"]))
PY
curl -s -X POST --data-binary @"$OUT/replay.bin" -H 'Content-Type: application/octet-stream' -o /dev/null -w 'ntfy answered %{http_code}\n' "http://127.0.0.1:$NTFY_PORT/$TOPIC?up=1"
sleep 6
echo "--- app state after tamper and replay"; ADB shell cat ${DEV}state.txt | tee "$OUT/state-after.txt"
ADB logcat -d | grep -E "NtfyUpBroadcastRecv: Adding subscription|Received notification|UnifiedPush: Could not decrypt|UnifiedPushReceiver" | sed -E "s/(message=.{12}).*/\\1.../; s/(mutedUntil=).*/\\1.../" > "$OUT/logcat-filtered.txt" || true
ADB shell touch ${DEV}stop.txt
echo "--- app log"; cat "$OUT/logcat-filtered.txt"
