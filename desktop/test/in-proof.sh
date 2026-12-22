#!/bin/bash
# Runs inside the container (see proof.sh). Throwaway HOME, private session bus, virtual display, no network.
set -euo pipefail
export HOME=/fphome XDG_RUNTIME_DIR=/run/user/0 DISPLAY=:99 XDG_CURRENT_DESKTOP=stub QT_QPA_PLATFORM=offscreen
export DBUS_SESSION_BUS_ADDRESS=unix:path=/run/user/0/bus
export LIBGL_ALWAYS_SOFTWARE=1
APP=im.collie.Pack
W=/work
EV=$W/evidence.txt
DATA=$HOME/.var/app/$APP/data/collie-pack
FIX_V2=/repo/desktop/test/fixtures/enrollment-keyed-v2-legacy.json
FIX_V3=/repo/desktop/test/fixtures/enrollment-keyed-v3.json
OUR_URL=http://127.0.0.1:18080
PAIR_IP=192.168.237.2
: > "$EV"
[[ "$HOME" == /fphome && "$XDG_RUNTIME_DIR" == /run/user/0 ]] || { echo "not running in the isolated proof container" >&2; exit 2; }

say() { printf '\n== %s\n' "$*" | tee -a "$EV"; }
sh_() { echo "\$ $1" | tee -a "$EV"; bash -c "$1" 2>&1 | tee -a "$EV"; }
note() { echo "$*" | tee -a "$EV"; }
fail() { note "FAIL: $*"; exit 1; }
mgmt() { gdbus call --session -d org.unifiedpush.Distributor.kde -o /Management -m org.kde.kunifiedpush.Management."$1" "${@:2}"; }
shot() { import -display "$DISPLAY" -window root "$W/shot-$1.png"; note "screenshot $W/shot-$1.png"; }
waitfor() { local n=$1; shift; for _ in $(seq 1 "$n"); do "$@" >/dev/null 2>&1 && return 0; sleep 1; done; return 1; }
click() { xdotool mousemove --sync "$1" "$2" click 1; sleep 1; }
focus_from_top() {
  xdotool windowfocus "$WID"
  xdotool key --clearmodifiers ctrl+Home
  click 24 25
}
open_view() { # open_view <nth view>: "Find Pack logs" in the header comes before the navigation links.
  focus_from_top
  for _ in $(seq 0 "$1"); do xdotool key --clearmodifiers Tab; done
  xdotool key --clearmodifiers Return
  sleep 1
}
open_provider_action() { open_view 4; xdotool key --clearmodifiers Tab Return; sleep 1; }
winpid() { pgrep -f '^collie-pack$' | head -1 || true; }  # window process; supervisor runs as "collie-pack daemon"
provider_is() { mgmt pushProviderConfiguration Ntfy 2>/dev/null | grep -Fq "$1"; }
connector_ready() { gdbus call --session -d org.freedesktop.DBus -o /org/freedesktop/DBus -m org.freedesktop.DBus.NameHasOwner org.example.kupapp1 | grep -Fq '(true,)'; }
assert_provider() { provider_is "$1" || fail "expected KUnifiedPush Ntfy URL to contain $1; got $(mgmt pushProviderConfiguration Ntfy)"; }
push_file() { # push_file <label> <payload file> [delivery timeout]: preserve the exact file bytes through Whistle and compare at the KDE app.
  local label=$1 payload=$2 timeout=${3:-15} want size status started
  [ -f "$payload" ] || fail "payload file for push $label does not exist: $payload"
  want=$(sha256sum < "$payload" | cut -d' ' -f1)
  size=$(wc -c < "$payload" | tr -d ' ')
  status=$(curl -sS -m 5 -o /dev/null -w '%{http_code}' -X POST --data-binary "@$payload" "$EP")
  note "publish HTTP $status"
  [[ "$status" =~ ^2 ]] || fail "Whistle did not accept push $label (HTTP $status)"
  started=$SECONDS
  waitfor "$timeout" grep -Fq "$want" /run/kup/connector.log || fail "the KDE test app did not receive push $label"
  note "KDE app delivery latency for push $label: $((SECONDS - started))s"
  grep -Fq "Message tok-1 $want $size" /run/kup/connector.log || fail "push $label digest or payload size did not match"
  note "PUSH $label: KDE app received $size bytes with matching SHA-256 $want"
}
push() { # push <label> [delivery timeout]: publish the existing random binary provider-control payload.
  local label=$1 timeout=${2:-15}
  head -c 777 /dev/urandom > "$W/payload-$label.bin"
  push_file "$label" "$W/payload-$label.bin" "$timeout"
}

