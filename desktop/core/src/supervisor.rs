//! The supervisor: a process of its own (the app binary run as `daemon`) that owns the sidecars, so closing
//! the window does not stop hosting. At most one runs per user: it holds a lock file.
#[cfg(all(feature = "desktop", target_os = "linux"))]
use crate::kup::{Current, Kup};
use crate::{
    backup_offer,
    barkup::Barkup,
    enrollment, molly, pairing,
    paths::{whistle_url, Bins, Dirs, Settings},
    phone_link,
    proto::{
        LogTail, PairingIntent, PhoneProvider, ProviderCredentials, RemoteStatus, Reply, Request,
        Status,
    },
    remote::{self, EndpointPolicy, PublicConfig, Route},
    sidecar::{InheritedFd, Sidecar, Spec},
};
use std::{
    fs::{self, OpenOptions, TryLockError},
    io::{BufRead, BufReader, Read, Seek, SeekFrom, Write},
    net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream, UdpSocket},
    process::{Child, ChildStdin, ChildStdout, ExitStatus},
    sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
    sync::{mpsc, Arc, Mutex},
    thread,
    time::{Duration, Instant},
};

#[cfg(unix)]
use std::os::unix::{
    fs::PermissionsExt,
    net::{UnixListener, UnixStream},
};
#[cfg(windows)]
use uds_windows::{UnixListener, UnixStream};

const MAX_PAIRING_CONNECTIONS: usize = 4;
/// How long Pack waits for CollieSocket to print the first Signal offer before it falls back to Paste.
const SIGNAL_OFFER_TIMEOUT: Duration = Duration::from_secs(20);
/// Errors before any Signal offer after which an offline QR with Paste still works.
const SIGNAL_FALLBACK_CODES: &[&str] = &[
    "signal_unavailable",
    "signal_protocol_error",
    "bridge_unavailable",
    "state_unavailable",
];
/// How many abandoned create request IDs Pack remembers.
const MAX_ABANDONED_CREATES: usize = 64;
const DEVICE_CACHE_TTL: Duration = Duration::from_secs(30);
const DEVICE_UNVERIFIED_TTL: Duration = Duration::from_secs(5);
const MAX_LOG_TAIL_BYTES: u64 = 64 * 1024;
const DEFAULT_LOG_LINES: usize = 200;
const MAX_LOG_LINES: usize = 1000;
static TERM: AtomicBool = AtomicBool::new(false);
#[cfg(unix)]
extern "C" fn on_term(_: libc::c_int) {
    TERM.store(true, Ordering::SeqCst);
}

#[derive(Debug)]
pub enum Error {
    AlreadyRunning,
    Io(String),
}
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::AlreadyRunning => write!(f, "the supervisor is already running"),
            Error::Io(e) => write!(f, "{e}"),
        }
    }
}
impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Error::Io(e.to_string())
    }
}

/// CollieSocket's configuration, written once. Edit it to change ports or allowed endpoints; it is not overwritten.
pub fn default_colliesocket_config(dirs: &Dirs, s: &Settings) -> String {
    let recovery = s
        .recovery_port
        .filter(|&port| port != 0)
        .map(|port| format!("recovery_port = {port}\n"))
        .unwrap_or_default();
    format!(
        "# Written by Collie Pack on first start, then left alone.\n\
         db = {db:?}\nallowed_endpoints = [\"*\"]\nallowed_uuids = [\"*\"]\n\
         webserver = false\nport = {port}\npush_only = false\nready_port = {ready}\n{recovery}legacy_wake_until = 0\n\
         {vapid}",
        db = dirs
            .colliesocket_dir()
            .join("mollysocket.db")
            .display()
            .to_string(),
        vapid = vapid_line(dirs),
        port = s.colliesocket_port,
        ready = s.ready_port,
        recovery = recovery,
    )
}

fn vapid_line(dirs: &Dirs) -> String {
    format!(
        "# The relay's identity for the phone. Keep it with the database; remove both to start over.\n\
         vapid_key_file = {:?}\n",
        dirs.vapid_key().display().to_string()
    )
}

/// Configs written before Pack had a VAPID key get one, unless the user configured a key of their own.
fn add_vapid_key_file(cfg: &std::path::Path, dirs: &Dirs) -> std::io::Result<()> {
    let text = fs::read_to_string(cfg)?;
    let configured = text.lines().any(|l| {
        let l = l.trim_start();
        l.starts_with("vapid_key_file") || l.starts_with("vapid_privkey")
    });
    if !configured {
        let mut f = OpenOptions::new().append(true).open(cfg)?;
        f.write_all(format!("\n{}", vapid_line(dirs)).as_bytes())?;
        f.sync_all()?;
    }
    Ok(())
}

use crate::private::directory as private_dir;

fn listening(port: u16) -> bool {
    TcpStream::connect_timeout(
        &SocketAddr::from((Ipv4Addr::LOCALHOST, port)),
        Duration::from_millis(300),
    )
    .is_ok()
}

/// Check that the configured port belongs to this supervised child, not another process sharing
/// the host network namespace. Probe between ownership checks to guard against a restart race.
///
/// When `pack-core` bound the listener socket itself and passed it to the child as an inherited FD,
/// ownership is verified by construction without reading `/proc/<pid>/net/tcp` (blocked by SELinux on Android).
fn sidecar_responding(sidecar: &Sidecar, port: u16, probe: impl FnOnce(u16) -> bool) -> bool {
    let Some(pid) = sidecar.snapshot().0 else {
        return false;
    };
    if sidecar.has_inherited_fd() {
        return probe(port) && sidecar.snapshot().0 == Some(pid);
    }
    owns_listener(pid, port)
        && probe(port)
        && owns_listener(pid, port)
        && sidecar.snapshot().0 == Some(pid)
}

