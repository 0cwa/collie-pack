#!/bin/bash
# Build the desktop sidecar binaries at pinned commits and put them in <output dir> under the names the app expects.
# usage: build-sidecars.sh <output dir> <scratch dir for sources and targets>   (run it through agent-heavy)
#
# The Flatpak build uses prebuilt sidecars because CI cannot fetch private Whistle.
set -euo pipefail
OUT=${1:?output dir}; T=${2:?scratch dir}; export PATH=$HOME/.cargo/bin:/home/linuxbrew/.linuxbrew/bin:/usr/bin:/bin
WHISTLE_SRC=${WHISTLE_SRC:-$HOME/Dev/collie-whistle}; COLLIESOCKET_SRC=${COLLIESOCKET_SRC:-$HOME/Dev/colliesocket}
WHISTLE_COMMIT=aa672a84b0d104db7cbd209be8cac0ab3f8978bc
COLLIESOCKET_COMMIT=dc29be4ee6e872a8863a518b0b69e66231ab2c1b
BARKUP_SRC=${BARKUP_SRC:-$HOME/Dev/collie-barkup}
BARKUP_COMMIT=16fa38d0379c7af1ffbf7131003b2a5c75a4867e
RUST_TOOLCHAIN=$HOME/.rustup/toolchains/1.90.0-x86_64-unknown-linux-gnu/bin
OPENSSL_DIR=${OPENSSL_DIR:-}
mkdir -p "$OUT" "$T"
T=$(cd "$T" && pwd)
work=$(mktemp -d "$T/source.XXXXXXXX")
trap 'rm -rf "$work"' EXIT
mkdir "$work/whistle" "$work/socket" "$work/barkup"
git -C "$BARKUP_SRC" archive "$BARKUP_COMMIT" | tar -x -C "$work/barkup"
git -C "$WHISTLE_SRC" archive "$WHISTLE_COMMIT" | tar -x -C "$work/whistle"
git -C "$COLLIESOCKET_SRC" archive "$COLLIESOCKET_COMMIT" | tar -x -C "$work/socket"
(cd "$work/whistle" && CARGO_TARGET_DIR=$T/target-whistle RUSTC=$RUST_TOOLCHAIN/rustc RUSTDOC=$RUST_TOOLCHAIN/rustdoc "$RUST_TOOLCHAIN/cargo" build --release --locked --offline)
if [ -n "$OPENSSL_DIR" ]; then
  (cd "$work/socket" && CARGO_TARGET_DIR=$T/target-cs RUSTC=$RUST_TOOLCHAIN/rustc RUSTDOC=$RUST_TOOLCHAIN/rustdoc OPENSSL_DIR=$OPENSSL_DIR "$RUST_TOOLCHAIN/cargo" build --release --locked --offline)
else
  (cd "$work/socket" && CARGO_TARGET_DIR=$T/target-cs RUSTC=$RUST_TOOLCHAIN/rustc RUSTDOC=$RUST_TOOLCHAIN/rustdoc "$RUST_TOOLCHAIN/cargo" build --release --locked --offline)
fi
(cd "$work/barkup" && CARGO_TARGET_DIR=$T/target-barkup RUSTC=$RUST_TOOLCHAIN/rustc RUSTDOC=$RUST_TOOLCHAIN/rustdoc "$RUST_TOOLCHAIN/cargo" build --release --locked --offline)
install -m755 "$T/target-barkup/release/collie-barkup" "$OUT/collie-barkup"
install -m755 "$T/target-whistle/release/collie-whistle" "$OUT/collie-whistle"
# The CollieSocket crate still builds a binary called mollysocket.
install -m755 "$T/target-cs/release/mollysocket" "$OUT/colliesocket"
echo "whistle $WHISTLE_COMMIT, colliesocket $COLLIESOCKET_COMMIT, barkup $BARKUP_COMMIT"; sha256sum "$OUT"/*
