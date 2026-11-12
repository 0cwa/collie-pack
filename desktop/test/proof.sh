#!/bin/bash
# Run the proof in a container with no external network, its own session bus and a virtual display (needs podman; run through agent-heavy).
# usage: proof.sh <scratch dir> [captured Socket ciphertext]   (after build.sh) -> evidence in <scratch>/work/evidence.txt, screenshots <scratch>/work/shot-*.png
set -eu
S=${1:?scratch dir}; SOCKET_CIPHERTEXT=${2:-}; HERE=$(cd "$(dirname "$0")" && pwd)
IMG=localhost/collie-pack-app-test:1; C=cpapp-proof
mkdir -p "$S/fphome" "$S/work"
podman rm -f $C >/dev/null 2>&1 || true
# --network none: no external interface or host route exists. in-proof.sh adds a default route to a dummy link only;
# it keeps KUnifiedPush processing local registrations and drops all external packets inside the namespace.
SOCKET_MOUNT=(); SOCKET_CONTAINER_FILE=
if [ -n "$SOCKET_CIPHERTEXT" ]; then
  [ -f "$SOCKET_CIPHERTEXT" ] || { echo "captured Socket ciphertext is not a file: $SOCKET_CIPHERTEXT" >&2; exit 2; }
  SOCKET_MOUNT=(-v "$SOCKET_CIPHERTEXT:/run/captured-ciphertext:ro")
  SOCKET_CONTAINER_FILE=/run/captured-ciphertext
fi
podman run -d --name $C --network none --memory 8g --cpus 8 --cap-add SYS_ADMIN --cap-add NET_ADMIN --security-opt seccomp=unconfined \
  --security-opt apparmor=unconfined --security-opt label=disable --security-opt unmask=ALL --device /dev/fuse \
  -v "$S/fphome:/fphome" -v "$S/work:/work" -v "$HERE/../..:/repo:ro" "${SOCKET_MOUNT[@]}" "$IMG" sleep infinity >/dev/null
[ -n "${KEEP:-}" ] || trap 'podman rm -f $C >/dev/null 2>&1' EXIT
podman exec -e "SOCKET_CIPHERTEXT_FILE=$SOCKET_CONTAINER_FILE" $C bash /repo/desktop/test/in-proof.sh