/// Whistle loopback health probe used when `pack-core` owns the inherited listener FD
/// (a bare TCP connect would succeed against the kernel backlog before the child accepts).
fn whistle_ready(port: u16) -> bool {
    let Ok(mut s) = TcpStream::connect_timeout(
        &SocketAddr::from((Ipv4Addr::LOCALHOST, port)),
        Duration::from_millis(300),
    ) else {
        return false;
    };
    let _ = s.set_read_timeout(Some(Duration::from_secs(1)));
    let _ = s.set_write_timeout(Some(Duration::from_secs(1)));
    if s.write_all(b"GET /v1/health HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
        .is_err()
    {
        return false;
    }
    let mut buf = [0u8; 16];
    s.read(&mut buf)
        .map(|n| buf[..n].starts_with(b"HTTP/1.1 200") || buf[..n].starts_with(b"HTTP/1.0 200"))
        .unwrap_or(false)
}

#[cfg(target_os = "macos")]
pub(crate) fn owns_listener(pid: u32, port: u16) -> bool {
    let endpoint = format!("127.0.0.1:{port}");
    std::process::Command::new("/usr/sbin/lsof")
        .args([
            "-nP",
            "-a",
            "-p",
            &pid.to_string(),
            "-iTCP",
            "-sTCP:LISTEN",
            "-Fn",
        ])
        .output()
        .is_ok_and(|out| {
            out.status.success()
                && String::from_utf8_lossy(&out.stdout)
                    .lines()
                    .any(|line| line.strip_prefix('n') == Some(endpoint.as_str()))
        })
}

#[cfg(windows)]
pub(crate) fn owns_listener(pid: u32, port: u16) -> bool {
    use windows_sys::Win32::{
        Foundation::ERROR_INSUFFICIENT_BUFFER,
        NetworkManagement::IpHelper::{
            GetExtendedTcpTable, MIB_TCPROW_OWNER_PID, TCP_TABLE_OWNER_PID_LISTENER,
        },
        Networking::WinSock::AF_INET,
    };
    let mut bytes = 0;
    let query = |table, size| unsafe {
        GetExtendedTcpTable(
            table,
            size,
            0,
            AF_INET.into(),
            TCP_TABLE_OWNER_PID_LISTENER,
            0,
        )
    };
    if query(std::ptr::null_mut(), &mut bytes) != ERROR_INSUFFICIENT_BUFFER {
        return false;
    }
    let mut table = vec![0u32; (bytes as usize).div_ceil(4)];
    if query(table.as_mut_ptr().cast(), &mut bytes) != 0 {
        return false;
    }
    let Some((&count, data)) = table.split_first() else {
        return false;
    };
    if count as usize > std::mem::size_of_val(data) / size_of::<MIB_TCPROW_OWNER_PID>() {
        return false;
    }
    let rows = unsafe {
        std::slice::from_raw_parts(data.as_ptr().cast::<MIB_TCPROW_OWNER_PID>(), count as usize)
    };
    rows.iter().any(|row| {
        row.dwOwningPid == pid
            && row.dwLocalAddr.to_ne_bytes() == Ipv4Addr::LOCALHOST.octets()
            && u16::from_be(row.dwLocalPort as u16) == port
    })
}

#[cfg(all(unix, not(target_os = "macos")))]
pub(crate) fn owns_listener(pid: u32, port: u16) -> bool {
    let Ok(tcp) = fs::read_to_string(format!("/proc/{pid}/net/tcp")) else {
        return false;
    };
    let address = format!(
        "{:08X}:{port:04X}",
        u32::from_ne_bytes(Ipv4Addr::LOCALHOST.octets())
    );
    let inode = tcp.lines().skip(1).find_map(|line| {
        let mut fields = line.split_whitespace().skip(1);
        let local = fields.next()?;
        let state = fields.nth(1)?;
        if local == address && state == "0A" {
            fields.nth(5)
        } else {
            None
        }
    });
    let Some(inode) = inode else { return false };
    let socket = std::path::PathBuf::from(format!("socket:[{inode}]"));
    fs::read_dir(format!("/proc/{pid}/fd")).is_ok_and(|mut files| {
        files.any(|file| {
            file.is_ok_and(|file| fs::read_link(file.path()).is_ok_and(|target| target == socket))
        })
    })
}

/// CollieSocket's loopback readiness probe: 200 only when its push loop is alive.
fn ready(port: u16) -> bool {
    let Ok(mut s) = TcpStream::connect_timeout(
        &SocketAddr::from((Ipv4Addr::LOCALHOST, port)),
        Duration::from_millis(300),
    ) else {
        return false;
    };
    let _ = s.set_read_timeout(Some(Duration::from_secs(1)));
    if s.write_all(b"GET /readyz HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
        .is_err()
    {
        return false;
    }
    let mut buf = [0u8; 16];
    s.read(&mut buf)
        .map(|n| buf[..n].starts_with(b"HTTP/1.1 200"))
        .unwrap_or(false)
}

pub struct Supervisor {
    dirs: Dirs,
    bins: Bins,
    settings: Settings,
    whistle: Sidecar,
    barkup: Option<Barkup>,
    services: Mutex<Services>,
    /// Serialize policy, service toggles and imports without blocking status during an import.
    changes: Mutex<()>,
    devices: Mutex<Option<DeviceSnapshot>>,
    stop: AtomicBool,
    pairing_commands: Mutex<()>,
    pairing_run: Mutex<Option<PairingRun>>,
    /// Request IDs of creates their client cancelled, oldest first.
    abandoned_creates: Mutex<std::collections::VecDeque<String>>,
    signal_runs: AtomicU64,
}

struct PairingRun {
    session_id: String,
    /// The `request_id` of the create that started this run.
    request_id: Option<String>,
    listener: Option<TcpListener>,
    enrollment: Option<enrollment::Device>,
    signal: Option<SignalRun>,
}

/// A running `pairing listen-signal` child and the latest state it reported.
struct SignalRun {
    id: u64,
    /// Closing this pipe cancels the session (`--cancel-on-stdin-close`).
    stdin: Option<ChildStdin>,
    child: Arc<Mutex<Child>>,
    /// `offer_json`, `offer` and any `bridge_device_id`, kept for an offline QR if Signal stops.
    offer: serde_json::Value,
    /// `payload_json`, `size` and `path` of the QR to show now.
    qr: serde_json::Value,
    offer_seq: u64,
    rejected: Option<&'static str>,
    rejected_seq: u64,
    error: Option<&'static str>,
    finished: bool,
    /// Pack accepted a pasted request for this session, so the listener's own result is ignored.
    pasted: bool,
}

impl SignalRun {
    fn view(&self) -> serde_json::Value {
        serde_json::json!({
            "offer_seq": self.offer_seq,
            "payload_json": self.qr["payload_json"],
            "size": self.qr["size"],
            "path": self.qr["path"],
            "rejected": self.rejected,
            "rejected_seq": self.rejected_seq,
            "error": self.error,
            "finished": self.finished,
        })
    }
}

impl Drop for SignalRun {
    fn drop(&mut self) {
        self.stdin.take();
        let child = Arc::clone(&self.child);
        thread::spawn(move || reap(&child, Duration::from_secs(5)));
    }
}

/// Wait up to `grace` for a child to exit, then kill it. The child is always reaped.
fn reap(child: &Mutex<Child>, grace: Duration) -> Option<ExitStatus> {
    let deadline = Instant::now() + grace;
    loop {
        match child.lock().unwrap().try_wait() {
            Ok(Some(status)) => return Some(status),
            Ok(None) if Instant::now() < deadline => {}
            _ => break,
        }
        thread::sleep(Duration::from_millis(20));
    }
    let mut child = child.lock().unwrap();
    // `kill` does nothing to a child that std has already reaped, so a reused PID is safe.
    let _ = child.kill();
    child.wait().ok()
}

enum PairingStart {
    Offline(serde_json::Value),
    Signal(Child, Option<Vec<enrollment::Device>>),
}

fn is_lan_ipv4(ip: Ipv4Addr, allow_cgnat: bool) -> bool {
    let o = ip.octets();
    let rfc1918 =
        o[0] == 10 || (o[0] == 172 && (16..=31).contains(&o[1])) || (o[0] == 192 && o[1] == 168);
    let cgnat = allow_cgnat && o[0] == 100 && (64..=127).contains(&o[1]);
    (rfc1918 || cgnat) && !ip.is_loopback() && !ip.is_unspecified()
}

fn local_lan_ip() -> Option<Ipv4Addr> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
    socket.connect((Ipv4Addr::new(192, 0, 2, 1), 9)).ok()?;
    let ip = match socket.local_addr().ok()?.ip() {
        std::net::IpAddr::V4(ip) => ip,
        _ => return None,
    };
    // On Android, carrier cellular networks use 100.64.0.0/10 (CGNAT) which is unreachable from a peer phone.
    is_lan_ipv4(ip, !cfg!(target_os = "android")).then_some(ip)
}

/// A client's create request ID: 1 to 64 ASCII letters, digits, `-` or `_`.
fn valid_request_id(value: &str) -> bool {
    (1..=64).contains(&value.len())
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
}

fn valid_submit_url(value: &str) -> bool {
    if value.len() > 2048 {
        return false;
    }
    let Ok(url) = url::Url::parse(value) else {
        return false;
    };
    if !matches!(url.scheme(), "http" | "https")
        || url.as_str() != value
        || url.username() != ""
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || url.path() != "/pairing/v1/submit"
    {
        return false;
    }
    if url.scheme() == "https" {
        return url.host_str().is_some();
    }
    match url.host() {
        Some(url::Host::Ipv4(ip)) => {
            let o = ip.octets();
            ip.is_loopback()
                || o[0] == 10
                || (o[0] == 172 && (16..=31).contains(&o[1]))
                || (o[0] == 192 && o[1] == 168)
                || (o[0] == 100 && (64..=127).contains(&o[1]))
        }
        Some(url::Host::Ipv6(ip)) => {
            ip.is_loopback() || ip.is_unique_local() || ip.is_unicast_link_local()
        }
        Some(url::Host::Domain(host)) => {
            host == "localhost" || (host.len() > ".local".len() && host.ends_with(".local"))
        }
        None => false,
    }
}

fn pairing_http_endpoint(
    listen: Option<SocketAddr>,
    submit_url: Option<&str>,
    lan_ip: impl FnOnce() -> Option<Ipv4Addr>,
) -> Option<(TcpListener, String)> {
    let (bind, advertised_ip) = match listen {
        Some(bind) if bind.ip().is_unspecified() && submit_url.is_none() => {
            (bind, lan_ip()?.into())
        }
        Some(bind) => (bind, bind.ip()),
        // Pack never opens an inbound port unless the user asked for one with --listen.
        None => return None,
    };
    let listener = TcpListener::bind(bind).ok()?;
    listener.set_nonblocking(true).ok()?;
    let advertised = SocketAddr::new(advertised_ip, listener.local_addr().ok()?.port());
    let url = submit_url
        .map(str::to_owned)
        .unwrap_or_else(|| format!("http://{advertised}/pairing/v1/submit"));
    valid_submit_url(&url).then_some((listener, url))
}

fn http_reply(stream: &mut TcpStream, status: &str, body: &[u8]) {
    let _ = stream.set_nonblocking(false);
    let header = format!("HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\nCache-Control: no-store\r\n\r\n", body.len());
    let _ = stream.write_all(header.as_bytes());
    let _ = stream.write_all(body);
    let _ = stream.flush();
}

fn read_before(
    stream: &mut TcpStream,
    mut output: &mut [u8],
    deadline: Instant,
) -> std::io::Result<()> {
    while !output.is_empty() {
        if Instant::now() >= deadline {
            return Err(std::io::Error::from(std::io::ErrorKind::TimedOut));
        }
        match stream.read(output) {
            Ok(0) => return Err(std::io::Error::from(std::io::ErrorKind::UnexpectedEof)),
            Ok(count) => output = &mut output[count..],
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(5));
            }
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

#[derive(serde::Deserialize)]
struct PairingSessionId {
    session_id: String,
}

struct DeviceSnapshot {
    checked_at: Instant,
    reported: Option<Vec<enrollment::Device>>,
}

struct Services {
    colliesocket: Sidecar,
    ready_listener: Option<Arc<TcpListener>>,
    relay_env: Vec<(String, String)>,
    molly: Option<molly::Policy>,
    remote: Option<RemoteRun>,
    saved_route: Option<PublicConfig>,
    route_revision: u64,
    route_error: Option<String>,
    supervisor_instance: String,
}

struct RemoteRun {
    route: Route,
    provider: Sidecar,
    tunnel: Option<Sidecar>,
}

const STOPPING: &str = "Background services are stopping. Wait a moment and try again.";
const NO_BARKUP: &str = "Collie Barkup is available only in the Pack desktop app.";
pub(crate) const BACKOFF: Duration = Duration::from_secs(1);
pub(crate) const MAX_BACKOFF: Duration = Duration::from_secs(30);

fn has_enrollment(dirs: &Dirs, devices: Option<&[enrollment::Device]>) -> bool {
    devices.map_or_else(
        || dirs.enrolled_flag().exists(),
        |devices| devices.iter().any(|device| device.active == Some(true)),
    )
}

/// Start the public provider and the tunnel for `route` (already saved).
fn start_remote(
    dirs: &Dirs,
    bins: &Bins,
    settings: &Settings,
    config: PublicConfig,
    barkup: Option<&Barkup>,
) -> Result<RemoteRun, String> {
    let PublicConfig { route, .. } = config;
    let files = dirs.remote();
    let token = files
        .provider_token_value()
        .ok_or("The public push server has no subscriber password yet. Save the route again.")?;
    if route.uses_ssh() && !files.ssh_key().is_file() {
        return Err(
            "Pack’s SSH key for this tunnel is missing. Generate or copy the SSH key and try again."
                .into(),
        );
    }
    let tunnel = remote::tunnel_command_with_tunnel(
        &route,
        &files,
        bins.tunnel_bin(),
        &bins.ssh,
        &bins.cloudflared,
        settings.public_whistle_port,
    )?;
    let inherited_fds = if settings.inherit_listener_fds {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, settings.public_whistle_port))
            .map_err(|e| {
                format!(
                    "Could not bind public Whistle listener on 127.0.0.1:{}: {e}",
                    settings.public_whistle_port
                )
            })?;
        vec![InheritedFd {
            env_var: "WHISTLE_LISTEN_FD".into(),
            listener: Arc::new(listener),
        }]
    } else {
        vec![]
    };
    let mut provider_env = vec![
        (
            "WHISTLE_LISTEN".into(),
            format!("127.0.0.1:{}", settings.public_whistle_port),
        ),
        ("WHISTLE_TOKEN".into(), token),
    ];
    if let Some(barkup) = barkup {
        barkup.configure_provider(&mut provider_env, route.public_url())?;
    }
    let provider = Sidecar::new(
        Spec {
            program: bins.whistle.clone(),
            clear_env: false,
            args: vec![],
            envs: provider_env,
            inherited_fds,
            log: dirs.logs().join("whistle-public.log"),
            backoff: BACKOFF,
            max_backoff: MAX_BACKOFF,
        },
        true,
    );
    let tunnel = tunnel.map(|t| {
        Sidecar::new(
            Spec {
                program: t.program,
                clear_env: false,
                args: t.args,
                envs: t.envs,
                inherited_fds: vec![],
                log: dirs.logs().join("tunnel.log"),
                // A refused name or key will not fix itself quickly: retry, but not in a tight loop.
                backoff: Duration::from_secs(5),
                max_backoff: Duration::from_secs(120),
            },
            true,
        )
    });
    Ok(RemoteRun {
        route,
        provider,
        tunnel,
    })
}

pub(crate) fn relay_env_for_dirs(dirs: &Dirs) -> Vec<(String, String)> {
    let public = dirs.remote().load();
    let molly = molly::Policy::load(dirs).filter(|p| p.compatible(public.as_ref()));
    with_recovery_port(dirs, relay_env(public.as_ref(), molly.as_ref()))
}

fn with_recovery_port(dirs: &Dirs, mut envs: Vec<(String, String)>) -> Vec<(String, String)> {
    if let Ok(Some(endpoint)) = crate::recovery::recovery_endpoint(dirs) {
        envs.push(("MOLLY_RECOVERY_PORT".into(), endpoint.port.to_string()));
    }
    envs
}

fn relay_env(
    public: Option<&PublicConfig>,
    policy: Option<&molly::Policy>,
) -> Vec<(String, String)> {
    let mut env = vec![
        ("MOLLY_WEBSERVER".into(), "false".into()),
        ("MOLLY_MOLLY_PRIMARY".into(), "false".into()),
    ];
    if let Some(public) = public.filter(|r| r.endpoint_policy == EndpointPolicy::SelfHostedOnly) {
        let origin = public.route.public_url();
        // CollieSocket applies the origin and query rules together, including on later Signal updates.
        env.extend([
            (
                "MOLLY_ALLOWED_ENDPOINTS".into(),
                serde_json::json!([&origin]).to_string(),
            ),
            (
                "MOLLY_REQUIRED_ENDPOINT_QUERIES".into(),
                serde_json::json!([format!("{origin}/?up=1")]).to_string(),
            ),
        ]);
    }
    if let Some(policy) = policy {
        policy.apply(&mut env);
    }
    env
}

fn relay(
    dirs: &Dirs,
    bins: &Bins,
    env: &[(String, String)],
    ready_listener: Option<Arc<TcpListener>>,
    wanted: bool,
) -> Sidecar {
    let envs = with_recovery_port(dirs, env.to_vec());
    let inherited_fds = ready_listener
        .map(|listener| {
            vec![InheritedFd {
                env_var: "READY_LISTEN_FD".into(),
                listener,
            }]
        })
        .unwrap_or_default();
    Sidecar::new(
        Spec {
            program: bins.colliesocket.clone(),
            clear_env: false,
            args: vec![
                "-c".into(),
                dirs.colliesocket_config().display().to_string(),
                "server".into(),
            ],
            envs,
            inherited_fds,
            log: dirs.logs().join("colliesocket.log"),
            backoff: BACKOFF,
            max_backoff: MAX_BACKOFF,
        },
        wanted,
    )
}

fn phone_provider(
    devices: &[enrollment::Device],
    verified: bool,
    remote: Option<&RemoteStatus>,
    molly_enabled: bool,
) -> PhoneProvider {
    if !verified {
        return PhoneProvider::Unverified;
    }
    let destinations = devices
        .iter()
        .filter(|d| molly_enabled || d.mode != "molly_primary");
    let activity_known = destinations.clone().all(|d| d.active.is_some());
    let active: Vec<_> = destinations.filter(|d| d.active == Some(true)).collect();
    if active.is_empty() {
        return if activity_known {
            PhoneProvider::NoActiveDevice
        } else {
            PhoneProvider::Unverified
        };
    }
    if let Some(remote) = remote {
        if active.iter().any(|d| {
            d.endpoint_origin
                .as_ref()
                .is_some_and(|origin| origin != &remote.public_url)
        }) {
            return PhoneProvider::DifferentOrigin;
        }
        if activity_known && active.iter().all(|d| d.endpoint_origin.is_some()) {
            return if remote.provider.responding {
                PhoneProvider::ThisComputer
            } else {
                PhoneProvider::PublicUnavailable
            };
        }
    } else if activity_known && active.iter().all(|d| d.endpoint_origin.is_some()) {
        return PhoneProvider::External;
    }
    PhoneProvider::Unverified
}

impl Supervisor {
    /// End the current run: close its HTTP listener and cancel its Signal listener.
    fn stop_pairing_run(&self) -> Option<String> {
        self.pairing_run
            .lock()
            .unwrap()
            .take()
            .map(|run| run.session_id)
            .filter(|id| !id.is_empty())
    }

    /// Whether a client cancelled the create with this request ID.
    fn create_abandoned(&self, request_id: Option<&str>) -> bool {
        request_id.is_some_and(|id| {
            self.abandoned_creates
                .lock()
                .unwrap()
                .iter()
                .any(|a| a == id)
        })
    }

    /// Cancel what the create with `request_id` started: abort it while it waits for its first offer,
    /// or cancel the session it created. A run started by any other create is left alone.
    fn cancel_create(&self, request_id: String) -> Reply {
        if !valid_request_id(&request_id) {
            return Reply::err("invalid pairing request ID");
        }
        {
            let mut abandoned = self.abandoned_creates.lock().unwrap();
            if !abandoned.contains(&request_id) {
                if abandoned.len() >= MAX_ABANDONED_CREATES {
                    abandoned.pop_front();
                }
                abandoned.push_back(request_id.clone());
            }
        }
        // A create still running sees the mark and stops; wait for it, then look at what it left.
        let _command = self.pairing_commands.lock().unwrap();
        let session_id = self
            .pairing_run
            .lock()
            .unwrap()
            .as_ref()
            .filter(|run| run.request_id.as_deref() == Some(request_id.as_str()))
            .map(|run| run.session_id.clone());
        match session_id {
            Some(session_id) if !session_id.is_empty() => self.cancel_session(session_id),
            _ => Reply {
                ok: true,
                detail: Some(serde_json::json!({
                    "request_id": request_id,
                    "state": "not_active",
                })),
                ..Default::default()
            },
        }
    }

