# Collie Pack with rootless Compose

This Compose route runs CollieSocket on AMD64 or ARM64 Linux, including Raspberry Pi OS, Debian and Fedora IoT. It needs Podman with a Compose provider (or Docker Compose), or Podman Quadlet for native systemd units. The relay connects outbound to Signal; it publishes no host ports. Its SQLite database and VAPID key live together in the Compose-managed `colliesocket-data` volume.

The optional Collie Whistle image is built as a `scratch` image from the pinned public `collie-whistle` commit. It binds only to the Compose network as `whistle:8080`; a tiny static entrypoint exits before Whistle starts unless exactly one of `WHISTLE_TOKEN` or `WHISTLE_TOKEN_FILE` is set and non-empty. It is started only with a provider or exposure profile. Set `PUSH_ORIGIN` to the phone's public HTTPS origin; the default relay policy permits only that origin and requires `up=1`, matching the desktop and hosted routes. Set `ALLOW_EXTERNAL_ENDPOINTS=true` only when you intentionally want CollieSocket to use other provider origins.

## Prepare the environment and images

Copy the example environment file and protect it. Set `PUSH_ORIGIN` to the HTTPS origin the phone will use. If you are using an existing provider such as ntfy.sh, leave `WHISTLE_TOKEN` empty and skip the Whistle profile.

```sh
cd compose
install -m 600 .env.example .env
```

Replace `podman compose` with `docker compose` for rootless Docker. The images initialize service-owned directories in named volumes on first use.

The three Rust sidecar Containerfiles (`Containerfile.colliesocket`, `Containerfile.whistle`, and `Containerfile.barkup`) fetch their pinned public source commits directly—no manual local repository archive is required. All pinned commits and short image tags are tracked in `sidecar-pins.json` and checked by `python3 compose/sync-sidecar-pins.py --check`.

Build the base relay locally with:

```sh
podman compose --env-file .env build colliesocket
```

To include Whistle, set a long random `WHISTLE_TOKEN` in `.env` (keep `.env` mode 0600, and do not put the token in a URL or enrollment)—or mount a secret file via `compose.token-files.yml` as described below—and build it with:

```sh
podman compose --env-file .env --profile provider build whistle
```

The `Containerfile.whistle` build verifies the pinned commit and compiles `collie-whistle` for the host architecture. The runtime image is `scratch`, runs as UID 65532, and contains the server binary and its token guard.

### Prebuilt images and custom overrides

Maintainers publish images separately from app releases. Run the `compose` workflow on `main` with `push_images` enabled to publish to GHCR.

Prebuilt multi-arch (`amd64`/`arm64`) images under `ghcr.io/0cwa/collie-pack-*` are **not published yet**. Until GHCR publishing runs, build the images locally as shown above rather than setting `IMAGE_REGISTRY=ghcr.io/0cwa`.

All ports, bind addresses, restart policies, image registries, and upstream Git URLs can be customized in `.env` (see `.env.example`). For structural service changes, add a gitignored `compose.override.yml` file in `compose/` rather than editing `compose.yml`; omitting `-f` loads both files automatically (or pass `-f compose.yml -f compose.override.yml` explicitly).

### Secret files (`WHISTLE_TOKEN_FILE` and `BARKUP_TOKEN_FILE`)

To keep tokens out of `.env` and container environment variables, store each token in a dedicated single-line file (no extra whitespace; readable by UID 65532 inside the container) and layer `compose.token-files.yml`:

```sh
mkdir -p secrets
chmod 700 secrets
openssl rand -hex 32 > secrets/whistle-token
openssl rand -hex 32 > secrets/barkup-token
chmod 400 secrets/whistle-token secrets/barkup-token
podman unshare chown 65532:65532 secrets/whistle-token secrets/barkup-token
podman compose -f compose.yml -f compose.token-files.yml --env-file .env --profile provider up -d
```

`compose.token-files.yml` strips `WHISTLE_TOKEN` and `BARKUP_TOKEN` from the container environment, sets `WHISTLE_TOKEN_FILE=/run/secrets/whistle-token` and `BARKUP_TOKEN_FILE=/run/secrets/barkup-token`, and mounts `${WHISTLE_TOKEN_PATH:-./secrets/whistle-token}` and `${BARKUP_TOKEN_PATH:-./secrets/barkup-token}` read-only with `:Z`. When combining it with `compose.barkup-phone.yml`, place `-f compose.token-files.yml` before `-f compose.barkup-phone.yml`. Whistle rejects having both `WHISTLE_TOKEN` (even empty) and `WHISTLE_TOKEN_FILE` set, so if you pass `WHISTLE_TOKEN_FILE` via `.env` without `compose.token-files.yml`, remove or comment out `WHISTLE_TOKEN=` in `.env`.

