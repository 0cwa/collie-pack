//! Desktop-only backup service and its local pairing bootstrap.
use crate::{
    paths::{Bins, Dirs, BARKUP_PORT},
    proto::{BarkupOffer, BarkupStatus, SidecarStatus},
    recovery::Zeroizing,
    sidecar::{Sidecar, Spec},
    supervisor::{owns_listener, BACKOFF, MAX_BACKOFF},
};
use std::{
    fs,
    io::{Read, Write},
    net::{Ipv4Addr, SocketAddr, TcpStream},
    path::{Path, PathBuf},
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

    fn environment(root: &Path, phone: bool) -> Result<Vec<(String, String)>, String> {
        for dir in [root, &root.join("data"), &root.join("state")] {
            verify_directory(dir)
                .map_err(|error| format!("Could not prepare the private backup folder: {error}"))?;
        }
        let path = |name| {
            root.join(name)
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

    fn provision_if_new(&self, provisioned: &Path) -> std::io::Result<()> {
        // A stopped installation may predate the marker. Never fill gaps in
        // an existing backup tree, even if only one of its folders is missing.
        if provisioned.try_exists()? || self.root.try_exists()? {
            return Ok(());
        }
        // Publish both empty folders together. A failed first setup can
        // be retried without mistaking partial setup for existing backups.
        let stage = tempfile::tempdir_in(self.root.parent().unwrap())?;
        let root = stage.path().join("barkup");
        crate::private::directory(&root)?;
        crate::private::directory(&root.join("data"))?;
        crate::private::directory(&root.join("state"))?;
        fs::rename(root, &self.root)
    }

    fn disable(&self, provisioned: &Path) -> std::io::Result<()> {
        match fs::symlink_metadata(&self.flag) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e),
            Ok(m) if !m.is_file() || provisioned.try_exists()? => {
                return fs::remove_file(&self.flag)
            }
            Ok(_) => {}
        }
        // Keep evidence of prior setup outside the backup tree even when
        // storage is offline. Renaming needs no new file on a full disk.
        fs::rename(&self.flag, provisioned)?;
        // Only the marker's presence matters. Discard any old route.
        let _ = crate::private::file_options()
            .truncate(true)
            .open(provisioned);
        Ok(())
    }

    pub fn set_enabled(
        &self,
        enabled: bool,
        phone: bool,
        tunnel: Option<&str>,
    ) -> Result<(), String> {
        let mut service = self.service.lock().unwrap();
        let provisioned = self.flag.with_file_name("barkup-provisioned");
        if !enabled {
            self.disable(&provisioned)
                .map_err(|error| format!("Could not save the Barkup setting: {error}"))?;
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
        let key = tunnel
            .map(|_| self.tunnel_key().map(str::to_owned))
            .transpose()?;
        let mode = if let Some(origin) = tunnel {
            format!("tunnel {origin}")
        } else if phone {
            "phone".into()
        } else {
            String::new()
        };
        let saved = match fs::read(&self.flag) {
            Ok(bytes) => Some(bytes),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => return Err(format!("Could not check the Barkup setting: {e}")),
        };
        if saved.is_none() {
            self.provision_if_new(&provisioned)
                .map_err(|error| format!("Could not prepare the private backup folder: {error}"))?;
        }
        if saved.as_deref() != Some(mode.as_bytes()) {
            // Fail a new opt-in immediately, but never block revoking access on storage.
            let reducing_access = tunnel.is_none()
                && (self.tunnel_origin().is_some() || (!phone && self.phone_enabled()));
            if !reducing_access {
                Self::environment(&self.root, phone)?;
            }
            crate::private::file_options()
                .create(true)
                .truncate(true)
                .open(&self.flag)
                .and_then(|mut file| file.write_all(mode.as_bytes()))
                .map_err(|error| format!("Could not save the Barkup setting: {error}"))?;
        }
        let root = self.root.clone();
        let flag = self.flag.clone();
        *service = None; // Release the previous listeners before rebinding.
        *service = Some(Sidecar::with_prepare(
            Spec {
                program: self.binary.clone(),
                args: vec!["serve".into()],
                envs: Vec::new(),
                // Pack uses device credentials only. Ignore any static token or bind address
                // belonging to a separately configured Barkup instance.
                clear_env: true,
                inherited_fds: vec![],
                log: self.log.clone(),
                backoff: BACKOFF,
                max_backoff: MAX_BACKOFF,
            },
            true,
            move |spec| {
                if !fs::read(&flag).is_ok_and(|bytes| bytes == mode.as_bytes()) {
                    return Err("The Barkup setting changed.".into());
                }
                spec.envs = Self::environment(&root, phone)?;
                if let Some(key) = &key {
                    spec.envs.push(("BARKUP_TUNNEL_KEY".into(), key.clone()));
                }
                Ok(())
            },
        ));
        Ok(())
    }

    pub fn stop(&self) {
        *self.service.lock().unwrap() = None;
    }

    /// Whether Barkup is running with phone access now.
    pub fn phone_ready(&self) -> bool {
        let service = self.service.lock().unwrap();
        self.phone_enabled()
            && service
                .as_ref()
                .is_some_and(|sidecar| Self::sidecar_status(sidecar).responding)
    }

    /// Create an offer. The second value is its line for CollieSocket, see [`exact_line`].
    pub fn pair(&self, phone: bool) -> Result<(BarkupOffer, Zeroizing<String>), String> {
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
        let mut command = crate::process::command(&self.binary);
        command.args(["pair", "create"]);
        if phone {
            command.arg("--phone");
        } else {
            command.args(["--url", &url]);
        }
        let mut child = crate::process::clear_environment(&mut command)
            .envs(Self::environment(&self.root, phone)?)
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .stdout(Stdio::piped())
            .spawn()
            .map_err(|_| "Could not start Collie Barkup pairing.")?;
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            match child.try_wait() {
                Ok(Some(status)) if status.success() => break,
                Ok(Some(_)) if phone => return Err("Could not verify a private backup listener. Connect to your LAN or Tailscale and check that TCP port 18083 is free.".into()),
                Ok(Some(_)) => return Err("Could not create a local Barkup pairing offer.".into()),
                Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(20)),
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(
                        "Creating the Barkup pairing offer timed out. Try again.".into(),
                    );
                }
            }
        }
        // The pinned CLI writes a single small JSON object, which fits in the pipe.
        let mut output = Zeroizing::new(Vec::with_capacity(4097));
        child
            .stdout
            .take()
            .unwrap()
            .take(4097)
            .read_to_end(&mut output)
            .map_err(|_| "Could not read the local Barkup pairing offer.")?;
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
        let tunnel = if phone { self.tunnel_origin() } else { None };
        let unchanged = offer.tunnel == tunnel;
        offer.tunnel = tunnel;
        let line = exact_line(&output, unchanged, &offer)
            .ok_or("Collie Barkup returned an invalid pairing offer.")?;
        Ok((offer, line))
    }
}

