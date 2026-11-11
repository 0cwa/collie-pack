#!/bin/bash
# Build the two sidecar binaries the Flatpak proof bundles. usage: build-sidecars.sh <output dir> <target scratch dir>
# Collie Whistle: branch agent/issue-2-provider of collie-whistle (the provider is not on main yet), commit 9b7b4b3.
# CollieSocket: main of colliesocket (binary is still called mollysocket), commit e0e2a9c.
set -eu
OUT=${1:?}; T=${2:?}; export PATH=$HOME/.cargo/bin:/usr/bin:/bin
WHISTLE_SRC=${WHISTLE_SRC:-$HOME/Dev/collie-whistle}; COLLIESOCKET_SRC=${COLLIESOCKET_SRC:-$HOME/Dev/colliesocket}
mkdir -p "$OUT" "$T/src-whistle"
git -C "$WHISTLE_SRC" archive origin/agent/issue-2-provider | tar -x -C "$T/src-whistle"
(cd "$T/src-whistle" && CARGO_TARGET_DIR=$T/target-whistle cargo build --release)
cp "$T/target-whistle/release/collie-whistle" "$OUT/"
(cd "$COLLIESOCKET_SRC" && git rev-parse --short origin/main && CARGO_TARGET_DIR=$T/target-cs OPENSSL_DIR=/home/linuxbrew/.linuxbrew/opt/openssl@3 cargo build --release)
cp "$T/target-cs/release/mollysocket" "$OUT/"
