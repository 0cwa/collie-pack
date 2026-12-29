#!/usr/bin/env python3
"""Check the effective Compose service model, env overrides, and Quadlet units.

Usage: python3 compose/test-config.py [docker compose | podman compose]
"""

from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import importlib.util
import json
import os
from pathlib import Path
import queue
import shutil
import subprocess
import sys
import tempfile
import threading
import urllib.parse

sys.dont_write_bytecode = True


def load_sidecar_pins():
    manifest = Path(__file__).resolve().parent / "sidecar-pins.json"
    return json.loads(manifest.read_text(encoding="utf-8"))


def config(*arguments, env_file=".env.example", compose_file="compose.yml"):
    directory = Path(__file__).resolve().parent
    command = sys.argv[1:] or ["podman", "compose"]
    output = subprocess.check_output(
        [*command, "-f", compose_file, "--env-file", str(env_file),
         *arguments, "config", "--format", "json"],
        cwd=directory,
    )
    return json.loads(output)


def parse_quadlet(path):
    sections = {}
    current = None
    for raw in path.read_text(encoding="utf-8").splitlines():
        line = raw.strip()
        if not line or line.startswith("#"):
            continue
        if line.startswith("[") and line.endswith("]"):
            current = sections.setdefault(line[1:-1], [])
            continue
        key, sep, value = line.partition("=")
        assert sep == "=", (path, raw)
        assert current is not None, (path, raw)
        current.append((key.strip(), value.strip()))
    return sections


def section_values(sections, section, key):
    return [value for k, value in sections.get(section, []) if k == key]


def check_compose_profiles():
    pins = load_sidecar_pins()
    relay = "colliesocket"
    provider = "whistle"
    exposures = ("cloudflare", "caddy", "tuns", "tailscale")
    profiles = (None, "provider", *exposures, "barkup")
    for profile in profiles:
        arguments = ("--profile", profile) if profile else ()
        model = config(*arguments)
        expected = {relay}
        if profile == "barkup":
            expected.add("barkup")
        elif profile is not None:
            expected.add(provider)
        if profile in exposures:
            expected.add(profile)
        assert set(model["services"]) == expected, (profile, model["services"].keys())
        for name, service in model["services"].items():
            assert not service.get("privileged"), name
            assert service.get("read_only") is True, name
            assert "ALL" in service.get("cap_drop", []), name
            assert "no-new-privileges:true" in service.get("security_opt", []), name
            assert service.get("mem_limit") and service.get("pids_limit"), name
            if name not in ("caddy", "barkup"):
                assert not service.get("ports"), name
        relay_config = model["services"][relay]
        assert relay_config["image"] == f"localhost/collie-pack-colliesocket:{pins['colliesocket']['tag']}"
        assert relay_config["healthcheck"]["test"][-1] == "http://127.0.0.1:18021/readyz"
        assert relay_config["environment"]["ALLOW_EXTERNAL_ENDPOINTS"] == "false"
        assert relay_config["volumes"][0]["source"] == "colliesocket-data"
        assert relay_config["build"]["dockerfile"] == "Containerfile.colliesocket"
        assert relay_config["build"]["args"]["COLLIESOCKET_REPO"] == "https://github.com/0cwa/colliesocket.git"
        assert relay_config["build"]["args"]["COLLIESOCKET_COMMIT"] == pins["colliesocket"]["commit"]
        if profile is not None and profile != "barkup":
            whistle = model["services"][provider]
            assert whistle["image"] == f"localhost/collie-pack-whistle:{pins['whistle']['tag']}"
            assert whistle["environment"]["WHISTLE_LISTEN"] == "0.0.0.0:8080"
            assert whistle["environment"]["WHISTLE_TOKEN"] == ""
            assert whistle["environment"].get("WHISTLE_TOKEN_FILE") is None
            assert whistle["build"]["dockerfile"] == "Containerfile.whistle"
            assert whistle["build"]["args"]["WHISTLE_REPO"] == "https://github.com/0cwa/collie-whistle.git"
            assert whistle["build"]["args"]["WHISTLE_COMMIT"] == pins["whistle"]["commit"]
            assert "additional_contexts" not in whistle["build"]
        if profile in exposures:
            route = model["services"][profile]
            assert route["container_name"] == "collie-pack-exposure"
            assert provider in route["depends_on"]
            assert "pack" in route["networks"] and "pack" in whistle["networks"]
        if profile == "barkup":
            barkup = model["services"]["barkup"]
            assert barkup["environment"]["BARKUP_TOKEN"] == ""
            assert barkup["environment"].get("BARKUP_TOKEN_FILE") is None
            port, = barkup["ports"]
            assert port["host_ip"] == "127.0.0.1"
            assert str(port["published"]) == "18082"
            assert port["target"] == 8082
            assert barkup["volumes"][0]["source"] == "barkup-data"
            assert barkup["volumes"][0]["target"] == "/data"
            assert barkup["healthcheck"]["test"] == ["CMD", "/collie-barkup", "healthcheck"]
            assert "networks" not in barkup or "pack" not in barkup["networks"]
            assert barkup["image"] == f"localhost/collie-pack-barkup:{pins['barkup']['tag']}"
            assert barkup["pull_policy"] == "missing"
            assert barkup["build"]["dockerfile"] == "Containerfile.barkup"
            assert barkup["build"]["args"]["BARKUP_REPO"] == "https://github.com/0cwa/collie-barkup.git"
            assert barkup["build"]["args"]["BARKUP_COMMIT"] == pins["barkup"]["commit"]


