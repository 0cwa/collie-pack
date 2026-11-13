# Collie Pack desktop (Linux/KDE)

A small Tauri window plus a background supervisor, shipped as a Flatpak (`dev.collie.Pack`). It runs Collie Whistle (the push
provider) and CollieSocket as sidecars, and points KUnifiedPush at the provider so KDE apps get UnifiedPush with no manual setup.

**This version is the local path only.** It delivers pushes to apps on the same computer. Reaching a phone from outside
the home network (the SSH tunnel driver, public ntfy, Cloudflare) is the next change and is not here yet.
See [the spec](../docs/SPEC.md) and [the proofs behind this design](../docs/DESKTOP-PROOFS.md).

## How it works

| Piece | What it does |
| --- | --- |
| `collie-pack daemon` (the supervisor) | No window, no GTK. Starts Collie Whistle on `127.0.0.1:18080` and restarts it (1 s, doubling to 30 s) if it exits. Starts CollieSocket once an enrollment has been imported, and again after a login. One per user (lock file in `$XDG_RUNTIME_DIR/app/dev.collie.Pack/`), answering the window over a Unix socket in the same place. |
| `collie-pack` (the window) | One window, plain HTML. A client of the supervisor: it never owns a sidecar, so closing it stops nothing. Shows status, sets up KUnifiedPush, imports an enrollment file. |
| Starting the supervisor | The window asks the Flatpak portal (`Spawn`) for a second instance of the app running `daemon`, so it is not a child of the window. Outside a Flatpak it re-runs itself as a detached session leader. |
| Start at login | On first run the window calls the Background portal `RequestBackground` with `autostart`. The desktop shows its own prompt; the portal writes the autostart entry. A button asks again. |
| KUnifiedPush | D-Bus `org.kde.kunifiedpush.Management` on `org.unifiedpush.Distributor.kde`: `pushProviderId` and `pushProviderConfiguration` are read first; `setPushProvider("Ntfy", {Url: "http://127.0.0.1:18080"})` is called only for an unset provider or after the user confirmed replacing another one (KDE's default server counts as another one). Declining writes nothing. If KUnifiedPush is not running the window says so; it cannot start it from the sandbox, and updates itself when the service appears. |
| Enrollment import | File chooser portal, then a private copy (mode 0600, at most 8 KiB) in `incoming/`, then CollieSocket's own `colliesocket -c <config> enrollment import --file <copy>`. The copy is deleted afterwards, also on failure, and leftovers are removed when the supervisor starts. |

CollieSocket's config is written once to `~/.var/app/dev.collie.Pack/data/collie-pack/colliesocket/config.toml`
(webserver off, readiness on `127.0.0.1:18021`, any HTTPS endpoint allowed) and then left alone: edit it to change ports or endpoints.
Logs are in `.../collie-pack/logs/`.

### Flatpak permissions

`--share=network` (the sidecars listen on loopback, which the host's KUnifiedPush must reach, and CollieSocket talks to Signal),
`--talk-name=org.unifiedpush.Distributor.kde`, and for the window `--share=ipc --socket=wayland --socket=fallback-x11 --device=dri`.
No `--filesystem`.

## Layout

- `core/` (`pack-core`): everything without a window: sidecar supervision, the socket protocol, KUnifiedPush client, portal calls, enrollment import. Unit and integration tests.
- `app/`: the Tauri crate (`collie-pack` binary) and `ui/`: `index.html`, `style.css`, `app.js`, no framework, no telemetry.
- `flatpak/`: manifest (GNOME 49 runtime, because that is what carries WebKitGTK), desktop file, metainfo, icon.
- `test/`: the container recipe and scripts that built and ran the proof (below).

## Build and test

```
cd desktop && cargo test -p pack-core          # needs dbus-daemon for the KUnifiedPush tests
cargo build -p collie-pack                      # needs the WebKitGTK 4.1 and GTK 3 development packages
```

Sidecars are pinned in `test/build-sidecars.sh`: Collie Whistle `e6890310` (merged PR #4, unchanged; this predates
merged PR #6 at `a6a57257`, which adds 35 passing conformance tests and a negative-control regression) and CollieSocket
`f1a729d2e6e93df70f1985354106fce2b18bbb37` (merged PR #20; canonical v3 contract #18). Pack’s bundled integration
proof is merged as PR #12. Collie Whistle is a private repository, so the Flatpak takes
prebuilt binaries instead of building them.

```
agent-heavy -- test/build-sidecars.sh <bin dir> <scratch dir>
agent-heavy -- podman build -t localhost/collie-pack-app-test:1 test/container
agent-heavy -- test/build.sh <scratch dir> <bin dir>      # flatpak-builder in a container -> <scratch>/work/dev.collie.Pack.flatpak
agent-heavy -- test/proof.sh <scratch dir> [<captured Socket ciphertext file>]  # also checks exact provider byte delivery
```

The final candidate's headless proof passed the install, lifecycle, KUnifiedPush, legacy v2 import and keyed v3 import
flows. With the captured body argument, it also sent the exact 4,096-byte v3 wake from Socket's synthetic fake-Signal
run through Whistle to the isolated KDE test app and matched its SHA-256. Separately, Collie IM PR #132 passed three
one-test Sony XQ-DC72 Android 17 user 10 runs through stock ntfy: status confirmation, accepted wake, bit-flipped
ciphertext rejection and exact replay rejection. The phone used host loopback `127.0.0.1:13587` over USB reverse.
These synthetic results do not establish live Signal-account delivery or public phone reachability. No battery
policy was changed. Doze, battery behavior, locked-state, background/hour-scale recovery and ordinary downstream
account isolation were not tested. The Pack product still has no remote phone-reachability setup.

`test/proof.sh` runs in a container with no network, its own session bus, Xvfb and openbox, and a throwaway `HOME`: nothing touches
a real desktop, KUnifiedPush configuration, autostart entries or installed Flatpaks.
