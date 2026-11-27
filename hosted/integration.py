#!/usr/bin/env python3
"""Run real pinned sidecars and a disposable TLS proxy with synthetic data.

Run under agent-heavy, with PACK_TEST_SCRATCH, PACK_PROVIDER, PACK_SOCKET and
PACK_FIXTURE set to absolute paths. Set PACK_BARKUP to the pinned binary to
include Barkup. No phone or real Signal account is used.
"""
import base64
from concurrent.futures import ThreadPoolExecutor
import configparser
import contextlib
from datetime import datetime, timezone
import http.client
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import shlex
import socket
import ssl
import subprocess
import sys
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
BARKUP = os.environ.get('PACK_BARKUP')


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


def barkup_proof(root, env, provider, provider_token, push_ready):
    bind = '127.0.0.1:18082'
    unit = Path(env['HOME']) / '.config/systemd/user/collie-pack-barkup.service'
    backup = Path(env['HOME']) / '.local/share/collie-pack-barkup'
    assert not unit.exists() and not backup.exists()
    with socket.socket() as probe:
        probe.bind(('127.0.0.1', 18082))

    # Model the user manager: launch the generated ExecStart and expose its
    # MainPID. The proof never changes the host's real user units.
    fake_bin = root / 'barkup-fixture-bin'
    fake_bin.mkdir()
    systemctl = fake_bin / 'systemctl'
    systemctl.write_text(
        '#!/bin/sh\n'
        'test "$*" = "--user show --property=MainPID --value collie-pack-barkup.service" || exit 2\n'
        'printf "%s\\n" "$PACK_TEST_MAINPID"\n'
    )
    systemctl.chmod(0o700)
    inherited = 'synthetic-inherited-bearer'
    env = dict(env, PATH=f'{fake_bin}:{env["PATH"]}', PACK_TEST_MAINPID='0',
               BARKUP_TOKEN=inherited, BARKUP_TOKEN_FILE=str(root / 'missing-token'),
               BARKUP_BIND='0.0.0.0:18083', BARKUP_DATA=str(root / 'wrong-data'),
               BARKUP_STATE_DIR=str(root / 'wrong-state'))

    def command(*args):
        return subprocess.run([str(HERE / 'pack-host'), 'barkup', *args], env=env,
                              capture_output=True, check=False)

    def request(method, path, *, body=None, token=None):
        headers = {'Authorization': f'Bearer {token}'} if token else {}
        if isinstance(body, dict):
            body = json.dumps(body).encode()
            headers['Content-Type'] = 'application/json'
        connection = http.client.HTTPConnection('127.0.0.1', 18082, timeout=3)
        try:
            connection.request(method, path, body=body, headers=headers)
            response = connection.getresponse()
            return response.status, response.read()
        finally:
            connection.close()

    def install(binary=BARKUP):
        result = command('install', '--binary', str(binary))
        assert result.returncode == 0, result.stderr

    assert command('pair').returncode != 0
    install()
    assert command('pair').returncode != 0
    assert not (backup / 'state/.devices.json').exists()
    log = root / 'barkup.log'

    class WrongHealth(BaseHTTPRequestHandler):
        def do_GET(self):
            self.send_response(200)
            self.end_headers()
            self.wfile.write(b'{"ready":true}')

        def log_message(self, *args):
            pass

    with ThreadingHTTPServer(('127.0.0.1', 18082), WrongHealth) as wrong:
        thread = threading.Thread(target=wrong.serve_forever)
        thread.start()
        try:
            env['PACK_TEST_MAINPID'] = str(provider.pid)
            assert request('GET', '/health')[0] == 200
            assert command('status').returncode != 0
            assert command('pair').returncode != 0
        finally:
            wrong.shutdown()
            thread.join()
            env['PACK_TEST_MAINPID'] = '0'

    @contextlib.contextmanager
    def service():
        config = configparser.ConfigParser(interpolation=None, strict=False)
        config.read(unit)
        service_env = dict(env)
        # ConfigParser keeps only the last repeated Environment entry.
        for line in unit.read_text().splitlines():
            if line.startswith('Environment='):
                key, value = line.removeprefix('Environment=').split('=', 1)
                service_env[key] = value
        for name in config['Service']['UnsetEnvironment'].split():
            service_env.pop(name, None)
        with log.open('ab') as output:
            process = subprocess.Popen(shlex.split(config['Service']['ExecStart']), env=service_env,
                                       umask=int(config['Service']['UMask'], 8),
                                       stdout=output, stderr=output)
            env['PACK_TEST_MAINPID'] = str(process.pid)
            try:
                wait_port(18082)
                assert process.poll() is None
                assert command('status').stdout == f'Barkup ready at http://{bind}\n'.encode()
                yield
            finally:
                process.terminate()
                try:
                    process.wait(timeout=10)
                except subprocess.TimeoutExpired:
                    process.kill()
                    process.wait()
                    raise
                finally:
                    env['PACK_TEST_MAINPID'] = '0'

    snapshot = '/v1/snapshots/2026-01-02-03-04-05'
    members = {'metadata': b'\x00synthetic metadata', 'main': b'\x01synthetic archive', 'files': b''}
    with service():
        assert request('GET', '/health') == (200, b'{"ready":true}')
        listeners = []
        for table in ('tcp', 'tcp6'):
            for line in Path(f'/proc/net/{table}').read_text().splitlines()[1:]:
                fields = line.split()
                if fields[3] == '0A' and int(fields[1].split(':')[1], 16) in (18082, 18083):
                    listeners.append(fields[1])
        host, port = bind.split(':')
        ipv4 = int.from_bytes(socket.inet_aton(host), sys.byteorder)
        assert listeners == [f'{ipv4:08X}:{int(port):04X}']
        assert request('GET', '/v1/snapshots')[0] == 401
        for token in (provider_token, inherited, 'wrong-token'):
            assert request('GET', '/v1/snapshots', token=token)[0] == 403
        result = command('pair')
        assert result.returncode == 0, result.stderr
        offer = json.loads(result.stdout)
        assert set(offer) == {'collie_barkup_pairing', 'url', 'token', 'expires_at'}
        assert offer['collie_barkup_pairing'] == 1 and offer['url'] == 'http://' + bind
        expires = datetime.fromisoformat(offer['expires_at'])
        assert 580 < (expires - datetime.now(timezone.utc)).total_seconds() <= 600
        redeem = {'token': offer['token'], 'label': 'Hosted integration fixture'}
        with ThreadPoolExecutor(max_workers=2) as executor:
            attempts = list(executor.map(lambda _: request('POST', '/v1/pair/redeem', body=redeem), range(2)))
        assert sorted(code for code, _ in attempts) == [200, 403]
        device_token = json.loads(next(body for code, body in attempts if code == 200))['token']
        assert request('GET', '/v1/snapshots', token=offer['token'])[0] == 403
        assert request('POST', snapshot, token=device_token)[0] == 201
        for member, value in members.items():
            assert request('PUT', f'{snapshot}/{member}', body=value, token=device_token)[0] == 204
        assert request('POST', f'{snapshot}/finalize', token=device_token)[0] == 201
        # Until a restart, pair with the serving executable even after an
        # upgrade has selected a different release for the next start.
        replacement = root / 'replacement-barkup'
        replacement.write_text('#!/bin/sh\nexit 88\n')
        replacement.chmod(0o700)
        install(replacement)
        assert command('pair').returncode == 0
        install()
        assert push_ready()

    def restore():
        for member, value in members.items():
            assert request('GET', f'{snapshot}/{member}', token=device_token) == (200, value)

    with service():
        restore()
    # A disabled unit may remain on disk. No process means no new offers.
    assert unit.is_file() and command('pair').returncode != 0
    assert push_ready()
    with service():
        restore()
        assert push_ready()
    auth = backup / 'state/.devices.json'
    assert auth.stat().st_mode & 0o777 == 0o600
    for token in (offer['token'], device_token, provider_token, inherited):
        assert all(token.encode() not in path.read_bytes() for path in (auth, log, unit))
    assert not (root / 'wrong-data').exists() and not (root / 'wrong-state').exists()
    print('Barkup opt-in, loopback readiness, device-only auth, one-use pairing, restart, disable and byte-for-byte restore passed alongside push.')


