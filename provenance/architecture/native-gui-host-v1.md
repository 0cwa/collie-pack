# Collie Pack native GUI host direction

ChatGPT relocated and adapted this record for **Collie Pack** (formerly
collie-fetch) on 2026-11-11 from
[0cwa/colliesocket, docs/architecture/native-gui-host-v1.md](https://github.com/0cwa/colliesocket/blob/d75308e4669aedc62b5d4b9b855071cd5b918689/docs/architecture/native-gui-host-v1.md)
at source commit `d75308e4669aedc62b5d4b9b855071cd5b918689`.
It records the user's product direction and the repository split. It is not a
native-app implementation or a change to the frozen encrypted-push/v1 contract.

## Framework decision update

The user selected **Tauri 2** on 2026-11-11. The current framework and native
boundary are recorded in [Tauri host decision](tauri-host-v1.md) and
[current product direction](../../handoff/product-direction-v3.json). The initial
Android OS floor for this choice is Android 7 / API 24; actual device, ABI and
WebView acceptance remains unverified. The framework comparison below records
the earlier assessment and is superseded by that explicit choice.

## Product direction

Collie Pack is the planned installable GUI application that can run a
UnifiedPush host on a desktop or an Android phone, including older Android
devices selected for support. The app should support local CollieSocket linking,
deliberate LAN access, and optional access through the user's tunnel.

A normal installation must not require Docker, a Linux VM, root access, or a
separate always-on Linux machine. A headless executable and container can remain
optional hosting and test formats. Container acceptance does not establish
native desktop or Android acceptance.

The product can present one application while keeping the following roles
separate internally. `0cwa/collie-pack` owns the application, platform hosting,
packaging and deployment orchestration. `0cwa/colliesocket` owns the sender,
its service/library API and the shared encrypted-push contract.

## Roles and data flow

| Role | Responsibility | Current position |
| --- | --- | --- |
| CollieSocket sender | Observe its authorized Signal connection and send encrypted wake/test/status events | Implemented as a service candidate; native GUI embedding remains work |
| Push server | Issue push resources, accept encrypted POST bodies, and route or retain them for distributors | New provider work; not implemented by the CollieSocket candidate |
| Distributor | Register local applications and deliver original push bytes over platform IPC | Android and Linux adapters needed, or compatible existing distributors |
| Recipient app and connector | Own receiver keys, decrypt, enforce identity/epoch/replay/expiry/lock rules, and decide effects | Existing Android owner and gates remain relevant |
| Notification presentation | Show the recipient app's approved notification or the host's own service status | Separate from push transport; integrate with the native OS |

UnifiedPush explicitly allows the distributor to act as its push server.
Combining both in one app is therefore compatible with the documented topology.
The provider-to-distributor protocol is implementation-specific: adding a Web
Push receiving endpoint alone does not make a new provider compatible with every
existing distributor. Choose and verify a matching protocol or adapter. [1][2]

The host must forward opaque encrypted bodies to the intended app. General
UnifiedPush delivery must not parse all applications' payloads as Collie events.
Keep provider registration/state and queues separate from CollieSocket's
account-specific enrollment and sender outbox. The current five-minute event
lifetime and other Collie v1 policy limits are not a newly invented policy for
all third-party apps.

A proposed installation may run its provider, local distributor and optional
CollieSocket sender together, or connect to a CollieSocket sender on another
host. An external distributor may connect to this host if their protocols match.
The presence of a shared GUI does not grant its provider access to recipient
decryption keys.

## Three reachability modes

| Mode shown in setup | Intended behavior | Required validation |
| --- | --- | --- |
| On this device | Host provider/distributor locally; optionally embed CollieSocket | Authenticated local IPC/control; if loopback is used, explicit origin allowance plus independent caller/capability checks; no tunnel required for this path |
| On my network | Use a selected reachable LAN host | Authenticated pairing, explicit interface/origin selection, and sender-to-endpoint reachability |
| Through my tunnel | Reach the same host across networks | A compatible tunnel route, stable advertised endpoint, identity verification, and reconnect behavior |

Local linking does not create network reachability. A loopback address identifies
the sender's own host. A remote CollieSocket cannot POST to another device's
127.0.0.1. A private phone behind NAT needs a reachable route, a suitable reverse
tunnel, or a relay when its sender is elsewhere. UnifiedPush describes gateways
that can provide this reachability. [2]

CollieSocket's existing Signal connection and push POSTs are outbound. The new
push provider's receiving endpoint is what needs to be reachable from senders;
there is no reason to expose CollieSocket administration merely to enable push.

The tunnel adapter should accept the user's existing tunnel. No provider,
commercial service, Android VPN, or bundled tunnel daemon is selected here.
Other application servers that cannot route to a private network will still need
a reachable endpoint; selecting LAN-only mode cannot promise delivery from the
public Internet.

Bind locally by default. Enable additional interfaces deliberately. Preserve
send-time address validation, explicit private-origin allowances, disabled
redirects, and protection against DNS rebinding. Do not replace those controls
with a broad private-network exception.

## Pairing and encryption boundary

The user-facing goal is simple local linking, with an optional remote route.
The CollieSocket candidate's initial enrollment authority is a protected local file
or stdin import. It deliberately has no HTTP enrollment route. [3]

A first native host should wrap or reuse that validated import path within an
authenticated local authority. A future GUI pairing flow can use a short-lived
code or QR bootstrap, but needs a separately versioned protocol and review before
implementation. A QR code by itself does not authenticate the channel. Do not
put Signal credentials, receiver auth secrets, or long-lived capability endpoints
in pairing-link query strings, logs, screenshots, or a public discovery page.

Keep management/key establishment separate from ciphertext ingress. If an
optional tunnel terminates TLS at an intermediary, RFC 8291 encryption protects
event contents, but it does not authenticate enrollment or prevent replacement
of receiver keys during an unprotected pairing exchange. Remote management needs
an authenticated end-to-end path to the selected host, independently of that
edge. Adding a tunnel cannot enable plaintext fallback.

Changing advertised endpoints follows a deliberate subscription update and
epoch lifecycle; do not silently rewrite an enrolled URL. Each recipient device
owns its own receiver identity and keys. Multi-device support must not copy an
Android receiver's secrets to a desktop or imply that another Signal linked
device's ciphertext becomes readable. The current account/subscription model
must be reviewed before promising simultaneous independent recipients.

## Portable core and platform hosts

Implementation boundaries for the two repositories:

1. Complete the embeddable service API in CollieSocket. Its structural library
   extraction is already recorded at the source pin below, but `run_cli()` is
   CLI-only. Preserve the sender, registration transactions, retries, migrations
   and redaction checks as the CLI becomes a client of the service API.
2. Give that API explicit configuration, private state access, startup/shutdown,
   cancellation, network-change handling and redacted status events.
   Avoid making process-wide globals or a CLI signal handler the app lifecycle.
3. Build Collie Pack's Tauri host and platform adapters for private storage and
   enrollment authority, TLS trust and native crypto dependencies, IPC, startup,
   and notifications against the separately pinned CollieSocket interface.
4. Add Collie Pack's provider module and one verified matching distributor path.
   Prefer reuse where its actual protocol, license and Android hosting fit are
   established.
   Existing ntfy/KUnifiedPush interoperability is a useful reference, not proof
   that an upstream server can simply be embedded in an Android APK.
5. Make the Collie Pack GUI a client of the host lifecycle, so closing the window
   does not mean stopping a service the user deliberately enabled. Provide a
   clear Stop action and observable paused/offline/reconnecting states.

At the inspected CollieSocket source
`d75308e4669aedc62b5d4b9b855071cd5b918689`, `src/lib.rs` contains the service
modules and a CLI-only `run_cli()` entry point; `src/main.rs` retains the binary
runtime and umask. This is a server prerequisite, not a Collie Pack application
or a restartable embedding API. Its source paths and verification belong to the
CollieSocket repository. [4][18]

At that same source pin, protected file import and state path validation fail
closed on non-Unix platforms. The Cargo dependency graph includes native-tls
and OpenSSL. Windows ACL handling, Android app-private storage, native TLS/crypto
packaging, and lifecycle behavior therefore need platform work and tests. Do not
remove safety checks to make a build succeed. [5][6]

Rust supplies Android targets including ARMv7 and ARM64. Their availability
supports investigating a shared core; it does not establish that this dependency
graph works on a particular API level or CPU. Record the selected NDK, Rust,
minimum API, ABI, native dependencies, and actual device results. [7]

Desktop targets under consideration are Linux, Windows and macOS. Android is a
phone-host target. iOS hosting is not inferred from a general cross-platform
request and has no support claim in this record. A portable hosting GUI also
does not imply a standardized UnifiedPush inter-app distributor API on Windows
or macOS; the documented Android and Linux/D-Bus delivery paths need their own
adapters. [1]

## Older Android compatibility

Tauri 2 is selected with an initial Android 7 / API 24 OS floor. The oldest
actual phone model, WebView version and required ABI remain to be verified.
ARMv7/32-bit support may matter independently of Android version. Android 5/6
are outside this selected baseline.

The following framework comparison preserves the assessment checked on
2026-11-11. It explains the compatibility tradeoffs; it does not reopen the
user's Tauri choice:

| Option | Documented Android floor | Design consequence |
| --- | --- | --- |
| Flutter | API 24 / Android 7 for current supported deployments | A shared GUI is an option if this floor fits the user's devices |
| Tauri 2 | API 24 / Android 7 | Also needs validation against the device's actual WebView |
| Current Qt 6 matrix | API 28 / Android 9 | Useful desktop option; cannot assume it meets older-phone goals |
| New AndroidX releases | Default minSdk 24, with artifact-specific requirements | Native Android also requires a deliberate dependency audit |

These are current documented support floors, not a claim that every historical
release has the same limit. Do not choose an unmaintained toolkit solely to lower
the number without an explicit support and security plan. [8][9][10][11]

Historical alternatives considered before Tauri was selected:

- Supporting Android 5/6 or older would have required evaluating a small native
  Android host/UI with a separately chosen desktop shell. Platform Views could
  avoid a current cross-platform renderer's floor, but all Android/native
  dependencies and real hardware would still need validation.
- Android 7+ also allowed evaluating Flutter. It would still need native
  service, secure-state, IPC and notification adapters.

The active implementation direction is Tauri 2. Any future expansion below its
selected OS floor requires an explicit compatibility decision and new evidence.

## Android availability

An Android host should be a normal app with a deliberately enabled ongoing
service, a visible service-status notification and an explicit stop control.
The service, rather than an open Activity, owns networking and durable state.

Foreground service operation does not promise uninterrupted networking.
Android 6+ Doze can defer CPU and network activity. Newer target versions also
restrict foreground-service starts and some service types; dataSync is not an
unlimited background daemon (Android 15+ targeting adds a six-hour budget per 24 hours while
backgrounded). Choose the service type based on the actual operation and verify
its applicable requirements. [12][13][14]

Test a charging spare-phone host and a carried phone separately. Screen off,
Doze, process death, reboot, Wi-Fi/mobile changes, tunnel loss and explicit user
stop must produce recoverable, truthful states. Do not revive a user-stopped
host by hiding its operation. The tunnel and any long-lived connections also
need battery and memory measurements on the selected old hardware.

Host liveness and the recipient's app-lock policy are different. An opaque
provider may handle ciphertext while the recipient is locked. It must not turn
that into recipient notifications or bypass Collie's current app-lock gate.
The generic ongoing host-service notice must not reveal incoming event content.

## KDE and other desktop integration

On Linux, use the UnifiedPush D-Bus contract and evaluate KUnifiedPush reuse.
KUnifiedPush already provides a distributor and connector, with provider adapters
including ntfy, Gotify, NextPush and Autopush. Compatibility depends on the chosen
provider protocol and pinned implementation, not just using the same name. [15][16]

Use the desktop's existing notification service for UI presentation.
org.freedesktop.Notifications is distinct from org.unifiedpush distributor IPC.
The receiving app decrypts and applies its policy before presenting a message.
Host status notices can use the desktop API without reading other apps' payloads.
KDE's notification daemon must not be replaced to add UnifiedPush support. [17]

Displaying real Signal message content on a desktop requires an appropriately
authorized recipient/client. The current CollieSocket wake/test/status contract
does not supply message previews or Signal decryption keys. Keep that boundary,
including the initial Collie app-lock exclusion, until a separately reviewed
feature adds richer behavior. [3]

## Implementation sequence and acceptance

| Next slice | Evidence required before claiming it works |
| --- | --- |
| Embeddable sender core and native Linux host | Existing conformance and CLI checks remain valid; lifecycle cancellation/restart and protected local control verified |
| Provider and local distributor path | Registration and exact encrypted-byte delivery through a real supported connector; app isolation, expiry, queue bounds and revocation checked |
| Oldest Android target | Install/run on selected API and ABI; close GUI; process death, Doze, lock/unlock and reboot recovery; battery/memory measurements |
| LAN and tunnel modes | Real sender-to-endpoint reachability, authenticated pairing, network changes, endpoint rotation and reconnect behavior |
| KDE integration | Real D-Bus delivery; recipient-approved test/status notification; no payload or lock-policy bypass |
| Windows/macOS hosting | Native builds, private-state/IPC protections, lifecycle and notification adapter evidence on each platform |

For the first integrated demonstration, aim for a native host receiving an
actual encrypted CollieSocket test push and delivering the unchanged bytes to a
real recipient. Then demonstrate it with the GUI closed. A provider 2xx remains
provider acceptance, not proof that the recipient processed or displayed it.

No native GUI, provider, Android-host, KDE, Windows/macOS-host or tunnel acceptance
test was executed as part of this relocation. Prior candidate and library-boundary
evidence remains scoped to CollieSocket's published Linux service source and
synthetic gates. It is not Collie Pack implementation evidence. [18]

## Versioning, migration and ownership

The following pins remain commits in `0cwa/colliesocket`, not this repository:

C0 remains 0bb7a6c1e1cc66c83b366117e0ceb9b9934aeb8f.
H0 remains a58a46e278efdb89f9e6fd46d6b9556189a636eb.
C1 remains 172ab2f378c9bd5a6d2fa9df94c3506414320339.
M1 remains 84f43137358a93a8d973a594514443c54da3f76f.

The frozen v1 runtime remains the existing service deployment profile. Native
host and pairing interfaces will need separately versioned profiles, explicit
compatibility notes and their own acceptance evidence. A new native runtime
does not by itself require changing the encrypted payload format. Changed
accepted event/enrollment behavior does require a new appropriate contract
version; do not silently reinterpret v1.

This record changes repository ownership and product documentation, not
implementation or database state. No migration or rollback action is required
for this relocation.
Retain the existing binary-plus-backup rollback procedure for the current server.
Future GUI imports must use validated migration and fresh enrollment behavior,
not copy stale databases/keys between devices and assume they are portable.

CollieSocket retains its sender implementation, service/library API, server
verification and shared-contract ownership. Collie Pack owns the Tauri app,
platform hosting, provider/distributor integration, packaging and deployment
orchestration, and the combined acceptance view for its supported modes.
Server source and contract inputs remain explicit cross-repository pins.

Existing Collie IM Android receiver code and engineering patches remain with
their current owner. Collie Pack's Android hosting adapter is separate work; a
repository split does not change that receiver, force its pins or satisfy its
device/lock gates. Deployment and combined-test reporting continue in Collie
Pack, including the native/local/tunnel acceptance requirements above.

Container build completion is optional packaging evidence for this product
direction, not the next native-product milestone. Existing C0/H0 remain valid
inputs for encryption/receiver work; READY never meant native product acceptance.

Open decisions: oldest supported device/WebView/ABI within the selected Android
baseline; preferred desktop support order; existing tunnel's actual protocol and
trust boundary; provider/distributor protocol and reuse choice. Continue
CollieSocket's service API and Collie Pack's host/reuse assessment while these
are resolved. The current routing and product decisions are in
[product-direction v3](../../handoff/product-direction-v3.json).

## Sources

Primary specifications, official platform documentation, and inspected source.
External platform matrices are snapshots checked on 2026-11-11 and should be
rechecked when dependencies are pinned.

1. [UnifiedPush developer introduction](https://unifiedpush.org/developers/intro/)
2. [UnifiedPush definitions, including combined distributor/server and gateways](https://unifiedpush.org/developers/spec/definitions/)
3. [Frozen CollieSocket protocol](https://github.com/0cwa/colliesocket/blob/0bb7a6c1e1cc66c83b366117e0ceb9b9934aeb8f/contracts/encrypted-push/v1/protocol.md)
4. [Pinned CollieSocket startup](https://github.com/0cwa/colliesocket/blob/d75308e4669aedc62b5d4b9b855071cd5b918689/src/main.rs) and [library boundary](https://github.com/0cwa/colliesocket/blob/d75308e4669aedc62b5d4b9b855071cd5b918689/src/lib.rs)
5. [Pinned CollieSocket protected imports](https://github.com/0cwa/colliesocket/blob/d75308e4669aedc62b5d4b9b855071cd5b918689/src/enrollment.rs) and [state protection](https://github.com/0cwa/colliesocket/blob/d75308e4669aedc62b5d4b9b855071cd5b918689/src/push_store.rs)
6. [Pinned CollieSocket dependencies](https://github.com/0cwa/colliesocket/blob/d75308e4669aedc62b5d4b9b855071cd5b918689/Cargo.toml) and [Cargo lockfile](https://github.com/0cwa/colliesocket/blob/d75308e4669aedc62b5d4b9b855071cd5b918689/Cargo.lock)
7. [Rust Android targets and NDK policy](https://doc.rust-lang.org/rustc/platform-support/android.html)
8. [Flutter supported platforms](https://docs.flutter.dev/reference/supported-platforms)
9. [Tauri Android distribution and minimum SDK](https://v2.tauri.app/distribute/google-play/)
10. [Qt supported platforms](https://doc.qt.io/qt-6/supported-platforms.html)
11. [AndroidX minimum SDK policy](https://developer.android.com/jetpack/androidx/versions)
12. [Android foreground services](https://developer.android.com/develop/background-work/services/fgs)
13. [Android Doze and App Standby](https://developer.android.com/training/monitoring-device-state/doze-standby)
14. [Android foreground-service timeouts](https://developer.android.com/develop/background-work/services/fgs/timeout)
15. [UnifiedPush D-Bus specification](https://unifiedpush.org/developers/spec/dbus/)
16. [KUnifiedPush upstream](https://github.com/KDE/kunifiedpush)
17. [Desktop notification service](https://specifications.freedesktop.org/notification/latest/basic-design.html)
18. [Pinned CollieSocket library-boundary validation](https://github.com/0cwa/colliesocket/blob/d75308e4669aedc62b5d4b9b855071cd5b918689/evidence/library-boundary-v1/results.json)
