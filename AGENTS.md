# Collie Pack agent notes

- `docs/SPEC.md` is the plan for the whole Collie suite. It wins over `provenance/` and `handoff/`. When a decision changes, edit it and keep it short rather than adding a design doc.
- `provenance/` and `handoff/` are frozen records. Leave them unchanged, and put new test results in the PR description, not in new JSON records.
- Each part changes in the repo that owns it:
  - `colliesocket` (public): Signal-facing sender and the encrypted-push contract.
  - `collie-whistle` (public): push provider and its conformance tests.
  - `collie-barkup` (public): encrypted V2 backup sidecar and the backup/v1 contract.
  - `collie-howl` (public): write-only encrypted debug-log drop box and wire contract.
  - the Android distributor (private): Android distributor.
  - `collieim-android` (public): the app.
  - `collie-release-engineering` (public): app build and release tooling.
- Pack runs CollieSocket, Collie Whistle and Collie Barkup as sidecars. None may depend on Pack.
- A normal install must never need a VPN on the phone, Docker, root or an always-on Linux box.
- Desktop checks (from `desktop/`): `cargo fmt --all -- --check`, `cargo clippy --locked --workspace --all-targets -- -D warnings`, `cargo test --locked --workspace`, and `cargo test --locked -p pack-core --no-default-features --features headless`. A test run that collected 0 tests failed.

## UI changes and review evidence

- For any visible change, include a screenshot of the affected state in the PR description. Show before and after when the difference matters. Include narrow layouts, populated lists, empty and error states when relevant. Capture the running app or the shared browser UI and identify synthetic data. Label the platform and edition.
- Use disposable fixtures. Never publish real account IDs, hostnames, tokens, pairing QR codes, backup keys or personal notifications. Keep images out of product commits. Check the rendered PR description before handoff.
- Exercise the affected flow, including cancellation, reconnect and stale state where applicable. Test desktop and headless behavior when editing shared UI. Verify existing installations keep their settings and new network exposure requires explicit consent.
- Name the exact checks, test counts, skipped cases and untested platforms in the PR. Update the suite spec when behavior changes and verify pinned sidecar versions together.
- Style in-app navigation and actions as buttons. Reserve underlined text links for external destinations, including on hover.
- Name CollieSocket in user-facing text and explain what it does in plain language. Use “linked device” and “notifications” in place of internal terms like “bridge”, “receiver” and “wake”. Match the exact labels of settings in other apps.
