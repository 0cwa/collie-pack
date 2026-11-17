# Hosted server

This route runs Pack's two existing sidecars as your own unprivileged user on an
always-online hosted Linux server. It does not use Docker, a phone VPN, root for
application installation, or an always-on local computer. It needs Python 3,
user systemd services that remain running after logout (usually configured by
hosting administrators via lingering), outbound Signal and HTTPS access, a
public DNS name, and an existing HTTPS reverse proxy with a valid certificate.
The proxy must forward HTTP and long-lived streaming/WebSocket connections to
`127.0.0.1:18080` and disable access logs for this site, including request
paths and query strings. Configure TLS, firewall and proxy rate limits using
your host's existing administration process; those platform tasks can require
administrator assistance. Never expose ports 18080 or 18021 publicly.

The provider has **no authentication**: anyone who knows a topic can read or
publish to it. Use distributor-generated high-entropy topics, protect enrollment
files and disable proxy request logging. The provider retains messages only in
memory, subject to limits and expiry; restarts lose undelivered messages. A
provider 2xx does not prove delivery to a phone. An internet-facing provider
can also be abused or exhausted; use proxy per-client rate limits and monitor it.

## Prepare and install

Build the sidecars on the server or a compatible Linux build machine from the
exact Pack pins, using the source repositories and Rust/OpenSSL prerequisites.
The current pins are CollieSocket `f1a729d2e6e93df70f1985354106fce2b18bbb37`
and the provider `e6890310308d17bda77d420580a35f098c781f56`. With both source repositories available locally, a Rust toolchain compatible
with their pinned sources, Git, a C compiler, OpenSSL development files and
`pkg-config`, build with:

```sh
./hosted/build-sidecars.sh /path/to/provider-repo /path/to/colliesocket-repo \
  /private/build-cache /private/output
```

The script extracts the pinned commits from the local repositories and builds
with `cargo build --release --locked`; Cargo may download missing dependencies.
Copy the resulting binaries to the server over a trusted channel. The binary paths supplied below
must be those builds; `pack-host` cannot attest their provenance.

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

Home paths containing `$`, `%`, whitespace, quotes or backslashes are not
supported by the generated systemd units. Existing installs with `$` in their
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

