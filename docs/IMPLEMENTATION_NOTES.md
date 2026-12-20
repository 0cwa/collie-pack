# Implementation notes and earlier checks

These notes preserve implementation details and the scope of earlier checks.
The [suite spec](SPEC.md) defines requirements and outstanding acceptance.

## Push

The initial Flatpak and SNI experiments are in [Pack PR #8](https://github.com/0cwa/collie-pack/pull/8).

Local sidecar interoperability evidence is recorded in
[Pack PR #12](https://github.com/0cwa/collie-pack/pull/12) and
[PR #22](https://github.com/0cwa/collie-pack/pull/22), including keyed v2/v3 imports
and exact synthetic ciphertext delivery to an isolated KDE test app. Use the
[route's build script](REPOSITORY_BOUNDARIES.md#pack-sidecar-pins) for current pins.

Implementation review is recorded in [Collie IM PR #108](https://github.com/0cwa/collieim-android/pull/108).
The synthetic receiver proof in [PR #132](https://github.com/0cwa/collieim-android/pull/132)
covered status, wake receipt, altered ciphertext and exact replay through stock
ntfy over USB loopback. It does not establish live phone delivery.

The audit found that `unifiedpush-connector` 3.3.6 stores default WebPush P-256 keys in
credential-encrypted SQLite (`databases/unifiedpush-connector`, `privkey` AES-GCM
wrapped with AndroidKeyStore alias `"UnifiedPush"`, `auth` plaintext Base64),
unreadable Before First Unlock and readable After First Unlock including while
screen- or passphrase-locked.

Collie IM #96 implemented urgent-message monitoring and WebSocket fallback.
The dedicated control ping is still pending.

## Hosting

Earlier phases covered enrollment introspection, desktop and hosted endpoint
and token policy, the four Services/Devices views and Collie IM UX cleanup.
Phase 3 covered headless Compose, CLI and shared web UI. Phases 4a and 4b
covered bridge pairing and linked receivers. Phase 5 covers Collie Fetch.

GNOME 49 Flatpak install and Barkup supervisor smoke checks passed for Pack PR #40.
Local TLS and fake-Signal evidence is recorded in
[Pack PR #20](https://github.com/0cwa/collie-pack/pull/20). Phone delivery through
the hosted route remains unproven.

Seven headless Compose configuration variants passed. Equivalent pinned AMD64 test images passed relay-only,
authenticated optional Whistle and pairing through container replacement.
The exact wrappers stopped at the host policy for the Docker Hub Rust image.
Equivalent upstream inputs ran natively on ARM64. Full ARM64 Compose and
wrapper runs remain unverified.

## Android

The Kotlin distributor Collie Fetch has six modules (`:core`,
`:protocol-ntfy`, `:diagnostics`, `:path-switcher`, `:app`, `:test-connector`)
with HTTPS/Keystore hardening and TLS SPKI-pinned path switching tested on the JVM.

In Pack for Android (`android/`, `dev.collie.pack`), a `:host` `specialUse` foreground service supervises
`libcollie_pack_headless.so`, which supervises independent 16 KB-aligned PIE
sidecars (`libcolliesocket.so`, token-gated `libcollie_whistle.so`,
pure-Rust `libpack_tunnel.so`, and `libcloudflared.so`) via inherited
loopback listener FDs (`WHISTLE_LISTEN_FD`, `READY_LISTEN_FD`). A pure
Jetpack Compose UI talks `proto.rs` over `LocalSocket` (`supervisor.sock`,
mode `0600`) with zero loopback HTTP admin server. Two-emulator API 35 proof
verified Recents-swipe survival, unplugged forced-Doze delivery over HTTPS,
and clean Stop teardown.
