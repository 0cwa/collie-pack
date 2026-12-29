#!/usr/bin/env python3
"""Exercise installation and private import with a fake sender, without systemd."""
import importlib.machinery
import importlib.util
import json
import os
import re
from pathlib import Path
import shlex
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
    backup = data.with_name('collie-pack-barkup')
    units = home / '.config/systemd/user'
    assert not backup.exists()
    assert not (units / 'collie-pack-barkup.service').exists()
    assert run('barkup', 'status').returncode != 0
    assert run('barkup', 'pair').returncode != 0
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
    assert module.required_query_config('https://push.example.org') == 'required_endpoint_queries = [\"https://push.example.org/?up=1\"]\n'
    assert module.required_query_config('https://push.example.org') in config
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
    for name in ('home$EXPAND', "home'quote", 'home"quote'):
        invalid_home = root / name
        invalid_home.mkdir()
        invalid_env = dict(env, HOME=str(invalid_home))
        rejected = subprocess.run([str(SCRIPT), *install], env=invalid_env, capture_output=True, text=True)
        assert rejected.returncode != 0
        assert 'unsupported by these unit files' in rejected.stderr
        assert not (invalid_home / '.local/share/collie-pack-host').exists()
        assert not (invalid_home / '.config/systemd/user').exists()
    provider_unit = (home / '.config/systemd/user/collie-pack-provider.service').read_text()
    token_file = data / 'provider.env'
    assert f'EnvironmentFile={token_file}' in provider_unit.splitlines()
    assert 'ExecStartPre=/bin/sh -ec' in provider_unit and 'test -n "$${WHISTLE_TOKEN}"' in provider_unit
    expected_hardening = (
        'NoNewPrivileges=yes',
        'PrivateTmp=yes',
        *(['PrivateUsers=true'] if module.supports_private_users() else []),
        'ProtectSystem=strict',
        'ProtectHome=read-only',
        'CapabilityBoundingSet=',
    )
    for directive in expected_hardening:
        assert directive in provider_unit.splitlines(), directive
    # Verify graceful fallback when unprivileged user namespaces are unavailable.
    with patch.object(module, 'supports_private_users', return_value=False):
        fallback = module.service_hardening().splitlines()
        assert 'PrivateUsers=true' not in fallback
        assert 'ProtectSystem=strict' in fallback and 'ProtectHome=read-only' in fallback
    with patch.object(module, 'supports_private_users', return_value=True):
        enabled = module.service_hardening().splitlines()
        assert 'PrivateUsers=true' in enabled and 'ProtectSystem=strict' in enabled
    # Verify supports_private_users probes systemd-run --user with controlled sysctls
    # (enabled sysctls + allow/deny/missing/timeout, and disabled sysctls skipping systemd-run).
    probe_bin = root / 'probe-bin'
    probe_bin.mkdir()
    probe_log = root / 'probe.args'
    fake_systemd_run = probe_bin / 'systemd-run'
    fake_systemd_run.write_text(
        '#!/bin/sh\n'
        f'printf "%s\\n" "$*" > "{probe_log}"\n'
        'exit "${FAKE_SYSTEMD_RUN_EXIT:-0}"\n'
    )
    fake_systemd_run.chmod(0o700)
    sysctl_dir = root / 'sysctls'
    sysctl_dir.mkdir()
    sysctl_max_on = sysctl_dir / 'max_user_namespaces_on'
    sysctl_max_on.write_text('15000\n')
    sysctl_clone_on = sysctl_dir / 'unprivileged_userns_clone_on'
    sysctl_clone_on.write_text('1\n')
    sysctl_max_off = sysctl_dir / 'max_user_namespaces_off'
    sysctl_max_off.write_text('0\n')
    sysctl_clone_off = sysctl_dir / 'unprivileged_userns_clone_off'
    sysctl_clone_off.write_text('0\n')
    enabled_sysctls = (sysctl_max_on, sysctl_clone_on)
    disabled_max_sysctls = (sysctl_max_off, sysctl_clone_on)
    disabled_clone_sysctls = (sysctl_max_on, sysctl_clone_off)

    def run_install_with_probe(target_home, sysctls, exit_code):
        target_home.mkdir()
        target_data = target_home / '.local/share/collie-pack-host'
        target_units = target_home / '.config/systemd/user'
        args = SimpleNamespace(
            origin='https://push.example.org',
            provider=str(fake),
            socket=str(fake),
            insecure_loopback_only=False,
        )
        with patch.object(module, 'HOME', target_home), \
                patch.object(module, 'DATA', target_data), \
                patch.object(module, 'UNITS', target_units), \
                patch.object(module, 'PRIVATE_USER_SYSCTLS', sysctls), \
                patch.dict(os.environ, {'PATH': f'{probe_bin}:{env["PATH"]}', 'FAKE_SYSTEMD_RUN_EXIT': exit_code}):
            module.install(args)
        return (target_units / 'collie-pack-provider.service').read_text().splitlines()

    probe_log.unlink(missing_ok=True)
    allow_unit = run_install_with_probe(root / 'probe-allow', enabled_sysctls, '0')
    assert probe_log.read_text().strip() == '--user --wait --quiet --collect -p PrivateUsers=true /bin/true'
    assert 'PrivateUsers=true' in allow_unit
    assert 'ProtectSystem=strict' in allow_unit and 'ProtectHome=read-only' in allow_unit

    probe_log.unlink(missing_ok=True)
    deny_unit = run_install_with_probe(root / 'probe-deny', enabled_sysctls, '1')
    assert probe_log.read_text().strip() == '--user --wait --quiet --collect -p PrivateUsers=true /bin/true'
    assert 'PrivateUsers=true' not in deny_unit
    assert 'ProtectSystem=strict' in deny_unit and 'ProtectHome=read-only' in deny_unit

    # Disabled sysctl (0) must return False immediately without invoking systemd-run.
    for label, disabled_sysctls in (('max', disabled_max_sysctls), ('clone', disabled_clone_sysctls)):
        probe_log.unlink(missing_ok=True)
        disabled_unit = run_install_with_probe(root / f'probe-disabled-{label}', disabled_sysctls, '0')
        assert not probe_log.exists(), f'systemd-run should not be called when {label} sysctl is 0'
        assert 'PrivateUsers=true' not in disabled_unit
        assert 'ProtectSystem=strict' in disabled_unit and 'ProtectHome=read-only' in disabled_unit
        with patch.object(module.shutil, 'which', return_value=str(fake_systemd_run)), \
                patch.object(module.subprocess, 'run', side_effect=AssertionError('systemd-run called despite disabled sysctl')):
            assert module.supports_private_users(sysctls=disabled_sysctls) is False

    with patch.object(module.shutil, 'which', return_value=None):
        assert module.supports_private_users(sysctls=enabled_sysctls) is False
    with patch.object(module.shutil, 'which', return_value=str(fake_systemd_run)), \
            patch.object(module.subprocess, 'run', side_effect=subprocess.TimeoutExpired('systemd-run', 5)):
        assert module.supports_private_users(sysctls=enabled_sysctls) is False
    with patch.object(module.shutil, 'which', return_value=str(fake_systemd_run)), \
            patch.object(module.subprocess, 'run', return_value=SimpleNamespace(returncode=0)):
        assert module.supports_private_users(sysctls=enabled_sysctls) is True
    with patch.object(module.shutil, 'which', return_value=str(fake_systemd_run)), \
            patch.object(module.subprocess, 'run', return_value=SimpleNamespace(returncode=1)):
        assert module.supports_private_users(sysctls=enabled_sysctls) is False
    assert token_file.stat().st_mode & 0o777 == 0o600
    assert re.fullmatch(r'WHISTLE_TOKEN=[a-f0-9]{64}\n', token_file.read_text())
    local_home = root / 'local'
    local_home.mkdir()
    local = subprocess.run([str(SCRIPT), *install, '--insecure-loopback-only'],
                           env=dict(env, HOME=str(local_home)), capture_output=True, text=True)
    assert local.returncode == 0, local.stderr
    local_unit = (local_home / '.config/systemd/user/collie-pack-provider.service').read_text()
    assert 'WHISTLE_LISTEN=127.0.0.1:18080' in local_unit
    assert 'UnsetEnvironment=WHISTLE_TOKEN' in local_unit and 'EnvironmentFile=' not in local_unit
    assert not (local_home / '.local/share/collie-pack-host/provider.env').exists()
    unit = (home / '.config/systemd/user/collie-pack-socket.service').read_text()
    assert 'provider.env' not in unit
    assert 'Environment=RUST_LOG=warn,mollysocket::server::connections=info' in unit
    for directive in (*expected_hardening, f'ReadWritePaths={data / "state"}'):
        assert directive in unit.splitlines(), directive
    barkup_install = ('barkup', 'install', '--binary', str(fake))
    barkup_unit = units / 'collie-pack-barkup.service'
    # A failure publishing the unit must leave the archive and auth state
    # available for a retry, without rewriting the push installation.
    barkup_unit.mkdir()
    assert run(*barkup_install).returncode != 0
    (backup / 'data/archive').write_bytes(b'synthetic archive')
    (backup / 'state/device-hashes').write_bytes(b'synthetic device state')
    barkup_unit.rmdir()
    installed = run(*barkup_install)
    assert installed.returncode == 0, installed.stderr
    assert (backup / 'data/archive').read_bytes() == b'synthetic archive'
    assert (backup / 'state/device-hashes').read_bytes() == b'synthetic device state'
    original_unit = barkup_unit.read_text()
    for directive in (*expected_hardening,
                      f'ReadWritePaths={backup.resolve() / "data"} {backup.resolve() / "state"}'):
        assert directive in original_unit.splitlines(), directive
    command = next(line.removeprefix('ExecStart=') for line in original_unit.splitlines()
                   if line.startswith('ExecStart='))
    original_binary = Path(shlex.split(command)[0])
    assert original_binary.stat().st_mode & 0o777 == 0o700
    assert barkup_unit.stat().st_mode & 0o777 == 0o600
    assert all(path.stat().st_mode & 0o777 == 0o700 for path in (backup, backup / 'data', backup / 'state'))
    assert not list((backup / 'bin').glob('.collie-barkup-*'))
    assert not list(units.glob('.collie-pack-barkup.service.*'))
    replacement = root / 'replacement'
    replacement.write_bytes(fake.read_bytes() + b'# replacement\n')
    replacement.chmod(0o700)
    replace = os.replace

    def fail_unit_publish(source, target):
        if target == barkup_unit:
            raise OSError('fixture blocked unit publication')
        replace(source, target)

    with patch.object(module, 'BARKUP', backup), patch.object(module, 'UNITS', units), \
            patch.object(module.os, 'replace', side_effect=fail_unit_publish):
        try:
            module.barkup_install(SimpleNamespace(binary=str(replacement)))
            raise AssertionError('install continued after failing to publish the unit')
        except OSError as error:
            assert str(error) == 'fixture blocked unit publication'
    assert barkup_unit.read_text() == original_unit
    assert original_binary.read_bytes() == fake.read_bytes()
    assert (units / 'collie-pack-provider.service').read_text() == provider_unit
    assert (units / 'collie-pack-socket.service').read_text() == unit
    assert (data / 'config.toml').read_text() == config
    enrollment.write_bytes(b'x' * 8193)
    assert run('import', str(enrollment)).returncode != 0
    for bad in ('https://user@push.example.org', 'https://push.example.org/path', 'http://push.example.org', 'https://push.example.org?'):
        other = root / 'other'
        other.mkdir(exist_ok=True)
        bad_env = dict(env, HOME=str(other))
        assert subprocess.run([str(SCRIPT), 'install', '--origin', bad, '--provider', str(fake), '--socket', str(fake)], env=bad_env, capture_output=True).returncode != 0
print('Hosted installer checks passed (fake sidecars; no systemd or network).')
