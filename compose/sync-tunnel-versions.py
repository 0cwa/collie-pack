#!/usr/bin/env python3
"""Copy the Cloudflare and Tailscale versions in compose.yml to every other file that names them.

Dependabot updates compose.yml but cannot read the Quadlet units or the app downloads.
Usage: python3 compose/sync-tunnel-versions.py [--check]
--check changes nothing and fails if a copy differs.
"""

import json
from pathlib import Path
import re
import sys
import urllib.request

ROOT = Path(__file__).resolve().parent.parent
FLATPAK = "desktop/flatpak/im.collie.Pack.yml"
SIDECARS = "desktop/package/sidecars.sh"
# Each pattern matches the text before a version, once per file.
COPIES = {
    "cloudflare/cloudflared": [
        ("compose/Containerfile.pack-headless", r"cloudflare/cloudflared:"),
        ("compose/quadlet/collie-pack-cloudflare.container", r"cloudflare/cloudflared:"),
        ("android/build-sidecars.sh", r"CLOUDFLARED_VERSION:-"),
        (FLATPAK, r"cloudflared/releases/download/"),
        ("desktop/README.md", r"bundles `cloudflared` "),
    ],
    "tailscale/tailscale": [
        ("compose/quadlet/collie-pack-tailscale.container", r"tailscale/tailscale:"),
    ],
}
DIGESTS = [
    (FLATPAK, r"cloudflared-linux-amd64\n\s+sha256: ", "cloudflared-linux-amd64"),
    *((SIDECARS, rf"asset={re.escape(asset)}\n\s+digest=", asset) for asset in (
        "cloudflared-darwin-arm64.tgz", "cloudflared-darwin-amd64.tgz", "cloudflared-windows-amd64.exe")),
]


def replace(file, before, value, new):
    """Set the one `value` after `before` in `file` to `new`. Return the old value."""
    path = ROOT / file
    text = path.read_text(encoding="utf-8")
    matches = list(re.finditer(f"(?:{before})({value})", text))
    if len(matches) != 1:
        sys.exit(f"{file}: expected one match for {before!r}, found {len(matches)}")
    start, end = matches[0].span(1)
    if new is not None and text[start:end] != new:
        path.write_text(text[:start] + new + text[end:], encoding="utf-8")
    return text[start:end]


def main():
    if sys.argv[1:] not in ([], ["--check"]):
        sys.exit(__doc__)
    check = bool(sys.argv[1:])
    version = r"v?[0-9]+(?:\.[0-9]+)+"
    stale = []
    for image, copies in COPIES.items():
        wanted = replace("compose/compose.yml", rf"image: {image}:", version, None)
        for file, before in copies:
            found = replace(file, before, version, None if check else wanted)
            if found != wanted:
                stale.append(f"{file}: {image} {found}, compose.yml has {wanted}")
    if check:
        if stale:
            sys.exit("\n".join([*stale, "Run python3 compose/sync-tunnel-versions.py and commit the result."]))
        return
    print("\n".join(stale) or "All versions already match.")
    tag = replace("compose/compose.yml", "image: cloudflare/cloudflared:", version, None)
    with urllib.request.urlopen(
            f"https://api.github.com/repos/cloudflare/cloudflared/releases/tags/{tag}", timeout=30) as response:
        assets = {asset["name"]: asset["digest"] for asset in json.load(response)["assets"]}
    for file, before, asset in DIGESTS:
        replace(file, before, "[0-9a-f]{64}", assets[asset].removeprefix("sha256:"))


if __name__ == "__main__":
    main()
