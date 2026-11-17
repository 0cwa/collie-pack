#!/usr/bin/env python3
"""Run real pinned sidecars and a disposable TLS proxy with synthetic data.

Run under agent-heavy, with PACK_TEST_SCRATCH, PACK_PROVIDER, PACK_SOCKET and
PACK_FIXTURE set to absolute paths. No phone or real Signal account is used.
"""
import base64
import contextlib
import http.client
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import socket
import ssl
import subprocess
import tempfile
import threading
import time
import urllib.request
import urllib.error

HERE = Path(__file__).resolve().parent
SCRATCH = Path(os.environ['PACK_TEST_SCRATCH'])
PROVIDER = os.environ['PACK_PROVIDER']
SENDER = os.environ['PACK_SOCKET']
FIXTURE = Path(os.environ['PACK_FIXTURE'])


def wait_port(port):
    for _ in range(100):
        try:
            with socket.create_connection(('127.0.0.1', port), timeout=.2):
                return
        except OSError:
            time.sleep(.1)
    raise RuntimeError('loopback service did not start')


class Proxy(BaseHTTPRequestHandler):
    posts = []

    def log_message(self, *args):
        pass

    def forward(self):
        connection = http.client.HTTPConnection('127.0.0.1', 18080, timeout=5)
        body = self.rfile.read(int(self.headers.get('Content-Length', '0')))
        connection.request(self.command, self.path, body=body, headers={k: v for k, v in self.headers.items() if k.lower() not in ('host', 'connection')})
        response = connection.getresponse()
        data = response.read()
        if self.command == 'POST':
            self.posts.append((self.path, body, response.status))
        self.send_response(response.status)
        for key, value in response.getheaders():
            if key.lower() not in ('connection', 'transfer-encoding', 'content-length'):
                self.send_header(key, value)
        self.send_header('Content-Length', str(len(data)))
        self.end_headers()
        self.wfile.write(data)
        connection.close()

    do_GET = forward
    do_POST = forward


