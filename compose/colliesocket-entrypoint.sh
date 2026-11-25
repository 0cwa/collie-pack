#!/bin/sh
set -eu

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
exec /usr/local/bin/colliesocket -c /etc/collie-pack/colliesocket.toml server
