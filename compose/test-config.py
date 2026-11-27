#!/usr/bin/env python3
"""Check the effective service model. Usage: python3 compose/test-config.py docker compose."""

import json
from pathlib import Path
import subprocess
import sys


def config(*arguments):
    directory = Path(__file__).resolve().parent
    command = sys.argv[1:] or ["podman", "compose"]
    output = subprocess.check_output(
        [*command, "-f", "compose.yml", "--env-file", ".env.example",
         *arguments, "config", "--format", "json"],
        cwd=directory,
    )
    return json.loads(output)


def main():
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
            if name not in ("caddy", "barkup"):
                assert not service.get("ports"), name
        relay_config = model["services"][relay]
        assert relay_config["healthcheck"]["test"][-1] == "http://127.0.0.1:18021/readyz"
        assert relay_config["environment"]["ALLOW_EXTERNAL_ENDPOINTS"] == "false"
        assert relay_config["volumes"][0]["source"] == "colliesocket-data"
        if profile is not None and profile != "barkup":
            whistle = model["services"][provider]
            assert whistle["environment"]["WHISTLE_LISTEN"] == "0.0.0.0:8080"
            assert "whistle_source" in whistle["build"]["additional_contexts"]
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
            pin = "c962bb08f352"
            assert barkup["image"] == f"localhost/collie-pack-barkup:{pin}"
            assert barkup["pull_policy"] == "never"
            assert Path(barkup["build"]["context"]).name == f"barkup-source-{pin}"
    print("Validated all seven Compose service selections, ports, health and policy defaults.")


if __name__ == "__main__":
    main()
