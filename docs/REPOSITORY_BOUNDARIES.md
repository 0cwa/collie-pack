# Repository responsibilities

`docs/SPEC.md` is the suite plan. Repository-specific instructions and release
procedures remain with their owners; this page records current boundaries and
cross-repository execution rules.

| Repository | Owns |
| --- | --- |
| `collie-pack` | Tauri app, sidecar lifecycle, UnifiedPush setup, packaging and combined integration work |
| `colliesocket` | Signal-facing sender, enrollment, server, encrypted-push contract and canonical fixtures |
| `collie-whistle` | Push provider and its conformance tests |
| `collieim-android` | Collie IM receiver, enrollment export, endpoint-control and health behavior |
| `collie-fetch` | Separate Android distributor; implementation has not started |
| `collie-release-engineering` | Android signed tag-to-tag upgrade and release procedure |

## Cross-repository execution

- Each repository owns its branch and pull request. Keep one active writer per
  repository concern or file; sessions do not share a working tree.
- CollieSocket changes the wire contract and fixtures first. Android consumer
  changes pin the Socket commit and verify copied contract files against a hash
  manifest, adding that check where it is missing.
- The provider and distributor treat push payloads as opaque bytes. Pack runs
  CollieSocket and Collie Whistle as independent sidecars; neither depends on
  Pack.
- Release engineering owns signed tag-to-tag Android upgrades. The coordinator
  records each dependency and the tested head in the relevant pull request.
- Separate repositories with consumer pins meet current needs; no submodule,
  subtree or Radicle migration is needed. Do not add a shared working tree or a
  new multi-repository orchestration system.

## Pack sidecar pins

The executable CollieSocket and Collie Whistle pins live in
[`desktop/test/build-sidecars.sh`](../desktop/test/build-sidecars.sh), the one
current build source. [`integration/colliesocket-source.json`](../integration/colliesocket-source.json)
is an immutable historical source receipt with earlier commits; it is not a
current shared input or sidecar pin. Its recorded bytes remain unchanged.

Pack, CollieSocket and Collie Whistle are separate repositories. Keep their
source and contract files in the owning repository; Pack consumes pinned
sidecar builds and reports combined integration results.