## Headless supervisor

The separate headless stack manages its own sidecars and state in the
`collie-pack-headless-data` volume. It does not share state with `compose.yml`.
Build locally first; no GHCR image or container engine socket is needed:

```sh
podman compose -f compose.headless.yml up -d --build
podman compose -f compose.headless.yml exec pack-headless collie-pack-headless status
```

Use `collie-pack-headless` commands such as `pair`, `route`, and `devices` via
`compose exec` for administration. The `web` command binds to `127.0.0.1`
inside the container, so ordinary published ports cannot reach it. HTTP admin
is not exposed by default; never publish it beyond loopback. The headless
Quadlet unit uses its own named volume and the locally built image.

To pair a phone from the terminal, run:

```sh
podman compose -f compose.headless.yml exec pack-headless \
  collie-pack-headless pair start --host-label "My Compose Pack"
```

It prints the text to paste into Collie IM and draws its QR code, then waits.
Both are private and single-use. A narrow terminal gets an explanation and the
text only. `exec -T` hides the terminal's width, so 80 columns are assumed; pass
`-e COLUMNS=200` if it is wider.

The window's other settings have commands too:

```sh
# Show the tunnel's public SSH key, or the push server's private login
podman compose -f compose.headless.yml exec pack-headless collie-pack-headless route ssh-key
podman compose -f compose.headless.yml exec pack-headless collie-pack-headless route login

# Pause or resume CollieSocket
podman compose -f compose.headless.yml exec pack-headless collie-pack-headless relay pause
podman compose -f compose.headless.yml exec pack-headless collie-pack-headless relay resume

# Set up Molly: scan this code in Molly, then enter its "connection add" line
podman compose -f compose.headless.yml exec pack-headless collie-pack-headless link-qr
podman compose -f compose.headless.yml exec pack-headless \
  collie-pack-headless molly connect --origin https://push.example.org

# Check, turn off or resume Molly notifications
podman compose -f compose.headless.yml exec pack-headless collie-pack-headless molly
podman compose -f compose.headless.yml exec pack-headless collie-pack-headless molly off
podman compose -f compose.headless.yml exec pack-headless collie-pack-headless molly on

# Read the end of a log
podman compose -f compose.headless.yml exec pack-headless collie-pack-headless logs colliesocket
```

The `local-server on` and `off` command switches the local KDE push server, which
only programs inside this container can reach.

In the default headless Compose and Quadlet deployments, Whistle listens on
container loopback (`127.0.0.1:18081`) and no host ports are published. Host-side
Tailscale Funnel and host HTTPS reverse proxies cannot reach that origin and are
not supported in this layout. For Pack-managed outbound routes (`ntfy.sh`,
`tuns.sh`, `sish`, or Cloudflare Tunnel), use `compose.headless.yml`. For
Tailscale Funnel or a custom HTTPS reverse proxy, use the multi-container
`compose.yml` stack with `--profile tailscale` or `--profile caddy`, respectively.

The headless daemon does not manage Collie Barkup. For encrypted backups, set a
long random `BARKUP_TOKEN` in the mode-0600 `.env` file, then start only Barkup
from the separate Compose stack (after `cd compose`):

```sh
podman compose -f compose.yml --env-file .env --profile barkup up -d --build barkup
```

## Run CollieSocket

Start only the relay for outbound-only Signal delivery:

```sh
podman compose --env-file .env up -d colliesocket
podman compose --env-file .env ps
```

The container exposes no ports. `/readyz` is bound internally for its health check and port 18021 is not published. Compose does not provide Pack's temporary LAN pairing listener; use its trusted container exec flow below. The first start creates a private VAPID key in the volume. Back up the stopped
volume as a unit so SQLite and `vapid.key` stay paired. `compose down -v` removes
the volumes and relay identity.

The isolated registry smoke test uses empty Podman client storage (`podman --root ...`) to verify clean, zero-layer pulls of all six Collie Pack images from the disposable local registry at `127.0.0.1:5000`. It then removes the local `127.0.0.1:5000/collie-pack-*` Docker tags, re-pulls the images with Docker Compose, and starts both stacks with `--no-build` and `IMAGE_PULL_POLICY=always`. Fresh builds still fetch upstream base images such as `rust:1.90-alpine`, `alpine:3.22`, and `caddy:2.10-alpine`.

