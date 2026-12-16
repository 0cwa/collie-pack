# Repository responsibilities

`docs/SPEC.md` is the suite plan. Repository-specific instructions and release
procedures remain with their owners; this page records current boundaries and
cross-repository execution rules.

| Repository | Owns |
| --- | --- |
| `collie-pack` | Tauri desktop app, Android spare-phone host app (`android/`), sidecar lifecycle, UnifiedPush setup, packaging and combined integration work |
| `colliesocket` | Signal-facing sender, enrollment, server, encrypted-push contract and canonical fixtures |
| `collie-whistle` | Push provider and its conformance tests |
| `collieim-android` | Android app source, upstream merges and app-owned build/release workflows |
| `collie-fetch` | Separate Android distributor; six modules (`:core`, `:protocol-ntfy`, `:diagnostics`, `:path-switcher`, `:app`, `:test-connector`) implemented and wired with HTTPS/Keystore hardening and TLS SPKI-pinned path switching (JVM-tested); Pack QR setup, real-phone Doze/battery/process-death acceptance and public/F-Droid release remain (use ntfy for daily use until then) |
| `collie-release-engineering` | Native inputs, distribution feeds and shared release tooling |

## Cross-repository execution

- Each repository owns its branch and pull request. Keep one active writer per
  repository concern or file; sessions do not share a working tree.
- CollieSocket changes the wire contract and fixtures first. Android consumer
  changes pin the Socket commit and verify copied contract files against a hash
  manifest, adding that check where it is missing.
- The provider and distributor treat push payloads as opaque bytes. Pack runs
  CollieSocket and Collie Whistle as independent sidecars; neither depends on
  Pack.
- Signal and Molly upgrades land as real upstream merges in app PRs, following
  the [development cycle](https://github.com/0cwa/collie-release-engineering/blob/main/docs/DEVELOPMENT-CYCLE.md).
  Record dependencies and the tested source in the relevant pull request.
- Separate repositories with consumer pins meet current needs; no submodule,
  subtree or Radicle migration is needed. Do not add a shared working tree or a
  new multi-repository orchestration system.

## Pack sidecar pins

The executable pins are owned by each build route:

- [Desktop sidecars](../desktop/test/build-sidecars.sh).
- [Android sidecars](../android/build-sidecars.sh).
- [Hosted sidecars](../hosted/build-sidecars.sh).
- [Compose sidecars](../compose/compose.yml).

The routes can select different revisions. Check the script for the route being
built instead of copying pins into planning docs.
[`integration/colliesocket-source.json`](../integration/colliesocket-source.json)
is an immutable historical source receipt, not a current build input. Keep its
recorded bytes unchanged.