say "versions"
sh_ "rpm -q kunifiedpush flatpak xdg-desktop-portal xdg-desktop-portal-gtk openbox; flatpak --version; flatpak list --user --columns=ref,size"

say "setup: virtual display, private session bus, portals, KUnifiedPush, a KDE test app (nothing from the real desktop)"
flatpak kill "$APP" 2>/dev/null || true
pkill -x collie-whistle 2>/dev/null || true
pkill -x colliesocket 2>/dev/null || true
pkill -f '^/usr/libexec/xdg-' 2>/dev/null || true
pkill -f portal-backend-stub.py 2>/dev/null || true
pkill -f '^kunifiedpush-distributor' 2>/dev/null || true
pkill -f connector.py 2>/dev/null || true
pkill openbox 2>/dev/null || true
pkill Xvfb 2>/dev/null || true
pkill dbus-daemon 2>/dev/null || true
sleep 1
rm -rf "$HOME/.var/app/$APP" /run/user/0/app /run/kup
rm -f "$HOME/.config/autostart/$APP.desktop" "$HOME/.config/KDE/kunifiedpush-distributor.conf"
mkdir -p -m 700 "$XDG_RUNTIME_DIR" "$HOME/.config/KDE" "$HOME/.config/autostart" /run/kup
# KUnifiedPush queues Register while Qt reports the system as disconnected. Keep a default route to a dummy link so
# its queue runs in this no-network namespace; packets to non-loopback addresses are dropped here and cannot leave it.
ip link add dummy0 type dummy
ip address add "$PAIR_IP/24" dev dummy0
ip link set dummy0 up
ip route add default dev dummy0 metric 32767
sh_ "ip -brief address; ip route"
printf '[D-BUS Service]\nName=org.example.kupapp1\nExec=/usr/bin/true\n' > /usr/share/dbus-1/services/org.example.kupapp1.service
Xvfb $DISPLAY -screen 0 1100x900x24 -nolisten tcp >/work/xvfb.log 2>&1 &
sleep 1; openbox >/work/openbox.log 2>&1 &
dbus-daemon --session --fork --address=$DBUS_SESSION_BUS_ADDRESS
cp /repo/integration/desktop-proofs/flatpak/stub.portal /usr/share/xdg-desktop-portal/portals/stub.portal
printf '[preferred]\ndefault=gtk\norg.freedesktop.impl.portal.Background=stub\norg.freedesktop.impl.portal.Access=stub\n' > /usr/share/xdg-desktop-portal/stub-portals.conf
python3 /repo/desktop/test/portal-backend-stub.py /work/backend.log > /work/stub.out 2>&1 &
sleep 1; (/usr/libexec/xdg-desktop-portal -r > /work/portal.log 2>&1 &); sleep 2
QT_LOGGING_RULES="org.kde.kunifiedpush*=true" nohup kunifiedpush-distributor > /work/distributor.log 2>&1 &
CONNECTOR_LOG=/run/kup/connector.log nohup python3 /repo/integration/desktop-proofs/flatpak/connector.py org.example.kupapp1 > /work/connector.out 2>&1 &
waitfor 20 gdbus call --session -d org.unifiedpush.Distributor.kde -o /Management -m org.kde.kunifiedpush.Management.pushProviderId || fail "KUnifiedPush did not start"
waitfor 20 connector_ready || fail "the KDE test app did not own its D-Bus name"
mgmt setPushProvider Ntfy "{'Url': <'https://unifiedpush.kde.org/'>}" >/dev/null
assert_provider 'https://unifiedpush.kde.org/'
note "KUnifiedPush initial provider: $(mgmt pushProviderId) $(mgmt pushProviderConfiguration Ntfy)"

