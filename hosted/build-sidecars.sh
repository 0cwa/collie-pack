#!/bin/sh
# Build exact Pack pins from local Git repositories. Run under appropriate resource controls.
set -eu
if [ "$#" -ne 4 ]; then
    echo 'usage: build-sidecars.sh PROVIDER_REPO SOCKET_REPO BUILD_DIR OUTPUT_DIR' >&2
    exit 2
fi
provider=$1 socket=$2 build=$3 out=$4
provider_pin=27936cc6075ce5142165bff73c6f419af457c3bb
socket_pin=b1f7fb1452b8cc73c48c593503a49e03e6fbdbf5
for name in collie-whistle colliesocket; do
    if [ -e "$out/$name" ]; then
        echo "Output already exists: $out/$name" >&2
        exit 1
    fi
done
git -C "$provider" cat-file -e "$provider_pin^{commit}"
git -C "$socket" cat-file -e "$socket_pin^{commit}"
mkdir -p "$build" "$out"
build=$(cd "$build" && pwd)
out=$(cd "$out" && pwd)
work=$(mktemp -d "$build/source.XXXXXXXX")
trap 'rm -rf "$work"' EXIT HUP INT TERM
mkdir "$work/provider" "$work/socket"
git -C "$provider" archive "$provider_pin" | tar -x -C "$work/provider"
git -C "$socket" archive "$socket_pin" | tar -x -C "$work/socket"
(cd "$work/provider" && CARGO_TARGET_DIR="$build/target-provider" cargo build --release --locked)
(cd "$work/socket" && CARGO_TARGET_DIR="$build/target-socket" cargo build --release --locked)
install -m 755 "$build/target-provider/release/collie-whistle" "$out/collie-whistle"
install -m 755 "$build/target-socket/release/mollysocket" "$out/colliesocket"
printf 'Provider %s\nCollieSocket %s\n' "$provider_pin" "$socket_pin"
sha256sum "$out/collie-whistle" "$out/colliesocket"