/// Barkup's own line without its line ending. Only a tunnel that Pack changed makes it write the offer out again.
fn exact_line(printed: &[u8], unchanged: bool, offer: &BarkupOffer) -> Option<Zeroizing<String>> {
    let line = if unchanged {
        let printed = std::str::from_utf8(printed).ok()?;
        printed.trim_end_matches(['\r', '\n']).to_owned()
    } else {
        serde_json::to_string(offer).ok()?
    };
    Some(Zeroizing::new(line))
}

#[cfg(unix)]
fn verify_directory(path: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let metadata = fs::symlink_metadata(path)?;
    if !metadata.is_dir() || metadata.permissions().mode() & 0o077 != 0 {
        return Err(std::io::Error::other("expected a private directory"));
    }
    Ok(())
}

#[cfg(windows)]
use collie_windows_private_files::verify_dir as verify_directory;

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
    fn a_line_is_written_again_only_for_a_changed_tunnel() {
        // Another field order and spacing than Pack's own.
        let printed = r#"{ "token":"t","url":"https://10.0.0.1:18083","collie_barkup_pairing":1,"expires_at":"2030-01-01T00:00:00Z" }"#;
        let mut offer: BarkupOffer = serde_json::from_str(printed).unwrap();
        for ending in ["", "\n", "\r\n"] {
            let output = format!("{printed}{ending}");
            assert_eq!(
                *exact_line(output.as_bytes(), true, &offer).unwrap(),
                printed
            );
        }
        offer.tunnel = Some("https://push.example.org".into());
        let line = exact_line(printed.as_bytes(), false, &offer).unwrap();
        assert_eq!(*line, serde_json::to_string(&offer).unwrap());
        assert!(line.contains(r#""tunnel":"https://push.example.org""#));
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
