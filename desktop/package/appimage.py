#!/usr/bin/env python3
"""Build a native Linux AppImage with the supplied Pack sidecars."""
import argparse
import json
import os
from pathlib import Path
import platform
import subprocess


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("bin_dir", type=Path, help="directory of pinned Linux executables")
    parser.add_argument("--cli", choices=("cargo-tauri", "tauri"), default="cargo-tauri")
    args = parser.parse_args()
    if platform.system() != "Linux":
        parser.error("build the AppImage on Linux")

    files = {}
    for name in ("colliesocket", "collie-whistle", "collie-barkup", "cloudflared"):
        source = (args.bin_dir / name).resolve()
        if not source.is_file() or not os.access(source, os.X_OK):
            parser.error(f"missing executable: {source}")
        files[f"/usr/bin/{name}"] = str(source)

    config = {"bundle": {"active": True, "linux": {"appimage": {"files": files}}}}
    app = Path(__file__).resolve().parents[1] / "app"
    cli = ["cargo", "tauri"] if args.cli == "cargo-tauri" else ["tauri"]
    subprocess.run(
        [*cli, "build", "--bundles", "appimage",
         "--config", json.dumps(config), "--", "--locked"],
        cwd=app, check=True,
    )


if __name__ == "__main__":
    main()
