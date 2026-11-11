# Collie Pack agent notes

- `docs/SPEC.md` is the plan for the whole Collie suite. It wins over `provenance/` and `handoff/`. When a decision changes, edit it and keep it short rather than adding a design doc.
- `provenance/` and `handoff/` are frozen records. Leave them unchanged, and put new test results in the PR description, not in new JSON records.
- Each part changes in the repo that owns it:
  - `colliesocket` (public): Signal-facing sender and the encrypted-push contract.
  - `collie-whistle` (private): push provider and its conformance tests.
  - `collie-fetch` (private): Android distributor.
  - `collieim-android` (public): the app.
  - `collie-release-engineering` (public): app build and release tooling.
- Keep unreleased plans, including the names Collie Fetch and Collie Whistle, out of `colliesocket`, `collieim-android` and `collie-release-engineering` until the matching private repo is public.
- Pack runs CollieSocket and Collie Whistle as sidecars. Neither may depend on Pack.
- A normal install must never need a VPN on the phone, Docker, root or an always-on Linux box.
