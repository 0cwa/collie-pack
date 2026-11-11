#!/bin/bash
# Stand-in for the Pack app inside the Flatpak sandbox.
#   proof-app daemon           supervise the two sidecars (restart on exit); one instance only
#   proof-app window [--set]   what the GUI process does at start-up: make sure the daemon runs (through the
#                              Flatpak portal, so it is not a child of this process), read KUnifiedPush's
#                              provider config over D-Bus and, with --set, point it at the local provider. Then exit.
#   proof-app kup-get | kup-set   just the D-Bus part
set -u
ID=${FLATPAK_ID:-dev.collie.DesktopProof}
DATA=${XDG_DATA_HOME:-$HOME/.local/share}; RUN=${XDG_RUNTIME_DIR:-/tmp}/app/$ID
mkdir -p "$DATA/logs" "$RUN" && chmod 700 "$DATA" 2>/dev/null
WHISTLE_ADDR=127.0.0.1:18080
KUP_NAME=org.unifiedpush.Distributor.kde
kup() { gdbus call --session -d "$KUP_NAME" -o /Management -m "org.kde.kunifiedpush.Management.$1" "${@:2}"; }

supervise() { # supervise <name> <command...>: run, wait, restart after a second, forever
  local name=$1; shift
  while :; do
    "$@" >>"$DATA/logs/$name.log" 2>&1 &
    echo $! > "$RUN/$name.pid"
    wait $!; echo "$(date +%T) $name exited with $?, restarting" >> "$DATA/logs/supervisor.log"; sleep 1
  done
}

case "${1:-}" in
daemon)
  exec 9>"$RUN/daemon.lock"; flock -n 9 || { echo "daemon already running"; exit 0; }
  printf 'db = "%s/mollysocket.db"\nallowed_endpoints = ["*"]\nallowed_uuids = ["*"]\nwebserver = true\nhost = "127.0.0.1"\nport = 18020\npush_only = true\nready_port = 18021\n' "$DATA" > "$DATA/colliesocket.toml"
  echo "$(date +%T) daemon start pid $$" >> "$DATA/logs/supervisor.log"
  WHISTLE_LISTEN=$WHISTLE_ADDR supervise whistle /app/bin/collie-whistle &
  supervise colliesocket /app/bin/mollysocket -c "$DATA/colliesocket.toml" server &
  wait ;;
window)
  echo "window pid $$ in sandbox $ID starting"
  if flock -n "$RUN/daemon.lock" true 2>/dev/null; then
    echo "daemon not running: asking the Flatpak portal to start a second instance of this app"
    # org.freedesktop.portal.Flatpak.Spawn(cwd, argv, fds, envs, flags, options): a new instance, same permissions,
    # parented to the portal service instead of this process.
    gdbus call --session -d org.freedesktop.portal.Flatpak -o /org/freedesktop/portal/Flatpak \
      -m org.freedesktop.portal.Flatpak.Spawn "b'/'" "[b'/app/bin/proof-app', b'daemon']" '@a{uh} {}' '@a{ss} {}' 'uint32 0' '@a{sv} {}'
    sleep 2
  else
    echo "daemon already running"
  fi
  echo "KUnifiedPush provider now: $(kup pushProviderId)  config: $(kup pushProviderConfiguration Ntfy)"
  if [ "${2:-}" = "--set" ]; then
    kup setPushProvider Ntfy "{'Url': <'http://$WHISTLE_ADDR'>}"; sleep 2
    echo "KUnifiedPush provider after: $(kup pushProviderId)  config: $(kup pushProviderConfiguration Ntfy)"
  fi
  echo "window pid $$ exiting" ;;
kup-get) kup pushProviderId; kup pushProviderConfiguration Ntfy ;;
kup-set) kup setPushProvider Ntfy "{'Url': <'http://$WHISTLE_ADDR'>}" ;;
*) echo "usage: proof-app daemon|window [--set]|kup-get|kup-set"; exit 2 ;;
esac
