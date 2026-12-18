#!/bin/sh
# Build exact Pack pins from local Git repositories. Run under appropriate resource controls.
set -eu
if [ "$#" -ne 4 ]; then
    echo 'usage: build-sidecars.sh PROVIDER_REPO SOCKET_REPO BUILD_DIR OUTPUT_DIR' >&2
    echo '       build-sidecars.sh --barkup BARKUP_REPO BUILD_DIR OUTPUT_DIR' >&2
    exit 2
fi
provider=$1 socket=$2 build=$3 out=$4
provider_pin=04eef194746aaacc36e98807fe85e7497cf56f54
socket_pin=5f1c142e19f430758f38fa7faf36a4937aa58a46
barkup_pin=c962bb08f352eb4fc450e0a1ec7bf3dc0fba39b2

check_output() {
    name=$1
    if [ -e "$out/$name" ]; then
        echo "Output already exists: $out/$name" >&2
        exit 1
    fi
}

if [ "$provider" = --barkup ]; then
    barkup=$2
    check_output collie-barkup
    git -C "$barkup" cat-file -e "$barkup_pin^{commit}"
else
    check_output collie-whistle
    check_output colliesocket
    git -C "$provider" cat-file -e "$provider_pin^{commit}"
    git -C "$socket" cat-file -e "$socket_pin^{commit}"
fi
mkdir -p "$build" "$out"
build=$(cd "$build" && pwd)
out=$(cd "$out" && pwd)
work=$(mktemp -d "$build/source.XXXXXXXX")
trap 'rm -rf "$work"' EXIT HUP INT TERM

if [ "$provider" = --barkup ]; then
    git -C "$barkup" archive "$barkup_pin" | tar -x -C "$work"
    (cd "$work" && CARGO_TARGET_DIR="$build/target-barkup" cargo build --release --locked)
    install -m 755 "$build/target-barkup/release/collie-barkup" "$out/collie-barkup"
    printf 'Collie Barkup %s\n' "$barkup_pin"
    sha256sum "$out/collie-barkup"
    exit
fi

mkdir "$work/provider" "$work/socket"
git -C "$provider" archive "$provider_pin" | tar -x -C "$work/provider"
git -C "$socket" archive "$socket_pin" | tar -x -C "$work/socket"
(cd "$work/provider" && CARGO_TARGET_DIR="$build/target-provider" cargo build --release --locked)
(cd "$work/socket" && CARGO_TARGET_DIR="$build/target-socket" cargo build --release --locked)
install -m 755 "$build/target-provider/release/collie-whistle" "$out/collie-whistle"
install -m 755 "$build/target-socket/release/mollysocket" "$out/colliesocket"
printf 'Provider %s\nCollieSocket %s\n' "$provider_pin" "$socket_pin"
sha256sum "$out/collie-whistle" "$out/colliesocket"
