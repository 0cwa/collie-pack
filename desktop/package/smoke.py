"""Start the packaged supervisor in a private account directory and exercise its services."""
import json
import os
from pathlib import Path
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
    process = subprocess.Popen([image, "daemon"], env=env)
    path = runtime / "app/dev.collie.Pack/supervisor.sock"
    try:
        for _ in range(120):
            if process.poll() is not None:
                raise RuntimeError(f"supervisor exited with {process.returncode}")
            if path.exists():
                break
            time.sleep(0.5)
        request(path, "set_local_provider", enabled=True)
        request(path, "set_barkup", enabled=True)
        for _ in range(60):
            status = request(path, "status")["status"]
            if status["whistle"]["responding"] and status["barkup"]["service"]["responding"]:
                break
            time.sleep(0.5)
        else:
            raise RuntimeError("bundled Whistle and Barkup did not become ready")
        request(path, "stop")
        if process.wait(timeout=20):
            raise RuntimeError("supervisor failed to stop cleanly")
    finally:
        if process.poll() is None:
            process.terminate()
            process.wait(timeout=20)


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(dir=os.environ.get("RUNNER_TEMP")) as folder:
        smoke(sys.argv[1], Path(folder))
