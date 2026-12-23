//! Desktop-only backup service and its local pairing bootstrap.
use crate::{
    paths::{Bins, Dirs, BARKUP_PORT},
    proto::{BarkupDevice, BarkupOffer, BarkupStatus, SidecarStatus},
    sidecar::{Sidecar, Spec},
    supervisor::{owns_listener, BACKOFF, MAX_BACKOFF},
};
use std::{
    fs,
    io::{Read, Write},
    net::{Ipv4Addr, SocketAddr, TcpStream},
    path::PathBuf,
    process::Stdio,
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
    tunnel_key: std::sync::OnceLock<String>,
}

impl Barkup {
    pub fn new(dirs: &Dirs, bins: &Bins) -> Self {
        Self {
            root: dirs.data.join("barkup"),
            flag: dirs.data.join("barkup-enabled"),
            binary: bins.barkup.clone(),
            log: dirs.logs().join("barkup.log"),
            service: Mutex::new(None),
            tunnel_key: Default::default(),
        }
    }

    pub fn enabled(&self) -> bool {
        self.flag.exists()
    }

    // Older installs used an empty flag and must stay loopback-only.
    pub fn phone_enabled(&self) -> bool {
        fs::read(&self.flag).is_ok_and(|bytes| bytes == b"phone") || self.tunnel_origin().is_some()
    }

    pub fn tunnel_origin(&self) -> Option<String> {
        let flag = fs::read_to_string(&self.flag).ok()?;
        let origin = flag.strip_prefix("tunnel ")?;
        crate::remote::https_origin(origin)
            .ok()
            .filter(|s| s == origin)
    }

    fn tunnel_key(&self) -> Result<&str, String> {
        if self.tunnel_key.get().is_none() {
            let _ = self.tunnel_key.set(crate::remote::random_hex(32)?);
        }
        Ok(self.tunnel_key.get().expect("initialized above"))
    }

    // Whistle checks the mode file on each upgrade. Changing backup access
    // must not restart the push provider or lose its in-memory notification cache.
    pub fn configure_provider(
        &self,
        env: &mut Vec<(String, String)>,
        origin: String,
    ) -> Result<(), String> {
        let path = self
            .flag
            .to_str()
            .ok_or("Backup settings path must use UTF-8")?;
        env.extend([
            ("WHISTLE_BACKUP_TUNNEL".into(), self.tunnel_key()?.into()),
            ("WHISTLE_BACKUP_CONSENT".into(), path.into()),
            ("WHISTLE_BACKUP_ORIGIN".into(), origin),
        ]);
        Ok(())
    }

    // A route may be removed only once the consent change is durable.
    // Restarting private service is best-effort and must never prevent removal.
    pub fn restrict_to(&self, origin: Option<&str>) -> Result<(), String> {
        let flag = match fs::read_to_string(&self.flag) {
            Ok(flag) => flag,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(format!("Could not check remote backup access: {e}")),
        };
        if flag
            .strip_prefix("tunnel ")
            .is_some_and(|saved| Some(saved) != origin)
        {
            fs::write(&self.flag, b"phone")
                .map_err(|e| format!("Could not revoke remote backups: {e}"))?;
            self.stop();
            let _ = self.set_enabled(true, true, None);
        }
        Ok(())
    }

    fn sidecar_status(service: &Sidecar) -> SidecarStatus {
        let pid = service.snapshot().0;
        let responding = pid.is_some_and(|pid| {
            owns_listener(pid, BARKUP_PORT) && http_ready() && owns_listener(pid, BARKUP_PORT)
        });
        let mut status = service.status(responding);
        status.responding &= status.pid == pid;
        status
    }

    pub fn status(&self) -> BarkupStatus {
        let service = self.service.lock().unwrap();
        BarkupStatus {
            enabled: self.enabled(),
            phone: self.phone_enabled(),
            tunnel: self.tunnel_origin().is_some(),
            available: self.binary.is_file(),
            data_dir: self.root.join("data"),
            service: service.as_ref().map(Self::sidecar_status),
        }
    }

