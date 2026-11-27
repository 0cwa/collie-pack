# Hosted server

This route runs Pack's two existing sidecars as your own unprivileged user on an
always-online hosted Linux server. It does not use Docker, a phone VPN, root for
application installation, or an always-on local computer. It needs Python 3,
user systemd services that remain running after logout (usually configured by
hosting administrators via lingering), outbound Signal and HTTPS access, a
public DNS name, and an existing HTTPS reverse proxy with a valid certificate. In your normal server login,
check that `systemctl --user list-units` can reach the user manager and
`loginctl show-user "$USER" -p Linger` reports `Linger=yes` when the host uses
lingering. Ask the hosting administrator how services are kept alive if
lingering is unavailable. Pack writes units to `~/.config/systemd/user`.
Check `systemd-analyze --user unit-paths` if the user manager uses a custom
`XDG_CONFIG_HOME`. Use a login whose unit search path includes that directory.
The proxy must forward HTTP and long-lived streaming/WebSocket connections to
`127.0.0.1:18080` and disable access logs for this site, including request
paths and query strings. Configure TLS, firewall and proxy rate limits using
your host's existing administration process; those platform tasks can require
administrator assistance. Never expose ports 18080 or 18021 publicly.

The installer generates a private token required for subscriptions. Publishing stays open
so CollieSocket and other UnifiedPush senders can deliver using the endpoint URL.
Use distributor-generated high-entropy topics, protect enrollment
files and disable proxy request logging. The provider retains messages only in
memory, subject to limits and expiry; restarts lose undelivered messages. A
provider 2xx does not prove delivery to a phone. An internet-facing provider
can also be abused or exhausted; use proxy per-client rate limits and monitor it.

## Prepare and install

Build the sidecars on the server or a compatible Linux build machine from the
exact Pack pins, using the source repositories and Rust/OpenSSL prerequisites.
The current hosted pins are CollieSocket `f8db2525d9ea25661efd4903037cc3f2ecdbe918`
and the provider `04eef194746aaacc36e98807fe85e7497cf56f54`. With both source
repositories available locally, a Rust toolchain compatible with their pinned
sources, Git, a C compiler, OpenSSL development files and
`pkg-config`, build with:

```sh
./hosted/build-sidecars.sh /path/to/provider-repo /path/to/colliesocket-repo \
  /private/build-cache /private/output
```

Ensure the local repositories contain those commits (fetch the merged Socket
revision if needed). The script extracts the pinned commits and builds
with `cargo build --release --locked`. Set `CARGO_NET_OFFLINE=true` when the
dependencies are cached. If you build elsewhere, check that the target server
can load both binaries and their shared libraries.
Copy the resulting binaries to the server over a trusted channel. The binary
paths supplied below must be those builds; `pack-host` cannot attest their provenance.

Choose a dedicated HTTPS origin, for example `https://push.example.org`, and
configure its existing proxy to forward to the loopback provider. The origin
has no topic, path, credentials, query or fragment. Run from a trusted copy of
this repository on the server:

```sh
./hosted/pack-host install --origin https://push.example.org \
  --provider /private/build/collie-whistle --socket /private/build/colliesocket
systemctl --user daemon-reload
systemctl --user enable --now collie-pack-provider.service collie-pack-socket.service
systemctl --user status collie-pack-provider.service collie-pack-socket.service
```

Home paths containing `$`, `%`, whitespace, single or double quotes, or backslashes are not
supported by the generated systemd units. Check the home path before install.
Existing installs with `$` in their
home path need their unit `ExecStart` paths corrected (use `$$` for each literal
`$` in a systemd unit), followed by `systemctl --user daemon-reload` and a
restart.

The installer creates private state under `~/.local/share/collie-pack-host` and
two user units. It will not overwrite an existing install. The sender has no
HTTP registration server and only permits the configured HTTPS **origin**;
all topic paths on that origin are allowed by CollieSocket. Its readiness port
is loopback-only. The provider is loopback-only. Port conflicts must be resolved
before starting; change the provider port in its unit and your proxy together,
and change `ready_port` in the sender config if 18021 is in use.

### Subscriber authentication

