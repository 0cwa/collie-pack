---
name: verify-pack
description: Run local verification checks for 0cwa/collie-pack (fmt, strict clippy, workspace and headless tests, Chrome pairing UI proof, and desktop UI render).
---

# Verify `collie-pack`

## Prerequisites
- Rust toolchain with `rustfmt` and `clippy` (`desktop/` is the Cargo workspace).
- Node 22+ and headless Chrome/Chromium for UI proof scripts.
- Full GUI workspace build (`collie-pack` crate) requires Linux WebKitGTK/GTK3/dbus dev packages; headless core (`-p pack-core --no-default-features --features headless`) builds without GUI packages.

## Fast inner loop
```sh
cd desktop
cargo test --locked -p pack-core --no-default-features --features headless <test_name>
```

## Full local verification (matches `desktop.yml`)
```sh
cd desktop
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace
cargo test --locked -p pack-core --no-default-features --features headless
```

## Real-surface UI proof
```sh
PACK_TEST_SCRATCH="${TMPDIR:-/tmp}/pack-proof" node desktop/test/pairing-ui-proof.mjs google-chrome --no-sandbox
```

## Repro-first and incident-to-check discipline
- Write a failing unit test or UI proof assertion before fixing a bug.
- Any test run that collects 0 tests is a failure.
- Keep `provenance/` and `handoff/` frozen; attach new evidence in the PR description.
- Update this skill in the same PR when build, test, or UI proof commands change.