    /// Cancel `session_id` for a client. The caller holds `pairing_commands`.
    fn cancel_session(&self, session_id: String) -> Reply {
        let mut reply = self.handle(Request::PairingCancel {
            session_id: session_id.clone(),
        });
        if reply.error.as_deref() == Some("session_consumed") {
            if let Some(paired) = self.signal_import_result(&session_id) {
                reply = paired;
            }
        }
        let mut run = self.pairing_run.lock().unwrap();
        if run.as_ref().is_some_and(|run| run.session_id == session_id) {
            if reply.ok {
                *run = None;
            } else if let Some(run) = run.as_mut() {
                // Stop Signal delivery even when CollieSocket could not confirm the cancel.
                run.signal = None;
            }
        }
        drop(run);
        reply
    }

    /// Apply `f` to the current run while it still belongs to Signal listener `id`.
    fn with_signal_run<T>(&self, id: u64, f: impl FnOnce(&mut PairingRun) -> T) -> Option<T> {
        let mut run = self.pairing_run.lock().unwrap();
        run.as_mut()
            .filter(|run| run.signal.as_ref().is_some_and(|signal| signal.id == id))
            .map(f)
    }

    /// Start `pairing listen-signal`, wait for its first offer and keep following its output.
    fn begin_signal(
        self: &Arc<Self>,
        mut child: Child,
        before: Option<Vec<enrollment::Device>>,
        request_id: Option<&str>,
    ) -> Result<serde_json::Value, &'static str> {
        let id = self.signal_runs.fetch_add(1, Ordering::SeqCst) + 1;
        let (Some(stdout), stdin) = (child.stdout.take(), child.stdin.take()) else {
            let _ = child.kill();
            let _ = child.wait();
            return Err("signal_unavailable");
        };
        let child = Arc::new(Mutex::new(child));
        *self.pairing_run.lock().unwrap() = Some(PairingRun {
            session_id: String::new(),
            request_id: request_id.map(str::to_owned),
            listener: None,
            enrollment: None,
            signal: Some(SignalRun {
                id,
                stdin,
                child: Arc::clone(&child),
                offer: serde_json::Value::Null,
                qr: serde_json::Value::Null,
                offer_seq: 0,
                rejected: None,
                rejected_seq: 0,
                error: None,
                finished: false,
                pasted: false,
            }),
        });
        let (ready, first_event) = mpsc::sync_channel(1);
        let sup = Arc::clone(self);
        thread::spawn(move || sup.watch_signal(id, stdout, child, before, ready));
        let deadline = Instant::now() + SIGNAL_OFFER_TIMEOUT;
        loop {
            // Wake often enough to notice a client cancelling this create.
            let waited = first_event.recv_timeout(
                deadline
                    .saturating_duration_since(Instant::now())
                    .min(Duration::from_millis(100)),
            );
            let mut run = self.pairing_run.lock().unwrap();
            let Some(signal) = run
                .as_ref()
                .and_then(|run| run.signal.as_ref())
                .filter(|signal| signal.id == id)
            else {
                return Err("signal_unavailable");
            };
            if self.create_abandoned(request_id) {
                // Closing stdin makes CollieSocket cancel the session, even one it has not offered yet.
                *run = None;
                return Err("pairing_cancelled");
            }
            // The listener may already have ended and wiped its offer: that is a failure.
            if signal.offer_seq > 0 && signal.offer.is_object() && signal.qr.is_object() {
                let mut detail = signal.offer.clone();
                for field in ["payload_json", "size", "path"] {
                    detail[field] = signal.qr[field].clone();
                }
                detail["transport"] = "signal".into();
                detail["signal"] = signal.view();
                return Ok(detail);
            }
            let failed = signal
                .finished
                .then(|| signal.error.unwrap_or("signal_unavailable"));
            let timed_out = Instant::now() >= deadline
                || matches!(waited, Err(mpsc::RecvTimeoutError::Disconnected));
            if failed.is_some() || timed_out {
                // Dropping the run closes stdin, which cancels any session CollieSocket created.
                *run = None;
                return Err(failed.unwrap_or("signal_unavailable"));
            }
        }
    }

    /// Follow one listener's events until its result, then make sure it has exited.
    fn watch_signal(
        self: Arc<Self>,
        id: u64,
        stdout: ChildStdout,
        child: Arc<Mutex<Child>>,
        before: Option<Vec<enrollment::Device>>,
        ready: mpsc::SyncSender<()>,
    ) {
        use pairing::SignalEvent;
        let mut reader = BufReader::new(stdout);
        let mut session: Option<String> = None;
        let mut result_seen = false;
        // The session to cancel again: CollieSocket could not store a cancellation, or the run died.
        let mut cancel_again = None;
        while let Ok(Some(event)) = pairing::read_signal_event(&mut reader) {
            match event {
                SignalEvent::Offer(offer) => {
                    if session.as_ref().is_some_and(|id| *id != offer.session_id) {
                        break;
                    }
                    let Ok(qr) = pairing::signal_qr(&offer) else {
                        break;
                    };
                    session = Some(offer.session_id.clone());
                    self.with_signal_run(id, |run| {
                        run.session_id = offer.session_id.clone();
                        let signal = run.signal.as_mut().expect("signal run");
                        if signal.offer_seq == 0 {
                            signal.offer = serde_json::json!({
                                "offer_json": offer.offer_json,
                                "offer": offer.offer,
                            });
                            if let Some(device) = offer.bridge_device_id {
                                signal.offer["bridge_device_id"] = device.into();
                            }
                        }
                        signal.qr = qr;
                        signal.offer_seq += 1;
                    });
                }
                SignalEvent::Rejected { session_id, error } => {
                    if session.as_deref() == Some(session_id.as_str()) {
                        self.with_signal_run(id, |run| {
                            let signal = run.signal.as_mut().expect("signal run");
                            signal.rejected = Some(error);
                            signal.rejected_seq += 1;
                        });
                    }
                }
                SignalEvent::Result {
                    ok,
                    error,
                    session_id,
                } => {
                    // Success must name the announced session; a failure may name none.
                    let valid = match (&session, &session_id) {
                        (Some(announced), Some(id)) => announced == id,
                        _ => !ok,
                    };
                    if !valid {
                        break;
                    }
                    result_seen = true;
                    if error == Some("state_unavailable") {
                        cancel_again = session_id.or_else(|| session.clone());
                    }
                    let pasted = self
                        .with_signal_run(id, |run| run.signal.as_ref().is_some_and(|s| s.pasted))
                        .unwrap_or(false);
                    if ok && !pasted {
                        let _change = self.changes.lock().unwrap();
                        let (enrollment, _, _) = self.pairing_accepted(before.as_deref());
                        self.with_signal_run(id, |run| run.enrollment = enrollment);
                    } else if !ok {
                        self.with_signal_run(id, |run| {
                            let signal = run.signal.as_mut().expect("signal run");
                            signal.error = error;
                            // The session stays open: show the plain offer so a scan goes straight to Share.
                            if matches!(error, Some("signal_unavailable" | "signal_protocol_error"))
                                && signal.offer_seq > 0
                            {
                                if let Ok(offline) = pairing::transport_offer(&signal.offer, None) {
                                    signal.qr = serde_json::json!({
                                        "payload_json": offline["payload_json"],
                                        "size": offline["size"],
                                        "path": offline["path"],
                                    });
                                    signal.offer_seq += 1;
                                }
                            }
                        });
                    }
                    break;
                }
            }
            let _ = ready.try_send(());
        }
        if result_seen {
            reap(&child, Duration::from_secs(5));
        } else {
            cancel_again = session.clone();
            // Killed, crashed or broke the interface: treat it as state_unavailable and cancel the session.
            reap(&child, Duration::ZERO);
            self.with_signal_run(id, |run| {
                run.signal.as_mut().expect("signal run").error = Some(if session.is_some() {
                    "state_unavailable"
                } else {
                    "signal_unavailable"
                });
            });
        }
        // A state_unavailable result or a dead listener may leave the session active.
        if let Some(session_id) = cancel_again {
            let _ = self.handle(Request::PairingCancel { session_id });
        }
        self.with_signal_run(id, |run| {
            let signal = run.signal.as_mut().expect("signal run");
            signal.finished = true;
            // The QR is a bearer credential: keep it only while Paste can still use the session.
            if !matches!(
                signal.error,
                Some("signal_unavailable" | "signal_protocol_error")
            ) {
                signal.qr = serde_json::Value::Null;
                signal.offer = serde_json::Value::Null;
            }
        });
        let _ = ready.try_send(());
    }

    /// When a cancel finds the session consumed, wait for this run's Signal listener to report
    /// its own import, so the user sees that pairing succeeded rather than an error.
    fn signal_import_result(&self, session_id: &str) -> Option<Reply> {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            {
                let run = self.pairing_run.lock().unwrap();
                let run = run.as_ref().filter(|run| run.session_id == session_id)?;
                let signal = run.signal.as_ref()?;
                if signal.finished {
                    return (signal.error.is_none() && !signal.pasted).then(|| Reply {
                        ok: true,
                        detail: Some(serde_json::json!({
                            "session_id": session_id,
                            "state": "consumed",
                            "enrollment": run.enrollment,
                        })),
                        ..Default::default()
                    });
                }
            }
            if Instant::now() >= deadline {
                return None;
            }
            thread::sleep(Duration::from_millis(50));
        }
    }

    /// Record a newly accepted pairing request and start the relay. The caller holds `changes`.
    fn pairing_accepted(
        &self,
        before: Option<&[enrollment::Device]>,
    ) -> (Option<enrollment::Device>, Option<String>, Status) {
        let warning = fs::write(self.dirs.enrolled_flag(), b"")
            .err()
            .map(|error| format!("Could not save Pack's enrollment marker: {error}"));
        self.invalidate_devices();
        if !self.dirs.relay_paused().exists() {
            self.services.lock().unwrap().colliesocket.start();
        }
        let status = self.status();
        let enrollment = before
            .filter(|_| status.devices_verified)
            .and_then(|before| pairing::imported_device(before, &status.devices))
            .cloned();
        (enrollment, warning, status)
    }

    /// Check the request, then start a Signal listener or create an offline offer.
    fn start_pairing(
        &self,
        host_label: &str,
        ttl_seconds: u16,
        intent: PairingIntent,
        account_id: Option<&str>,
        signal: bool,
    ) -> Result<PairingStart, String> {
        if !(1..=600).contains(&ttl_seconds) {
            return Err("pairing TTL must be between 1 and 600 seconds".into());
        }
        let _change = self.changes.lock().unwrap();
        let services = self.services.lock().unwrap();
        let mut before = None;
        let bridge = match intent {
            PairingIntent::PairBridge if account_id.is_some() => {
                return Err("account ID is only used to add a linked device".into());
            }
            PairingIntent::PairBridge => None,
            PairingIntent::AddReceiver => {
                let Some(devices) = self.read_devices(&services.relay_env) else {
                    return Err("CollieSocket could not verify which accounts are paired. Check Accounts & devices.".into());
                };
                let selected = enrollment::select_bridge(&devices, account_id)
                    .map(|(id, device)| (id.to_owned(), device))?;
                before = Some(devices);
                Some(selected)
            }
        };
        let origin = services
            .saved_route
            .as_ref()
            .and_then(|r| pairing::provider_origin(r.endpoint_policy, Some(&r.route.public_url())))
            .or_else(|| services.molly.as_ref().map(|p| p.origin.clone()));
        let account = bridge.as_ref().map(|(id, _)| id.as_str());
        if signal {
            if before.is_none() {
                before = self.read_devices(&services.relay_env);
            }
            let child = pairing::listen_signal(
                &self.dirs,
                &self.bins.colliesocket,
                &services.relay_env,
                host_label,
                ttl_seconds,
                origin.as_deref(),
                account,
            )?;
            return Ok(PairingStart::Signal(child, before));
        }
        let mut value = pairing::create(
            &self.dirs,
            &self.bins.colliesocket,
            &services.relay_env,
            host_label,
            ttl_seconds,
            origin.as_deref(),
            account,
        )?;
        if let Some((_, device)) = bridge {
            value["bridge_device_id"] = serde_json::json!(device);
        }
        Ok(PairingStart::Offline(value))
    }

    fn start_pairing_http(
        self: &Arc<Self>,
        session_id: String,
        expires_at: i64,
        listen: Option<SocketAddr>,
        submit_url: Option<&str>,
        request_id: Option<String>,
    ) -> Option<String> {
        let (listener, url) = pairing_http_endpoint(listen, submit_url, local_lan_ip)
            .map_or((None, None), |(listener, url)| (Some(listener), Some(url)));
        *self.pairing_run.lock().unwrap() = Some(PairingRun {
            session_id: session_id.clone(),
            request_id,
            listener,
            enrollment: None,
            signal: None,
        });
        if url.is_some() {
            let sup = Arc::clone(self);
            thread::spawn(move || {
                let connections = Arc::new(AtomicUsize::new(0));
                while !sup.stop.load(Ordering::SeqCst) && pairing::unix_now() < expires_at {
                    let accepted = {
                        let run = sup.pairing_run.lock().unwrap();
                        run.as_ref()
                            .filter(|run| run.session_id == session_id)
                            .and_then(|run| run.listener.as_ref())
                            .map(TcpListener::accept)
                    };
                    match accepted {
                        Some(Ok((mut stream, _))) => {
                            if connections.load(Ordering::Relaxed) >= MAX_PAIRING_CONNECTIONS {
                                continue;
                            }
                            connections.fetch_add(1, Ordering::Relaxed);
                            let connections = Arc::clone(&connections);
                            let sup = Arc::clone(&sup);
                            let session_id = session_id.clone();
                            thread::spawn(move || {
                                let _ = stream.set_nonblocking(true);
                                let _ = stream.set_write_timeout(Some(Duration::from_secs(3)));
                                let (status, body) =
                                    sup.pairing_http_request(&mut stream, &session_id, expires_at);
                                http_reply(&mut stream, status, &body);
                                connections.fetch_sub(1, Ordering::Relaxed);
                            });
                        }
                        Some(Err(error)) if error.kind() == std::io::ErrorKind::WouldBlock => {
                            thread::sleep(Duration::from_millis(30));
                        }
                        _ => break,
                    }
                }
                if let Some(run) = sup
                    .pairing_run
                    .lock()
                    .unwrap()
                    .as_mut()
                    .filter(|run| run.session_id == session_id)
                {
                    run.listener = None;
                }
            });
        }
        url
    }

    fn pairing_http_request(
        &self,
        stream: &mut TcpStream,
        session_id: &str,
        expires_at: i64,
    ) -> (&'static str, Vec<u8>) {
        let mut header = Vec::with_capacity(512);
        let mut byte = [0u8; 1];
        let remaining = expires_at.saturating_sub(pairing::unix_now()).clamp(0, 5) as u64;
        let deadline = Instant::now() + Duration::from_secs(remaining);
        while header.len() < 4096 {
            if read_before(stream, &mut byte, deadline).is_err() {
                return (
                    "400 Bad Request",
                    br#"{"error":"invalid_request"}"#.to_vec(),
                );
            }
            header.push(byte[0]);
            if header.ends_with(b"\r\n\r\n") {
                break;
            }
        }
        if !header.ends_with(b"\r\n\r\n") {
            return (
                "431 Request Header Fields Too Large",
                br#"{"error":"invalid_request"}"#.to_vec(),
            );
        }
        let Ok(text) = std::str::from_utf8(&header) else {
            return (
                "400 Bad Request",
                br#"{"error":"invalid_request"}"#.to_vec(),
            );
        };
        let mut lines = text.split("\r\n");
        if !matches!(
            lines.next(),
            Some("POST /pairing/v1/submit HTTP/1.0" | "POST /pairing/v1/submit HTTP/1.1")
        ) {
            return ("404 Not Found", br#"{"error":"invalid_session"}"#.to_vec());
        }
        let mut length = None;
        let mut bad = false;
        for line in lines {
            if line.is_empty() {
                continue;
            }
            let Some((name, value)) = line.split_once(':') else {
                bad = true;
                break;
            };
            if name.is_empty()
                || !name
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"!#$%&'*+-.^`_|~".contains(&byte))
                || name.eq_ignore_ascii_case("transfer-encoding")
            {
                bad = true;
                break;
            }
            if name.eq_ignore_ascii_case("content-length") {
                if length.is_some()
                    || value.trim().is_empty()
                    || !value.trim().bytes().all(|b| b.is_ascii_digit())
                {
                    bad = true;
                    break;
                }
                length = Some(value.trim().parse::<usize>().unwrap_or(usize::MAX));
            }
        }
        if bad {
            return (
                "400 Bad Request",
                br#"{"error":"invalid_request"}"#.to_vec(),
            );
        }
        let Some(length) = length else {
            return (
                "411 Length Required",
                br#"{"error":"invalid_request"}"#.to_vec(),
            );
        };
        if length > pairing::MAX_REQUEST_BYTES {
            return (
                "413 Payload Too Large",
                br#"{"error":"input_too_large"}"#.to_vec(),
            );
        }
        let mut body = vec![0; length];
        if read_before(stream, &mut body, deadline).is_err() {
            return (
                "400 Bad Request",
                br#"{"error":"invalid_request"}"#.to_vec(),
            );
        }
        let Ok(value) = serde_json::from_slice::<PairingSessionId>(&body) else {
            return (
                "400 Bad Request",
                br#"{"error":"invalid_request"}"#.to_vec(),
            );
        };
        if value.session_id != session_id {
            return (
                "400 Bad Request",
                br#"{"error":"invalid_session"}"#.to_vec(),
            );
        }
        let _command = self.pairing_commands.lock().unwrap();
        if pairing::unix_now() >= expires_at {
            return ("410 Gone", br#"{"error":"session_expired"}"#.to_vec());
        }
        let active = self
            .pairing_run
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|run| run.session_id == session_id && run.listener.is_some());
        if !active || self.stop.load(Ordering::SeqCst) {
            return ("404 Not Found", br#"{"error":"invalid_session"}"#.to_vec());
        }
        let reply = self.handle(Request::PairingSubmit {
            request_base64: pairing::encode_request(&body),
        });
        if reply.ok {
            let receipt = reply
                .detail
                .as_ref()
                .and_then(|v| v.get("receipt_json"))
                .and_then(serde_json::Value::as_str)
                .unwrap_or("");
            if !receipt.is_empty() {
                return ("200 OK", receipt.as_bytes().to_vec());
            }
        }
        let code = reply.error.as_deref().unwrap_or("state_unavailable");
        let (status, safe) = match code {
            "session_expired" | "session_consumed" => ("410 Gone", code),
            "invalid_session" => ("404 Not Found", code),
            "input_too_large" => ("413 Payload Too Large", code),
            "invalid_envelope"
            | "invalid_request"
            | "invalid_json"
            | "invalid_offer"
            | "invalid_enrollment"
            | "invalid_endpoint"
            | "invalid_key"
            | "unsupported_version"
            | "capability_required"
            | "encryption_required" => ("400 Bad Request", code),
            "unsupported_intent"
            | "capacity_exceeded"
            | "queue_full"
            | "idempotency_conflict"
            | "epoch_conflict"
            | "state_unavailable" => ("409 Conflict", code),
            _ => ("409 Conflict", "state_unavailable"),
        };
        (
            status,
            serde_json::to_vec(&serde_json::json!({"error":safe})).unwrap(),
        )
    }

    fn invalidate_devices(&self) {
        *self.devices.lock().unwrap() = None;
    }

    fn read_devices(&self, env: &[(String, String)]) -> Option<Vec<enrollment::Device>> {
        enrollment::status(
            &self.bins.colliesocket,
            &self.dirs.colliesocket_config(),
            env,
        )
    }

    fn devices(&self, env: &[(String, String)]) -> (Vec<enrollment::Device>, bool) {
        let mut cache = self.devices.lock().unwrap();
        let ttl = match cache.as_ref().and_then(|s| s.reported.as_ref()) {
            Some(_) => DEVICE_CACHE_TTL,
            None => DEVICE_UNVERIFIED_TTL,
        };
        if cache
            .as_ref()
            .is_none_or(|snapshot| snapshot.checked_at.elapsed() >= ttl)
        {
            let result = self.read_devices(env);
            *cache = Some(DeviceSnapshot {
                checked_at: Instant::now(),
                reported: result,
            });
        }
        match cache
            .as_ref()
            .and_then(|snapshot| snapshot.reported.as_ref())
        {
            Some(devices) => (devices.clone(), true),
            None if self.dirs.enrolled_flag().exists() => {
                (vec![enrollment::Device::unverified()], false)
            }
            None => (vec![], false),
        }
    }

    fn status(&self) -> Status {
        let barkup = self.barkup.as_ref().map(Barkup::status);
        let services = self.services.lock().unwrap();
        let (devices, devices_verified) = self.devices(&services.relay_env);
        let enrolled = has_enrollment(&self.dirs, devices_verified.then_some(&devices));
        let relay_enabled = !self.dirs.relay_paused().exists();
        let local_provider_enabled = self.whistle.wanted();
        let mut colliesocket = services.colliesocket.status(
            services.colliesocket.wanted()
                && sidecar_responding(&services.colliesocket, self.settings.ready_port, ready),
        );
        if relay_enabled && !enrolled && colliesocket.state == "stopped" {
            colliesocket.state = "not-enrolled".into();
        }
        let remote = services.saved_route.as_ref().map(|saved| {
            let active = services.remote.as_ref().filter(|r| r.route == saved.route);
            let stopped = || crate::proto::SidecarStatus {
                state: "stopped".into(),
                pid: None,
                restarts: 0,
                last_exit: services.route_error.clone(),
                responding: false,
            };
            RemoteStatus {
                public_url: saved.route.public_url(),
                tls_ends: saved.route.tls_ends().into(),
                route: saved.route.clone(),
                endpoint_policy: saved.endpoint_policy,
                provider: active
                    .map(|r| {
                        let responding = if r.provider.has_inherited_fd() {
                            sidecar_responding(
                                &r.provider,
                                self.settings.public_whistle_port,
                                whistle_ready,
                            )
                        } else {
                            sidecar_responding(
                                &r.provider,
                                self.settings.public_whistle_port,
                                listening,
                            )
                        };
                        r.provider.status(responding)
                    })
                    .unwrap_or_else(stopped),
                tunnel: active
                    .and_then(|r| r.tunnel.as_ref().map(|t| t.status(true)))
                    .or_else(|| {
                        matches!(
                            saved.route,
                            Route::Tuns { .. } | Route::Sish { .. } | Route::Cloudflare { .. }
                        )
                        .then(stopped)
                    }),
                route_revision: services.route_revision,
                supervisor_instance: services.supervisor_instance.clone(),
                active: active.is_some(),
                start_error: services.route_error.clone(),
            }
        });
        Status {
            supervisor_pid: std::process::id(),
            pairing_host_label: pairing::default_host_label(),
            whistle_url: whistle_url(self.settings.whistle_port),
            whistle: self.whistle.status(
                local_provider_enabled
                    && sidecar_responding(&self.whistle, self.settings.whistle_port, listening),
            ),
            colliesocket,
            enrolled,
            relay_enabled,
            molly_incomplete: devices_verified
                && services
                    .molly
                    .as_ref()
                    .is_some_and(|policy| !policy.covers(&devices)),
            molly_origin: services.molly.as_ref().map(|p| p.origin.clone()),
            local_provider_enabled,
            phone_provider: phone_provider(
                &devices,
                devices_verified,
                remote.as_ref(),
                services.molly.is_some(),
            ),
            devices,
            devices_verified,
            remote,
            barkup,
        }
    }

    fn status_reply(&self) -> Reply {
        Reply {
            ok: true,
            status: Some(self.status()),
            ..Default::default()
        }
    }

    fn clear_route(&self, expected_identity: Option<crate::proto::RouteIdentity>) -> Reply {
        let _change = self.changes.lock().unwrap();
        let mut services = self.services.lock().unwrap();
        if let Some(expected) = expected_identity {
            let current = services
                .saved_route
                .as_ref()
                .map(|_| crate::proto::RouteIdentity {
                    supervisor_pid: std::process::id(),
                    route_revision: services.route_revision,
                    supervisor_instance: services.supervisor_instance.clone(),
                });
            if current.as_ref() != Some(&expected) {
                return Reply::err("The saved public route changed after confirmation. Refresh status and confirm the current route.");
            }
        }
        if let Some(b) = &self.barkup {
            if let Err(e) = b.restrict_to(None) {
                return Reply::err(e);
            }
        }
        if let Err(e) = self.dirs.remote().clear() {
            let effective = self.dirs.remote().load();
            if effective != services.saved_route {
                services.route_revision = services.route_revision.wrapping_add(1);
                services.saved_route = effective.clone();
                services.route_error = Some("Route files changed but cleanup did not finish. Review settings and try again.".into());
                services.remote = None;
                self.update_relay_policy(&mut services, effective.as_ref());
            }
            return Reply::err(e);
        }
        services.route_revision = services.route_revision.wrapping_add(1);
        services.saved_route = None;
        services.route_error = None;
        services.remote = None;
        self.update_relay_policy(&mut services, None);
        self.invalidate_devices();
        drop(services);
        self.status_reply()
    }

    fn update_relay_policy(&self, services: &mut Services, config: Option<&PublicConfig>) {
        let env = relay_env(config, services.molly.as_ref());
        if services.relay_env != env {
            let wanted = services.colliesocket.wanted();
            services.colliesocket.stop();
            services.colliesocket = relay(
                &self.dirs,
                &self.bins,
                &env,
                services.ready_listener.clone(),
                wanted,
            );
            services.relay_env = env;
            self.invalidate_devices();
        }
    }

    fn set_molly(
        &self,
        origin: Option<String>,
        parameters: Option<crate::proto::MollyParameters>,
        replace: bool,
    ) -> Result<Reply, String> {
        let _change = self.changes.lock().unwrap();
        // The change guard serializes writers. Status can still read services during import.
        let (config, current_env) = {
            let services = self.services.lock().unwrap();
            (services.saved_route.clone(), services.relay_env.clone())
        };
        let mut accepted = None;
        let policy = if let Some(origin) = origin {
            let devices = self
                .read_devices(&current_env)
                .ok_or("Could not verify existing devices.")?;
            let line = parameters.as_ref().map(|p| p.0.trim());
            let policy = molly::Policy::new(&origin, &devices, line, replace)?;
            if !policy.compatible(config.as_ref()) {
                return Err("Use Pack’s configured push server for Molly.".into());
            }
            if let Some(line) = line {
                let env = relay_env(config.as_ref(), Some(&policy));
                let result =
                    molly::import(&self.bins.colliesocket, &self.dirs, &env, line, replace);
                // The sidecar may have committed even if its receipt never arrived.
                self.invalidate_devices();
                accepted = Some(result?);
            }
            Some(policy)
        } else {
            None
        };
        molly::Policy::save(&self.dirs, policy.as_ref()).map_err(|_| {
            if accepted.is_some() {
                "CollieSocket registered Molly but Pack could not save settings. Check Accounts & devices. If needed, turn off Molly notifications and resume them without importing again."
            } else {
                "Could not save Molly settings."
            }
        })?;
        let mut services = self.services.lock().unwrap();
        services.molly = policy;
        self.update_relay_policy(&mut services, config.as_ref());
        drop(services);
        let mut reply = if accepted.is_some() {
            let (_, warning, status) = self.pairing_accepted(None);
            Reply {
                ok: true,
                status: Some(status),
                cleanup_warning: warning,
                ..Default::default()
            }
        } else {
            self.status_reply()
        };
        reply.detail = Some(serde_json::json!({"provider_accepted":accepted}));
        Ok(reply)
    }

    /// Give one connected phone a new backup offer. The offer itself stays in this function.
    fn offer_backup(&self, account: &str, receiver: &str) -> Result<serde_json::Value, String> {
        let barkup = self.barkup.as_ref().ok_or(NO_BARKUP)?;
        // The send is a CollieSocket process of its own, so it must respect the pause itself.
        let check_paused = || {
            if self.dirs.relay_paused().exists() {
                return Err(
                    "CollieSocket is paused, so nothing was sent. Resume it and try again.",
                );
            }
            Ok(())
        };
        check_paused()?;
        let (offer, line) = barkup.pair(true)?;
        // Settings may have changed while Barkup made the offer. SetRelay and SetBarkup need this lock before they
        // answer, so a pause or stop of Barkup that was already reported is seen here.
        let env = {
            let services = self.services.lock().unwrap();
            check_paused()?;
            if !barkup.phone_ready() {
                return Err("Phone backups were turned off or are restarting, so nothing was sent. Try again.".into());
            }
            let env = services.relay_env.clone();
            // Stop does not wait for this lock, and the check above can take a moment. So this comes last.
            if self.stop.load(Ordering::SeqCst) {
                return Err(STOPPING.into());
            }
            env
        };
        let code = backup_offer::send(&self.dirs, &self.bins, &env, &line, account, receiver)?;
        Ok(serde_json::json!({
            "confirmation_code": code,
            "expires_at": offer.expires_at,
        }))
    }

    fn handle(&self, req: Request) -> Reply {
        match req {
            Request::SetMolly {
                origin,
                parameters,
                replace,
            } => self
                .set_molly(origin, parameters, replace)
                .unwrap_or_else(Reply::err),
            Request::Ping => Reply {
                ok: true,
                ..Default::default()
            },
            Request::Status => self.status_reply(),
            Request::LogsInfo => {
                let runtime_kind = runtime_kind();
                let info = crate::paths::logs_info(
                    &self.dirs,
                    runtime_kind,
                    crate::proto::LogPathSource::Supervisor,
                );
                Reply {
                    ok: true,
                    detail: serde_json::to_value(info).ok(),
                    ..Default::default()
                }
            }
            Request::ReadLogs { service, max_lines } => {
                match read_service_logs(&self.dirs, &service, max_lines) {
                    Ok(tail) => Reply {
                        ok: true,
                        detail: serde_json::to_value(tail).ok(),
                        ..Default::default()
                    },
                    Err(error) => Reply::err(error),
                }
            }
            Request::SshPublicKey => {
                let _changes = self.changes.lock().unwrap();
                match self.dirs.remote().ensure_ssh_key() {
                    Ok(public_key) => Reply {
                        ok: true,
                        detail: Some(serde_json::json!({ "public_key": public_key })),
                        ..Default::default()
                    },
                    Err(error) => Reply::err(error),
                }
            }
            Request::ProviderCredentials => {
                let services = self.services.lock().unwrap();
                let Some(saved) = services.saved_route.as_ref() else {
                    return Reply::err("No public push server route is configured.");
                };
                let Some(password) = self.dirs.remote().provider_token_value() else {
                    return Reply::err(
                        "The public push server has no subscriber password yet. Save the route again.",
                    );
                };
                let creds = ProviderCredentials {
                    public_url: saved.route.public_url(),
                    user: "collie".into(),
                    password,
                    tls_ends: saved.route.tls_ends().into(),
                };
                Reply {
                    ok: true,
                    detail: serde_json::to_value(creds).ok(),
                    ..Default::default()
                }
            }
            Request::PhoneLink => match phone_link::configured_phone_link(
                &self.bins.colliesocket,
                &self.dirs.colliesocket_config(),
            ) {
                Ok(link) => Reply {
                    ok: true,
                    detail: serde_json::to_value(link).ok(),
                    ..Default::default()
                },
                Err(error) => Reply::err(error),
            },
            Request::PairingCreate {
                host_label,
                ttl_seconds,
                intent,
                account_id,
                ..
            } => match self.start_pairing(
                &host_label,
                ttl_seconds,
                intent,
                account_id.as_deref(),
                false,
            ) {
                Ok(PairingStart::Offline(value)) => Reply {
                    ok: true,
                    detail: Some(value),
                    ..Default::default()
                },
                Ok(PairingStart::Signal(..)) => unreachable!("offline pairing never starts Signal"),
                Err(error) => Reply::err(error),
            },
            Request::EnrollmentRevoke {
                account_id,
                receiver_id,
            } => {
                let _change = self.changes.lock().unwrap();
                let services = self.services.lock().unwrap();
                let account = match account_id {
                    Some(id) => id,
                    None => {
                        let Some(devices) = self.read_devices(&services.relay_env) else {
                            return Reply::err("Could not verify enrolled receivers");
                        };
                        let mut accounts = devices
                            .into_iter()
                            .filter(|device| {
                                device.receiver_id.as_deref() == Some(receiver_id.as_str())
                            })
                            .filter_map(|device| device.account_id);
                        match (accounts.next(), accounts.next()) {
                            (Some(id), None) => id,
                            _ => return Reply::err("Specify an account ID for this receiver"),
                        }
                    }
                };
                let result = enrollment::revoke(
                    &self.bins.colliesocket,
                    &self.dirs.colliesocket_config(),
                    &services.relay_env,
                    &account,
                    &receiver_id,
                );
                self.invalidate_devices();
                match result {
                    Ok(value) => Reply {
                        ok: true,
                        detail: Some(value),
                        ..Default::default()
                    },
                    Err(error) => Reply::err(error),
                }
            }
            Request::PairingStatus { session_id } => {
                let _change = self.changes.lock().unwrap();
                let services = self.services.lock().unwrap();
                match pairing::status(
                    &self.dirs,
                    &self.bins.colliesocket,
                    &services.relay_env,
                    &session_id,
                ) {
                    Ok(mut value) => {
                        let run = self.pairing_run.lock().unwrap();
                        let run = run.as_ref().filter(|run| run.session_id == session_id);
                        if let Some(enrollment) = run.and_then(|run| run.enrollment.as_ref()) {
                            value["enrollment"] = serde_json::json!(enrollment);
                        }
                        if let Some(signal) = run.and_then(|run| run.signal.as_ref()) {
                            value["signal"] = signal.view();
                        }
                        Reply {
                            ok: true,
                            detail: Some(value),
                            ..Default::default()
                        }
                    }
                    Err(error) => Reply::err(error),
                }
            }
            Request::PairingCancel { session_id } => {
                let _change = self.changes.lock().unwrap();
                let services = self.services.lock().unwrap();
                match pairing::cancel(
                    &self.dirs,
                    &self.bins.colliesocket,
                    &services.relay_env,
                    &session_id,
                ) {
                    Ok(value) => Reply {
                        ok: true,
                        detail: Some(value),
                        ..Default::default()
                    },
                    Err(error) => Reply::err(error),
                }
            }
            // Takes `pairing_commands`: never call it while holding that lock.
            Request::PairingCancelCreate { request_id } => self.cancel_create(request_id),
            Request::PairingSubmit { request_base64 } => {
                let bytes = match pairing::decode_request_base64(&request_base64) {
                    Ok(bytes) => bytes,
                    Err(_) => return Reply::err("invalid or oversized sealed pairing request"),
                };
                let session = serde_json::from_slice::<PairingSessionId>(&bytes).ok();
                let _change = self.changes.lock().unwrap();
                let services = self.services.lock().unwrap();
                let before = self.read_devices(&services.relay_env);
                match pairing::submit(
                    &self.dirs,
                    &self.bins.colliesocket,
                    &services.relay_env,
                    &bytes,
                ) {
                    Ok(receipt_json) => {
                        if let Some(run) = self.pairing_run.lock().unwrap().as_mut().filter(|run| {
                            session
                                .as_ref()
                                .is_some_and(|session| run.session_id == session.session_id)
                        }) {
                            run.listener = None;
                            if let Some(signal) = run.signal.as_mut() {
                                signal.pasted = true;
                                signal.stdin.take();
                            }
                        }
                        drop(services);
                        let (enrollment, warning, status) =
                            self.pairing_accepted(before.as_deref());
                        if let Some(run) = self.pairing_run.lock().unwrap().as_mut().filter(|run| {
                            session
                                .as_ref()
                                .is_some_and(|session| run.session_id == session.session_id)
                        }) {
                            run.enrollment = enrollment.clone();
                        }
                        Reply {
                            ok: true,
                            detail: Some(serde_json::json!({
                                "receipt_json": receipt_json,
                                "enrollment": enrollment,
                                "warning": warning,
                            })),
                            status: Some(status),
                            ..Default::default()
                        }
                    }
                    Err(error) => Reply::err(error),
                }
            }
            Request::Stop => {
                self.stop.store(true, Ordering::SeqCst);
                Reply {
                    ok: true,
                    ..Default::default()
                }
            }
            Request::SetRoute {
                route,
                cloudflare_token,
                endpoint_policy,
            } => {
                let route = match route.validated() {
                    Ok(r) => r,
                    Err(e) => return Reply::err(e),
                };
                // Keep the saved route and the running sidecars in the same critical section.
                let _change = self.changes.lock().unwrap();
                let mut services = self.services.lock().unwrap();
                if services.molly.as_ref().is_some_and(|p| {
                    !p.compatible(Some(&PublicConfig {
                        route: route.clone(),
                        endpoint_policy,
                    }))
                }) {
                    return Reply::err(
                        "Turn off Molly wakes in Accounts & devices before switching push servers.",
                    );
                }
                let files = self.dirs.remote();
                if route.uses_ssh() && !files.ssh_key().is_file() {
                    return Reply::err(
                        "Pack’s SSH key for this tunnel is missing. Open Collie Whistle & public access and try again.",
                    );
                }
                // A failed earlier write must never revive consent when an old URL returns.
                if let Some(b) = &self.barkup {
                    let current = services.saved_route.as_ref().map(|c| c.route.public_url());
                    if let Err(e) = b.restrict_to(current.as_deref()) {
                        return Reply::err(e);
                    }
                }
                if let Err(e) = files.save(&route, cloudflare_token.as_deref(), endpoint_policy) {
                    return Reply::err(e);
                }
                services.route_revision = services.route_revision.wrapping_add(1);
                services.saved_route = Some(PublicConfig {
                    route: route.clone(),
                    endpoint_policy,
                });
                services.route_error = None;
                // Stop the old tunnel before the new one takes the port.
                services.remote = None;
                if let Some(b) = &self.barkup {
                    if let Err(e) = b.restrict_to(Some(&route.public_url())) {
                        log(
                            &self.dirs,
                            &format!("Public route changed. Check private backups: {e}"),
                        );
                    }
                }
                let config = PublicConfig {
                    route,
                    endpoint_policy,
                };
                self.update_relay_policy(&mut services, Some(&config));
                self.invalidate_devices();
                match start_remote(
                    &self.dirs,
                    &self.bins,
                    &self.settings,
                    config,
                    self.barkup.as_ref(),
                ) {
                    Ok(r) => services.remote = Some(r),
                    Err(e) => {
                        services.route_error = Some(e.clone());
                        drop(services);
                        return Reply::err(e);
                    }
                }
                drop(services);
                self.status_reply()
            }
            Request::SetEndpointPolicy { endpoint_policy } => {
                let _change = self.changes.lock().unwrap();
                let mut services = self.services.lock().unwrap();
                let Some(saved) = services.saved_route.clone() else {
                    return Reply::err(
                        "No public push server route is configured. External push providers are already allowed.",
                    );
                };
                if services.molly.as_ref().is_some_and(|p| {
                    !p.compatible(Some(&PublicConfig {
                        route: saved.route.clone(),
                        endpoint_policy,
                    }))
                }) {
                    return Reply::err(
                        "Turn off Molly wakes in Accounts & devices before switching push servers.",
                    );
                }
                if let Err(e) = self.dirs.remote().save(&saved.route, None, endpoint_policy) {
                    return Reply::err(e);
                }
                let updated = PublicConfig {
                    route: saved.route,
                    endpoint_policy,
                };
                services.route_revision = services.route_revision.wrapping_add(1);
                services.saved_route = Some(updated.clone());
                self.update_relay_policy(&mut services, Some(&updated));
                self.invalidate_devices();
                drop(services);
                self.status_reply()
            }
            Request::ClearRoute => self.clear_route(None),
            Request::ClearRouteIf { expected_identity } => {
                self.clear_route(Some(expected_identity))
            }
            Request::SetRelay { enabled } => {
                let _change = self.changes.lock().unwrap();
                let path = self.dirs.relay_paused();
                let saved = if enabled {
                    match fs::remove_file(path) {
                        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
                        result => result,
                    }
                } else {
                    fs::write(path, b"")
                };
                if let Err(e) = saved {
                    return Reply::err(format!(
                        "Could not save the pause setting for CollieSocket: {e}"
                    ));
                }
                self.invalidate_devices();
                let services = self.services.lock().unwrap();
                let (devices, verified) = self.devices(&services.relay_env);
                let enrolled = has_enrollment(&self.dirs, verified.then_some(&devices));
                services.colliesocket.set_wanted(
                    enabled
                        && (enrolled
                            || matches!(
                                crate::recovery::recovery_endpoint(&self.dirs),
                                Ok(Some(_))
                            )),
                );
                drop(services);
                self.status_reply()
            }
            Request::SetLocalProvider { enabled } => {
                if cfg!(target_os = "android") {
                    let _ = enabled;
                    return Reply::err(
                        "The local unauthenticated KDE push server is not available on Android.",
                    );
                }
                let _change = self.changes.lock().unwrap();
                if let Err(e) = remote::write_private(
                    &self.dirs.local_provider_preference(),
                    if enabled { b"on\n" } else { b"off\n" },
                ) {
                    return Reply::err(e);
                }
                self.whistle.set_wanted(enabled);
                self.status_reply()
            }
            Request::SetBarkup {
                enabled,
                phone,
                tunnel,
                keep_tunnel,
            } => {
                let Some(barkup) = &self.barkup else {
                    return Reply::err(NO_BARKUP);
                };
                let _change = self.changes.lock().unwrap();
                if self.stop.load(Ordering::SeqCst) {
                    return Reply::err(STOPPING);
                }
                let services = self.services.lock().unwrap();
                let origin = if keep_tunnel {
                    barkup.tunnel_origin()
                } else if tunnel {
                    let Some(remote) = services.remote.as_ref().filter(|_| enabled && phone) else {
                        return Reply::err(
                            "Enable phone access and configure public push access first.",
                        );
                    };
                    Some(remote.route.public_url())
                } else {
                    None
                };
                if let Err(e) = barkup.set_enabled(enabled, phone, origin.as_deref()) {
                    return Reply::err(e);
                }
                drop(services);
                self.status_reply()
            }
            kind @ (Request::BarkupPairCreate | Request::BarkupPhonePair) => match self
                .barkup
                .as_ref()
                .map(|b| b.pair(matches!(kind, Request::BarkupPhonePair)))
            {
                Some(Ok((offer, _))) => Reply {
                    ok: true,
                    detail: serde_json::to_value(offer).ok(),
                    ..Default::default()
                },
                Some(Err(error)) => Reply::err(error),
                None => Reply::err(NO_BARKUP),
            },
            Request::BarkupOfferPhone {
                account_id,
                receiver_id,
            } => self
                .offer_backup(&account_id, &receiver_id)
                .map_or_else(Reply::err, |detail| Reply {
                    ok: true,
                    detail: Some(detail),
                    ..Default::default()
                }),
            Request::CheckRoute => {
                let saved = {
                    let s = self.services.lock().unwrap();
                    s.saved_route.as_ref().map(|r| {
                        (
                            r.route.public_url(),
                            crate::proto::RouteIdentity {
                                supervisor_pid: std::process::id(),
                                route_revision: s.route_revision,
                                supervisor_instance: s.supervisor_instance.clone(),
                            },
                        )
                    })
                };
                let (url, identity) = match saved {
                    Some((url, identity)) => (url, identity),
                    None => return Reply::err("No public push server route is configured."),
                };
                match remote::check(&url, Duration::from_secs(15)) {
                    Ok(mut c) => {
                        let s = self.services.lock().unwrap();
                        let now_current = s.route_revision == identity.route_revision
                            && s.supervisor_instance == identity.supervisor_instance
                            && s.saved_route
                                .as_ref()
                                .is_some_and(|r| r.route.public_url() == url);
                        c.route_identity = Some(identity);
                        c.superseded = !now_current;
                        Reply {
                            ok: true,
                            detail: serde_json::to_value(c).ok(),
                            ..Default::default()
                        }
                    }
                    Err(e) => Reply::err(e),
                }
            }
            Request::ImportEnrollment { path } => {
                let _change = self.changes.lock().unwrap();
                let copy = std::path::PathBuf::from(&path);
                // Only files staged in our own incoming directory are accepted: a client cannot make us read anything else.
                let inside = copy.parent().and_then(|p| p.canonicalize().ok())
                    == self.dirs.incoming().canonicalize().ok();
                if !inside {
                    return Reply::err("the enrollment file must be a staged copy");
                }
                let env = self.services.lock().unwrap().relay_env.clone();
                let (r, cleanup_warning) = enrollment::import_with_env(
                    &self.bins.colliesocket,
                    &self.dirs.colliesocket_config(),
                    &copy,
                    Duration::from_secs(30),
                    &env,
                );
                match r {
                    Ok(detail) => {
                        if let Err(e) = fs::write(self.dirs.enrolled_flag(), b"") {
                            return Reply {
                                cleanup_warning,
                                ..Reply::err(format!("imported, but cannot record it: {e}"))
                            };
                        }
                        self.invalidate_devices();
                        if !self.dirs.relay_paused().exists() {
                            self.services.lock().unwrap().colliesocket.start();
                        }
                        Reply {
                            ok: true,
                            detail: Some(detail),
                            status: Some(self.status()),
                            cleanup_warning,
                            ..Default::default()
                        }
                    }
                    Err(e) => Reply {
                        cleanup_warning,
                        ..Reply::err(e)
                    },
                }
            }
        }
    }

    fn create_pairing_transport(self: &Arc<Self>, req: Request) -> Reply {
        let Request::PairingCreate {
            host_label,
            ttl_seconds,
            intent,
            account_id,
            listen,
            submit_url,
            request_id,
        } = req
        else {
            unreachable!();
        };
        if submit_url
            .as_deref()
            .is_some_and(|url| !valid_submit_url(url))
        {
            return Reply::err("invalid pairing submit URL");
        }
        let listen = match listen.as_deref().map(str::parse::<SocketAddr>).transpose() {
            Ok(listen) => listen,
            Err(_) => return Reply::err("invalid pairing listen address"),
        };
        if submit_url.is_some() && listen.is_none() {
            return Reply::err("a custom pairing submit URL requires an explicit listen address");
        }
        if request_id
            .as_deref()
            .is_some_and(|id| !valid_request_id(id))
        {
            return Reply::err("invalid pairing request ID");
        }
        let _command = self.pairing_commands.lock().unwrap();
        if self.stop.load(Ordering::SeqCst) {
            return Reply::err("supervisor is stopping");
        }
        // Cancelled before it ran: keep the current QR, which may belong to another window.
        if self.create_abandoned(request_id.as_deref()) {
            return Reply::err("pairing_cancelled");
        }
        if let Some(session_id) = self.stop_pairing_run() {
            let _ = self.handle(Request::PairingCancel { session_id });
        }
        // Signal carries the request by default. Only an explicit --listen opens a local port.
        let mut signal_error = None;
        if listen.is_none() {
            let started = self.start_pairing(
                &host_label,
                ttl_seconds,
                intent,
                account_id.as_deref(),
                true,
            );
            match started {
                Ok(PairingStart::Signal(child, before)) => {
                    match self.begin_signal(child, before, request_id.as_deref()) {
                        Ok(detail) => {
                            return Reply {
                                ok: true,
                                detail: Some(detail),
                                ..Default::default()
                            }
                        }
                        Err(code) if SIGNAL_FALLBACK_CODES.contains(&code) => {
                            signal_error = Some(code)
                        }
                        Err(code) => return Reply::err(code),
                    }
                }
                Ok(PairingStart::Offline(_)) => {
                    unreachable!("Signal pairing never creates offline")
                }
                Err(error) => return Reply::err(error),
            }
        }
        if self.create_abandoned(request_id.as_deref()) {
            return Reply::err("pairing_cancelled");
        }
        let mut reply = self.handle(Request::PairingCreate {
            host_label,
            ttl_seconds,
            intent,
            account_id,
            listen: None,
            submit_url: None,
            request_id: None,
        });
        if let Some(detail) = reply.detail.as_mut() {
            let Some((id, expiry)) = detail["offer"]["session_id"]
                .as_str()
                .zip(detail["offer"]["expires_at"].as_i64())
            else {
                return Reply::err("CollieSocket returned an invalid pairing offer");
            };
            let url = match listen {
                Some(listen) => self.start_pairing_http(
                    id.to_owned(),
                    expiry,
                    Some(listen),
                    submit_url.as_deref(),
                    request_id,
                ),
                None => {
                    *self.pairing_run.lock().unwrap() = Some(PairingRun {
                        session_id: id.to_owned(),
                        request_id,
                        listener: None,
                        enrollment: None,
                        signal: None,
                    });
                    None
                }
            };
            let mut transport = if url.is_some() { "lan" } else { "offline" };
            match pairing::transport_offer(detail, url.as_deref()) {
                Ok(value) => *detail = value,
                Err(_) => {
                    transport = "offline";
                    if let Some(run) = self.pairing_run.lock().unwrap().as_mut() {
                        run.listener = None;
                    }
                    match pairing::transport_offer(detail, None) {
                        Ok(value) => *detail = value,
                        Err(error) => {
                            if let Some(session_id) = self.stop_pairing_run() {
                                let _ = self.handle(Request::PairingCancel { session_id });
                            }
                            return Reply::err(error);
                        }
                    }
                }
            }
            detail["transport"] = transport.into();
            if let Some(code) = signal_error {
                detail["signal_error"] = code.into();
            }
        }
        reply
    }

    fn serve(self: &Arc<Self>, mut conn: UnixStream) {
        let _ = conn.set_read_timeout(Some(Duration::from_secs(5)));
        let mut line = String::new();
        let n = BufReader::new(&conn).take(16 * 1024).read_line(&mut line);
        let reply = match n {
            Ok(n) if n > 0 => match serde_json::from_str::<Request>(line.trim()) {
                Ok(Request::Ping) => Reply {
                    ok: true,
                    ..Default::default()
                },
                Ok(req @ Request::PairingCreate { .. }) => self.create_pairing_transport(req),
                Ok(Request::PairingCancel { session_id }) => {
                    let _command = self.pairing_commands.lock().unwrap();
                    self.cancel_session(session_id)
                }
                Ok(req) => self.handle(req),
                Err(e) => Reply::err(format!("bad request: {e}")),
            },
            _ => Reply::err("empty request"),
        };
        let _ = writeln!(conn, "{}", serde_json::to_string(&reply).unwrap());
    }
}

