#!/usr/bin/env python3
"""Exercise Pack's pairing contract against the exact pinned CollieSocket binary.

Usage: pairing-sidecar-proof.py COLLIESOCKET_BIN COLLIESOCKET_SOURCE PACK_HEADLESS_BIN
The source checkout must be at the CollieSocket pin and have the pairing
conformance requirements installed. All generated keys and state are synthetic.
"""
import importlib.util
import atexit
import http.client
import json
import os
from pathlib import Path
import secrets
import signal
import shutil
import socket
import subprocess
import sys
import tempfile
import time
from urllib.parse import urlsplit

PIN = "9e69698761aaa3a17d668790c9493fe7ce49a212"
ROOT = Path(__file__).resolve().parents[2]


def check(condition, message):
    if not condition:
        raise AssertionError(message)


def run(binary, config, *args, input=None, okay=True):
    result = subprocess.run([str(binary), "-c", str(config), *args], input=input,
                            stdout=subprocess.PIPE, stderr=subprocess.PIPE, check=False)
    if okay:
        check(result.returncode == 0, f"{args[0]} failed")
    else:
        check(result.returncode != 0, f"{args[0]} unexpectedly succeeded")
    return result


def load_contract(source):
    script = source / "contracts/pairing/v1/tools/conformance.py"
    spec = importlib.util.spec_from_file_location("pairing_conformance", script)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def seal(contract, offer, enrollment):
    from cryptography.hazmat.primitives.asymmetric import x25519
    client = x25519.X25519PrivateKey.generate()
    request = contract.seal_request(offer, client, secrets.token_bytes(12), contract.compact(enrollment))
    return client, request, contract.compact(request)


