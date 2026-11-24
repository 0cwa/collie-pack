#!/bin/sh
set -eu

if [ "$#" -ne 1 ] || [ ! -f "${1:-}" ]; then
    printf 'Usage: %s /path/to/dev.collie.Pack.flatpak\n' "$0" >&2
    exit 2
fi

if result=$(LC_ALL=C flatpak install --user --bundle --or-update --noninteractive --no-related -- "$1" 2>&1); then
    printf '%s\n' "$result"
elif printf '%s\n' "$result" | grep -Fxq 'Error: Failed to install bundle dev.collie.Pack: dev.collie.Pack already installed'; then
    printf 'This Pack bundle is already installed.\n'
else
    printf '%s\n' "$result" >&2
    exit 1
fi
flatpak info --user app/dev.collie.Pack/x86_64/master
