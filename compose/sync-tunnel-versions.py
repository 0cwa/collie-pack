#!/usr/bin/env python3
"""Copy the Cloudflare and Tailscale versions in compose.yml to every other file that names them.

Dependabot updates compose.yml but cannot read the Quadlet units or the app downloads.
Usage: python3 compose/sync-tunnel-versions.py [--check]
--check changes nothing and fails if a copy or pinned image digest differs.
"""

import json
from pathlib import Path
import re
import sys
import urllib.request

ROOT = Path(__file__).resolve().parent.parent
FLATPAK = "desktop/flatpak/im.collie.Pack.yml"
SIDECARS = "desktop/package/sidecars.sh"
VERSION_RE = r"v?[0-9]+(?:\.[0-9]+)+"
DIGEST_RE = r"[0-9a-f]{64}"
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
# Container image references that must keep both tag and @sha256:<digest> in sync with compose.yml.
PINNED_IMAGES = {
    "cloudflare/cloudflared": [
        ("compose/compose.yml", r"image: cloudflare/cloudflared:"),
        ("compose/Containerfile.pack-headless", r"cloudflare/cloudflared:"),
        ("compose/quadlet/collie-pack-cloudflare.container", r"cloudflare/cloudflared:"),
    ],
}
DIGESTS = [
    (FLATPAK, r"cloudflared-linux-amd64\n\s+sha256: ", "cloudflared-linux-amd64"),
    *((SIDECARS, rf"asset={re.escape(asset)}\n\s+digest=", asset) for asset in (
        "cloudflared-darwin-arm64.tgz", "cloudflared-darwin-amd64.tgz", "cloudflared-windows-amd64.exe")),
]


def replace(file, before, value, new, root=ROOT):
    """Set the one `value` after `before` in `file` to `new`. Return the old value."""
    path = root / file
    text = path.read_text(encoding="utf-8")
    matches = list(re.finditer(f"(?:{before})({value})", text))
    if len(matches) != 1:
        sys.exit(f"{file}: expected one match for {before!r}, found {len(matches)}")
    start, end = matches[0].span(1)
    if new is not None and text[start:end] != new:
        path.write_text(text[:start] + new + text[end:], encoding="utf-8")
    return text[start:end]


def replace_pinned_image(file, before, new_tag=None, new_digest=None, root=ROOT):
    """Read or update a `<tag>@sha256:<digest>` reference after `before`.

    Fails if the reference is missing or not pinned by `@sha256:<64-hex>`.
    """
    path = root / file
    text = path.read_text(encoding="utf-8")
    pattern = rf"(?:{before})({VERSION_RE})(?:@sha256:({DIGEST_RE}))?(?![A-Za-z0-9_.:@-])"
    matches = list(re.finditer(pattern, text))
    if len(matches) != 1:
        sys.exit(f"{file}: expected one image match for {before!r}, found {len(matches)}")
    match = matches[0]
    old_tag = match.group(1)
    old_digest = match.group(2)
    if new_tag is None and new_digest is None:
        if old_digest is None:
            sys.exit(f"{file}: unpinned image reference for {before!r} (missing @sha256:<digest>)")
        return old_tag, old_digest
    tag = new_tag if new_tag is not None else old_tag
    digest = new_digest if new_digest is not None else old_digest
    if digest is None or not re.fullmatch(DIGEST_RE, digest):
        sys.exit(f"{file}: invalid or missing sha256 digest for {before!r}")
    start = match.start(1)
    end = match.end(2) if old_digest is not None else match.end(1)
    replacement = f"{tag}@sha256:{digest}"
    if text[start:end] != replacement:
        path.write_text(text[:start] + replacement + text[end:], encoding="utf-8")
    return old_tag, old_digest


def fetch_docker_hub_digest(repository, tag):
    """Fetch the multi-arch manifest/index sha256 digest for a Docker Hub image tag."""
    token_url = (
        f"https://auth.docker.io/token?service=registry.docker.io"
        f"&scope=repository:{repository}:pull"
    )
    with urllib.request.urlopen(token_url, timeout=30) as response:
        token = json.load(response)["token"]
    manifest_req = urllib.request.Request(
        f"https://registry-1.docker.io/v2/{repository}/manifests/{tag}",
        method="HEAD",
        headers={
            "Authorization": f"Bearer {token}",
            "Accept": (
                "application/vnd.oci.image.index.v1+json, "
                "application/vnd.docker.distribution.manifest.list.v2+json, "
                "application/vnd.docker.distribution.manifest.v2+json"
            ),
        },
    )
    with urllib.request.urlopen(manifest_req, timeout=30) as response:
        digest = response.headers.get("Docker-Content-Digest", "")
    if not re.fullmatch(rf"sha256:{DIGEST_RE}", digest):
        sys.exit(f"Docker Hub returned unexpected digest for {repository}:{tag}: {digest!r}")
    return digest.removeprefix("sha256:")


def sync_all(check, root=ROOT):
    stale = []
    for image, copies in COPIES.items():
        wanted = replace("compose/compose.yml", rf"image: {image}:", VERSION_RE, None, root=root)
        for file, before in copies:
            found = replace(file, before, VERSION_RE, None if check else wanted, root=root)
            if found != wanted:
                stale.append(f"{file}: {image} {found}, compose.yml has {wanted}")
    for image, refs in PINNED_IMAGES.items():
        source_file, source_before = refs[0]
        if check:
            wanted_tag, wanted_digest = replace_pinned_image(source_file, source_before, root=root)
            for file, before in refs[1:]:
                found_tag, found_digest = replace_pinned_image(file, before, root=root)
                if found_tag != wanted_tag or found_digest != wanted_digest:
                    stale.append(
                        f"{file}: {image} {found_tag}@sha256:{found_digest}, "
                        f"{source_file} has {wanted_tag}@sha256:{wanted_digest}"
                    )
        else:
            wanted_tag = replace(source_file, source_before, VERSION_RE, None, root=root)
            wanted_digest = fetch_docker_hub_digest(image, wanted_tag)
            for file, before in refs:
                old_tag, old_digest = replace_pinned_image(
                    file, before, new_tag=wanted_tag, new_digest=wanted_digest, root=root
                )
                if old_tag != wanted_tag or old_digest != wanted_digest:
                    stale.append(
                        f"{file}: updated {image} to {wanted_tag}@sha256:{wanted_digest}"
                    )
    if check:
        if stale:
            sys.exit("\n".join([*stale, "Run python3 compose/sync-tunnel-versions.py and commit the result."]))
        return
    print("\n".join(stale) or "All versions and digests already match.")
    tag = replace("compose/compose.yml", "image: cloudflare/cloudflared:", VERSION_RE, None, root=root)
    with urllib.request.urlopen(
            f"https://api.github.com/repos/cloudflare/cloudflared/releases/tags/{tag}", timeout=30) as response:
        assets = {asset["name"]: asset["digest"] for asset in json.load(response)["assets"]}
    for file, before, asset in DIGESTS:
        replace(file, before, DIGEST_RE, assets[asset].removeprefix("sha256:"), root=root)


def main():
    if sys.argv[1:] not in ([], ["--check"]):
        sys.exit(__doc__)
    sync_all(check=bool(sys.argv[1:]))


if __name__ == "__main__":
    main()