def main():
    SCRATCH.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=SCRATCH) as temp:
        root = Path(temp)
        actual_home = root / 'actual-home'
        actual_home.mkdir()
        home = root / 'home'
        home.symlink_to(actual_home, target_is_directory=True)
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
        def request(path, body=None, token=None):
            headers = {'Authorization': 'Bearer ' + token} if token else {}
            req = urllib.request.Request(origin + path, data=body, headers=headers)
            with urllib.request.urlopen(req, context=ctx, timeout=5) as response:
                return response.read()
        def cli(*args):
            return subprocess.run([str(HERE / 'pack-host'), *args], env=env, check=True)
        provider = sender = None
        try:
            cli('install', '--origin', origin, '--provider', PROVIDER, '--socket', SENDER)
            data = home / '.local/share/collie-pack-host'
            token = (data / 'provider.env').read_text().strip().removeprefix('WHISTLE_TOKEN=')
            config_path = data / 'config.toml'
            installed_config = config_path.read_text()
            expected_rule = 'required_endpoint_queries = [' + json.dumps(origin + '/?up=1') + ']'
            assert expected_rule in installed_config.splitlines()
            # Keep this proof entirely local, including while the server is running.
            config_path.write_text(installed_config.replace('push_only = false', 'push_only = true'))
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
            provider = subprocess.Popen([str(data / 'bin/provider')], env=dict(env, WHISTLE_LISTEN='127.0.0.1:18080', WHISTLE_TOKEN=token), stdout=subprocess.DEVNULL)
            wait_port(18080)
            assert json.loads(request('/v1/health'))['healthy'] is True
            try:
                request('/auth-check/json?poll=1')
            except urllib.error.HTTPError as error:
                assert error.code == 403
            else:
                raise AssertionError('Anonymous subscription unexpectedly succeeded')
            # Exercise the pinned sender's policy against the real provider using
            # independent databases and synthetic credentials only. The proxy
            # forwards the request target unchanged, including its query.
            cases = [
                ('plain', '?up=1', True),
                ('encoded', '?%75p=1', True),
                ('semicolon', '?up=1&x=0;up=0', True),
                ('missing', '', False),
                ('wrong', '?up=0', False),
                ('duplicate', '?up=1&up=1', False),
                ('encoded-duplicate', '?%75p=1&up=0', False),
            ]
            for index, (label, query, allowed) in enumerate(cases):
                case_dir = root / ('case-' + str(index))
                case_dir.mkdir(mode=0o700)
                # The provider receives binary directly through the same HTTPS proxy.
                try:
                    request('/probe-' + str(index) + query, b'\xff\xfe')
                    provider_status = 200
                except urllib.error.HTTPError as error:
                    provider_status = error.code
                assert (provider_status == 200) == allowed, (label, provider_status)
                assert Proxy.posts[-1][0] == '/probe-' + str(index) + query
                base_config = (data / 'config.toml').read_text().splitlines()
                case_config = case_dir / 'config.toml'
                case_config.write_text('\n'.join(
                    'db = ' + json.dumps(str(case_dir / 'state.sqlite')) if line.startswith('db = ') else line
                    for line in base_config) + '\n')
                case_config.chmod(0o600)
                cmd = [str(data / 'bin/colliesocket'), '-c', str(case_config)]
                subprocess.run(cmd + ['migrate'], env=env, check=True, capture_output=True)
                case_fixture = json.loads(FIXTURE.read_text())
                case_fixture['subscription']['endpoint'] = origin + '/policy-' + str(index) + query
                case_file = case_dir / 'enrollment.json'
                case_file.write_text(json.dumps(case_fixture))
                case_file.chmod(0o600)
                imported = subprocess.run(cmd + ['enrollment', 'import', '--file', str(case_file)], env=env, capture_output=True)
                assert (imported.returncode == 0) == allowed, label
                if not allowed:
                    assert b'endpoint_not_allowed' in imported.stderr, label
                    continue
                sender_env = dict(env, SSL_CERT_FILE=str(cert))
                subprocess.run(cmd + ['push', 'wake', case_fixture['account_id']], env=sender_env, check=True, capture_output=True)
                subprocess.run(cmd + ['push', 'drain', '--once'], env=sender_env, check=True, capture_output=True)
                post = Proxy.posts[-1]
                assert post[0] == '/policy-' + str(index) + query and post[2] == 200, label
                assert len(post[1]) == 4096, label
            # Simulate an existing installation whose endpoint predates the rule.
            # An identical import may replay its earlier receipt, but a new send
            # must be checked against the currently enabled policy.
            old_dir = root / 'preexisting'
            old_dir.mkdir(mode=0o700)
            old_config = old_dir / 'config.toml'
            old_lines = (data / 'config.toml').read_text().splitlines()
            old_config.write_text('\n'.join(
                'db = ' + json.dumps(str(old_dir / 'state.sqlite')) if line.startswith('db = ') else line
                for line in old_lines if not line.startswith('required_endpoint_queries = ')) + '\n')
            old_config.chmod(0o600)
            old_cmd = [str(data / 'bin/colliesocket'), '-c', str(old_config)]
            subprocess.run(old_cmd + ['migrate'], env=env, check=True, capture_output=True)
            old_fixture = json.loads(FIXTURE.read_text())
            old_fixture['subscription']['endpoint'] = origin + '/preexisting-topic'
            old_file = old_dir / 'enrollment.json'
            old_file.write_text(json.dumps(old_fixture))
            old_file.chmod(0o600)
            subprocess.run(old_cmd + ['enrollment', 'import', '--file', str(old_file)], env=env, check=True, capture_output=True)
            with old_config.open('a') as config:
                config.write(expected_rule + '\n')
            # Identical receipt replay does not change enrollment state.
            subprocess.run(old_cmd + ['enrollment', 'import', '--file', str(old_file)], env=env, check=True, capture_output=True)
            sender_env = dict(env, SSL_CERT_FILE=str(cert), RUST_LOG='warn')
            subprocess.run(old_cmd + ['push', 'wake', old_fixture['account_id']], env=sender_env, check=True, capture_output=True)
            before = len(Proxy.posts)
            blocked = subprocess.run(old_cmd + ['push', 'drain', '--once'], env=sender_env, check=True, capture_output=True)
            assert json.loads(blocked.stdout)['processed'] is True
            assert len(Proxy.posts) == before and b'endpoint_not_allowed' in blocked.stderr
            assert old_fixture['password'].encode() not in blocked.stderr
            print('Preexisting missing-query receipt replayed; current-policy send was blocked before the proxy.')
            print('Socket query policy and pinned-provider parser cases passed through the local query-preserving TLS proxy.')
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
            messages = [json.loads(line) for line in request('/synthetic-topic/json?poll=1', token=token).splitlines()]
            assert len(messages) == 1 and messages[0]['encoding'] == 'base64'
            assert base64.b64decode(messages[0]['message']) == encrypted
            sender = subprocess.Popen(command + ['server'], env=dict(env, RUST_LOG='warn,mollysocket::server::connections=info'), stdout=subprocess.DEVNULL)
            wait_port(18021)
            provider.terminate()
            provider.wait(timeout=5)
            provider = subprocess.Popen([str(data / 'bin/provider')], env=dict(env, WHISTLE_LISTEN='127.0.0.1:18080'), stdout=subprocess.DEVNULL)
            wait_port(18080)
            assert not request('/synthetic-topic/json?poll=1', token=token).strip()
            assert sender.poll() is None
            print('Supplied sender encrypted wake through TLS and provider, byte-for-byte polling, sender readiness and restart loss passed; synthetic data only, no phone delivery.')
            if BARKUP:
                barkup_proof(root, env, provider, token,
                             lambda: sender.poll() is None and json.loads(request('/v1/health'))['healthy'])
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
