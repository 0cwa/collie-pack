#!/bin/bash
# Build the Flatpak bundle in a container (needs podman; run it through agent-heavy).
# usage: build.sh <scratch dir> <dir with the pinned sidecars>   -> <scratch>/work/dev.collie.Pack.flatpak
# Runtimes (GNOME 51 Platform and Sdk, rust-stable extension: about 1.8 GB to download, 5.4 GB installed) go into the
# throwaway HOME <scratch>/fphome and are reused by later runs. Nothing is installed on the host.
set -eu
S=${1:?scratch dir}; BINS=${2:?sidecar binary dir}; HERE=$(cd "$(dirname "$0")" && pwd)
IMG=localhost/collie-pack-app-test:1; C=cpapp-build
REGISTRY=${CARGO_REGISTRY:-$HOME/.cargo/registry}
CARGO_MOUNT=()
if [ -d "$REGISTRY" ]; then CARGO_MOUNT=(-v "$REGISTRY:/host-cargo/registry"); fi
mkdir -p "$S/fphome" "$S/work"
podman rm -f $C >/dev/null 2>&1 || true
podman run -d --name $C --memory 12g --cpus 8 --cap-add SYS_ADMIN --cap-add NET_ADMIN --security-opt seccomp=unconfined \
  --security-opt apparmor=unconfined --security-opt label=disable --security-opt unmask=ALL --device /dev/fuse \
  -v "$S/fphome:/fphome" -v "$S/work:/work" -v "$HERE/..:/desktop:ro" -v "$BINS:/bins:ro" \
  "${CARGO_MOUNT[@]}" "$IMG" sleep infinity >/dev/null
trap 'podman rm -f $C >/dev/null 2>&1' EXIT
podman exec -e HOME=/fphome $C bash -c '
  flatpak remote-add --user --if-not-exists flathub https://dl.flathub.org/repo/flathub.flatpakrepo
  flatpak list --user --runtime | grep -q "org.gnome.Sdk.*51" ||
    flatpak install --user -y --no-related flathub org.gnome.Platform//51 org.gnome.Sdk//51 org.freedesktop.Sdk.Extension.rust-stable//26.08'
podman exec -e HOME=/fphome $C bash -c '
  set -e
  rm -rf /work/src && mkdir -p /work/src && cp -r /desktop/. /work/src/ && rm -rf /work/src/target
  mkdir -p /work/src/flatpak/sidecars && cp /bins/collie-whistle /bins/colliesocket /bins/collie-barkup /work/src/flatpak/sidecars/
  if [ -d /host-cargo/registry ]; then python3 -c "from pathlib import Path; p=Path(\"/work/src/flatpak/dev.collie.Pack.yml\"); s=p.read_text(); old=\"        - --share=network\"+chr(10); new=old+\"        - --filesystem=/host-cargo\"+chr(10); p.write_text(s.replace(old,new,1).replace(\"CARGO_HOME: /run/build/collie-pack/cargo\",\"CARGO_HOME: /host-cargo\",1))"; fi
  cd /work/src/flatpak
  # Erase only the assembled app directory. The separate state directory keeps source mirrors and, with
  # --keep-build-dirs, the module build tree for incremental rebuilds.
  flatpak-builder --user --force-clean --keep-build-dirs --disable-rofiles-fuse --state-dir=/work/fb-state --repo=/work/repo /work/build dev.collie.Pack.yml
  flatpak build-bundle /work/repo /work/dev.collie.Pack.flatpak dev.collie.Pack
  ls -l /work/dev.collie.Pack.flatpak'
