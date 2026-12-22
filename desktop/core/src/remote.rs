//! Reaching this computer's push provider from anywhere: the phone's ntfy app subscribes to a public HTTPS URL that
//! leads back to a dedicated Collie Whistle, which only answers subscribers holding its token.
//!
//! KDE can use a separate Whistle on loopback, without a token. The public one
//! listens on [`crate::paths::PUBLIC_WHISTLE_PORT`], and one of these routes carries it to the internet:
//!
//! * tuns.sh: `ssh -R` to pico.sh's hosted sish. TLS ends at tuns.sh. Pack holds its own SSH key and pins the host key.
//! * Cloudflare Tunnel: `cloudflared` with the token of a tunnel the user made in Cloudflare. TLS ends at Cloudflare.
//! * Tailscale Funnel: the user's own `tailscaled` (outside the sandbox) runs it. TLS ends on this computer.
//! * A URL the user already serves (own relay, port forward, LAN). Where TLS ends is up to them.
//!
//! A route never changes its public URL by itself: a name collision fails rather than picking another name.
use base64::{engine::general_purpose::STANDARD, Engine};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{ErrorKind, Read, Write},
    path::{Path, PathBuf},
    time::Duration,
};

const MAX_OBSERVATION_BYTES: usize = 16 * 1024;

// cloudflared decodes a base64 JSON credential before starting a named tunnel.
// Check the shape locally, without logging any fields or contacting the provider.
fn valid_cloudflare_token(value: &str) -> bool {
    #[derive(Deserialize)]
    struct Token {
        a: String,
        t: String,
        s: String,
    }
    if value.len() > 4096 {
        return false;
    }
    let Some(token) = STANDARD
        .decode(value)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Token>(&bytes).ok())
    else {
        return false;
    };
    !token.a.trim().is_empty()
        && token.t.len() == 36
        && token.t.bytes().enumerate().all(|(i, b)| match i {
            8 | 13 | 18 | 23 => b == b'-',
            _ => b.is_ascii_hexdigit(),
        })
        && STANDARD
            .decode(token.s)
            .is_ok_and(|bytes| !bytes.is_empty())
}

fn default_ssh_port() -> u16 {
    22
}