def check_barkup_phone_override():
    arguments = ("-f", "compose.barkup-phone.yml", "--profile", "barkup")
    barkup = config(*arguments)["services"]["barkup"]
    assert barkup["network_mode"] == "host"
    assert not barkup.get("ports")
    assert not barkup.get("networks")
    assert barkup["environment"]["BARKUP_BIND"] == "127.0.0.1:18082"
    assert barkup["environment"]["BARKUP_PHONE_PORT"] == "18083"
    assert barkup["environment"]["BARKUP_TOKEN"] == ""
    drop_in = parse_quadlet(
        Path(__file__).resolve().parent
        / "quadlet" / "collie-pack-barkup.container.d" / "phone.conf.example"
    )
    assert section_values(drop_in, "Container", "Network") == ["host"]
    assert section_values(drop_in, "Container", "PublishPort") == [""]
    assert section_values(drop_in, "Container", "Environment") == [
        "BARKUP_BIND=127.0.0.1:18082",
        "BARKUP_PHONE_PORT=18083",
    ]


def check_env_overrides():
    pins = load_sidecar_pins()
    directory = Path(__file__).resolve().parent
    base_env = (directory / ".env.example").read_text(encoding="utf-8")
    overrides = "\n".join([
        base_env,
        "IMAGE_REGISTRY=ghcr.io/0cwa",
        "IMAGE_PULL_POLICY=always",
        "RESTART_POLICY=always",
        "BARKUP_BIND_HOST=127.0.0.2",
        "BARKUP_PORT=19082",
        "HTTP_PORT=8080",
        "HTTPS_PORT=8443",
    ]) + "\n"
    with tempfile.NamedTemporaryFile("w", dir=directory, suffix=".env", delete=True) as tmp:
        tmp.write(overrides)
        tmp.flush()
        model = config("--profile", "caddy", "--profile", "barkup", env_file=Path(tmp.name).name)
    assert model["services"]["colliesocket"]["image"] == f"ghcr.io/0cwa/collie-pack-colliesocket:{pins['colliesocket']['tag']}"
    assert model["services"]["whistle"]["image"] == f"ghcr.io/0cwa/collie-pack-whistle:{pins['whistle']['tag']}"
    assert model["services"]["barkup"]["image"] == f"ghcr.io/0cwa/collie-pack-barkup:{pins['barkup']['tag']}"
    assert model["services"]["caddy"]["image"] == "ghcr.io/0cwa/collie-pack-caddy:2.10"
    for name in ("colliesocket", "whistle", "barkup", "caddy"):
        assert model["services"][name]["pull_policy"] == "always", name
        assert model["services"][name]["restart"] == "always", name
    barkup_port, = model["services"]["barkup"]["ports"]
    assert barkup_port["host_ip"] == "127.0.0.2"
    assert str(barkup_port["published"]) == "19082"
    caddy_ports = {str(p["published"]) for p in model["services"]["caddy"]["ports"]}
    assert caddy_ports == {"8080", "8443"}, caddy_ports


