#!/bin/bash
# Runs in the "home" container. Everything reaches the world only through the ssh tunnel to sish.
cd /root; SISH=10.89.77.10
export LEGO_CA_CERTIFICATES=/minica.pem
export LEGO_SERVER=https://10.89.77.3:14000/dir LEGO_ACCEPT_TOS=true LEGO_EMAIL=home@tun.test LEGO_PATH=/root/lego
LEGO="lego run"
curl -s --cacert /minica.pem https://10.89.77.3:15000/roots/0 -o /root/pebble-root.pem   # Pebble's test root, the trust anchor for the client checks
say() { echo "== $*"; }
tun() { # tun <name> <remote-port> <local-port> [sish command]: open a reverse tunnel, report whether sish accepted it
  ssh -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null -o ExitOnForwardFailure=yes -p 2222 \
      -R "$1:$2:localhost:$3" tun@$SISH $4 > /root/tun-$1.log 2>&1 &
  echo $! > /root/tun-$1.pid; sleep 4
  if kill -0 "$(cat /root/tun-$1.pid)" 2>/dev/null; then echo "tunnel $1:$2 -> localhost:$3 UP"; else echo "tunnel $1:$2 FAILED"; fi
  sed 's/^/  ssh: /' /root/tun-$1.log
}
serve() { # serve <cert> <key> <port>: the home HTTPS server, the only place TLS ends
  python3 - "$@" 2>/dev/null <<'PY' &
import ssl, sys, http.server
c, k, p = sys.argv[1], sys.argv[2], int(sys.argv[3])
ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER); ctx.load_cert_chain(c, k)
class H(http.server.BaseHTTPRequestHandler):
    def do_GET(self): self.send_response(200); self.end_headers(); self.wfile.write(b"hello from home\n")
    def log_message(self, *a): pass
s = http.server.HTTPServer(("127.0.0.1", p), H); s.socket = ctx.wrap_socket(s.socket, server_side=True); s.serve_forever()
PY
  echo $! > /root/serve-$3.pid
}

say "A. TLS-ALPN-01 through the tunnel (lego listens on :8443 only while validating)"
tun alpn1 5001 8443 sni-proxy=true
$LEGO --domains alpn1.tun.test --tls --tls.address 127.0.0.1:8443 2>&1 | tail -6
CERT=/root/lego/certificates/alpn1.tun.test.crt; KEY=/root/lego/certificates/alpn1.tun.test.key
ls -l $CERT $KEY | sed 's/^/  /'
serve $CERT $KEY 8443; sleep 1
say "A1. what a client sees when it connects to sish:5001 with SNI alpn1.tun.test"
echo | openssl s_client -connect $SISH:5001 -servername alpn1.tun.test -CAfile /root/pebble-root.pem -verify_return_error 2>&1 | grep -E "subject=|issuer=|Verification|Verify return|Certificate chain|depth" | head -8
echo | openssl s_client -connect $SISH:5001 -servername alpn1.tun.test 2>/dev/null | openssl x509 -noout -fingerprint -sha256 -subject -issuer -ext subjectAltName | sed 's/^/  seen by client: /'
openssl x509 -in $CERT -noout -fingerprint -sha256 | sed 's/^/  home cert file:  /'
openssl x509 -in $CERT -noout -pubkey | openssl sha256 | sed 's/^/  home cert pubkey: /'
echo | openssl s_client -connect $SISH:5001 -servername alpn1.tun.test 2>/dev/null | openssl x509 -noout -pubkey | openssl sha256 | sed 's/^/  client-seen pubkey: /'
openssl pkey -in $KEY -pubout | openssl sha256 | sed 's/^/  home private key pubkey: /'
say "A2. an HTTPS request end to end"
curl -s --cacert /root/pebble-root.pem --resolve alpn1.tun.test:5001:$SISH https://alpn1.tun.test:5001/ | sed 's/^/  body: /'

say "B. name collision: a second client asks for the name that is already bound"
tun alpn1 5001 8444 sni-proxy=true
say "B2. the first tunnel still serves the original certificate"
curl -s --cacert /root/pebble-root.pem --resolve alpn1.tun.test:5001:$SISH https://alpn1.tun.test:5001/ | sed 's/^/  body: /'

say "C. HTTP-01 through the tunnel (sish HTTP port 5002)"
tun http1 80 8080
$LEGO --domains http1.tun.test --http --http.address 127.0.0.1:8080 2>&1 | tail -4
ls -l /root/lego/certificates/http1.tun.test.crt | sed 's/^/  /'

say "D. DNS-01 fallback (no tunnel needed for validation; TXT record goes to the DNS stub through its API)"
EXEC_PATH=/dns01-exec.sh EXEC_MODE=RAW $LEGO --domains dns1.tun.test --dns exec --dns.propagation.wait 3s 2>&1 | tail -4
ls -l /root/lego/certificates/dns1.tun.test.crt | sed 's/^/  /'