## Optional Collie Barkup

Set a long random `BARKUP_TOKEN` in the mode-0600 `.env` file. Barkup rejects
missing or invalid tokens at startup. `Containerfile.barkup` fetches the pinned
[Collie Barkup](https://github.com/0cwa/collie-barkup) commit directly when
building locally (prebuilt GHCR images are not published yet):

```sh
# Local build from pinned source:
podman compose --env-file .env --profile barkup up -d --build
podman compose --env-file .env --profile barkup ps
```

Local clients use `http://127.0.0.1:18082` by default (configurable via
`BARKUP_BIND_HOST` and `BARKUP_PORT` in `.env`). Barkup is on a separate network
from Whistle's public routes. Use a separate secure transport for remote access.
For local testing, create a 10-minute, single-use pairing offer:

```sh
podman compose --env-file .env --profile barkup exec -T barkup \
  /collie-barkup pair create --url http://127.0.0.1:18082
```

Keep the pairing offer private. The `barkup-data` volume mounts at `/data` and
holds `SignalBackups/`, unfinished uploads and device credentials. Back up the
stopped volume as a unit. `compose down -v` deletes it.

### Phone backups

Off by default. Turning it on gives Barkup the host's network, so it needs a
Linux host. The HTTP service stays on `127.0.0.1`, and an HTTPS listener on port
18083 opens on every private IPv4 address of the host, including VPNs and
container bridges. Allow TCP 18083 only from networks you trust. Collie on
Android accepts that port only, so it must be free.

Desktop Pack's phone backups use the same two ports (18082 and 18083), so both
cannot run on one computer.

```sh
podman compose --env-file .env -f compose.yml -f compose.barkup-phone.yml \
  --profile barkup up -d --build barkup
```

Keep both `-f` options on later commands. Run these inside the running
container, so that the offer stays out of the container logs:

```sh
podman compose --env-file .env -f compose.yml -f compose.barkup-phone.yml \
  --profile barkup exec barkup /collie-barkup pair create --phone --qr
podman compose --env-file .env -f compose.yml -f compose.barkup-phone.yml \
  --profile barkup exec barkup /collie-barkup devices list
podman compose --env-file .env -f compose.yml -f compose.barkup-phone.yml \
  --profile barkup exec barkup /collie-barkup devices revoke ID
```

The code needs a terminal at least 97 columns wide, and more when the host has
several private addresses. In a narrower terminal the command says so; widen the
window or zoom out and run it again, or paste the JSON into Collie IM. The offer
works once and expires after 10 minutes.

#### Send the offer to a connected phone

If Collie on the phone is already connected to this CollieSocket, you can send
it the offer instead of scanning. The phone needs an active encrypted v4
connection, a version of Collie that supports this, and Collie must be unlocked.
Find the account ID, then pipe one offer from the Barkup container into the
CollieSocket container:

```sh
podman compose --env-file .env exec -T colliesocket \
  /usr/local/bin/colliesocket-entrypoint enrollment status

podman compose --env-file .env -f compose.yml -f compose.barkup-phone.yml \
  --profile barkup exec -T barkup /collie-barkup pair create --phone |
podman compose --env-file .env exec -T colliesocket \
  /usr/local/bin/colliesocket-entrypoint backup offer --account-id ACCOUNT_ID --stdin
```

Use the pipe as shown: the offer contains a one-time token, so keep it out of
files, arguments and logs. If the account has several encrypted phones, add
`--receiver-id RECEIVER_ID`. The command prints a six-digit `confirmation_code`.
Open the notification on the phone and type that number. `provider_accepted`
means that the push server took the request, not that the phone received it. If
nothing arrives, run the command again or scan the QR code above.

If CollieSocket runs on a computer that you trust less than the backup server,
scan the QR code instead.

Use one account per backup folder: every paired device uses the same folder.

With Quadlet, the same pipe is:

```sh
podman exec collie-pack-barkup /collie-barkup pair create --phone |
podman exec -i collie-pack /usr/local/bin/colliesocket-entrypoint \
  backup offer --account-id ACCOUNT_ID --stdin
```

#### Quadlet

With Quadlet (Podman 5 or newer), add the drop-in and restart Barkup:

```sh
mkdir -p ~/.config/containers/systemd/collie-pack-barkup.container.d
cp compose/quadlet/collie-pack-barkup.container.d/phone.conf.example \
  ~/.config/containers/systemd/collie-pack-barkup.container.d/phone.conf
systemctl --user daemon-reload && systemctl --user restart collie-pack-barkup
podman exec -it collie-pack-barkup /collie-barkup pair create --phone --qr
```

## Single-use QR pairing (primary)

Configure ntfy on the phone first. To pair over Signal, run:

```sh
podman compose --env-file .env exec colliesocket \
  /usr/local/bin/colliesocket-entrypoint pairing listen-signal \
  --host-label "My Compose Pack" --qr
```

It draws the QR code, prints the same text to paste into Collie IM and waits for
the phone. Scan only the newest code if Signal moves to a new address. Ctrl-C
cancels.

Without Signal delivery, create a fresh offer inside the running
CollieSocket container. The entrypoint supplies the configured `PUSH_ORIGIN`
and endpoint policy; the QR and JSON are produced by the pinned Socket binary.
Keep the offer and session ID private. Offers expire after 300 seconds by
default (1–600 seconds) and are single-use.

```sh
podman compose --env-file .env exec colliesocket \
  /usr/local/bin/colliesocket-entrypoint pairing create \
  --host-label "My Compose Pack" --ttl-seconds 300 --qr
```

After Collie IM approves the host and seals an encrypted v3 request, submit
the exact request bytes through stdin and retain the authenticated receipt.
Pairing has no public listener; use trusted local access to the container.

```sh
podman compose --env-file .env exec -T colliesocket \
  /usr/local/bin/colliesocket-entrypoint pairing submit --stdin \
  < /private/path/sealed-request.json
podman compose --env-file .env exec -T colliesocket \
  /usr/local/bin/colliesocket-entrypoint pairing status SESSION_ID
```

The [pairing v1 contract](https://github.com/0cwa/colliesocket/blob/e6cff72673f59a8a279c4b88eb1a96827cd18265/contracts/pairing/v1/README.md)
defines offer trust, receipt verification, expiry, cancellation and input
bounds. This Compose flow uses its CollieSocket container directly.

For an encrypted account bridge, add `--intent add_receiver --account-id ACCOUNT`
to `pairing create` to invite another receiver. The phone also needs the bridge's
`device_id` from `enrollment status`. Use
`enrollment revoke --account-id ACCOUNT --receiver-id RECEIVER` through the same
entrypoint to remove one v4 receiver's push access. Back up the relay database
before the v4 upgrade. Older binaries cannot open the migrated database.
Real-phone linked-device acceptance remains open.

## Command-line enrollment recovery

Set the phone's distributor to the `PUSH_ORIGIN` and configure its subscriber
credentials. To get the link for the relay in this Compose project, run the
following command and paste its output into Collie IM's link setup. It uses the
public half of the persisted key. With `qrencode` installed, pipe the link to
`qrencode -t ANSIUTF8` to scan it from the terminal.

```sh
header=$(podman compose --env-file .env exec -T colliesocket \
  /usr/local/bin/colliesocket-entrypoint vapid test https://push.example.org)
case "$header" in
  *,k=*) printf 'mollysocket://link?vapid=%s&type=airgapped\n' "${header##*,k=}" ;;
  *) printf 'Unable to read the relay public key\n' >&2 ;;
esac
```

Export the Collie IM enrollment and stream it into the container. The same
entrypoint applies the relay's origin and `up=1` policy to imports and sends.
The pinned sender limits the input to 8 KiB. The command leaves the original
file in place and creates no second copy.

```sh
podman compose --env-file .env exec -T colliesocket \
  /usr/local/bin/colliesocket-entrypoint enrollment import --stdin \
  < /private/path/enrollment.json
podman compose --env-file .env exec -T colliesocket \
  /usr/local/bin/colliesocket-entrypoint enrollment status
```

## Optional Collie Whistle and public routes

Create a high-entropy token and save it as `WHISTLE_TOKEN` in the mode-0600 `.env` file. Then choose **one** exposure profile. Compose gives the route containers one shared name, so attempting to start a second route in the same project fails with a name conflict. All routes send traffic to `http://whistle:8080`; CollieSocket readiness and port 18021 are never exposed.

```sh
podman compose --env-file .env --profile cloudflare up -d
```

That command is the Cloudflare profile. Complete its three setup steps in Cloudflare:

1. Create a Tunnel and choose the `cloudflared` connector.
2. Put its Tunnel Token in `TUNNEL_TOKEN` in `.env`; a missing or rejected token leaves the tunnel down.
3. Under Published Application Routes, select the DNS hostname, set the service URL to `http://whistle:8080`, and set `PUSH_ORIGIN` to `https://<that-hostname>`.

For Caddy, set `PUSH_HOSTNAME` and `PUSH_ORIGIN` to the same DNS name, point its A/AAAA records to this host, then run `--profile caddy`. The included [Caddyfile](Caddyfile) reverse proxies to Whistle and Caddy obtains and renews certificates automatically. The unprivileged Caddy process listens on container ports 8080/8443, mapped to host ports 80/443. Some rootless hosts restrict binding host ports below 1024; use the host's existing port forwarding or proxy arrangement if needed.

For tuns.sh, generate a dedicated key and authorize its public half in your tuns.sh account:

```sh
mkdir -p secrets
chmod 700 secrets
ssh-keygen -t ed25519 -N '' -f secrets/tuns_ed25519
chmod 600 secrets/tuns_ed25519
```

Set `TUNS_PRIVATE_KEY_FILE` to the private key path and `TUNS_NAME` to a stable tunnel label, set `PUSH_ORIGIN=https://<your-name>-<tunnel-name>.tuns.sh`, then run `--profile tuns`. The minimal OpenSSH client uses the pinned `tuns.sh` host key in [tuns_known_hosts](tuns_known_hosts), `StrictHostKeyChecking=yes`, and an isolated SSH config. The entrypoint copies the mounted key privately before dropping to the tunnel UID.

For Tailscale Funnel, create an auth key with only the access needed for this node and save it as `TS_AUTHKEY`. Enable HTTPS and Funnel for the node in your tailnet, set `TS_HOSTNAME`, then run `--profile tailscale`. The service uses Tailscale's userspace networking and persisted state; it needs no privileged container, TUN device or added Linux capabilities. The included Serve config maps the Funnel HTTPS endpoint to `http://whistle:8080`. Set `PUSH_ORIGIN` to the node's stable `https://<hostname>.<tailnet>.ts.net` name before enrolling the phone. Tailscale requires HTTPS, MagicDNS and Funnel permission for the node.

To switch routes, stop and remove the previous route container to free its shared name, then start the new profile. For example, replace `cloudflare` with the route you are leaving:

```sh
podman compose --env-file .env --profile cloudflare stop cloudflare
podman compose --env-file .env --profile cloudflare rm -f cloudflare
podman compose --env-file .env --profile caddy up -d caddy
```

Stop the chosen exposure and Whistle with:

```sh
podman compose --env-file .env --profile provider --profile cloudflare stop cloudflare whistle
```

Replace `cloudflare` with the profile you selected. Keep only one exposure profile active in each Compose command. A route name collision is a failure; keep the same URL and resolve the route at its provider.

## ntfy as the provider

To use ntfy.sh or another HTTPS provider, leave Collie Whistle and exposure profiles stopped. Set `PUSH_ORIGIN=https://ntfy.sh` (or the provider's origin), configure the phone's ntfy app with the same server and credentials, and leave `ALLOW_EXTERNAL_ENDPOINTS=false`. The default policy still validates the origin and `up=1`. Set `ALLOW_EXTERNAL_ENDPOINTS=true` only if the enrollment intentionally uses another origin; this opts out of the single-origin restriction.

For a disk-cached `binwiederhier/ntfy` replacement that reuses Pack's exposure
profiles, replace the `whistle` service definition locally. Keep its name,
profiles and `pack` network, remove `build` and the Whistle environment, and set
`image: binwiederhier/ntfy` and `command: serve`. Set
`NTFY_LISTEN_HTTP=:8080`, `NTFY_BASE_URL` to `PUSH_ORIGIN`,
`NTFY_BEHIND_PROXY=true`, `NTFY_CACHE_FILE=/var/lib/ntfy/cache.db`,
`NTFY_AUTH_FILE=/var/lib/ntfy/auth.db`, and `NTFY_AUTH_DEFAULT_ACCESS=deny-all`.
Mount a named volume at `/var/lib/ntfy`. Create the subscriber user and grant it
read access to the phone's UnifiedPush topic. Grant anonymous write access to
that topic so CollieSocket can publish. Verify anonymous subscriptions are
denied before sharing the hostname. [ntfy installation](https://docs.ntfy.sh/install/#docker)
and the [UnifiedPush ACL example](https://docs.ntfy.sh/config/#example-unifiedpush)
describe the ntfy commands.

## Rootless boot with Podman Quadlet

The modular [Quadlet units](quadlet/) run the same containers directly under rootless systemd without requiring a Compose provider. Copy only the units you want into `~/.config/containers/systemd/`:

- **Outbound relay only:** `collie-pack.container`
- **Optional internal Whistle:** `collie-pack.network` and `collie-pack-whistle.container`
- **Optional public exposure (pick at most one, with Whistle):** `collie-pack-cloudflare.container`, `collie-pack-caddy.container`, `collie-pack-tuns.container`, or `collie-pack-tailscale.container`
- **Optional loopback Barkup (separate from the Whistle network):** `collie-pack-barkup.container`

Each Quadlet unit reads its own mode-0600 env file under `~/.config/collie-pack/` so tokens stay isolated per service (`compose.env` for the relay, `whistle.env`, `barkup.env`, `cloudflare.env`, `caddy.env`, `tuns.env`, or `tailscale.env`). Exposure units declare `Conflicts=` against each other so systemd keeps at most one exposure active. Prebuilt GHCR images are not published yet, so build the images locally first; once GHCR publishing is active, you will be able to replace `localhost/` with `ghcr.io/0cwa/` and remove `Pull=never` in the copied `.container` files.

For the outbound-only relay:

```sh
mkdir -p ~/.config/containers/systemd ~/.config/collie-pack ~/.local/share/collie-pack/colliesocket
chmod 700 ~/.local/share/collie-pack/colliesocket
podman unshare chown 65532:65532 ~/.local/share/collie-pack/colliesocket
cp compose/quadlet/collie-pack.container ~/.config/containers/systemd/
(
  umask 077
  cat > ~/.config/collie-pack/compose.env <<'ENV'
PUSH_ORIGIN=https://push.example.org
ALLOW_EXTERNAL_ENDPOINTS=false
ENV
)
systemctl --user daemon-reload
systemctl --user start collie-pack.service
```

When enabling optional units, create their mode-0600 env file and state directory before starting:

- **Barkup:** `~/.config/collie-pack/barkup.env` (`BARKUP_TOKEN=...`) and `~/.local/share/collie-pack/barkup` (mode 0700, `podman unshare chown 65532:65532`). To use `BARKUP_TOKEN_FILE` with a Podman secret instead of `barkup.env`, create `barkup-token` via `podman secret create` and copy `compose/quadlet/collie-pack-barkup.container.d/token-file.conf.example` to `~/.config/containers/systemd/collie-pack-barkup.container.d/token-file.conf`.
- **Whistle:** `~/.config/collie-pack/whistle.env` (`WHISTLE_TOKEN=...`). To use `WHISTLE_TOKEN_FILE` with a Podman secret instead of `whistle.env`, create `whistle-token` via `podman secret create` and copy `compose/quadlet/collie-pack-whistle.container.d/token-file.conf.example` to `~/.config/containers/systemd/collie-pack-whistle.container.d/token-file.conf`.
- **Caddy:** `~/.config/collie-pack/caddy.env` (`PUSH_HOSTNAME=...`), `~/.config/collie-pack/Caddyfile`, and `~/.local/share/collie-pack/caddy` (mode 0700, `podman unshare chown 10001:10001`).
- **tuns.sh:** `~/.config/collie-pack/tuns.env` (`TUNS_NAME=...`), `~/.config/collie-pack/tuns_known_hosts`, and `~/.config/collie-pack/secrets/tuns_ed25519` (mode 0600).
- **Tailscale:** `~/.config/collie-pack/tailscale.env` (`TS_AUTHKEY=...`, `TS_HOSTNAME=...`), `~/.config/collie-pack/tailscale/serve.json`, and `~/.local/share/collie-pack/tailscale` (mode 0700).
- **Cloudflare:** `~/.config/collie-pack/cloudflare.env` (`TUNNEL_TOKEN=...`).

Quadlet generates the boot dependency from each unit's `[Install]` section.
For boot without an interactive login, enable user lingering through the machine's normal administrator process.

## SELinux and storage

Compose uses named data volumes. Config and secret bind mounts and the sample
Quadlet state directory use `:Z` for private SELinux labeling on Fedora IoT
and other enforcing SELinux systems. Keep these bind mounts dedicated to Pack. SQLite and the VAPID key are private persistent data; back them up together while CollieSocket is stopped. The Whistle provider keeps pending messages in memory, so provider restarts discard undelivered messages.
