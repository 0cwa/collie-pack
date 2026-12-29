#!/bin/sh
set -eu
umask 077

# Strip inherited COLLIESOCKET_* and stray MOLLY_* overrides case-insensitively
# (matching Figment's Env provider) before applying Pack's policy.
for var in $(env | awk -F= '$1 ~ /^[A-Za-z_][A-Za-z0-9_]*$/ { key = toupper($1); if (key ~ /^(COLLIESOCKET|MOLLY)_/) print $1 }'); do
    unset "$var"
done

if [ "${ALLOW_EXTERNAL_ENDPOINTS:-false}" = "true" ]; then
    unset MOLLY_ALLOWED_ENDPOINTS MOLLY_REQUIRED_ENDPOINT_QUERIES
else
    origin=${PUSH_ORIGIN:?PUSH_ORIGIN must be an HTTPS origin}
    case "$origin" in
        https://*) authority=${origin#https://} ;;
        *) echo 'PUSH_ORIGIN must start with https://' >&2; exit 2 ;;
    esac
    case "$authority" in
        ''|*/*|*@*|*'?'*|*'#'*|*[!A-Za-z0-9._:-]*)
            echo 'PUSH_ORIGIN must be an HTTPS origin without credentials, path, query or fragment' >&2
            exit 2
            ;;
    esac
    MOLLY_ALLOWED_ENDPOINTS="[\"$origin\"]"
    MOLLY_REQUIRED_ENDPOINT_QUERIES="[\"$origin/?up=1\"]"
    export MOLLY_ALLOWED_ENDPOINTS MOLLY_REQUIRED_ENDPOINT_QUERIES
fi

export MOLLY_WEBSERVER=false
socket=/usr/local/bin/colliesocket
config=/etc/collie-pack/colliesocket.toml
state=/var/lib/collie-pack/colliesocket
vapid=$state/vapid.key

if [ "$#" -eq 0 ]; then
    set -- server
fi

if [ "$1" = server ]; then
    (
        # Lock the shared state directory while the first complete key is published.
        flock -x 9
        if [ ! -e "$vapid" ] && [ ! -L "$vapid" ]; then
            key=$(mktemp "$state/.vapid.XXXXXXXX")
            trap 'rm -f "$key"' EXIT
            trap 'exit 1' HUP INT TERM
            "$socket" -c /dev/null vapid generate > "$key"
            test -s "$key"
            mv "$key" "$vapid"
        fi
    ) 9<"$state"
fi

exec "$socket" -c "$config" "$@"
