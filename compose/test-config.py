#!/usr/bin/env python3
"""Check the effective Compose service model, env overrides, and Quadlet units.

Usage: python3 compose/test-config.py [docker compose | podman compose]
"""

import json
from pathlib import Path
import subprocess
import sys
import tempfile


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
        assert relay_config["image"] == "localhost/collie-pack-colliesocket:dc29be4ee6e8"
        assert relay_config["healthcheck"]["test"][-1] == "http://127.0.0.1:18021/readyz"
        assert relay_config["environment"]["ALLOW_EXTERNAL_ENDPOINTS"] == "false"
        assert relay_config["volumes"][0]["source"] == "colliesocket-data"
        assert relay_config["build"]["dockerfile"] == "Containerfile.colliesocket"
        assert relay_config["build"]["args"]["COLLIESOCKET_REPO"] == "https://github.com/0cwa/colliesocket.git"
        if profile is not None and profile != "barkup":
            whistle = model["services"][provider]
            assert whistle["image"] == "localhost/collie-pack-whistle:aa672a84b0d1"
            assert whistle["environment"]["WHISTLE_LISTEN"] == "0.0.0.0:8080"
            assert whistle["build"]["dockerfile"] == "Containerfile.whistle"
            assert whistle["build"]["args"]["WHISTLE_REPO"] == "https://github.com/0cwa/collie-whistle.git"
            assert "additional_contexts" not in whistle["build"]
        if profile in exposures:
            route = model["services"][profile]
            assert route["container_name"] == "collie-pack-exposure"
            assert provider in route["depends_on"]
            assert "pack" in route["networks"] and "pack" in whistle["networks"]
        if profile == "barkup":
            barkup = model["services"]["barkup"]
            assert barkup["environment"]["BARKUP_TOKEN"] == ""
            port, = barkup["ports"]
            assert port["host_ip"] == "127.0.0.1"
            assert str(port["published"]) == "18082"
            assert port["target"] == 8082
            assert barkup["volumes"][0]["source"] == "barkup-data"
            assert barkup["volumes"][0]["target"] == "/data"
            assert barkup["healthcheck"]["test"] == ["CMD", "/collie-barkup", "healthcheck"]
            assert "networks" not in barkup or "pack" not in barkup["networks"]
            assert barkup["image"] == "localhost/collie-pack-barkup:16fa38d0379c"
            assert barkup["pull_policy"] == "missing"
            assert barkup["build"]["dockerfile"] == "Containerfile.barkup"
            assert barkup["build"]["args"]["BARKUP_REPO"] == "https://github.com/0cwa/collie-barkup.git"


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
    assert model["services"]["colliesocket"]["image"] == "ghcr.io/0cwa/collie-pack-colliesocket:dc29be4ee6e8"
    assert model["services"]["whistle"]["image"] == "ghcr.io/0cwa/collie-pack-whistle:aa672a84b0d1"
    assert model["services"]["barkup"]["image"] == "ghcr.io/0cwa/collie-pack-barkup:16fa38d0379c"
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
    assert service["healthcheck"]["test"] == ["CMD", "collie-pack-headless", "status", "--json"]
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
    assert section_values(unit, "Container", "HealthCmd") == ['["collie-pack-headless", "status", "--json"]']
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

    relay = parse_quadlet(quadlet_dir / "collie-pack.container")
    check_common("relay", relay, "%h/.config/collie-pack/compose.env")
    assert section_values(relay, "Container", "Image") == ["localhost/collie-pack-colliesocket:dc29be4ee6e8"]
    assert not section_values(relay, "Container", "PublishPort")

    whistle = parse_quadlet(quadlet_dir / "collie-pack-whistle.container")
    check_common("whistle", whistle, "%h/.config/collie-pack/whistle.env")
    assert section_values(whistle, "Container", "Image") == ["localhost/collie-pack-whistle:aa672a84b0d1"]
    assert section_values(whistle, "Container", "Network") == ["collie-pack.network"]
    assert section_values(whistle, "Container", "NetworkAlias") == ["whistle"]
    assert not section_values(whistle, "Container", "PublishPort")

    barkup = parse_quadlet(quadlet_dir / "collie-pack-barkup.container")
    check_common("barkup", barkup, "%h/.config/collie-pack/barkup.env")
    assert section_values(barkup, "Container", "Image") == ["localhost/collie-pack-barkup:16fa38d0379c"]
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


def main():
    check_compose_profiles()
    check_barkup_phone_override()
    check_env_overrides()
    check_quadlet_units()
    check_headless()
    print("Validated all seven Compose service selections, env overrides, and modular Quadlet units.")


if __name__ == "__main__":
    main()