    fn environment(&self, phone: bool) -> Result<Vec<(String, String)>, String> {
        let path = |name| {
            self.root
                .join(name)
                .canonicalize()
                .map_err(|error| format!("Could not locate the backup folder: {error}"))?
                .into_os_string()
                .into_string()
                .map_err(|_| "The backup folder path must use valid UTF-8 characters.".to_owned())
        };
        let mut envs = vec![
            ("BARKUP_BIND".into(), format!("127.0.0.1:{BARKUP_PORT}")),
            ("BARKUP_DATA".into(), path("data")?),
            ("BARKUP_STATE_DIR".into(), path("state")?),
        ];
        if phone {
            envs.push(("BARKUP_PHONE_PORT".into(), "18083".into()));
        }
        Ok(envs)
    }

    pub fn set_enabled(
        &self,
        enabled: bool,
        phone: bool,
        tunnel: Option<&str>,
    ) -> Result<(), String> {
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
        if let Some(origin) = tunnel {
            if !phone || crate::remote::https_origin(origin)? != origin {
                return Err(
                    "Remote backup requires phone access and a public HTTPS origin.".into(),
                );
            }
        }
        if service.is_some()
            && self.phone_enabled() == phone
            && self.tunnel_origin().as_deref() == tunnel
        {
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
        let mut envs = self.environment(phone)?;
        let mode = if let Some(origin) = tunnel {
            envs.push(("BARKUP_TUNNEL_KEY".into(), self.tunnel_key()?.into()));
            format!("tunnel {origin}")
        } else if phone {
            "phone".into()
        } else {
            String::new()
        };
        crate::private::file_options()
            .create(true)
            .truncate(true)
            .open(&self.flag)
            .and_then(|mut file| file.write_all(mode.as_bytes()))
            .map_err(|error| format!("Could not save the Barkup setting: {error}"))?;
        *service = None; // Release the previous listeners before rebinding.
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

    /// Run one short Barkup command. `None` means that Barkup reported a failure.
    fn run(&self, args: &[&str], phone: bool) -> Result<Option<Vec<u8>>, String> {
        let mut command = crate::process::command(&self.binary);
        let mut child = crate::process::clear_environment(command.args(args))
            .envs(self.environment(phone)?)
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .stdout(Stdio::piped())
            .spawn()
            .map_err(|_| "Could not start Collie Barkup.")?;
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            match child.try_wait() {
                Ok(Some(status)) if status.success() => break,
                Ok(Some(_)) => return Ok(None),
                Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(20)),
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err("Collie Barkup did not answer in time. Try again.".into());
                }
            }
        }
        // An offer or a list of a few hundred devices fits in the pipe.
        let mut output = Vec::new();
        child
            .stdout
            .take()
            .unwrap()
            .take(64 * 1024)
            .read_to_end(&mut output)
            .map_err(|_| "Could not read the answer from Collie Barkup.")?;
        Ok(Some(output))
    }

    pub fn devices(&self) -> Result<Vec<BarkupDevice>, String> {
        let output = self
            .run(&["devices", "list"], false)?
            .ok_or("Collie Barkup could not list its devices.")?;
        Ok(parse_devices(&String::from_utf8_lossy(&output)))
    }

    pub fn pair(&self, phone: bool) -> Result<BarkupOffer, String> {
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
        if phone && !self.phone_enabled() {
            return Err("Start the backup server with phone access first.".into());
        }
        if phone
            && self.tunnel_origin().is_some()
            && !service
                .as_ref()
                .and_then(|sidecar| sidecar.snapshot().0)
                .is_some_and(|pid| owns_listener(pid, 18084))
        {
            return Err("Remote backup access is unavailable. Check that local port 18084 is free, or turn off remote access to pair privately.".into());
        }
        let args: &[&str] = if phone {
            &["pair", "create", "--phone"]
        } else {
            &["pair", "create", "--url", &url]
        };
        let output = self.run(args, phone)?.ok_or(if phone {
            "Could not verify a private backup listener. Connect to your LAN or Tailscale and check that TCP port 18083 is free."
        } else {
            "Could not create a local Barkup pairing offer."
        })?;
        let mut offer: BarkupOffer = serde_json::from_slice(&output)
            .map_err(|_| "Collie Barkup returned an invalid pairing offer.")?;
        let valid_route = if phone {
            offer.routes.first() == Some(&offer.url)
                && offer.routes.len() <= 8
                && offer.routes.iter().all(|route| private_origin(route))
                && offer
                    .certificate
                    .as_ref()
                    .is_some_and(|cert| !cert.is_empty())
        } else {
            offer.url == url && offer.routes.is_empty() && offer.certificate.is_none()
        };
        if offer.collie_barkup_pairing != 1 || !valid_route || offer.token.is_empty() {
            return Err("Collie Barkup returned an invalid pairing offer.".into());
        }
        // The supervisor owns consent. Never accept a public address supplied by a sidecar.
        offer.tunnel = if phone { self.tunnel_origin() } else { None };
        Ok(offer)
    }
}

