#!/usr/bin/env python3
"""Offer a backup to a connected phone with the built Pack daemon, the real CollieSocket and the real Barkup.

Run it in an isolated network namespace that has one private IPv4 address. The push server is a local fake and the
phone is the Python phone of CollieSocket's backup-offer/v1 contract. All data is made up.
"""
import base64
import http.client
import importlib.util
import json
import os
from pathlib import Path
import shutil
import socket
import ssl
import subprocess
import sys
import tempfile
import time

APP = "im.collie.Pack"
SECOND_ACCOUNT = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb"
ORIGIN = "https://push.example.org"
# Records what Pack hands to CollieSocket, then runs the real one. `forge` makes it report another number.
SHIM = """#!/bin/sh
case " $* " in *" backup "*) ;; *) exec '{real}' "$@";; esac
printf '%s\\n' "$*" >> '{seen}/args'
cat > '{seen}/line'
if [ -e '{seen}/forge' ]; then
  '{real}' "$@" < '{seen}/line' | sed 's/"confirmation_code":"[0-9]*"/"confirmation_code":"none"/'
else
  exec '{real}' "$@" < '{seen}/line'
fi
"""
# Records the line that Barkup prints, then passes it on. `during` holds a change to make at that moment. Barkup gets an empty environment, so only builtins are used.
BARKUP_SHIM = """#!/bin/sh
[ "$1" = pair ] || exec '{real}' "$@"
line=$('{real}' "$@") || exit
printf '%s\\n' "$line" > '{seen}/printed'
[ ! -e '{seen}/during' ] || . '{seen}/during'
printf '%s\\n' "$line"
"""