say "P1. fresh install of the built bundle, first run"
flatpak uninstall --user -y "$APP" >/dev/null 2>&1 || true
flatpak install --user -y --no-related --bundle "$W/im.collie.Pack.flatpak" | tee -a "$EV"
sh_ "flatpak info --user --show-permissions $APP"
flatpak run --env=WEBKIT_DISABLE_COMPOSITING_MODE=1 --env=WEBKIT_DISABLE_DMABUF_RENDERER=1 "$APP" > "$W/window.log" 2>&1 &
waitfor 40 xdotool search --name "Collie Pack" || fail "the window did not open"
sleep 3
WID=$(xdotool search --name "Collie Pack" | head -1); xdotool windowmove "$WID" 0 0; xdotool windowsize "$WID" 560 880; sleep 1
sh_ "xdotool getwindowgeometry $WID"
note "window process: $(winpid)"; shot 1-first-run
sh_ "flatpak ps"
sh_ "ps -eo pid,ppid,args | grep -E 'collie-pack|collie-whistle|colliesocket' | grep -v grep"
if curl -fsS -m 2 "$OUR_URL/v1/health" >/dev/null 2>&1; then
  fail "local Whistle started before KDE was switched"
fi
assert_provider 'https://unifiedpush.kde.org/'
note "--- switching KDE to Pack in one click"
open_view 4
shot "1-before-kde-switch"
xdotool key --clearmodifiers Tab Return
waitfor 15 provider_is 18080 || fail "the app did not set KUnifiedPush to Collie Whistle in one click"
health=$(curl -sS -m 3 -w ' %{http_code}' "$OUR_URL/v1/health") || fail "Whistle health endpoint did not respond"
[[ "$health" == *' 200' ]] || fail "Whistle health check failed: $health"
note "Whistle health: $health"
note "KUnifiedPush after switching: id=$(mgmt pushProviderId) config=$(mgmt pushProviderConfiguration Ntfy)"
sleep 2; shot 2-after-setup
waitfor 20 test -f "$HOME/.config/autostart/$APP.desktop" || fail "Background portal did not create the login entry"
grep -Fq "X-XDP-Autostart=$APP" "$HOME/.config/autostart/$APP.desktop" || fail "the login entry is missing its Background portal marker"
grep -Fq "Exec=flatpak run --command=collie-pack $APP daemon" "$HOME/.config/autostart/$APP.desktop" || fail "autostart entry does not start the supervisor"

say "P2. a KDE test app registered with KUnifiedPush gets a push published to the endpoint"
sh_ "gdbus call --session -d org.unifiedpush.Distributor.kde -o /org/unifiedpush/Distributor -m org.unifiedpush.Distributor1.Register org.example.kupapp1 tok-1 'collie pack proof'"
waitfor 15 grep -q NewEndpoint /run/kup/connector.log || fail "KUnifiedPush did not give the test app an endpoint"
EP=$(grep NewEndpoint /run/kup/connector.log | tail -1 | awk '{print $3}')
[[ -n "$EP" ]] || fail "KUnifiedPush returned an empty endpoint"
note "endpoint: $EP"
push 1
if [[ -n "${SOCKET_CIPHERTEXT_FILE:-}" ]]; then
  say "P2b. publish the exact captured CollieSocket ciphertext through Whistle to the KDE test app"
  push_file socket-ciphertext "$SOCKET_CIPHERTEXT_FILE"
fi