def check_headless():
    model = config(compose_file="compose.headless.yml")
    assert set(model["services"]) == {"pack-headless"}
    service = model["services"]["pack-headless"]
    assert service["image"] == "localhost/collie-pack-headless:0.6.0"
    assert Path(service["build"]["context"]).resolve() == Path(__file__).resolve().parent.parent
    assert service["build"]["dockerfile"] == "compose/Containerfile.pack-headless"
    assert service["user"] == "65532:65532"
    assert service["read_only"] is True
    assert "ALL" in service.get("cap_drop", [])
    assert "no-new-privileges:true" in service.get("security_opt", [])
    assert service["healthcheck"]["test"] == ["CMD", "collie-pack-headless", "healthcheck"]
    assert not service.get("ports")
    assert set(model["volumes"]).isdisjoint(config()["volumes"])
    directory = Path(__file__).resolve().parent
    with tempfile.NamedTemporaryFile("w", dir=directory, suffix=".env") as tmp:
        tmp.write("IMAGE_REGISTRY=registry.example.test\n")
        tmp.flush()
        override = config(env_file=Path(tmp.name).name, compose_file="compose.headless.yml")
    assert override["services"]["pack-headless"]["image"] == "registry.example.test/collie-pack-headless:0.6.0"
    unit = parse_quadlet(directory / "quadlet/collie-pack-headless.container")
    assert section_values(unit, "Container", "Image") == ["localhost/collie-pack-headless:0.6.0"]
    assert section_values(unit, "Container", "Pull") == ["never"]
    assert section_values(unit, "Container", "Volume") == ["collie-pack-headless-data:/var/lib/collie-pack"]
    assert section_values(unit, "Container", "ReadOnly") == ["true"]
    assert section_values(unit, "Container", "DropCapability") == ["ALL"]
    assert section_values(unit, "Container", "NoNewPrivileges") == ["true"]
    assert not section_values(unit, "Container", "Memory"), "Quadlet Memory= is unsupported on Podman 5.4"
    assert section_values(unit, "Container", "PodmanArgs") == ["--memory=512m"]
    assert section_values(unit, "Container", "PidsLimit") == ["256"]
    assert section_values(unit, "Container", "HealthCmd") == ['["collie-pack-headless", "healthcheck"]']
    assert not section_values(unit, "Container", "PublishPort")


def check_quadlet_units():
    quadlet_dir = Path(__file__).resolve().parent / "quadlet"
    network = parse_quadlet(quadlet_dir / "collie-pack.network")
    assert section_values(network, "Network", "NetworkName") == ["collie-pack"]

    env_files = set()

    def check_common(name, unit, expected_env_file):
        env_list = section_values(unit, "Container", "EnvironmentFile")
        assert env_list == [expected_env_file], (name, env_list)
        assert expected_env_file not in env_files, (name, expected_env_file)
        env_files.add(expected_env_file)
        for vol in section_values(unit, "Container", "Volume"):
            assert vol.endswith(":Z") or ",Z" in vol.rsplit(":", 1)[-1], (name, vol)
        assert section_values(unit, "Container", "ReadOnly") == ["true"], name
        assert section_values(unit, "Container", "DropCapability") == ["ALL"], name
        assert section_values(unit, "Container", "NoNewPrivileges") == ["true"], name
        assert not section_values(unit, "Container", "Memory"), (name, "Quadlet Memory= is unsupported on Podman 5.4")
        assert any(arg.startswith("--memory=") for arg in section_values(unit, "Container", "PodmanArgs")), name
        assert section_values(unit, "Container", "PidsLimit"), name

    pins = load_sidecar_pins()
    relay = parse_quadlet(quadlet_dir / "collie-pack.container")
    check_common("relay", relay, "%h/.config/collie-pack/compose.env")
    assert section_values(relay, "Container", "Image") == [f"localhost/collie-pack-colliesocket:{pins['colliesocket']['tag']}"]
    assert not section_values(relay, "Container", "PublishPort")

    whistle = parse_quadlet(quadlet_dir / "collie-pack-whistle.container")
    check_common("whistle", whistle, "%h/.config/collie-pack/whistle.env")
    assert section_values(whistle, "Container", "Image") == [f"localhost/collie-pack-whistle:{pins['whistle']['tag']}"]
    assert section_values(whistle, "Container", "Network") == ["collie-pack.network"]
    assert section_values(whistle, "Container", "NetworkAlias") == ["whistle"]
    assert not section_values(whistle, "Container", "PublishPort")

    barkup = parse_quadlet(quadlet_dir / "collie-pack-barkup.container")
    check_common("barkup", barkup, "%h/.config/collie-pack/barkup.env")
    assert section_values(barkup, "Container", "Image") == [f"localhost/collie-pack-barkup:{pins['barkup']['tag']}"]
    assert section_values(barkup, "Container", "PublishPort") == ["127.0.0.1:18082:8082"]
    assert section_values(barkup, "Container", "HealthCmd") == ['["/collie-barkup", "healthcheck"]']
    assert not section_values(barkup, "Container", "Network")

    compose_images = {
        name: config("--profile", name)["services"][name]["image"]
        for name in ("cloudflare", "tailscale")
    }
    expected_exposures = {
        "cloudflare": f"docker.io/{compose_images['cloudflare']}",
        "caddy": "localhost/collie-pack-caddy:2.10",
        "tuns": "localhost/collie-pack-tuns:1",
        "tailscale": f"docker.io/{compose_images['tailscale']}",
    }
    exposure_services = {f"collie-pack-{name}.service" for name in expected_exposures}
    ordering_edges = set()
    for name, expected_image in expected_exposures.items():
        service_name = f"collie-pack-{name}.service"
        unit = parse_quadlet(quadlet_dir / f"collie-pack-{name}.container")
        check_common(name, unit, f"%h/.config/collie-pack/{name}.env")
        assert section_values(unit, "Container", "ContainerName") == ["collie-pack-exposure"], name
        assert section_values(unit, "Container", "Image") == [expected_image], name
        assert section_values(unit, "Container", "Network") == ["collie-pack.network"], name
        conflicts = set()
        for entry in section_values(unit, "Unit", "Conflicts"):
            conflicts.update(entry.split())
        expected_conflicts = exposure_services - {service_name}
        assert conflicts == expected_conflicts, (name, conflicts)
        for entry in section_values(unit, "Unit", "After"):
            for target in entry.split():
                if target in exposure_services:
                    ordering_edges.add((target, service_name))
        for entry in section_values(unit, "Unit", "Before"):
            for target in entry.split():
                if target in exposure_services:
                    ordering_edges.add((service_name, target))

    for first in exposure_services:
        for second in exposure_services:
            if first != second:
                assert (first, second) in ordering_edges or (second, first) in ordering_edges, (first, second)
                assert not ((first, second) in ordering_edges and (second, first) in ordering_edges), (first, second)

    remaining = set(exposure_services)
    while remaining:
        roots = [svc for svc in remaining if not any((pred, svc) in ordering_edges for pred in remaining)]
        assert roots, ("ordering cycle in exposure units", remaining, ordering_edges)
        remaining.difference_update(roots)


