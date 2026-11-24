//! The supervisor: a process of its own (the app binary run as `daemon`) that owns the sidecars, so closing
//! the window does not stop hosting. At most one runs per user: it holds a lock file.
use crate::{
    enrollment,
    paths::{whistle_url, Bins, Dirs, Settings},
    proto::{Reply, Request, Status},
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
    sync::Arc,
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
         webserver = false\nport = {port}\npush_only = false\nready_port = {ready}\nlegacy_wake_until = 0\n",
        db = dirs.colliesocket_dir().join("mollysocket.db").display().to_string(),
        port = s.colliesocket_port,
        ready = s.ready_port,
    )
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
    stop: AtomicBool,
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
        }
    }

    fn handle(&self, req: Request) -> Reply {
        match req {
            Request::Status => Reply {
                ok: true,
                status: Some(self.status()),
                ..Default::default()
            },
            Request::Stop => {
                self.stop.store(true, Ordering::SeqCst);
                Reply {
                    ok: true,
                    ..Default::default()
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
    let cfg = dirs.colliesocket_config();
    if !cfg.exists() {
        let mut f = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&cfg)?;
        f.write_all(default_colliesocket_config(&dirs, &settings).as_bytes())?;
    }
    unsafe {
        libc::signal(
            libc::SIGTERM,
            on_term as extern "C" fn(libc::c_int) as usize,
        );
        libc::signal(libc::SIGINT, on_term as extern "C" fn(libc::c_int) as usize);
    }
    let base = Duration::from_secs(1);
    let max = Duration::from_secs(30);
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
        stop: AtomicBool::new(false),
    });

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
