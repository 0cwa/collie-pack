#!/usr/bin/env python3
"""Verify or synchronize every sidecar commit SHA and image tag from compose/sidecar-pins.json.

Usage: python3 compose/sync-sidecar-pins.py [--check]
--check changes nothing and fails if any sidecar pin or short tag drifts from the manifest.
"""

import json
from pathlib import Path
import re
import sys

ROOT = Path(__file__).resolve().parent.parent
MANIFEST = "compose/sidecar-pins.json"
COMMIT_RE = r"[0-9a-f]{40}"
TAG_RE = r"[0-9a-f]{12}"
EOL = r"\r?(?:\n|\Z)"
REQUIRED_SIDECARS = ("colliesocket", "whistle", "barkup")

# Each entry is (file, sidecar, field ("commit" or "tag"), before_regex, after_regex, expected_count).
# The captured pin must sit immediately between `before_regex` and `after_regex`.
TARGETS = [
    # Containerfiles
    ("compose/Containerfile.colliesocket", "colliesocket", "commit", r"ARG COLLIESOCKET_COMMIT=", EOL, 1),
    ("compose/Containerfile.whistle", "whistle", "commit", r"ARG WHISTLE_COMMIT=", EOL, 1),
    ("compose/Containerfile.barkup", "barkup", "commit", r"ARG BARKUP_COMMIT=", EOL, 1),
    ("compose/Containerfile.pack-headless", "colliesocket", "commit", r"'colliesocket ", r" ", 1),
    ("compose/Containerfile.pack-headless", "whistle", "commit", r"'collie-whistle ", r" ", 1),

    # Compose stack
    ("compose/compose.yml", "colliesocket", "tag", r"collie-pack-colliesocket:", EOL, 1),
    ("compose/compose.yml", "colliesocket", "commit", r"COLLIESOCKET_COMMIT: ", EOL, 1),
    ("compose/compose.yml", "whistle", "tag", r"collie-pack-whistle:", EOL, 1),
    ("compose/compose.yml", "whistle", "commit", r"WHISTLE_COMMIT: ", EOL, 1),
    ("compose/compose.yml", "barkup", "tag", r"collie-pack-barkup:", EOL, 1),
    ("compose/compose.yml", "barkup", "commit", r"BARKUP_COMMIT: ", EOL, 1),

    # Quadlet units
    ("compose/quadlet/collie-pack.container", "colliesocket", "tag", r"Image=localhost/collie-pack-colliesocket:", EOL, 1),
    ("compose/quadlet/collie-pack-whistle.container", "whistle", "tag", r"Image=localhost/collie-pack-whistle:", EOL, 1),
    ("compose/quadlet/collie-pack-barkup.container", "barkup", "tag", r"Image=localhost/collie-pack-barkup:", EOL, 1),

    # Isolated registry smoke script
    ("compose/isolated-registry-smoke.sh", "colliesocket", "tag", r"\bcolliesocket:", r"[ ']", 1),
    ("compose/isolated-registry-smoke.sh", "whistle", "tag", r"\bwhistle:", r"[ ']", 1),
    ("compose/isolated-registry-smoke.sh", "barkup", "tag", r"\bbarkup:", r"[ ']", 1),

    # GitHub Actions workflow (both smoke-build and publish-images matrices)
    (
        ".github/workflows/compose.yml",
        "colliesocket",
        "tag",
        r"- name: colliesocket\n\s+file: Containerfile\.colliesocket\n\s+tag: ",
        EOL,
        2,
    ),
    (
        ".github/workflows/compose.yml",
        "whistle",
        "tag",
        r"- name: whistle\n\s+file: Containerfile\.whistle\n\s+tag: ",
        EOL,
        2,
    ),
    (
        ".github/workflows/compose.yml",
        "barkup",
        "tag",
        r"- name: barkup\n\s+file: Containerfile\.barkup\n\s+tag: ",
        EOL,
        2,
    ),

    # Hosted scripts and proofs
    ("hosted/build-sidecars.sh", "whistle", "commit", r"provider_pin=", EOL, 1),
    ("hosted/build-sidecars.sh", "colliesocket", "commit", r"socket_pin=", EOL, 1),
    ("hosted/build-sidecars.sh", "barkup", "commit", r"barkup_pin=", EOL, 1),
    ("hosted/signal-control-proof.py", "colliesocket", "commit", r"PIN = '", r"'", 1),

    # Android and Desktop build scripts, proofs, and Cargo pin
    ("android/build-sidecars.sh", "colliesocket", "commit", r"COLLIESOCKET_COMMIT:-", r"\}", 1),
    ("android/build-sidecars.sh", "whistle", "commit", r"WHISTLE_COMMIT:-", r"\}", 1),
    ("desktop/test/build-sidecars.sh", "whistle", "commit", r"WHISTLE_COMMIT=", EOL, 1),
    ("desktop/test/build-sidecars.sh", "colliesocket", "commit", r"COLLIESOCKET_COMMIT=", EOL, 1),
    ("desktop/test/build-sidecars.sh", "barkup", "commit", r"BARKUP_COMMIT=", EOL, 1),
    ("desktop/test/pairing-sidecar-proof.py", "colliesocket", "commit", r'PIN = "', r'"', 1),
    (
        "desktop/core/Cargo.toml",
        "colliesocket",
        "commit",
        r'colliesocket-recovery = \{ git = "https://github\.com/0cwa/colliesocket", rev = "',
        r'"',
        1,
    ),
    (
        "desktop/Cargo.lock",
        "colliesocket",
        "commit",
        r'name = "colliesocket-recovery"\nversion = "[^"]+"\nsource = "git\+https://github\.com/0cwa/colliesocket\?rev=',
        r"#",
        1,
    ),
    (
        "desktop/Cargo.lock",
        "colliesocket",
        "commit",
        r'name = "colliesocket-recovery"\nversion = "[^"]+"\nsource = "git\+https://github\.com/0cwa/colliesocket\?rev=[0-9a-f]{40}#',
        r'"',
        1,
    ),

    # Documentation contract and build references
    ("compose/README.md", "colliesocket", "commit", r"https://github\.com/0cwa/colliesocket/blob/", r"/", 1),
    ("hosted/README.md", "colliesocket", "commit", r"The current hosted pins are CollieSocket `", r"`", 1),
    ("hosted/README.md", "whistle", "commit", r"and the provider `", r"`", 1),
    ("hosted/README.md", "colliesocket", "commit", r"hosted sender pin\n`", r"`", 1),
    ("hosted/README.md", "colliesocket", "commit", r"https://github\.com/0cwa/colliesocket/blob/", r"/", 4),
    ("hosted/README.md", "colliesocket", "commit", r"git -C /path/to/colliesocket archive ", r" ", 1),
    ("hosted/README.md", "barkup", "commit", r"The installer expects the executable built from\n\[`", r"`", 1),
    ("hosted/README.md", "barkup", "commit", r"https://github\.com/0cwa/collie-barkup/tree/", r"\)", 1),
    ("hosted/README.md", "barkup", "commit", r"https://github\.com/0cwa/collie-barkup/blob/", r"/", 1),
]


