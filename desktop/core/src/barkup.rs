//! Desktop-only backup service and its local pairing bootstrap.
use crate::{
    paths::{Bins, Dirs, BARKUP_PORT},
    proto::{BarkupOffer, BarkupStatus, SidecarStatus},
    sidecar::{Sidecar, Spec},
    supervisor::{BACKOFF, MAX_BACKOFF},
};
use std::{
    fs::{self, DirBuilder, OpenOptions},
    io::{Read, Write},
    net::{Ipv4Addr, SocketAddr, TcpStream},
    os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::Mutex,
    thread,
    time::{Duration, Instant},
};

pub struct Barkup {
    root: PathBuf,
    flag: PathBuf,
    binary: PathBuf,
    log: PathBuf,
    service: Mutex<Option<Sidecar>>,
}

impl Barkup {
    pub fn new(dirs: &Dirs, bins: &Bins) -> Self {
        Self {
            root: dirs.data.join("barkup"),
            flag: dirs.data.join("barkup-enabled"),
            binary: bins.barkup.clone(),
            log: dirs.logs().join("barkup.log"),
            service: Mutex::new(None),
        }
    }

    pub fn enabled(&self) -> bool {
        self.flag.exists()
    }

    fn sidecar_status(service: &Sidecar) -> SidecarStatus {
        let pid = service.snapshot().0;
        let responding =
            pid.is_some_and(|pid| owns_listener(pid) && http_ready() && owns_listener(pid));
        let mut status = service.status(responding);
        status.responding &= status.pid == pid;
        status
    }

    pub fn status(&self) -> BarkupStatus {
        let service = self.service.lock().unwrap();
        BarkupStatus {
            enabled: self.enabled(),
            available: self.binary.is_file(),
            data_dir: self.root.join("data"),
            service: service.as_ref().map(Self::sidecar_status),
        }
    }

    fn environment(&self) -> Result<Vec<(String, String)>, String> {
        let path = |name| {
            self.root
                .join(name)
                .canonicalize()
                .map_err(|error| format!("Could not locate the backup folder: {error}"))?
                .into_os_string()
                .into_string()
                .map_err(|_| "The backup folder path must use valid UTF-8 characters.".to_owned())
        };
        Ok(vec![
            ("BARKUP_BIND".into(), format!("127.0.0.1:{BARKUP_PORT}")),
            ("BARKUP_DATA".into(), path("data")?),
            ("BARKUP_STATE_DIR".into(), path("state")?),
        ])
    }

    pub fn set_enabled(&self, enabled: bool) -> Result<(), String> {
        let mut service = self.service.lock().unwrap();
        if !enabled {
            match fs::remove_file(&self.flag) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(format!("Could not save the Barkup setting: {error}")),
            }
            *service = None;
            return Ok(());
        }
        if service.is_some() {
            return Ok(());
        }
        if !self.binary.is_file() {
            return Err("The Collie Barkup executable is missing from this install.".into());
        }
        for dir in [
            &self.root,
            &self.root.join("data"),
            &self.root.join("state"),
        ] {
            private_directory(dir)
                .map_err(|error| format!("Could not prepare the private backup folder: {error}"))?;
        }
        let envs = self.environment()?;
        OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .open(&self.flag)
            .map_err(|error| format!("Could not save the Barkup setting: {error}"))?;
        *service = Some(Sidecar::new(
            Spec {
                program: self.binary.clone(),
                args: vec!["serve".into()],
                envs,
                // Pack uses device credentials only. Ignore any static token or bind address
                // belonging to a separately configured Barkup instance.
                clear_env: true,
                inherited_fds: vec![],
                log: self.log.clone(),
                backoff: BACKOFF,
                max_backoff: MAX_BACKOFF,
            },
            true,
        ));
        Ok(())
    }

    pub fn stop(&self) {
        *self.service.lock().unwrap() = None;
    }

    pub fn pair(&self) -> Result<BarkupOffer, String> {
        let service = self.service.lock().unwrap();
        if !service
            .as_ref()
            .is_some_and(|sidecar| Self::sidecar_status(sidecar).responding)
        {
            return Err(
                "Turn on Collie Barkup and wait until it is ready before creating a pairing offer."
                    .into(),
            );
        }
        let url = format!("http://127.0.0.1:{BARKUP_PORT}");
        let mut child = Command::new(&self.binary)
            .args(["pair", "create", "--url", &url])
            .env_clear()
            .envs(self.environment()?)
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .stdout(Stdio::piped())
            .spawn()
            .map_err(|_| "Could not start Collie Barkup pairing.")?;
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            match child.try_wait() {
                Ok(Some(status)) if status.success() => break,
                Ok(Some(_)) => return Err("Could not create a local Barkup pairing offer.".into()),
                Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(20)),
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(
                        "Creating the local Barkup pairing offer timed out. Try again.".into(),
                    );
                }
            }
        }
        // The pinned CLI writes a single small JSON object, which fits in the pipe.
        let mut output = Vec::new();
        child
            .stdout
            .take()
            .unwrap()
            .take(4097)
            .read_to_end(&mut output)
            .map_err(|_| "Could not read the local Barkup pairing offer.")?;
        let offer: BarkupOffer = serde_json::from_slice(&output)
            .map_err(|_| "Collie Barkup returned an invalid pairing offer.")?;
        if offer.collie_barkup_pairing != 1 || offer.url != url || offer.token.is_empty() {
            return Err("Collie Barkup returned an invalid pairing offer.".into());
        }
        Ok(offer)
    }
}

fn private_directory(path: &Path) -> std::io::Result<()> {
    match DirBuilder::new().mode(0o700).create(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            let metadata = fs::symlink_metadata(path)?;
            if !metadata.is_dir() || metadata.permissions().mode() & 0o077 != 0 {
                return Err(std::io::Error::other("expected a private directory"));
            }
            Ok(())
        }
        Err(error) => Err(error),
    }
}

// Match the listener inode to a file descriptor of the current supervised child.
// Pack shares the host network namespace, so another process can already own 18082.
fn owns_listener(pid: u32) -> bool {
    let Ok(tcp) = fs::read_to_string(format!("/proc/{pid}/net/tcp")) else {
        return false;
    };
    let address = format!(
        "{:08X}:{BARKUP_PORT:04X}",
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
    let socket = PathBuf::from(format!("socket:[{inode}]"));
    fs::read_dir(format!("/proc/{pid}/fd")).is_ok_and(|mut files| {
        files.any(|file| {
            file.is_ok_and(|file| fs::read_link(file.path()).is_ok_and(|target| target == socket))
        })
    })
}

fn http_ready() -> bool {
    let timeout = Duration::from_millis(350);
    let deadline = Instant::now() + timeout;
    let address = SocketAddr::from((Ipv4Addr::LOCALHOST, BARKUP_PORT));
    let Ok(mut stream) = TcpStream::connect_timeout(&address, timeout) else {
        return false;
    };
    if stream.set_write_timeout(Some(timeout)).is_err()
        || stream
            .write_all(b"GET /health HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
            .is_err()
    {
        return false;
    }
    let mut response = [0; 512];
    let mut filled = 0;
    while filled < response.len() {
        let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
            return false;
        };
        if stream.set_read_timeout(Some(remaining)).is_err() {
            return false;
        }
        match stream.read(&mut response[filled..]) {
            Ok(0) => {
                let response = &response[..filled];
                return response.starts_with(b"HTTP/1.1 200 ")
                    && response.ends_with(b"\r\n\r\n{\"ready\":true}");
            }
            Ok(count) => filled += count,
            Err(_) => return false,
        }
    }
    false
}