/// Run until asked to stop (a `stop` request, SIGTERM or SIGINT). Returns `AlreadyRunning` if another one holds the lock.
pub fn run(dirs: Dirs, bins: Bins, settings: Settings) -> Result<(), Error> {
    run_with_ready_callback(dirs, bins, settings, || {})
}

/// Run a callback after the single supervisor has bound its private control socket.
pub fn run_with_ready_callback(
    dirs: Dirs,
    bins: Bins,
    settings: Settings,
    ready: impl FnOnce(),
) -> Result<(), Error> {
    run_impl(
        dirs,
        bins,
        settings,
        cfg!(feature = "desktop"),
        Arc::new(AtomicBool::new(false)),
        ready,
    )
}

/// Run the same sidecar supervisor without probing KDE's D-Bus provider.
pub fn run_headless(dirs: Dirs, bins: Bins, settings: Settings) -> Result<(), Error> {
    run_headless_with_shutdown(dirs, bins, settings, Arc::new(AtomicBool::new(false)))
}

/// Run the headless supervisor until asked to stop via `Stop`, `SIGTERM`, `SIGINT`, or `shutdown`.
pub fn run_headless_with_shutdown(
    dirs: Dirs,
    bins: Bins,
    settings: Settings,
    shutdown: Arc<AtomicBool>,
) -> Result<(), Error> {
    run_impl(dirs, bins, settings, false, shutdown, || {})
}

