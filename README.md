# Collie Pack

Collie Pack is the Tauri 2 desktop application for self-hosted Collie push
notifications. The former project name `collie-fetch` now refers to the planned
Android distributor.

Collie Pack is the home of the **Tauri 2 Linux/KDE desktop application**,
UnifiedPush host integration, native notifications, local linking, optional
tunnel access, packaging, deployment and combined tests.

## Current state

The Tauri desktop app runs CollieSocket and Collie Whistle as independent
sidecars. The local desktop path has been built and headlessly proved. Phone enrollment can use public ntfy or another independently reachable HTTPS provider; Pack desktop can also publish a token-guarded provider through tuns.sh, Cloudflare Tunnel, Tailscale Funnel or your own URL (not yet accepted with a live tunnel and phone). Collie Fetch has not started. See [the current
suite plan](docs/SPEC.md) for remaining work and status.

Start with [the spec](docs/SPEC.md). Earlier design records are in
[provenance/architecture](provenance/architecture/README.md).

## Repository boundary

[CollieSocket](https://github.com/0cwa/colliesocket) owns the Signal-facing
sender, server and encrypted-push contract. The current sidecar build pins are
defined in [`desktop/test/build-sidecars.sh`](desktop/test/build-sidecars.sh).
The older [`integration/colliesocket-source.json`](integration/colliesocket-source.json)
is a historical source receipt, not a current build input.

See [repository responsibilities](docs/REPOSITORY_BOUNDARIES.md) for current
cross-repository ownership and execution rules. Older import and review records
remain available as history; their branch names and status are not current
workflow guidance.

## License and provenance

The imported material retains the source repository's
[AGPL-3.0-or-later license](LICENSE.txt). See [NOTICE.md](NOTICE.md) for origin
and attribution. The server source itself is not copied into this repository.

## Desktop app (Linux/KDE)

[`desktop/`](desktop/README.md) documents the Tauri app and its Flatpak. It runs
Collie Whistle and CollieSocket as sidecars and points KUnifiedPush at the local
provider. Phone setup can use public ntfy with explicit disclosure, or another HTTPS provider. Reach from anywhere publishes a token-guarded provider through tuns.sh, Cloudflare Tunnel, Tailscale Funnel or your own URL.
