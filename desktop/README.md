# Collie Pack desktop (Linux/KDE)

A small Tauri window plus a background supervisor, shipped as a Flatpak (`dev.collie.Pack`). It runs Collie Whistle (the push
provider) and CollieSocket as sidecars, and points KUnifiedPush at the provider so KDE apps get UnifiedPush with no manual setup.

The local provider reaches this computer only. A phone can opt into public ntfy, use an independently hosted HTTPS ntfy-compatible provider, or use [Reach from anywhere](#reach-from-anywhere) to publish a separate token-guarded provider on this computer; the phone's distributor supplies the endpoint in its enrollment. Pack does not configure the phone. See [the spec](../docs/SPEC.md).

## Connect a phone

1. Install ntfy on the phone and select it as the UnifiedPush distributor. To use public ntfy, select its default server, `https://ntfy.sh`. Alternatively configure a reachable HTTPS provider you trust.
2. In Collie IM, open Settings, Notifications, Configure UnifiedPush, and scan the QR code in Pack's Connect a phone section (or open the `mollysocket://link` shown under it on the phone). The code carries the public half of this Pack's own VAPID key, which Collie IM uses to recognize this relay. Then choose Export enrollment file, and transfer the file privately to the computer. It contains credentials and endpoint keys; do not paste it into chats, URLs or logs.
3. Read and accept the provider disclosure in Pack, then import the file. Delete the original and transferred copies when no longer needed. Pack attempts to delete its temporary import copy; if cleanup fails, a private copy may remain in the `incoming/` directory under Pack’s data directory. Leave the computer and its internet connection running for CollieSocket to receive Signal events; closing the window is fine. The local provider is not used for this phone route.

Public ntfy is optional. Its operator can see the phone's and sender's IP addresses, connection and notification timing, and topic; with an encrypted Collie enrollment, the push payload is encrypted, while that metadata remains visible. Choosing another provider changes who can observe that metadata. Pack does not verify the provider selected on the phone, and later endpoint changes are controlled by the phone.

If delivery stops, check that hosting is running, the phone has connectivity and ntfy remains the selected distributor, then use Collie IM's push test. A missing confirmation cannot identify which hop failed. Re-register or export and import a fresh enrollment as needed; follow the phone's enrollment instructions to avoid losing its current keys. Provider acceptance alone does not prove phone delivery. Phone background delivery and public service availability are not established by Pack's local tests.

## Reach from anywhere

Instead of public ntfy, the phone can use a push server on this computer. **Reach from anywhere** in the window starts a second Collie Whistle on `127.0.0.1:18081` that only accepts subscribers holding its token, and carries it to a public HTTPS address. KDE keeps using the first one on `127.0.0.1:18080`, which is never exposed.

| Route | What you need | Where encryption to the phone ends |
|---|---|---|
| tuns.sh | A pico.sh account with pico+ ($2 a month). Add the SSH key Pack shows (`ssh pico.sh`, Manage keys). The address is `https://<user>-<name>.tuns.sh`. | tuns.sh |
| Cloudflare Tunnel | A Cloudflare account and a domain there. Create a tunnel, give it a public hostname with the service `http://127.0.0.1:18081`, and paste its token into Pack. | Cloudflare |
| Tailscale Funnel | Tailscale on this computer. Run `tailscale funnel --bg 18081` once, and enter the `.ts.net` name. | This computer |
| Your own HTTPS address | A server, router or relay that forwards HTTPS to `127.0.0.1:18081`. | Wherever your address terminates HTTPS |

Pack runs the tuns.sh and Cloudflare connections itself (`ssh` with tuns.sh's published host key pinned, or the bundled `cloudflared`) and reconnects them. A name that is already in use makes the tunnel fail; Pack never switches to another address. **Check from outside** confirms that `/v1/health` answers through the address and that an anonymous subscription is refused (HTTP 403).

On the phone, set ntfy's default server to the address and add a user for it: user name `collie`, and the password Pack shows. Then scan the code and export the enrollment as usual, so the enrollment's endpoint uses the address. Pushes stay end-to-end encrypted on every route; the route only decides who can see connection metadata. **Stop using it** stops the second provider and the tunnel and deletes the Cloudflare token; the password and SSH key stay, so choosing a route again keeps the phone's login.

Keep the local KDE loopback provider (`127.0.0.1:18080`) private: it is unauthenticated and HTTP-only. Use **Reach from anywhere** to publish only the token-guarded second provider (`127.0.0.1:18081`), or follow the [hosted guide](../hosted/README.md) for a standalone public server. Each provider's cache is in memory: after a restart, reconnect the distributor and test delivery rather than relying on cached messages. This is separate from choosing public ntfy.

On upgrade, preserve Pack's data directory and the phone's distributor registration; check hosting and test push after restarting. Before uninstalling, use **Restore previous provider** if Pack saved your KDE settings, or change them in KDE System Settings. Stop hosting, disable desktop autostart, switch affected phone apps to another provider, then remove Pack. Pack's data directory contains the linked-device database and logs; remove it only if you intend to discard that state. Delete remaining enrollment copies and unlink the corresponding Signal device when retiring it. Uninstalling Pack does not delete data held by a third-party provider.

## How it works

| Piece | What it does |
| --- | --- |
| `collie-pack daemon` (the supervisor) | No window, no GTK. Starts Collie Whistle on `127.0.0.1:18080` and restarts it (1 s, doubling to 30 s) if it exits. Starts CollieSocket once an enrollment has been imported, and again after a login. One per user (lock file in `$XDG_RUNTIME_DIR/app/dev.collie.Pack/`), answering the window over a Unix socket in the same place. |
| `collie-pack` (the window) | One window, plain HTML. A client of the supervisor: it never owns a sidecar, so closing it stops nothing. Shows status, sets up KUnifiedPush, imports an enrollment file. |
| Starting the supervisor | The window asks the Flatpak portal (`Spawn`) for a second instance of the app running `daemon`, so it is not a child of the window. Outside a Flatpak it re-runs itself as a detached session leader. |
| Start at login | On first run the window calls the Background portal `RequestBackground` with `autostart`. The desktop shows its own prompt; the portal writes the autostart entry. A button asks again. |
| KUnifiedPush | Pack uses `org.kde.kunifiedpush.Management` on D-Bus. It saves the active provider, then sets the local ntfy URL with authentication disabled. Another configured provider requires confirmation. **Restore previous provider** restores the saved selection and any overwritten ntfy settings while KDE still matches Pack’s configuration. Setup from older builds may have no saved setting. In that case, or if settings were changed independently, use KDE System Settings. |
| Relay identity | On its first start the supervisor creates a private VAPID key (`colliesocket/vapid.key`, mode 0600) and points CollieSocket's config at it, adding `vapid_key_file` to an older config unless one sets its own key. An existing key is never replaced, because the phone may already know it. To start over, remove the whole `colliesocket/` directory, so the key and the database go together. The window shows the matching air-gapped `mollysocket://link` as text and as a QR code. |
| Enrollment import | File chooser portal, then a private copy (mode 0600, at most 8 KiB) in `incoming/`, then CollieSocket's own `colliesocket -c <config> enrollment import --file <copy>`. Pack attempts to delete the copy afterwards, including on failure, and retries leftover cleanup when the supervisor starts; either deletion can fail, and the window then says the private copy remains without reporting an accepted import as failed. The selected original is never deleted. |

The KDE restore record is private (mode 0600). It keeps the previous URL
verbatim, so treat it as private if that URL embeds access credentials. When KDE
is still switching providers, Pack keeps the record and reports that the switch
is pending.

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
- `test/`: the container recipe, build scripts and isolated integration checks below.

## Build and test

```
cd desktop && cargo test -p pack-core          # needs dbus-daemon for the KUnifiedPush tests
cargo build -p collie-pack                      # needs the WebKitGTK 4.1 and GTK 3 development packages
```

[`test/build-sidecars.sh`](test/build-sidecars.sh) selects the desktop sidecar
revisions. Collie Whistle is private, so the Flatpak takes prebuilt binaries.
The Flatpak manifest ([`flatpak/dev.collie.Pack.yml`](flatpak/dev.collie.Pack.yml))
also bundles `cloudflared` 2026.10.7, pinned by its release digest.
Hosted builds select their revisions separately in
[`hosted/build-sidecars.sh`](../hosted/build-sidecars.sh).

```
agent-heavy -- test/build-sidecars.sh <bin dir> <fresh scratch dir>
agent-heavy -- podman build -t localhost/collie-pack-app-test:1 test/container
agent-heavy -- test/build.sh <scratch dir> <bin dir>      # flatpak-builder in a container -> <scratch>/work/dev.collie.Pack.flatpak
agent-heavy -- test/proof.sh <scratch dir> [<captured Socket ciphertext file>]  # also checks exact provider byte delivery
```

`test/proof.sh` runs in a container with no network, its own session bus, Xvfb and openbox, and a throwaway `HOME`: nothing touches
a real desktop, KUnifiedPush configuration, autostart entries or installed Flatpaks.

Install or update Pack for your user from a locally built bundle:

```
./install-flatpak.sh <scratch dir>/work/dev.collie.Pack.flatpak
```

The script installs the bundle in place and keeps Pack's user data. The bundle
requires the GNOME 49 runtime from Flathub.

### Local HTTPS protocol proof

`agent-heavy -- test/reachable/proof.sh <pinned-provider-binary> <provider-conformance-dir> <new-scratch-dir>` starts the pinned provider and a test-only TLS proxy on loopback. It requires Python 3, OpenSSL, curl and socat. It checks certificate validation, the provider's recorded JSON, SSE and WebSocket conformance scenarios, and cache loss on provider restart. The directory must not exist; remove it after the test. This does not test Pack's sender, a phone, a real certificate, public ntfy, or an internet-facing deployment. The proxy has no authentication or rate limiting and is not deployment guidance.