fn run_impl(
    dirs: Dirs,
    bins: Bins,
    settings: Settings,
    desktop_integration: bool,
    shutdown: Arc<AtomicBool>,
    ready: impl FnOnce(),
) -> Result<(), Error> {
    private_dir(&dirs.runtime)?;
    let lock = crate::private::file_options()
        .create(true)
        .truncate(false)
        .open(dirs.lock_file())?;
    match lock.try_lock() {
        Ok(()) => {}
        Err(TryLockError::WouldBlock) => return Err(Error::AlreadyRunning),
        Err(TryLockError::Error(e)) => return Err(e.into()),
    }
    #[cfg(windows)]
    crate::windows_job::contain_supervisor()?;
    for d in [&dirs.data, &dirs.logs(), &dirs.colliesocket_dir()] {
        private_dir(d)?;
    }
    private_dir(&dirs.incoming())?;
    // Leftovers of an import that was interrupted: they hold a password, so remove them.
    if let Ok(rd) = fs::read_dir(dirs.incoming()) {
        for e in rd.flatten() {
            let _ = fs::remove_file(e.path());
        }
    }
    phone_link::ensure_key(&dirs.vapid_key()).map_err(Error::Io)?;
    let cfg = dirs.colliesocket_config();
    if !cfg.exists() {
        let mut f = crate::private::file_options().create_new(true).open(&cfg)?;
        f.write_all(default_colliesocket_config(&dirs, &settings).as_bytes())?;
    } else {
        add_vapid_key_file(&cfg, &dirs)?;
    }
    #[cfg(unix)]
    unsafe {
        libc::signal(
            libc::SIGTERM,
            on_term as extern "C" fn(libc::c_int) as usize,
        );
        libc::signal(libc::SIGINT, on_term as extern "C" fn(libc::c_int) as usize);
    }
    let (base, max) = (BACKOFF, MAX_BACKOFF);
    let local_whistle_wanted = if cfg!(target_os = "android") {
        false
    } else {
        fs::read_to_string(dirs.local_provider_preference()).is_ok_and(|s| s.trim() == "on")
    };
    let whistle = Sidecar::new(
        Spec {
            program: bins.whistle.clone(),
            clear_env: false,
            args: vec![],
            envs: vec![(
                "WHISTLE_LISTEN".into(),
                format!("127.0.0.1:{}", settings.whistle_port),
            )],
            inherited_fds: vec![],
            log: dirs.logs().join("whistle.log"),
            backoff: base,
            max_backoff: max,
        },
        local_whistle_wanted,
    );
    let public = dirs.remote().load();
    let saved_route = public.clone();
    let molly = molly::Policy::load(&dirs).filter(|p| p.compatible(public.as_ref()));
    let env = relay_env(public.as_ref(), molly.as_ref());
    let devices = enrollment::status(&bins.colliesocket, &cfg, &env);
    let ready_listener = if settings.inherit_listener_fds {
        Some(Arc::new(
            TcpListener::bind((Ipv4Addr::LOCALHOST, settings.ready_port)).map_err(|e| {
                Error::Io(format!(
                    "cannot bind CollieSocket readiness listener on 127.0.0.1:{}: {e}",
                    settings.ready_port
                ))
            })?,
        ))
    } else {
        None
    };
    let colliesocket = relay(
        &dirs,
        &bins,
        &env,
        ready_listener.clone(),
        !dirs.relay_paused().exists()
            && (has_enrollment(&dirs, devices.as_deref())
                || matches!(crate::recovery::recovery_endpoint(&dirs), Ok(Some(_)))),
    );
    let mut route_error = None;
    let barkup = desktop_integration.then(|| {
        let service = Barkup::new(&dirs, &bins);
        if service.enabled() {
            let origin = public.as_ref().map(|c| c.route.public_url());
            let saved = service
                .tunnel_origin()
                .filter(|url| Some(url) == origin.as_ref());
            if let Err(error) = service.set_enabled(true, service.phone_enabled(), saved.as_deref())
            {
                log(&dirs, &format!("Barkup not started: {error}"));
            }
        }
        service
    });
    let remote = public.and_then(|config| {
        match start_remote(&dirs, &bins, &settings, config, barkup.as_ref()) {
            Ok(r) => Some(r),
            Err(e) => {
                log(&dirs, &format!("public route not started: {e}"));
                route_error = Some(e);
                None
            }
        }
    });
    let route_revision = if saved_route.is_some() { 1 } else { 0 };
    let sup = Arc::new(Supervisor {
        dirs: dirs.clone(),
        bins,
        settings,
        whistle,
        barkup,
        services: Mutex::new(Services {
            colliesocket,
            ready_listener,
            relay_env: env,
            molly,
            remote,
            saved_route,
            route_revision,
            route_error,
            supervisor_instance: supervisor_instance(),
        }),
        changes: Mutex::new(()),
        devices: Mutex::new(Some(DeviceSnapshot {
            checked_at: Instant::now(),
            reported: devices,
        })),
        stop: AtomicBool::new(false),
        pairing_commands: Mutex::new(()),
        pairing_run: Mutex::new(None),
        abandoned_creates: Mutex::new(Default::default()),
        signal_runs: AtomicU64::new(0),
    });

    let sock = dirs.socket();
    let _ = fs::remove_file(&sock); // stale from a crash: we hold the lock, so nobody is serving it
    let listener = UnixListener::bind(&sock)?;
    #[cfg(unix)]
    fs::set_permissions(&sock, fs::Permissions::from_mode(0o600))?;
    listener.set_nonblocking(true)?;
    #[cfg(all(feature = "desktop", target_os = "linux"))]
    if desktop_integration && cfg!(target_os = "linux") {
        // Existing installs may already point KDE at Pack. Follow that setting until explicitly toggled.
        let weak = Arc::downgrade(&sup);
        thread::spawn(move || {
            while let Some(sup) = weak.upgrade() {
                let preference = sup.dirs.local_provider_preference();
                if preference.exists() || sup.stop.load(Ordering::SeqCst) {
                    break;
                }
                if let Ok(current) =
                    Kup::session().and_then(|k| k.current(&whistle_url(sup.settings.whistle_port)))
                {
                    let _change = sup.changes.lock().unwrap();
                    if !preference.exists() && !sup.stop.load(Ordering::SeqCst) {
                        sup.whistle.set_wanted(current == Current::Ours);
                    }
                }
                drop(sup);
                thread::sleep(Duration::from_secs(5));
            }
        });
    }
    #[cfg(not(feature = "desktop"))]
    let _ = desktop_integration;
    log(
        &dirs,
        &format!("supervisor started, pid {}", std::process::id()),
    );
    ready();
    while !TERM.load(Ordering::SeqCst)
        && !shutdown.load(Ordering::SeqCst)
        && !sup.stop.load(Ordering::SeqCst)
    {
        match listener.accept() {
            Ok((conn, _)) => {
                let s = sup.clone();
                // A slow client must not block the others (an import can take a while).
                thread::spawn(move || {
                    let _ = conn.set_nonblocking(false);
                    s.serve(conn)
                });
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(100))
            }
            Err(e) => {
                log(&dirs, &format!("accept failed: {e}"));
                thread::sleep(Duration::from_millis(500));
            }
        }
    }
    log(&dirs, "supervisor stopping");
    sup.stop.store(true, Ordering::SeqCst);
    let run = sup.pairing_run.lock().unwrap().take();
    if let Some(mut signal) = run.and_then(|run| run.signal) {
        // Cancel the Signal session and wait for the listener before the supervisor exits.
        signal.stdin.take();
        reap(&signal.child, Duration::from_secs(3));
    }
    let _change = sup.changes.lock().unwrap();
    let mut services = sup.services.lock().unwrap();
    services.remote = None;
    sup.whistle.stop();
    if let Some(barkup) = &sup.barkup {
        barkup.stop();
    }
    services.colliesocket.stop();
    let _ = fs::remove_file(&sock);
    drop(lock);
    Ok(())
}