Fresh installs generate a random `WHISTLE_TOKEN` in
`~/.local/share/collie-pack-host/provider.env` (mode 0600). The provider service
requires the file and checks for a nonempty token before starting. For isolated
loopback tests only, install with `--insecure-loopback-only` and leave proxy and
tunnel forwarding disabled. Keep all public routes authenticated.

For an existing installation, upgrade to the pinned provider first. If
`provider.env` is missing, create it without printing or overwriting a token:

```sh
(
  umask 077
  set -C
  provider_token=$(openssl rand -hex 32) || exit
  printf 'WHISTLE_TOKEN=%s\n' "$provider_token" > "$HOME/.local/share/collie-pack-host/provider.env"
)
```

In an existing provider unit or its drop-in, replace an optional
`EnvironmentFile=-…` setting with a required one and add the startup check.
Use a user-unit override if you maintain the generated unit separately:

```ini
[Service]
EnvironmentFile=
EnvironmentFile=%h/.local/share/collie-pack-host/provider.env
ExecStartPre=/bin/sh -ec 'test -n "$${WHISTLE_TOKEN}"'
```

Run `systemctl --user daemon-reload` and restart
`collie-pack-provider.service`. Restarts discard cached messages. Store the
token privately and share it with authorized subscribers only.

In ntfy Android, add a user for the exact server URL with any user name and the
token as the password. A custom `Authorization: Bearer <token>` header also
works. For an independent KUnifiedPush ntfy provider configuration, set
`AuthMethod=Bearer` and use the token as its secret. The HTTPS proxy must forward
the Authorization header and keep it out of logs. Keep the token out of the URL
and Collie enrollment. CollieSocket needs only the endpoint and retains its own
Authorization header for publishing.

Only JSON, SSE and WebSocket subscriptions, including polling, require the
token. Missing credentials return HTTP 403, and a wrong token returns HTTP 401.
Publishing, UnifiedPush discovery and health remain open. Keep proxy rate
limits in place. The provider does not rate-limit wrong token guesses.

Verify the public HTTPS origin with a throwaway topic name and no credentials:

```sh
curl -sS -w '\nHTTP %{http_code}\n' 'https://push.example.org/pack-auth-check/json?poll=1'
```

Expect HTTP 403 and error code `40301`. HTTP 200 means the provider is still
accepting anonymous subscriptions. Check the unit, file and restart before
relying on the token.

### Single-use QR pairing (primary)

Configure ntfy on the phone first. Create a fresh offer with CollieSocket under
the same service account and configuration used by the running sender. The
configured single HTTPS endpoint is advertised in the offer. CollieSocket
prints the JSON offer to stdout and the QR to stderr; keep the QR and session
ID private. Offers expire after 300 seconds by default (1–600 seconds) and are
single-use.

```sh
data="$HOME/.local/share/collie-pack-host"
"$data/bin/colliesocket" -c "$data/config.toml" pairing create \
  --host-label "My hosted Pack" --ttl-seconds 300 --qr
```

After the phone approves the host and seals its encrypted v3 request, pass the
exact request bytes to the local Socket command over stdin. Keep the returned
authenticated receipt; the command does not expose a public pairing route.

```sh
"$data/bin/colliesocket" -c "$data/config.toml" pairing submit --stdin \
  < /private/path/sealed-request.json
"$data/bin/colliesocket" -c "$data/config.toml" pairing status SESSION_ID
```

