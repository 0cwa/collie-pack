#!/usr/bin/env python3
"""Synthetic fake-Signal control updates through pinned sidecars and local TLS.

Requires a Socket test-signal debug build, the pinned provider, and a git archive
of the pinned Socket revision. No real Signal account or phone is involved.
"""
import base64
import contextlib
import importlib.util
import json
import os
import signal as signals
from pathlib import Path
import sqlite3
import ssl
import subprocess
import tarfile
import tempfile
import threading
import time
import urllib.request
import uuid
from http.server import ThreadingHTTPServer

if not __debug__:
    raise RuntimeError('Run without Python optimization; proof checks require assertions')

from cryptography.hazmat.primitives.ciphers.aead import AESGCM

PIN = 'a1a27c13bceb292a9b618aa08b517374df95866e'
HERE = Path(__file__).resolve().parent
SCRATCH = Path(os.environ['PACK_TEST_SCRATCH'])
SENDER = os.environ['PACK_SOCKET']
PROVIDER = os.environ['PACK_PROVIDER']
ARCHIVE = Path(os.environ['PACK_SOCKET_ARCHIVE'])


def module_from(path, name):
    spec = importlib.util.spec_from_file_location(name, path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def frame(account, device, epoch, key, endpoint, p256dh, auth):
    header = (b'COLLIESOCKET-CTRL' + bytes([2]) + uuid.UUID(account).bytes
              + device.to_bytes(4, 'big') + epoch.to_bytes(8, 'big'))
    nonce = os.urandom(12)
    body = json.dumps({'endpoint': endpoint, 'p256dh': p256dh, 'auth': auth}, separators=(',', ':')).encode()
    return header + nonce + AESGCM(key).encrypt(nonce, body, header)


def main():
    def terminate(signum, frame):
        raise SystemExit(128 + signum)
    signals.signal(signals.SIGTERM, terminate)
    os.umask(0o077)
    SCRATCH.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=SCRATCH) as temp:
        root = Path(temp)
        home = root / 'home'
        home.mkdir(mode=0o700)
        # Load the upstream fixture and independent decryptor from the exact pin.
        with tarfile.open(ARCHIVE) as archive:
            if archive.pax_headers.get('comment') != PIN:
                raise ValueError('Socket archive must be made with git archive at the hosted pin')
            paths = {
                'fake_signal.py': 'tests/fake_signal.py',
                'checker.py': 'crates/colliesocket-push/tools/check_fixtures.py',
                'metadata.json': 'crates/colliesocket-push/fixtures/metadata.json',
                'fixture.json': 'contracts/encrypted-push/v3/fixtures/enrollment-keyed-v3.json',
            }
            for dest, name in paths.items():
                source = archive.extractfile(name)
                if source is None:
                    raise ValueError('Socket archive is missing a test fixture')
                (root / dest).write_bytes(source.read())
        fake = module_from(root / 'fake_signal.py', 'fake_signal_fixture')
        checker = module_from(root / 'checker.py', 'sender_checker')
        metadata = json.loads((root / 'metadata.json').read_text())
        if metadata.get('synthetic') is not True:
            raise ValueError('Only the synthetic Socket test fixtures are allowed')
        fixture = json.loads((root / 'fixture.json').read_text())
        fixture['password'] = 'SYNTHETIC-NOT-A-SIGNAL-CREDENTIAL'
        fixture['subscription']['p256dh'] = metadata['p256dh']
        fixture['subscription']['auth'] = metadata['auth']
        control_key = bytes(range(32))
        fixture['control_key'] = base64.urlsafe_b64encode(control_key).decode().rstrip('=')
        account, device = fixture['account_id'], fixture['device_id']
        credentials = f"{account}.{device}:{fixture['password']}"
        signal = fake.FakeSignal(root / 'signal-tls', credentials)
        provider_ca, cert, key = fake.create_tls_material(root / 'provider-tls', 'localhost')
        # Reuse the Pack proxy and loopback readiness helper from the existing proof.
        os.environ['PACK_FIXTURE'] = str(root / 'fixture.json')
        integration = module_from(HERE / 'integration.py', 'pack_hosted_integration')
        proxy = ThreadingHTTPServer(('127.0.0.1', 0), integration.Proxy)
        tls = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        tls.load_cert_chain(cert, key)
        proxy.socket = tls.wrap_socket(proxy.socket, server_side=True)
        thread = threading.Thread(target=proxy.serve_forever, daemon=True)
        thread.start()
        origin = f'https://localhost:{proxy.server_port}'
        fixture['subscription']['endpoint'] = origin + '/initial?up=1'
        client_tls = ssl.create_default_context(cafile=str(provider_ca))
        # The pinned fake-Signal fixture's synthetic CA omits optional key identifiers.
        client_tls.verify_flags &= ~ssl.VERIFY_X509_STRICT
        env = {key: value for key, value in os.environ.items()
               if not key.startswith(('MOLLY_', 'ROCKET_'))}
        env.update(HOME=str(home), SSL_CERT_FILE=str(provider_ca),
                   RUST_LOG='warn,mollysocket::server::connections=info')
        env.pop('PACK_PROVISIONAL_QUERY_POLICY', None)
        provider = sender = None
        logs = root / 'socket.log'
        try:
            for port in (18080, 18021):
                import socket
                with socket.socket() as probe:
                    probe.bind(('127.0.0.1', port))
            # Fail closed if the supplied binary lacks the test-only Signal override.
            probe_config = root / 'invalid-test-signal.toml'
            probe_config.write_text('db = ' + json.dumps(str(root / 'probe.sqlite')) + '\ntest_signal_url = "wss://not-loopback.invalid/v1/websocket/"\ntest_signal_ca = "/missing"\n')
            probe = subprocess.run([SENDER, '-c', str(probe_config), 'migrate'], env=env, capture_output=True)
            if probe.returncode == 0 or b'invalid_test_signal_configuration' not in probe.stderr:
                raise RuntimeError('Socket binary lacks the test-only Signal override; refusing to start it')
            subprocess.run([str(HERE / 'pack-host'), 'install', '--origin', origin, '--provider', PROVIDER, '--socket', SENDER], env=env, check=True)
            data = home / '.local/share/collie-pack-host'
            token = (data / 'provider.env').read_text().strip().removeprefix('WHISTLE_TOKEN=')
            config = data / 'config.toml'
            with config.open('a') as output:
                output.write('test_signal_url = ' + json.dumps(signal.url) + '\n')
                output.write('test_signal_ca = ' + json.dumps(str(signal.ca_path)) + '\n')
            enrollment = root / 'synthetic-enrollment.json'
            enrollment.write_text(json.dumps(fixture))
            enrollment.chmod(0o600)
            subprocess.run([str(HERE / 'pack-host'), 'import', str(enrollment)], env=env, check=True)
            command = [str(data / 'bin/colliesocket'), '-c', str(config)]
            def status():
                result = subprocess.run(command + ['enrollment', 'status', account], env=env, check=True, capture_output=True)
                return json.loads(result.stdout)
            def subscription():
                with sqlite3.connect(data / 'state/db.sqlite') as db:
                    return db.execute('SELECT subscription_json, state FROM encrypted_subscriptions WHERE account_id = ?', (account,)).fetchone()
            def ledger():
                with sqlite3.connect(data / 'state/db.sqlite') as db:
                    return {row[0] for row in db.execute('SELECT event_id FROM encrypted_push_event_ids')}
            def messages(topic):
                req = urllib.request.Request(origin + '/' + topic + '/json?poll=1',
                                             headers={'Authorization': 'Bearer ' + token})
                with urllib.request.urlopen(req, context=client_tls, timeout=5) as response:
                    events = [json.loads(line) for line in response.read().splitlines()]
                result = []
                for event in events:
                    if event.get('event') != 'message':
                        continue
                    assert event['encoding'] == 'base64'
                    body = base64.b64decode(event['message'])
                    assert len(body) == 4096
                    clear = checker.decrypt(body, checker.secret(metadata['receiver_private']), checker.b64(metadata['auth']))
                    result.append(json.loads(clear.rstrip(b' ')))
                return result
            def await_message(topic, kind, code=None):
                deadline = time.monotonic() + 15
                while time.monotonic() < deadline:
                    for event in messages(topic):
                        if event['kind'] == kind and (code is None or event.get('code') == code):
                            return event
                    time.sleep(.1)
                raise AssertionError('Expected encrypted event did not reach the real provider')
            def signal_frame(content):
                signal.wait_ack(signal.send_envelope(fake.signal_envelope(urgent=False, content=content)))
                signal.wait_ack(signal.send_envelope(fake.signal_envelope(urgent=False)))
            provider = subprocess.Popen([str(data / 'bin/provider')], env=dict(env, WHISTLE_LISTEN='127.0.0.1:18080', WHISTLE_TOKEN=token), stdout=subprocess.DEVNULL)
            integration.wait_port(18080)
            with logs.open('wb') as log:
                sender = subprocess.Popen(command + ['server'], env=env, stdout=log, stderr=log)
                signal.wait_connected(timeout=15)
                initial = await_message('initial', 'status', 'enrollment_imported')
                assert initial['subscription_epoch'] == 1
                before_ids = ledger()
                before_subscription = subscription()
                before_posts = len(integration.Proxy.posts)
                missing = frame(account, device, 2, control_key, origin + '/rejected', metadata['p256dh'], metadata['auth'])
                signal_frame(missing)
                assert status()['subscription_epoch'] == 1 and ledger() == before_ids
                assert subscription() == before_subscription
                assert len(integration.Proxy.posts) == before_posts
                forged = bytearray(frame(account, device, 2, control_key, origin + '/accepted?up=1', metadata['p256dh'], metadata['auth']))
                forged[-1] ^= 1
                signal_frame(bytes(forged))
                assert status()['subscription_epoch'] == 1 and ledger() == before_ids
                assert subscription() == before_subscription
                assert len(integration.Proxy.posts) == before_posts
                accepted = frame(account, device, 2, control_key, origin + '/accepted?up=1', metadata['p256dh'], metadata['auth'])
                signal_frame(accepted)
                assert status()['subscription_epoch'] == 2
                assert json.loads(subscription()[0])['endpoint'] == origin + '/accepted?up=1'
                confirmation = await_message('accepted', 'status', 'subscription_updated')
                assert confirmation['subscription_epoch'] == 2
                # The sender deliberately reconnects after a committed endpoint change.
                signal.wait_connected(timeout=12)
                signal.wait_ack(signal.send_envelope(fake.signal_envelope(urgent=True)))
                wake = await_message('accepted', 'wake')
                assert wake['subscription_epoch'] == 2 and wake['event_id'] in ledger()
                assert sender.poll() is None

        finally:
            signals.signal(signals.SIGTERM, signals.SIG_IGN)
            for process in (sender, provider):
                if process is not None and process.poll() is None:
                    process.terminate()
                    with contextlib.suppress(subprocess.TimeoutExpired):
                        process.wait(timeout=5)
                    if process.poll() is None:
                        process.kill()
                        process.wait()
            signal.close()
            proxy.shutdown()
            proxy.server_close()
            thread.join(timeout=5)
        if logs.exists():
            output = logs.read_bytes()
            for canary in (fixture['password'], fixture['control_key'], metadata['auth'],
                           origin + '/initial?up=1', origin + '/accepted?up=1', origin + '/rejected'):
                assert canary.encode() not in output
        print('Fake-Signal authenticated policy rejection, tamper rejection, accepted update, encrypted confirmation and wake passed through local TLS and the pinned provider.')


if __name__ == '__main__':
    main()
