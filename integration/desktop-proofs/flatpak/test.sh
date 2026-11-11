#!/bin/bash
# Proof 1, run inside the container (see run.sh). Private D-Bus session bus, throwaway HOME, nothing from the real desktop.
set -u
. /proofs/flatpak/env.sh
P=/proofs/flatpak; APP=dev.collie.DesktopProof
EV=/work/evidence.txt; : > $EV
say() { printf '\n== %s\n' "$*" | tee -a $EV; }
run() { echo "\$ $*" | tee -a $EV; "$@" 2>&1 | tee -a $EV; }
sh_() { echo "\$ $1" | tee -a $EV; bash -c "$1" 2>&1 | tee -a $EV; }
KUPCONF=$HOME/.config/KDE/kunifiedpush-distributor.conf
mgmt() { gdbus call --session -d org.unifiedpush.Distributor.kde -o /Management -m org.kde.kunifiedpush.Management."$1" "${@:2}"; }
dist() { gdbus call --session -d org.unifiedpush.Distributor.kde -o /org/unifiedpush/Distributor -m org.unifiedpush.Distributor1."$1" "${@:2}"; }

say "versions"
sh_ "rpm -q kunifiedpush flatpak flatpak-builder bubblewrap; flatpak --version; uname -r"
sh_ "flatpak list --user --columns=ref,origin,size"