def load_manifest(root=ROOT):
    path = root / MANIFEST
    try:
        data = json.loads(path.read_text(encoding="utf-8"))
    except Exception as exc:
        sys.exit(f"{MANIFEST}: failed to read manifest: {exc}")
    if not isinstance(data, dict) or set(data) != set(REQUIRED_SIDECARS):
        sys.exit(f"{MANIFEST}: expected exact keys {list(REQUIRED_SIDECARS)}, found {sorted(data) if isinstance(data, dict) else type(data).__name__}")
    for name in REQUIRED_SIDECARS:
        entry = data[name]
        if not isinstance(entry, dict):
            sys.exit(f"{MANIFEST}: {name} must be an object")
        commit = entry.get("commit", "")
        tag = entry.get("tag", "")
        if not isinstance(commit, str) or not re.fullmatch(COMMIT_RE, commit):
            sys.exit(f"{MANIFEST}: {name}.commit must be a 40-char lowercase hex SHA, got {commit!r}")
        if not isinstance(tag, str) or not re.fullmatch(TAG_RE, tag):
            sys.exit(f"{MANIFEST}: {name}.tag must be a 12-char lowercase hex prefix, got {tag!r}")
        if tag != commit[:12]:
            sys.exit(f"{MANIFEST}: {name}.tag {tag!r} does not match {name}.commit[:12] {commit[:12]!r}")
    return data


def tracked_files():
    return {MANIFEST, *(entry[0] for entry in TARGETS)}


def sync_all(check, root=ROOT):
    pins = load_manifest(root=root)
    stale = []
    # Group replacements per file so edits apply cleanly without overlap issues.
    by_file = {}
    for file, sidecar, field, before, after, expected_count in TARGETS:
        by_file.setdefault(file, []).append((sidecar, field, before, after, expected_count))

    for file, specs in by_file.items():
        path = root / file
        text = path.read_text(encoding="utf-8")
        updated = text
        for sidecar, field, before, after, expected_count in specs:
            wanted = pins[sidecar][field]
            value_re = COMMIT_RE if field == "commit" else TAG_RE
            pattern = re.compile(rf"({before})({value_re})(?={after})")
            matches = list(pattern.finditer(updated))
            if len(matches) != expected_count:
                sys.exit(
                    f"{file}: expected {expected_count} match(es) for {sidecar} {field} "
                    f"({before!r}), found {len(matches)}"
                )
            for match in matches:
                found = match.group(2)
                if found != wanted:
                    stale.append(f"{file}: {sidecar} {field} is {found}, {MANIFEST} has {wanted}")
            if not check:
                updated = pattern.sub(lambda m, w=wanted: m.group(1) + w, updated)
        if not check and updated != text:
            path.write_text(updated, encoding="utf-8")

    if check:
        if stale:
            sys.exit("\n".join([*stale, "Run python3 compose/sync-sidecar-pins.py and commit the result."]))
        return
    print("\n".join(stale) if stale else "All sidecar pins already match compose/sidecar-pins.json.")


def main():
    if sys.argv[1:] not in ([], ["--check"]):
        sys.exit(__doc__)
    sync_all(check=bool(sys.argv[1:]))


if __name__ == "__main__":
    main()
