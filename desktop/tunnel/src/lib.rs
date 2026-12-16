//! Pure-Rust SSH reverse-tunnel sidecar for Collie Pack.
//!
//! Implements ONLY outbound SSH reverse port forwarding (`tcpip-forward` + `forwarded-tcpip`),
//! strict host-key verification against a pinned `known_hosts` file, `ExitOnForwardFailure`
//! (fail-closed on hostname/port collisions), periodic keepalive, and clean `SIGTERM` shutdown.

use russh::keys::{
    Algorithm, PrivateKey, PrivateKeyWithHashAlg, PublicKey, PublicKeyOrCertificate,
};
use russh::{Channel, ChannelOpenFailure, Disconnect};
use std::{
    future::Future,
    net::SocketAddr,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use tokio::{io::copy_bidirectional, net::TcpStream, sync::Semaphore, time::timeout};

const MAX_CONCURRENT_FORWARDS: usize = 256;
const LOCAL_CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const SHUTDOWN_RPC_TIMEOUT: Duration = Duration::from_secs(1);

pub const USAGE: &str = "Usage:\n\
  pack-tunnel --host <host> [--port <port>] --user <user> --identity <key-path> \\\n\
              --known-hosts <known-hosts-path> --remote-bind <host:port> --local-addr <127.0.0.1:port> \\\n\
              [--keepalive-interval <secs>] [--keepalive-max <count>] [--connect-timeout <secs>]\n\
  (Alternatively pass -R <remote_host>:<remote_port>:127.0.0.1:<local_port> instead of --remote-bind/--local-addr.)\n";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    pub host: String,
    pub port: u16,
    pub user: String,
    pub identity: PathBuf,
    pub known_hosts: PathBuf,
    pub remote_host: String,
    pub remote_port: u16,
    pub local_addr: SocketAddr,
    pub keepalive_interval: Duration,
    pub keepalive_max: usize,
    pub connect_timeout: Duration,
}