def check_colliesocket_entrypoint_env_stripping():
    directory = Path(__file__).resolve().parent
    source = (directory / "colliesocket-entrypoint.sh").read_text(encoding="utf-8")
    with tempfile.TemporaryDirectory() as tmp:
        tmp_path = Path(tmp)
        state = tmp_path / "state"
        state.mkdir()
        (state / "vapid.key").write_text("dummy\n", encoding="utf-8")
        stub = tmp_path / "colliesocket-stub.sh"
        stub.write_text(
            f"#!/bin/sh\nexec {sys.executable} -c 'import json, os; print(json.dumps(dict(os.environ)))'\n",
            encoding="utf-8",
        )
        stub.chmod(0o755)
        script = tmp_path / "entrypoint.sh"
        patched = (
            source
            .replace("socket=/usr/local/bin/colliesocket", f"socket={stub}")
            .replace("state=/var/lib/collie-pack/colliesocket", f"state={state}")
        )
        script.write_text(patched, encoding="utf-8")
        env = {
            "PATH": os.environ.get("PATH", "/usr/bin:/bin"),
            "PUSH_ORIGIN": "https://push.example.org",
            "COLLIESOCKET_WEBSERVER": "true",
            "collieSocket_Foo": "evil",
            "MOLLY_WEBSERVER": "true",
            "Molly_Port": "9999",
            "molly_allowed_endpoints": '["https://evil.example"]',
            "KEEP_UNRELATED": "ok",
        }
        output = subprocess.check_output(["/bin/sh", str(script), "server"], env=env, text=True)
        seen = json.loads(output)
        for forbidden in (
            "COLLIESOCKET_WEBSERVER",
            "collieSocket_Foo",
            "Molly_Port",
            "molly_allowed_endpoints",
        ):
            assert forbidden not in seen, forbidden
        assert seen.get("MOLLY_WEBSERVER") == "false"
        assert seen.get("MOLLY_ALLOWED_ENDPOINTS") == '["https://push.example.org"]'
        assert seen.get("KEEP_UNRELATED") == "ok"