/// The newest lines of one of Pack's own log files, named as in [`crate::paths::logs_info`].
pub fn read_service_logs(
    dirs: &Dirs,
    service: &str,
    max_lines: Option<usize>,
) -> Result<LogTail, String> {
    let file_name = match service {
        "supervisor" => "supervisor.log",
        "colliesocket" => "colliesocket.log",
        "whistle_local" => "whistle.log",
        "whistle_public" => "whistle-public.log",
        "connector" => "tunnel.log",
        "backup" => "barkup.log",
        _ => return Err(format!("unknown log service {service:?}")),
    };
    let limit = max_lines
        .unwrap_or(DEFAULT_LOG_LINES)
        .clamp(1, MAX_LOG_LINES);
    let path = dirs.logs().join(file_name);
    let mut file = match fs::File::open(&path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Ok(LogTail {
                service: service.into(),
                file_name: file_name.into(),
                lines: vec![],
                truncated: false,
            });
        }
        Err(e) => return Err(format!("cannot read {file_name}: {e}")),
    };
    let len = file
        .metadata()
        .map_err(|e| format!("cannot stat {file_name}: {e}"))?
        .len();
    let mut truncated = len > MAX_LOG_TAIL_BYTES;
    if truncated {
        file.seek(SeekFrom::End(-(MAX_LOG_TAIL_BYTES as i64)))
            .map_err(|e| format!("cannot seek {file_name}: {e}"))?;
    }
    let mut raw = Vec::new();
    file.take(MAX_LOG_TAIL_BYTES)
        .read_to_end(&mut raw)
        .map_err(|e| format!("cannot read {file_name}: {e}"))?;
    let text = String::from_utf8_lossy(&raw);
    let mut lines: Vec<String> = text.lines().map(str::to_owned).collect();
    if truncated && !lines.is_empty() {
        // Drop the potentially partial first line after seeking into the middle of the file.
        lines.remove(0);
    }
    if lines.len() > limit {
        truncated = true;
        let skip = lines.len() - limit;
        lines.drain(..skip);
    }
    Ok(LogTail {
        service: service.into(),
        file_name: file_name.into(),
        lines,
        truncated,
    })
}