pub fn parse_args(args: &[String]) -> Result<Config, String> {
    let mut host = None;
    let mut port: u16 = 22;
    let mut user = None;
    let mut identity = None;
    let mut known_hosts = None;
    let mut remote_bind: Option<(String, u16)> = None;
    let mut local_addr: Option<SocketAddr> = None;
    let mut keepalive_interval_secs: u64 = 30;
    let mut keepalive_max: usize = 3;
    let mut connect_timeout_secs: u64 = 20;

    let mut i = 0;
    while i < args.len() {
        let flag = args[i].as_str();
        let next = |idx: &mut usize, name: &str| -> Result<String, String> {
            *idx += 1;
            args.get(*idx)
                .cloned()
                .ok_or_else(|| format!("{name} requires a value"))
        };
        match flag {
            "--host" => host = Some(next(&mut i, "--host")?),
            "--port" | "-p" => {
                let raw = next(&mut i, flag)?;
                port = raw
                    .parse()
                    .ok()
                    .filter(|&p| p != 0)
                    .ok_or_else(|| format!("invalid SSH port {raw:?}"))?;
            }
            "--user" | "-l" => user = Some(next(&mut i, flag)?),
            "--identity" | "-i" => identity = Some(PathBuf::from(next(&mut i, flag)?)),
            "--known-hosts" => known_hosts = Some(PathBuf::from(next(&mut i, "--known-hosts")?)),
            "--remote-bind" => {
                let raw = next(&mut i, "--remote-bind")?;
                remote_bind = Some(parse_remote_bind(&raw)?);
            }
            "--local-addr" => {
                let raw = next(&mut i, "--local-addr")?;
                let parsed: SocketAddr = raw
                    .parse()
                    .map_err(|_| format!("invalid --local-addr {raw:?}"))?;
                local_addr = Some(parsed);
            }
            "-R" => {
                let spec = next(&mut i, "-R")?;
                let (r_host, r_port, l_addr) = parse_r_spec(&spec)?;
                remote_bind = Some((r_host, r_port));
                local_addr = Some(l_addr);
            }
            "--keepalive-interval" => {
                let raw = next(&mut i, "--keepalive-interval")?;
                keepalive_interval_secs = raw
                    .parse()
                    .ok()
                    .filter(|&s| s >= 1)
                    .ok_or_else(|| format!("invalid --keepalive-interval {raw:?}"))?;
            }
            "--keepalive-max" => {
                let raw = next(&mut i, "--keepalive-max")?;
                keepalive_max = raw
                    .parse()
                    .ok()
                    .filter(|&c| c >= 1)
                    .ok_or_else(|| format!("invalid --keepalive-max {raw:?}"))?;
            }
            "--connect-timeout" => {
                let raw = next(&mut i, "--connect-timeout")?;
                connect_timeout_secs = raw
                    .parse()
                    .ok()
                    .filter(|&s| s >= 1)
                    .ok_or_else(|| format!("invalid --connect-timeout {raw:?}"))?;
            }
            other => return Err(format!("unknown option {other:?}\n{USAGE}")),
        }
        i += 1;
    }

    let host = host
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| format!("--host is required\n{USAGE}"))?;
    let user = user
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| format!("--user is required\n{USAGE}"))?;
    let identity = identity.ok_or_else(|| format!("--identity is required\n{USAGE}"))?;
    let known_hosts = known_hosts.ok_or_else(|| format!("--known-hosts is required\n{USAGE}"))?;
    let (remote_host, remote_port) =
        remote_bind.ok_or_else(|| format!("--remote-bind (or -R) is required\n{USAGE}"))?;
    let local_addr =
        local_addr.ok_or_else(|| format!("--local-addr (or -R) is required\n{USAGE}"))?;
    if !local_addr.ip().is_loopback() {
        return Err(format!(
            "--local-addr must be a loopback address (127.0.0.1 or ::1), got {}",
            local_addr.ip()
        ));
    }

    Ok(Config {
        host,
        port,
        user,
        identity,
        known_hosts,
        remote_host,
        remote_port,
        local_addr,
        keepalive_interval: Duration::from_secs(keepalive_interval_secs),
        keepalive_max,
        connect_timeout: Duration::from_secs(connect_timeout_secs),
    })
}

fn parse_remote_bind(spec: &str) -> Result<(String, u16), String> {
    let (host, port_str) = spec
        .rsplit_once(':')
        .ok_or_else(|| format!("--remote-bind must be <host>:<port>, got {spec:?}"))?;
    let host = host.trim();
    if host.is_empty() {
        return Err(format!("empty remote host in {spec:?}"));
    }
    let port: u16 = port_str
        .parse()
        .ok()
        .filter(|&p| p != 0)
        .ok_or_else(|| format!("invalid remote port in {spec:?} (must be 1..=65535)"))?;
    Ok((host.to_string(), port))
}

fn parse_r_spec(spec: &str) -> Result<(String, u16, SocketAddr), String> {
    // Format: <remote_host>:<remote_port>:<local_host>:<local_port>
    // Parse from the right so remote_host can be a hostname or IPv4 address.
    let (rest, local_port_str) = spec
        .rsplit_once(':')
        .ok_or_else(|| format!("invalid -R spec {spec:?}"))?;
    let (rest, local_host) = rest
        .rsplit_once(':')
        .ok_or_else(|| format!("invalid -R spec {spec:?}"))?;
    let (remote_host, remote_port_str) = rest
        .rsplit_once(':')
        .ok_or_else(|| format!("invalid -R spec {spec:?}"))?;
    if remote_host.is_empty() {
        return Err(format!("empty remote host in -R spec {spec:?}"));
    }
    let remote_port: u16 = remote_port_str
        .parse()
        .ok()
        .filter(|&p| p != 0)
        .ok_or_else(|| format!("invalid remote port in -R spec {spec:?}"))?;
    let local_addr: SocketAddr = format!("{local_host}:{local_port_str}")
        .parse()
        .map_err(|_| format!("invalid local address in -R spec {spec:?}"))?;
    Ok((remote_host.to_string(), remote_port, local_addr))
}

