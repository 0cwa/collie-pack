#!/bin/bash
# Proof 2: a certificate obtained at home through sish SNI passthrough, all local.
# usage: run.sh [workdir]   needs podman; images are pinned by digest below. Writes evidence to $WORK/evidence.txt.
set -u
WORK=${1:-$PWD/sni-work}; mkdir -p "$WORK"; EV=$WORK/evidence.txt; : > "$EV"
SISH=docker.io/antoniomika/sish@sha256:475a4943def8fdb3f28b5c58fa26ba74009266981e049cd125fdac9916cd8f44
PEBBLE=ghcr.io/letsencrypt/pebble@sha256:0c81f05db371f436c97fb894bd6d2ab8fc9c8e2ce40f8bef8a8e15941bcd75ef
CHALL=ghcr.io/letsencrypt/pebble-challtestsrv@sha256:0152c8cb506e2ecba2900ed47d23932e27e3e6575a7d2c8ef93c7719ee3dea4c
LEGO=docker.io/goacme/lego@sha256:6f1583fc026a455ea46a7a5858c576105bb69c2e2de69db391cab7f14750350c
HOMEIMG=${HOMEIMG:-localhost/collie-desktop-proofs:2}   # any image with ssh, openssl, python3
NET=dpsni; P=dpsni
HERE=$(cd "$(dirname "$0")" && pwd)
say() { echo "== $*" | tee -a "$EV"; }
rec() { "$@" 2>&1 | tee -a "$EV"; }
cleanup() { podman rm -f ${P}-sish ${P}-pebble ${P}-chall ${P}-home >/dev/null 2>&1; podman network rm $NET >/dev/null 2>&1; }
cleanup; trap cleanup EXIT
podman network create --subnet 10.89.77.0/24 $NET >/dev/null
R="--memory 1g --cpus 2 --network $NET"
podman run -d --name ${P}-chall $R --ip 10.89.77.2 $CHALL -defaultIPv4 10.89.77.10 -defaultIPv6 "" -http01 "" -https01 "" -tlsalpn01 "" -doh "" >/dev/null
# Pebble's bundled certificate only covers 127.0.0.1, so give it one for its address on the test network, signed by Pebble's own test CA.
mkdir -p "$WORK/pebble"; id=$(podman create $PEBBLE); podman cp $id:/test/certs/pebble.minica.pem "$WORK/pebble/"; podman cp $id:/test/certs/pebble.minica.key.pem "$WORK/pebble/"
podman cp $id:/test/config/pebble-config.json "$WORK/pebble/"; podman rm $id >/dev/null
openssl req -new -newkey ec -pkeyopt ec_paramgen_curve:prime256v1 -nodes -keyout "$WORK/pebble/key.pem" -subj /CN=pebble -out "$WORK/pebble/csr.pem" 2>/dev/null
printf 'subjectAltName=IP:10.89.77.3,DNS:pebble,DNS:localhost\n' > "$WORK/pebble/ext"
openssl x509 -req -in "$WORK/pebble/csr.pem" -CA "$WORK/pebble/pebble.minica.pem" -CAkey "$WORK/pebble/pebble.minica.key.pem" -CAcreateserial -days 30 -extfile "$WORK/pebble/ext" -out "$WORK/pebble/cert.pem" 2>/dev/null
sed -i 's#test/certs/localhost/cert.pem#/pb/cert.pem#; s#test/certs/localhost/key.pem#/pb/key.pem#' "$WORK/pebble/pebble-config.json"
chmod 644 "$WORK"/pebble/*
podman run -d --name ${P}-pebble $R --ip 10.89.77.3 -v "$WORK/pebble:/pb:ro,Z" -e PEBBLE_VA_NOSLEEP=1 $PEBBLE -config /pb/pebble-config.json -dnsserver 10.89.77.2:8053 >/dev/null
# sish: SNI proxy on the HTTPS port (5001 is where Pebble's TLS-ALPN-01 validation connects), HTTP on 5002 (Pebble's HTTP-01 port).
# --force-requested-subdomains --force-requested-ports --bind-random-ports=false makes a taken name fail; --bind-random-subdomains=false keeps sish from inventing names.
# No certificates or keys are given to sish: it has no ACME config and no --https-certificate-directory content.
podman run -d --name ${P}-sish $R --ip 10.89.77.10 $SISH --domain tun.test --ssh-address :2222 --http-address :5002 --https-address :5001 \
  --https --sni-proxy --sni-proxy-https --authentication=false --verify-dns=false --bind-random-subdomains=false --force-requested-subdomains --force-requested-ports --bind-random-ports=false \
  --private-keys-directory /keys --admin-console=false --debug >/dev/null
podman run -d --name ${P}-home $R --ip 10.89.77.20 $HOMEIMG sleep infinity >/dev/null
sleep 3
cp "$WORK/pebble/pebble.minica.pem" "$WORK/minica.pem"
podman cp ${P}-chall:/app "$WORK/challtestsrv" 2>/dev/null
LEGOBIN=$WORK/lego; id=$(podman create $LEGO); podman cp $id:/lego "$LEGOBIN"; podman rm $id >/dev/null
podman cp "$LEGOBIN" ${P}-home:/usr/local/bin/lego; podman cp "$WORK/minica.pem" ${P}-home:/minica.pem; chmod +x "$LEGOBIN"
podman cp "$HERE/home.sh" ${P}-home:/home.sh; podman cp "$HERE/dns01-exec.sh" ${P}-home:/dns01-exec.sh
say "versions"; rec podman exec ${P}-sish /app/app --version; rec podman exec ${P}-home lego --version
podman exec ${P}-home bash /home.sh 2>&1 | tee -a "$EV"
say "sish container: every file it wrote, and any private key or certificate in its filesystem"
rec podman diff ${P}-sish
podman export ${P}-sish | tar -tv | grep -iE '\.(pem|key|crt)$|ssh_key|/ssl/|/keys/' | grep -v zoneinfo | tee -a "$EV"
echo "(files above matching key/cert patterns; sish image ships none for the tunnel names)" | tee -a "$EV"
say "sish command line and environment (no certificate or ACME options)"
rec podman inspect ${P}-sish --format '{{.Path}} {{join .Args " "}}'
say "sish log excerpt"; podman logs ${P}-sish 2>&1 | grep -E "level=(INFO|ERROR)" | grep -v "server state" | tail -40 | tee -a "$EV"
cp "$EV" "$WORK/evidence.final.txt"
sed -e "s/\x1b\[[0-9;]*m//g" "$EV" > "$HERE/../results/sni-evidence.txt" 2>/dev/null || true