/// tuns.sh's host key, as pico.sh publishes it (https://pico.sh/host-keys).
pub const TUNS_HOST_KEY: &str =
    "tuns.sh ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIMiaQvp2pHxvQFzYYkv4+MIsP2Kh47gL00IZD/tLOMqy";

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Route {
    /// `https://{user}-{name}.tuns.sh`
    Tuns { user: String, name: String },
    /// Self-hosted sish SSH reverse tunnel with a strictly pinned host key.
    Sish {
        relay_host: String,
        #[serde(default = "default_ssh_port")]
        relay_port: u16,
        user: String,
        hostname: String,
        host_key: String,
    },
    /// A public hostname the user pointed at `http://127.0.0.1:18081` in their Cloudflare tunnel.
    Cloudflare { hostname: String },
    /// The node's `*.ts.net` name; the user runs `tailscale funnel` themselves.
    Funnel { hostname: String },
    /// Any HTTPS origin the user already serves.
    Url { url: String },
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum EndpointPolicy {
    #[default]
    SelfHostedOnly,
    AllowExternal,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct PublicConfig {
    #[serde(flatten)]
    pub route: Route,
    #[serde(default)]
    pub endpoint_policy: EndpointPolicy,
}

fn label_ok(s: &str, max: usize) -> bool {
    !s.is_empty()
        && s.len() <= max
        && !s.starts_with('-')
        && !s.ends_with('-')
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

fn hostname_ok(h: &str) -> bool {
    h.len() <= 253 && h.contains('.') && h.split('.').all(|l| label_ok(l, 63))
}

/// An HTTPS origin: no credentials, path (other than `/`), query or fragment. Returns it without a trailing slash.
pub fn https_origin(url: &str) -> Result<String, String> {
    let rest = url
        .trim()
        .strip_prefix("https://")
        .ok_or("Enter a URL starting with https://, such as https://push.example.org.")?;
    let host = rest.strip_suffix('/').unwrap_or(rest);
    let (name, port) = match host.rsplit_once(':') {
        Some((n, p)) => (n, Some(p)),
        None => (host, None),
    };
    if let Some(p) = port {
        if p.parse::<u16>().map_or(true, |p| p == 0) {
            return Err("Enter a valid port number between 1 and 65535.".into());
        }
    }
    if !hostname_ok(&name.to_ascii_lowercase()) || name != name.to_ascii_lowercase() {
        return Err(
            "Enter a lowercase HTTPS origin such as https://push.example.org, without a path or query.".into(),
        );
    }
    let port = port
        .and_then(|p| p.parse::<u16>().ok())
        .filter(|p| *p != 443);
    Ok(match port {
        Some(p) => format!("https://{name}:{p}"),
        None => format!("https://{name}"),
    })
}

fn ssh_user_ok(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && !s.starts_with('-')
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

impl Route {
    /// True for routes that authenticate to an SSH reverse-tunnel relay using Pack's Ed25519 key.
    pub fn uses_ssh(&self) -> bool {
        matches!(self, Route::Tuns { .. } | Route::Sish { .. })
    }

    /// Lower-case what may be lower-cased and refuse anything that could not be a stable public name.
    pub fn validated(self) -> Result<Route, String> {
        let lc = |s: String| s.trim().to_ascii_lowercase();
        let r = match self {
            Route::Tuns { user, name } => Route::Tuns {
                user: lc(user),
                name: lc(name),
            },
            Route::Sish {
                relay_host,
                relay_port,
                user,
                hostname,
                host_key,
            } => Route::Sish {
                relay_host: lc(relay_host),
                relay_port,
                user: user.trim().to_string(),
                hostname: lc(hostname),
                host_key: host_key.trim().to_string(),
            },
            Route::Cloudflare { hostname } => Route::Cloudflare {
                hostname: lc(hostname),
            },
            Route::Funnel { hostname } => Route::Funnel {
                hostname: lc(hostname),
            },
            Route::Url { url } => Route::Url {
                url: https_origin(&url)?,
            },
        };
        match &r {
            Route::Tuns { user, name } => {
                if !label_ok(user, 40) {
                    return Err(
                        "Enter your pico.sh username using lowercase letters, numbers, and hyphens."
                            .into(),
                    );
                }
                if !label_ok(name, 40) {
                    return Err(
                        "Tunnel names can use only lowercase letters, numbers, and hyphens.".into(),
                    );
                }
                if user.len() + 1 + name.len() > 63 {
                    return Err(
                        "The username and tunnel name together are too long (maximum 63 characters)."
                            .into(),
                    );
                }
            }
            Route::Sish {
                relay_host,
                relay_port,
                user,
                hostname,
                host_key,
            } => {
                if !hostname_ok(relay_host) {
                    return Err("Enter the SSH relay hostname, such as relay.example.org.".into());
                }
                if *relay_port == 0 {
                    return Err("Enter a valid SSH port between 1 and 65535.".into());
                }
                if !ssh_user_ok(user) {
                    return Err(
                        "Enter a valid SSH username using letters, numbers, dots, underscores, or hyphens."
                            .into(),
                    );
                }
                if !hostname_ok(hostname) {
                    return Err(
                        "Enter the stable public HTTPS hostname for this sish tunnel, such as push.example.org."
                            .into(),
                    );
                }
                if host_key.contains('\n')
                    || host_key.contains('\r')
                    || ssh_key::PublicKey::from_openssh(host_key).is_err()
                {
                    return Err(
                        "Enter the relay’s pinned OpenSSH host public key (for example: ssh-ed25519 AAAA...)."
                            .into(),
                    );
                }
            }
            Route::Cloudflare { hostname } => {
                if !hostname_ok(hostname)
                    || hostname.ends_with(".trycloudflare.com")
                    || hostname == "trycloudflare.com"
                {
                    return Err(
                        "Enter the stable public hostname you configured for this tunnel, such as push.example.org (quick trycloudflare.com URLs are not supported)."
                            .into(),
                    );
                }
            }
            Route::Funnel { hostname } => {
                if !hostname_ok(hostname) || !hostname.ends_with(".ts.net") {
                    return Err(
                        "Enter this computer’s Tailscale hostname ending in .ts.net.".into(),
                    );
                }
            }
            Route::Url { .. } => {}
        }
        Ok(r)
    }

    /// The server URL for the phone's ntfy app.
    pub fn public_url(&self) -> String {
        match self {
            Route::Tuns { user, name } => format!("https://{user}-{name}.tuns.sh"),
            Route::Sish { hostname, .. }
            | Route::Cloudflare { hostname }
            | Route::Funnel { hostname } => {
                format!("https://{hostname}")
            }
            Route::Url { url } => url.clone(),
        }
    }

    /// Who can read the traffic between the phone and the provider (pushes stay end-to-end encrypted either way).
    pub fn tls_ends(&self) -> &'static str {
        match self {
            Route::Tuns { .. } => "tuns.sh",
            Route::Sish { .. } => "Your SSH relay",
            Route::Cloudflare { .. } => "Cloudflare",
            Route::Funnel { .. } => "This computer",
            Route::Url { .. } => "Your proxy or relay",
        }
    }
}

/// Where a route's files live (all private, under the data directory).
#[derive(Clone, Debug)]
pub struct Files {
    pub dir: PathBuf,
}

impl Files {
    pub fn route(&self) -> PathBuf {
        self.dir.join("route.json")
    }
    /// The public Whistle's subscriber token: the password the phone's ntfy app sends.
    pub fn provider_token(&self) -> PathBuf {
        self.dir.join("provider.token")
    }
    pub fn ssh_key(&self) -> PathBuf {
        self.dir.join("tuns_ed25519")
    }
    pub fn known_hosts(&self) -> PathBuf {
        self.dir.join("known_hosts")
    }
    pub fn cloudflare_token(&self) -> PathBuf {
        self.dir.join("cloudflared.token")
    }
}

fn private_dir(p: &Path) -> Result<(), String> {
    crate::private::directory(p).map_err(|e| e.to_string())
}

/// Replace `path` with `data`, mode 0600, atomically.
pub(crate) fn write_private(path: &Path, data: &[u8]) -> Result<(), String> {
    let tmp = path.with_extension("tmp");
    let _ = fs::remove_file(&tmp);
    let mut f = crate::private::file_options()
        .create_new(true)
        .open(&tmp)
        .map_err(|e| format!("cannot create {}: {e}", tmp.display()))?;
    f.write_all(data)
        .and_then(|_| f.sync_all())
        .map_err(|e| e.to_string())?;
    fs::rename(&tmp, path).map_err(|e| format!("cannot write {}: {e}", path.display()))
}

pub(crate) fn random_hex(n: usize) -> Result<String, String> {
    let mut b = vec![0u8; n];
    getrandom::fill(&mut b).map_err(|e| format!("cannot read random bytes: {e}"))?;
    Ok(b.iter().map(|x| format!("{x:02x}")).collect())
}

impl Files {
    pub fn load(&self) -> Option<PublicConfig> {
        let text = fs::read_to_string(self.route()).ok()?;
        let mut config: PublicConfig = serde_json::from_str(&text).ok()?;
        config.route = config.route.validated().ok()?;
        Some(config)
    }

    /// Save `route`, making the provider token (once) and what the route needs: tuns.sh's pinned host key, or the
    /// Cloudflare token (required the first time, kept when `None` later).
    pub fn save(
        &self,
        route: &Route,
        cloudflare_token: Option<&str>,
        endpoint_policy: EndpointPolicy,
    ) -> Result<(), String> {
        private_dir(&self.dir)?;
        if let Route::Cloudflare { .. } = route {
            match cloudflare_token.map(str::trim).filter(|t| !t.is_empty()) {
                Some(t) => {
                    if !valid_cloudflare_token(t) {
                        return Err(
                            "That does not look like a Cloudflare tunnel token. Paste the token without spaces."
                                .into(),
                        );
                    }
                    write_private(&self.cloudflare_token(), t.as_bytes())?;
                }
                None if self.cloudflare_token().is_file() => {
                    // Validate the saved credential before replacing a working route.
                    self.read_cloudflare_token()?;
                }
                None => return Err("Paste the tunnel token from Cloudflare Zero Trust.".into()),
            }
        }
        match route {
            Route::Tuns { .. } => {
                write_private(&self.known_hosts(), format!("{TUNS_HOST_KEY}\n").as_bytes())?;
            }
            Route::Sish {
                relay_host,
                relay_port,
                host_key,
                ..
            } => {
                let canonical = ssh_key::PublicKey::from_openssh(host_key)
                    .map_err(|_| "Invalid SSH host key.".to_string())?
                    .to_openssh()
                    .map_err(|e| format!("cannot encode SSH host key: {e}"))?;
                let host_pattern = if *relay_port == 22 {
                    relay_host.clone()
                } else {
                    format!("[{relay_host}]:{relay_port}")
                };
                write_private(
                    &self.known_hosts(),
                    format!("{host_pattern} {canonical}\n").as_bytes(),
                )?;
            }
            _ => {}
        }
        if self.provider_token_value().is_none() {
            write_private(&self.provider_token(), random_hex(32)?.as_bytes())?;
        }
        write_private(
            &self.route(),
            serde_json::to_string(&PublicConfig {
                route: route.clone(),
                endpoint_policy,
            })
            .unwrap()
            .as_bytes(),
        )
    }

    fn read_cloudflare_token(&self) -> Result<String, String> {
        fs::read_to_string(self.cloudflare_token())
            .ok()
            .filter(|t| valid_cloudflare_token(t))
            .ok_or_else(|| "The saved Cloudflare tunnel token is missing or invalid. Edit settings and paste the token again.".into())
    }

    /// Forget the route. The provider token and SSH key stay, so choosing the route again keeps the phone's login
    /// and pico.sh's authorized key. The Cloudflare token goes: it lets anyone run that tunnel.
    pub fn clear(&self) -> Result<(), String> {
        for p in [self.route(), self.cloudflare_token()] {
            match fs::remove_file(&p) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(format!("cannot remove {}: {e}", p.display())),
            }
        }
        Ok(())
    }

    pub fn provider_token_value(&self) -> Option<String> {
        fs::read_to_string(self.provider_token())
            .ok()
            .map(|t| t.trim().to_string())
            .filter(|t| !t.is_empty())
    }

    /// Pack's own Ed25519 SSH key for tuns.sh / sish, generated in pure Rust on first use.
    /// Returns the OpenSSH public key line to add to pico.sh or a self-hosted sish relay.
    pub fn ensure_ssh_key(&self) -> Result<String, String> {
        private_dir(&self.dir)?;
        let key = self.ssh_key();
        let pubkey = key.with_extension("pub");
        if !key.is_file() {
            let _ = fs::remove_file(&pubkey);
            let mut private = ssh_key::PrivateKey::random(
                &mut getrandom::rand_core::UnwrapErr(getrandom::SysRng),
                ssh_key::Algorithm::Ed25519,
            )
            .map_err(|e| format!("cannot generate SSH key: {e}"))?;
            private.set_comment("collie-pack-tunnel");
            let pem = private
                .to_openssh(ssh_key::LineEnding::LF)
                .map_err(|e| format!("cannot encode SSH private key: {e}"))?;
            let public_line = private
                .public_key()
                .to_openssh()
                .map_err(|e| format!("cannot encode SSH public key: {e}"))?;
            write_private(&key, pem.as_bytes())?;
            write_private(&pubkey, format!("{public_line}\n").as_bytes())?;
            return Ok(public_line);
        }
        let private = ssh_key::PrivateKey::read_openssh_file(&key)
            .map_err(|e| format!("cannot read {}: {e}", key.display()))?;
        let public_line = private
            .public_key()
            .to_openssh()
            .map_err(|e| format!("cannot encode SSH public key: {e}"))?;
        let existing_pub = fs::read_to_string(&pubkey).ok();
        if existing_pub.as_deref().map(str::trim) != Some(public_line.as_str()) {
            write_private(&pubkey, format!("{public_line}\n").as_bytes())?;
        }
        Ok(public_line)
    }
}

/// The command that carries the public provider out, or `None` when something outside Pack does it.
pub struct TunnelCommand {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub envs: Vec<(String, String)>,
}

pub fn tunnel_command(
    route: &Route,
    files: &Files,
    ssh: &Path,
    cloudflared: &Path,
    local_port: u16,
) -> Result<Option<TunnelCommand>, String> {
    tunnel_command_with_tunnel(route, files, None, ssh, cloudflared, local_port)
}

/// Build the tunnel sidecar command, preferring `pack-tunnel` when `tunnel` is provided
/// (always required on Android; optional on desktop with fallback to system `ssh`).
pub fn tunnel_command_with_tunnel(
    route: &Route,
    files: &Files,
    tunnel: Option<&Path>,
    ssh: &Path,
    cloudflared: &Path,
    local_port: u16,
) -> Result<Option<TunnelCommand>, String> {
    Ok(match route {
        Route::Tuns { user, name } => Some(ssh_tunnel_command(
            "tuns.sh",
            22,
            Some(user.as_str()),
            name,
            files,
            tunnel,
            ssh,
            local_port,
            false,
        )?),
        Route::Sish {
            relay_host,
            relay_port,
            user,
            hostname,
            ..
        } => {
            // Standard `sish --domain <relay_host>` appends `.<relay_host>` to the requested
            // remote bind name, so send just the subdomain label when `hostname` is a direct
            // child of `relay_host`; keep the full FQDN for custom `--bind-hosts` domains.
            let suffix = format!(".{relay_host}");
            let remote_bind = hostname
                .strip_suffix(&suffix)
                .filter(|sub| !sub.is_empty() && !sub.contains('.'))
                .unwrap_or(hostname.as_str());
            Some(ssh_tunnel_command(
                relay_host,
                *relay_port,
                Some(user.as_str()),
                remote_bind,
                files,
                tunnel,
                ssh,
                local_port,
                true,
            )?)
        }
        Route::Cloudflare { .. } => {
            let token = files.read_cloudflare_token()?;
            Some(TunnelCommand {
                program: cloudflared.to_path_buf(),
                args: vec!["tunnel".into(), "--no-autoupdate".into(), "run".into()],
                // In the environment rather than the arguments, so other processes cannot read it in `ps`.
                envs: vec![("TUNNEL_TOKEN".into(), token.trim().to_string())],
            })
        }
        Route::Funnel { .. } | Route::Url { .. } => None,
    })
}

#[allow(clippy::too_many_arguments)]
fn ssh_tunnel_command(
    host: &str,
    port: u16,
    user: Option<&str>,
    remote_host: &str,
    files: &Files,
    tunnel: Option<&Path>,
    ssh: &Path,
    local_port: u16,
    explicit_ssh_user_port: bool,
) -> Result<TunnelCommand, String> {
    if let Some(tunnel_bin) = tunnel {
        let user = user.filter(|u| !u.is_empty()).unwrap_or("collie");
        return Ok(TunnelCommand {
            program: tunnel_bin.to_path_buf(),
            args: vec![
                "--host".into(),
                host.into(),
                "--port".into(),
                port.to_string(),
                "--user".into(),
                user.into(),
                "--identity".into(),
                files.ssh_key().display().to_string(),
                "--known-hosts".into(),
                files.known_hosts().display().to_string(),
                "--remote-bind".into(),
                format!("{remote_host}:80"),
                "--local-addr".into(),
                format!("127.0.0.1:{local_port}"),
                "--keepalive-interval".into(),
                "30".into(),
                "--keepalive-max".into(),
                "3".into(),
                "--connect-timeout".into(),
                "20".into(),
            ],
            envs: vec![],
        });
    }
    if cfg!(target_os = "android") {
        return Err(
            "Pack’s SSH tunnel binary (pack-tunnel) is not configured for this route.".into(),
        );
    }
    let o = |s: &str| ["-o".to_string(), s.to_string()];
    // `-F /dev/null`: no user or system ssh_config can change where this connects or which key it offers.
    let mut args = vec![
        "-F".to_string(),
        "/dev/null".to_string(),
        "-N".to_string(),
        "-T".to_string(),
        "-i".to_string(),
    ];
    args.push(files.ssh_key().display().to_string());
    if explicit_ssh_user_port {
        args.push("-p".into());
        args.push(port.to_string());
        if let Some(user) = user.filter(|u| !u.is_empty()) {
            args.push("-l".into());
            args.push(user.into());
        }
    }
    for opt in [
        "IdentitiesOnly=yes".to_string(),
        "BatchMode=yes".to_string(),
        "StrictHostKeyChecking=yes".to_string(),
        format!("UserKnownHostsFile={}", files.known_hosts().display()),
        "GlobalKnownHostsFile=/dev/null".to_string(),
        // A taken name must fail, never fall back to another URL.
        "ExitOnForwardFailure=yes".to_string(),
        "ServerAliveInterval=30".to_string(),
        "ServerAliveCountMax=3".to_string(),
        "ConnectTimeout=20".to_string(),
        "LogLevel=ERROR".to_string(),
    ] {
        args.extend(o(&opt));
    }
    args.push("-R".into());
    args.push(format!("{remote_host}:80:127.0.0.1:{local_port}"));
    args.push(host.into());
    Ok(TunnelCommand {
        program: ssh.to_path_buf(),
        args,
        envs: vec![],
    })
}

/// What [`check`] found at the public URL.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Check {
    /// Legacy compatibility flag: Whistle-shaped health JSON was observed at the configured URL.
    pub reachable: bool,
    /// Legacy compatibility flag: the expected anonymous-denial JSON was observed at the configured URL.
    /// This response alone does not prove Whistle identity or authenticated subscriber access.
    pub subscribers_need_token: bool,
    pub detail: String,
    /// Stable, typed observations for callers that understand the expanded diagnostics contract.
    #[serde(default)]
    pub health_result: String,
    #[serde(default)]
    pub anonymous_result: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub route_identity: Option<crate::proto::RouteIdentity>,
    #[serde(default)]
    pub superseded: bool,
}

/// Bounded HTTP/HTTPS observation using pure-Rust `ureq` + `rustls` (respecting `SSL_CERT_FILE` if set).
struct Observation {
    status: Option<u16>,
    body: Vec<u8>,
    redirect: Option<String>,
    failure: Option<String>,
}

pub(crate) fn tls_config_for(
    ssl_cert_file: Option<&Path>,
) -> Result<ureq::tls::TlsConfig, &'static str> {
    let root_certs = match ssl_cert_file {
        Some(path) => {
            let pem = fs::read(path).map_err(|_| "tls_failure")?;
            let mut certs = Vec::new();
            for item in ureq::tls::parse_pem(&pem) {
                let item = item.map_err(|_| "tls_failure")?;
                if let ureq::tls::PemItem::Certificate(cert) = item {
                    certs.push(cert.to_owned());
                }
            }
            if certs.is_empty() {
                return Err("tls_failure");
            }
            ureq::tls::RootCerts::new_with_certs(&certs)
        }
        None => ureq::tls::RootCerts::WebPki,
    };
    // Use `ring` rather than `aws-lc-rs` so pack-core cross-compiles cleanly to Android without CMake.
    #[allow(deprecated)]
    let provider = rustls::crypto::ring::default_provider();
    Ok(ureq::tls::TlsConfig::builder()
        .provider(ureq::tls::TlsProvider::Rustls)
        .unversioned_rustls_crypto_provider(std::sync::Arc::new(provider))
        .root_certs(root_certs)
        .build())
}