def check_sync_tunnel_versions():
    directory = Path(__file__).resolve().parent
    repo_root = directory.parent
    script = directory / "sync-tunnel-versions.py"
    spec = importlib.util.spec_from_file_location("sync_tunnel_versions", script)
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    # Repo itself must pass --check (tag + digest pinned and aligned).
    mod.sync_all(check=True, root=repo_root)

    # Verify --check catches both stale digest and unpinned digest in Containerfile.pack-headless.
    files = {
        "compose/compose.yml",
        *(f for copies in mod.COPIES.values() for f, _ in copies),
        *(f for refs in mod.PINNED_IMAGES.values() for f, _ in refs),
    }
    with tempfile.TemporaryDirectory() as tmp:
        tmp_root = Path(tmp)
        for rel in files:
            dest = tmp_root / rel
            dest.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(repo_root / rel, dest)
        mod.sync_all(check=True, root=tmp_root)

        headless = tmp_root / "compose/Containerfile.pack-headless"
        original = headless.read_text(encoding="utf-8")
        # Stale digest with matching tag must fail --check.
        headless.write_text(
            original.replace("@sha256:" + mod.replace_pinned_image(
                "compose/Containerfile.pack-headless", r"cloudflare/cloudflared:", root=tmp_root
            )[1], "@sha256:" + "0" * 64),
            encoding="utf-8",
        )
        try:
            mod.sync_all(check=True, root=tmp_root)
            raise AssertionError("sync-tunnel-versions --check accepted a stale digest")
        except SystemExit as exc:
            assert "Containerfile.pack-headless" in str(exc)

        # Unpinned reference (missing @sha256:...) must fail --check.
        headless.write_text(
            original.replace("@sha256:" + mod.replace_pinned_image(
                "compose/compose.yml", r"image: cloudflare/cloudflared:", root=tmp_root
            )[1], ""),
            encoding="utf-8",
        )
        try:
            mod.sync_all(check=True, root=tmp_root)
            raise AssertionError("sync-tunnel-versions --check accepted an unpinned cloudflared image")
        except SystemExit as exc:
            assert "unpinned" in str(exc)


def check_token_file_support():
    directory = Path(__file__).resolve().parent

    # 1. Backward-compatible WHISTLE_TOKEN / BARKUP_TOKEN env vars leave *_TOKEN_FILE unset (None).
    with tempfile.NamedTemporaryFile("w", dir=directory, suffix=".env", delete=True) as tmp:
        tmp.write("PUSH_ORIGIN=https://push.example.org\nWHISTLE_TOKEN=env-whistle\nBARKUP_TOKEN=env-barkup\n")
        tmp.flush()
        model = config("--profile", "provider", "--profile", "barkup", env_file=Path(tmp.name).name)
    assert model["services"]["whistle"]["environment"]["WHISTLE_TOKEN"] == "env-whistle"
    assert model["services"]["whistle"]["environment"].get("WHISTLE_TOKEN_FILE") is None
    assert model["services"]["barkup"]["environment"]["BARKUP_TOKEN"] == "env-barkup"
    assert model["services"]["barkup"]["environment"].get("BARKUP_TOKEN_FILE") is None

    # 2. Setting only *_TOKEN_FILE in .env leaves *_TOKEN unset (None) so collie-whistle does not see a conflict.
    with tempfile.NamedTemporaryFile("w", dir=directory, suffix=".env", delete=True) as tmp:
        tmp.write(
            "PUSH_ORIGIN=https://push.example.org\n"
            "WHISTLE_TOKEN_FILE=/run/secrets/whistle-token\n"
            "BARKUP_TOKEN_FILE=/run/secrets/barkup-token\n"
        )
        tmp.flush()
        model = config("--profile", "provider", "--profile", "barkup", env_file=Path(tmp.name).name)
    assert model["services"]["whistle"]["environment"].get("WHISTLE_TOKEN") is None
    assert model["services"]["whistle"]["environment"]["WHISTLE_TOKEN_FILE"] == "/run/secrets/whistle-token"
    assert model["services"]["barkup"]["environment"].get("BARKUP_TOKEN") is None
    assert model["services"]["barkup"]["environment"]["BARKUP_TOKEN_FILE"] == "/run/secrets/barkup-token"

    # 3. Opt-in compose.token-files.yml strips empty WHISTLE_TOKEN / BARKUP_TOKEN from .env.example
    #    and mounts read-only :Z secret files.
    model = config("-f", "compose.token-files.yml", "--profile", "provider", "--profile", "barkup")
    whistle = model["services"]["whistle"]
    assert "WHISTLE_TOKEN" not in whistle["environment"], whistle["environment"]
    assert whistle["environment"]["WHISTLE_LISTEN"] == "0.0.0.0:8080"
    assert whistle["environment"]["WHISTLE_TOKEN_FILE"] == "/run/secrets/whistle-token"
    whistle_vol, = whistle["volumes"]
    assert whistle_vol["target"] == "/run/secrets/whistle-token"
    assert whistle_vol.get("read_only") is True
    assert whistle_vol.get("bind", {}).get("selinux") == "Z"

    barkup = model["services"]["barkup"]
    assert "BARKUP_TOKEN" not in barkup["environment"], barkup["environment"]
    assert barkup["environment"]["BARKUP_TOKEN_FILE"] == "/run/secrets/barkup-token"
    barkup_targets = {v["target"]: v for v in barkup["volumes"]}
    assert "/data" in barkup_targets
    assert barkup_targets["/run/secrets/barkup-token"].get("read_only") is True
    assert barkup_targets["/run/secrets/barkup-token"].get("bind", {}).get("selinux") == "Z"

    # 4. Combining compose.token-files.yml before compose.barkup-phone.yml preserves both overrides.
    combined = config(
        "-f", "compose.token-files.yml",
        "-f", "compose.barkup-phone.yml",
        "--profile", "barkup",
    )["services"]["barkup"]
    assert "BARKUP_TOKEN" not in combined["environment"], combined["environment"]
    assert combined["environment"]["BARKUP_TOKEN_FILE"] == "/run/secrets/barkup-token"
    assert combined["environment"]["BARKUP_BIND"] == "127.0.0.1:18082"
    assert combined["environment"]["BARKUP_PHONE_PORT"] == "18083"
    assert combined["network_mode"] == "host"

    # 5. Quadlet token-file drop-ins clear EnvironmentFile=, mount the Podman secret, and set *_TOKEN_FILE.
    quadlet_dir = directory / "quadlet"
    for service, secret_name, env_var in (
        ("whistle", "whistle-token", "WHISTLE_TOKEN_FILE"),
        ("barkup", "barkup-token", "BARKUP_TOKEN_FILE"),
    ):
        drop_in = parse_quadlet(quadlet_dir / f"collie-pack-{service}.container.d" / "token-file.conf.example")
        assert section_values(drop_in, "Container", "EnvironmentFile") == [""], service
        assert section_values(drop_in, "Container", "Secret") == [
            f"{secret_name},type=mount,uid=65532,gid=65532,mode=0400"
        ], service
        assert section_values(drop_in, "Container", "Environment") == [
            f"{env_var}=/run/secrets/{secret_name}"
        ], service