def load(path, name):
    spec = importlib.util.spec_from_file_location(name, path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def wait_for(check, what):
    problem = None
    for _ in range(150):
        try:
            result = check()
            if result:
                return result
        except OSError as error:
            problem = error
        time.sleep(0.1)
    raise AssertionError(f"timed out waiting for {what}: {problem}")


def listening(port):
    """Whether anything listens on this port, on any address."""
    rows = Path("/proc/net/tcp").read_text().splitlines()[1:]
    return any(int(row.split()[1].split(":")[1], 16) == port and row.split()[3] == "0A" for row in rows)


def redeem(offer, label):
    """Pair as a phone does: TLS pinned to the certificate in the offer."""
    context = ssl.create_default_context(cadata=ssl.DER_cert_to_PEM_cert(base64.b64decode(offer["certificate"])))
    host = offer["url"].removeprefix("https://").removesuffix(":18083")
    connection = http.client.HTTPSConnection("barkup.invalid", 18083, context=context, timeout=5)
    connection.sock = context.wrap_socket(socket.create_connection((host, 18083), 5), server_hostname="barkup.invalid")
    connection.request("POST", "/v1/pair/redeem", json.dumps({"token": offer["token"], "label": label}),
                       {"Content-Type": "application/json"})
    response = connection.getresponse()
    return response.status, response.read()


def proof(binary, bins, source, root):
    server = load(source / "tests/server_cli.py", "server_cli")
    contract = server.load_contract("backup-offer/v1")
    push = load(source / "crates/colliesocket-push/tools/check_fixtures.py", "check_fixtures")
    metadata = json.loads((source / "crates/colliesocket-push/fixtures/metadata.json").read_text())
    provider = server.Provider()

    seen, tools = root / "seen", root / "bin"
    seen.mkdir()
    tools.mkdir()
    for name, text in (("collie-barkup", BARKUP_SHIM.format(real=bins / "collie-barkup", seen=seen)),
                       ("colliesocket", SHIM.format(real=bins / "colliesocket", seen=seen)),
                       ("collie-whistle", "#!/bin/sh\nexec sleep 600\n")):
        (tools / name).write_text(text)
        (tools / name).chmod(0o755)

    data = root / "data/collie-pack"
    env = {**os.environ, "HOME": str(root), "XDG_DATA_HOME": str(root / "data"), "XDG_RUNTIME_DIR": str(root / "run"),
           "XDG_CONFIG_HOME": str(root / "config"), "COLLIE_PACK_BIN_DIR": str(tools),
           "DBUS_SESSION_BUS_ADDRESS": f"unix:path={root / 'no-session-bus'}"}

    replies = []

    def request(cmd, **arguments):
        with socket.socket(socket.AF_UNIX) as connection:
            connection.settimeout(40)
            connection.connect(str(root / "run/app" / APP / "supervisor.sock"))
            connection.sendall(json.dumps({"cmd": cmd, **arguments}).encode() + b"\n")
            reply = connection.makefile("rb").readline()
        replies.append(reply)
        return json.loads(reply)

    def barkup():
        return request("status")["status"]["barkup"]

    def refused(reason, phone, changed=False):
        sent, before = provider.count, barkup()
        reply = request("barkup_offer_phone", **phone)
        assert not reply["ok"] and not reply.get("detail") and reason in reply["error"], reply
        assert provider.count == sent + changed, f"{reason}: unexpected push"
        if changed:
            provider.take()
        after = barkup()
        assert all(before[key] == after[key] for key in ("enabled", "phone", "tunnel")), "a refusal changed access"

    output = (root / "daemon.log").open("wb")
    process = subprocess.Popen([binary, "daemon"], env=env, cwd=root, stdout=output, stderr=output)
    try:
        wait_for(lambda: request("status")["ok"], "Pack")
        config = data / "colliesocket/config.toml"
        text = "\n".join(line for line in config.read_text().splitlines() if not line.startswith("allowed_endpoints"))
        config.write_text(f'allowed_endpoints = ["{provider.origin}"]\n{text}\n')

        phones = []
        for number, account in enumerate((server.ACCOUNT, SECOND_ACCOUNT), 1):
            value = json.loads((source / "contracts/encrypted-push/v4/fixtures/bridge.json").read_text())
            value.update(account_id=account, receiver_id=server.identifier(700 + number),
                         request_id=server.identifier(710 + number), label=f"Phone {number}")
            value["subscription"].update(endpoint=f"{provider.origin}/phone-{number}", p256dh=metadata["p256dh"],
                                         auth=metadata["auth"], instance=f"instance-{number}")
            result = subprocess.run([bins / "colliesocket", "-c", config, "enrollment", "import", "--stdin"],
                                    input=server.compact(value), capture_output=True, check=False)
            assert result.returncode == 0, result.stderr.decode()
            subscription = value["subscription"]
            phones.append(({"account_id": account, "receiver_id": value["receiver_id"]}, f"/phone-{number}",
                           contract.Phone(account, value["receiver_id"], subscription["instance"],
                                          subscription["subscription_epoch"], value["request_id"])))
        # CollieSocket starts now that it has phones. Its first pushes confirm the import and are not offers.
        assert request("set_relay", enabled=True)["ok"]
        wait_for(lambda: request("status")["status"]["colliesocket"]["state"] == "running", "CollieSocket")
        subprocess.run([bins / "colliesocket", "-c", config, "push", "drain"], capture_output=True, check=False)
        time.sleep(0.5)
        while not provider.requests.empty():
            provider.take()

        def capture(path):
            observed, _, body = provider.take()
            assert observed == path, "the request went to another phone"
            return push.decrypt(body, push.secret(metadata["receiver_private"]), push.b64(metadata["auth"]))

        # Offering a backup never turns on network access by itself.
        first, path, phone = phones[0]
        refused("Turn on Collie Barkup", first)
        assert not barkup()["enabled"] and not listening(18082) and not listening(18083)
        assert request("set_barkup", enabled=True)["ok"]
        wait_for(lambda: barkup()["service"]["responding"], "local Barkup")
        refused("phone access first", first)
        assert not listening(18083)

        assert request("set_barkup", enabled=True, phone=True, keep_tunnel=True)["ok"]
        wait_for(lambda: barkup()["service"]["responding"], "Barkup with phone access")
        assert not barkup()["tunnel"]
        tokens = []

        def offer(target, path, phone):
            phone.forget()  # The owner gave up on an earlier request.
            reply = request("barkup_offer_phone", **target)
            assert reply["ok"], reply["error"]
            answer, now = reply["detail"], int(time.time())
            assert set(answer) == {"confirmation_code", "expires_at"}
            printed = (seen / "printed").read_text()
            offer_id = phone.receive(capture(path), now)
            phone.open(offer_id, now)
            attempt, received = phone.confirm(offer_id, answer["confirmation_code"], now)
            parsed = json.loads(received)
            if "tunnel" in parsed:
                assert parsed == {**json.loads(printed), "tunnel": ORIGIN}, "Pack changed more than the tunnel"
            else:
                assert received + "\n" == printed, "the phone got a different line than Barkup printed"
            assert parsed["expires_at"] == answer["expires_at"]
            tokens.append(parsed["token"])
            return answer, parsed, attempt

        answer, parsed, attempt = offer(first, path, phone)
        assert "tunnel" not in parsed
        status, body = redeem(parsed, "Pixel")
        assert status == 200
        tokens.append(json.loads(body)["token"])
        phone.finish(attempt, "backup")
        assert redeem(parsed, "Second")[0] == 403, "the token worked twice"

        target, second_path, second = phones[1]
        offer(target, second_path, second)

        # The public address joins the offer only after the owner allowed it.
        assert request("set_route", route={"kind": "url", "url": ORIGIN}, endpoint_policy="allow_external")["ok"]
        assert "tunnel" not in offer(first, path, phone)[1]
        assert request("set_barkup", enabled=True, phone=True, tunnel=True)["ok"]
        wait_for(lambda: barkup()["service"]["responding"] and listening(18084), "remote access")
        assert offer(first, path, phone)[1]["tunnel"] == ORIGIN
        # A window with an old status asks for phone access again.
        assert request("set_barkup", enabled=True, phone=True, keep_tunnel=True)["ok"]
        assert barkup()["tunnel"], "access from away was turned off"

        refused("no_such_receiver", {**first, "receiver_id": target["receiver_id"]})
        provider.statuses.put(503)
        refused("provider_refused", first, changed=True)
        (seen / "forge").touch()
        refused("number_mismatch", first, changed=True)
        (seen / "forge").unlink()
        tokens.append(json.loads((seen / "line").read_text())["token"])

        # The owner paused CollieSocket: no offer is made and nothing is sent.
        (seen / "printed").unlink()
        assert request("set_relay", enabled=False)["ok"]
        refused("CollieSocket is paused", first)
        assert not (seen / "printed").exists(), "Barkup made an offer although CollieSocket was paused"
        assert request("set_relay", enabled=True)["ok"]
        offer(first, path, phone)

        # A pause, or the end of phone access, while Barkup makes the offer: nothing is sent.
        for flag, reason in (("relay-paused", "CollieSocket is paused"), ("barkup-enabled", "Phone backups were turned off")):
            (seen / "during").write_text(f": > '{data / flag}'\n")
            sent = provider.count
            reply = request("barkup_offer_phone", **first)
            assert not reply["ok"] and reason in reply["error"] and provider.count == sent, reply
            tokens.append(json.loads((seen / "printed").read_text())["token"])
            (data / "relay-paused").unlink(missing_ok=True)

        assert request("stop")["ok"]
        assert process.wait(timeout=15) == 0
        arguments = (seen / "args").read_text()
        assert "--stdin" in arguments
        shutil.rmtree(seen)
        files = [file for file in root.rglob("*") if file.is_file() and tools not in file.parents]
        assert any(file.name == "barkup.log" for file in files) and (root / "daemon.log") in files
        for secret in tokens:
            assert secret not in arguments, "the token was an argument"
            assert all(secret.encode() not in reply for reply in replies), "the window could see the token"
            for file in files:
                assert secret.encode() not in file.read_bytes(), f"{file.name} contains a token"
        print(f"PASS: {len(phones)} phones, {len(tokens)} tokens: exact line, same number, one use, no silent access, "
              f"no token in {len(replies)} replies, {len(files)} files or the arguments")
    finally:
        if process.poll() is None:
            process.terminate()
            process.wait(timeout=15)
        provider.close()


if __name__ == "__main__":
    if len(sys.argv) != 5:
        raise SystemExit("usage: backup-offer-proof.py PACK_APP SIDECAR_BIN_DIR COLLIESOCKET_SOURCE SCRATCH_DIR")
    if any(listening(port) for port in range(18080, 18085)):
        raise SystemExit("expected free ports in an isolated network namespace")
    app, sidecars, repository, scratch = (Path(argument).resolve() for argument in sys.argv[1:])
    with tempfile.TemporaryDirectory(prefix="b-", dir=scratch) as directory:
        proof(app, sidecars, repository, Path(directory))