fn classify_ureq_error(error: &ureq::Error) -> &'static str {
    match error {
        ureq::Error::Timeout(_) => "timeout",
        ureq::Error::Rustls(_) | ureq::Error::Tls(_) | ureq::Error::Pem(_) => "tls_failure",
        ureq::Error::TooManyRedirects | ureq::Error::RedirectFailed => "redirect",
        ureq::Error::BodyExceedsLimit(_) => "response_too_large",
        ureq::Error::Io(io) if matches!(io.kind(), ErrorKind::TimedOut | ErrorKind::WouldBlock) => {
            "timeout"
        }
        _ => "transport_failure",
    }
}

fn observe(url: &str, timeout: Duration, ssl_cert_file: Option<&Path>) -> Observation {
    let clamped = Duration::from_secs(timeout.as_secs().clamp(1, 30));
    let tls_config = match tls_config_for(ssl_cert_file) {
        Ok(cfg) => cfg,
        Err(failure) => {
            return Observation {
                status: None,
                body: vec![],
                redirect: None,
                failure: Some(failure.into()),
            };
        }
    };
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .max_redirects(0)
        .max_redirects_will_error(false)
        .http_status_as_error(false)
        .proxy(None)
        .timeout_global(Some(clamped))
        .timeout_connect(Some(clamped))
        .tls_config(tls_config)
        .build()
        .into();
    let mut response = match agent.get(url).call() {
        Ok(resp) => resp,
        Err(error) => {
            return Observation {
                status: None,
                body: vec![],
                redirect: None,
                failure: Some(classify_ureq_error(&error).into()),
            };
        }
    };
    let status = response.status().as_u16();
    let redirect = response
        .headers()
        .get("location")
        .and_then(|v| v.to_str().ok())
        .filter(|s| !s.is_empty())
        .map(|loc| {
            let resolved = url::Url::parse(url)
                .ok()
                .and_then(|base| base.join(loc).ok())
                .map(|u| u.to_string());
            sanitize_redirect(resolved.as_deref().unwrap_or(loc))
        });
    if let Some(len) = response
        .headers()
        .get("content-length")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<usize>().ok())
    {
        if len > MAX_OBSERVATION_BYTES {
            return Observation {
                status: None,
                body: vec![],
                redirect: None,
                failure: Some("response_too_large".into()),
            };
        }
    }
    let mut body = Vec::with_capacity(MAX_OBSERVATION_BYTES.min(4096));
    let read_result = response
        .body_mut()
        .as_reader()
        .take((MAX_OBSERVATION_BYTES + 1) as u64)
        .read_to_end(&mut body);
    if let Err(io) = read_result {
        let failure = if matches!(io.kind(), ErrorKind::TimedOut | ErrorKind::WouldBlock) {
            "timeout"
        } else {
            "transport_failure"
        };
        return Observation {
            status: None,
            body: vec![],
            redirect: None,
            failure: Some(failure.into()),
        };
    }
    if body.len() > MAX_OBSERVATION_BYTES {
        return Observation {
            status: None,
            body: vec![],
            redirect: None,
            failure: Some("response_too_large".into()),
        };
    }
    Observation {
        status: Some(status),
        body,
        redirect,
        failure: None,
    }
}

