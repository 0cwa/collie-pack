#!/usr/bin/env python3
"""Run real pinned sidecars and a disposable TLS proxy with synthetic data.

Run under agent-heavy, with PACK_TEST_SCRATCH, PACK_PROVIDER, PACK_SOCKET and
PACK_FIXTURE set to absolute paths. No phone or real Signal account is used.
"""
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
    def log_message(self, *args):
        pass

    def forward(self):
        connection = http.client.HTTPConnection('127.0.0.1', 18080, timeout=5)
        body = self.rfile.read(int(self.headers.get('Content-Length', '0')))
        connection.request(self.command, self.path, body=body, headers={'Content-Length': str(len(body))})
        response = connection.getresponse()
        data = response.read()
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
            fixture['subscription']['endpoint'] = origin + '/synthetic-topic'
            enrollment = root / 'enrollment.json'
            enrollment.write_text(json.dumps(fixture))
            enrollment.chmod(0o600)
            cli('import', str(enrollment))
            status = subprocess.run([str(data / 'bin/colliesocket'), '-c', str(data / 'config.toml'), 'enrollment', 'status', fixture['account_id']], check=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
            assert json.loads(status.stdout)['state'] == 'active'
            assert not list((data / 'incoming').iterdir())
            provider = subprocess.Popen([str(data / 'bin/provider')], env=dict(env, WHISTLE_LISTEN='127.0.0.1:18080'), stdout=subprocess.DEVNULL)
            wait_port(18080)
            sender = subprocess.Popen([str(data / 'bin/colliesocket'), '-c', str(data / 'config.toml'), 'server'], env=env, stdout=subprocess.DEVNULL)
            wait_port(18021)
            assert json.loads(request('/v1/health'))['healthy'] is True
            request('/synthetic-topic', b'synthetic payload')
            assert b'synthetic payload' in request('/synthetic-topic/json?poll=1')
            provider.terminate()
            provider.wait(timeout=5)
            provider = subprocess.Popen([str(data / 'bin/provider')], env=dict(env, WHISTLE_LISTEN='127.0.0.1:18080'), stdout=subprocess.DEVNULL)
            wait_port(18080)
            assert b'synthetic payload' not in request('/synthetic-topic/json?poll=1')
            assert sender.poll() is None
            print('Real pinned import, sender readiness, TLS proxy, provider publish/poll and restart loss passed; synthetic data only, no phone delivery.')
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
