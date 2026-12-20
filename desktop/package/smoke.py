"""Start the packaged supervisor in a private account directory and exercise its services."""
import json
import os
from pathlib import Path
import signal
import socket
import subprocess
import sys
import tempfile
import time


def request(path, cmd, **fields):
    with socket.socket(socket.AF_UNIX) as conn:
        conn.settimeout(15)
        conn.connect(str(path))
        conn.sendall(json.dumps({"cmd": cmd, **fields}).encode() + b"\n")
        reply = json.loads(conn.makefile("rb").readline())
        if not reply["ok"]:
            raise RuntimeError(f"{cmd}: {reply.get('error')}")
        return reply


def smoke(image, root):
    runtime = root / "run"
    runtime.mkdir(mode=0o700)
    env = dict(os.environ, HOME=str(root), XDG_DATA_HOME=str(root / "data"),
               XDG_RUNTIME_DIR=str(runtime))
    window = subprocess.Popen([image, "window"], env=env, start_new_session=True)
    path = runtime / "app/dev.collie.Pack/supervisor.sock"
    try:
        for _ in range(120):
            if window.poll() is not None:
                raise RuntimeError(f"Pack window exited with {window.returncode}")
            if path.exists():
                break
            time.sleep(0.5)
        request(path, "status")
        os.killpg(window.pid, signal.SIGTERM)
        window.wait(timeout=20)
        request(path, "set_local_provider", enabled=True)
        request(path, "set_barkup", enabled=True)
        for _ in range(60):
            status = request(path, "status")["status"]
            if (status["whistle"]["responding"] and status["barkup"]["service"]["responding"]
                    and status["devices_verified"]):
                break
            time.sleep(0.5)
        else:
            raise RuntimeError("bundled relay, push provider or backup service failed readiness")
        request(path, "barkup_pair_create")
    finally:
        if window.poll() is None:
            os.killpg(window.pid, signal.SIGTERM)
            window.wait(timeout=20)
        if path.exists():
            request(path, "stop")
            for _ in range(100):
                if not path.exists():
                    break
                time.sleep(0.1)
            else:
                raise RuntimeError("supervisor did not release its socket")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(dir=os.environ.get("RUNNER_TEMP")) as folder:
        smoke(sys.argv[1], Path(folder))