fn sanitize_redirect(value: &str) -> String {
    url::Url::parse(value)
        .ok()
        .map(|mut u| {
            let _ = u.set_username("");
            let _ = u.set_password(None);
            u.set_query(None);
            u.set_fragment(None);
            format!("{}{}", u.origin().ascii_serialization(), u.path())
        })
        .unwrap_or_else(|| "another location".into())
}

fn json_bool(body: &[u8], key: &str, expected: bool) -> bool {
    serde_json::from_slice::<serde_json::Value>(body)
        .ok()
        .and_then(|v| v.get(key).and_then(|x| x.as_bool()))
        .is_some_and(|v| v == expected)
}

fn whistle_forbidden(body: &[u8]) -> bool {
    serde_json::from_slice::<serde_json::Value>(body)
        .ok()
        .is_some_and(|v| {
            v.get("code").and_then(|x| x.as_u64()) == Some(40301)
                && v.get("http").and_then(|x| x.as_u64()) == Some(403)
                && v.get("error").and_then(|x| x.as_str()) == Some("forbidden")
        })
}

/// Check the route from the outside, as the phone would reach it.
pub fn check(public_url: &str, timeout: Duration) -> Result<Check, String> {
    let ssl_cert_file = std::env::var_os("SSL_CERT_FILE")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from);
    check_with_ca(public_url, timeout, ssl_cert_file.as_deref())
}

