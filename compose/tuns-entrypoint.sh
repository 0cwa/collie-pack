#!/bin/sh
set -eu
umask 077
key=/run/tuns-key
cp /run/secrets/tuns_ed25519 "$key"
chown 65532:65532 "$key"
if [ "$#" -eq 0 ]; then
    set -- \
        -F /dev/null -N -T \
        -o IdentitiesOnly=yes \
        -o BatchMode=yes \
        -o StrictHostKeyChecking=yes \
        -o UserKnownHostsFile=/run/tuns/known_hosts \
        -o GlobalKnownHostsFile=/dev/null \
        -o ExitOnForwardFailure=yes \
        -o ServerAliveInterval=30 \
        -R "${TUNS_NAME:-collie}:80:whistle:8080" \
        tuns.sh
fi
exec su-exec 65532:65532 ssh -i "$key" "$@"
