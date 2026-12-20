# Collie Pack spec

Collie Pack was previously called Collie Fetch. That name now
means the Android distributor below, so older records using it refer to Pack.

Collie Pack is one install that gives Collie self-hosted push notifications.
A normal desktop install requires no VPN on the phone, Docker, root, or always-on Linux box.

## Parts

Repository ownership and cross-repository rules live in
[Repository responsibilities](REPOSITORY_BOUNDARIES.md).

| Part | Job | State |
| --- | --- | --- |
| CollieSocket | Watches a linked Signal device, sends encrypted wakes, accepts endpoint updates | Encrypted push v1–v4, ordered imports and per-receiver revocation |
| Collie Whistle | Standalone ntfy-compatible push provider | Provider and conformance tests implemented; [provider spec](https://github.com/0cwa/collie-whistle/blob/main/docs/SPEC.md) |
| Distributor | Holds the phone's connection and hands pushes to apps | Use ntfy for daily use; Collie Fetch's six modules (`:core`, `:protocol-ntfy`, `:diagnostics`, `:path-switcher`, `:app`, `:test-connector`) are implemented and wired with HTTPS/Keystore hardening and TLS SPKI-pinned path switching (JVM-tested); Pack QR setup, real-phone Doze/battery/process-death acceptance and public/F-Droid release remain |
| Collie IM | Decrypts, validates, wakes and fetches from Signal | Receiver, enrollment, endpoint updates and ordered v3 intent handling implemented; acceptance remains below |
| Pack desktop | Tauri desktop host with native sidecars on Linux, macOS and Windows | GNOME 49 Flatpak install and Barkup supervisor smoke passed for PR #40; QR-first phone pairing and optional public routes to a token-guarded provider; live tunnel and phone acceptance remain |

**Wake path.** Signal → CollieSocket → push server → phone distributor → Collie IM.
CollieSocket encrypts wakes with RFC 8291. The push server (Whistle or ntfy)
and the distributor (ntfy today, Collie Fetch later) handle opaque ciphertext.
Collie IM's connector decrypts locally. Operators can still see metadata such
as IP addresses, timing and topics. Keyed v2–v4 enrollments also support
authenticated endpoint updates over Signal. Legacy unkeyed MollySocket mode
uses plaintext wakes and has no authenticated endpoint-update path.

**Network boundary.** CollieSocket is an outbound-only Signal relay, with
loopback readiness for local supervision. It needs no inbound port or tunnel.
Collie Whistle is the optional inbound UnifiedPush server and the only Pack
service a public tunnel or reverse proxy exposes.

**Settings and fallback.** Configure the server URL and subscriber credentials
in the phone distributor before pairing. Collie IM owns the
relay link and the only active fallback today, automatic Signal WebSocket.
Pack hosts services and pairs phones. Multi-provider push failover is
deferred to Collie Fetch.

## Reaching the provider

Provider routes are subject to the configured destination policy:

- **Public ntfy:** guided phone setup with a disclosure of operator-visible metadata; nothing exposed at home. The phone supplies the endpoint. Pack does not enforce the phone’s selection or consent to later endpoint updates.
- **SSH reverse tunnel:** the [hosted guide](../hosted/README.md#use-your-own-ssh-relay)
  supplies a user service for self-hosted sish, with SNI passthrough so TLS ends at
  the provider machine. Pack desktop drives tuns.sh (hosted sish) itself, with TLS ending at tuns.sh.
- **Cloudflare Tunnel:** Pack desktop runs the bundled `cloudflared` with the user's tunnel token,
  labelled as a setup where TLS ends at Cloudflare.
- **Tailscale Funnel:** the user runs `tailscale funnel` outside the sandbox; TLS ends on their computer.

Your own server, LAN, port forwarding or an existing tunnel work by entering a URL.
Pack publishes only token-guarded Whistle on port 18081. The optional KDE
provider stays on loopback on port 18080. The public origin and `up=1` are
required by the relay when Pack hosts public Whistle, unless the operator
explicitly allows external destinations. See [Push Server & Public Access](../desktop/README.md#push-server--public-access).

Rules:

- A tunnel name collision fails. It never generates a replacement URL.
- Keep the same HTTPS hostname across reconnects. Reconnecting that route
  leaves the phone's enrollment unchanged.
- Never silently switch between TLS ending at home and at a provider.
- The headless Docker/Podman Compose route targets Raspberry Pi (ARM64) and
  AMD64, with outbound-only CollieSocket, optional Collie Whistle or ntfy, and
  optional exposure profiles. The normal desktop install keeps its native and
  Flatpak paths.
- The headless administration UI serves HTTP on loopback only. Remote access
  goes through a local TLS reverse proxy or secure tunnel and still requires the
  web session token.
- The optional [Collie Barkup profile](../compose/README.md#optional-collie-barkup)
  serves encrypted V2 backups on loopback and stores backup data and device
  state in its own volume. It uses a separate network from Whistle's routes.

## Provider

Collie Whistle's protocol scope and conformance tests live in the
[Collie Whistle spec](https://github.com/0cwa/collie-whistle/blob/main/docs/SPEC.md).
Pack builds it as an independent executable sidecar; each route owns its
[sidecar pins](REPOSITORY_BOUNDARIES.md#pack-sidecar-pins).

## Endpoint updates over Signal

The [v2 contract](https://github.com/0cwa/colliesocket/tree/main/contracts/encrypted-push/v2)
owns control framing, authentication, event negotiation, epoch and retry rules.
The [v3 contract](https://github.com/0cwa/colliesocket/tree/main/contracts/encrypted-push/v3)
adds explicitly negotiated import intent and event identity. Preserve the
compatibility rules for existing v1/v2 enrollments; adding v3 fields to an older
protocol does not upgrade it. Server migration and enrollment steps belong in
the [Socket operator guide](https://github.com/0cwa/colliesocket/blob/main/docs/encrypted-push-v2.md).

The phone sends the endpoint update to its own Signal account. Only CollieSocket's
per-device copy contains the authenticated control blob; other linked devices
receive a normal sync message. This needs no public enrollment port. The server
commits an accepted update before acknowledging Signal. Only the matching
encrypted confirmation received through the new subscription completes the
phone's pending update; a successful Signal send or provider 2xx does not.

A second route (the same blob as a push to a mailbox CollieSocket subscribes to)
is added only if testing shows the locked-phone gap matters.

Local sidecar interoperability evidence is recorded in
[Pack PR #12](https://github.com/0cwa/collie-pack/pull/12) and
[PR #22](https://github.com/0cwa/collie-pack/pull/22), including keyed v2/v3 imports
and exact synthetic ciphertext delivery to an isolated KDE test app. Use the
[route's build script](REPOSITORY_BOUNDARIES.md#pack-sidecar-pins) for current pins.

## Collie IM receiver

- Keep the full endpoint keys. Reject anything that did not decrypt.
- Validate against the schema instead of the `urgent`/`test` substring checks.
- Check instance, version, epoch, expiry and replay before any side effect.
- Preserve ordered v3 import intents, exact replay handling, durable transition recovery and receiver-level observer admission.
- Store new endpoints that arrive while locked.
- Keep working with stock MollySocket, chosen per enrollment. An encrypted
  enrollment never accepts plaintext wakes.

Implementation review is recorded in [Collie IM PR #108](https://github.com/0cwa/collieim-android/pull/108).
The synthetic receiver proof in [PR #132](https://github.com/0cwa/collieim-android/pull/132)
covered status, wake receipt, altered ciphertext and exact replay through stock
ntfy over USB loopback. It does not establish the remaining acceptance below.

**Locked phones:** the current v1 receiver and endpoint-update v2 keep the contract's
locked-wake gate, dropping encrypted wakes and catching up on unlock. Endpoint changes
are sealed outside the passphrase store and resumed on unlock. Restoring "may have
messages" only for pushes that really decrypted remains an unfinished requirement.
Making the push key readable while locked needs a separate reviewed key-storage and
contract change; endpoint-update v2 does not implement it. Audited
`unifiedpush-connector` 3.3.6 stores default WebPush P-256 keys in
credential-encrypted SQLite (`databases/unifiedpush-connector`, `privkey` AES-GCM
wrapped with AndroidKeyStore alias `"UnifiedPush"`, `auth` plaintext Base64),
unreadable Before First Unlock and readable After First Unlock including while
screen- or passphrase-locked.

**CollieSocket failure:** Collie IM #96 implements the two-minute urgent-message miss
rule and a 60-second path check, switching to automatic WebSocket mode after two
failures and showing a warning. Its "test my push" button uses an endpoint update at
a fresh epoch and waits for `subscription_updated`; the current contract has no
control-ping message that returns a `test` push. That dedicated ping remains an
unfinished protocol requirement. Report only the hop the phone can establish: no
confirmation cannot distinguish CollieSocket from the provider. Stock/unkeyed servers
show the check as unavailable, not failed. Background WebSocket recovery still needs
the acceptance below.

## Desktop integration

Pack shows KDE's current provider and can switch it to local Whistle in one
explicit action with a saved restore point. It ships no D-Bus distributor of its own. A contentless
"new Signal activity" notice is optional and off by default. Flatpak comes first.
Overview separates phone notifications, KDE notifications, encrypted backups and
background services. A verified unpaired user can follow a transient four-step
phone setup through provider choice, ntfy, pairing and the Collie IM push test;
saved route state and verified device status determine the entry point. Provider
readiness does not establish phone delivery.

The [desktop guide](../desktop/README.md) owns lifecycle, local provider,
KUnifiedPush setup, pairing, packaging and test instructions. The separate
supervisor keeps hosting after the window closes and owns the KDE system tray
icon that reopens the window. It can start at login through the Background
portal. Phone enrollment uses public ntfy, an independently
reachable HTTPS provider, or [Push Server & Public Access](../desktop/README.md#push-server--public-access),
which adds a token-guarded provider on `127.0.0.1:18081` behind tuns.sh,
Cloudflare Tunnel, Tailscale Funnel or your own HTTPS address. Live tunnel and
phone acceptance remain unproven. Independent sidecars do not require an
embeddable CollieSocket API.
Overview offers Collie Barkup as a desktop sidecar, off by default and bound
to `127.0.0.1:18082`. Pack shows the path to its private backup folder and keeps
archive data and pairing state under separate directories in its own data
area. Disabling the sidecar stops the listener and retains those files. The
ten-minute, single-use backup/v1 offer is for clients on this computer.
Native package builds target Linux x86-64 AppImage, macOS Apple silicon and Intel DMGs and Windows x86-64 NSIS. KDE push integration is Linux-specific.

Approved signed desktop releases update the [Flatpak repository on GitHub Pages](../desktop/publish/README.md).

## Current priorities

1. Phase 1 — enrollment introspection and desktop/hosted endpoint and token policy.
2. Phase 2 — Pack's four Services/Devices views and Collie IM UX cleanup.
3. Phase 3 — headless Compose, CLI and shared web UI implemented. Seven config
   variants passed. Equivalent pinned AMD64 test images passed relay-only,
   authenticated optional Whistle and pairing through container replacement.
   The exact wrappers stopped at the host policy for the Docker Hub Rust image.
   Equivalent upstream inputs ran natively on ARM64. Full ARM64 Compose and
   wrapper runs remain unverified.
4. Phase 4a — single-use `pair_bridge` QR pairing is the primary desktop flow.
   The phone sends the sealed request through Signal (CollieSocket's
   `pairing listen-signal`), so Pack opens no inbound port; a local submit
   listener needs an explicit `--listen`. While the QR is active, the shared
   Devices view can accept sealed text from the phone when Signal delivery fails. HTTPS is required
   when exposed outside a trusted local network. Compose keeps its local
   container exec flow and file-based recovery stays in the CLI.
5. Phase 4b — Pack exposes CollieSocket v4 receiver status and per-device
   revocation. Desktop and headless add single-use `add_receiver` offers with the
   bridge device ID in the transport wrapper. A v3 primary can keep its enrollment.
6. Real-phone acceptance — linked-device QR pairing, live Signal wakes,
   per-receiver revocation, tunnel reconnect and Doze/idle.
7. Phase 5 — native Kotlin Collie Fetch distributor: six modules (`:core`,
   `:protocol-ntfy`, `:diagnostics`, `:path-switcher`, `:app`, `:test-connector`)
   implemented and wired with HTTPS/Keystore hardening and TLS SPKI-pinned path
   switching (JVM-tested). Pack QR setup, real-phone Doze/battery/process-death
   acceptance and public/F-Droid release remain; use ntfy for daily use until
   then.
8. Pack for Android (`android/`, `dev.collie.pack`): spare-phone hosting with no
   root and no Docker. A `:host` `specialUse` foreground service supervises
   `libcollie_pack_headless.so`, which supervises independent 16 KB-aligned PIE
   sidecars (`libcolliesocket.so`, token-gated `libcollie_whistle.so`,
   pure-Rust `libpack_tunnel.so`, and `libcloudflared.so`) via inherited
   loopback listener FDs (`WHISTLE_LISTEN_FD`, `READY_LISTEN_FD`). A pure
   Jetpack Compose UI talks `proto.rs` over `LocalSocket` (`supervisor.sock`,
   mode `0600`) with zero loopback HTTP admin server. Two-emulator API 35 proof
   verified Recents-swipe survival, unplugged forced-Doze delivery over HTTPS,
   and clean Stop teardown; multi-hour physical spare-phone soak remains.

## Testing

1. Existing CollieSocket tests against a fake provider.
2. Inject a push into Collie IM on an emulator or phone.
3. Fake Signal websocket, compiled out of release builds.
4. Real ntfy, then a second independent distributor. Check binary payloads survive,
   and measure latency and recovery against targets set beforehand.
5. A real account last, numberless if that is possible.

A provider 2xx means the provider accepted the message, not that the phone got it.

## Later

- Parallel wake senders: a second CollieSocket as its own linked device.
- Remote pause, quiet hours and revoke, as control messages.
- Path switching, iroh and third-party failover belong to Collie Fetch. See the
  [Collie Fetch spec](https://github.com/0cwa/collie-fetch/blob/main/docs/SPEC.md).

## Not doing

- A P2P push mesh.
- A distributor inside Collie IM.
- CollieSocket sending messages back over Signal.

## Remaining acceptance

The initial Flatpak and SNI experiments are recorded in
[Pack PR #8](https://github.com/0cwa/collie-pack/pull/8). Still unproven:

- Live Signal-account delivery, public phone reachability and delivery after tunnel reconnect.
- Doze, battery use, locked-phone behavior and hour-scale background delivery/recovery.
- Ordinary downstream account isolation and backup/SQLCipher process-kill recovery.
- Starting and recovering WebSocket mode from the background on current Android.
- tuns.sh compatibility with the required SNI passthrough behavior.

Earlier design records are in [provenance/architecture](../provenance/architecture/README.md).
Where they differ, this spec wins.

## Hosted server route

The [hosted guide](../hosted/README.md) owns the user-operated Linux server
installation, service lifecycle, HTTPS proxy, subscriber authentication and
configured-origin/`up=1` endpoint policy. It runs independent sender/provider
sidecars as unprivileged user services. This route needs persistent services,
DNS, TLS and proxy administration; it requires no phone VPN, Docker, root for
the application install or always-on local computer.

The hosted installer also offers [Collie Barkup](../hosted/README.md#optional-collie-barkup)
as a separate user service with private persistent storage and loopback
backup/v1 pairing.

Local TLS and fake-Signal evidence is recorded in
[Pack PR #20](https://github.com/0cwa/collie-pack/pull/20). Phone delivery through
the hosted route remains unproven.