fn check_with_ca(
    public_url: &str,
    timeout: Duration,
    ssl_cert_file: Option<&Path>,
) -> Result<Check, String> {
    let parsed =
        url::Url::parse(public_url).map_err(|_| "The saved route URL is invalid.".to_owned())?;
    let local_fixture = parsed.scheme() == "http"
        && parsed.username().is_empty()
        && parsed.password().is_none()
        && parsed.path() == "/"
        && parsed.query().is_none()
        && parsed.fragment().is_none()
        && match parsed.host() {
            Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
            Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
            Some(url::Host::Domain(host)) => host == "localhost",
            None => false,
        };
    if !local_fixture && https_origin(public_url).is_err() {
        return Err("Route checks require a validated HTTPS origin. HTTP is allowed only for a loopback test fixture.".into());
    }
    let health = observe(&format!("{public_url}/v1/health"), timeout, ssl_cert_file);
    // A throwaway topic: nobody subscribes to it, and the answer only depends on the token.
    let anon = observe(
        &format!("{public_url}/pack-auth-check/json?poll=1"),
        timeout,
        ssl_cert_file,
    );
    let health_ok = health.status == Some(200) && json_bool(&health.body, "healthy", true);
    let reachable = health_ok;
    let subscribers_need_token = anon.status == Some(403) && whistle_forbidden(&anon.body);
    let health_result = if let Some(failure) = health.failure.as_deref() {
        failure
    } else if health_ok {
        "healthy"
    } else if health.status.is_none() {
        health.failure.as_deref().unwrap_or("no_http_response")
    } else if health.status == Some(302) || health.status.is_some_and(|c| (300..400).contains(&c)) {
        "redirect"
    } else if health.status == Some(200) {
        "unexpected_health_response"
    } else {
        "unexpected_health_status"
    }
    .to_owned();
    let anonymous_result = if let Some(failure) = anon.failure.as_deref() {
        failure
    } else if subscribers_need_token {
        "whistle_denied_anonymous"
    } else if anon.status == Some(200) {
        "anonymous_allowed"
    } else if anon.status == Some(401) {
        "auth_challenge"
    } else if anon.status == Some(403) {
        "ambiguous_forbidden"
    } else if anon.status.is_none() {
        anon.failure.as_deref().unwrap_or("no_http_response")
    } else if anon.status.is_some_and(|c| (300..400).contains(&c)) {
        "redirect"
    } else {
        "unexpected_status"
    }
    .to_owned();
    let detail = match (health_result.as_str(), anonymous_result.as_str()) {
        ("healthy", "whistle_denied_anonymous") => "Pack received the expected Whistle health and anonymous-denial responses at the configured URL. This does not establish phone delivery; use Test my push in Collie IM.".into(),
        (_, "redirect") => format!("The configured URL redirected to {}. Check the HTTPS route and proxy configuration.", anon.redirect.as_deref().or(health.redirect.as_deref()).unwrap_or("another location")),
        (_, "tls_failure") | ("tls_failure", _) => "TLS verification failed while checking the configured URL. Check the certificate and HTTPS proxy.".into(),
        (_, "timeout") | ("timeout", _) => "The route check timed out. Check DNS, the tunnel or proxy, and try again.".into(),
        (_, "anonymous_allowed") => "The configured URL accepted an anonymous subscription. Check that the proxy points to Pack’s protected Whistle listener on port 18081.".into(),
        (_, "ambiguous_forbidden") => "The URL returned HTTP 403, but not Whistle’s expected response. A proxy or access page may have generated it; check proxy routing.".into(),
        (_, "auth_challenge") => "The URL returned HTTP 401. Check whether a proxy login is intercepting the Whistle route.".into(),
        (_, "transport_failure") | ("transport_failure", _) => "Could not connect to the configured URL. Check DNS, the tunnel or proxy, then try again.".into(),
        ("response_too_large", _) | (_, "response_too_large") => "The configured route returned a response larger than the diagnostics limit. Check the proxy response.".into(),
        ("unexpected_health_response", _) => "The health endpoint returned HTTP 200 with an unexpected body. Check that the URL reaches Collie Whistle.".into(),
        ("unexpected_health_status", _) => format!("The health endpoint returned HTTP {} instead of the expected Whistle response. Check the route and proxy.", health.status.unwrap_or(0)),
        _ => format!("Health was {}; anonymous subscription check was {}. Check the route and proxy configuration.", health_result.replace('_', " "), anonymous_result.replace('_', " ")),
    };
    Ok(Check {
        reachable,
        subscribers_need_token,
        detail,
        health_result,
        anonymous_result,
        route_identity: None,
        superseded: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn files() -> (tempfile::TempDir, Files) {
        let d = tempfile::tempdir().unwrap();
        let f = Files {
            dir: d.path().join("remote"),
        };
        (d, f)
    }

    fn test_credential() -> String {
        STANDARD
            .encode(br#"{"a":"test","t":"12345678-1234-1234-1234-123456789abc","s":"dGVzdA=="}"#)
    }
    #[test]
    fn routes_validate_and_give_stable_urls() {
        let t = Route::Tuns {
            user: " Alice ".into(),
            name: "collie".into(),
        }
        .validated()
        .unwrap();
        assert_eq!(t.public_url(), "https://alice-collie.tuns.sh");
        assert_eq!(t.tls_ends(), "tuns.sh");
        assert!(Route::Tuns {
            user: "a".into(),
            name: "x_y".into()
        }
        .validated()
        .is_err());
        assert!(Route::Tuns {
            user: "".into(),
            name: "x".into()
        }
        .validated()
        .is_err());

        let c = Route::Cloudflare {
            hostname: "Push.Example.org".into(),
        }
        .validated()
        .unwrap();
        assert_eq!(c.public_url(), "https://push.example.org");
        assert!(Route::Cloudflare {
            hostname: "https://x.org".into()
        }
        .validated()
        .is_err());

        assert!(Route::Funnel {
            hostname: "box.tail1234.ts.net".into()
        }
        .validated()
        .is_ok());
        assert!(Route::Funnel {
            hostname: "box.example.org".into()
        }
        .validated()
        .is_err());

        let u = Route::Url {
            url: "https://push.example.org:8443/".into(),
        }
        .validated()
        .unwrap();
        assert_eq!(u.public_url(), "https://push.example.org:8443");
        for bad in [
            "http://push.example.org",
            "https://push.example.org/path",
            "https://u:p@push.example.org",
            "https://push.example.org?x=1",
            "https://push.example.org:0",
        ] {
            assert!(Route::Url { url: bad.into() }.validated().is_err(), "{bad}");
        }
    }

    #[test]
    fn saving_keeps_secrets_private_and_the_token_stable() {
        let (_d, f) = files();
        let tuns = Route::Tuns {
            user: "alice".into(),
            name: "collie".into(),
        };
        f.save(&tuns, None, EndpointPolicy::SelfHostedOnly).unwrap();
        assert_eq!(f.load().map(|c| c.route), Some(tuns.clone()));
        let token = f.provider_token_value().unwrap();
        assert_eq!(token.len(), 64);
        assert_eq!(
            fs::read_to_string(f.known_hosts()).unwrap(),
            format!("{TUNS_HOST_KEY}\n")
        );
        for p in [f.route(), f.provider_token(), f.known_hosts()] {
            assert_eq!(
                fs::metadata(&p).unwrap().permissions().mode() & 0o777,
                0o600,
                "{p:?}"
            );
        }
        assert_eq!(
            fs::metadata(&f.dir).unwrap().permissions().mode() & 0o777,
            0o700
        );

        // Cloudflare needs its token the first time, then keeps it.
        let cf = Route::Cloudflare {
            hostname: "push.example.org".into(),
        };
        assert!(f.save(&cf, None, EndpointPolicy::SelfHostedOnly).is_err());
        write_private(&f.cloudflare_token(), &[0xff]).unwrap();
        assert!(f.save(&cf, None, EndpointPolicy::SelfHostedOnly).is_err());
        assert_eq!(
            f.load().map(|c| c.route),
            Some(tuns),
            "a failed save changes nothing"
        );
        assert!(f
            .save(
                &cf,
                Some("bad token with spaces"),
                EndpointPolicy::SelfHostedOnly
            )
            .is_err());
        for invalid in ["printable-garbage", "eyJhIjoiYiJ9"] {
            write_private(&f.cloudflare_token(), invalid.as_bytes()).unwrap();
            assert!(f.save(&cf, None, EndpointPolicy::SelfHostedOnly).is_err());
            assert!(f
                .save(&cf, Some(invalid), EndpointPolicy::SelfHostedOnly)
                .is_err());
        }
        let credential = test_credential();
        f.save(
            &cf,
            Some(&format!(" {credential} ")),
            EndpointPolicy::SelfHostedOnly,
        )
        .unwrap();
        assert_eq!(
            fs::read_to_string(f.cloudflare_token()).unwrap(),
            credential
        );
        f.save(&cf, None, EndpointPolicy::SelfHostedOnly).unwrap();
        assert_eq!(
            f.provider_token_value().unwrap(),
            token,
            "the phone's password survives route changes"
        );

        f.clear().unwrap();
        assert!(f.load().is_none());
        assert!(!f.cloudflare_token().exists());
        assert_eq!(f.provider_token_value().unwrap(), token);
        f.clear().unwrap();
    }

    #[test]
    fn tunnel_commands() {
        let (_d, f) = files();
        let tuns = Route::Tuns {
            user: "alice".into(),
            name: "collie".into(),
        };
        f.save(&tuns, None, EndpointPolicy::SelfHostedOnly).unwrap();
        let c = tunnel_command(&tuns, &f, Path::new("ssh"), Path::new("cf"), 18081)
            .unwrap()
            .unwrap();
        let args = c.args.join(" ");
        assert!(
            args.contains("-R collie:80:127.0.0.1:18081 tuns.sh"),
            "{args}"
        );
        assert!(args.contains("StrictHostKeyChecking=yes"));
        assert!(args.starts_with("-F /dev/null "));
        assert!(args.contains("ExitOnForwardFailure=yes"));
        assert!(args.contains(&format!("UserKnownHostsFile={}", f.known_hosts().display())));

        // When pack-tunnel is available, use it for tuns.sh and self-hosted sish.
        let pt = tunnel_command_with_tunnel(
            &tuns,
            &f,
            Some(Path::new("/jni/libpack_tunnel.so")),
            Path::new("ssh"),
            Path::new("cf"),
            18081,
        )
        .unwrap()
        .unwrap();
        assert_eq!(pt.program, PathBuf::from("/jni/libpack_tunnel.so"));
        let pt_args = pt.args.join(" ");
        assert!(pt_args.contains("--host tuns.sh"));
        assert!(pt_args.contains("--port 22"));
        assert!(pt_args.contains("--user alice"));
        assert!(pt_args.contains("--remote-bind collie:80"));
        assert!(pt_args.contains("--local-addr 127.0.0.1:18081"));
        assert!(pt_args.contains(&format!("--known-hosts {}", f.known_hosts().display())));

        let sish_key = TUNS_HOST_KEY.strip_prefix("tuns.sh ").unwrap();
        let sish = Route::Sish {
            relay_host: "Relay.Example.org".into(),
            relay_port: 2222,
            user: "alice".into(),
            hostname: "Push.Example.org".into(),
            host_key: sish_key.into(),
        }
        .validated()
        .unwrap();
        assert_eq!(sish.public_url(), "https://push.example.org");
        assert_eq!(sish.tls_ends(), "Your SSH relay");
        f.save(&sish, None, EndpointPolicy::SelfHostedOnly).unwrap();
        assert!(fs::read_to_string(f.known_hosts())
            .unwrap()
            .starts_with("[relay.example.org]:2222 ssh-ed25519 "));
        let sish_cmd = tunnel_command_with_tunnel(
            &sish,
            &f,
            Some(Path::new("/jni/libpack_tunnel.so")),
            Path::new("ssh"),
            Path::new("cf"),
            18081,
        )
        .unwrap()
        .unwrap();
        let sish_args = sish_cmd.args.join(" ");
        assert!(sish_args.contains("--host relay.example.org"));
        assert!(sish_args.contains("--port 2222"));
        assert!(sish_args.contains("--remote-bind push.example.org:80"));

        let cf = Route::Cloudflare {
            hostname: "push.example.org".into(),
        };
        let credential = test_credential();
        f.save(&cf, Some(&credential), EndpointPolicy::SelfHostedOnly)
            .unwrap();
        let c = tunnel_command(&cf, &f, Path::new("ssh"), Path::new("cf"), 18081)
            .unwrap()
            .unwrap();
        assert_eq!(c.args, ["tunnel", "--no-autoupdate", "run"]);
        assert_eq!(c.envs, [("TUNNEL_TOKEN".to_string(), credential.clone())]);
        assert!(!c.args.iter().any(|a| a.contains(&credential)));

        let funnel = Route::Funnel {
            hostname: "box.t.ts.net".into(),
        };
        assert!(
            tunnel_command(&funnel, &f, Path::new("ssh"), Path::new("cf"), 18081)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn ssh_key_is_made_once_in_pure_rust() {
        let (_d, f) = files();
        let first = f.ensure_ssh_key().unwrap();
        assert!(
            first.starts_with("ssh-ed25519 ") && first.ends_with(" collie-pack-tunnel"),
            "{first}"
        );
        assert_eq!(f.ensure_ssh_key().unwrap(), first);
        assert_eq!(
            fs::metadata(f.ssh_key()).unwrap().permissions().mode() & 0o777,
            0o600
        );
        // Verify the generated private key parses cleanly as an OpenSSH Ed25519 key matching the public key.
        let parsed = ssh_key::PrivateKey::read_openssh_file(f.ssh_key()).unwrap();
        assert_eq!(parsed.public_key().to_openssh().unwrap(), first);
    }

    fn spawn_http_fixture(
        responses: Vec<(&'static str, Vec<u8>)>,
        delay: Duration,
    ) -> (String, std::thread::JoinHandle<()>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = std::thread::spawn(move || {
            for (head, body) in responses {
                let Ok((mut stream, _)) = listener.accept() else {
                    break;
                };
                let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                let mut req = [0u8; 1024];
                let _ = stream.read(&mut req);
                if !delay.is_zero() {
                    std::thread::sleep(delay);
                }
                let _ = stream.write_all(head.as_bytes());
                let _ = stream.write_all(&body);
                let _ = stream.flush();
            }
        });
        (format!("http://{addr}"), handle)
    }

    #[test]
    fn check_reads_health_and_the_token_guard() {
        let (base, server) = spawn_http_fixture(
            vec![
                (
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 16\r\nConnection: close\r\n\r\n",
                    br#"{"healthy":true}"#.to_vec(),
                ),
                (
                    "HTTP/1.1 403 Forbidden\r\nContent-Type: application/json\r\nContent-Length: 45\r\nConnection: close\r\n\r\n",
                    br#"{"code":40301,"http":403,"error":"forbidden"}"#.to_vec(),
                ),
            ],
            Duration::ZERO,
        );
        let c = check(&base, Duration::from_secs(2)).unwrap();
        server.join().unwrap();
        assert!(c.reachable && c.subscribers_need_token, "{c:?}");

        let (base, server) = spawn_http_fixture(
            vec![
                (
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 16\r\nConnection: close\r\n\r\n",
                    br#"{"healthy":true}"#.to_vec(),
                ),
                (
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n",
                    b"{}".to_vec(),
                ),
            ],
            Duration::ZERO,
        );
        let c = check(&base, Duration::from_secs(2)).unwrap();
        server.join().unwrap();
        assert!(c.reachable && !c.subscribers_need_token);
        assert!(c.detail.contains("accepted an anonymous"), "{c:?}");

        // Closed loopback port -> transport_failure.
        let unused_port = {
            let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            l.local_addr().unwrap().port()
        };
        let c = check(
            &format!("http://127.0.0.1:{unused_port}"),
            Duration::from_secs(1),
        )
        .unwrap();
        assert!(
            !c.reachable && c.health_result == "transport_failure",
            "{c:?}"
        );

        assert!(check("http://example.com", Duration::from_secs(1))
            .unwrap_err()
            .contains("loopback test fixture"));
    }

    #[test]
    fn check_classifies_proxy_tls_timeout_redirect_and_bounded_body() {
        let (base, server) = spawn_http_fixture(
            vec![
                (
                    "HTTP/1.1 200 OK\r\nContent-Length: 18\r\nConnection: close\r\n\r\n",
                    b"<html>proxy</html>".to_vec(),
                ),
                (
                    "HTTP/1.1 403 Forbidden\r\nContent-Length: 20\r\nConnection: close\r\n\r\n",
                    b"<html>blocked</html>".to_vec(),
                ),
            ],
            Duration::ZERO,
        );
        let c = check(&base, Duration::from_secs(2)).unwrap();
        server.join().unwrap();
        assert_eq!(c.health_result, "unexpected_health_response");
        assert_eq!(c.anonymous_result, "ambiguous_forbidden");

        let (base, server) = spawn_http_fixture(
            vec![
                (
                    "HTTP/1.1 302 Found\r\nLocation: https://other.example/path?token=dummy#frag\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                    vec![],
                ),
                (
                    "HTTP/1.1 302 Found\r\nLocation: https://other.example/path?token=dummy#frag\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                    vec![],
                ),
            ],
            Duration::ZERO,
        );
        let c = check(&base, Duration::from_secs(2)).unwrap();
        server.join().unwrap();
        assert_eq!(c.health_result, "redirect");
        assert_eq!(c.anonymous_result, "redirect");
        assert!(c.detail.contains("https://other.example/path"));
        assert!(!c.detail.contains("dummy") && !c.detail.contains("frag"));

        // Invalid SSL_CERT_FILE fails closed with tls_failure.
        let d = tempfile::tempdir().unwrap();
        let bad_ca = d.path().join("bad-ca.pem");
        fs::write(&bad_ca, b"not a pem certificate").unwrap();
        let c = check_with_ca(
            "https://example.invalid",
            Duration::from_secs(1),
            Some(&bad_ca),
        )
        .unwrap();
        assert_eq!(c.health_result, "tls_failure");

        // Oversized body without Content-Length (Connection: close streaming) triggers response_too_large.
        let (base, server) = spawn_http_fixture(
            vec![
                (
                    "HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n",
                    vec![b'x'; 30_000],
                ),
                (
                    "HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n",
                    vec![b'x'; 30_000],
                ),
            ],
            Duration::ZERO,
        );
        let c = check(&base, Duration::from_secs(2)).unwrap();
        server.join().unwrap();
        assert_eq!(c.health_result, "response_too_large");

        // Slow server triggers timeout within wall-time limit.
        let (base, _server) = spawn_http_fixture(
            vec![(
                "HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n",
                b"{}".to_vec(),
            )],
            Duration::from_secs(4),
        );
        let started = std::time::Instant::now();
        let obs = observe(&format!("{base}/v1/health"), Duration::from_secs(1), None);
        assert_eq!(obs.failure.as_deref(), Some("timeout"));
        assert!(
            started.elapsed() < Duration::from_secs(3),
            "timeout must bound wall time"
        );
    }

    #[test]
    fn legacy_check_json_keeps_its_original_fields_and_defaults_new_ones() {
        let check: Check = serde_json::from_str(
            r#"{"reachable":true,"subscribers_need_token":true,"detail":"old client"}"#,
        )
        .unwrap();
        assert!(check.reachable && check.subscribers_need_token);
        assert_eq!(check.route_identity, None);
        assert!(!check.superseded);
        assert!(check.health_result.is_empty() && check.anonymous_result.is_empty());
    }
}
