#!/usr/bin/env python3
"""Exercise installation and private import with a fake sender, without systemd."""
import importlib.machinery
import importlib.util
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
from types import SimpleNamespace
from unittest.mock import patch

sys.dont_write_bytecode = True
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
    enrollment.chmod(0o600)
    result = run('import', str(enrollment))
    assert result.returncode == 0, result.stderr
    assert 'test-secret' not in result.stdout + result.stderr
    assert not list((data / 'incoming').iterdir())
    enrollment.write_text(json.dumps({'subscription': {'endpoint': 'https://push.example.org.evil/private-topic'}}))
    assert run('import', str(enrollment)).returncode != 0
    for endpoint in ('https://push.example.org/private-topic', 'https://push.example.org/private-topic?up=0', 'https://push.example.org/private-topic?up=1&up=0', 'https://push.example.org/a/b?up=1'):
        enrollment.write_text(json.dumps({'subscription': {'endpoint': endpoint}}))
        assert run('import', str(enrollment)).returncode != 0
    for endpoint in ('\x01https://push.example.org/private-topic?up=1',
                     'https://push.example.org/private-\ttopic?up=1',
                     'https://push.example.org/private-topic?up=1\n',
                     'https://push.example.org/private-topic?up=1#'):
        enrollment.write_text(json.dumps({'subscription': {'endpoint': endpoint}}))
        invalid = run('import', str(enrollment))
        assert invalid.returncode != 0 and 'Traceback' not in invalid.stderr
    enrollment.write_text('[' * 1500 + '0' + ']' * 1500)
    nested = run('import', str(enrollment))
    assert nested.returncode != 0 and 'Traceback' not in nested.stderr
    for endpoint in (None, 7, False, [], {}):
        enrollment.write_text(json.dumps({'subscription': {'endpoint': endpoint}}))
        malformed = run('import', str(enrollment))
        assert malformed.returncode != 0 and 'Traceback' not in malformed.stderr
    enrollment.write_text(json.dumps({'subscription': {'endpoint': 'https://push.example.org/private-topic?up=1'}}))
    for mode in (0o1600, 0o2600, 0o4600):
        enrollment.chmod(mode)
        assert enrollment.stat().st_mode & 0o7777 == mode
        assert run('import', str(enrollment)).returncode != 0
    enrollment.chmod(0o644)
    assert run('import', str(enrollment)).returncode != 0
    enrollment.chmod(0o600)
    link = root / 'symlink'
    link.symlink_to(enrollment)
    assert run('import', str(link)).returncode != 0
    hardlink = root / 'hardlink'
    os.link(enrollment, hardlink)
    assert run('import', str(enrollment)).returncode != 0
    hardlink.unlink()
    fifo = root / 'fifo'
    os.mkfifo(fifo, 0o600)
    assert subprocess.run([str(SCRIPT), 'import', str(fifo)], env=env, capture_output=True, timeout=2).returncode != 0
    assert run('import', str(root)).returncode != 0
    # The current test user cannot create a file owned by another user.
    loader = importlib.machinery.SourceFileLoader('pack_host', str(SCRIPT))
    module = importlib.util.module_from_spec(importlib.util.spec_from_loader(loader.name, loader))
    loader.exec_module(module)
    assert module.QUERY_POLICY_REVIEWED is False
    assert module.required_query_config('https://push.example.org') == 'required_endpoint_queries = [\"https://push.example.org/?up=1\"]\n'
    assert 'required_endpoint_queries' not in config
    # Exercise the prepared installer path while the shipped switch stays off.
    future_data = root / 'future-data'
    future_units = root / 'future-units'
    future_args = SimpleNamespace(origin='https://push.example.org', provider=str(fake), socket=str(fake))
    with patch.object(module, 'DATA', future_data), patch.object(module, 'UNITS', future_units), patch.object(module, 'QUERY_POLICY_REVIEWED', True):
        module.install(future_args)
    assert module.required_query_config('https://push.example.org') in (future_data / 'config.toml').read_text()
    # Exercise parsers that reject bounded deeply nested JSON with RecursionError.
    enrollment.write_text('[' * 1500 + '0' + ']' * 1500)
    with patch.object(module, 'DATA', data), patch.object(module.json, 'loads', side_effect=RecursionError):
        try:
            module.import_enrollment(SimpleNamespace(file=str(enrollment)))
            raise AssertionError('accepted excessive JSON nesting')
        except ValueError as error:
            assert 'Enrollment must use' in str(error)
    fake_stat = SimpleNamespace(st_mode=0o100600, st_uid=os.geteuid() + 1, st_nlink=1)
    with patch.object(module.os, 'fstat', return_value=fake_stat):
        try:
            module.read_enrollment(enrollment)
            raise AssertionError('accepted a different file owner')
        except ValueError:
            pass
    dollar_home = root / 'home$EXPAND'
    dollar_home.mkdir()
    dollar_env = dict(env, HOME=str(dollar_home))
    assert subprocess.run([str(SCRIPT), *install], env=dollar_env, capture_output=True).returncode != 0
    assert not (dollar_home / '.local/share/collie-pack-host').exists()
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
