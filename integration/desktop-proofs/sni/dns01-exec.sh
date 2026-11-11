#!/bin/sh
# lego "exec" DNS provider in RAW mode: `present -- <domain> <token> <keyAuth>`. Publish or remove the
# _acme-challenge TXT record in the test DNS stub (challtestsrv) through its management API.
# The TXT value is base64url(sha256(keyAuth)), per RFC 8555 section 8.4.
host="_acme-challenge.$3."
value=$(printf '%s' "$5" | openssl dgst -sha256 -binary | openssl base64 -A | tr '+/' '-_' | tr -d '=')
case "$1" in
  present) curl -s -X POST -d "{\"host\":\"$host\",\"value\":\"$value\"}" http://10.89.77.2:8055/set-txt ;;
  cleanup) curl -s -X POST -d "{\"host\":\"$host\"}" http://10.89.77.2:8055/clear-txt ;;
esac