The [pairing v1 contract](https://github.com/0cwa/colliesocket/blob/f8db2525d9ea25661efd4903037cc3f2ecdbe918/contracts/pairing/v1/README.md)
defines offer trust, receipt verification, expiry, cancellation and input
bounds. The Collie Pack desktop UI is not part of this hosted flow.

For an encrypted account bridge, add `--intent add_receiver --account-id ACCOUNT`
to `pairing create` to invite another receiver. The phone also needs the bridge's
`device_id` from `enrollment status`. Run
`enrollment revoke --account-id ACCOUNT --receiver-id RECEIVER` with the same
configuration to remove one v4 receiver's push access. Back up the database
before the v4 upgrade. Older binaries cannot open the migrated database.
Real-phone linked-device acceptance remains open.

### Manual / air-gapped enrollment import

Configure the phone's ntfy distributor with the HTTPS origin and subscriber
credentials before exporting a Collie IM enrollment. Transfer the file privately to the server (for example with `scp`
over authenticated SSH), as a regular file owned by your server user, with
mode 0600 and one hard link. Symbolic links and FIFOs are rejected. Never paste
its contents into commands, URLs, tickets or logs. On the server run:

```sh
chmod 600 /private/path/enrollment.json
./hosted/pack-host import /private/path/enrollment.json
```

The import accepts the configured origin and the ntfy Android endpoint form
`/<topic>?up=1` only. The flag is required for encrypted binary payloads; do not
remove it or rewrite the exported enrollment. The import makes a mode-0600
temporary copy, invokes the sender's local import and removes the copy. Securely
remove the transferred original using your normal private-data disposal practice.
After an interrupted import inspect and remove any leftover files in `~/.local/share/collie-pack-host/incoming/`.
Only a real phone confirmation can establish end-to-end delivery; the import and
provider health check do not establish it. Endpoint changes on the same origin
can use the existing authenticated Signal update mechanism. A new origin needs
a coordinated configuration and phone enrollment update; do not broaden the
allowlist to `*`.

### Endpoint query policy

The hosted installer configures the merged [Socket query policy](https://github.com/0cwa/colliesocket/pull/23):

```toml
required_endpoint_queries = ["https://push.example.org/?up=1"]
```

For the configured origin, the sender requires exactly one decoded `up`
parameter with value `1` on state-changing private imports, authenticated
endpoint updates and sends. Other query parameters are permitted by the
sender; Pack's private importer accepts only its documented `?up=1` form.
The rule does not authorize a new origin; `allowed_endpoints` still controls
that. An exact replay of an earlier import can return its saved receipt without
revalidating the endpoint, so a successful replay alone does not confirm the
endpoint remains usable. The sender rechecks the policy when sending.

Existing installs must upgrade the sender and add the policy to their existing
configuration; the installer never overwrites it. Stop both services, back up
private state, install the reviewed hosted sender pin, and add the rule above
with the actual origin to `~/.local/share/collie-pack-host/config.toml`. Follow
the migration steps below before restarting. Do not add the rule while keeping
an older sender: it may silently ignore the setting. If an existing enrollment
lacks the required flag, re-export and privately import a compatible enrollment
using the contract's epoch and control-key rules. Verify phone confirmation;
a provider 2xx is not phone delivery.

## Phone and sender protocol reference

The authoritative wire formats for the hosted sender pin
`f8db2525d9ea25661efd4903037cc3f2ecdbe918` are the pinned
[pairing v1 contract](https://github.com/0cwa/colliesocket/blob/f8db2525d9ea25661efd4903037cc3f2ecdbe918/contracts/pairing/v1/README.md),
[v2 enrollment and control contract](https://github.com/0cwa/colliesocket/blob/f8db2525d9ea25661efd4903037cc3f2ecdbe918/contracts/encrypted-push/v2/README.md)
and [v3 ordered enrollment contract](https://github.com/0cwa/colliesocket/blob/f8db2525d9ea25661efd4903037cc3f2ecdbe918/contracts/encrypted-push/v3/README.md),
including their linked schemas, fixtures, status codes, fixed errors and replay
rules. The v3 introduction is stale: the hosted pin implements and advertises
v3; the contract text alone does not prove a particular deployment or phone.
The classic web-host request is a separate flow, not the private keyed import.

A keyed v2 import negotiates `[1,2]`; v3 requires `[1,2,3]`, a UUIDv4 request
ID and a positive, strictly ordered import sequence. Account UUIDs use canonical
lowercase UUID form and are not required to be v4. The private file contains
the linked-device credential, subscription endpoint and Web Push keys, instance,
epoch and control key; transfer and protect the entire file as a credential.
A current receipt, historical replay and an encrypted phone confirmation have
different meanings: match v3 events to the saved import ID, key ID, epoch and
account/device/instance context as specified in the v3 contract.

The v2 authenticated Signal control frame carries only the new endpoint,
`p256dh`, `auth` and epoch; the exact bytes, AES-GCM authenticated context,
linked-device routing, retry and `subscription_updated` confirmation rules are
in the pinned v2 contract. The hosted origin policy requires exactly one decoded
`up=1` on every accepted update and send. A rejected or forged control frame
is not an enrollment confirmation. Do not infer phone receipt from a server
receipt, Signal acknowledgement or provider 2xx.

The connector's absent-instance fallback in Android dependency 3.0.10 is
`default`, which may historically be shared across accounts; it is not account
identity. V3 key identity binds the exact instance as well as account and device.
Changing the instance can require a compatible migration or fresh enrollment;
follow the pinned epoch, fresh-key and retained-sequence rules rather than
silently resetting them. Coordinate any phone changes with its owner. These
contracts do not establish that cancellation retracts bytes already sent.

## Optional Collie Barkup

Barkup stores encrypted V2 backups for clients on the server itself. Build the
exact Barkup pin alongside or after the push binaries. The Barkup build uses
the same build-cache and output arguments as the push build.

```sh
./hosted/build-sidecars.sh --barkup /path/to/collie-barkup \
  /private/build-cache /private/output
./hosted/pack-host barkup install --binary /private/output/collie-barkup
systemctl --user daemon-reload
systemctl --user enable --now collie-pack-barkup.service
./hosted/pack-host barkup status
```

The installer expects the executable built from
[`c962bb08f352eb4fc450e0a1ec7bf3dc0fba39b2`](https://github.com/0cwa/collie-barkup/tree/c962bb08f352eb4fc450e0a1ec7bf3dc0fba39b2).
Keep TCP port `18082` free on IPv4 loopback before starting. Barkup listens at
`http://127.0.0.1:18082`. The Whistle proxy and tunnel should continue to target
the push provider only. Remote backup access requires a separate, deliberately
configured trusted TLS route.

Run `./hosted/pack-host barkup pair` from a private session once Barkup is
ready. The command prints a backup/v1 JSON offer with a loopback URL and a
single-use token valid for ten minutes. Keep the offer private and give it
only to a client on this server for redemption. The client receives its own
bearer credential after redemption. Barkup requires a paired device for
backup and restore. It uses the hashed credentials in its own state directory.
See the [pinned backup/v1 contract](https://github.com/0cwa/collie-barkup/blob/c962bb08f352eb4fc450e0a1ec7bf3dc0fba39b2/docs/SPEC.md)
for the redemption exchange.

Archives live under `~/.local/share/collie-pack-barkup/data` and pairing state
under `~/.local/share/collie-pack-barkup/state`. To disable Barkup and retain both
directories, run `systemctl --user disable --now collie-pack-barkup.service`.
Run the enable command again to resume. For upgrades, keep a protected copy of
both directories while Barkup is stopped. Re-run `barkup install` with the new
pinned binary, run `systemctl --user daemon-reload`, then restart the Barkup
unit if it was enabled. Re-running `barkup install` after a partial install
refreshes the binary and managed unit while retaining both directories. Keep
local unit settings in a systemd drop-in. The pinned service defaults to a
100 GiB storage limit and retains two finalized snapshots.

## Recovery, upgrade and uninstall

Check both user services and both readiness responses:

```sh
systemctl --user is-active collie-pack-provider.service collie-pack-socket.service
curl --fail https://push.example.org/v1/health
curl --fail http://127.0.0.1:18021/readyz  # use ready_port if changed
```

Expect `"healthy":true` from the TLS provider and `"ready":true` from the local
sender. Inspect `journalctl --user -u collie-pack-provider -u collie-pack-socket`
without sharing private data. The sender unit enables application warnings and the
connection module's information messages, including rejected Signal credentials.
The pinned sender logs provider HTTP failures by status without logging the
endpoint or response content. Quiet logs do not prove delivery. For an existing
installation created before this setting, add `Environment=RUST_LOG=warn,mollysocket::server::connections=info`
to the sender unit's `[Service]` section, then run `systemctl --user daemon-reload`
and `systemctl --user restart collie-pack-socket.service`. Confirm proxy streaming,
TLS, DNS, outbound Signal and user-service persistence after logout. If the provider restarts, its pending
messages are gone; the phone must reconnect and catch up through Signal. If
Signal credentials or enrollment are rejected, export and privately import a
fresh enrollment using the contract's epoch/key rules. Back up the stopped
sender's entire private state directory securely, including SQLite files; it
contains credentials and keys. Keep backups private and test restoration.

For an upgrade, build and verify the new pinned binaries and follow their
migration and rollback notes. Stop both services and make a private backup of
the entire install. Set `new_build` to the absolute directory containing the
new binaries. Replace the binaries while stopped, preserving their private
permissions, then migrate and start both services:

```sh
data="$HOME/.local/share/collie-pack-host"
install -m 700 "$new_build/collie-whistle" "$data/bin/provider" &&
  install -m 700 "$new_build/colliesocket" "$data/bin/colliesocket" &&
  "$data/bin/colliesocket" -c "$data/config.toml" migrate &&
  systemctl --user start collie-pack-provider.service collie-pack-socket.service
```

Check both readiness responses after the upgrade. A database migration may
prevent rollback; restoring the prior binary requires the matching pre-upgrade
backup. Do not overwrite a live SQLite database. For an incomplete first
install, stop and disable any units the installer created. Remove only the
newly created install and those unit files, run `systemctl --user daemon-reload`
if you removed units, then retry. A migration failure can leave private state
before creating any units.

To uninstall, disable and stop both services, remove the two unit files and
reload the user manager. The command removes the dedicated
`90-provider-token.conf` from the instructions above. If you put the token
setting in a custom override, remove its token directive before reloading and
preserve unrelated settings.

```sh
systemctl --user disable --now collie-pack-provider.service collie-pack-socket.service
rm -- "$HOME/.config/systemd/user/collie-pack-provider.service" \
  "$HOME/.config/systemd/user/collie-pack-socket.service"
drop_in="$HOME/.config/systemd/user/collie-pack-provider.service.d/90-provider-token.conf"
if [ -f "$drop_in" ]; then
  rm -- "$drop_in"
fi
systemctl --user daemon-reload
```
The private state and binaries remain in `~/.local/share/collie-pack-host` until
you explicitly remove them; deleting state also removes credentials and may
require re-enrollment. Remove the proxy site and DNS separately if no longer
needed.

## Use your own SSH relay

Use a stable provider hostname such as `push.example.org`. Point its DNS at
your sish relay. The relay forwards TLS by hostname on port 443. The certificate
and key stay with your local TLS proxy, which listens on `127.0.0.1:8443` and
forwards to the provider on `127.0.0.1:18080`. Use the same hostname in Pack’s
`--origin` and in your phone’s distributor. Enable subscriber authentication
before making the route public.

For a dedicated sish relay, enable SSH public-key authentication, SNI forwarding
on the HTTPS listener, and fixed ports and names. Allow port 443 for SNI and
turn off random ports, random subdomains, and SNI load balancing. Keep the relay
restricted to the operators you trust with that hostname. [sish setup](https://docs.ssi.sh/getting-started)

On the provider machine, follow the hosted install and configure your TLS proxy
for that hostname. Make a private SSH key for the tunnel, authorize its public
key on the relay, and pin the relay’s host key in
`~/.config/collie-pack/tunnel-known-hosts` through your normal trusted channel.
Copy [the example user service](collie-pack-tunnel.service.example) to
`~/.config/systemd/user/collie-pack-tunnel.service`. Replace the example hosts,
SSH user and port, key path, and local proxy port with yours, then run:

```sh
systemctl --user daemon-reload
systemctl --user enable --now collie-pack-tunnel.service
curl --fail https://push.example.org/v1/health
```

Verify the anonymous subscription check above returns HTTP 403. A reconnect
uses the same name and enrollment. A name collision fails the tunnel; resolve
the existing session rather than changing the phone’s URL. To retire the
tunnel, disable and stop its user service before removing the unit, key and DNS.

## Local integration check

With the two exact-pin binaries built, Python 3 and OpenSSL available, run:

```sh
PACK_TEST_SCRATCH=/private/scratch \
PACK_PROVIDER=/private/output/collie-whistle \
PACK_SOCKET=/private/output/colliesocket \
PACK_FIXTURE="$PWD/desktop/test/fixtures/enrollment-keyed-v3.json" \
  python3 hosted/integration.py
```

The test needs unused loopback ports 18080 and 18021. It installs into a
disposable home, imports a synthetic enrollment into the real sender, checks
sender readiness with Signal connections disabled and sends a real encrypted
synthetic wake from the pinned sender through a disposable HTTPS proxy to the
real provider. The test checks the 4,096 bytes received from the provider match the sender’s ciphertext and
that binary without `?up=1` is rejected. It checks the cache is empty after a
provider restart. The test proxy handles these short requests only; it does not verify a
production proxy's streaming configuration, systemd persistence, Signal
transport, or phone delivery. The temporary certificate and test state are
removed when the test exits. `hosted/test.py` additionally checks installer
failures with fake sidecars; set `PACK_TEST_SCRATCH` for that test too.

The same test exercises the installed query rule and checks `%75p=1`,
`up=1&x=0;up=0`, duplicate `up` names, and missing and valid flags against the
pinned provider through the local TLS proxy, which forwards the raw query
unchanged. A preexisting missing-flag import replays its old receipt after
policy activation, but a later send is blocked before the proxy. These checks
do not establish the behavior of other proxies, providers, authenticated
Signal updates or actual phone delivery.

Set `PACK_BARKUP=/private/output/collie-barkup` in the same test to also
exercise the optional backup service. Leave loopback ports 18082 and 18083
free. The fixture starts the generated Barkup unit's command and models the
user manager in its temporary home. It checks that the provider and sender
remain active during Barkup setup, restart and shutdown, and restores a
synthetic snapshot after disabling and re-enabling Barkup.

### Fake-Signal endpoint-update proof

The separate `hosted/signal-control-proof.py` reuses the pinned Socket source's
loopback TLS fake-Signal fixture and independent RFC 8291 decryptor. It needs
Python 3 with `cryptography`, the provider binary from `hosted/build-sidecars.sh`, and a **test-only**
Socket debug binary built from the exact hosted Socket pin. The test-only binary
is not suitable for installation: never use it with a real Signal account.

From a capped scratch filesystem, archive the pinned Socket revision and build
the test binary (set paths for your local repositories and scratch directory):

```sh
git -C /path/to/colliesocket archive f8db2525d9ea25661efd4903037cc3f2ecdbe918 \
  -o /private/scratch/socket.tar
mkdir /private/scratch/socket-source
tar -xf /private/scratch/socket.tar -C /private/scratch/socket-source
(cd /private/scratch/socket-source && \
  agent-heavy -- env RUSTFLAGS='--cfg colliesocket_test_signal' CARGO_PROFILE_DEV_DEBUG=0 \
  CARGO_INCREMENTAL=0 CARGO_TARGET_DIR=/private/scratch/target \
  cargo build --locked --features test-signal)
agent-heavy -- env PACK_TEST_SCRATCH=/private/scratch \
PACK_PROVIDER=/private/output/collie-whistle \
PACK_SOCKET=/private/scratch/target/debug/mollysocket \
PACK_SOCKET_ARCHIVE=/private/scratch/socket.tar \
  python3 hosted/signal-control-proof.py
```

The build and source directory must share the scratch filesystem's capacity
limit; the local proof was built in a 4 GiB-capped temporary filesystem. Use
`--offline` with Cargo when dependencies are cached. The archive must come from
`git archive` at the stated pin. The test checks that the binary implements
the test Signal override before starting the sender, but cannot
attest the binary's provenance: build it from that archive. A test build without
override settings can connect to production Signal; this proof supplies a loopback
override and synthetic credentials. It needs unused
loopback ports 18080 and 18021. Run it inside a network namespace or sandbox
with loopback and no external network. The proof launches both sidecars as
subprocesses and exercises the control path. Check systemd lifecycle separately
with the release binaries and generated user units.

The proof uses synthetic credentials and a local TLS fake Signal server. It
checks authenticated rejection of a missing `up=1`, rejection of a tampered
control frame, acceptance of a compatible update, and independently decrypts
the confirmation and subsequent wake fetched from the real provider through
the local TLS proxy. The Python polling client relaxes strict X.509 extension
checks for the fixture's disposable CA while still checking its chain and
hostname. This does not test a real Signal account, Android, a production
proxy, or phone delivery. Temporary test state is removed on exit.