/// Load strictly pinned host public keys for `(host, port)` from an OpenSSH `known_hosts` file.
///
/// Wildcards, negated patterns, and mismatched host/port entries are never trusted.
pub fn load_pinned_host_keys(path: &Path, host: &str, port: u16) -> Result<Vec<PublicKey>, String> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| format!("cannot read known_hosts {}: {e}", path.display()))?;
    let host_lc = host.trim().to_ascii_lowercase();
    let bracketed = format!("[{host_lc}]:{port}");
    let mut pinned = Vec::new();
    for (lineno, raw_line) in text.lines().enumerate() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        // Reject @cert-authority / @revoked markers for strict host-key pinning.
        if line.starts_with('@') {
            continue;
        }
        let mut parts = line.split_whitespace();
        let Some(patterns) = parts.next() else {
            continue;
        };
        let Some(key_type) = parts.next() else {
            return Err(format!(
                "malformed known_hosts line {} in {}",
                lineno + 1,
                path.display()
            ));
        };
        let Some(key_data) = parts.next() else {
            return Err(format!(
                "malformed known_hosts line {} in {}",
                lineno + 1,
                path.display()
            ));
        };
        let matches_host = patterns.split(',').any(|pat| {
            if pat.contains('*')
                || pat.contains('?')
                || pat.starts_with('!')
                || pat.starts_with('|')
            {
                return false;
            }
            let pat_lc = pat.to_ascii_lowercase();
            if port == 22 {
                pat_lc == host_lc || pat_lc == bracketed
            } else {
                pat_lc == bracketed
            }
        });
        if matches_host {
            let key_str = format!("{key_type} {key_data}");
            let key = PublicKey::from_openssh(&key_str).map_err(|e| {
                format!(
                    "invalid host key on line {} of {}: {e}",
                    lineno + 1,
                    path.display()
                )
            })?;
            pinned.push(key);
        }
    }
    if pinned.is_empty() {
        return Err(format!(
            "no pinned host key for {host}:{port} in {}",
            path.display()
        ));
    }
    Ok(pinned)
}

struct TunnelHandler {
    pinned_keys: Arc<Vec<PublicKey>>,
    local_addr: SocketAddr,
    permits: Arc<Semaphore>,
}

impl russh::client::Handler for TunnelHandler {
    type Error = russh::Error;

    async fn check_server_key(
        &mut self,
        server_public_key: &PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        let PublicKeyOrCertificate::PublicKey { key, .. } = server_public_key else {
            eprintln!("pack-tunnel: rejecting SSH host certificate (pinned host key required)");
            return Ok(false);
        };
        let matched = self
            .pinned_keys
            .iter()
            .any(|pinned| pinned.key_data() == key.key_data());
        if !matched {
            eprintln!(
                "pack-tunnel: host key mismatch (server presented {}); refusing connection",
                key.algorithm()
            );
        }
        Ok(matched)
    }

    async fn server_channel_open_forwarded_tcpip(
        &mut self,
        channel: Channel<russh::client::Msg>,
        _connected_address: &str,
        _connected_port: u32,
        _originator_address: &str,
        _originator_port: u32,
        reply: russh::client::ChannelOpenHandle,
        _session: &mut russh::client::Session,
    ) -> Result<(), Self::Error> {
        let Ok(permit) = Arc::clone(&self.permits).try_acquire_owned() else {
            reply.reject(ChannelOpenFailure::ResourceShortage).await;
            return Ok(());
        };
        let local_addr = self.local_addr;
        reply.accept().await;
        tokio::spawn(async move {
            let _permit = permit;
            let Ok(Ok(mut local_stream)) =
                timeout(LOCAL_CONNECT_TIMEOUT, TcpStream::connect(local_addr)).await
            else {
                let _ = channel.close().await;
                return;
            };
            let mut ssh_stream = channel.into_stream();
            let _ = copy_bidirectional(&mut ssh_stream, &mut local_stream).await;
        });
        Ok(())
    }
}