def check_sync_sidecar_pins():
    directory = Path(__file__).resolve().parent
    repo_root = directory.parent
    script = directory / "sync-sidecar-pins.py"
    spec = importlib.util.spec_from_file_location("sync_sidecar_pins", script)
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    # Repo itself must pass --check.
    mod.sync_all(check=True, root=repo_root)

    with tempfile.TemporaryDirectory() as tmp:
        tmp_root = Path(tmp)
        for rel in mod.tracked_files():
            dest = tmp_root / rel
            dest.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(repo_root / rel, dest)
        mod.sync_all(check=True, root=tmp_root)

        pins = mod.load_manifest(root=tmp_root)
        # 1. Stale full commit in a Containerfile must fail --check.
        whistle_cf = tmp_root / "compose/Containerfile.whistle"
        orig_cf = whistle_cf.read_text(encoding="utf-8")
        whistle_cf.write_text(orig_cf.replace(pins["whistle"]["commit"], "0" * 40), encoding="utf-8")
        try:
            mod.sync_all(check=True, root=tmp_root)
            raise AssertionError("sync-sidecar-pins --check accepted a stale Containerfile commit")
        except SystemExit as exc:
            assert "Containerfile.whistle" in str(exc)

        # 2. Stale short tag (only) in compose.yml must fail --check.
        compose_yml = tmp_root / "compose/compose.yml"
        orig_compose = compose_yml.read_text(encoding="utf-8")
        compose_yml.write_text(orig_compose.replace(pins["barkup"]["tag"], "f" * 12, 1), encoding="utf-8")
        try:
            mod.sync_all(check=True, root=tmp_root)
            raise AssertionError("sync-sidecar-pins --check accepted a stale compose.yml tag")
        except SystemExit as exc:
            assert "compose/compose.yml" in str(exc)

        # 3. Stale workflow matrix tag must fail --check.
        workflow = tmp_root / ".github/workflows/compose.yml"
        orig_wf = workflow.read_text(encoding="utf-8")
        workflow.write_text(orig_wf.replace(pins["colliesocket"]["tag"], "a" * 12, 1), encoding="utf-8")
        try:
            mod.sync_all(check=True, root=tmp_root)
            raise AssertionError("sync-sidecar-pins --check accepted a stale workflow matrix tag")
        except SystemExit as exc:
            assert ".github/workflows/compose.yml" in str(exc)

        # 4. Stale hosted/build-sidecars.sh pin must fail --check.
        hosted_build = tmp_root / "hosted/build-sidecars.sh"
        orig_hosted = hosted_build.read_text(encoding="utf-8")
        hosted_build.write_text(orig_hosted.replace(pins["barkup"]["commit"], "b" * 40), encoding="utf-8")
        try:
            mod.sync_all(check=True, root=tmp_root)
            raise AssertionError("sync-sidecar-pins --check accepted a stale hosted/build-sidecars.sh pin")
        except SystemExit as exc:
            assert "hosted/build-sidecars.sh" in str(exc)

        # 5. Sync mode restores all drifted files cleanly.
        mod.sync_all(check=False, root=tmp_root)
        mod.sync_all(check=True, root=tmp_root)

        # 6. Manifest with mismatched tag vs commit[:12] must fail --check.
        manifest_path = tmp_root / "compose/sidecar-pins.json"
        bad_manifest = json.loads(manifest_path.read_text(encoding="utf-8"))
        bad_manifest["whistle"]["tag"] = "0" * 12
        manifest_path.write_text(json.dumps(bad_manifest), encoding="utf-8")
        try:
            mod.sync_all(check=True, root=tmp_root)
            raise AssertionError("sync-sidecar-pins --check accepted mismatched manifest tag")
        except SystemExit as exc:
            assert "does not match" in str(exc)


