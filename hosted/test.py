#!/usr/bin/env python3
"""Exercise installation and private import with a fake sender, without systemd."""
import json
import os
from pathlib import Path
import subprocess
import tempfile

SCRIPT = Path(__file__).with_name('pack-host')
scratch = Path(os.environ['PACK_TEST_SCRATCH'])
scratch.mkdir(parents=True, exist_ok=True)
with tempfile.TemporaryDirectory(dir=scratch) as tmp:
    root = Path(tmp)
    home = root / 'home'
    home.mkdir()
    fake = root / 'sidecar'
    fake.write_text('#!/bin/sh\nif [ "$3" = enrollment ]; then test "$(stat -c %a "$6")" = 600 || exit 1; fi\nexit 0\n')
    fake.chmod(0o700)
    env = dict(os.environ, HOME=str(home))
    def run(*args):
        return subprocess.run([str(SCRIPT), *args], env=env, capture_output=True, text=True)
    install = ('install', '--origin', 'https://push.example.org', '--provider', str(fake), '--socket', str(fake))
    assert run(*install).returncode == 0
    assert run(*install).returncode != 0
    data = home / '.local/share/collie-pack-host'
    assert (data.stat().st_mode & 0o777) == 0o700
    assert (data / 'config.toml').stat().st_mode & 0o777 == 0o600
    config = (data / 'config.toml').read_text()
    assert 'allowed_endpoints = ["https://push.example.org"]' in config
    assert 'webserver = false' in config
    enrollment = root / 'enrollment.json'
    enrollment.write_text(json.dumps({'subscription': {'endpoint': 'https://push.example.org/private-topic?up=1'}, 'password': 'test-secret'}))
    result = run('import', str(enrollment))
    assert result.returncode == 0, result.stderr
    assert 'test-secret' not in result.stdout + result.stderr
    assert not list((data / 'incoming').iterdir())
    enrollment.write_text(json.dumps({'subscription': {'endpoint': 'https://push.example.org.evil/private-topic'}}))
    assert run('import', str(enrollment)).returncode != 0
    for endpoint in ('https://push.example.org/private-topic', 'https://push.example.org/private-topic?up=0', 'https://push.example.org/private-topic?up=1&up=0', 'https://push.example.org/a/b?up=1'):
        enrollment.write_text(json.dumps({'subscription': {'endpoint': endpoint}}))
        assert run('import', str(enrollment)).returncode != 0
    unit = (home / '.config/systemd/user/collie-pack-socket.service').read_text()
    assert 'Environment=RUST_LOG=warn,mollysocket::server::connections=info' in unit
    enrollment.write_bytes(b'x' * 8193)
    assert run('import', str(enrollment)).returncode != 0
    for bad in ('https://user@push.example.org', 'https://push.example.org/path', 'http://push.example.org', 'https://push.example.org?'):
        other = root / 'other'
        other.mkdir(exist_ok=True)
        bad_env = dict(env, HOME=str(other))
        assert subprocess.run([str(SCRIPT), 'install', '--origin', bad, '--provider', str(fake), '--socket', str(fake)], env=bad_env, capture_output=True).returncode != 0
print('Hosted installer checks passed (fake sidecars; no systemd or network).')
