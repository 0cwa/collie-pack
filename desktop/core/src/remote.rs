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
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, OpenOptions},
    io::{Read, Write},
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::Duration,
};

/// tuns.sh's host key, as pico.sh publishes it (https://pico.sh/host-keys).
pub const TUNS_HOST_KEY: &str =
    "tuns.sh ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIMiaQvp2pHxvQFzYYkv4+MIsP2Kh47gL00IZD/tLOMqy";

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Route {
    /// `https://{user}-{name}.tuns.sh`
    Tuns { user: String, name: String },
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

impl Route {
    /// Lower-case what may be lower-cased and refuse anything that could not be a stable public name.
    pub fn validated(self) -> Result<Route, String> {
        let lc = |s: String| s.trim().to_ascii_lowercase();
        let r = match self {
            Route::Tuns { user, name } => Route::Tuns {
                user: lc(user),
                name: lc(name),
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
            Route::Cloudflare { hostname } | Route::Funnel { hostname } => {
                format!("https://{hostname}")
            }
            Route::Url { url } => url.clone(),
        }
    }

    /// Who can read the traffic between the phone and the provider (pushes stay end-to-end encrypted either way).
    pub fn tls_ends(&self) -> &'static str {
        match self {
            Route::Tuns { .. } => "tuns.sh",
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
    fs::create_dir_all(p).map_err(|e| format!("cannot create {}: {e}", p.display()))?;
    fs::set_permissions(p, fs::Permissions::from_mode(0o700)).map_err(|e| e.to_string())
}

/// Replace `path` with `data`, mode 0600, atomically.
pub(crate) fn write_private(path: &Path, data: &[u8]) -> Result<(), String> {
    let tmp = path.with_extension("tmp");
    let _ = fs::remove_file(&tmp);
    let mut f = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&tmp)
        .map_err(|e| format!("cannot create {}: {e}", tmp.display()))?;
    f.write_all(data)
        .and_then(|_| f.sync_all())
        .map_err(|e| e.to_string())?;
    fs::rename(&tmp, path).map_err(|e| format!("cannot write {}: {e}", path.display()))
}

fn random_hex(n: usize) -> Result<String, String> {
    let mut b = vec![0u8; n];
    fs::File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut b))
        .map_err(|e| format!("cannot read random bytes: {e}"))?;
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
                    if t.len() > 4096 || !t.bytes().all(|b| b.is_ascii_graphic()) {
                        return Err(
                            "That does not look like a Cloudflare tunnel token. Paste the token without spaces."
                                .into(),
                        );
                    }
                    write_private(&self.cloudflare_token(), t.as_bytes())?;
                }
                None if self.cloudflare_token().is_file() => {}
                None => return Err("Paste the tunnel token from Cloudflare Zero Trust.".into()),
            }
        }
        if let Route::Tuns { .. } = route {
            write_private(&self.known_hosts(), format!("{TUNS_HOST_KEY}\n").as_bytes())?;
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

    /// Pack's own SSH key for tuns.sh, created on first use. Returns the public key line to add to pico.sh.
    pub fn ensure_ssh_key(&self, ssh_keygen: &Path) -> Result<String, String> {
        private_dir(&self.dir)?;
        let key = self.ssh_key();
        let pubkey = key.with_extension("pub");
        if !key.is_file() {
            let _ = fs::remove_file(&pubkey);
            let out = Command::new(ssh_keygen)
                .args([
                    "-q",
                    "-t",
                    "ed25519",
                    "-N",
                    "",
                    "-C",
                    "collie-pack-tunnel",
                    "-f",
                ])
                .arg(&key)
                .output()
                .map_err(|e| format!("cannot run {}: {e}", ssh_keygen.display()))?;
            if !out.status.success() {
                return Err(format!(
                    "ssh-keygen failed: {}",
                    String::from_utf8_lossy(&out.stderr).trim()
                ));
            }
        }
        fs::read_to_string(&pubkey)
            .map(|s| s.trim().to_string())
            .map_err(|e| format!("cannot read {}: {e}", pubkey.display()))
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
    Ok(match route {
        Route::Tuns { name, .. } => {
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
            args.push(format!("{name}:80:127.0.0.1:{local_port}"));
            args.push("tuns.sh".into());
            Some(TunnelCommand {
                program: ssh.to_path_buf(),
                args,
                envs: vec![],
            })
        }
        Route::Cloudflare { .. } => {
            let token = fs::read_to_string(files.cloudflare_token())
                .map_err(|_| "The saved Cloudflare tunnel token is missing. Edit settings and paste the token again.")?;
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

/// Bounded HTTP observation through the bundled curl executable.
struct Observation {
    status: Option<u16>,
    body: Vec<u8>,
    redirect: Option<String>,
    failure: Option<String>,
}

fn observe(curl: &Path, url: &str, timeout: Duration) -> Result<Observation, String> {
    let seconds = timeout.as_secs().max(1).min(30).to_string();
    let mut child = Command::new(curl)
        .args([
            "--disable",
            "--silent",
            "--show-error",
            "--proto",
            "=https,http",
            "--max-redirs",
            "0",
            "--proto-redir",
            "=https",
            "--max-filesize",
            "16384",
            "--connect-timeout",
            &seconds,
            "--max-time",
            &seconds,
            "--output",
            "-",
            "--write-out",
            "\n__PACK_META__:%{http_code}\t%{redirect_url}\n",
        ])
        .arg(url)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|_| {
            format!(
                "Could not start the configured route check using {}.",
                curl.display()
            )
        })?;
    let stdout = child.stdout.take().expect("piped stdout");
    let stderr = child.stderr.take().expect("piped stderr");
    let stdout_reader = thread::spawn(move || drain_bounded(stdout, 20 * 1024));
    let stderr_reader = thread::spawn(move || drain_bounded(stderr, 2048));
    // curl's --max-time is not enough when a child is blocked writing to a full pipe. Drain both
    // pipes continuously and independently enforce the same wall-time limit on the child.
    let deadline = std::time::Instant::now() + Duration::from_secs(seconds.parse().unwrap_or(1));
    let mut timed_out = false;
    let exit = loop {
        match child.try_wait() {
            Ok(Some(exit)) => break exit,
            Ok(None) if std::time::Instant::now() < deadline => {
                thread::sleep(Duration::from_millis(10));
            }
            Ok(None) => {
                timed_out = true;
                let _ = child.kill();
                break child.wait().map_err(|_| {
                    "The configured route check could not be completed.".to_owned()
                })?;
            }
            Err(_) => {
                let _ = child.kill();
                break child.wait().map_err(|_| {
                    "The configured route check could not be completed.".to_owned()
                })?;
            }
        }
    };
    let (stdout, stdout_too_large) = stdout_reader.join().unwrap_or_default();
    let (stderr, _) = stderr_reader.join().unwrap_or_default();
    if timed_out {
        return Ok(Observation {
            status: None,
            body: vec![],
            redirect: None,
            failure: Some("timeout".into()),
        });
    }
    if stdout_too_large {
        return Ok(Observation {
            status: None,
            body: vec![],
            redirect: None,
            failure: Some("response_too_large".into()),
        });
    }
    let text = String::from_utf8_lossy(&stdout);
    let (body, meta) = text.rsplit_once("\n__PACK_META__:").unwrap_or((&text, ""));
    let mut fields = meta.trim().splitn(2, '\t');
    let status = fields
        .next()
        .and_then(|s| s.parse::<u16>().ok())
        .filter(|s| *s != 0);
    let redirect = fields
        .next()
        .filter(|s| !s.is_empty())
        .map(sanitize_redirect);
    let failure = if exit.success() {
        None
    } else {
        let err = String::from_utf8_lossy(&stderr[..stderr.len().min(2048)]).to_ascii_lowercase();
        Some(
            if err.contains("timed out") {
                "timeout"
            } else if err.contains("ssl") || err.contains("certificate") || err.contains("tls") {
                "tls_failure"
            } else if err.contains("file size") || err.contains("too large") {
                "response_too_large"
            } else if err.contains("redirect") {
                "redirect"
            } else {
                "transport_failure"
            }
            .to_owned(),
        )
    };
    Ok(Observation {
        status,
        body: body.as_bytes().to_vec(),
        redirect,
        failure,
    })
}

/// Retain at most `limit + 1` bytes while draining the complete pipe so the child cannot block
/// forever after the diagnostics size limit has been reached.
fn drain_bounded(mut reader: impl Read, limit: usize) -> (Vec<u8>, bool) {
    let mut retained = Vec::with_capacity(limit.min(4096));
    let mut chunk = [0u8; 8192];
    let mut too_large = false;
    loop {
        let Ok(count) = reader.read(&mut chunk) else {
            break;
        };
        if count == 0 {
            break;
        }
        let keep = (limit + 1).saturating_sub(retained.len()).min(count);
        retained.extend_from_slice(&chunk[..keep]);
        too_large |= retained.len() > limit || keep < count;
    }
    (retained, too_large)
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
pub fn check(curl: &Path, public_url: &str, timeout: Duration) -> Result<Check, String> {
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
    let health = observe(curl, &format!("{public_url}/v1/health"), timeout)?;
    // A throwaway topic: nobody subscribes to it, and the answer only depends on the token.
    let anon = observe(
        curl,
        &format!("{public_url}/pack-auth-check/json?poll=1"),
        timeout,
    )?;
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

    fn files() -> (tempfile::TempDir, Files) {
        let d = tempfile::tempdir().unwrap();
        let f = Files {
            dir: d.path().join("remote"),
        };
        (d, f)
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
        f.save(&cf, Some(" eyJhIjoiYiJ9 "), EndpointPolicy::SelfHostedOnly)
            .unwrap();
        assert_eq!(
            fs::read_to_string(f.cloudflare_token()).unwrap(),
            "eyJhIjoiYiJ9"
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

        let cf = Route::Cloudflare {
            hostname: "push.example.org".into(),
        };
        f.save(&cf, Some("tok"), EndpointPolicy::SelfHostedOnly)
            .unwrap();
        let c = tunnel_command(&cf, &f, Path::new("ssh"), Path::new("cf"), 18081)
            .unwrap()
            .unwrap();
        assert_eq!(c.args, ["tunnel", "--no-autoupdate", "run"]);
        assert_eq!(c.envs, [("TUNNEL_TOKEN".to_string(), "tok".to_string())]);
        assert!(!c.args.iter().any(|a| a.contains("tok")));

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
    fn ssh_key_is_made_once() {
        let (_d, f) = files();
        let keygen = Path::new("ssh-keygen");
        if Command::new(keygen).arg("-?").output().is_err() {
            eprintln!("no ssh-keygen; skipped");
            return;
        }
        let first = f.ensure_ssh_key(keygen).unwrap();
        assert!(first.starts_with("ssh-ed25519 ") && first.ends_with(" collie-pack-tunnel"));
        assert_eq!(f.ensure_ssh_key(keygen).unwrap(), first);
        assert_eq!(
            fs::metadata(f.ssh_key()).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }

    #[test]
    fn check_reads_health_and_the_token_guard() {
        let d = tempfile::tempdir().unwrap();
        // Fake curl returns bounded bodies and its explicit write-out metadata.
        let curl = |name: &str, anon: &str| {
            let p = d.path().join(name);
            crate::test_script(
                &p,
                &format!("for a; do u=$a; done\ncase $u in *health) printf '{{\"healthy\":true}}\\n__PACK_META__:200\\t\\n';; *auth-check*) if [ '{anon}' = 403 ]; then printf '{{\"code\":40301,\"http\":403,\"error\":\"forbidden\"}}'; else printf '{{}}'; fi; printf '\\n__PACK_META__:{anon}\\t\\n';; esac"),
            );
            p
        };
        let c = check(
            &curl("guarded", "403"),
            "https://x.example",
            Duration::from_secs(1),
        )
        .unwrap();
        assert!(c.reachable && c.subscribers_need_token, "{c:?}");
        let loopback = check(
            &curl("loopback", "403"),
            "http://127.0.0.1:18081",
            Duration::from_secs(1),
        )
        .unwrap();
        assert!(loopback.reachable && loopback.subscribers_need_token);
        let c = check(
            &curl("open", "200"),
            "https://x.example",
            Duration::from_secs(1),
        )
        .unwrap();
        assert!(c.reachable && !c.subscribers_need_token);
        assert!(c.detail.contains("accepted an anonymous"), "{c:?}");
        let none = d.path().join("none");
        crate::test_script(&none, "exit 7");
        let c = check(&none, "https://x.example", Duration::from_secs(1)).unwrap();
        assert!(!c.reachable && c.health_result == "transport_failure");
        assert!(check(&none, "http://example.com", Duration::from_secs(1))
            .unwrap_err()
            .contains("loopback test fixture"));
    }

    #[test]
    fn check_classifies_proxy_tls_timeout_redirect_and_bounded_body() {
        let d = tempfile::tempdir().unwrap();
        let script = |name: &str, body: &str| {
            let p = d.path().join(name);
            crate::test_script(&p, body);
            p
        };
        let url = "https://x.example";
        let html403 = script("html403", "for a; do u=$a; done\ncase $u in *health) printf '<html>proxy</html>\\n__PACK_META__:200\\t\\n';; *) printf '<html>blocked</html>\\n__PACK_META__:403\\t\\n';; esac");
        let c = check(&html403, url, Duration::from_secs(1)).unwrap();
        assert_eq!(c.health_result, "unexpected_health_response");
        assert_eq!(c.anonymous_result, "ambiguous_forbidden");

        let redirect = script(
            "redirect",
            "printf '\\n__PACK_META__:302\\thttps://other.example/path?token=dummy#frag\\n'",
        );
        let c = check(&redirect, url, Duration::from_secs(1)).unwrap();
        assert_eq!(c.health_result, "redirect");
        assert_eq!(c.anonymous_result, "redirect");
        assert!(c.detail.contains("https://other.example/path"));
        assert!(!c.detail.contains("dummy") && !c.detail.contains("frag"));

        let tls = script(
            "tls",
            "echo 'curl: (60) SSL certificate problem' >&2; exit 60",
        );
        assert_eq!(
            check(&tls, url, Duration::from_secs(1))
                .unwrap()
                .health_result,
            "tls_failure"
        );
        let timeout = script(
            "timeout",
            "echo 'curl: (28) Operation timed out' >&2; exit 28",
        );
        assert_eq!(
            check(&timeout, url, Duration::from_secs(1))
                .unwrap()
                .health_result,
            "timeout"
        );
        let large = script("large", "yes x | head -c 30000");
        assert_eq!(
            check(&large, url, Duration::from_secs(1))
                .unwrap()
                .health_result,
            "response_too_large"
        );
    }

    #[test]
    fn observe_drains_large_unknown_size_body_and_enforces_wall_time() {
        let d = tempfile::tempdir().unwrap();
        let chunked = d.path().join("chunked");
        crate::test_script(
            &chunked,
            "head -c 2000000 /dev/zero; printf '\\n__PACK_META__:200\\t\\n'",
        );
        let started = std::time::Instant::now();
        let result = observe(&chunked, "http://127.0.0.1/health", Duration::from_secs(2)).unwrap();
        assert_eq!(result.failure.as_deref(), Some("response_too_large"));
        assert!(
            started.elapsed() < Duration::from_secs(3),
            "oversized output must not block wait"
        );

        let ignores_timeout = d.path().join("ignores-timeout");
        crate::test_script(&ignores_timeout, "exec sleep 20");
        let started = std::time::Instant::now();
        let result = observe(
            &ignores_timeout,
            "http://127.0.0.1/health",
            Duration::from_secs(1),
        )
        .unwrap();
        assert_eq!(result.failure.as_deref(), Some("timeout"));
        assert!(
            started.elapsed() < Duration::from_secs(3),
            "the wall-time limit must kill the child"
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
