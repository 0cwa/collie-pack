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