def check_whistle_token_guard():
    cc = shutil.which("cc")
    if cc is None:
        if os.environ.get("GITHUB_ACTIONS") == "true":
            raise AssertionError("cc is required to test compose/whistle-token-guard.c in CI")
        return
    directory = Path(__file__).resolve().parent
    source = directory / "whistle-token-guard.c"
    with tempfile.TemporaryDirectory() as tmp:
        tmp_path = Path(tmp)
        stub = tmp_path / "collie-whistle-stub"
        stub.write_text(
            "#!/bin/sh\n"
            "printf 'EXEC_OK has_token=%s has_file=%s\\n' "
            "\"${WHISTLE_TOKEN:+1}\" \"${WHISTLE_TOKEN_FILE:+1}\"\n",
            encoding="utf-8",
        )
        stub.chmod(0o755)
        binary = tmp_path / "whistle-token-guard"
        subprocess.check_call([
            cc, "-Wall", "-Wextra", "-Werror",
            f'-DWHISTLE_BIN="{stub}"',
            "-o", str(binary), str(source),
        ])
        secret = "super-secret-guard-token-do-not-leak"

        def run_guard(extra_env):
            env = {"PATH": os.environ.get("PATH", "/usr/bin:/bin")}
            env.update(extra_env)
            res = subprocess.run([str(binary)], env=env, capture_output=True, text=True)
            assert secret not in res.stdout and secret not in res.stderr, "token value leaked"
            return res

        # Missing / empty cases must exit 2 with WHISTLE_TOKEN is required.
        for case in (
            {},
            {"WHISTLE_TOKEN": ""},
            {"WHISTLE_TOKEN_FILE": ""},
            {"WHISTLE_TOKEN": "", "WHISTLE_TOKEN_FILE": ""},
        ):
            res = run_guard(case)
            assert res.returncode == 2, (case, res.returncode, res.stderr)
            assert "WHISTLE_TOKEN is required" in res.stderr, (case, res.stderr)

        # Conflicting cases (both variables set, even if one is empty) must exit 2.
        for case in (
            {"WHISTLE_TOKEN": secret, "WHISTLE_TOKEN_FILE": "/run/secrets/whistle-token"},
            {"WHISTLE_TOKEN": secret, "WHISTLE_TOKEN_FILE": ""},
            {"WHISTLE_TOKEN": "", "WHISTLE_TOKEN_FILE": "/run/secrets/whistle-token"},
        ):
            res = run_guard(case)
            assert res.returncode == 2, (case, res.returncode, res.stderr)
            assert "cannot set both WHISTLE_TOKEN and WHISTLE_TOKEN_FILE" in res.stderr, (case, res.stderr)

        # Single valid variable execs collie-whistle.
        res_tok = run_guard({"WHISTLE_TOKEN": secret})
        assert res_tok.returncode == 0, res_tok.stderr
        assert res_tok.stdout.strip() == "EXEC_OK has_token=1 has_file="

        res_file = run_guard({"WHISTLE_TOKEN_FILE": "/run/secrets/whistle-token"})
        assert res_file.returncode == 0, res_file.stderr
        assert res_file.stdout.strip() == "EXEC_OK has_token= has_file=1"


def check_caddyfile_streaming():
    caddyfile = (Path(__file__).resolve().parent / "Caddyfile").read_text(encoding="utf-8")
    assert "flush_interval -1" in caddyfile
    assert "exclude http.log.error http.log.access" in caddyfile
    assert "output discard" in caddyfile