say "setup: private session bus, the user's-style KUnifiedPush config pointing at an unreachable provider, distributor, test app"
flatpak kill dev.collie.DesktopProof 2>/dev/null; pkill -x collie-whistle; pkill -x mollysocket; pkill -x xdg-desktop-portal; pkill -f portal-backend-stub; pkill -f '^kunifiedpush-distributor'; pkill -f connector.py; pkill dbus-daemon; sleep 1
rm -rf $HOME/.var/app/dev.collie.DesktopProof/data $HOME/.config/autostart $HOME/.config/KDE $HOME/.local/share/kunifiedpush* $HOME/.config/*nifiedpush* /run/user/0/app
mkdir -p -m 700 $XDG_RUNTIME_DIR $HOME/.config/KDE /run/kup
printf '[PushProvider]\nType=Ntfy\n\n[Ntfy]\nUrl=http://127.0.0.1:9\n' > $KUPCONF
for n in org.example.kupapp1; do printf '[D-BUS Service]\nName=%s\nExec=/usr/bin/true\n' $n > /usr/share/dbus-1/services/$n.service; done
dbus-daemon --session --fork --address=$DBUS_SESSION_BUS_ADDRESS
echo "bus: $DBUS_SESSION_BUS_ADDRESS (private, inside this container)"
QT_LOGGING_RULES="org.kde.kunifiedpush*=true" nohup kunifiedpush-distributor > /work/distributor.log 2>&1 &
: > /run/kup/connector.log; CONNECTOR_LOG=/run/kup/connector.log nohup python3 $P/connector.py org.example.kupapp1 > /work/connector.out 2>&1 &
sleep 3
sh_ "cat $KUPCONF"

say "P1. install the app (built by flatpak-builder from the manifest) into the throwaway user installation"
rm -rf /work/staging && mkdir -p /work/staging && cp /bins/collie-whistle /bins/mollysocket /work/staging/ && cp $P/dev.collie.DesktopProof.yml $P/proof-app.sh /work/
( cd /work && run flatpak-builder --force-clean --disable-rofiles-fuse --disable-cache --repo=repo build dev.collie.DesktopProof.yml | tail -3 )
flatpak uninstall --user -y $APP >/dev/null 2>&1; flatpak remote-delete --user devrepo >/dev/null 2>&1
flatpak remote-add --user --no-gpg-verify devrepo /work/repo
run flatpak install --user -y --no-related devrepo $APP | tail -2
sh_ "flatpak info --user --show-permissions $APP"

say "P2. without the D-Bus permission the app cannot reach KUnifiedPush"
sh_ "flatpak run --no-talk-name=org.unifiedpush.Distributor.kde --command=proof-app $APP kup-get"
say "P3. and the host's KUnifiedPush config file is not visible in the sandbox"
sh_ "flatpak run --command=bash $APP -c 'ls -la ~/.config/KDE; cat ~/.config/KDE/kunifiedpush-distributor.conf'"

say "P3b. what keeps a Flatpak instance alive: a process the app detaches survives its main process and its launcher"
sh_ "bash $P/lifetime.sh"

say "P4. the window process: starts the daemon through the portal, reads and changes KUnifiedPush config, exits"
sh_ "flatpak run $APP window --set"
sleep 2
say "P5. the window process is gone; instances and sidecars"
sh_ "flatpak ps"
sh_ "pgrep -a flatpak-portal; ps -eo pid,ppid,etime,args | grep -E 'proof-app|collie-whistle|mollysocket' | grep -v grep"
sh_ "curl -s -m 3 -o /dev/null -w 'whistle http %{http_code}\n' http://127.0.0.1:18080/v1/health; curl -s -m 3 -o /dev/null -w 'colliesocket http %{http_code}\n' http://127.0.0.1:18020/"
say "P6. the host config file after the D-Bus change, and what the running distributor reports"
sh_ "cat $KUPCONF"

say "P7. supervision: kill the whistle sidecar, the supervisor restarts it"
OLD=$(pgrep -x collie-whistle); echo "old pid $OLD"; kill $OLD; sleep 3
sh_ "pgrep -a -x collie-whistle; cat $HOME/.var/app/$APP/data/logs/supervisor.log"

say "E2E. a test app registers with KUnifiedPush (after the config change) and gets a push published to the sidecar provider"
sh_ "gdbus call --session -d org.unifiedpush.Distributor.kde -o /org/unifiedpush/Distributor -m org.unifiedpush.Distributor1.Register org.example.kupapp1 tok-proof-1 'desktop proof'"
sleep 4
EP=$(grep NewEndpoint /run/kup/connector.log | tail -1 | awk '{print $3}'); echo "endpoint from KUnifiedPush: $EP"
sleep 2
sh_ "curl -s -X POST --data-binary 'hello through the flatpak sidecar' '$EP'"
sleep 3
sh_ "cat /run/kup/connector.log; printf 'hello through the flatpak sidecar' | sha256sum"

say "F. file route for comparison: editing the config file under a running distributor"
# whistle on a second port stands for a changed provider
sed -i 's#http://127.0.0.1:18080#http://127.0.0.1:18081#' $KUPCONF; sleep 1
sh_ "gdbus call --session -d org.unifiedpush.Distributor.kde -o /org/unifiedpush/Distributor -m org.unifiedpush.Distributor1.Register org.example.kupapp1 tok-proof-1 'desktop proof'; sleep 3; tail -2 /run/kup/connector.log"
sh_ "pkill -f '^kunifiedpush-distributor'; sleep 1; (QT_LOGGING_RULES='org.kde.kunifiedpush*=true' nohup kunifiedpush-distributor > /work/distributor2.log 2>&1 &); sleep 3; gdbus call --session -d org.unifiedpush.Distributor.kde -o /org/unifiedpush/Distributor -m org.unifiedpush.Distributor1.Register org.example.kupapp1 tok-proof-1 'desktop proof'; sleep 3; tail -2 /run/kup/connector.log"

say "N. no distributor on the bus: what the app sees"
pkill -f '^kunifiedpush-distributor'; sleep 1
sh_ "flatpak run --command=proof-app $APP kup-get"
say "B. Background portal: the app asks to run in the background and to start at login (stub backend, headless)"
# xdg-desktop-portal needs a backend for the permission dialog; a real desktop supplies one (KDE: xdg-desktop-portal-kde).
mkdir -p /usr/share/xdg-desktop-portal/portals && cp $P/stub.portal /usr/share/xdg-desktop-portal/portals/stub.portal
printf '[preferred]\ndefault=stub\n' > /usr/share/xdg-desktop-portal/stub-portals.conf
export XDG_CURRENT_DESKTOP=stub
python3 $P/portal-backend-stub.py /work/backend.log > /work/stub.out 2>&1 &
sleep 1
(/usr/libexec/xdg-desktop-portal -r > /work/portal.log 2>&1 &) ; sleep 3
rm -f $HOME/.config/autostart/$APP.desktop
sh_ "flatpak run --command=gdbus $APP call --session -d org.freedesktop.portal.Desktop -o /org/freedesktop/portal/desktop -m org.freedesktop.portal.Background.RequestBackground '' \"{'reason': <'Keep Signal push hosting running'>, 'autostart': <true>, 'commandline': <['proof-app','daemon']>, 'dbus-activatable': <false>}\""
sleep 3
sh_ "cat /work/backend.log; ls -la $HOME/.config/autostart/; cat $HOME/.config/autostart/$APP.desktop"
sh_ "flatpak permission-show background"
grep -v -E "WARNING|^$" /work/portal.log | tail -5 | tee -a $EV

cp $EV /work/evidence.final.txt
