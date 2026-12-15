# Collie Pack

<img src="desktop/ui/assets/collie-icon.png" width="64" height="64" alt="Three Collies icon">

Collie Pack is the Tauri 2 Linux/KDE desktop application for self-hosted Collie
push notifications. It runs CollieSocket and Collie Whistle as independent
sidecars, with optional remote phone routes (tuns.sh, Cloudflare Tunnel,
Tailscale Funnel or your own HTTPS address) to a token-guarded second provider.
A separate hosted Linux route runs them as user services.

Start with the [suite plan](docs/SPEC.md) for product decisions, implementation
status and remaining acceptance work. Collie Fetch is the separate planned
Android distributor; older records used that name for Pack.

## Build and operate

| Route | Guide |
| --- | --- |
| Desktop application, Flatpak and Reach from anywhere | [desktop/README.md](desktop/README.md) |
| Rootless Docker/Podman Compose and Quadlet | [compose/README.md](compose/README.md) |
| Hosted Linux installation | [hosted/README.md](hosted/README.md) |
| Repository ownership and sidecar pins | [REPOSITORY_BOUNDARIES.md](docs/REPOSITORY_BOUNDARIES.md) |

The suite plan takes precedence over historical records in `handoff/` and
[`provenance/architecture`](provenance/architecture/README.md).

## License and provenance

The imported material retains the source repository's
[AGPL-3.0-or-later license](LICENSE.txt). See [NOTICE.md](NOTICE.md) for origin
and attribution. The server source itself is not copied into this repository.
