#!/usr/bin/env python3
"""Run the built Pack desktop daemon and pinned sidecars in an isolated network namespace."""
from concurrent.futures import ThreadPoolExecutor
import datetime
from http.server import BaseHTTPRequestHandler, HTTPServer
from http.client import HTTPConnection
import json
import os
from pathlib import Path
import socket
import stat
import subprocess
import sys
import tempfile
import threading
import time

APP = "dev.collie.Pack"
URL = "http://127.0.0.1:18082"
UNRELATED_TOKEN = "inherited-test-token"


def wait_for(check):
    for _ in range(100):
        try:
            result = check()
            if result:
                return result
        except OSError:
            pass
        time.sleep(0.1)
    raise AssertionError("Timed out waiting for Pack")


def http(method, path, *, body=None, token=None, port=18082):
    headers = {"Authorization": f"Bearer {token}"} if token else {}
    if isinstance(body, dict):
        body = json.dumps(body).encode()
        headers["Content-Type"] = "application/json"
    conn = HTTPConnection("127.0.0.1", port, timeout=2)
    try:
        conn.request(method, path, body, headers)
        response = conn.getresponse()
        return response.status, response.read()
    finally:
        conn.close()


def closed(port):
    with socket.socket() as conn:
        conn.settimeout(1)
        return conn.connect_ex(("127.0.0.1", port)) != 0


def listener_addresses(port):
    addresses = []
    for table in ("tcp", "tcp6"):
        for line in Path(f"/proc/net/{table}").read_text().splitlines()[1:]:
            fields = line.split()
            address, port_hex = fields[1].split(":")
            if int(port_hex, 16) == port and fields[3] == "0A":
                addresses.append(address)
    return addresses


