# Repository responsibilities

ChatGPT recorded these boundaries from the user's repository-split instruction
on 2026-11-11.

| Repository | Owns |
| --- | --- |
| 0cwa/collie-pack | Tauri app, GUI lifecycle/control adapters, UnifiedPush provider/distributor integration, native notifications, local/LAN/tunnel modes, application packaging, deployment and combined-test reporting |
| 0cwa/colliesocket | Signal-facing sender and server/library API, encryption, enrollment/rotation, durable outbox/recovery, canonical contracts/fixtures, server tests and reproducible server build recipe |
| 0cwa/collieim-android | The existing Collie IM recipient app, including its connector, lock/replay behavior and engineering-owned Android changes |
| 0cwa/collie-release-engineering | Existing Android engineering patch and release conventions |

The new Collie Pack Android host is distinct from the existing Collie IM
recipient application. Coordinate adapter interfaces with that owner; this
repository split does not transfer or edit the recipient's implementation.

## Shared Rust and protocol inputs

Use the immutable references in
[colliesocket-source.json](../integration/colliesocket-source.json).
Do not duplicate the server's Rust source or contract directory to create a
second authority.

The existing `mollysocket::run_cli()` remains CLI-only. Explicit host
configuration, typed errors, cancellation and safe status reporting are server
API prerequisites before the app can start/stop that engine in process.
Tauri UI and platform service adapters are Collie Pack work.

The official `unifiedpush` Rust crate reviewed so far is a Linux recipient
connector. Provider and distributor hosting are separate roles, as recorded
in the Tauri design; no new implementation is claimed by moving documents.

## Server packaging and deployment

The existing `Containerfile.colliesocket`, `tools/image/`, `images/` and
server CI remain with CollieSocket. They archive and build that checkout's
source and are pinned by existing server candidate evidence.

Collie Pack deployment work should fetch a clean, pinned server checkout and
invoke the server-owned recipe there. Record the Collie Pack packaging commit
and CollieSocket source commit separately. A new app installer or tunnel
integration belongs here and needs its own validation.

Inherited upstream Compose/Kubernetes/systemd examples remain upstream
reference material in CollieSocket. They are not a tested installation path
for this application. Copying them or the image helper into this repository
does not establish compatibility or a successful build.

## Historical records

The former project label `0cwa/collie-fetch` still occurs in frozen C0/H0 and
server-candidate records. Those references describe the old project name and
the access available when the records were created. Their bytes remain
unchanged. Current routing is **0cwa/collie-pack**, as recorded in the import
manifest and the matching server-side split receipt.

Product-direction v1 and v2 are historical imports under provenance/colliesocket.
Product-direction v3 is the current application record.

## Review boundaries

Open the Collie Pack PR inside 0cwa/collie-pack, from
`work/tauri-host-foundation` to `main`. The CollieSocket PR is separate,
inside 0cwa/colliesocket, from `work/encrypted-push-v1` to `main`.
Neither is an upstream MollySocket PR. No PR, CodeRabbit review, merge or
deployment is created by this transfer.

