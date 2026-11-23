# Collie Pack

Collie Pack is the Tauri 2 Linux/KDE desktop application for self-hosted Collie
push notifications. It runs CollieSocket and Collie Whistle as independent
sidecars. A separate hosted Linux route runs them as user services.

Start with the [suite plan](docs/SPEC.md) for product decisions, implementation
status and remaining acceptance work. Collie Fetch is the separate planned
Android distributor; older records used that name for Pack.

## Build and operate

| Route | Guide |
| --- | --- |
| Desktop application and Flatpak | [desktop/README.md](desktop/README.md) |
| Hosted Linux installation | [hosted/README.md](hosted/README.md) |
| Repository ownership and sidecar pins | [REPOSITORY_BOUNDARIES.md](docs/REPOSITORY_BOUNDARIES.md) |

The suite plan takes precedence over historical records in `handoff/` and
[`provenance/architecture`](provenance/architecture/README.md).

## License and provenance

The imported material retains the source repository's
[AGPL-3.0-or-later license](LICENSE.txt). See [NOTICE.md](NOTICE.md) for origin
and attribution. The server source itself is not copied into this repository.
