# Collie Pack with rootless Compose

This Compose route runs CollieSocket on AMD64 or ARM64 Linux, including Raspberry Pi OS, Debian and Fedora IoT. It needs Podman with a Compose provider (or Docker Compose), Git, and the Rust build images. The relay connects outbound to Signal; it publishes no host ports. Its SQLite database and VAPID key live together under `compose/data/colliesocket`.

The optional Collie Whistle image is built as a `scratch` image from the pinned private source. It binds only to the Compose network as `whistle:8080`; a tiny static entrypoint exits before Whistle starts if `WHISTLE_TOKEN` is empty. It is started only with a provider or exposure profile. Set `PUSH_ORIGIN` to the phone's public HTTPS origin; the default relay policy permits only that origin and requires `up=1`, matching the desktop and hosted routes. Set `ALLOW_EXTERNAL_ENDPOINTS=true` only when you intentionally want CollieSocket to use other provider origins.

## Prepare the images

Copy the example environment file and protect it. Set `PUSH_ORIGIN` to the HTTPS origin the phone will use. If you are using an existing provider such as ntfy.sh, leave the Whistle token empty and skip the Whistle build.

```sh
cd compose
install -m 600 .env.example .env
mkdir -p data/colliesocket
podman unshare chown 65532:65532 data/colliesocket
mkdir -p data/caddy data/caddy-config
podman unshare chown -R 10001:10001 data/caddy data/caddy-config
```

To use Whistle, extract the exact private source commit into the ignored `whistle-source` build context. This reads the local repository and does not change its checkout:

```sh
mkdir -p whistle-source
git -C /path/to/collie-whistle archive 04eef194746aaacc36e98807fe85e7497cf56f54 \
  | tar -x -C whistle-source
printf '%s\n' 04eef194746aaacc36e98807fe85e7497cf56f54 > whistle-source/.collie-pack-source-commit
```

Create a long random `WHISTLE_TOKEN` in `.env` and keep `.env` mode 0600. Do not put the token in a URL or enrollment. Build the base relay with:

```sh
podman compose -f compose.yml --env-file .env build colliesocket
```

For Whistle, use a Compose implementation with named additional build contexts (Docker Compose 2.17 or newer, or a compatible Podman Compose provider):

```sh
podman compose -f compose.yml --env-file .env --profile provider build whistle
```

The `Containerfile.whistle` build checks the requested pin and compiles the source context for the selected host architecture. The runtime image is `scratch`, runs as UID 65532, and contains only the server binary.

## Run CollieSocket

Start only the relay for outbound-only Signal delivery:

```sh
podman compose -f compose.yml --env-file .env up -d colliesocket
podman compose -f compose.yml --env-file .env ps
```

The container exposes no ports. `/readyz` is bound internally for its health check and port 18021 is not published. Keep `compose/data/colliesocket` backed up as one stopped-service unit so SQLite and `vapid.key` stay paired.

## Import an enrollment privately

Set the phone's distributor to the `PUSH_ORIGIN`, configure any subscriber credentials, and export the Collie IM enrollment. The example stages a private copy inside the persistent bind mount, imports that copy with the pinned CollieSocket executable, and removes it even if import fails. It never rewrites the source file:

```sh
install -m 600 /private/path/enrollment.json data/colliesocket/enrollment.pending
podman unshare chown 65532:65532 data/colliesocket/enrollment.pending
trap 'rm -f data/colliesocket/enrollment.pending' EXIT HUP INT TERM
podman compose -f compose.yml --env-file .env exec colliesocket \
  /usr/local/bin/colliesocket -c /etc/collie-pack/colliesocket.toml \
  enrollment import --file /var/lib/colliesocket/enrollment.pending
rm -f data/colliesocket/enrollment.pending
trap - EXIT HUP INT TERM
```

The file must be a regular file no larger than 8 KiB, mode 0600, with one hard link. The import enforces the configured HTTPS origin and `?up=1` query unless `ALLOW_EXTERNAL_ENDPOINTS=true`. Do not put enrollment contents in commands, URLs or logs. Remove any leftover staged file after an interrupted import.

## Optional Collie Whistle and public routes

