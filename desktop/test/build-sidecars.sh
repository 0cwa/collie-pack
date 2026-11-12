#!/bin/bash
# Build the two sidecar binaries at pinned commits and put them in <output dir> under the names the app expects.
# usage: build-sidecars.sh <output dir> <scratch dir for sources and targets>   (run it through agent-heavy)
#
# Collie Whistle and CollieSocket are pinned to their merged provider and reviewed v3 runtime commits. Whistle is private, so CI
# cannot fetch it and the Flatpak build takes these prebuilt binaries instead of building them.
set -eu
OUT=${1:?output dir}; T=${2:?scratch dir}; export PATH=$HOME/.cargo/bin:/home/linuxbrew/.linuxbrew/bin:/usr/bin:/bin
WHISTLE_SRC=${WHISTLE_SRC:-$HOME/Dev/collie-whistle}; COLLIESOCKET_SRC=${COLLIESOCKET_SRC:-$HOME/Dev/colliesocket}
WHISTLE_COMMIT=e6890310308d17bda77d420580a35f098c781f56
COLLIESOCKET_COMMIT=f1a729d2e6e93df70f1985354106fce2b18bbb37
RUST_TOOLCHAIN=$HOME/.rustup/toolchains/1.90.0-x86_64-unknown-linux-gnu/bin
OPENSSL3=/home/linuxbrew/.linuxbrew/Cellar/openssl@3/3.5.9
mkdir -p "$OUT" "$T/src-whistle" "$T/src-colliesocket"
git -C "$WHISTLE_SRC" archive "$WHISTLE_COMMIT" | tar -x -C "$T/src-whistle"
git -C "$COLLIESOCKET_SRC" archive "$COLLIESOCKET_COMMIT" | tar -x -C "$T/src-colliesocket"
(cd "$T/src-whistle" && CARGO_TARGET_DIR=$T/target-whistle RUSTC=$RUST_TOOLCHAIN/rustc RUSTDOC=$RUST_TOOLCHAIN/rustdoc "$RUST_TOOLCHAIN/cargo" build --release --locked --offline)
(cd "$T/src-colliesocket" && CARGO_TARGET_DIR=$T/target-cs RUSTC=$RUST_TOOLCHAIN/rustc RUSTDOC=$RUST_TOOLCHAIN/rustdoc OPENSSL_DIR=$OPENSSL3 PKG_CONFIG=/home/linuxbrew/.linuxbrew/bin/pkg-config PKG_CONFIG_PATH=$OPENSSL3/lib/pkgconfig "$RUST_TOOLCHAIN/cargo" build --release --locked --offline)
install -m755 "$T/target-whistle/release/collie-whistle" "$OUT/collie-whistle"
# The CollieSocket crate still builds a binary called mollysocket.
install -m755 "$T/target-cs/release/mollysocket" "$OUT/colliesocket"
echo "whistle $WHISTLE_COMMIT, colliesocket $COLLIESOCKET_COMMIT"; sha256sum "$OUT"/*
