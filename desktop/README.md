# Collie Pack desktop

A small Tauri window plus a background supervisor, shipped as a Flatpak (`im.collie.Pack`). Pack runs CollieSocket for the phone and can also run Collie Whistle as a push server and Collie Barkup for local encrypted backups. Normal desktop installs need no Docker, root, phone VPN or always-on Linux box. See [the spec](../docs/SPEC.md).

## Overview

Follow the path from Signal through CollieSocket and a push server to the phone. Start with **CollieSocket → Add account** or **Guided phone setup**. Manage existing devices under **Accounts & devices**. Pause or enable CollieSocket without stopping either provider. Pack shows the receiver mode and enrolled endpoint origin when the sidecar supports enrollment introspection. Older sidecar pins show **Mode unverified**. Pack reports a mismatch when an active device's origin differs from the public URL. Local readiness and provider acceptance leave phone delivery unverified.

## Link Collie on the same phone

In **Accounts & devices**, choose **Link Collie on the same phone**. On the
same private network, scan Pack’s temporary QR from **Link to existing device
→ Show QR on computer** in Collie IM. Compare the eight characters on both
screens. If they match, scan the new QR in Molly or Signal under **Linked
devices**, then return to Collie. Only use a computer you trust.

To pair notifications without a camera, choose **Copy pairing offer** while
the notification QR is visible. Paste into Collie’s UnifiedPush setup and
clear clipboard history. The offer changes when the QR changes.

## Back up a phone

In **Overview → Collie Barkup (Experimental)**, choose **Enable phone backups**, then
**Pair a phone**. If the server is already running for local apps only, stop
it first. Stopping keeps your backups. Use one trusted account per Pack
backup folder. Every paired device can read encrypted snapshots and prune
media in that folder.

In Collie IM TrailBlazer Beta, open Barkup under backup settings, scan the
QR and confirm. Save your recovery key separately. To restore on a replacement
phone, create a fresh code on the same computer, choose **Restore from
computer** during setup and use your saved key. A code is usable once for
ten minutes. Hiding the QR clears the display without invalidating the code.

If the phone is already connected for notifications, you can skip the QR code.
In **Accounts & devices**, choose **Also back up this phone**. Pack asks before it
turns on phone backups, and leaves access from away as it is. Unlock Collie, open the
notification on the phone and enter the six-digit number that Pack shows. Pack
cannot see whether the request arrived or worked, so check that Collie on the phone
says that it is connected. If nothing appears, try again or scan the QR code. The button appears only for phones with an active encrypted v4
connection, and older versions of Collie do not support it.

Phone mode adds HTTPS on TCP 18083 on private IPv4 interfaces, including
virtual adapters and Tailscale. Only allow the port on trusted networks.
The QR identifies the specific computer and lists up to eight reachable
addresses. Enable Tailscale on the computer before pairing to include its
address. Pair again if all addresses change. No Funnel, public tunnel or
manual certificate setup is needed. Keep the private Barkup state folder
with the archive data when moving computers.

For access away from home, configure public push access and enable **Allow
backups away from home**. Scan a fresh phone QR to include that hostname.
The phone tries private addresses first. Your proxy must allow WebSocket
upgrades at `/.well-known/collie-barkup/v1`. The tunnel can see timing and
traffic volume. An inner TLS connection verifies the paired computer and
protects backup credentials. Leave port 18084 on loopback. Changing or
removing the public hostname turns off remote backup access.

**Start for local apps only** keeps HTTP on loopback port 18082 and enables
no phone listener. Existing local-only installs stay local-only.

## Headless CLI and web UI

Build the standalone Linux CLI without Tauri, GTK, KUnifiedPush D-Bus code, or Flatpak portal code:

```sh
cargo build --locked --release -p pack-core --no-default-features --features headless --bin collie-pack-headless
```

`collie-pack-headless` is not bundled in the Flatpak. Place the pinned `colliesocket`, `collie-whistle`, and (for backups or Cloudflare Tunnel) `collie-barkup` and `cloudflared` executables beside the CLI or set `COLLIE_PACK_BIN_DIR`. The CLI uses the same per-user data and supervisor as the desktop app:

