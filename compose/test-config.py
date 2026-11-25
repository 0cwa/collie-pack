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
    for profile in (None, "provider", *exposures):
        arguments = ("--profile", profile) if profile else ()
        model = config(*arguments)
        expected = {relay}
        if profile is not None:
            expected.add(provider)
        if profile in exposures:
            expected.add(profile)
        assert set(model["services"]) == expected, (profile, model["services"].keys())
        for name, service in model["services"].items():
            assert not service.get("privileged"), name
            if name != "caddy":
                assert not service.get("ports"), name
        relay_config = model["services"][relay]
        assert relay_config["healthcheck"]["test"][-1] == "http://127.0.0.1:18021/readyz"
        assert relay_config["environment"]["ALLOW_EXTERNAL_ENDPOINTS"] == "false"
        assert relay_config["volumes"][0]["source"] == "colliesocket-data"
        if profile is not None:
            whistle = model["services"][provider]
            assert whistle["environment"]["WHISTLE_LISTEN"] == "0.0.0.0:8080"
            assert "whistle_source" in whistle["build"]["additional_contexts"]
        if profile in exposures:
            route = model["services"][profile]
            assert route["container_name"] == "collie-pack-exposure"
            assert provider in route["depends_on"]
            assert "pack" in route["networks"] and "pack" in whistle["networks"]
    print("Validated all six Compose service selections, ports, health and policy defaults.")


if __name__ == "__main__":
    main()
