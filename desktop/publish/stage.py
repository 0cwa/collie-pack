#!/usr/bin/env python3
"""Stage the static Pack page around an approved, already signed Flatpak repository."""

import argparse
import base64
import configparser
from html import escape
import json
import os
from pathlib import Path
import re
import shutil
import stat
import subprocess
import tempfile
from urllib.parse import unquote, urlsplit

SITE = Path(__file__).with_name("site")
APP_ID = "dev.collie.Pack"
BRANCH = "master"
REF = f"app/{APP_ID}/x86_64/{BRANCH}"
REF_FILE = f"{APP_ID}.flatpakref"
KEY_FILE = "collie-pack.gpg"
FLATHUB = "https://flathub.org/repo/flathub.flatpakrepo"
PLACEHOLDER = re.compile(r"\b(?:todo|tbd|pending|placeholder|unknown|replace-me|example|changeme)\b", re.I)


def field(release, name, pattern):
    value = release.get(name)
    if (not isinstance(value, str) or not re.fullmatch(pattern, value)
            or PLACEHOLDER.search(value) or len(set(value)) == 1):
        raise ValueError(f"missing or invalid {name}")
    return value


def public_url(release, name):
    value = field(release, name, r"https://[^\s\\]+")
    url = urlsplit(value)
    host = url.hostname or ""
    if (not re.fullmatch(r"[a-z0-9-]+(?:\.[a-z0-9-]+)+", host)
            or host.endswith((".example", ".test", ".invalid", ".localhost", ".local"))
            or host in {"example.com", "example.net", "example.org"}
            or url.username or url.password or url.port or url.query or url.fragment
            or not url.path.strip("/") or PLACEHOLDER.search(unquote(url.path))):
        raise ValueError(f"{name} must be an approved public HTTPS URL with a path")
    return value


def check_tree(root):
    for item in root.rglob("*"):
        info = item.lstat()
        if not (stat.S_ISDIR(info.st_mode) or
                (stat.S_ISREG(info.st_mode) and info.st_nlink == 1)):
            raise ValueError(f"static payload requires regular files and directories: {item}")


def run(*args, env=None):
    return subprocess.run(args, env=env, check=True, text=True, stdout=subprocess.PIPE).stdout


def check_repository(repo, key_file, fingerprint, commit, scratch):
    object_path = Path("objects") / commit[:2] / commit[2:]
    metadata = (Path("summary"), Path("summary.sig"),
                object_path.with_suffix(".commit"), object_path.with_suffix(".commitmeta"))
    for path in metadata:
        if not (repo / path).is_file() or (repo / path).stat().st_size == 0:
            raise ValueError(f"missing signed repository metadata: {path}")

    keyring = scratch / "gnupg"
    keyring.mkdir(mode=0o700)
    records = run("gpg", "--no-options", "--homedir", str(keyring), "--batch",
                  "--with-colons", "--show-keys", str(key_file)).splitlines()
    if sum(line.startswith("pub:") for line in records) != 1 or any(
            line.startswith(("sec:", "ssb:")) for line in records):
        raise ValueError("expected one exported public OpenPGP key")
    primary = next((line.split(":")[9] for line in records if line.startswith("fpr:")), "")
    if primary != fingerprint:
        raise ValueError("public key fingerprint differs from the approved fingerprint")

    # Use only local metadata and an isolated Flatpak installation.
    env = os.environ | {
        "FLATPAK_USER_DIR": str(scratch / "flatpak"),
        "XDG_CACHE_HOME": str(scratch / "cache"),
        "XDG_DATA_HOME": str(scratch / "data"),
        "XDG_CONFIG_HOME": str(scratch / "config"),
    }
    legacy = scratch / "summary-only"
    (legacy / object_path.parent).mkdir(parents=True)
    for path in metadata:
        shutil.copyfile(repo / path, legacy / path)

    for name, source in (("pack-summary", legacy), ("pack-release", repo)):
        run("flatpak", "remote-add", "--user", "--no-follow_redirect",
            f"--gpg-import={key_file}", name, source.as_uri(), env=env)
        config = configparser.ConfigParser(interpolation=None)
        config.read(scratch / "flatpak/repo/config")
        remote = config[f'remote "{name}"']
        if not (remote.getboolean("gpg-verify", fallback=False)
                and remote.getboolean("gpg-verify-summary", fallback=False)):
            raise ValueError("Flatpak did not enable commit and summary signature verification")
        actual = run("flatpak", "remote-info", "--user", "--show-ref", "--show-commit",
                     name, REF, env=env).split()
        if actual != [REF, commit]:
            raise ValueError(f"{name} does not advertise the approved Flatpak ref and commit")
    runtime = run("flatpak", "remote-info", "--user", "--show-runtime",
                  "pack-release", REF, env=env).strip()
    if runtime != "org.gnome.Platform/x86_64/51":
        raise ValueError("Pack must use the GNOME 51 x86_64 runtime")
    run("flatpak", "install", "--user", "--noninteractive", "--no-deps", "--no-related",
        "pack-release", REF, env=env)
    installed = run("flatpak", "info", "--user", "--show-commit", REF, env=env).strip()
    if installed != commit:
        raise ValueError("Flatpak did not install the approved commit")