```sh
collie-pack-headless status --json
collie-pack-headless logs-path
collie-pack-headless logs colliesocket --lines 100
collie-pack-headless link-qr
collie-pack-headless devices
collie-pack-headless pair start --host-label "Home Pack" --ttl 300
collie-pack-headless pair start --host-label "Home Pack" --json
collie-pack-headless pair start --intent add-receiver --account-id <uuid>
collie-pack-headless devices revoke --receiver-id <uuid>
collie-pack-headless pair status <session_id>
collie-pack-headless pair submit --file /private/path/sealed-request.json
collie-pack-headless pair submit --stdin < /private/path/sealed-request.json
collie-pack-headless pair cancel <session_id>
collie-pack-headless enroll /private/path/enrollment.json
collie-pack-headless route show
collie-pack-headless route check
collie-pack-headless route ssh-key
collie-pack-headless route login
collie-pack-headless relay pause
collie-pack-headless relay resume
collie-pack-headless local-server on
collie-pack-headless molly
collie-pack-headless molly connect --origin https://push.example.org
collie-pack-headless molly off
collie-pack-headless molly on
```

`route ssh-key` prints Pack's public SSH key for tuns.sh. `route login` prints
the public push server's username and password, which are private. `relay pause`
stops CollieSocket and leaves push servers running. `local-server on|off` is the
window's local KDE push server switch. For Molly, scan `link-qr` in Molly's
UnifiedPush settings, then run `molly connect` and enter its `connection add`
line at the hidden prompt, or pipe it in with `--stdin`; see
[Molly as the primary phone](#molly-as-the-primary-phone). `logs` prints the end
of one log: `supervisor`, `colliesocket`, `whistle_local`, `whistle_public`,
`connector` or `backup`. Logs can name accounts and servers.

`pair start` prints the text to paste into Collie IM, draws its QR code to fit
the terminal (set `COLUMNS` where the width cannot be read) and waits for
pairing to finish, expire or be cancelled. Ctrl-C cancels the active session.
By default, Collie IM sends the sealed request through Signal: Pack runs CollieSocket's `pairing listen-signal`,
opens no inbound port and prints a new QR whenever Signal moves the listener to
a new address. If Signal is unavailable, the QR supports offline submission
with `pair submit`. For LAN or offline testing, `--listen <addr:port>` opts in to
Pack's local submit listener instead; `--listen 0.0.0.0:0` advertises this
computer's private IPv4 address. For an existing HTTPS reverse proxy, supply its
backend with `--listen 127.0.0.1:18091` and advertise the public URL with
`--submit-url https://name.example/pairing/v1/submit`. A custom submit URL
requires an explicit `--listen` address. `--json` writes only the
machine-readable QR payload to stdout.
Omit `--account-id` to select the only active encrypted bridge when pairing, or
when the receiver ID identifies a single enrollment for revocation.

`route set` accepts `tuns`, `cloudflare`, `funnel`, and `url`. Pass a Cloudflare token through `--token-stdin` or `COLLIE_PACK_CLOUDFLARE_TOKEN`, not an argument. Endpoint checks show whether enrollment mode and origin are verified and whether an active endpoint differs from the configured public origin.

Run `collie-pack-headless web` to serve the exact desktop frontend on `127.0.0.1:18090`. It prints the loopback URL and a one-session bearer token; keep the token private. Select **Sign in with token** to sign in. The page stores it in the current tab's session storage. Select **Start background services** in Overview if the supervisor is stopped. The API requires that token for every command. The browser transport hides desktop controls while shared hosting, public access and device pairing use the same supervisor.

The built-in HTTP server listens only on loopback. Use `--listen` to change the local port or bind to IPv6 loopback, for example `--listen '[::1]:18090'`. For remote access, use a trusted TLS reverse proxy on the same machine or a secure tunnel to the loopback address. The session token is still required. Remove `--allow-non-loopback` from older commands and point `--listen` at loopback.

## Collie Whistle & public access

Optional. Saving a route turns on token-guarded Collie Whistle at `127.0.0.1:18081`. CollieSocket connects outbound to Signal and needs no tunnel. The separate KDE provider is loopback-only.

| Route | Manager and setup | Where HTTPS ends |
|---|---|---|
| tuns.sh | Pack runs SSH. A pico.sh account with pico+ (about $2/month, billed yearly) provides the hostname without a domain. Use `ssh pico.sh` and Manage keys to add Pack's SSH key. | tuns.sh |
| Cloudflare Tunnel | Pack runs `cloudflared`. The free tunnel needs a domain managed in Cloudflare DNS. | Cloudflare |
| Tailscale Funnel | Run `tailscale funnel --bg 18081` on this computer and enter the hostname. | This computer |
| Reverse proxy / own HTTPS URL | Point Caddy, Nginx, self-hosted sish or your own route at `http://127.0.0.1:18081`. | Your proxy or relay |

In Cloudflare Zero Trust, create a tunnel and select `cloudflared`. Paste the **Tunnel Token** so Pack can run the connector. Under **Published Application Routes**, point a Cloudflare-managed hostname to `http://127.0.0.1:18081` and enter that **Public Hostname** in Pack. Quick tunnel URLs change on restart and break push for paired phones.

Pack retries its own tunnels at the same hostname. **Check public URL** observes the health response and the anonymous subscription response. A result is bound to the saved route revision; it does not prove Whistle identity, subscriber login, or phone delivery. Use **Test my push** in Collie IM for phone delivery. Set ntfy to the server URL and add the displayed subscriber credentials under Manage users. The username is `collie`. The password and HTTPS termination point appear alongside the route. [pico+](https://pico.sh/plus), [Cloudflare Tunnel](https://developers.cloudflare.com/tunnel/concepts/), [Tailscale Funnel](https://tailscale.com/docs/reference/tailscale-cli/funnel).

Use **Find Pack logs** in the app, or run `collie-pack-headless logs-path` on the Pack host, to get the fixed service log locations. The command reports the expected location from its own configuration when the supervisor is stopped. Log contents are not exposed by the app or web API.

By default, the relay permits only that HTTPS origin and requires an `up=1` query parameter, including for later Signal endpoint updates. **Allow external push providers** in route settings opts back into the relay's configured endpoint policy. Turning off the public server returns the relay to that policy, stops Whistle on port 18081 and stops Pack's tunnel. The Cloudflare token is removed. The subscriber password and SSH key stay for reuse. Manage external tunnels and proxies in the service that runs them.

## Devices

1. In the guided **Set up a phone** flow, choose a reachable HTTPS provider. Pack hosting is optional; external providers are available only when allowed by relay policy.
2. Configure ntfy for the exact server URL. For Pack hosting, use **Manage users** and the displayed subscriber credentials. Then choose ntfy as the UnifiedPush distributor in Collie IM.
3. Connect the computer and phone to the same trusted private network. In **Accounts & devices**, select **Add account**, then **Show account QR**. Scan the QR in Collie IM under **Settings → Notifications → Configure UnifiedPush → CollieSocket or MollySocket**, then tap **Pair**. Pack shows the paired phone in **Authorized devices**.
4. In Collie IM, open UnifiedPush settings and select **Test my push**. Pack reports observed service and pairing status separately; it cannot confirm delivery to the phone. If Collie IM can’t reach Pack, move both devices to the same trusted network and try a new QR, or use **Share pairing request** in Collie IM and **Paste pairing request** while the Pack QR is active. The QR expires in five minutes. For air-gapped recovery, use the [headless CLI](#headless-cli-and-web-ui).

CollieSocket encrypts the wake. Whistle or ntfy and the phone’s distributor pass ciphertext to Collie IM, which decrypts the wake and fetches actual messages separately from Signal. The push provider can see IP addresses, timing and topics. Legacy unkeyed MollySocket sends plaintext wakes and lacks authenticated endpoint updates. Set up Signal WebSocket fallback in Collie IM. Multi-provider push failover is planned for Collie Fetch. If delivery stops, check that the relay is running, ntfy is connected and its configured server is reachable, then use Collie IM's push test. A missing confirmation cannot identify the failed hop.

With an active encrypted bridge, **Add linked device** authorizes another receiver on the same account. **Authorized devices** lists each receiver's reported label, mode, state and
provider origin. **Revoke** removes push access for the selected v4 receiver
while the Signal bridge and other receivers stay in place. The current
CollieSocket status omits the primary flag for v4-only accounts. Real-phone
linked-device pairing and revocation remain to be verified.

### Molly as the primary phone

In the desktop window, open **Accounts & devices → Using Molly as your primary phone**.
Link the Collie phone to Molly’s Signal account and configure separate
UnifiedPush endpoints on the same HTTPS server. Choose **Show Molly QR**,
scan the code in Molly’s UnifiedPush settings, then enter your **Push server URL**.
Paste the full `connection add` line from Molly into **Connection details from Molly**.
Keep this line private. Choose **Connect Molly**, then check the account and
server before choosing **Enable notifications**.
Use **Add linked device** for Collie. The web dashboard does not accept
Molly credentials.

Molly receives unencrypted alerts without message text. Collie notifications
stay encrypted. While enabled, CollieSocket uses only the selected push
server and currently paired accounts. **Turn off Molly notifications** restores the
previous provider policy. Replacing a registration invalidates pending offers
and requires pairing that account’s Collie receivers again. Provider acceptance
does not confirm delivery to either phone.

If setup was interrupted, first check **Accounts & devices**. If the Molly
account is listed, verify the server and choose **Resume Molly notifications**
without replacing the registration. Turn off Molly notifications first if the
saved settings omit an account. If CollieSocket is paused, resume it separately.
Changing the server URL does not move existing subscriptions. Keep the existing
server if multiple Molly accounts need to move together. Pack cannot migrate
them one at a time.

## Desktop Push & System

The view shows KDE's current provider and Pack's local endpoint (`http://127.0.0.1:18080`, this computer only) when you can switch to it or it is ready. **Use Pack** starts the local provider, saves the previous KDE configuration and switches KDE in one click. KDE apps reconnect. **Restore** shows the saved provider and restores it with one click. The local provider can also be toggled independently. On existing installs Pack follows KDE's loopback selection until you set a preference.

**System** contains the background supervisor and start-at-login controls. Leaving the window keeps hosting active. Click the Collie Pack icon in KDE’s system tray to reopen the window while the supervisor is running. The desktop controls autostart through its Background portal.

On upgrade, preserve Pack's data directory and the phone's distributor registration. Restart background services so the updated supervisor takes over, then check hosting and test push. Before uninstalling, use **Restore previous provider** if Pack saved your KDE settings, or change them in KDE System Settings. Stop hosting, disable desktop autostart, switch affected phone apps to another provider, then remove Pack. Pack's data directory contains the linked-device database and logs; remove it only if you intend to discard that state. Delete remaining enrollment copies and unlink the corresponding Signal device when retiring it. Uninstalling Pack does not delete data held by a third-party provider.

## How it works

| Piece | What it does |
| --- | --- |
| `collie-pack daemon` (the supervisor) | No window, no GTK. Starts and restarts each enabled sidecar independently. Port 18080 follows KDE or the saved local preference, port 18081 needs a public route, port 18082 runs Barkup when backups are enabled, and the relay starts when there is an enrollment unless paused. One per user (lock file in `$XDG_RUNTIME_DIR/app/im.collie.Pack/`), answering the window over a Unix socket in the same place. |
| `collie-pack` (the window) | One window, plain HTML. A client of the supervisor: it never owns a sidecar, so closing it stops nothing. Shows status, creates QR offers and accepts sealed text during an active pairing session. |
| Starting the supervisor | The window asks the Flatpak portal (`Spawn`) for a second instance of the app running `daemon`, so it is not a child of the window. Outside a Flatpak it re-runs itself as a detached session leader. |
| Start at login | On first run the window calls the Background portal `RequestBackground` with `autostart`. The desktop shows its own prompt; the portal writes the autostart entry. A button asks again. |
| KUnifiedPush | Pack uses `org.kde.kunifiedpush.Management` on D-Bus. It saves the active provider, then sets the local ntfy URL with authentication disabled. The labelled switch confirms the currently displayed provider. **Restore previous provider** restores the saved selection and any overwritten ntfy settings while KDE still matches Pack’s configuration. Setup from older builds may have no saved setting. In that case, or if settings were changed independently, use KDE System Settings. |
| Relay identity | On its first start the supervisor creates a private VAPID key (`colliesocket/vapid.key`, mode 0600) and points CollieSocket's config at it, adding `vapid_key_file` to an older config unless one sets its own key. An existing key is never replaced, because the phone may already know it. To start over, remove the whole `colliesocket/` directory, so the key and the database go together. The headless CLI can show the air-gapped `mollysocket://link` QR. |
| Pairing request | A fresh offer is created by CollieSocket and its exact JSON bytes drive the QR. Pack forwards sealed requests to CollieSocket on stdin, caps them at 11,264 bytes, and shows the pairing result. Only self-hosted policy advertises Pack's active public origin. |
| CLI enrollment recovery | The CLI makes a private copy (mode 0600, at most 8 KiB) in `incoming/` and calls CollieSocket’s enrollment import. Pack attempts to delete the copy after the command and retries leftover cleanup when the supervisor starts. The original stays in place. |

The KDE restore record is private (mode 0600). It keeps the previous URL
verbatim, so treat it as private if that URL embeds access credentials. When KDE
is still switching providers, Pack keeps the record and reports that the switch
is pending.

CollieSocket's config is written to `~/.var/app/im.collie.Pack/data/collie-pack/colliesocket/config.toml`
(webserver off, readiness on `127.0.0.1:18021`, public HTTPS endpoints allowed).
Pack keeps the file and passes policy overrides to CollieSocket for self-hosted-only mode.
Logs are in `.../collie-pack/logs/`.

## How the Flatpak is configured

### Base and packaging

- App ID `im.collie.Pack` (replaces `dev.collie.Pack`), built on the `org.gnome.Platform` GNOME 51 runtime for WebKitGTK (see [Build and test](#build-and-test)).
- Installs `/app/bin/collie-pack` (Tauri window and `daemon` supervisor), prebuilt pinned `collie-whistle`, `colliesocket`, and `collie-barkup` sidecars, and `cloudflared` 2026.12.2 (`x86_64`, pinned by SHA-256).
- The `collie-pack` module uses build-time `--share=network` to download Rust crates (Flathub would require vendored sources). The desktop icon is installed from `ui/assets/collie-icon.png`.
- Does not bundle `pack-tunnel` (SSH routes use the runtime's `ssh`) or `collie-pack-headless` (see [Headless CLI and web UI](#headless-cli-and-web-ui)).

### Default permissions

These are all `finish-args` in [`flatpak/im.collie.Pack.yml`](flatpak/im.collie.Pack.yml):

| Permission | Why |
| --- | --- |
| `--share=network` | Loopback listeners for KUnifiedPush and tunnels, optional private IPv4 listeners for phone backups and same-phone linking, and outbound connections to Signal and tunnels |
| `--talk-name=org.unifiedpush.Distributor.kde` | Reads and switches KDE's KUnifiedPush settings over D-Bus |
| `--talk-name=org.kde.StatusNotifierWatcher` | Registers the system tray item while the supervisor runs |
| `--share=ipc` | Shared memory for the WebKitGTK window |
| `--socket=wayland` | Native Wayland display |
| `--socket=fallback-x11` | X11 display when no Wayland session is available |
| `--device=dri` | GPU rendering for the WebKitGTK window |

### Left out by default

| Omitted | How to turn it on or note |
| --- | --- |
| `--filesystem` (home or host directories) | Not needed; state stays inside `~/.var/app/im.collie.Pack/` |
| Host keyring, SSH agent, and GPG agent sockets | Not requested; Pack generates its own SSH and VAPID keys in its private data folder |
| Autostart and background running | Requested once through the Background portal; toggle in **System** |
| Public push route and tunnel | Off until configured (see [Collie Whistle & public access](#collie-whistle--public-access)) |
| Phone backups and remote backup access | Off until enabled (see [Back up a phone](#back-up-a-phone)) |
| `collie-pack-headless` CLI and web UI | Not in the Flatpak; build separately (see [Headless CLI and web UI](#headless-cli-and-web-ui)) |

### Ports

| Port | Bind | Service |
| --- | --- | --- |
| `18080` | `127.0.0.1` | Local Collie Whistle for KDE notifications |
| `18081` | `127.0.0.1` | Public Collie Whistle (token-guarded; runs only with a saved route) |
| `18082` | `127.0.0.1` | Collie Barkup HTTP (runs only when backups are enabled) |
| `18083` | Private IPv4 | Collie Barkup HTTPS (only in phone backup mode) |
| `18084` | `127.0.0.1` | Collie Barkup remote-backup tunnel listener (only with remote backup access) |
| `18021` | `127.0.0.1` | CollieSocket readiness probe (`webserver = false`, so `18020` in `config.toml` is unused) |
| Ephemeral | Private IPv4 | Temporary TLS listener while **Link Collie on the same phone** is open (2-minute limit) |

The optional loopback-only recovery port is unset by default. The standalone CLI's web UI defaults to `127.0.0.1:18090`.

### Data storage

Pack keeps persistent state in `~/.var/app/im.collie.Pack/data/collie-pack/` and runtime files in `$XDG_RUNTIME_DIR/app/im.collie.Pack/` (`supervisor.lock`, `supervisor.sock`). WebKitGTK/Tauri use Flatpak's default `config/` and `cache/` directories.

| Path under `data/collie-pack/` | Contents |
| --- | --- |
| `colliesocket/` | `config.toml`, `mollysocket.db`, and private `vapid.key` |
| `barkup/` | `data/` (encrypted backup archives) and `state/` (private Barkup state) |
| `remote/` | `route.json`, `provider.token`, `tuns_ed25519`, `known_hosts`, `cloudflared.token` |
| `logs/` | `supervisor.log`, `colliesocket.log`, `whistle.log`, `whistle-public.log`, `tunnel.log`, `barkup.log` |
| `incoming/` | Temporary 0600 copies during CLI enrollment import (cleaned up after import and on supervisor start) |
| `recovery/` | Optional remote lock/erase state (`owner-ed25519.key`, `grants/`, `endpoint.json`) |
| Top-level files | State flags and records: `enrolled`, `relay-paused`, `local-provider`, `barkup-enabled`, `background-requested`, `background-result.json`, `previous-kde-provider.json`, `molly-primary.json` |

### Updates

There is no built-in updater in the app. Update a locally built bundle with [`install-flatpak.sh`](install-flatpak.sh) (see [Build and test](#build-and-test)). Installs from the signed GitHub Pages Flatpak repository ([`publish/README.md`](publish/README.md)) update through Discover or `flatpak update --user im.collie.Pack`; the public repository page is still preview-only pending release approval.

## Layout

- `core/` (`pack-core`): everything without a window: sidecar supervision, the socket protocol, KUnifiedPush client, portal calls, enrollment import. Unit and integration tests.
- `app/`: the Tauri crate (`collie-pack` binary) and `ui/`: `index.html`, `style.css`, `app.js`, translations in `i18n/`, no framework, no telemetry.
- `flatpak/`: manifest (GNOME 51 runtime, because that is what carries WebKitGTK), desktop file, and metainfo. The icon is at `ui/assets/collie-icon.png`.
- `test/`: the container recipe, build scripts and isolated integration checks below.

## Build and test

```
cd desktop && cargo test --locked --workspace          # needs dbus-daemon for the KUnifiedPush tests
cargo build -p collie-pack                      # needs the WebKitGTK 4.1 and GTK 3 development packages
```

[`test/build-sidecars.sh`](test/build-sidecars.sh) selects and compiles the
pinned desktop sidecar revisions (`colliesocket`, `collie-whistle`, and
`collie-barkup`) ahead of time so the offline Flatpak build can package
prebuilt binaries.
The Flatpak manifest ([`flatpak/im.collie.Pack.yml`](flatpak/im.collie.Pack.yml))
also bundles `cloudflared` 2026.12.2, pinned by its release digest.
Hosted builds select their revisions separately in
[`hosted/build-sidecars.sh`](../hosted/build-sidecars.sh).

`test/pairing-sidecar-proof.py COLLIESOCKET_BIN COLLIESOCKET_SOURCE PACK_HEADLESS_BIN`
checks the pinned sidecar, Pack's headless CLI and authenticated web API with
synthetic v3 and v4 enrollments. Point it at a local repository containing the pin and
install the contract's Python requirements. The proof checks receipt
authentication, replay rejection, provider-origin binding, cancellation and
input bounds without using a Signal account.

`test/backup-offer-proof.py PACK_APP SIDECAR_BIN_DIR COLLIESOCKET_SOURCE SCRATCH_DIR`
sends real Barkup offers through the real CollieSocket to a local fake push server
and the contract's Python phone. It checks the exact line, the number, one-time
use, access settings and that no reply, log or file contains the token. Run it in
an isolated network namespace with one private IPv4 address, and keep
`SCRATCH_DIR` short because of the socket path limit.

The Rust HTTP integration test uses the same pinned conformance tooling to
seal a request and verify the receipt. Set `COLLIESOCKET_BIN`,
`COLLIESOCKET_SOURCE`, `PACK_PAIRING_PYTHON` and `PACK_TEST_SCRATCH`, then run
`cargo test --locked -p pack-core --test pairing_http -- --ignored` from `desktop/`.

```
agent-heavy -- test/build-sidecars.sh <bin dir> <fresh scratch dir>
agent-heavy -- podman build -t localhost/collie-pack-app-test:1 test/container
agent-heavy -- test/build.sh <scratch dir> <bin dir>      # flatpak-builder in a container -> <scratch>/work/im.collie.Pack.flatpak
agent-heavy -- test/proof.sh <scratch dir> [<captured Socket ciphertext file>]  # also checks exact provider byte delivery
```

`test/proof.sh` runs in a container with no network, its own session bus, Xvfb and openbox, and a throwaway `HOME`: nothing touches
a real desktop, KUnifiedPush configuration, autostart entries or installed Flatpaks.

Install or update Pack for your user from a locally built bundle:

```
./install-flatpak.sh <scratch dir>/work/im.collie.Pack.flatpak
```

The script installs the bundle in place and keeps Pack's user data. The bundle
requires the GNOME 51 runtime from Flathub.

### Local HTTPS protocol proof

`agent-heavy -- test/reachable/proof.sh <pinned-provider-binary> <provider-conformance-dir> <new-scratch-dir>` starts the pinned provider and a test-only TLS proxy on loopback. It requires Python 3, OpenSSL, curl and socat. It checks certificate validation, the provider's recorded JSON, SSE and WebSocket conformance scenarios, and cache loss on provider restart. The directory must not exist; remove it after the test. This does not test Pack's sender, a phone, a real certificate, public ntfy, or an internet-facing deployment. The proxy has no authentication or rate limiting and is not deployment guidance.

### Native desktop packages

The **Native desktop packages** workflow builds the app and pinned sidecars on
each operating system and uploads a development package from each successful
job. Apple Developer ID notarization and Windows Authenticode signing are
separate release steps.

| Runner | Download | Per-user data |
| --- | --- | --- |
| Linux x86-64 | AppImage | `$XDG_DATA_HOME/collie-pack` or `~/.local/share/collie-pack` |
| macOS Apple silicon and Intel | DMG containing Collie Pack.app | `~/Library/Application Support/collie-pack` |
| Windows x86-64 | NSIS installer | `%LOCALAPPDATA%\im.collie.Pack` |

For a local build, install the Tauri 2 CLI and native build prerequisites.
Run the command below from `desktop/` with the four native executables
`colliesocket`, `collie-whistle`, `collie-barkup` and `cloudflared` in one
directory. On Windows they have the `.exe` extension. The workflow records
the target architecture. The sidecar builder uses pinned source revisions and
checks the Cloudflare release digest. Run it with Bash (Git Bash on Windows). The Windows build uses Strawberry Perl for
OpenSSL. Set `OPENSSL_SRC_PERL` if native Perl is installed outside
`C:/Strawberry/perl/bin`.

```sh
bash package/sidecars.sh /path/to/sidecar-bin /path/to/build-work
python3 package/build.py /path/to/sidecar-bin
```

The Cargo target directory contains the package under `release/bundle/appimage/`,
`release/bundle/dmg/` or `release/bundle/nsis/`. Move the Linux AppImage to
a permanent location before opening it. On macOS, drag the app into Applications
before opening it. On Windows, run the installer as the user who will host Pack.
KUnifiedPush, the KDE tray item and the background portal apply to Linux.
On macOS and Windows, reopen Collie Pack to manage background services.

## Release the installers

CI builds the AppImage, both Mac disk images and the Windows installer. The
Flatpak is still built locally.

1. Set the new version in `app/tauri.conf.json` and merge it.
2. Create a **draft** release for the merge commit with the Flatpak and its
   checksum. Use the full commit hash as the target:

   ```sh
   sha256sum im.collie.Pack.flatpak > SHA256SUMS
   gh release create v0.5.0 --draft --target COMMIT im.collie.Pack.flatpak SHA256SUMS
   ```

3. While that commit is the newest on `main`, build and attach the installers:

   ```sh
   gh workflow run native-packages.yml --ref main -f release_tag=v0.5.0
   ```

   Leave the draft alone until the run ends. If the upload fails and
   `SHA256SUMS` is missing, attach the one from step 2 again and rerun.

4. When the run passes, the draft holds all five downloads and one
   `SHA256SUMS`. Review it, then publish. Publishing a stable release also
   starts the signed Flatpak repository workflow. It needs the
   [setup and three extra files](publish/README.md#publish-on-github-pages),
   and fails without them. The downloads on the release still work.

[`package/release.sh`](package/release.sh) refuses a published release, a draft
for another commit and a tag that does not match the app version.

The Mac app is signed ad hoc, which does not identify a developer. Set
`APPLE_SIGNING_IDENTITY` and Tauri's certificate and notarization variables in
the build step to use a Developer ID. The Windows installer is unsigned.