Create a high-entropy token and save it as `WHISTLE_TOKEN` in the mode-0600 `.env` file. Then choose **one** exposure profile. Compose gives the route containers one shared name, so attempting to start a second route in the same project fails with a name conflict. All routes send traffic to `http://whistle:8080`; CollieSocket readiness and port 18021 are never exposed.

```sh
podman compose -f compose.yml --env-file .env --profile cloudflare up -d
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
podman unshare chown 65532:65532 secrets/tuns_ed25519
```

Set `TUNS_PRIVATE_KEY_FILE` to the private key path and `TUNS_NAME` to a stable tunnel label, set `PUSH_ORIGIN=https://<your-name>-<tunnel-name>.tuns.sh`, then run `--profile tuns`. The minimal OpenSSH client uses the pinned `tuns.sh` host key in [tuns_known_hosts](tuns_known_hosts), `StrictHostKeyChecking=yes`, an isolated ssh config, and no host-key discovery at startup.

For Tailscale Funnel, create an auth key with only the access needed for this node and save it as `TS_AUTHKEY`. Enable HTTPS and Funnel for the node in your tailnet, set `TS_HOSTNAME`, then run `--profile tailscale`. The service uses Tailscale's userspace networking and persisted state; it needs no privileged container, TUN device or added Linux capabilities. The included Serve config maps the Funnel HTTPS endpoint to `http://whistle:8080`. Set `PUSH_ORIGIN` to the node's stable `https://<hostname>.<tailnet>.ts.net` name before enrolling the phone. Tailscale requires HTTPS, MagicDNS and Funnel permission for the node.

To switch routes, stop and remove the previous route container to free its shared name, then start the new profile. For example, replace `cloudflare` with the route you are leaving:

```sh
podman compose -f compose.yml --env-file .env --profile cloudflare stop cloudflare
podman compose -f compose.yml --env-file .env --profile cloudflare rm -f cloudflare
podman compose -f compose.yml --env-file .env --profile caddy up -d caddy
```

Stop the chosen exposure and Whistle with:

```sh
podman compose -f compose.yml --env-file .env --profile provider --profile cloudflare stop cloudflare whistle
```

Replace `cloudflare` with the profile you selected. Keep only one exposure profile active in each Compose command. A route name collision is a failure; keep the same URL and resolve the route at its provider.

## ntfy as the provider

To use ntfy.sh or another HTTPS provider, leave Collie Whistle and exposure profiles stopped. Set `PUSH_ORIGIN=https://ntfy.sh` (or the provider's origin), configure the phone's ntfy app with the same server and credentials, and leave `ALLOW_EXTERNAL_ENDPOINTS=false`. The default policy still validates the origin and `up=1`. Set `ALLOW_EXTERNAL_ENDPOINTS=true` only if the enrollment intentionally uses another origin; this opts out of the single-origin restriction.

## Rootless boot with Quadlet

The [Quadlet example](quadlet/collie-pack.container) starts the already-built CollieSocket container at user login. Copy it to `~/.config/containers/systemd/collie-pack.container`, edit the image tag if needed, ensure the bind mount exists and is owned for container UID 65532, then enable it:

```sh
mkdir -p ~/.config/containers/systemd ~/.config/collie-pack ~/.local/share/collie-pack/colliesocket
podman unshare chown 65532:65532 ~/.local/share/collie-pack/colliesocket
cp compose/quadlet/collie-pack.container ~/.config/containers/systemd/collie-pack.container
install -m 600 compose/.env ~/.config/collie-pack/compose.env
systemctl --user daemon-reload
systemctl --user enable --now collie-pack.service
```

For boot without an interactive login, enable user lingering through the machine's normal administrator process. This Quadlet starts the outbound-only relay only; use rootless Compose when enabling Whistle or a tunnel profile.

## SELinux and storage

The bind mounts in `compose.yml` use `:Z` so SELinux labels are private to this Compose project. Keep that on Fedora IoT and other enforcing SELinux systems. Do not share the same labeled data directory with another container. SQLite and the VAPID key are private persistent data; back them up together while CollieSocket is stopped. The Whistle provider keeps pending messages in memory, so provider restarts discard undelivered messages.