def check_caddy_whistle_sse_verifier():
    directory = Path(__file__).resolve().parent
    script = directory / "verify-caddy-whistle-sse.sh"
    token = "unit-test-sse-token-987654321"
    expected_host = "push.example.test"
    subscribers = {}
    lock = threading.Lock()

    class MockCaddyWhistle(BaseHTTPRequestHandler):
        protocol_version = "HTTP/1.1"

        def log_message(self, format, *args):
            pass

        def _send_json(self, status, payload):
            raw = json.dumps(payload).encode("utf-8")
            self.send_response(status)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(raw)))
            self.end_headers()
            self.wfile.write(raw)

        def do_GET(self):
            if self.headers.get("Host") != expected_host:
                self._send_json(404, {"error": "wrong host"})
                return
            parsed = urllib.parse.urlsplit(self.path)
            query = urllib.parse.parse_qs(parsed.query)
            if parsed.path == "/v1/health":
                self._send_json(200, {"healthy": True})
                return
            if parsed.path.endswith("/sse"):
                auth = self.headers.get("Authorization")
                if not auth:
                    self._send_json(403, {"code": 40301, "http": 403, "error": "forbidden"})
                    return
                if auth != f"Bearer {token}":
                    self._send_json(401, {"code": 40101, "http": 401, "error": "unauthorized"})
                    return
                topic = parsed.path.strip("/").removesuffix("/sse")
                if query.get("poll") == ["1"]:
                    self.send_response(200)
                    self.send_header("Content-Type", "text/event-stream; charset=utf-8")
                    self.send_header("Content-Length", "0")
                    self.end_headers()
                    return
                q = queue.Queue()
                with lock:
                    subscribers.setdefault(topic, []).append(q)
                try:
                    self.send_response(200)
                    self.send_header("Content-Type", "text/event-stream; charset=utf-8")
                    self.send_header("Cache-Control", "no-cache")
                    self.send_header("Connection", "close")
                    self.end_headers()
                    open_evt = json.dumps({"id": "open1", "time": 1, "event": "open", "topic": topic})
                    self.wfile.write(f"event: open\ndata: {open_evt}\n\n".encode("utf-8"))
                    self.wfile.flush()
                    msg = q.get(timeout=10)
                    msg_evt = json.dumps(
                        {"id": "msg1", "time": 2, "event": "message", "topic": topic, "message": msg},
                        separators=(",", ":"),
                    )
                    self.wfile.write(f"data: {msg_evt}\n\n".encode("utf-8"))
                    self.wfile.flush()
                except (BrokenPipeError, ConnectionResetError, queue.Empty):
                    pass
                finally:
                    with lock:
                        if topic in subscribers and q in subscribers[topic]:
                            subscribers[topic].remove(q)
                return
            if query.get("up") == ["1"]:
                self._send_json(200, {"unifiedpush": {"version": 1}})
                return
            self._send_json(404, {"error": "not found"})

        def do_POST(self):
            if self.headers.get("Host") != expected_host:
                self._send_json(404, {"error": "wrong host"})
                return
            parsed = urllib.parse.urlsplit(self.path)
            topic = parsed.path.strip("/")
            length = int(self.headers.get("Content-Length", "0"))
            body = self.rfile.read(length).decode("utf-8")
            with lock:
                for q in list(subscribers.get(topic, [])):
                    q.put(body)
            self._send_json(200, {"id": "msg1", "event": "message", "topic": topic, "message": body})

    server = ThreadingHTTPServer(("127.0.0.1", 0), MockCaddyWhistle)
    port = server.server_address[1]
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    try:
        env = dict(
            os.environ,
            CADDY_URL=f"http://127.0.0.1:{port}",
            PUSH_HOSTNAME=expected_host,
            WHISTLE_TOKEN=token,
        )
        res = subprocess.run(["/bin/sh", str(script)], env=env, capture_output=True, text=True, timeout=20)
        assert res.returncode == 0, f"verify-caddy-whistle-sse.sh failed: {res.stdout}\n{res.stderr}"
    finally:
        server.shutdown()
        server.server_close()


def main():
    check_compose_profiles()
    check_barkup_phone_override()
    check_token_file_support()
    check_env_overrides()
    check_quadlet_units()
    check_headless()
    check_colliesocket_entrypoint_env_stripping()
    check_sync_sidecar_pins()
    check_sync_tunnel_versions()
    check_whistle_token_guard()
    check_caddyfile_streaming()
    check_caddy_whistle_sse_verifier()
    print("Validated all Compose service selections, token-file overrides, sidecar pin sync, whistle guard, SSE verifier, and modular Quadlet units.")


if __name__ == "__main__":
    main()
