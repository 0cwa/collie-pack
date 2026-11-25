#!/bin/sh
set -eu
umask 077
key=/run/tuns-key
cp /run/secrets/tuns_ed25519 "$key"
chown 65532:65532 "$key"
exec su-exec 65532:65532 ssh -i "$key" "$@"
