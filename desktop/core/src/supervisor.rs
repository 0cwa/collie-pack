//! The supervisor: a process of its own (the app binary run as `daemon`) that owns the sidecars, so closing
//! the window does not stop hosting. At most one runs per user: it holds a lock file.
use crate::{
    enrollment,
    paths::{whistle_url, Bins, Dirs, Settings},
    phone_link,
    proto::{RemoteStatus, Reply, Request, Status},
    remote::{self, Route},
    sidecar::{Sidecar, Spec},
};
use std::{
    fs::{self, OpenOptions, TryLockError},
    io::{BufRead, BufReader, Read, Write},
    net::{Ipv4Addr, SocketAddr, TcpStream},
    os::unix::{
        fs::{OpenOptionsExt, PermissionsExt},
        net::{UnixListener, UnixStream},
    },
    sync::atomic::{AtomicBool, Ordering},
    sync::{Arc, Mutex},
    thread,
    time::Duration,
};

static TERM: AtomicBool = AtomicBool::new(false);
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
    format!(
        "# Written by Collie Pack on first start, then left alone.\n\
         db = {db:?}\nallowed_endpoints = [\"*\"]\nallowed_uuids = [\"*\"]\n\
         webserver = false\nport = {port}\npush_only = false\nready_port = {ready}\nlegacy_wake_until = 0\n\
         {vapid}",
        db = dirs.colliesocket_dir().join("mollysocket.db").display().to_string(),
        vapid = vapid_line(dirs),
        port = s.colliesocket_port,
        ready = s.ready_port,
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

fn private_dir(p: &std::path::Path) -> std::io::Result<()> {
    fs::create_dir_all(p)?;
    fs::set_permissions(p, fs::Permissions::from_mode(0o700))
}

fn listening(port: u16) -> bool {
    TcpStream::connect_timeout(
        &SocketAddr::from((Ipv4Addr::LOCALHOST, port)),
        Duration::from_millis(300),
    )
    .is_ok()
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
    colliesocket: Sidecar,
    /// The public provider and its tunnel, while a route is set.
    remote: Mutex<Option<RemoteRun>>,
    stop: AtomicBool,
}

struct RemoteRun {
    route: Route,
    provider: Sidecar,
    tunnel: Option<Sidecar>,
}

const BACKOFF: Duration = Duration::from_secs(1);
const MAX_BACKOFF: Duration = Duration::from_secs(30);

/// Start the public provider and the tunnel for `route` (already saved).
fn start_remote(
    dirs: &Dirs,
    bins: &Bins,
    settings: &Settings,
    route: Route,
) -> Result<RemoteRun, String> {
    let files = dirs.remote();
    let token = files
        .provider_token_value()
        .ok_or("the public provider has no token")?;
    if let Route::Tuns { .. } = route {
        if !files.ssh_key().is_file() {
            return Err("Pack's SSH key for tuns.sh is missing".into());
        }
    }
    let tunnel = remote::tunnel_command(
        &route,
        &files,
        &bins.ssh,
        &bins.cloudflared,
        settings.public_whistle_port,
    )?;
    let provider = Sidecar::new(
        Spec {
            program: bins.whistle.clone(),
            args: vec![],
            envs: vec![
                (
                    "WHISTLE_LISTEN".into(),
                    format!("127.0.0.1:{}", settings.public_whistle_port),
                ),
                ("WHISTLE_TOKEN".into(), token),
            ],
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
                args: t.args,
                envs: t.envs,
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

impl Supervisor {
    fn status(&self) -> Status {
        let enrolled = self.dirs.enrolled_flag().exists();
        let mut colliesocket = self.colliesocket.status(ready(self.settings.ready_port));
        if !enrolled && colliesocket.state == "stopped" {
            colliesocket.state = "not-enrolled".into();
        }
        Status {
            supervisor_pid: std::process::id(),
            whistle_url: whistle_url(self.settings.whistle_port),
            whistle: self.whistle.status(listening(self.settings.whistle_port)),
            colliesocket,
            enrolled,
            remote: self.remote.lock().unwrap().as_ref().map(|r| RemoteStatus {
                public_url: r.route.public_url(),
                tls_ends: r.route.tls_ends().into(),
                route: r.route.clone(),
                provider: r
                    .provider
                    .status(listening(self.settings.public_whistle_port)),
                tunnel: r.tunnel.as_ref().map(|t| t.status(true)),
            }),
        }
    }

    fn handle(&self, req: Request) -> Reply {
        match req {
            Request::Status => Reply {
                ok: true,
                status: Some(self.status()),
                ..Default::default()
            },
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
            } => {
                let route = match route.validated() {
                    Ok(r) => r,
                    Err(e) => return Reply::err(e),
                };
                // Keep the saved route and the running sidecars in the same critical section.
                let mut run = self.remote.lock().unwrap();
                let files = self.dirs.remote();
                if let Err(e) = files.save(&route, cloudflare_token.as_deref()) {
                    return Reply::err(e);
                }
                // Stop the old tunnel before the new one takes the port.
                *run = None;
                match start_remote(&self.dirs, &self.bins, &self.settings, route) {
                    Ok(r) => *run = Some(r),
                    Err(e) => return Reply::err(e),
                }
                drop(run);
                Reply {
                    ok: true,
                    status: Some(self.status()),
                    ..Default::default()
                }
            }
            Request::ClearRoute => {
                let mut run = self.remote.lock().unwrap();
                *run = None;
                if let Err(e) = self.dirs.remote().clear() {
                    return Reply::err(e);
                }
                drop(run);
                Reply {
                    ok: true,
                    status: Some(self.status()),
                    ..Default::default()
                }
            }
            Request::CheckRoute => {
                let url = match self.remote.lock().unwrap().as_ref() {
                    Some(r) => r.route.public_url(),
                    None => return Reply::err("no public route is set"),
                };
                match remote::check(&self.bins.curl, &url, Duration::from_secs(15)) {
                    Ok(c) => Reply {
                        ok: true,
                        detail: serde_json::to_value(c).ok(),
                        ..Default::default()
                    },
                    Err(e) => Reply::err(e),
                }
            }
            Request::ImportEnrollment { path } => {
                let copy = std::path::PathBuf::from(&path);
                // Only files staged in our own incoming directory are accepted: a client cannot make us read anything else.
                let inside = copy.parent().and_then(|p| p.canonicalize().ok())
                    == self.dirs.incoming().canonicalize().ok();
                if !inside {
                    return Reply::err("the enrollment file must be a staged copy");
                }
                let (r, cleanup_warning) = enrollment::import(
                    &self.bins.colliesocket,
                    &self.dirs.colliesocket_config(),
                    &copy,
                    Duration::from_secs(30),
                );
                match r {
                    Ok(detail) => {
                        if let Err(e) = fs::write(self.dirs.enrolled_flag(), b"") {
                            return Reply {
                                cleanup_warning,
                                ..Reply::err(format!("imported, but cannot record it: {e}"))
                            };
                        }
                        self.colliesocket.start();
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

    fn serve(&self, mut conn: UnixStream) {
        let _ = conn.set_read_timeout(Some(Duration::from_secs(5)));
        let mut line = String::new();
        let n = BufReader::new(&conn).take(16 * 1024).read_line(&mut line);
        let reply = match n {
            Ok(n) if n > 0 => match serde_json::from_str::<Request>(line.trim()) {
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
    private_dir(&dirs.runtime)?;
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .mode(0o600)
        .open(dirs.lock_file())?;
    match lock.try_lock() {
        Ok(()) => {}
        Err(TryLockError::WouldBlock) => return Err(Error::AlreadyRunning),
        Err(TryLockError::Error(e)) => return Err(e.into()),
    }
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
        let mut f = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&cfg)?;
        f.write_all(default_colliesocket_config(&dirs, &settings).as_bytes())?;
    } else {
        add_vapid_key_file(&cfg, &dirs)?;
    }
    unsafe {
        libc::signal(
            libc::SIGTERM,
            on_term as extern "C" fn(libc::c_int) as usize,
        );
        libc::signal(libc::SIGINT, on_term as extern "C" fn(libc::c_int) as usize);
    }
    let (base, max) = (BACKOFF, MAX_BACKOFF);
    let whistle = Sidecar::new(
        Spec {
            program: bins.whistle.clone(),
            args: vec![],
            envs: vec![(
                "WHISTLE_LISTEN".into(),
                format!("127.0.0.1:{}", settings.whistle_port),
            )],
            log: dirs.logs().join("whistle.log"),
            backoff: base,
            max_backoff: max,
        },
        true,
    );
    let colliesocket = Sidecar::new(
        Spec {
            program: bins.colliesocket.clone(),
            args: vec!["-c".into(), cfg.display().to_string(), "server".into()],
            envs: vec![],
            log: dirs.logs().join("colliesocket.log"),
            backoff: base,
            max_backoff: max,
        },
        dirs.enrolled_flag().exists(),
    );
    let sup = Arc::new(Supervisor {
        dirs: dirs.clone(),
        bins,
        settings,
        whistle,
        colliesocket,
        remote: Mutex::new(None),
        stop: AtomicBool::new(false),
    });
    if let Some(route) = dirs.remote().load() {
        match start_remote(&dirs, &sup.bins, &sup.settings, route) {
            Ok(r) => *sup.remote.lock().unwrap() = Some(r),
            Err(e) => log(&dirs, &format!("public route not started: {e}")),
        }
    }

    let sock = dirs.socket();
    let _ = fs::remove_file(&sock); // stale from a crash: we hold the lock, so nobody is serving it
    let listener = UnixListener::bind(&sock)?;
    fs::set_permissions(&sock, fs::Permissions::from_mode(0o600))?;
    listener.set_nonblocking(true)?;
    log(
        &dirs,
        &format!("supervisor started, pid {}", std::process::id()),
    );
    while !TERM.load(Ordering::SeqCst) && !sup.stop.load(Ordering::SeqCst) {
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
    *sup.remote.lock().unwrap() = None;
    sup.whistle.stop();
    sup.colliesocket.stop();
    let _ = fs::remove_file(&sock);
    drop(lock);
    Ok(())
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

#[cfg(test)]
mod tests {
    use super::*;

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
}