/// Barkup prints one `id<TAB>label<TAB>state` line for each device. A label cannot contain a tab.
fn parse_devices(list: &str) -> Vec<BarkupDevice> {
    list.lines()
        .filter_map(|line| {
            let mut fields = line.split('\t');
            Some(BarkupDevice {
                id: fields.next()?.to_owned(),
                label: fields.next()?.to_owned(),
                active: fields.next()? == "active",
            })
        })
        .collect()
}

#[cfg(unix)]
fn private_directory(path: &std::path::Path) -> std::io::Result<()> {
    use std::{
        fs::DirBuilder,
        os::unix::fs::{DirBuilderExt, PermissionsExt},
    };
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

#[cfg(windows)]
use crate::private::directory as private_directory;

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

fn private_origin(origin: &str) -> bool {
    origin
        .strip_prefix("https://")
        .and_then(|value| value.strip_suffix(":18083"))
        .and_then(|value| value.parse::<Ipv4Addr>().ok())
        .is_some_and(|ip| ip.is_private() || matches!(ip.octets(), [100, 64..=127, _, _]))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tunnel_consent_is_bound_to_one_exact_origin_and_never_part_of_status() {
        let dir = tempfile::tempdir().unwrap();
        let dirs = Dirs::new(dir.path(), dir.path());
        let service = Barkup::new(&dirs, &Bins::locate());
        let origin = "https://push.example.org";
        service.tunnel_key.set("only-for-sidecars".into()).unwrap();
        for flag in [
            "",
            "phone",
            "tunnel http://push.example.org",
            "tunnel https://push.example.org/path",
        ] {
            fs::write(&service.flag, flag).unwrap();
            assert!(service.tunnel_origin().is_none());
            assert!(!service.status().tunnel);
        }
        fs::write(&service.flag, format!("tunnel {origin}")).unwrap();
        assert_eq!(service.tunnel_origin().as_deref(), Some(origin));
        let mut env = Vec::new();
        service
            .configure_provider(&mut env, origin.to_owned())
            .unwrap();
        assert!(env.contains(&("WHISTLE_BACKUP_ORIGIN".into(), origin.into())));
        let status = service.status();
        assert!(status.phone && status.tunnel);
        assert!(!serde_json::to_string(&status)
            .unwrap()
            .contains("only-for-sidecars"));
        service.restrict_to(Some(origin)).unwrap();
        assert_eq!(service.tunnel_origin().as_deref(), Some(origin));
        service.restrict_to(None).unwrap();
        assert_eq!(fs::read(&service.flag).unwrap(), b"phone");
        service.set_enabled(false, false, None).unwrap();
        fs::create_dir(&service.flag).unwrap();
        assert!(service.restrict_to(None).is_err());
        assert!(service.tunnel_origin().is_none());
    }

    #[test]
    fn device_list_keeps_names_and_revoked_devices_apart() {
        let devices = parse_devices("a1\tMy phone\tactive\nb2\tOld phone\trevoked\nunexpected\n");
        let seen: Vec<_> = devices
            .iter()
            .map(|d| (d.id.as_str(), d.label.as_str(), d.active))
            .collect();
        assert_eq!(seen, [("a1", "My phone", true), ("b2", "Old phone", false)]);
        assert!(parse_devices("").is_empty());
    }

    #[test]
    fn phone_origins_are_private_and_exact() {
        for origin in ["https://192.168.1.3:18083", "https://100.64.0.1:18083"] {
            assert!(private_origin(origin));
        }
        for origin in [
            "http://10.0.0.1:18083",
            "https://100.128.0.1:18083",
            "https://127.0.0.1:18083",
            "https://10.0.0.1:443",
            "https://10.0.0.1@evil.test:18083",
        ] {
            assert!(!private_origin(origin));
        }
    }
}