Point the phone's ntfy distributor at that HTTPS origin and export a Collie IM
enrollment. Transfer the file privately to the server (for example with `scp`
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
can use the existing authenticated Signal update mechanism. The pinned sender
checks the origin of those updates but cannot enforce the topic or `up=1` query;
use the ntfy distributor, and recheck compatibility if the distributor changes.
An incompatible later update can prevent encrypted delivery even after a valid
import; this installation cannot detect or repair that case automatically. The
[pinned sender's control path](https://github.com/0cwa/colliesocket/blob/f1a729d2e6e93df70f1985354106fce2b18bbb37/src/ws/signalwebsocket.rs)
validates the updated endpoint and its allowed origin, but does not require the
ntfy query flag. The [v2 contract](https://github.com/0cwa/colliesocket/blob/f1a729d2e6e93df70f1985354106fce2b18bbb37/contracts/encrypted-push/v2/README.md)
requires a confirmation through the new endpoint; a provider 2xx alone is not
phone confirmation. If the provider returns 400 for binary without the flag,
[pinned sender handling](https://github.com/0cwa/colliesocket/blob/f1a729d2e6e93df70f1985354106fce2b18bbb37/src/push.rs)
classifies that attempt as permanent failure, removes the queued event, and may
emit no failure warning. A new origin needs a coordinated configuration and phone
enrollment update; do not broaden the allowlist to `*`.

### Proposed endpoint query policy

Socket [draft PR #23](https://github.com/0cwa/colliesocket/pull/23) proposes
an opt-in origin-specific rule checked on state-changing imports, authenticated
updates and sends. An exact replay of an earlier import can return its saved
receipt without revalidating the endpoint; send-time checks still apply. For this
hosted origin, the proposed sender configuration is:

```toml
required_endpoint_queries = ["https://push.example.org/?up=1"]
```

The rule requires exactly one decoded `up` parameter with value `1` on
matching origins; it permits unrelated query parameters. It does not allow a
new origin: `allowed_endpoints` still controls that. Pack's private importer
continues to accept only its documented `?up=1` endpoint form. The proposed
sender also logs provider failures by HTTP status without logging endpoint or
response contents.

**Provisional:** PR #23 is under security review, and the hosted build remains
pinned to the older sender. The prepared installer switch stays disabled. The
older sender does not enforce this setting. Do not rely on adding it to an existing configuration; it is only safe to enable after
an appropriately reviewed and merged sender has been pinned and verified.
Until then the endpoint-update limitation above still applies. After a reviewed
upgrade, back up state, replace the sender, add the rule with your actual
origin, restart the service, and verify an incompatible update is rejected.

## Recovery, upgrade and uninstall

Check both user services and `curl --fail https://push.example.org/v1/health`.
Inspect `journalctl --user -u collie-pack-provider -u collie-pack-socket` without
sharing private data. The sender unit enables application warnings and the
connection module's information messages, including rejected Signal credentials.
The pinned sender does not log every unsuccessful provider response, so quiet
logs do not prove delivery. For an existing installation created before this
setting, add `Environment=RUST_LOG=warn,mollysocket::server::connections=info`
to the sender unit's `[Service]` section, then run `systemctl --user daemon-reload`
and `systemctl --user restart collie-pack-socket.service`. Confirm proxy streaming,
TLS, DNS, outbound Signal and user-service persistence after logout. If the provider restarts, its pending
messages are gone; the phone must reconnect and catch up through Signal. If
Signal credentials or enrollment are rejected, export and privately import a
fresh enrollment using the contract's epoch/key rules. Back up the stopped
sender's entire private state directory securely, including SQLite files; it
contains credentials and keys. Keep backups private and test restoration.

For an upgrade, stop both services, make a private backup, build and verify the
new pinned binaries, and follow their migration and rollback notes. Replace the
binaries while stopped, run `~/.local/share/collie-pack-host/bin/colliesocket -c
~/.local/share/collie-pack-host/config.toml migrate`, then start the services and
check them. A database migration may prevent rollback; restoring the prior
binary requires the matching pre-upgrade backup. Do not overwrite a live SQLite
database. For an incomplete first install, stop/disable any units and remove
only the newly created install and unit files before retrying.

To uninstall, disable and stop both services with `systemctl --user disable --now
collie-pack-provider.service collie-pack-socket.service`, remove the two named
unit files in `~/.config/systemd/user`, then run `systemctl --user daemon-reload`.
The private state and binaries remain in `~/.local/share/collie-pack-host` until
you explicitly remove them; deleting state also removes credentials and may
require re-enrollment. Remove the proxy site and DNS separately if no longer
needed.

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
sender readiness and sends a real encrypted synthetic wake from the pinned
sender through a disposable HTTPS proxy to the real provider. The test checks
the 4,096 bytes received from the provider match the sender’s ciphertext and
that binary without `?up=1` is rejected. It checks the cache is empty after a
provider restart. The test proxy handles these short requests only; it does not verify a
production proxy's streaming configuration, systemd persistence, Signal
transport, or phone delivery. The temporary certificate and test state are
removed when the test exits. `hosted/test.py` additionally checks installer
failures with fake sidecars; set `PACK_TEST_SCRATCH` for that test too.

For local evaluation of the **unreviewed** policy only, pass
`PACK_PROVISIONAL_QUERY_POLICY=1` to the same integration command and set
`PACK_SOCKET` to a locally built Socket PR #23 candidate. This adds the rule
only to disposable test configuration; it does not change a hosted install or
the Pack pin. The TLS test proxy passes the raw query to the pinned provider.
The parity checks cover `%75p=1`, `up=1&x=0;up=0`, duplicate `up` names, and
missing and valid flags. A preexisting missing-flag import replays its old
receipt after policy activation, but a later send is blocked before the proxy.
The checks do not establish the behavior of other proxies, providers,
authenticated Signal updates or actual phone delivery.