def render_page(release_id, source_commit, commit, fingerprint, source, corresponding):
    blocks = {
        "install action": f'<a class="install-action" href="{REF_FILE}" download>Download Flatpak ref</a>'
                          '<p class="availability">Open the downloaded file in KDE Discover to install Pack.</p>',
        "install command": f'''<p>Download the Flatpak ref above, then run this in the folder containing that file.</p>
        <div class="command">
          <pre id="install-command"><code>flatpak install --user --arch=x86_64 ./{REF_FILE}</code></pre>
          <button type="button" data-copy="install-command" aria-label="Copy Pack install command" hidden>Copy</button>
        </div>''',
        "release details": f'''<dl class="release-details">
          <div><dt>Release</dt><dd><code>{escape(release_id)}</code></dd></div>
          <div><dt>Flatpak commit</dt><dd><code>{commit}</code></dd></div>
          <div><dt>Pack source commit</dt><dd><a href="{escape(source)}"><code>{source_commit}</code></a></dd></div>
          <div><dt>Signing key fingerprint</dt><dd><code>{fingerprint}</code></dd></div>
        </dl>
        <p><a href="{KEY_FILE}" download>Download public signing key</a> ·
          <a href="repo/summary.sig">Repository summary signature</a> ·
          <a href="{escape(corresponding)}">Corresponding source for this release</a></p>''',
    }
    page = (SITE / "index.html").read_text(encoding="utf-8")
    for name, block in blocks.items():
        page, count = re.subn(f"<!-- begin {name} -->.*?<!-- end {name} -->",
                              lambda _: block, page, flags=re.S)
        if count != 1:
            raise ValueError(f"expected one {name} block in the page")
    return page


def stage(output, manifest, public_key):
    release = json.loads(manifest.read_text(encoding="utf-8"))
    if not isinstance(release, dict) or release.get("approved") is not True:
        raise ValueError("publication requires explicitly approved release inputs")
    if release.get("ref") != REF:
        raise ValueError(f"publication requires {REF}")
    release_id = field(release, "release_id", r"[A-Za-z0-9][A-Za-z0-9._+-]{1,127}")
    source_commit = field(release, "source_commit", r"[0-9a-f]{40}")
    commit = field(release, "flatpak_commit", r"[0-9a-f]{64}")
    fingerprint = field(release, "signing_fingerprint", r"[0-9A-F]{40}")
    source = public_url(release, "pack_source_url")
    corresponding = public_url(release, "corresponding_source_url")
    repo_url = public_url(release, "repository_url").rstrip("/") + "/"
    if source_commit not in urlsplit(source).path.split("/"):
        raise ValueError("pack_source_url must include the exact Pack source commit")
    if output.is_symlink() or {item.name for item in output.iterdir()} != {"repo"}:
        raise ValueError("use a fresh staging directory containing only the approved repo/ export")
    check_tree(output)
    if not (output / "repo").is_dir():
        raise ValueError("repo/ must be a directory")

    with tempfile.TemporaryDirectory(prefix=".pack-page-", dir=output.parent) as temporary:
        scratch = Path(temporary)
        key = scratch / KEY_FILE
        shutil.copyfile(public_key, key)
        check_repository(output / "repo", key, fingerprint, commit, scratch)
        page = scratch / "page"
        shutil.copytree(SITE, page)
        shutil.copyfile(key, page / KEY_FILE)
        encoded_key = base64.b64encode(key.read_bytes()).decode("ascii")
        (page / REF_FILE).write_text(
            f"[Flatpak Ref]\nTitle=Collie Pack\nName={APP_ID}\nBranch={BRANCH}\n"
            f"Url={repo_url}\nSuggestRemoteName=collie-pack\nRuntimeRepo={FLATHUB}\n"
            f"IsRuntime=false\nGPGKey={encoded_key}\n", encoding="utf-8")
        index = page / "index.html"
        index.write_text(render_page(release_id, source_commit, commit, fingerprint,
                                     source, corresponding), encoding="utf-8")
        # Finalize the entry point after its assets and descriptor are in place.
        for item in sorted(page.iterdir(), key=lambda item: item == index):
            item.rename(output / item.name)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--release", type=Path, required=True)
    parser.add_argument("--public-key", type=Path, required=True)
    args = parser.parse_args()
    try:
        stage(args.output.absolute(), args.release, args.public_key)
    except (OSError, ValueError, KeyError, subprocess.CalledProcessError) as error:
        parser.exit(1, f"Pack publication refused: {error}\n")


if __name__ == "__main__":
    main()
