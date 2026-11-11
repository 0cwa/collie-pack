. /proofs/flatpak/env.sh
APP=dev.collie.DesktopProof
pgrep -x dbus-daemon >/dev/null || dbus-daemon --session --fork --address=$DBUS_SESSION_BUS_ADDRESS
echo "--- A: sandbox main process starts a setsid child and exits, launcher still alive"
flatpak run --command=bash $APP -c 'setsid -f sleep 301 >/dev/null 2>&1; echo main-exits' </dev/null
sleep 3; pgrep -a -f "sleep 301" || echo "child gone"
pkill -f "sleep 301"; sleep 1
echo "--- B: same, but the launcher process (parent of flatpak run) exits right after starting it"
bash -c 'setsid -f flatpak run --command=bash '$APP' -c "setsid -f sleep 302 >/dev/null 2>&1; sleep 1" >/dev/null 2>&1 </dev/null; exit'
sleep 4; pgrep -a -f "sleep 302" || echo "child gone"
pkill -f "sleep 302"
echo "--- C: launcher parent killed while the sandbox main process is still running"
bash -c 'flatpak run --command=bash '$APP' -c "setsid -f sleep 303 >/dev/null 2>&1; sleep 30" >/dev/null 2>&1 </dev/null & echo $! > /tmp/launcher.pid; sleep 2; kill -9 $$' 
sleep 3; pgrep -a -f "sleep 303" || echo "child gone"; pgrep -a -f "sleep 30$" || echo "main gone"
pkill -f "sleep 303"; pkill -f "sleep 30$"
