# Collie Pack

ChatGPT prepared this repository handoff for the user's Collie Pack project,
previously called collie-fetch.

Collie Pack is the home of the **Tauri 2 desktop and Android application**,
UnifiedPush host/distributor integration, native notifications, local linking,
optional tunnel access, application packaging, deployment and combined tests.

## Current state

This branch imports the existing product design and decisions from CollieSocket.
It does not yet contain a Tauri scaffold, frontend, native host, provider or
distributor implementation. Android's initial framework floor is API 24;
device, ABI and WebView acceptance remain unverified.

Start with [the spec](docs/SPEC.md). Earlier design records are in
[provenance/architecture](provenance/architecture/README.md).

## Repository boundary

[CollieSocket](https://github.com/0cwa/colliesocket) owns the Signal-facing sender,
shared server/library code, RFC 8291 encryption, durable subscriptions and
outbox, canonical encrypted-push contracts, server tests and server build recipe.
Collie Pack consumes explicit source pins from
[integration/colliesocket-source.json](integration/colliesocket-source.json).

The current server library has a CLI-only entry point. It must not be called
from a Tauri command. The separate restartable host API is still a CollieSocket
prerequisite. App-side lifecycle, UI and OS integration belong here.

See [repository boundaries](docs/REPOSITORY_BOUNDARIES.md) for responsibilities
and the distinction between server packaging and application deployment.

## Review branch

The application import is on `work/tauri-host-foundation`, targeting this
repository's `main`. Main contains only the initial repository baseline.
The [review guide](docs/REVIEW.md) and
[unposted PR draft](handoff/pr-draft-v1.md) describe the scope.

The [import manifest](handoff/repository-import-v1.json) records every moved
source path and hash. Earlier product JSON records are preserved byte-for-byte
under [provenance/colliesocket](provenance/colliesocket/README.md). Their original
relative paths and commit hashes belong to CollieSocket, not this repository.

Native application, provider/distributor, tunnel and CodeRabbit review results
remain **NOT RUN**. Existing server test evidence is linked as prerequisite
evidence and is not Collie Pack acceptance.

## License and provenance

The imported material retains the source repository's
[AGPL-3.0-or-later license](LICENSE.txt). See [NOTICE.md](NOTICE.md) for origin
and attribution. The server source itself is not copied into this repository.

## Desktop app (Linux/KDE)

[`desktop/`](desktop/README.md) has the Tauri app and its Flatpak. It runs Collie Whistle and CollieSocket as sidecars
and points KUnifiedPush at them. This version covers the local path only: reaching a phone from outside the home network
(the SSH tunnel driver, public ntfy, Cloudflare) is the next change.
