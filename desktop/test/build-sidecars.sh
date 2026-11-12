#!/bin/bash
# Build the two sidecar binaries at pinned commits and put them in <output dir> under the names the app expects.
# usage: build-sidecars.sh <output dir> <scratch dir for sources and targets>   (run it through agent-heavy)
#
# Collie Whistle and CollieSocket are pinned to their merged provider and enrollment-v2 changes. Whistle is private, so CI
# cannot fetch it and the Flatpak build takes these prebuilt binaries instead of building them.
set -eu
OUT=${1:?output dir}; T=${2:?scratch dir}; export PATH=$HOME/.cargo/bin:/usr/bin:/bin
WHISTLE_SRC=${WHISTLE_SRC:-$HOME/Dev/collie-whistle}; COLLIESOCKET_SRC=${COLLIESOCKET_SRC:-$HOME/Dev/colliesocket}
WHISTLE_COMMIT=e6890310308d17bda77d420580a35f098c781f56
COLLIESOCKET_COMMIT=476c3fd53c01b86dcc349c572e3073e18aba4a23
mkdir -p "$OUT" "$T/src-whistle" "$T/src-colliesocket"
git -C "$WHISTLE_SRC" archive "$WHISTLE_COMMIT" | tar -x -C "$T/src-whistle"
git -C "$COLLIESOCKET_SRC" archive "$COLLIESOCKET_COMMIT" | tar -x -C "$T/src-colliesocket"
(cd "$T/src-whistle" && CARGO_TARGET_DIR=$T/target-whistle cargo build --release --locked)
(cd "$T/src-colliesocket" && CARGO_TARGET_DIR=$T/target-cs OPENSSL_DIR=/home/linuxbrew/.linuxbrew/opt/openssl@3 cargo build --release --locked)
install -m755 "$T/target-whistle/release/collie-whistle" "$OUT/collie-whistle"
# The CollieSocket crate still builds a binary called mollysocket.
install -m755 "$T/target-cs/release/mollysocket" "$OUT/colliesocket"
echo "whistle $WHISTLE_COMMIT, colliesocket $COLLIESOCKET_COMMIT"; sha256sum "$OUT"/*
