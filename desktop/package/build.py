#!/usr/bin/env python3
"""Build a native desktop package with the supplied Pack sidecars."""
import argparse
import json
import os
from pathlib import Path
import platform
import subprocess
import shutil
import tempfile


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("bin_dir", type=Path, help="directory of pinned native executables")
    parser.add_argument("--cli", choices=("cargo-tauri", "tauri"), default="cargo-tauri")
    args = parser.parse_args()
    target = {"Linux": "appimage", "Darwin": "dmg", "Windows": "nsis"}.get(platform.system())
    if not target:
        parser.error("build on Linux, macOS or Windows")
    suffix = ".exe" if target == "nsis" else ""
    sources = []
    for name in ("colliesocket", "collie-whistle", "collie-barkup", "pack-tunnel", "cloudflared"):
        source = (args.bin_dir / (name + suffix)).resolve()
        if not source.is_file() or not os.access(source, os.X_OK):
            parser.error(f"missing executable: {source}")
        sources.append(source)

    app = Path(__file__).resolve().parents[1] / "app"
    cli = ["cargo", "tauri"] if args.cli == "cargo-tauri" else [shutil.which("tauri") or "tauri"]
    with tempfile.TemporaryDirectory(dir=os.environ.get("RUNNER_TEMP") or args.bin_dir) as folder:
        bundle = {"active": True}
        if target == "appimage":
            files = {f"/usr/bin/{src.name}": str(src) for src in sources}
            bundle["linux"] = {"appimage": {"files": files}}
        else:
            host = subprocess.check_output(["rustc", "-vV"], text=True)
            triple = next(line.split(": ")[1] for line in host.splitlines() if line.startswith("host: "))
            bundle["externalBin"] = []
            for src in sources:
                base = Path(folder).resolve() / src.stem
                shutil.copy2(src, f"{base}-{triple}{suffix}")
                bundle["externalBin"].append(str(base))
        if target == "dmg":
            # Sign ad hoc so macOS offers "Open Anyway" instead of calling the app damaged.
            # APPLE_SIGNING_IDENTITY overrides this when a Developer ID is available.
            bundle["macOS"] = {"signingIdentity": "-"}
        config = Path(folder).resolve() / "native.conf.json"
        config.write_text(json.dumps({"bundle": bundle}), encoding="utf-8")
        subprocess.run([*cli, "build", "--bundles", target, "--config", str(config), "--", "--locked"],
                       cwd=app, check=True)


if __name__ == "__main__":
    main()