/// Connect, verify the pinned host key, authenticate with the private key, establish the reverse
/// forward (failing closed on refusal), and proxy traffic until `shutdown` resolves or the SSH
/// connection drops.
pub async fn run_tunnel<F>(config: Config, shutdown: F) -> Result<(), String>
where
    F: Future<Output = ()> + Send,
{
    let pinned_keys = Arc::new(load_pinned_host_keys(
        &config.known_hosts,
        &config.host,
        config.port,
    )?);
    let secret_key: PrivateKey =
        russh::keys::load_secret_key(&config.identity, None).map_err(|e| {
            format!(
                "cannot load SSH private key {}: {e}",
                config.identity.display()
            )
        })?;

    let ssh_config = Arc::new(russh::client::Config {
        keepalive_interval: Some(config.keepalive_interval),
        keepalive_max: config.keepalive_max,
        ..Default::default()
    });
    let handler = TunnelHandler {
        pinned_keys,
        local_addr: config.local_addr,
        permits: Arc::new(Semaphore::new(MAX_CONCURRENT_FORWARDS)),
    };

    let mut session = timeout(
        config.connect_timeout,
        russh::client::connect(ssh_config, (config.host.as_str(), config.port), handler),
    )
    .await
    .map_err(|_| {
        format!(
            "SSH connection to {}:{} timed out",
            config.host, config.port
        )
    })?
    .map_err(|e| {
        format!(
            "SSH connection to {}:{} failed: {e}",
            config.host, config.port
        )
    })?;

    let hash_alg = if matches!(secret_key.algorithm(), Algorithm::Rsa { .. }) {
        timeout(config.connect_timeout, session.best_supported_rsa_hash())
            .await
            .map_err(|_| "timed out negotiating RSA hash algorithm".to_string())?
            .map_err(|e| format!("failed to negotiate RSA hash algorithm: {e}"))?
            .flatten()
    } else {
        None
    };

    let auth_res = timeout(
        config.connect_timeout,
        session.authenticate_publickey(
            config.user.clone(),
            PrivateKeyWithHashAlg::new(Arc::new(secret_key), hash_alg),
        ),
    )
    .await
    .map_err(|_| "SSH public-key authentication timed out".to_string())?
    .map_err(|e| format!("SSH public-key authentication failed: {e}"))?;

    if !auth_res.success() {
        let _ = timeout(
            SHUTDOWN_RPC_TIMEOUT,
            session.disconnect(Disconnect::ByApplication, "auth failed", "en"),
        )
        .await;
        return Err("SSH server rejected public-key authentication".into());
    }

    // ExitOnForwardFailure: fail closed if the server refuses the requested hostname/port.
    let bound_port = timeout(
        config.connect_timeout,
        session.tcpip_forward(config.remote_host.clone(), config.remote_port as u32),
    )
    .await
    .map_err(|_| {
        format!(
            "timed out requesting reverse forward {}:{}",
            config.remote_host, config.remote_port
        )
    })?
    .map_err(|e| {
        format!(
            "remote forward {}:{} refused (ExitOnForwardFailure): {e}",
            config.remote_host, config.remote_port
        )
    })?;

    if bound_port != 0 && bound_port != config.remote_port as u32 {
        let _ = timeout(
            SHUTDOWN_RPC_TIMEOUT,
            session.disconnect(Disconnect::ByApplication, "unexpected port", "en"),
        )
        .await;
        return Err(format!(
            "SSH server assigned unexpected remote port {bound_port} instead of {}",
            config.remote_port
        ));
    }

    tokio::pin!(shutdown);
    tokio::select! {
        biased;
        _ = &mut shutdown => {
            let _ = timeout(
                SHUTDOWN_RPC_TIMEOUT,
                session.cancel_tcpip_forward(config.remote_host, config.remote_port as u32),
            )
            .await;
            let _ = timeout(
                SHUTDOWN_RPC_TIMEOUT,
                session.disconnect(Disconnect::ByApplication, "shutdown", "en"),
            )
            .await;
            Ok(())
        }
        res = &mut session => {
            match res {
                Ok(()) => Err("SSH tunnel closed by remote server".into()),
                Err(e) => Err(format!("SSH tunnel disconnected: {e}")),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use russh::keys::ssh_key::{private::Ed25519Keypair, LineEnding};
    use russh::server::{
        Auth, Handler as ServerHandler, Session as ServerSession, VerifiedPublicKey,
    };
    use std::{fs, io::Read};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;
    use tokio::sync::{oneshot, Notify};

    fn make_ed25519_key(comment: &str) -> PrivateKey {
        let mut seed = [0u8; 32];
        fs::File::open("/dev/urandom")
            .unwrap()
            .read_exact(&mut seed)
            .unwrap();
        let mut key = PrivateKey::from(Ed25519Keypair::from_seed(&seed));
        key.set_comment(comment);
        key
    }

    struct MockSshServer {
        allowed_client_key: PublicKey,
        allow_forward: bool,
        expected_remote_host: String,
        expected_remote_port: u32,
        forward_ready: Option<oneshot::Sender<(String, u32)>>,
    }

    impl ServerHandler for MockSshServer {
        type Error = russh::Error;

        async fn auth_publickey(
            &mut self,
            _user: &str,
            key: VerifiedPublicKey<'_>,
        ) -> Result<Auth, Self::Error> {
            if key.public_key.key_data() == self.allowed_client_key.key_data() {
                Ok(Auth::Accept)
            } else {
                Ok(Auth::reject())
            }
        }

        async fn tcpip_forward(
            &mut self,
            address: &str,
            port: &mut u32,
            _session: &mut ServerSession,
        ) -> Result<bool, Self::Error> {
            if !self.allow_forward
                || address != self.expected_remote_host
                || *port != self.expected_remote_port
            {
                return Ok(false);
            }
            if let Some(tx) = self.forward_ready.take() {
                let _ = tx.send((address.to_string(), *port));
            }
            Ok(true)
        }

        async fn cancel_tcpip_forward(
            &mut self,
            _address: &str,
            _port: u32,
            _session: &mut ServerSession,
        ) -> Result<bool, Self::Error> {
            Ok(true)
        }
    }

    async fn spawn_mock_ssh(
        server_key: PrivateKey,
        client_pub: PublicKey,
        allow_forward: bool,
        expected_host: &str,
        expected_port: u32,
    ) -> (
        u16,
        oneshot::Receiver<russh::server::Handle>,
        oneshot::Receiver<(String, u32)>,
    ) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let (handle_tx, handle_rx) = oneshot::channel();
        let (fwd_tx, fwd_rx) = oneshot::channel();
        let expected_host = expected_host.to_string();
        let server_cfg = Arc::new(russh::server::Config {
            keys: vec![server_key],
            auth_rejection_time: Duration::from_millis(10),
            ..Default::default()
        });
        tokio::spawn(async move {
            let Ok((stream, _)) = listener.accept().await else {
                return;
            };
            let handler = MockSshServer {
                allowed_client_key: client_pub,
                allow_forward,
                expected_remote_host: expected_host,
                expected_remote_port: expected_port,
                forward_ready: Some(fwd_tx),
            };
            if let Ok(running) = russh::server::run_stream(server_cfg, stream, handler).await {
                let _ = handle_tx.send(running.handle().clone());
                let _ = running.await;
            }
        });
        (port, handle_rx, fwd_rx)
    }

    fn write_test_files(
        dir: &Path,
        client_key: &PrivateKey,
        known_hosts_line: &str,
    ) -> (PathBuf, PathBuf) {
        let id = dir.join("id_ed25519");
        let kh = dir.join("known_hosts");
        fs::write(
            &id,
            client_key.to_openssh(LineEnding::LF).unwrap().as_bytes(),
        )
        .unwrap();
        fs::write(&kh, format!("{known_hosts_line}\n")).unwrap();
        (id, kh)
    }

    #[tokio::test]
    async fn valid_host_key_and_forward_proxies_loopback_traffic_and_shuts_down_cleanly() {
        let tmp = tempfile::tempdir().unwrap();
        let server_key = make_ed25519_key("mock-server");
        let client_key = make_ed25519_key("mock-client");

        // Start a local loopback echo server representing Whistle on 127.0.0.1:<port>.
        let local_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let local_addr = local_listener.local_addr().unwrap();
        tokio::spawn(async move {
            if let Ok((mut sock, _)) = local_listener.accept().await {
                let mut buf = [0u8; 64];
                let n = sock.read(&mut buf).await.unwrap();
                sock.write_all(&buf[..n]).await.unwrap();
                let _ = sock.shutdown().await;
            }
        });

        let (ssh_port, handle_rx, fwd_rx) = spawn_mock_ssh(
            server_key.clone(),
            client_key.public_key().clone(),
            true,
            "collie",
            80,
        )
        .await;

        let kh_line = format!(
            "[127.0.0.1]:{ssh_port} {}",
            server_key.public_key().to_openssh().unwrap()
        );
        let (identity, known_hosts) = write_test_files(tmp.path(), &client_key, &kh_line);
        let shutdown = Arc::new(Notify::new());
        let shutdown_rx = Arc::clone(&shutdown);
        let cfg = Config {
            host: "127.0.0.1".into(),
            port: ssh_port,
            user: "alice".into(),
            identity,
            known_hosts,
            remote_host: "collie".into(),
            remote_port: 80,
            local_addr,
            keepalive_interval: Duration::from_secs(30),
            keepalive_max: 3,
            connect_timeout: Duration::from_secs(5),
        };
        let tunnel_task = tokio::spawn(run_tunnel(cfg, async move {
            shutdown_rx.notified().await;
        }));

        // Wait for reverse forward registration, then open a forwarded-tcpip channel from server -> tunnel -> local echo.
        let server_handle = handle_rx.await.unwrap();
        let (bound_host, bound_port) = timeout(Duration::from_secs(5), fwd_rx)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(bound_host, "collie");
        assert_eq!(bound_port, 80);

        let channel = server_handle
            .channel_open_forwarded_tcpip("collie", 80, "203.0.113.10", 43210)
            .await
            .unwrap();
        let mut stream = channel.into_stream();
        stream.write_all(b"ping-collie-whistle").await.unwrap();
        let mut echoed = [0u8; 19];
        stream.read_exact(&mut echoed).await.unwrap();
        assert_eq!(&echoed, b"ping-collie-whistle");
        drop(stream);

        // Trigger clean SIGTERM-equivalent shutdown and verify Ok(()).
        shutdown.notify_one();
        let res = timeout(Duration::from_secs(5), tunnel_task)
            .await
            .unwrap()
            .unwrap();
        assert!(res.is_ok(), "expected clean shutdown, got: {res:?}");
    }

    #[tokio::test]
    async fn wrong_host_key_is_rejected_before_auth() {
        let tmp = tempfile::tempdir().unwrap();
        let server_key = make_ed25519_key("real-server");
        let wrong_key = make_ed25519_key("different-server");
        let client_key = make_ed25519_key("mock-client");

        let (ssh_port, _handle_rx, _fwd_rx) = spawn_mock_ssh(
            server_key,
            client_key.public_key().clone(),
            true,
            "collie",
            80,
        )
        .await;

        let kh_line = format!(
            "[127.0.0.1]:{ssh_port} {}",
            wrong_key.public_key().to_openssh().unwrap()
        );
        let (identity, known_hosts) = write_test_files(tmp.path(), &client_key, &kh_line);
        let cfg = Config {
            host: "127.0.0.1".into(),
            port: ssh_port,
            user: "alice".into(),
            identity,
            known_hosts,
            remote_host: "collie".into(),
            remote_port: 80,
            local_addr: "127.0.0.1:18081".parse().unwrap(),
            keepalive_interval: Duration::from_secs(30),
            keepalive_max: 3,
            connect_timeout: Duration::from_secs(5),
        };
        let err = run_tunnel(cfg, std::future::pending()).await.unwrap_err();
        assert!(
            err.contains("failed"),
            "wrong host key must fail closed: {err}"
        );
    }

    #[tokio::test]
    async fn refused_forward_exits_with_error_for_fail_closed_collision() {
        let tmp = tempfile::tempdir().unwrap();
        let server_key = make_ed25519_key("mock-server");
        let client_key = make_ed25519_key("mock-client");

        // Server rejects tcpip-forward (simulating a taken hostname collision on tuns.sh / sish).
        let (ssh_port, _handle_rx, _fwd_rx) = spawn_mock_ssh(
            server_key.clone(),
            client_key.public_key().clone(),
            false,
            "collie",
            80,
        )
        .await;

        let kh_line = format!(
            "[127.0.0.1]:{ssh_port} {}",
            server_key.public_key().to_openssh().unwrap()
        );
        let (identity, known_hosts) = write_test_files(tmp.path(), &client_key, &kh_line);
        let cfg = Config {
            host: "127.0.0.1".into(),
            port: ssh_port,
            user: "alice".into(),
            identity,
            known_hosts,
            remote_host: "collie".into(),
            remote_port: 80,
            local_addr: "127.0.0.1:18081".parse().unwrap(),
            keepalive_interval: Duration::from_secs(30),
            keepalive_max: 3,
            connect_timeout: Duration::from_secs(5),
        };
        let err = run_tunnel(cfg, std::future::pending()).await.unwrap_err();
        assert!(
            err.contains("ExitOnForwardFailure"),
            "refused forward must fail closed: {err}"
        );
    }

    #[test]
    fn known_hosts_parsing_is_strict_on_host_port_and_wildcards() {
        let tmp = tempfile::tempdir().unwrap();
        let key = make_ed25519_key("host");
        let pub_str = key.public_key().to_openssh().unwrap();
        let kh = tmp.path().join("known_hosts");
        fs::write(
            &kh,
            format!(
                "# comment\n* {pub_str}\ntuns.sh {pub_str}\n[relay.example.org]:2222 {pub_str}\n"
            ),
        )
        .unwrap();

        assert_eq!(load_pinned_host_keys(&kh, "tuns.sh", 22).unwrap().len(), 1);
        assert!(load_pinned_host_keys(&kh, "tuns.sh", 2222).is_err());
        assert_eq!(
            load_pinned_host_keys(&kh, "relay.example.org", 2222)
                .unwrap()
                .len(),
            1
        );
        assert!(load_pinned_host_keys(&kh, "relay.example.org", 22).is_err());
        // Wildcard '*' entry must never match an arbitrary host.
        assert!(load_pinned_host_keys(&kh, "evil.example", 22).is_err());
    }

    #[test]
    fn cli_parser_validates_flags_and_rejects_non_loopback_local_target() {
        let args: Vec<String> = [
            "--host",
            "tuns.sh",
            "--user",
            "alice",
            "--identity",
            "/tmp/key",
            "--known-hosts",
            "/tmp/kh",
            "-R",
            "collie:80:127.0.0.1:18081",
        ]
        .into_iter()
        .map(String::from)
        .collect();
        let cfg = parse_args(&args).unwrap();
        assert_eq!(cfg.host, "tuns.sh");
        assert_eq!(cfg.port, 22);
        assert_eq!(cfg.remote_host, "collie");
        assert_eq!(cfg.remote_port, 80);
        assert_eq!(cfg.local_addr, "127.0.0.1:18081".parse().unwrap());

        let non_loopback: Vec<String> = [
            "--host",
            "tuns.sh",
            "--user",
            "alice",
            "--identity",
            "/tmp/key",
            "--known-hosts",
            "/tmp/kh",
            "--remote-bind",
            "collie:80",
            "--local-addr",
            "192.168.1.5:18081",
        ]
        .into_iter()
        .map(String::from)
        .collect();
        assert!(parse_args(&non_loopback).unwrap_err().contains("loopback"));
    }
}