say "P3. close the window; hosting continues; the supervisor restarts a killed Whistle"
note "window process before: $(winpid)"; wmctrl -c "Collie Pack"; waitfor 15 bash -c '[ -z "$(pgrep -f "^collie-pack$")" ]' || fail "closing the window did not stop the window process"
[[ -z "$(winpid)" ]] || fail "the window process is still running"
note "window closed; the separate supervisor remains"
sh_ "flatpak ps"
sh_ "ps -eo pid,ppid,args | grep -E 'collie-pack|collie-whistle|colliesocket' | grep -v grep"
health=$(curl -sS -m 3 -w ' %{http_code}' "$OUR_URL/v1/health") || fail "Whistle stopped when the window closed"
[[ "$health" == *' 200' ]] || fail "Whistle health failed after closing the window: $health"
push 2
OLD=$(pgrep -x collie-whistle); note "killing whistle pid $OLD"; kill -9 "$OLD"
waitfor 15 bash -c "[ -n \"\$(pgrep -x collie-whistle)\" ] && [ \"\$(pgrep -x collie-whistle)\" != $OLD ]" || fail "supervisor did not restart Collie Whistle"
note "whistle pid now: $(pgrep -x collie-whistle)"
sh_ "tail -5 $DATA/logs/supervisor.log"
waitfor 15 curl -fsS -m 2 "$OUR_URL/v1/health" || fail "Whistle did not recover its health endpoint"
# KUnifiedPush backs off provider reconnection for 15–40 seconds after the sidecar restart.
push 3 60

say "P4. restore the previous KDE provider after reopening Pack"
flatpak run --env=WEBKIT_DISABLE_COMPOSITING_MODE=1 --env=WEBKIT_DISABLE_DMABUF_RENDERER=1 "$APP" > "$W/window2.log" 2>&1 &
waitfor 40 xdotool search --name "Collie Pack" || fail "the second window did not open"
sleep 2
WID=$(xdotool search --name "Collie Pack" | head -1); xdotool windowmove "$WID" 0 0; xdotool windowsize "$WID" 560 880; sleep 2
open_provider_action
waitfor 20 provider_is unifiedpush.kde.org || fail "the previous KDE provider was not restored"
test ! -e "$DATA/previous-kde-provider.json" || fail "Pack retained the consumed provider record"
say "P4b. switching to Pack again starts local Whistle"
shot 3-other-provider
assert_provider unifiedpush.kde.org
open_provider_action
waitfor 15 provider_is 18080 || fail "switching again did not restore Collie Whistle"
note "KDE configuration after switching: $(mgmt pushProviderConfiguration Ntfy)"

say "P5a. Devices opens and cancels a QR-first pairing session"
pair_listener() {
  ss -H -ltn | awk -v prefix="$PAIR_IP:" 'index($4, prefix) == 1 {print $4}'
}
pair_listener_open() { [[ -n "$(pair_listener)" ]]; }
pair_listener_closed() { [[ -z "$(pair_listener)" ]]; }
pair_listener_closed || fail "pairing listener was running before the user selected Pair phone"
open_view 2
xdotool key --clearmodifiers Tab Return # Add account
sleep 1
shot "6-devices-before-pairing"
xdotool key --clearmodifiers Tab Tab Return # past the back link
# Pairing goes over Signal. Signal is unreachable here, so Pack falls back to an offline QR, never to a LAN port.
# A QR makes the area below the pairing buttons much darker than text alone does.
pair_qr_shown() {
  import -display "$DISPLAY" -window root -crop 520x360+20+520 +repage png:- |
    convert png:- -colorspace Gray -threshold 35% -format '%[fx:1-mean>0.08]' info: | grep -qx 1
}
pair_qr_hidden() { ! pair_qr_shown; }
pair_qr_hidden || fail "a pairing QR was shown before the user selected Pair phone"
waitfor 60 pair_qr_shown || { shot "6-devices-pairing"; fail "Pair phone did not show a QR"; }
pair_listener_closed || fail "Pair phone opened a LAN listener without an explicit listen address"
shot "6-devices-pairing"
# Re-enter Add account to focus the heading, then pass the back link and New QR to reach Cancel.
open_view 1
open_view 2
xdotool key --clearmodifiers Tab Return
sleep 1
pair_qr_shown || fail "the QR was gone before Cancel"
xdotool key --clearmodifiers Tab Tab Tab Return
waitfor 15 pair_qr_hidden || { shot "6-devices-cancelled"; fail "Cancel did not remove the QR"; }
shot "6-devices-cancelled"
note "Pair phone showed a QR without opening a LAN listener; Cancel removed it"
pack_request() { # pack_request <JSON request>: send one request to the supervisor and print its reply.
  python3 - "$XDG_RUNTIME_DIR/app/$APP/supervisor.sock" "$1" <<'PY'
import json
import socket
import sys

with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as connection:
    connection.settimeout(60)
    connection.connect(sys.argv[1])
    connection.sendall((json.dumps(json.loads(sys.argv[2])) + "\n").encode())
    with connection.makefile("rb") as reply:
        result = json.loads(reply.readline())
if not result["ok"]:
    raise SystemExit(f"the supervisor rejected the request: {result.get('error')}")
print(json.dumps(result))
PY
}
OFFER=$(pack_request "{\"cmd\":\"pairing_create\",\"host_label\":\"Pack proof\",\"ttl_seconds\":300,\"account_id\":null,\"listen\":\"$PAIR_IP:0\"}")
PAIR_SESSION=$(python3 -c 'import json,sys; d=json.loads(sys.argv[1])["detail"]; assert d["transport"] == "lan", d["transport"]; print(d["offer"]["session_id"])' "$OFFER")
waitfor 20 pair_listener_open || fail "an explicit listen address did not open the LAN listener"
PAIR_ADDRESS=$(pair_listener)
PAIR_HTTP=$(curl --noproxy '*' -sS -m 5 -o /dev/null -w '%{http_code}' "http://$PAIR_ADDRESS/pairing/v1/submit")
[[ "$PAIR_HTTP" == 404 ]] || fail "the pairing endpoint did not reject a request without a sealed payload"
pack_request "{\"cmd\":\"pairing_cancel\",\"session_id\":\"$PAIR_SESSION\"}" >/dev/null
waitfor 15 pair_listener_closed || fail "Cancel did not close the LAN pairing listener"
note "an explicit listen address opened the LAN pairing listener; Cancel closed it"