def main():
    SCRATCH.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=SCRATCH) as temp:
        root = Path(temp)
        home = root / 'home'
        home.mkdir()
        env = dict(os.environ, HOME=str(home))
        cert, key = root / 'cert.pem', root / 'key.pem'
        subprocess.run(['openssl', 'req', '-x509', '-newkey', 'rsa:2048', '-nodes', '-days', '1',
                        '-subj', '/CN=localhost', '-addext', 'subjectAltName=DNS:localhost',
                        '-keyout', str(key), '-out', str(cert)], check=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        for port in (18080, 18021):
            with socket.socket() as probe:
                probe.bind(('127.0.0.1', port))
        proxy = ThreadingHTTPServer(('127.0.0.1', 0), Proxy)
        tls = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        tls.load_cert_chain(cert, key)
        proxy.socket = tls.wrap_socket(proxy.socket, server_side=True)
        thread = threading.Thread(target=proxy.serve_forever, daemon=True)
        thread.start()
        origin = f'https://localhost:{proxy.server_port}'
        ctx = ssl.create_default_context(cafile=str(cert))
        def request(path, body=None):
            with urllib.request.urlopen(origin + path, data=body, context=ctx, timeout=5) as response:
                return response.read()
        def cli(*args):
            return subprocess.run([str(HERE / 'pack-host'), *args], env=env, check=True)
        provider = sender = None
        try:
            cli('install', '--origin', origin, '--provider', PROVIDER, '--socket', SENDER)
            data = home / '.local/share/collie-pack-host'
            fixture = json.loads(FIXTURE.read_text())
            fixture['subscription']['endpoint'] = origin + '/synthetic-topic?up=1'
            enrollment = root / 'enrollment.json'
            enrollment.write_text(json.dumps(fixture))
            enrollment.chmod(0o600)
            # Probe the real sender's safe warning with synthetic redaction canaries.
            invalid = dict(fixture)
            invalid['subscription'] = dict(fixture['subscription'], endpoint='https://wrong.invalid/ENDPOINT-CANARY?up=1')
            rejected = root / 'rejected.json'
            rejected.write_text(json.dumps(invalid))
            rejected.chmod(0o600)
            diagnostics = dict(env, RUST_LOG='warn,mollysocket::server::connections=info')
            unit = (home / '.config/systemd/user/collie-pack-socket.service').read_text()
            assert 'Environment=RUST_LOG=' + diagnostics['RUST_LOG'] in unit
            probe = subprocess.run([str(data / 'bin/colliesocket'), '-c', str(data / 'config.toml'), 'enrollment', 'import', '--file', str(rejected)], env=diagnostics, capture_output=True)
            assert probe.returncode != 0 and b'endpoint_not_allowed' in probe.stderr, (probe.returncode, probe.stdout, probe.stderr)
            assert b'ENDPOINT-CANARY' not in probe.stdout + probe.stderr and fixture['password'].encode() not in probe.stdout + probe.stderr
            cli('import', str(enrollment))
            status = subprocess.run([str(data / 'bin/colliesocket'), '-c', str(data / 'config.toml'), 'enrollment', 'status', fixture['account_id']], check=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
            assert json.loads(status.stdout)['state'] == 'active'
            assert not list((data / 'incoming').iterdir())
            provider = subprocess.Popen([str(data / 'bin/provider')], env=dict(env, WHISTLE_LISTEN='127.0.0.1:18080'), stdout=subprocess.DEVNULL)
            wait_port(18080)
            assert json.loads(request('/v1/health'))['healthy'] is True
            # The provider must reject arbitrary non-UTF-8 without its UP flag.
            try:
                request('/synthetic-topic', b'\xff\xfe')
                raise AssertionError('provider accepted binary without up=1')
            except urllib.error.HTTPError as error:
                assert error.code == 400
            # The CLI emits a real encrypted wake without a real Signal connection.
            # The disposable CA is trusted only by this test process.
            sender_env = dict(env, SSL_CERT_FILE=str(cert))
            command = [str(data / 'bin/colliesocket'), '-c', str(data / 'config.toml')]
            queued = subprocess.run(command + ['push', 'wake', fixture['account_id']], env=sender_env, check=True, capture_output=True)
            assert json.loads(queued.stdout)['queued'] is True
            drained = subprocess.run(command + ['push', 'drain', '--once'], env=sender_env, check=True, capture_output=True)
            assert json.loads(drained.stdout)['processed'] is True
            posts = [p for p in Proxy.posts if p[0] == '/synthetic-topic?up=1']
            assert len(posts) == 1 and posts[0][2] == 200, 'sender did not reach provider through trusted TLS'
            encrypted = posts[0][1]
            assert len(encrypted) == 4096 and encrypted[16:20] == (4096).to_bytes(4, 'big')
            messages = [json.loads(line) for line in request('/synthetic-topic/json?poll=1').splitlines()]
            assert len(messages) == 1 and messages[0]['encoding'] == 'base64'
            assert base64.b64decode(messages[0]['message']) == encrypted
            sender = subprocess.Popen(command + ['server'], env=dict(env, RUST_LOG='warn,mollysocket::server::connections=info'), stdout=subprocess.DEVNULL)
            wait_port(18021)
            provider.terminate()
            provider.wait(timeout=5)
            provider = subprocess.Popen([str(data / 'bin/provider')], env=dict(env, WHISTLE_LISTEN='127.0.0.1:18080'), stdout=subprocess.DEVNULL)
            wait_port(18080)
            assert not request('/synthetic-topic/json?poll=1').strip()
            assert sender.poll() is None
            print('Real pinned sender encrypted wake through TLS and provider, byte-for-byte polling, sender readiness and restart loss passed; synthetic data only, no phone delivery.')
        finally:
            for proc in (sender, provider):
                if proc is not None and proc.poll() is None:
                    proc.terminate()
                    with contextlib.suppress(subprocess.TimeoutExpired):
                        proc.wait(timeout=5)
                    if proc.poll() is None:
                        proc.kill()
                        proc.wait()
            proxy.shutdown()
            proxy.server_close()
            thread.join()


if __name__ == '__main__':
    main()
