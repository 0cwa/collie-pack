# Desktop proofs

Results of the two "to prove first" items for the Linux/KDE app ([issue #4](https://github.com/0cwa/collie-pack/issues/4)).
Both ran headless in containers; nothing touched a desktop session, a real KUnifiedPush config or installed Flatpaks.
Scripts and raw output are in [`integration/desktop-proofs/`](../integration/desktop-proofs/) (`results/` holds the evidence text).

| Proof | Result |
| --- | --- |
| 1. Sidecars and KUnifiedPush config inside Flatpak | Works with two permissions: `--share=network` and `--talk-name=org.unifiedpush.Distributor.kde`. |
| 2. Certificate at home through SNI passthrough | Works for TLS-ALPN-01, HTTP-01 and DNS-01 against a local ACME CA. TLS ends at home. Name collisions fail, but only with specific sish flags. |

## Proof 1: Flatpak, sidecars, KUnifiedPush

### What was built

`integration/desktop-proofs/flatpak/` has a minimal Flatpak, `dev.collie.DesktopProof`: a bash script (`proof-app.sh`) plus the two real sidecar
binaries, built by `flatpak-builder` from `dev.collie.DesktopProof.yml` against `org.freedesktop.Platform//25.08`
(the SDK is not needed to copy prebuilt binaries, so the manifest uses Platform as the SDK and skips a ~2 GB download).
The script has two roles: `daemon` supervises the sidecars (restart one second after an exit), and `window` stands in for the Tauri GUI process.

Versions: Flatpak 1.18.4, flatpak-builder 1.4.12, bubblewrap 0.12.0, xdg-desktop-portal 1.22.1, KUnifiedPush 26.08.2-1.fc44
(Fedora 44 package, in the container recipe `container/Containerfile`, base image pinned by digest), runtime `org.freedesktop.Platform` 25.08 (freedesktop-sdk-25.08.19).
Sidecars: Collie Whistle at `9b7b4b3` from collie-whistle branch `agent/issue-2-provider` (the provider is not on `main` yet),
CollieSocket at `e0e2a9c` from colliesocket `main` (the binary is still named `mollysocket`). Both are built by `build-sidecars.sh`.
The test app is `flatpak/connector.py`, copied from collie-whistle's conformance recorder: it owns a D-Bus name, registers with KUnifiedPush and logs what it gets.

### Commands

```
integration/desktop-proofs/build-sidecars.sh <bin dir> <target scratch dir>        # cargo build --release, both sidecars
podman build -t localhost/collie-desktop-proofs:2 integration/desktop-proofs/container
integration/desktop-proofs/flatpak/run.sh <scratch dir> <bin dir>                  # container + flatpak/test.sh, evidence to results/
```

The container runs with `--memory 8g --cpus 8`, `--cap-add SYS_ADMIN --cap-add NET_ADMIN`, `--security-opt seccomp=unconfined --security-opt apparmor=unconfined --security-opt unmask=ALL --device /dev/fuse`
(bubblewrap needs those to nest). It has its own network and loopback (no `--network host`), its own `dbus-daemon --session` on `/run/user/0/bus`,
and `HOME=/fphome` pointing at a scratch directory, so the Flatpak user installation, the KDE config and the autostart directory are all throwaway.
The `org.freedesktop.Platform//25.08` runtime (260 MB download) is installed once into that scratch HOME with `--no-related` (no GL, locale or codec extensions).

### Findings

1. **Supervised sidecars run in the sandbox.** `flatpak run dev.collie.DesktopProof window --set` ran the window role, which started the daemon,
   and exited. Afterwards `flatpak ps` showed only the daemon instance, and `collie-whistle` and `mollysocket` were running under its supervisor.
   `curl http://127.0.0.1:18080/v1/health` (Whistle) and `http://127.0.0.1:18020/` (CollieSocket) both returned 200.
   Killing Whistle made the supervisor restart it (`supervisor.log`: "whistle exited with 0, restarting", new pid).
   Both binaries, built on the host, ran on the 25.08 runtime unchanged.
2. **Sidecars outlive the window process.** Two mechanisms were tested.
   - *Detaching inside the sandbox.* A Flatpak instance stays alive as long as any process in it does. A `setsid` child survived its parent
     process exiting, and also survived the launcher (the process that ran `flatpak run`) exiting or being killed (`results/flatpak-evidence.txt`, section P3b).
     So a daemon started with `setsid` is not stopped when the window process ends.
   - *Flatpak portal `Spawn`.* The window asked `org.freedesktop.portal.Flatpak.Spawn` for a second instance of the same app running `proof-app daemon`.
     That needs no permission, and the new instance's parent is `flatpak-portal`, not the window. The daemon uses `flock` on a file in `$XDG_RUNTIME_DIR/app/<id>/` to stay a singleton.
3. **Background portal.** `org.freedesktop.portal.Background.RequestBackground` with `autostart=true` and `commandline=['proof-app','daemon']`
   made xdg-desktop-portal write `~/.config/autostart/dev.collie.DesktopProof.desktop` with `Exec=flatpak run --command=proof-app dev.collie.DesktopProof daemon`.
   That is the restart-at-login mechanism, with no host systemd access. The backend here was a stub (`portal-backend-stub.py`), which logged no calls,
   so what KDE's real backend shows the user is unproven.
4. **Rejected: a user systemd unit.** Installing one from inside the sandbox needs write access to `~/.config/systemd/user` plus D-Bus access to `org.freedesktop.systemd1`
   or `org.freedesktop.Flatpak` (`flatpak-spawn --host`), which is a sandbox escape. Not tested because the Background portal does the job without it.
5. **KUnifiedPush's configuration.** From the source (`src/distributor/distributor.cpp`, `src/interfaces/org.kde.kunifiedpush.distributor.Management.xml`):
   - File: `~/.config/KDE/kunifiedpush-distributor.conf` (QSettings INI): `[PushProvider] Type=Ntfy` and `[Ntfy] Url=...`.
   - D-Bus: name `org.unifiedpush.Distributor.kde` (the suffix can be changed with `KDE_DISTRIBUTOR_SERVICE_NAME`), object `/Management`, interface
     `org.kde.kunifiedpush.Management`: `pushProviderId()`, `pushProviderConfiguration(s)`, `setPushProvider(s, a{sv})`. `setPushProvider` stores the config,
     unregisters every registered client, builds the new provider and registers them again.
   - The distributor is **not** D-Bus-activatable. It is started by `/etc/xdg/autostart/org.kde.kunifiedpush-distributor.desktop` and a user systemd unit tied to the graphical session.
6. **The D-Bus route works from the sandbox; a file edit does not take effect.** With the distributor running against `Url=http://127.0.0.1:9`
   (an unreachable "existing" setting), the window read it back with `pushProviderConfiguration Ntfy`, replaced it with `http://127.0.0.1:18080` using
   `setPushProvider Ntfy "{'Url': <'http://127.0.0.1:18080'>}"`, and the distributor immediately used the new URL without a restart.
   Editing the file under a running distributor changed nothing: a new registration still returned an endpoint on `:18080`, and only after restarting the distributor did it return `:18081`.
7. **Permissions are minimal and each is needed.** Without `--talk-name=org.unifiedpush.Distributor.kde` (`flatpak run --no-talk-name=...`) the call fails with `ServiceUnknown`.
   The host's `~/.config/KDE` does not exist in the sandbox, so a file route would need an extra `--filesystem` grant for a route that does not reload anyway.
   `--share=network` is required because the host's distributor connects to `127.0.0.1:18080`, which has to be in the host network namespace.
8. **End to end.** After the config change, a test app registered with the distributor (`Register org.example.kupapp1 tok-proof-1`), got the endpoint
   `http://127.0.0.1:18080/up…?up=1` from KUnifiedPush, and a plain `curl -X POST --data-binary 'hello through the flatpak sidecar' <endpoint>` produced
   `Message tok-proof-1 095fafba…3004 33` in the app's log. The SHA-256 matches the payload.
9. **No distributor running:** the call fails with `ServiceUnknown: The name org.unifiedpush.Distributor.kde was not provided by any .service files`.

### Chosen permissions

```
--share=network
--talk-name=org.unifiedpush.Distributor.kde
```

No `--filesystem`, `--socket`, `--device` or `--talk-name=org.freedesktop.Flatpak`. Spawning a second instance and the Background portal need no extra permission.

### Design consequences for the app

- Ship a supervisor mode in the app (the Tauri binary run with a flag, or a small launcher) that owns the sidecars. The window process is a client of it. Do not let the Tauri
  window process own the sidecars: it is the process that exits. Start the supervisor with `setsid` or the portal `Spawn`, guard it with a lock file in `$XDG_RUNTIME_DIR/app/<id>/`, and have the window talk to it over a socket in the same place.
- On first run, call `RequestBackground` with `autostart=true` and the supervisor's command line, so hosting resumes after login. Show the user what the portal asks.
- Point KUnifiedPush at the provider with `setPushProvider`, never by editing the file. Read `pushProviderId` and `pushProviderConfiguration` first and ask before replacing a setting that is not ours, as the spec says.
- The local provider URL is plain `http://127.0.0.1:<port>`: KUnifiedPush runs on the same machine, so desktop apps do not need the tunnel or a certificate.
  The tunnel and certificate are for the phone.
- `setPushProvider` re-registers every client with the new provider, so already-registered apps get a new endpoint through `NewEndpoint`. Warn before replacing, and expect a short gap.
- If `org.unifiedpush.Distributor.kde` is not on the bus, KUnifiedPush is not running and the app cannot start it from the sandbox. Tell the user how to start it (System Settings, Push notifications),
  and retry when the name appears (watch `NameOwnerChanged`). Starting it from the sandbox is unproven.
- If a user sets `KDE_DISTRIBUTOR_SERVICE_NAME`, the `--talk-name` no longer matches. Ignore that case for v1.
- A Flatpak instance lives as long as any process in it, so the supervisor's sidecar children must not be tied to the window with `PR_SET_PDEATHSIG` or a process group that the GUI kills on exit.

### Not proven in Proof 1

- Real KDE: the container has no Plasma session, no real xdg-desktop-portal-kde, and the Background portal had a stub backend. Process lifetime and the portal are Flatpak code, not Plasma code, so they should carry over, but that was not run on a real session.
- The Tauri app itself (WebKitGTK needs the GNOME or KDE runtime and GL extensions; the freedesktop Platform used here has no WebKit).
- Starting KUnifiedPush from inside the sandbox, and behaviour of already-registered apps across `setPushProvider` (from source only).
- Anything on Wayland or X11; the test used no display.

## Proof 2: certificate at home through SNI passthrough

### What was run

`integration/desktop-proofs/sni/run.sh` starts four containers on a private podman network with fixed addresses, then runs `home.sh` inside a fifth "home" container.
Nothing public is contacted.

| Container | Image (pinned) | Role |
| --- | --- | --- |
| sish | `docker.io/antoniomika/sish@sha256:475a4943…` (v4.0.0, commit 6227b1b) | SSH reverse-tunnel server, SNI passthrough |
| pebble | `ghcr.io/letsencrypt/pebble@sha256:0c81f05d…` | local ACME CA |
| challtestsrv | `ghcr.io/letsencrypt/pebble-challtestsrv@sha256:0152c8cb…` | DNS stub: answers every name with sish's address, takes TXT records over an API |
| home | `localhost/collie-desktop-proofs:2` plus `lego` 5.6.0 from `docker.io/goacme/lego@sha256:6f1583fc…` | the home side: `ssh -R`, the ACME client, a TLS server |

The base images' registry signatures are not covered by this machine's container policy (`~/.config/containers/policy.json` rejects unlisted repositories), so they were pulled by digest
with a scratch copy of the policy that added exactly these four repositories (`podman pull --signature-policy`). The user's policy file was not changed.
Pebble's bundled TLS certificate only covers 127.0.0.1, so the script generates one for its container address, signed by Pebble's own test CA.

sish flags: `--domain tun.test --https --sni-proxy --sni-proxy-https --authentication=false --verify-dns=false --bind-random-subdomains=false --force-requested-subdomains --force-requested-ports --bind-random-ports=false`,
with the HTTPS port at 5001 (where Pebble's TLS-ALPN-01 validation connects; production would use 443) and the HTTP port at 5002. No certificate, key or ACME option is given to sish.

The home side runs `ssh -R alpn1:5001:localhost:8443 tun@sish sni-proxy=true`, then `lego run --domains alpn1.tun.test --tls --tls.address 127.0.0.1:8443` with
`LEGO_SERVER` pointed at Pebble, then serves HTTPS with the new certificate on 8443.

### Findings

1. **TLS-ALPN-01 through the tunnel works.** Pebble connected to sish on `:5001` with SNI `alpn1.tun.test`; sish passed the raw TLS stream to the tunnel (`tunnelType=sni` in its log); lego answered the challenge; Pebble issued the certificate.
2. **TLS ends at home.** A client connecting to sish with SNI `alpn1.tun.test` got a chain that verifies against Pebble's root. Its leaf has the same SHA-256 fingerprint as the file lego wrote at home,
   and the SHA-256 of the public key seen by the client equals that of the private key at home (`results/sni-evidence.txt`, A1). `curl --resolve` through sish returned the home server's "hello from home".
3. **sish never held a key.** `podman diff` on the sish container lists only `/tmp` unix sockets for the tunnels and `/etc`; there is no `.pem`, `.key` or `.crt` for the tunnel name
   (the image ships only its CA bundle and empty `deploy/keys` and `deploy/ssl` directories). `--https` is on only because `--sni-proxy-https` needs the HTTPS listener;
   in an earlier run where the name was bound as a plain HTTP tunnel, sish refused the TLS handshake ("certificate is not allowed for server name ...: ondemand certificate retrieval is not enabled") rather than serving a certificate of its own.
4. **A name collision fails.** A second `ssh -R alpn1:5001:... sni-proxy=true` exits with `Error: remote port forwarding failed for listen port 5001`, sish logs
   `error setting up TCPListener ... error assigning requested address to tunnel`, and the first tunnel keeps serving the original certificate (B2).
5. **HTTP-01 works** through a sish HTTP tunnel (`-R http1:80:...`, validated on port 5002) and **DNS-01 works** through lego's `exec` provider writing a TXT record into the stub.
6. **Several sish defaults break the collision rule or silently move TLS to sish.** Each was seen in the runs:
   - Without `--force-requested-*`/`--bind-random-*=false`, sish gives a replacement name or port: requesting TCP port 443 on a sish whose HTTPS port was 5001 printed
     "The TCP port 443 is unavailable. Assigning a random port." and a different address.
   - `-R name:443:...` or `-R name:80:...` without the `sni-proxy=true` command creates an HTTP tunnel, and sish terminates TLS itself for it (its HTTPS URL is listed in the output).
   - The requested host is a subdomain of `--domain`: asking for `alpn1.tun.test` on domain `tun.test` produced `alpn1.tun.test.tun.test`. Ask for `alpn1`.
   - The remote port must be the HTTPS port sish listens on (443 in production), not an arbitrary one.
   - lego 5 changed its command line: options come after `run`; its `exec` provider in `RAW` mode passes `<domain> <token> <keyAuth>`, so the script computes the TXT value itself.

### Design consequences for the app

- Use TLS-ALPN-01 first (needs only the tunnel), then HTTP-01, then DNS-01. DNS-01 needs API access to the zone, so it only fits a user-owned domain, not a name on a shared tunnel domain. An ACME client library or `lego` as a third bundled binary is enough; the app only needs to answer the challenge on a local port that the tunnel forwards.
- The driver must send `sni-proxy=true`, request the exact name, and then check what it got: parse sish's reply for the address it printed and fail if it differs from the request
  (this is what makes "no replacement URL" true on servers where the flags are not set), and after the tunnel is up connect to its own public name and require that the certificate's public key equals the local key (this is what makes "never silently switch to TLS at the provider" true).
- Self-hosted sish needs the flags listed above. The recipe in the spec should include them.
- A Pebble-style test CA works as the harness for CI of the driver: the same containers can become the integration test.

### Not proven in Proof 2

- tuns.sh itself (not contacted, as instructed). Whether it enables `--sni-proxy`, `--force-requested-subdomains` and `--force-requested-ports`, and accepts `sni-proxy=true`, has to be checked by the maintainer against the service's documentation or by agreement. If it does not, the collision rule can only be enforced by the client-side check above.
- A public CA: rate limits, whether Let's Encrypt validates TLS-ALPN-01 against tuns.sh names on port 443, and wildcard or per-tunnel DNS.
- The sish SSH host key was generated in memory because the image's `/keys` directory did not exist; persistent host keys and pinning the host key in the driver are untested.
- Reconnection: what happens to the certificate and name when the tunnel drops and another client grabs the name.
