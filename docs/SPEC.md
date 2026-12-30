# Collie Pack spec

## Product goals

One install gives Collie users self-hosted push notifications and optional
encrypted backups. A normal desktop install needs no phone VPN, Docker, root
or always-on Linux box. Older records call Pack “Collie Fetch”. That name
now refers to the Android distributor.

This plan takes precedence over [earlier designs](../provenance/architecture/README.md).
See [repository responsibilities and sidecar pins](REPOSITORY_BOUNDARIES.md)
and [implementation notes and earlier checks](IMPLEMENTATION_NOTES.md).

## Architecture

| Part | Job | State |
| --- | --- | --- |
| CollieSocket | Watches a linked Signal device, sends encrypted wakes, accepts endpoint updates | Encrypted push v1–v4, ordered imports and per-receiver revocation |
| Collie Whistle | Standalone ntfy-compatible push provider | Provider and conformance tests implemented. See the [provider spec](https://github.com/0cwa/collie-whistle/blob/main/docs/SPEC.md) |
| Distributor | Maintains the phone connection and delivers pushes to apps | Use ntfy for daily use while Collie Fetch awaits phone acceptance and release |
| Collie Barkup | Stores encrypted V2 archives | Local service with opt-in private HTTPS |
| Collie IM | Decrypts, validates, wakes and fetches from Signal | Receiver, enrollment, endpoint updates and ordered v3 intent handling implemented; acceptance remains below |
| Pack desktop | Tauri desktop host with native sidecars on Linux, macOS and Windows | Flatpak uses GNOME 51 runtime (GNOME 49 Flatpak install and Barkup supervisor smoke passed for PR #40); QR-first phone pairing and optional public routes to a token-guarded provider; live tunnel and phone acceptance remain |

Signal → CollieSocket → push server → phone distributor → Collie IM.
CollieSocket connects outbound and exposes readiness on loopback. Only
Whistle may use Pack's public push routes. Each sidecar runs independently.

## Push notifications

Stock Molly can be primary for linked Collie receivers through CollieSocket's
opt-in, private air-gapped import. Require explicit account IDs and provider
origins. Only Molly gets a generic plaintext wake. Replacing the bridge
invalidates outstanding offers and requires pairing the receivers again.
Enable this in Accounts & devices on Pack desktop. It defaults to off and the web dashboard
never accepts Molly credentials. Mixed-device delivery still needs phone acceptance.

### Linking Collie on the same phone

Desktop Pack can temporarily display Collie IM's existing linking QR.
After explicit consent, listen on one private IPv4 address for up to two
minutes. The phone scans the address, ephemeral TLS certificate pin and
one-use token. Accept one bounded linking URI and close the listener.
Show the first eight hex digits of its SHA-256 digest on both devices for
40 seconds. Only the primary app authorizes linking. Keep both codes in
memory and out of logs, the clipboard, public routes and the web dashboard.

### Pairing

Configure the URL and subscriber credentials in the distributor before
pairing. Pack guides users through provider choice, ntfy configuration,
pairing and Collie IM's push test. Saved routes and verified devices
determine where setup starts. The phone chooses its endpoint. Pack cannot
enforce the user's choice or consent to later changes.

- Each primary phone adds its own account with a single-use `pair_bridge` QR.
  Group receivers by account. Bind each linked-device QR to the selected
  account even when only one is available. Push instance names and the
  computer hostname do not identify a phone. CollieSocket's `pairing listen-signal`
  receives the sealed request through Signal without an inbound port.
  A local submit listener requires explicit `--listen`.
- **Copy pairing offer** requires confirmation and a fresh status check.
  Encode the current transport v2 offer as `collie-pair-2:` plus unpadded
  base64url. Preserve JSON for older transports, offline offers and QR codes,
  except that a terminal too narrow for the JSON code draws the compact text,
  which Collie IM also scans. Rotation requires fresh consent.
- If Signal delivery fails, Devices accepts sealed text while the QR is
  active. Require HTTPS outside trusted local networks. Compose retains
  local container exec pairing and the CLI supports file recovery.
- Desktop and headless hosts show v4 receiver status and allow individual
  revocation. A single-use `add_receiver` offer includes the bridge device ID
  in the transport wrapper. A v3 primary can keep its enrollment.

### Delivery and recovery

For encrypted enrollments, CollieSocket uses RFC 8291. The provider and
distributor see ciphertext. Operators can observe IP addresses, timing and
topics. Collie IM keeps the full endpoint keys and rejects plaintext or
failed decryption. Never infer `urgent` or `test` from substrings.
Validate schema, instance, version, epoch, expiry and
replay before side effects. Preserve ordered v3 import intents, exact replay
handling, durable transition recovery and receiver-level observer admission.

Remote lock and erase (`remote-control/v2`) is opt-in per phone. The phone
scans this computer's public key, registers its own push address and sends its
signed pairing details to CollieSocket over Signal, or by copy and paste. The
owner compares the phone code and approves it in Pack. The pairing does not
depend on Signal afterwards, so lock and erase keep working after unlinking.
Only the local computer signs commands, with a passphrase each time. A lock
expires after 24 hours. An erase is sent again until the owner cancels it; one
already sent can still run for about 6 hours. A push receipt never proves that
the phone acted. Command line: `collie-pack-headless phones`.

The earlier `remote-control/v1` setup keeps working for phones that have it:
erase after unlinking uses a separate HTTPS address that forwards only POST
requests for `/v1/recovery/check-pending` and `/v1/recovery/ack` to a loopback
port. `collie-pack-headless recovery configure` sets it, and `recovery
configure off` with a daemon restart removes it. The desktop app no longer
offers this setup for new phones.

Legacy MollySocket is a separate per-enrollment choice. It sends plaintext
wakes without message text and requires manual endpoint changes.

While locked, the v1 receiver and v2 update path drop encrypted wakes and
catch up on unlock. Seal endpoint changes outside the passphrase store and
resume on unlock. A “may have messages” notice requires successful decryption.
Making push keys readable while locked requires separate key-storage and
contract review.

Collie IM owns the relay link and automatic Signal WebSocket fallback.
It applies a two-minute urgent-message miss rule, checks the path every
60 seconds and switches to WebSocket with a warning after two failures.
**Test my push**
sends an endpoint update at a fresh epoch and waits for `subscription_updated`. A missing confirmation
cannot identify which hop failed. Show the check as unavailable for unkeyed
servers. A dedicated control ping returning a test push remains planned.

### Endpoint updates over Signal

Keyed v2–v4 enrollments support authenticated changes.
The [v2 contract](https://github.com/0cwa/colliesocket/tree/main/contracts/encrypted-push/v2)
owns control framing, authentication, event negotiation, epoch and retry rules.
The [v3 contract](https://github.com/0cwa/colliesocket/tree/main/contracts/encrypted-push/v3)
adds explicitly negotiated import intent and event identity. Preserve the
compatibility rules for existing v1/v2 enrollments. Adding v3 fields to an older
protocol does not upgrade it. Server migration and enrollment steps belong in
the [Socket operator guide](https://github.com/0cwa/colliesocket/blob/main/docs/encrypted-push-v2.md).

The phone sends the endpoint update to its own Signal account. Only CollieSocket's
per-device copy contains the authenticated control blob. Other linked devices
receive a normal sync message. This needs no public enrollment port. The server
commits an accepted update before acknowledging Signal. Only the matching
encrypted confirmation received through the new subscription completes the
phone's pending update.

Consider a push mailbox carrying the same blob only if testing shows a
locked-phone delivery gap.

## Encrypted backups

**Experimental.** Barkup stores V2 archives exclusively. `backup/v1` identifies
the service protocol. Collie IM creates
encrypted snapshots from phone history and available attachments. It reuses
matching media already on the server and resumes interrupted uploads.
CollieSocket credentials play no role in backups. The phone client requires
HTTPS. The local-only code works on the computer itself. [Phone mode](../desktop/README.md#back-up-a-phone) adds private HTTPS on TCP 18083 for one trusted account.

### Phone backups in Collie IM TrailBlazer Beta

- Choose **Back up to my computer** on the primary phone and scan Pack's
  one-time QR. Verify the paired computer on LAN or optional private
  Tailscale without manual URL, certificate or token entry. Public backup access is off by default. With explicit consent, try the
  configured push hostname only after private routes fail to connect. Carry
  pinned Barkup TLS inside a binary WebSocket at `/.well-known/collie-barkup/v1`.
  Whistle forwards opaque bytes to an authenticated loopback listener on
  18084. Keep push and backup credentials separate. Changing or removing
  the public origin cancels consent. Keep the recovery key on the phone and
  prompt the user to save a separate copy.
- Keep one due backup per destination. Support overnight windows, charging
  only and running after local backups. Local work takes priority. Pause
  uploads between chunks and release resources. An offline destination
  must never delay local work.
- Default to unmetered connections. For a VPN marked metered, allow an
  explicit exception only over verified unmetered Wi-Fi. Keep traffic on
  the VPN and pause on cellular or uncertain routes under this exception.
  Recheck network, time and charging changes and local backup completion.
  Resume the same archive when eligible.
- Show the computer, verified route, activity or wait reason, missing media
  and last successful backup. Show no percentage while checking files.
  Count each selected encrypted media file once. Split bytes into already
  present, newly confirmed and remaining. Show incremental progress separately.
  Reconcile server offsets after retries. Update success only after snapshot
  confirmation.

## Hosting

### Push routes

Apply the configured destination policy to every route.

| Route | Exposure and TLS |
| --- | --- |
| Public ntfy | Disclose visible metadata during setup. Nothing exposed at home. |
| Desktop tuns.sh | Pack runs SSH. TLS ends at tuns.sh. |
| [Self-hosted sish](../hosted/README.md#use-your-own-ssh-relay) | The user service forwards SNI. TLS ends at the provider machine. |
| Cloudflare Tunnel | Pack runs bundled `cloudflared` with the user's token. Disclose TLS termination at Cloudflare. |
| Tailscale Funnel | Users run `tailscale funnel` outside the sandbox. TLS ends on their computer. |
| Own HTTPS URL | Existing server, LAN, port forwarding or tunnel. |

[Desktop public routes](../desktop/README.md#collie-whistle--public-access)
target token-guarded Whistle on `127.0.0.1:18081`. KDE stays on loopback
port 18080. Enforce the public origin and `up=1` unless the operator allows
external destinations. Reject name collisions. Preserve hostname and enrollment
on reconnect. Never silently change where TLS ends.

### Desktop

The [desktop guide](../desktop/README.md) covers setup, lifecycle and packaging.
Flatpak comes first. Overview separates phone notifications, KDE notifications,
backups and background services. The supervisor survives window closure,
owns the KDE tray icon that reopens the window and supports login startup via
the Background portal. Pack can switch KDE's displayed provider to local
Whistle in one explicit action with a saved restore point. It ships no D-Bus
distributor. A contentless “new Signal activity” notice defaults to off.

Overview offers Collie Barkup as a desktop sidecar, off by default. Local
HTTP stays on `127.0.0.1:18082` in both modes. Pack shows the path to its private backup folder and keeps
archive data and pairing state under separate directories in its own data
area. If those folders are missing or no longer private at startup or after a
crash, Pack waits and retries without recreating them or changing access.
Disabling the sidecar cancels retries, stops the listener and retains those files. The
local code and phone QR are separate, single-use offers valid for ten minutes.
**Also back up this phone** in Accounts & devices sends a phone offer to one
active encrypted v4 phone through CollieSocket's `backup offer` command
(`backup-offer/v1`). The supervisor passes Barkup's exact line through a pipe and
compares CollieSocket's number with its own. The window gets the number and its
expiry time, never the offer. Turning on phone access always needs the owner's
answer, and access from away never changes. Pack reports neither delivery nor
success, because no service can tell it: the owner checks the phone.
Native package builds target Linux x86-64 AppImage, macOS Apple silicon and Intel DMGs and Windows x86-64 NSIS. Releases carry them beside the Flatpak with shared checksums. The Mac and Windows packages have no developer signature. KDE push integration is Linux-specific.

Approved signed desktop releases update the [Flatpak repository on GitHub Pages](../desktop/publish/README.md).

### Other hosts

- [Headless Compose](../compose/README.md#optional-collie-barkup) targets
  ARM64 Raspberry Pi and AMD64 with Docker or Podman, optional Whistle or
  ntfy and optional exposure profiles. Keep HTTP administration on loopback.
  Remote access requires a TLS proxy or secure tunnel plus the session token.
  Barkup uses loopback, a separate network from Whistle and its own volume
  for archives and device state. Only an opt-in override gives it the host
  network, adding private HTTPS phone backups on TCP 18083.
- The [hosted Linux guide](../hosted/README.md) covers persistent unprivileged
  user services, DNS, TLS, proxy and subscriber authentication. No Docker,
  phone VPN, root for application installation or always-on local computer
  is required. [Optional Barkup](../hosted/README.md#optional-collie-barkup)
  has private storage and loopback pairing.
- Pack for Android hosts independent sidecars on a spare phone without root
  or Docker. The foreground supervisor uses a private local socket for
  administration and exposes no HTTP admin server. Its screens are native, and
  its build takes the wording, colors, fonts and icon from `desktop/ui`. Put
  text both apps show in `desktop/ui/shared.js`.
- Both Pack apps read translations from `desktop/ui/i18n`, where the English
  text is the key. Wrap new text in `t('…')` (page script) or `tr("…")`
  (Android), then run `node desktop/test/translations.mjs --write`. Messages
  from the Rust services are still in English.

## Acceptance requirements

Start with fake-provider tests, injected phone pushes and a fake Signal
WebSocket compiled out of release builds. Test real ntfy and a second
independent distributor for binary fidelity, latency and recovery against
predefined targets. Use a real account last, numberless if possible.
Provider readiness and HTTP success alone cannot establish phone delivery.

### Outstanding checks

- Live linked-device pairing, Signal wakes, per-receiver revocation, public
  and hosted delivery, tunnel reconnect and background WebSocket recovery.
  Test desktop tuns.sh with TLS ending there and self-hosted sish with SNI
  passthrough separately.
- Physical phone Doze, battery, lock, process death and hour-scale recovery.
  Collie Fetch still needs Pack QR setup, real-phone acceptance and public
  and F-Droid releases. Run a multi-hour spare-phone hosting test.
- Downstream account isolation, backup and SQLCipher process-kill recovery,
  and restoring messages and an older attachment to a fresh phone using the
  saved key without the original phone.
- Full ARM64 Compose and wrapper runs.

## Future work and exclusions

- Parallel wake senders: a second CollieSocket as its own linked device.
- Remote pause, quiet hours and revoke, as control messages.
- Path switching, iroh and third-party failover belong to Collie Fetch, the
  separate planned Android distributor.

Exclude P2P push meshes, an embedded distributor in Collie IM and outbound
Signal messages from CollieSocket.