fn log(dirs: &Dirs, msg: &str) {
    if let Ok(mut f) = OpenOptions::new()
        .create(true)
        .append(true)
        .open(dirs.logs().join("supervisor.log"))
    {
        let secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let _ = writeln!(f, "{secs} {msg}");
    }
}

fn supervisor_instance() -> String {
    let pid = std::process::id();
    let started = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    format!("{pid}-{started}")
}

#[cfg(feature = "desktop")]
fn runtime_kind() -> crate::proto::RuntimeKind {
    #[cfg(target_os = "linux")]
    if crate::portal::in_flatpak() {
        return crate::proto::RuntimeKind::Flatpak;
    }
    crate::proto::RuntimeKind::NativeDesktop
}
#[cfg(not(feature = "desktop"))]
fn runtime_kind() -> crate::proto::RuntimeKind {
    crate::proto::RuntimeKind::Headless
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retained_molly_records_only_count_when_enabled() {
        let mut devices = vec![enrollment::Device {
            mode: "molly_primary".into(),
            active: Some(true),
            account_id: Some("00000000-0000-0000-0000-000000000001".into()),
            endpoint_origin: Some("https://push.example.org".into()),
            ..enrollment::Device::unverified()
        }];
        assert_eq!(
            phone_provider(&devices, true, None, false),
            PhoneProvider::NoActiveDevice
        );
        assert_eq!(
            phone_provider(&devices, true, None, true),
            PhoneProvider::External
        );
        let policy = molly::Policy::new("https://push.example.org", &devices, None, false).unwrap();
        assert!(policy.covers(&devices));
        devices[0].account_id = Some("00000000-0000-0000-0000-000000000002".into());
        assert!(!policy.covers(&devices));
    }

    #[test]
    fn port_conflict_does_not_mark_a_non_listening_child_ready() {
        let unrelated = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = unrelated.local_addr().unwrap().port();
        let dir = tempfile::tempdir().unwrap();
        let service = Sidecar::new(
            Spec {
                program: "/bin/sleep".into(),
                args: vec!["30".into()],
                envs: vec![],
                clear_env: false,
                inherited_fds: vec![],
                log: dir.path().join("sleep.log"),
                backoff: Duration::from_millis(50),
                max_backoff: Duration::from_millis(100),
            },
            true,
        );
        let started = Instant::now();
        while service.snapshot().0.is_none() && started.elapsed() < Duration::from_secs(2) {
            thread::sleep(Duration::from_millis(10));
        }

        assert!(
            listening(port),
            "the unrelated process owns the configured port"
        );
        let status = service.status(sidecar_responding(&service, port, listening));
        assert!(status.pid.is_some(), "the supervised child is running");
        assert!(
            !status.responding,
            "a conflicting listener is not the child"
        );
        service.stop();
    }

    #[test]
    fn older_configs_get_the_key_file_once_and_user_keys_are_left_alone() {
        let d = tempfile::tempdir().unwrap();
        let dirs = Dirs::new(d.path(), d.path());
        let cfg = d.path().join("config.toml");
        fs::write(&cfg, "db = \"x\"\nlegacy_wake_until = 0\n").unwrap();
        add_vapid_key_file(&cfg, &dirs).unwrap();
        add_vapid_key_file(&cfg, &dirs).unwrap();
        let text = fs::read_to_string(&cfg).unwrap();
        assert!(text.starts_with("db = \"x\"\n"));
        assert_eq!(text.matches("vapid_key_file = ").count(), 1);
        assert!(text.contains(&format!("{:?}", dirs.vapid_key().display().to_string())));

        fs::write(&cfg, "vapid_privkey = \"mine\"\n").unwrap();
        add_vapid_key_file(&cfg, &dirs).unwrap();
        assert_eq!(
            fs::read_to_string(&cfg).unwrap(),
            "vapid_privkey = \"mine\"\n"
        );
    }

    #[test]
    fn new_configs_name_the_key_file() {
        let dirs = Dirs::new("/d", "/r");
        let text = default_colliesocket_config(&dirs, &Settings::default());
        assert!(text.contains("vapid_key_file = \"/d/colliesocket/vapid.key\"\n"));
        assert!(text.contains("legacy_wake_until = 0\n"));
    }

    #[test]
    fn default_colliesocket_config_leaves_recovery_port_unset_and_webserver_false() {
        let dirs = Dirs::new("/d", "/r");
        let text = default_colliesocket_config(&dirs, &Settings::default());
        assert!(text.contains("webserver = false\n"));
        assert!(!text.contains("recovery_port"));
        let env = relay_env(None, None);
        assert!(env.contains(&("MOLLY_WEBSERVER".into(), "false".into())));
    }

    #[test]
    fn opt_in_recovery_port_writes_recovery_port_while_keeping_webserver_false() {
        let dirs = Dirs::new("/d", "/r");
        let settings = Settings {
            recovery_port: Some(18022),
            ..Settings::default()
        };
        let text = default_colliesocket_config(&dirs, &settings);
        assert!(text.contains("webserver = false\n"));
        assert!(text.contains("recovery_port = 18022\n"));
        let env = relay_env(None, None);
        assert!(env.contains(&("MOLLY_WEBSERVER".into(), "false".into())));
    }

    #[test]
    fn pairing_submit_url_is_exact_and_cleartext_is_private_only() {
        assert!(valid_submit_url(
            "http://192.168.1.42:1234/pairing/v1/submit"
        ));
        assert!(valid_submit_url("http://100.64.0.1:1234/pairing/v1/submit"));
        assert!(valid_submit_url(
            "https://pair.example.org/pairing/v1/submit"
        ));
        for url in [
            "http://8.8.8.8:1234/pairing/v1/submit",
            "http://user@192.168.1.42/pairing/v1/submit",
            "http://192.168.1.42/pairing/v1/submit?next=/",
            "http://192.168.1.42/pairing/v1/submit/",
            "http://192.168.1.42/path/../pairing/v1/submit",
            "http://192.168.1.42/pairing/%76%31/submit",
            "ftp://192.168.1.42/pairing/v1/submit",
        ] {
            assert!(!valid_submit_url(url), "unexpectedly accepted {url}");
        }
    }

    #[test]
    fn pairing_opens_a_local_port_only_with_an_explicit_listen_address() {
        let selected = Ipv4Addr::new(127, 0, 0, 2);
        assert!(
            pairing_http_endpoint(None, None, || Some(selected)).is_none(),
            "the default transport must not bind an inbound port"
        );
        let bind = SocketAddr::from((Ipv4Addr::UNSPECIFIED, 0));
        let (listener, url) = pairing_http_endpoint(Some(bind), None, || Some(selected)).unwrap();
        let addr = listener.local_addr().unwrap();
        assert!(addr.ip().is_unspecified());
        assert_eq!(
            url,
            format!("http://{selected}:{}/pairing/v1/submit", addr.port())
        );
        assert!(pairing_http_endpoint(Some(bind), None, || None).is_none());
    }

    #[test]
    fn custom_pairing_url_requires_a_backend_and_is_advertised_verbatim() {
        let url = "https://pair.example.org:8443/pairing/v1/submit";
        assert!(pairing_http_endpoint(None, Some(url), || None).is_none());
        let bind = SocketAddr::from((Ipv4Addr::LOCALHOST, 0));
        let (listener, advertised) = pairing_http_endpoint(Some(bind), Some(url), || None).unwrap();
        assert_eq!(listener.local_addr().unwrap().ip(), bind.ip());
        assert_eq!(advertised, url);
    }

    #[test]
    fn android_lan_ip_rejects_carrier_cgnat_and_keeps_rfc1918() {
        assert!(is_lan_ipv4(Ipv4Addr::new(192, 168, 1, 50), false));
        assert!(is_lan_ipv4(Ipv4Addr::new(10, 0, 0, 12), false));
        assert!(is_lan_ipv4(Ipv4Addr::new(172, 16, 4, 2), false));
        assert!(!is_lan_ipv4(Ipv4Addr::new(100, 64, 0, 1), false));
        assert!(!is_lan_ipv4(Ipv4Addr::new(100, 127, 255, 254), false));
        // Desktop keeps allowing 100.64.0.0/10 (e.g. Tailscale).
        assert!(is_lan_ipv4(Ipv4Addr::new(100, 64, 0, 1), true));
        assert!(!is_lan_ipv4(Ipv4Addr::LOCALHOST, true));
        assert!(!is_lan_ipv4(Ipv4Addr::new(8, 8, 8, 8), true));
    }

    #[test]
    fn read_service_logs_rejects_unknown_and_tails_lines() {
        let d = tempfile::tempdir().unwrap();
        let dirs = Dirs::new(d.path().join("data"), d.path().join("run"));
        fs::create_dir_all(dirs.logs()).unwrap();
        assert!(read_service_logs(&dirs, "../etc/passwd", None).is_err());
        let missing = read_service_logs(&dirs, "connector", Some(10)).unwrap();
        assert!(missing.lines.is_empty() && !missing.truncated);
        let content: String = (1..=25).map(|i| format!("line-{i}\n")).collect();
        fs::write(dirs.logs().join("supervisor.log"), content).unwrap();
        let tail = read_service_logs(&dirs, "supervisor", Some(5)).unwrap();
        assert_eq!(tail.service, "supervisor");
        assert_eq!(tail.file_name, "supervisor.log");
        assert!(tail.truncated);
        assert_eq!(
            tail.lines,
            vec!["line-21", "line-22", "line-23", "line-24", "line-25"]
        );
    }

    #[cfg(unix)]
    #[test]
    fn inherited_colliesocket_env_cannot_override_relay_policy() {
        use std::{collections::HashMap, os::unix::fs::PermissionsExt, process::Command};

        const CHILD_MARKER: &str = "COLLIE_TEST_RELAY_ENV_CHILD";
        const CHILD_DONE_MARKER: &str = "COLLIE_TEST_RELAY_ENV_CHILD_OK";
        if std::env::var_os(CHILD_MARKER).is_none() {
            let exe = std::env::current_exe().unwrap();
            let module = module_path!().split_once("::").map_or("", |(_, rest)| rest);
            let test_name = if module.is_empty() {
                "inherited_colliesocket_env_cannot_override_relay_policy".to_owned()
            } else {
                format!("{module}::inherited_colliesocket_env_cannot_override_relay_policy")
            };
            let output = Command::new(exe)
                .args(["--exact", &test_name, "--test-threads=1", "--nocapture"])
                .env(CHILD_MARKER, "1")
                .env("COLLIESOCKET_WEBSERVER", "true")
                .env(
                    "COLLIESOCKET_ALLOWED_ENDPOINTS",
                    "[\"https://evil.example\"]",
                )
                .env("collieSocket_Foo", "evil")
                .env("MOLLY_WEBSERVER", "true")
                .env("MOLLY_ALLOWED_ENDPOINTS", "[\"https://evil.example\"]")
                .env("Molly_Port", "9999")
                .env("molly_allowed_endpoints", "[\"https://evil.example\"]")
                .output()
                .unwrap();
            let stdout = String::from_utf8_lossy(&output.stdout);
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert!(
                output.status.success(),
                "isolated relay env child test failed with status {}\nstdout:\n{stdout}\nstderr:\n{stderr}",
                output.status
            );
            assert!(
                stdout.contains(CHILD_DONE_MARKER),
                "isolated relay env child test did not emit completion marker\nstdout:\n{stdout}\nstderr:\n{stderr}"
            );
            assert!(
                stdout.contains("test result: ok. 1 passed;"),
                "isolated relay env child test did not run 1 test\nstdout:\n{stdout}\nstderr:\n{stderr}"
            );
            return;
        }

        let d = tempfile::tempdir().unwrap();
        let dirs = Dirs::new(d.path().join("data"), d.path().join("run"));
        fs::create_dir_all(dirs.logs()).unwrap();
        let out_env = d.path().join("child.env");
        let fake = d.path().join("colliesocket");
        fs::write(
            &fake,
            format!(
                "#!/bin/sh\nenv | awk -F= '{{ k=toupper($1); if (k ~ /^(COLLIESOCKET|MOLLY)_/) print $0 }}' > \"{}\"\nexec sleep 30\n",
                out_env.display()
            ),
        )
        .unwrap();
        fs::set_permissions(&fake, fs::Permissions::from_mode(0o755)).unwrap();

        let bins = Bins {
            colliesocket: fake,
            ..Bins::runtime_tools()
        };
        let public = PublicConfig {
            route: crate::remote::Route::Url {
                url: "https://push.example.org".into(),
            },
            endpoint_policy: EndpointPolicy::SelfHostedOnly,
        };
        let managed = relay_env(Some(&public), None);
        let sidecar = relay(&dirs, &bins, &managed, None, true);
        let deadline = Instant::now() + Duration::from_secs(5);
        while !out_env.exists() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(20));
        }
        sidecar.stop();

        let captured = fs::read_to_string(&out_env).unwrap();
        let seen: HashMap<&str, &str> = captured
            .lines()
            .filter_map(|line| line.split_once('='))
            .collect();
        for forbidden in [
            "COLLIESOCKET_WEBSERVER",
            "COLLIESOCKET_ALLOWED_ENDPOINTS",
            "collieSocket_Foo",
            "Molly_Port",
            "molly_allowed_endpoints",
        ] {
            assert!(
                !seen.contains_key(forbidden),
                "expected {forbidden} to be stripped from relay child env"
            );
        }
        assert_eq!(
            seen.get("MOLLY_WEBSERVER").copied(),
            Some("false"),
            "expected MOLLY_WEBSERVER=false"
        );
        assert_eq!(
            seen.get("MOLLY_ALLOWED_ENDPOINTS").copied(),
            Some("[\"https://push.example.org\"]"),
            "expected MOLLY_ALLOWED_ENDPOINTS to match Pack policy"
        );
        println!("{CHILD_DONE_MARKER}");
    }

    #[cfg(unix)]
    #[test]
    fn ping_reply_is_minimal_and_never_invokes_colliesocket() {
        use std::os::unix::fs::PermissionsExt;

        let d = tempfile::tempdir().unwrap();
        let dirs = Dirs::new(d.path().join("data"), d.path().join("run"));
        fs::create_dir_all(dirs.logs()).unwrap();
        let marker = d.path().join("colliesocket-was-called");
        let fake = d.path().join("colliesocket");
        fs::write(
            &fake,
            format!("#!/bin/sh\ntouch \"{}\"\nexit 1\n", marker.display()),
        )
        .unwrap();
        fs::set_permissions(&fake, fs::Permissions::from_mode(0o755)).unwrap();

        let bins = Bins {
            colliesocket: fake,
            ..Bins::runtime_tools()
        };
        let settings = Settings::default();
        let make_idle = |program: std::path::PathBuf, log_name: &str| {
            Sidecar::new(
                crate::sidecar::Spec {
                    program,
                    args: vec![],
                    envs: vec![],
                    clear_env: true,
                    inherited_fds: vec![],
                    log: dirs.logs().join(log_name),
                    backoff: Duration::from_secs(1),
                    max_backoff: Duration::from_secs(1),
                },
                false,
            )
        };
        let whistle = make_idle(bins.whistle.clone(), "whistle.log");
        let colliesocket = make_idle(bins.colliesocket.clone(), "colliesocket.log");
        let sup = Arc::new(Supervisor {
            dirs: dirs.clone(),
            bins,
            settings,
            whistle,
            barkup: None,
            services: Mutex::new(Services {
                colliesocket,
                ready_listener: None,
                relay_env: vec![],
                molly: None,
                remote: None,
                saved_route: None,
                route_revision: 0,
                route_error: None,
                supervisor_instance: "test".into(),
            }),
            changes: Mutex::new(()),
            // No cached device snapshot: Status would invoke colliesocket to refresh it.
            devices: Mutex::new(None),
            stop: AtomicBool::new(false),
            pairing_commands: Mutex::new(()),
            pairing_run: Mutex::new(None),
            abandoned_creates: Mutex::new(Default::default()),
            signal_runs: AtomicU64::new(0),
        });

        let (mut client_end, server_end) = UnixStream::pair().unwrap();
        let s = sup.clone();
        let handle = thread::spawn(move || s.serve(server_end));
        writeln!(
            client_end,
            "{}",
            serde_json::to_string(&Request::Ping).unwrap()
        )
        .unwrap();
        let mut line = String::new();
        BufReader::new(client_end).read_line(&mut line).unwrap();
        handle.join().unwrap();

        sup.whistle.stop();
        sup.services.lock().unwrap().colliesocket.stop();

        let reply: Reply = serde_json::from_str(line.trim()).unwrap();
        assert!(reply.ok);
        assert!(reply.status.is_none());
        assert!(reply.detail.is_none());
        assert!(reply.error.is_none());
        assert!(reply.cleanup_warning.is_none());
        assert!(
            !marker.exists(),
            "Request::Ping must never invoke colliesocket"
        );
    }
}