def pack_proof(pack, binary, state, contract, fixture, origin):
    data = state / "pack-data"
    pack_data = data / "collie-pack"
    socket_data = pack_data / "colliesocket"
    socket_data.mkdir(parents=True)
    bins = state / "bin"
    bins.mkdir()
    (bins / "colliesocket").symlink_to(binary)
    (pack_data / "relay-paused").touch()  # The synthetic account never connects to Signal.
    (pack_data / "enrolled").mkdir()  # Force a local marker write failure after successful import.
    config = socket_data / "config.toml"
    config.write_text(
        f'db = {json.dumps(str(socket_data / "state.sqlite"))}\n'
        f'allowed_endpoints = [{json.dumps(origin)}]\nallowed_uuids = ["*"]\nwebserver = false\n'
    )
    config.chmod(0o600)
    runtime_root = Path.home() / "agent-scratch" / "collie-pack"
    runtime_root.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="pair-", dir=runtime_root) as runtime:
        env = dict(os.environ, XDG_DATA_HOME=str(data), XDG_RUNTIME_DIR=runtime,
                   COLLIE_PACK_BIN_DIR=str(bins))
        daemon = subprocess.Popen([str(pack), "daemon"], env=env, stdout=subprocess.DEVNULL,
                                  stderr=subprocess.PIPE)

        def cli(*args, input=None, error=None):
            result = subprocess.run([str(pack), *args], env=env, input=input,
                                    capture_output=True, timeout=60, check=False)
            check(b"SYNTHETIC-NOT-A-SIGNAL-CREDENTIAL" not in result.stdout + result.stderr,
                  f"{args[:2]} disclosed credentials")
            if error is None:
                check(result.returncode == 0, f"{args[:2]} failed: {result.stderr!r}")
            else:
                check(result.returncode != 0 and error in result.stderr,
                      f"{args[:2]} did not return {error!r}")
            return result

        def start_pair(ttl=60, *options):
            process = subprocess.Popen([str(pack), "pair", "start", "--ttl", str(ttl), "--json", *options],
                                       env=env, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
            line = process.stdout.readline()
            check(line, f"pair start emitted no QR payload: {process.poll()}")
            payload = json.loads(line)
            return process, payload, payload.get("offer", payload)

        def post(url, body):
            target = urlsplit(url)
            connection = http.client.HTTPConnection(target.hostname, target.port, timeout=12)
            connection.request("POST", target.path, body=body,
                               headers={"Content-Type": "application/json"})
            response = connection.getresponse()
            result = response.status, response.getheader("Content-Type"), response.read()
            connection.close()
            return result

        def expect_closed(url):
            target = urlsplit(url)
            for _ in range(30):
                try:
                    with socket.create_connection((target.hostname, target.port), timeout=1):
                        pass
                except ConnectionRefusedError:
                    return
                time.sleep(0.1)
            check(False, "pairing listener accepted a connection after the session closed")

        try:
            socket_path = Path(runtime) / "app/dev.collie.Pack/supervisor.sock"
            for _ in range(200):
                if socket_path.is_socket():
                    break
                check(daemon.poll() is None, f"Pack daemon exited: {daemon.stderr.read()!r}"
                      if daemon.poll() is not None else "")
                time.sleep(0.05)
            check(socket_path.is_socket(), "Pack daemon did not open its private socket")

            offline_process, offline_payload, unbound = start_pair(60, "--listen", "127.0.0.1:0")
            check("provider_origin" not in unbound, "external offer advertised a configured origin")
            check(offline_payload.get("collie_pairing_transport") == 1 and
                  urlsplit(offline_payload["submit_url"]).hostname == "127.0.0.1",
                  "the explicit loopback listen address was not advertised")
            offline_url = offline_payload["submit_url"]
            target = urlsplit(offline_url)
            with socket.create_connection((target.hostname, target.port), timeout=1) as slow:
                slow.sendall(b"POST /pairing/v1/submit HTTP/1.1\r\n")
                time.sleep(0.1)
                offline_process.send_signal(signal.SIGINT)
                stdout, stderr = offline_process.communicate(timeout=15)
                check(b"Pairing cancelled" in stderr, "Ctrl-C did not cancel the active pairing session")
                expect_closed(offline_url)
            check(json.loads(cli("pair", "status", unbound["session_id"]).stdout)["state"] == "cancelled",
                  "Ctrl-C cancellation did not persist")

            cli("route", "set", "url", "--url", origin)
            process, payload, bound = start_pair(60)
            session = bound["session_id"]
            check(payload.get("collie_pairing_transport") == 1,
                  "Pack did not advertise its temporary private-LAN submit URL")
            check(bound["provider_origin"] == origin, "self-hosted offer omitted its origin")
            check(json.loads(cli("pair", "status", session).stdout)["state"] == "active",
                  "Pack did not report the active session")
            enrollment = json.loads(json.dumps(fixture))
            enrollment["subscription"]["endpoint"] = f"{origin}/topic?up=1"
            mismatch = json.loads(json.dumps(enrollment))
            mismatch["subscription"]["endpoint"] = "https://1.0.0.1/topic?up=1"
            _, _, wrong = seal(contract, bound, mismatch)
            url = payload["submit_url"]
            status_code, _, response_body = post(url, wrong)
            check(status_code == 400 and json.loads(response_body) == {"error": "invalid_endpoint"},
                  "temporary HTTP endpoint did not safely reject a bad enrollment")
            wrong_session = json.loads(wrong)
            wrong_session["session_id"] = "00000000-0000-4000-8000-000000000000"
            status_code, _, response_body = post(url, contract.compact(wrong_session))
            check(status_code == 400 and json.loads(response_body) == {"error": "invalid_session"},
                  "temporary HTTP endpoint forwarded a mismatched session")
            status_code, _, response_body = post(url, b"x" * 11265)
            check(status_code == 413 and response_body == b'{"error":"input_too_large"}',
                  "temporary HTTP endpoint did not enforce the exact 11264-byte cap")
            check(json.loads(cli("pair", "status", session).stdout)["state"] == "active",
                  "HTTP rejection consumed the live session")
            client, request, exact = seal(contract, bound, enrollment)
            status_code, content_type, response_body = post(url, exact)
            check(status_code == 200 and content_type == "application/json",
                  "temporary endpoint did not return an authenticated JSON receipt")
            receipt = contract.open_receipt(bound, request, json.loads(response_body), client)
            check(receipt["status"] == "accepted" and receipt["selected_event_version"] == 3,
                  "Pack lost the authenticated receipt")
            expect_closed(url)
            stdout, stderr = process.communicate(timeout=20)
            check(process.returncode == 0 and b"Verified encrypted_v3 enrollment" in stderr
                  and origin.encode() in stderr, "CLI did not verify the successful HTTP pairing")
            consumed = json.loads(cli("pair", "status", session).stdout)
            check(consumed["state"] == "consumed" and consumed["enrollment"]["endpoint_origin"] == origin,
                  "Pack did not report the consumed session's verified enrollment")
            cli("pair", "submit", "--stdin", input=exact, error=b"session_consumed")
            cli("pair", "submit", "--stdin", input=b"x" * 11265, error=b"11264")
            status = json.loads(cli("status", "--json").stdout)
            check(status["devices_verified"] and any(
                device["mode"] == "encrypted_v3" and device["endpoint_origin"] == origin
                for device in status["devices"]
            ), "Pack did not verify the imported device and origin")

            expiring_process, expiring_payload, expiring = start_pair(1)
            check(expiring_payload.get("collie_pairing_transport") == 1,
                  "expiry proof has no temporary submit URL")
            expiring_url = expiring_payload["submit_url"]
            _, expiring_stderr = expiring_process.communicate(timeout=15)
            check(expiring_process.returncode == 0 and
                  (b"offer expired" in expiring_stderr or b"session expired" in expiring_stderr),
                  f"CLI did not finish when the offer expired: {expiring_stderr!r}")
            expect_closed(expiring_url)
            check(json.loads(cli("pair", "status", expiring["session_id"]).stdout)["state"] == "expired",
                  "expired pairing status did not persist")
        finally:
            daemon.terminate()
            try:
                daemon.communicate(timeout=10)
            except subprocess.TimeoutExpired:
                daemon.kill()
                daemon.communicate()


def main():
    if len(sys.argv) != 4:
        raise SystemExit(__doc__)
    binary, source, pack = (Path(argument).resolve() for argument in sys.argv[1:])
    commit = subprocess.check_output(["git", "-C", str(source), "rev-parse", "HEAD"], text=True).strip()
    check(commit == PIN, f"CollieSocket source must be {PIN}, got {commit}")
    contract = load_contract(source)
    scratch = Path(os.environ.get("PACK_TEST_SCRATCH",
                                  str(Path.home() / "agent-scratch/collie-pack")))
    scratch.mkdir(parents=True, exist_ok=True)
    state = Path(tempfile.mkdtemp(prefix="pairing-", dir=scratch))
    atexit.register(shutil.rmtree, state, ignore_errors=True)
    db, vapid = state / "db.sqlite", state / "vapid.key"
    data = run(binary, "/dev/null", "vapid", "generate").stdout.strip()
    check(data, "CollieSocket did not generate a VAPID key")
    vapid.write_bytes(data + b"\n")
    vapid.chmod(0o600)
    config = state / "config.toml"
    config.write_text(f'db = {json.dumps(str(db))}\nvapid_key_file = {json.dumps(str(vapid))}\nallowed_endpoints = ["*"]\nallowed_uuids = ["*"]\nwebserver = false\nready_port = 18021\n')
    config.chmod(0o600)
    fixture = json.loads((ROOT / "desktop/test/fixtures/enrollment-keyed-v3.json").read_text())
    fixture["subscription"]["endpoint"] = "https://1.1.1.1/topic"
    origin = "https://1.1.1.1"

    created = run(binary, config, "pairing", "create", "--host-label", "Pairing proof",
                  "--provider-origin", origin, "--ttl-seconds", "300")
    offer = json.loads(created.stdout)
    session = offer["session_id"]
    check(offer["provider_origin"] == origin, "self-hosted provider origin was not advertised")
    status = json.loads(run(binary, config, "pairing", "status", session).stdout)
    check(status["state"] == "active", "new session is not active")

    client, request, exact = seal(contract, offer, fixture)
    submitted = run(binary, config, "pairing", "submit", "--stdin", input=exact)
    response = json.loads(submitted.stdout)
    receipt = contract.open_receipt(offer, request, response, client)
    check(receipt["status"] == "accepted" and receipt["selected_event_version"] == 3,
          "receipt did not confirm encrypted v3 enrollment")
    check(b"SYNTHETIC-NOT-A-SIGNAL-CREDENTIAL" not in submitted.stdout + submitted.stderr,
          "pairing output exposed enrollment credentials")
    status = json.loads(run(binary, config, "pairing", "status", session).stdout)
    check(status["state"] == "consumed", "successful session was not consumed")
    replay = run(binary, config, "pairing", "submit", "--stdin", input=exact, okay=False)
    check(b"SYNTHETIC-NOT-A-SIGNAL-CREDENTIAL" not in replay.stdout + replay.stderr,
          "replay diagnostics exposed enrollment credentials")
    enrollment_status = json.loads(run(binary, config, "enrollment", "status").stdout)
    check(any(item.get("mode") == "encrypted_v3" for item in enrollment_status["enrollments"]),
          "successful pairing did not import a verified encrypted_v3 enrollment")

    mismatch_offer = json.loads(run(binary, config, "pairing", "create", "--host-label", "Mismatch proof",
                                    "--provider-origin", origin).stdout)
    mismatch_enrollment = json.loads(json.dumps(fixture))
    mismatch_enrollment["request_id"] = "33333333-3333-4333-8333-333333333333"
    mismatch_enrollment["subscription"]["endpoint"] = "https://1.0.0.1/topic"
    _, _, mismatch_bytes = seal(contract, mismatch_offer, mismatch_enrollment)
    mismatch = run(binary, config, "pairing", "submit", "--stdin", input=mismatch_bytes, okay=False)
    check(b"SYNTHETIC-NOT-A-SIGNAL-CREDENTIAL" not in mismatch.stdout + mismatch.stderr,
          "origin mismatch diagnostics exposed enrollment credentials")
    mismatch_state = json.loads(run(binary, config, "pairing", "status", mismatch_offer["session_id"]).stdout)
    check(mismatch_state["state"] == "active", "rejected origin mismatch consumed the session")

    cancel_offer = json.loads(run(binary, config, "pairing", "create", "--host-label", "Cancel proof").stdout)
    run(binary, config, "pairing", "cancel", cancel_offer["session_id"])
    cancelled_state = json.loads(run(binary, config, "pairing", "status", cancel_offer["session_id"]).stdout)
    check(cancelled_state["state"] == "cancelled", "cancel did not persist terminal state")
    _, _, cancelled_bytes = seal(contract, cancel_offer, fixture)
    invalid = run(binary, config, "pairing", "submit", "--stdin", input=cancelled_bytes, okay=False)
    check(b"invalid_session" in invalid.stderr or b"invalid_session" in invalid.stdout,
          "cancelled submission did not return invalid_session")
    check(b"SYNTHETIC-NOT-A-SIGNAL-CREDENTIAL" not in invalid.stdout + invalid.stderr,
          "invalid-session diagnostics exposed enrollment credentials")

    oversized = run(binary, config, "pairing", "submit", "--stdin", input=b"x" * 11265, okay=False)
    check(b"input_too_large" in oversized.stderr or b"input_too_large" in oversized.stdout,
          "sidecar did not reject oversized request input")
    pack_proof(pack, binary, state, contract, fixture, origin)
    print("Pairing proof passed: automatic HTTP receipt/session/cap/cancel/expiry, encrypted_v3 import, offline replay and origin checks")
    # Remove only the synthetic test state created above.
    shutil.rmtree(state)


if __name__ == "__main__":
    main()