def proof(binary, bins, root):
    data = root / "data/collie-pack"
    sock = root / "run/app" / APP / "supervisor.sock"
    env = {
        **os.environ,
        "HOME": str(root),
        "XDG_DATA_HOME": str(root / "data"),
        "XDG_RUNTIME_DIR": str(root / "run"),
        "XDG_CONFIG_HOME": str(root / "config"),
        "COLLIE_PACK_BIN_DIR": str(bins),
        "BARKUP_BIND": "0.0.0.0:18083",
        "BARKUP_STATE_DIR": str(root / "unrelated"),
        "BARKUP_TOKEN": UNRELATED_TOKEN,
        "BARKUP_TOKEN_FILE": str(root / "missing-token-file"),
        "DBUS_SESSION_BUS_ADDRESS": f"unix:path={root / 'no-session-bus'}",
    }

    def request(cmd, **args):
        with socket.socket(socket.AF_UNIX) as conn:
            conn.settimeout(10)
            conn.connect(str(sock))
            conn.sendall(json.dumps({"cmd": cmd, **args}).encode() + b"\n")
            with conn.makefile("rb") as reply:
                return json.load(reply)

    def status():
        return request("status")["status"]

    def ready():
        return (status()["barkup"]["service"] or {}).get("responding")

    def daemon():
        return subprocess.Popen([binary, "daemon"], env=env, cwd=root)

    process = daemon()
    try:
        original = wait_for(status)
        backup = data / "barkup/data"
        state = data / "barkup/state"
        assert original["barkup"]["available"] and not original["barkup"]["enabled"]
        assert Path(original["barkup"]["data_dir"]) == backup
        assert closed(18082) and not backup.exists()
        assert not request("barkup_pair_create")["ok"]
        assert "remote" not in original and closed(18080) and closed(18081)

        class WrongListener(BaseHTTPRequestHandler):
            protocol_version = "HTTP/1.1"
            def do_GET(self):
                self.send_response(200)
                self.send_header("Content-Length", "14")
                self.end_headers()
                self.wfile.write(b'{"ready":true}')

            def log_message(self, *_args):
                pass

        with HTTPServer(("127.0.0.1", 18082), WrongListener) as occupied:
            server = threading.Thread(target=occupied.serve_forever)
            server.start()
            try:
                assert request("set_barkup", enabled=True)["ok"]
                for _ in range(20):
                    assert not ready()
                    assert not request("barkup_pair_create")["ok"]
                    time.sleep(0.08)
            finally:
                occupied.shutdown()
                server.join()
        wait_for(ready)
        assert listener_addresses(18082) == ["0100007F"] and closed(18083)
        assert http("GET", "/health") == (200, b'{"ready":true}')
        assert http("GET", "/v1/snapshots")[0] == 401
        assert http("GET", "/v1/snapshots", token=UNRELATED_TOKEN)[0] == 403
        assert "remote" not in status() and closed(18080) and closed(18081)

        reply = request("barkup_pair_create")
        assert reply["ok"]
        offer = reply["detail"]
        assert set(offer) == {"collie_barkup_pairing", "url", "token", "expires_at"}
        assert offer["collie_barkup_pairing"] == 1 and offer["url"] == URL
        expiry = datetime.datetime.fromisoformat(offer["expires_at"])
        assert 580 < (expiry - datetime.datetime.now(datetime.timezone.utc)).total_seconds() <= 600
        redeem = {"token": offer["token"], "label": "Desktop proof"}
        with ThreadPoolExecutor(max_workers=2) as executor:
            attempts = list(executor.map(lambda _: http("POST", "/v1/pair/redeem", body=redeem), range(2)))
        assert sorted(code for code, _ in attempts) == [200, 403]
        device_token = json.loads(next(body for code, body in attempts if code == 200))["token"]
        assert http("POST", "/v1/pair/redeem", body=redeem)[0] == 403
        assert not (root / "unrelated").exists()
        assert all(stat.S_IMODE(path.stat().st_mode) == 0o700 for path in (backup, state))
        auth = state / ".devices.json"
        assert stat.S_IMODE(auth.stat().st_mode) == 0o600
        for token in (offer["token"], device_token, UNRELATED_TOKEN):
            assert token not in json.dumps(status())
            assert token not in auth.read_text()
            assert all(token not in log.read_text() for log in (data / "logs").glob("*.log"))

        snapshot = "/v1/snapshots/2026-01-02-03-04-05"
        members = {"metadata": b"\x00test metadata", "main": b"\x01test encrypted archive", "files": b""}
        assert http("POST", snapshot, token=device_token)[0] == 201
        for name, value in members.items():
            assert http("PUT", f"{snapshot}/{name}", body=value, token=device_token)[0] == 204
        assert http("POST", f"{snapshot}/finalize", token=device_token)[0] == 201

        old_pid = status()["barkup"]["service"]["pid"]
        os.kill(old_pid, 9)
        wait_for(lambda: ready() and status()["barkup"]["service"]["pid"] != old_pid)
        assert request("stop")["ok"]
        assert process.wait(timeout=10) == 0
        assert closed(18082)
        process = daemon()
        wait_for(ready)
        for name, value in members.items():
            assert http("GET", f"{snapshot}/{name}", token=device_token) == (200, value)

        assert request("set_local_provider", enabled=True)["ok"]
        wait_for(lambda: not closed(18080))
        assert request("set_barkup", enabled=False)["ok"]
        assert closed(18082) and not closed(18080) and closed(18081)
        assert not request("barkup_pair_create")["ok"]
        assert auth.exists() and (backup / "SignalBackups/signal-backup-2026-01-02-03-04-05/main").is_file()
        assert request("stop")["ok"]
        assert process.wait(timeout=10) == 0
        process = daemon()
        assert not wait_for(status)["barkup"]["enabled"]
        assert closed(18082)
        assert request("set_barkup", enabled=True)["ok"]
        wait_for(ready)
        assert http("GET", f"{snapshot}/main", token=device_token) == (200, members["main"])
        assert "remote" not in status() and closed(18081)
        print("PASS: desktop daemon opt-in, loopback, one-use pair, private storage, restart, restore and disable")
    finally:
        if process.poll() is None:
            process.terminate()
            process.wait(timeout=15)


if __name__ == "__main__":
    if len(sys.argv) != 4:
        raise SystemExit("usage: barkup-desktop-proof.py PACK_APP PINNED_BIN_DIR SCRATCH_DIR")
    if not all(closed(port) for port in (18080, 18081, 18082, 18083)):
        raise SystemExit("expected free ports in an isolated network namespace")
    with tempfile.TemporaryDirectory(prefix="f-", dir=sys.argv[3]) as directory:
        root = Path(directory)
        try:
            proof(Path(sys.argv[1]).resolve(), Path(sys.argv[2]).resolve(), root)
        except Exception:
            log = root / "data/collie-pack/logs/barkup.log"
            if log.is_file():
                print(log.read_text(), file=sys.stderr)
            raise
