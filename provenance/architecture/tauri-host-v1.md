# Collie Pack Tauri 2 host decision

ChatGPT relocated and adapted this record for **Collie Pack** (formerly
collie-fetch) on 2026-11-11 from
[0cwa/colliesocket, docs/architecture/tauri-host-v1.md](https://github.com/0cwa/colliesocket/blob/d75308e4669aedc62b5d4b9b855071cd5b918689/docs/architecture/tauri-host-v1.md)
at source commit `d75308e4669aedc62b5d4b9b855071cd5b918689`.
Tauri 2 is the user-selected GUI framework. The earlier comparison of Flutter,
Qt and separate native GUIs is superseded. This record does not claim that a
Tauri app or new provider/distributor has been implemented.

## Selected architecture

The planned Collie Pack app uses Tauri for the desktop/mobile window and bundled
GUI. Rust owns the service logic, durable state, payload encryption and network
policy. A narrow native command boundary connects the GUI to the host. Android
service/IPC integration remains a native platform adapter.

`0cwa/collie-pack` owns the app, platform hosting, provider/distributor integration,
packaging and deployment orchestration. `0cwa/colliesocket` owns its sender,
service/library API and shared encrypted-push contract. Collie Pack consumes
explicitly pinned CollieSocket inputs rather than duplicating its server source.

The product keeps the previously selected same-device, LAN and optional-tunnel
modes. Containers remain optional headless packaging. No tunnel provider,
desktop-only requirement or mandatory remote server is introduced.

Tauri supports a Rust library entry point for the app, with a desktop binary
calling it and a mobile entry-point annotation for mobile builds. The service
library in CollieSocket stays independent of Tauri so CLI/server verification
does not inherit WebKitGTK, a WebView or frontend dependencies. [1]

## Version and Android baseline

The initial framework baseline is Tauri 2. The following v2 release inputs were
inspected in official source, rather than taking an unconstrained latest tag:

| Component | Reviewed scaffold pin |
| --- | --- |
| tauri | 2.12.5 |
| tauri-build | 2.7.4 |
| tauri-cli | 2.12.4 |
| Upstream release source | 993038c49185307dfc895ab7657d77ca0d5ed7c7 |
| Rust declared by that source | 1.90 |

These are reviewed inputs for the forthcoming GUI scaffold, not dependencies
already added to Collie Pack or a resolved GUI lockfile. Recheck applicable
upstream fixes when creating the actual app dependency graph. [2]

The selected Tauri path has an initial Android OS floor of Android 7 / API 24.
Set minSdkVersion explicitly in the eventual app configuration. Android 5/6 are
outside this selected baseline. Device support still requires installation and
runtime verification, including the required ARMv7 or ARM64 build. [3]

Tauri uses the selected system Android WebView, so API level alone does not
establish frontend compatibility. Record the WebView provider/version with each
old-device acceptance result. Keep the initial frontend small and avoid relying
on an untested modern browser feature set. [4]

## What the Rust UnifiedPush library provides

The official unifiedpush-rs project publishes the unifiedpush crate. The
inspected 0.1.0 release is a Linux/D-Bus recipient connector: it registers with
a distributor, obtains endpoint/key material, and receives/decrypts messages.
The official implementations list places it under Linux. It is not a push
server or an Android distributor. [5][6]

Use this library for the role it implements. A Linux recipient adapter can sit
inside the Rust side of Tauri. It must be target-specific, rather than an
unconditional Android/Windows/macOS dependency. A general push provider, local
distributor and their matching transport remain separate implementation work.

The existing [colliesocket-push crate in the pinned server source](https://github.com/0cwa/colliesocket/tree/d75308e4669aedc62b5d4b9b855071cd5b918689/crates/colliesocket-push)
is a different reusable component: it
supplies the sender's reviewed RFC 8291 encryption using web-push-native 0.5.0.
Selecting Tauri does not require rewriting that encryption in JavaScript or
changing its frozen dependency pin. The inspected unifiedpush 0.1.0 manifest
uses web-push-native 0.4.0; do not treat its decoder as the sender's already
verified dependency graph. [7]

Before integrating the Linux recipient connector:

- Accept authenticated Decrypted messages for Collie v1; reject Raw messages
  instead of interpreting them as plaintext legacy events.
- Implement a reviewed private storage adapter. The example preferences backend
  explicitly stores receiver keys unencrypted in the user's home directory.
- Enforce the receiver's lock/replay/epoch/expiry rules in native code. The crate
  decrypts before invoking EventSink; a JavaScript callback is not a lock gate.
  The frozen Android policy permits connector decryption before the application
  gate, but excludes application effects and replay/clock mutation while locked.
  Any stricter desktop key-access policy needs a separately reviewed native
  storage/connector boundary.
- Do not copy examples that print endpoint URLs, auth secrets or message bodies.
  Send only purpose-built redacted operational status to the generic GUI.

These are source-review findings and integration requirements, not a claim that
the connector has passed Collie interoperability or lock acceptance. [6][7][8]

## Native command and service boundary

The Tauri GUI should communicate through small commands with typed results.
Its initial read-only status command must not open/migrate a database or start a
network listener merely to render a screen. Never expose the existing CLI
parser, arbitrary shell execution, unrestricted paths/URLs, credentials or a
raw configuration dump as frontend commands.

Application commands registered with invoke_handler are broadly available to
app windows by default. Use AppManifest::commands to generate explicit
permissions, and grant only the needed commands to the local main window.
Use bundled assets, an explicit content security policy, no remote command
capability and no unnecessary shell/filesystem/HTTP plugins. [9]

The engine must expose explicit construction, start, stop/cancellation, bounded
status events and durable recovery. It must not own the process's global logger,
environment, signal handling or process exit in the embeddable path.

On Android, the native service owns the engine lifetime. Tauri mobile startup
and a spawned Rust task do not establish background hosting. The platform
adapter must handle user-visible service status, user stop, process death,
reboot and network changes. Keep blocking work off Android's main thread.
This is Collie Pack Android-host implementation work. Existing Collie IM Android
receiver code and engineering patches remain with their current owner; this
hosting adapter does not replace their receiver/lock acceptance. [10]

## Existing CollieSocket library prerequisite

At CollieSocket source commit
`d75308e4669aedc62b5d4b9b855071cd5b918689`,
[src/lib.rs](https://github.com/0cwa/colliesocket/blob/d75308e4669aedc62b5d4b9b855071cd5b918689/src/lib.rs)
contains the existing private module declarations, and
[src/main.rs](https://github.com/0cwa/colliesocket/blob/d75308e4669aedc62b5d4b9b855071cd5b918689/src/main.rs)
calls `mollysocket::run_cli()`. The library name remains `mollysocket`, preserving
existing log namespaces. That extraction did not change CollieSocket's
[Cargo dependencies](https://github.com/0cwa/colliesocket/blob/d75308e4669aedc62b5d4b9b855071cd5b918689/Cargo.toml)
or [lockfile](https://github.com/0cwa/colliesocket/blob/d75308e4669aedc62b5d4b9b855071cd5b918689/Cargo.lock).
These are server-repository paths, not Collie Pack implementation files.

run_cli() is explicitly a CLI-only compatibility entry point. It still parses
process arguments, initializes global configuration/logging and may exit the
process. The executable retains the Tokio runtime and restrictive Unix umask.
Do not call run_cli() from a Tauri command.

That server change establishes a library boundary while preserving the service.
It does not provide the restartable host API, a Collie Pack GUI, an embedded
provider/distributor, or an Android background service. The source-bound
[validation record](https://github.com/0cwa/colliesocket/blob/d75308e4669aedc62b5d4b9b855071cd5b918689/evidence/library-boundary-v1/results.json)
and [test log](https://github.com/0cwa/colliesocket/blob/d75308e4669aedc62b5d4b9b855071cd5b918689/evidence/library-boundary-v1/unit-tests.log)
remain CollieSocket evidence.

The next CollieSocket source slice is to replace the embedding path's
process-wide configuration and exits with explicit host configuration and typed
errors, then add lifecycle cancellation and redacted status. Its CLI remains a
client of that service API. Collie Pack can then bind its Tauri start/stop
commands to the reviewed API, with separate app and platform acceptance.

## Acceptance and change control

CollieSocket's regression suite must continue to pass through its library-backed
CLI. The existing structural-change results are in the pinned server validation
record above. Future server API changes need new server unit/build/CLI evidence;
they do not establish Collie Pack native-app acceptance.

Tauri native window/build, Android API 24/WebView/ABI, Linux D-Bus connector,
provider/distributor, KDE presentation and tunnel acceptance remain NOT RUN.
A passing headless library/CLI build does not establish any of those gates.

CollieSocket C0 (`0bb7a6c1e1cc66c83b366117e0ceb9b9934aeb8f`), H0
(`a58a46e278efdb89f9e6fd46d6b9556189a636eb`) and the encrypted-push/v1 files are
unchanged. New host and pairing interfaces still require their own versioned
acceptance; this UI framework
choice does not alter enrollment trust, wire format, downgrade prevention,
receiver lock policy or another owner's pins. No database migration is introduced
by the module extraction.

The current decision record is
[product-direction v3](../../handoff/product-direction-v3.json). Historical
product-direction JSONs are preserved byte-for-byte under
`provenance/colliesocket`; their bare source/evidence paths refer to their
original CollieSocket repository context. This relocation changes documentation
and ownership routing; it does not implement or validate a native app.

## Sources

1. [Tauri project structure](https://v2.tauri.app/start/project-structure/)
2. [Tauri v2.12.5 release](https://github.com/tauri-apps/tauri/releases/tag/tauri-v2.12.5), [workspace](https://github.com/tauri-apps/tauri/blob/993038c49185307dfc895ab7657d77ca0d5ed7c7/Cargo.toml), [tauri-build](https://github.com/tauri-apps/tauri/blob/993038c49185307dfc895ab7657d77ca0d5ed7c7/crates/tauri-build/Cargo.toml), [CLI](https://github.com/tauri-apps/tauri/blob/993038c49185307dfc895ab7657d77ca0d5ed7c7/crates/tauri-cli/Cargo.toml)
3. [Tauri Android minimum](https://v2.tauri.app/distribute/google-play/)
4. [Tauri WebView versions](https://v2.tauri.app/reference/webview-versions/)
5. [UnifiedPush implementations](https://unifiedpush.org/developers/implementations/)
6. [unifiedpush 0.1.0 API](https://docs.rs/unifiedpush/0.1.0/unifiedpush/)
7. [unifiedpush 0.1.0 manifest and source](https://docs.rs/crate/unifiedpush/0.1.0/source/)
8. [Preferences storage documentation](https://docs.rs/unifiedpush_storage_preferences/0.1.0/unifiedpush_storage_preferences/)
9. [Tauri command capabilities](https://v2.tauri.app/security/capabilities/) and [CSP](https://v2.tauri.app/security/csp/)
10. [Tauri mobile plugins](https://v2.tauri.app/develop/plugins/develop-mobile/)

