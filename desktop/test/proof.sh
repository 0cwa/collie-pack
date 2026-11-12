#!/bin/bash
# Run the proof in a container with no external network, its own session bus and a virtual display (needs podman; run through agent-heavy).
# usage: proof.sh <scratch dir>   (after build.sh) -> evidence in <scratch>/work/evidence.txt, screenshots <scratch>/work/shot-*.png
set -eu
S=${1:?scratch dir}; HERE=$(cd "$(dirname "$0")" && pwd)
IMG=localhost/collie-pack-app-test:1; C=cpapp-proof
mkdir -p "$S/fphome" "$S/work"
podman rm -f $C >/dev/null 2>&1 || true
# --network none: no external interface or host route exists. in-proof.sh adds a default route to a dummy link only;
# it keeps KUnifiedPush processing local registrations and drops all external packets inside the namespace.
podman run -d --name $C --network none --memory 8g --cpus 8 --cap-add SYS_ADMIN --cap-add NET_ADMIN --security-opt seccomp=unconfined \
  --security-opt apparmor=unconfined --security-opt label=disable --security-opt unmask=ALL --device /dev/fuse \
  -v "$S/fphome:/fphome" -v "$S/work:/work" -v "$HERE/../..:/repo:ro" "$IMG" sleep infinity >/dev/null
[ -n "${KEEP:-}" ] || trap 'podman rm -f $C >/dev/null 2>&1' EXIT
podman exec $C bash /repo/desktop/test/in-proof.sh
