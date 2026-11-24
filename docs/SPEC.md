# Collie Pack spec

Collie Pack was previously called Collie Fetch. That name now
means the Android distributor below, so older records using it refer to Pack.

Collie Pack is one install that gives Collie self-hosted push notifications.
It must not require a VPN on the phone, Docker, root, or an always-on Linux box.

## Parts

Repository ownership and cross-repository rules live in
[Repository responsibilities](REPOSITORY_BOUNDARIES.md).

| Part | Job | State |
| --- | --- | --- |
| CollieSocket | Watches a linked Signal device, sends encrypted wakes, accepts endpoint updates | Encrypted push v1/v2/v3 and ordered imports implemented; the versioned contracts govern compatibility |
| Collie Whistle | Standalone ntfy-compatible push provider | Provider and conformance tests implemented; [provider spec](https://github.com/0cwa/collie-whistle/blob/main/docs/SPEC.md) |
| Distributor | Holds the phone's connection and hands pushes to apps | Use ntfy first; Collie Fetch has not started |
| Collie IM | Decrypts, validates, wakes and fetches from Signal | Receiver, enrollment, endpoint updates and ordered v3 intent handling implemented; acceptance remains below |
| Pack desktop | Linux/KDE Tauri app and independent sidecar supervision | Local path built; manual phone enrollment through a reachable HTTPS provider; optional public routes (tuns.sh, Cloudflare Tunnel, Tailscale Funnel, own HTTPS address) to a token-guarded second provider built and unit-tested, with live tunnel, Flatpak bundle and phone acceptance remaining |

Message path: Signal → CollieSocket → provider → distributor → Collie IM.
With an encrypted enrollment, the provider sees ciphertext rather than push contents.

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
Pack desktop publishes only a second, token-guarded provider; the KDE provider stays on loopback.
See [Reach from anywhere](../desktop/README.md#reach-from-anywhere).

Rules:

- A tunnel name collision fails. It never generates a replacement URL.
- Keep the same HTTPS hostname across reconnects. Reconnecting that route
  leaves the phone's enrollment unchanged.
- Never silently switch between TLS ending at home and at a provider.
- An optional Compose recipe (CollieSocket, ntfy, Caddy) remains planned for headless servers.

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
contract change; endpoint-update v2 does not implement it.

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

Pack points KUnifiedPush at its provider without manual setup and asks before
replacing an existing config (KDE's default server counts). It ships no D-Bus distributor of its own. A contentless
"new Signal activity" notice is optional and off by default. Flatpak comes first.

The [desktop guide](../desktop/README.md) owns lifecycle, local provider,
KUnifiedPush setup, import, packaging and test instructions. The separate
supervisor keeps hosting after the window closes and can start at login through
the Background portal. Phone enrollment uses public ntfy, an independently
reachable HTTPS provider, or [Reach from anywhere](../desktop/README.md#reach-from-anywhere),
which adds a token-guarded second provider on `127.0.0.1:18081` behind tuns.sh,
Cloudflare Tunnel, Tailscale Funnel or your own HTTPS address. Live tunnel and
phone acceptance remain unproven. Independent sidecars do not require an
embeddable CollieSocket API.
Approved signed desktop releases update the [Flatpak repository on GitHub Pages](../desktop/publish/README.md).

## Current priorities

1. Validate ordinary downstream account isolation, live-account phone delivery, public reachability and background behavior.
2. Establish minimum release safety and a safe native upstream-upgrade path.
3. Offer a stable HTTPS tunnel to the local provider. Use the existing sender
   endpoint contract. Prove TLS passthrough, reconnect and phone delivery.
4. Before public release, pair a primary phone by QR using a reviewed,
   versioned protocol based on an existing standard. Keep file import under manual setup.
   The QR opens a short-lived, single-use pairing session. Show the host
   and provider to the phone before it sends the encrypted enrollment.
5. For endpoint rollover, use the versioned update and match an encrypted
   confirmation from the new endpoint. Automatic failover across providers
   needs receiver and distributor support. Offer another provider only with
   the user's consent.
6. Prove the standalone provider binary and hour-scale delivery/recovery.
7. Start the separate native Kotlin Collie Fetch distributor.

## Testing

1. Existing CollieSocket tests against a fake provider.
2. Inject a push into Collie IM on an emulator or phone.
3. Fake Signal websocket, compiled out of release builds.
4. Real ntfy, then a second independent distributor. Check binary payloads survive,
   and measure latency and recovery against targets set beforehand.
5. A real account last, numberless if that is possible.

A provider 2xx means the provider accepted the message, not that the phone got it.

## Later

- Linked-phone receivers: one CollieSocket account bridge should notify multiple
  independently authorized phones, as requested in [Collie IM discussion #55](https://github.com/0cwa/collieim-android/discussions/55).
  Current encrypted enrollments have one active subscription per account. A reviewed versioned receiver
  model must define independent keys, endpoint epochs and revocation before this ships;
  avoid a separate bridge device per phone and a later forced re-link migration.
- Parallel wake senders: a second CollieSocket as its own linked device.
- Remote pause, quiet hours and revoke, as control messages.
- Path switching, iroh and third-party failover belong to Collie Fetch. See the
  [Collie Fetch spec](https://github.com/0cwa/collie-fetch/blob/main/docs/SPEC.md).
- Pack for Android: spare-phone hosting.
- Windows and macOS.

## Not doing

- A P2P push mesh.
- A distributor inside Collie IM.
- CollieSocket sending messages back over Signal.

## Remaining acceptance

The initial Flatpak and SNI experiments are recorded in
[Pack PR #8](https://github.com/0cwa/collie-pack/pull/8). Still unproven:

- Live Signal-account delivery and public phone reachability.
- Doze, battery use, locked-phone behavior and hour-scale background delivery/recovery.
- Ordinary downstream account isolation and backup/SQLCipher process-kill recovery.
- Starting and recovering WebSocket mode from the background on current Android.
- Where the connector stores its keys by default.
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

Local TLS and fake-Signal evidence is recorded in
[Pack PR #20](https://github.com/0cwa/collie-pack/pull/20). Phone delivery through
the hosted route remains unproven.