say "P5b. stage legacy v2 and canonical v3 fixtures for CLI compatibility"
python3 - "$FIX_V2" "$FIX_V3" <<'PY'
import hashlib
import json
import sys

with open(sys.argv[1], encoding="utf-8") as f:
    legacy = json.load(f)
with open(sys.argv[2], encoding="utf-8") as f:
    v3 = json.load(f)
assert legacy["enrollment_version"] == 2
assert legacy.get("control_key")
assert legacy["subscription"]["supported_event_versions"] == [1, 2]
assert v3["enrollment_version"] == 3
assert type(v3.get("import_seq")) is int and v3["import_seq"] > 0
assert v3.get("control_key")
assert v3["subscription"]["supported_event_versions"] == [1, 2, 3]
assert legacy["account_id"] != v3["account_id"]
assert legacy["request_id"] != v3["request_id"]
assert legacy["subscription"]["subscription_epoch"] == v3["subscription"]["subscription_epoch"] == 1
assert legacy["control_key"] != v3["control_key"]
with open(sys.argv[2], "rb") as f:
    digest = hashlib.sha256(f.read()).hexdigest()
assert digest == "c17de4ce8f9e6830bd3ca5f129da57a2d06a87707e55e30536ef1b5264282363", digest
print("Legacy v2 fixture: keyed enrollment, event versions [1, 2], separate account and request")
print(f"Canonical keyed v3 fixture: import_seq={v3['import_seq']}, event versions [1, 2, 3], SHA-256 {digest}")
PY
INC=$DATA/incoming
inotifywait -m -e create -e close_write -e delete "$INC" > "$W/inotify.log" 2>&1 &
sleep 1
python3 - "$DATA/colliesocket/config.toml" <<'PY'
from pathlib import Path
import sys

config = Path(sys.argv[1])
text = config.read_text(encoding="utf-8")
old = 'allowed_endpoints = ["*"]'
new = 'allowed_endpoints = ["https://push.example.invalid"]'
if old not in text:
    raise SystemExit("unexpected CollieSocket endpoint policy in isolated proof config")
config.write_text(text.replace(old, new, 1), encoding="utf-8")
PY
note "the isolated test config allows only the fixture's synthetic HTTPS endpoint host"
import_fixture() {
  local version=$1 fixture=$2 expected=$3 account_id input status ready
  input="$INC/proof-enrollment-v$version.json"
  install -m 600 "$fixture" "$input"
  account_id=$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1], encoding="utf-8"))["account_id"])' "$fixture")
  note "--- submitting the isolated v$version fixture to the supervisor"
  python3 - "$XDG_RUNTIME_DIR/app/$APP/supervisor.sock" "$input" <<'PYTHON'
