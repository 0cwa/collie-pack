#!/bin/bash
# Proof 1 driver (needs podman). usage: run.sh <scratch dir> <dir with the two sidecar binaries>
# Creates the container (private network, own caps), runs flatpak/test.sh inside it, copies the evidence out, removes the container.
# The Flatpak runtime is installed once into <scratch>/fphome (a throwaway HOME) and reused: see README in docs/DESKTOP-PROOFS.md.
set -eu
S=${1:?scratch dir}; BINS=${2:?sidecar binary dir}; HERE=$(cd "$(dirname "$0")" && pwd)
IMG=localhost/collie-desktop-proofs:2
mkdir -p "$S/fphome" "$S/work"
podman rm -f dpfp >/dev/null 2>&1 || true
# SYS_ADMIN + unmasked /proc + no seccomp/apparmor: bubblewrap needs to mount /proc inside the container. NET_ADMIN: bwrap's loopback setup.
# No --network host: the container has its own loopback, so nothing here touches the host's ports.
podman run -d --name dpfp --memory 8g --cpus 8 --cap-add SYS_ADMIN --cap-add NET_ADMIN --security-opt seccomp=unconfined \
  --security-opt apparmor=unconfined --security-opt label=disable --security-opt unmask=ALL --device /dev/fuse \
  -v "$S/fphome:/fphome" -v "$BINS:/bins:ro" -v "$HERE/..:/proofs:ro" -v "$S/work:/work" "$IMG" sleep infinity >/dev/null
trap 'podman rm -f dpfp >/dev/null 2>&1' EXIT
if ! podman exec -e HOME=/fphome dpfp flatpak list --user --runtime 2>/dev/null | grep -q 'org.freedesktop.Platform.*25.08'; then
  podman exec -e HOME=/fphome dpfp bash -c 'flatpak remote-add --user --if-not-exists flathub https://dl.flathub.org/repo/flathub.flatpakrepo &&
    flatpak install --user -y --no-related flathub org.freedesktop.Platform//25.08'
fi
podman exec dpfp bash /proofs/flatpak/test.sh
cp "$S/work/evidence.final.txt" "$HERE/../results/flatpak-evidence.txt" 2>/dev/null || cp "$S/work/evidence.final.txt" ./flatpak-evidence.txt
