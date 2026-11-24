#!/bin/sh
set -eu

if [ "$#" -ne 1 ] || [ ! -f "${1:-}" ]; then
    printf 'Usage: %s /path/to/dev.collie.Pack.flatpak\n' "$0" >&2
    exit 2
fi

ref=app/dev.collie.Pack/x86_64/master
scratch=$(mktemp -d)
trap 'rm -rf -- "$scratch"' EXIT
# Check the same bytes that will be passed to the real installation.
bundle="$scratch/bundle.flatpak"
cp -- "$1" "$bundle"
commit=$(
    export FLATPAK_USER_DIR="$scratch/flatpak" XDG_CACHE_HOME="$scratch/cache"
    export XDG_CONFIG_HOME="$scratch/config" XDG_DATA_HOME="$scratch/data"
    flatpak install --user --bundle --noninteractive --no-deps --no-related -- "$bundle" > /dev/null || exit 1
    flatpak info --user --show-commit "$ref" 2>/dev/null
) || {
    printf 'Expected a bundle for %s.\n' "$ref" >&2
    exit 1
}

installed=$(flatpak info --user --show-commit "$ref" 2>/dev/null) || installed=
if [ "$installed" = "$commit" ]; then
    printf 'This Pack bundle is already installed.\n'
else
    flatpak install --user --bundle --or-update --noninteractive --no-related -- "$bundle"
    test "$(flatpak info --user --show-commit "$ref")" = "$commit"
fi
flatpak info --user "$ref"