import json
import socket
import sys

with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as connection:
    connection.settimeout(35)
    connection.connect(sys.argv[1])
    request = {"cmd": "import_enrollment", "path": sys.argv[2]}
    connection.sendall((json.dumps(request) + "\n").encode())
    with connection.makefile("rb") as reply:
        result = json.loads(reply.readline())
    if not result["ok"] or result.get("cleanup_warning"):
        raise SystemExit("the supervisor did not import and clean up the staged fixture")
PYTHON
  waitfor 30 test -f "$DATA/enrolled" || fail "the v$version enrollment was not imported"
  waitfor 20 test -f "$DATA/logs/colliesocket.log" || fail "CollieSocket was not started after v$version enrollment"
  waitfor 15 bash -c "[ -z \"\$(find '$INC' -maxdepth 1 -type f -print -quit)\" ]" || fail "the v$version staged enrollment copy was not deleted"
  ready=0
  for _ in $(seq 1 30); do
    if status=$(flatpak run --command=colliesocket "$APP" -c "$DATA/colliesocket/config.toml" enrollment status "$account_id" 2>/dev/null) && \
       python3 -c 'import json,sys; d=json.loads(sys.argv[1]); assert d["event_version"] == int(sys.argv[2]) and d["state"] == "active"' "$status" "$expected" >/dev/null 2>&1; then
      ready=1
      break
    fi
    sleep 1
  done
  [[ "$ready" == 1 ]] || fail "CollieSocket did not report the v$version enrollment active at event version $expected"
  python3 - "$status" "$expected" <<'PY' | tee -a "$EV"
import json
import sys

status = json.loads(sys.argv[1])
expected = int(sys.argv[2])
def has_key(value, key):
    if isinstance(value, dict):
        return key in value or any(has_key(child, key) for child in value.values())
    if isinstance(value, list):
        return any(has_key(child, key) for child in value)
    return False
assert status["event_version"] == expected and status["state"] == "active", status
assert not has_key(status, "key_id") and not has_key(status, "import_seq"), status
print(f"CollieSocket imported enrollment: event_version={expected}, state=active; key_id/import_seq absent")
PY
  note "v$version enrollment marker present; incoming directory is empty"
  shot "7-v$version-imported"
}
import_fixture 2 "$FIX_V2" 2
import_fixture 3 "$FIX_V3" 3
note "Both imports used distinct account IDs and request IDs; each began at subscription epoch 1"
sh_ "ps -eo pid,ppid,etime,args | grep -E 'colliesocket|mollysocket' | grep -v grep || true"
sh_ "cat $W/inotify.log"
sh_ "ls -la $INC"
sh_ "tail -10 $DATA/logs/colliesocket.log"

say "A. approved Background portal autostart brings the supervisor back after logout"
sh_ "cat $W/backend.log"
sh_ "cat $HOME/.config/autostart/$APP.desktop"
wmctrl -c "Collie Pack"; sleep 2
note "--- simulating logout: stopping every instance of the app"
flatpak kill "$APP"; sleep 2
pgrep -a collie-whistle >/dev/null && fail "the supervisor survived flatpak kill instead of stopping at logout"
EXEC=$(sed -n 's/^Exec=//p' "$HOME/.config/autostart/$APP.desktop")
[[ -n "$EXEC" ]] || fail "autostart entry has no Exec command"
note "--- login: running the autostart entry: $EXEC"
bash -c "$EXEC" > "$W/autostart.log" 2>&1 &
waitfor 30 curl -fsS -m 2 "$OUR_URL/v1/health" || fail "autostart did not bring Whistle back"
health=$(curl -sS -m 3 -w ' %{http_code}' "$OUR_URL/v1/health")
[[ "$health" == *' 200' ]] || fail "Whistle health failed after autostart: $health"
note "Whistle health after autostart: $health"
sh_ "flatpak ps"
echo "PASS: all desktop user-flow assertions succeeded" | tee -a "$EV"
