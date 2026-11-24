#!/usr/bin/env python3
"""Turn the latest approved GitHub release assets into a Pages artifact."""

import argparse
import json
from pathlib import Path, PurePosixPath
import re
import subprocess
import tarfile

from stage import KEY_FILE, public_url, stage


PAGES_SIZE_LIMIT = 1_000_000_000


def unpack_repository(archive, output):
    with tarfile.open(archive, "r:gz") as export:
        members = export.getmembers()
        paths = set()
        size = 0
        for member in members:
            path = PurePosixPath(member.name)
            if (not path.parts or path.parts[0] != "repo" or ".." in path.parts
                    or path in paths or not (member.isdir() or member.isfile())):
                raise ValueError(f"invalid repository archive entry: {member.name}")
            paths.add(path)
            size += member.size
            if size >= PAGES_SIZE_LIMIT:
                raise ValueError("repository export exceeds the GitHub Pages size limit")
        output.mkdir()
        export.extractall(output, members=members, filter="data")


def prepare(assets, output, tag, source_commit, pages_url, fingerprint):
    manifest = assets / "collie-pack-release.json"
    release = json.loads(manifest.read_text(encoding="utf-8"))
    if not isinstance(release, dict) or release.get("approved") is not True:
        raise ValueError("publication requires explicitly approved release inputs")
    if release.get("release_id") != tag or release.get("source_commit") != source_commit:
        raise ValueError("release manifest must match the release tag and its Pack commit")
    if (not re.fullmatch(r"[0-9A-F]{40}", fingerprint)
            or release.get("signing_fingerprint") != fingerprint):
        raise ValueError("release manifest must match PACK_SIGNING_FINGERPRINT")
    if public_url(release, "repository_url").rstrip("/") != f"{pages_url.rstrip('/')}/repo":
        raise ValueError("release repository URL must match the GitHub Pages repository URL")

    for name in ("pack_source_url", "corresponding_source_url"):
        subprocess.run(
            ["curl", "--disable", "--fail", "--silent", "--show-error", "--head",
             "--location", "--proto", "=https", "--proto-redir", "=https",
             "--max-time", "30", "--output", "/dev/null", public_url(release, name)],
            check=True,
        )

    unpack_repository(assets / "collie-pack-flatpak-repo.tar.gz", output)
    stage(output.absolute(), manifest, assets / KEY_FILE)
    if sum(path.stat().st_size for path in output.rglob("*") if path.is_file()) > PAGES_SIZE_LIMIT:
        raise ValueError("staged site exceeds the GitHub Pages size limit")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("assets", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--tag", required=True)
    parser.add_argument("--source-commit", required=True)
    parser.add_argument("--pages-url", required=True)
    parser.add_argument("--signing-fingerprint", required=True)
    args = parser.parse_args()
    try:
        prepare(args.assets, args.output, args.tag, args.source_commit,
                args.pages_url, args.signing_fingerprint)
    except (OSError, ValueError, KeyError, tarfile.TarError, subprocess.CalledProcessError) as error:
        parser.exit(1, f"Pack publication refused: {error}\n")


if __name__ == "__main__":
    main()
