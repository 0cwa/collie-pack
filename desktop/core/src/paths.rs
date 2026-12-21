//! Where things live. Everything is derived from two directories so tests can use temporary ones.
use std::path::{Path, PathBuf};

/// Flatpak app id. `0cwa` cannot start a D-Bus name element, so this is not under the GitHub account.
pub const APP_ID: &str = "dev.collie.Pack";
/// Collie Whistle listens here. KUnifiedPush runs on the same machine, so plain HTTP on loopback is enough.
pub const WHISTLE_PORT: u16 = 18080;
/// The public Collie Whistle, the only one a tunnel exposes: subscribing to it needs a token.
pub const PUBLIC_WHISTLE_PORT: u16 = 18081;
/// Collie Barkup is available only to clients on this computer.
pub const BARKUP_PORT: u16 = 18082;
/// CollieSocket's webserver is off. Only its loopback readiness probe is available.
pub const COLLIESOCKET_PORT: u16 = 18020;
pub const COLLIESOCKET_READY_PORT: u16 = 18021;

pub fn whistle_url(port: u16) -> String {
    format!("http://127.0.0.1:{port}")
}

#[derive(Clone, Debug)]
pub struct Dirs {
    /// Persistent files: logs, CollieSocket's database and config, flags.
    pub data: PathBuf,
    /// Lock and socket. In a Flatpak this is `$XDG_RUNTIME_DIR/app/<id>`, shared by every instance of the app.
    pub runtime: PathBuf,
}

impl Dirs {
    pub fn new(data: impl Into<PathBuf>, runtime: impl Into<PathBuf>) -> Self {
        Dirs {
            data: data.into(),
            runtime: runtime.into(),
        }
    }

    #[cfg(windows)]
    pub fn from_env() -> Result<Self, String> {
        let local = std::env::var_os("LOCALAPPDATA").ok_or("LOCALAPPDATA is not set")?;
        let root = PathBuf::from(local).join(APP_ID);
        Ok(Dirs::new(&root, &root))
    }

    #[cfg(unix)]
    pub fn from_env() -> Result<Self, String> {
        let home = std::env::var_os("HOME").map(PathBuf::from);
        let data_home = match std::env::var_os("XDG_DATA_HOME") {
            Some(d) if !d.is_empty() => PathBuf::from(d),
            _ if cfg!(target_os = "macos") => home
                .ok_or("HOME is not set")?
                .join("Library/Application Support"),
            _ => home.ok_or("HOME is not set")?.join(".local/share"),
        };
        let runtime_home = std::env::var_os("XDG_RUNTIME_DIR")
            .or_else(|| {
                if cfg!(target_os = "macos") {
                    Some(std::env::temp_dir().into_os_string())
                } else {
                    None
                }
            })
            .ok_or("XDG_RUNTIME_DIR is not set")?;
        Ok(Dirs::new(
            data_home.join("collie-pack"),
            Path::new(&runtime_home).join("app").join(APP_ID),
        ))
    }

    /// Native user-service paths for the standalone headless binary. It shares the desktop data directory but
    /// does not require a desktop session's `XDG_RUNTIME_DIR`.
    ///
    /// Explicit `COLLIE_PACK_DATA_DIR` and `COLLIE_PACK_RUNTIME_DIR` overrides take precedence so Android
    /// and embedded hosts do not need `HOME` or XDG variables.
    pub fn from_env_headless() -> Result<Self, String> {
        Self::from_env_headless_with(|key| std::env::var_os(key))
    }

    fn from_env_headless_with(
        mut env: impl FnMut(&str) -> Option<std::ffi::OsString>,
    ) -> Result<Self, String> {
        let data = if let Some(dir) = env("COLLIE_PACK_DATA_DIR").filter(|d| !d.is_empty()) {
            PathBuf::from(dir)
        } else {
            let home = env("HOME").map(PathBuf::from).ok_or("HOME is not set")?;
            let data_home = env("XDG_DATA_HOME")
                .filter(|d| !d.is_empty())
                .map(PathBuf::from)
                .unwrap_or_else(|| home.join(".local/share"));
            data_home.join("collie-pack")
        };
        let runtime = if let Some(dir) = env("COLLIE_PACK_RUNTIME_DIR").filter(|p| !p.is_empty()) {
            PathBuf::from(dir)
        } else if let Some(runtime) = env("XDG_RUNTIME_DIR").filter(|p| !p.is_empty()) {
            PathBuf::from(runtime).join("app").join(APP_ID)
        } else {
            #[cfg(windows)]
            {
                data.join("runtime")
            }
            #[cfg(unix)]
            {
                let uid = unsafe { libc::geteuid() };
                let user_runtime = PathBuf::from(format!("/run/user/{uid}"));
                if user_runtime.is_dir() {
                    user_runtime.join("app").join(APP_ID)
                } else {
                    data.join("runtime")
                }
            }
        };
        Ok(Dirs::new(data, runtime))
    }

    pub fn lock_file(&self) -> PathBuf {
        self.runtime.join("supervisor.lock")
    }
    pub fn socket(&self) -> PathBuf {
        self.runtime.join("supervisor.sock")
    }
    pub fn logs(&self) -> PathBuf {
        self.data.join("logs")
    }
    /// Private copies of enrollment files wait here until CollieSocket has read them.
    pub fn incoming(&self) -> PathBuf {
        self.data.join("incoming")
    }
    pub fn colliesocket_dir(&self) -> PathBuf {
        self.data.join("colliesocket")
    }
    pub fn recovery_dir(&self) -> PathBuf {
        self.data.join("recovery")
    }
    pub fn recovery_key(&self) -> PathBuf {
        self.recovery_dir().join("owner-ed25519.key")
    }
    pub fn recovery_grants_dir(&self) -> PathBuf {
        self.recovery_dir().join("grants")
    }
    pub fn colliesocket_config(&self) -> PathBuf {
        self.colliesocket_dir().join("config.toml")
    }
    /// CollieSocket's VAPID private key: the relay's identity for the phone, kept and removed with its database.
    pub fn vapid_key(&self) -> PathBuf {
        self.colliesocket_dir().join("vapid.key")
    }
    /// Present once an enrollment has been imported: CollieSocket then runs as a sidecar.
    pub fn enrolled_flag(&self) -> PathBuf {
        self.data.join("enrolled")
    }
    pub fn relay_paused(&self) -> PathBuf {
        self.data.join("relay-paused")
    }
    pub fn local_provider_preference(&self) -> PathBuf {
        self.data.join("local-provider")
    }
    /// The public route: its choice, the public provider's token and the tunnel's credentials.
    pub fn remote(&self) -> crate::remote::Files {
        crate::remote::Files {
            dir: self.data.join("remote"),
        }
    }
    /// Present once the Background portal has been asked, so the window asks only on first run.
    pub fn background_flag(&self) -> PathBuf {
        self.data.join("background-requested")
    }
    /// Private, versioned history of the last answered desktop Background portal request.
    pub fn background_result(&self) -> PathBuf {
        self.data.join("background-result.json")
    }
}

/// Fixed log names emitted by Pack-owned services. This returns locations only, never log contents.
pub fn logs_info(
    dirs: &Dirs,
    runtime_kind: crate::proto::RuntimeKind,
    source: crate::proto::LogPathSource,
) -> crate::proto::LogsInfo {
    use crate::proto::{LogFileInfo, LogsInfo};
    let files = [
        ("supervisor", "supervisor.log", "Supervisor"),
        ("colliesocket", "colliesocket.log", "CollieSocket"),
        ("whistle_local", "whistle.log", "Local KDE push server"),
        (
            "whistle_public",
            "whistle-public.log",
            "Public phone push server",
        ),
        ("connector", "tunnel.log", "Tunnel connector"),
        ("backup", "barkup.log", "Collie Barkup"),
    ]
    .into_iter()
    .map(|(id, file_name, label)| LogFileInfo {
        id: id.into(),
        file_name: file_name.into(),
        label: label.into(),
        exists: std::fs::symlink_metadata(dirs.logs().join(file_name))
            .is_ok_and(|m| m.file_type().is_file()),
    })
    .collect();
    LogsInfo {
        logs_dir: dirs.logs(),
        runtime_kind,
        source,
        files,
    }
}

/// Sidecar programs and runtime tools.
#[derive(Clone, Debug)]
pub struct Bins {
    pub whistle: PathBuf,
    pub colliesocket: PathBuf,
    pub barkup: PathBuf,
    /// Pure-Rust SSH reverse-tunnel sidecar (`pack-tunnel` / `libpack_tunnel.so`).
    pub tunnel: PathBuf,
    /// Bundled with Pack, for Cloudflare Tunnel.
    pub cloudflared: PathBuf,
    /// Desktop fallback SSH client (found on `PATH`; never used on Android).
    pub ssh: PathBuf,
}

impl Bins {
    /// Locate sidecar binaries using explicit per-binary overrides (`COLLIE_PACK_BIN_MOLLYSOCKET`,
    /// `COLLIE_PACK_BIN_WHISTLE`, `COLLIE_PACK_BIN_TUNNEL`, `COLLIE_PACK_BIN_CLOUDFLARED`),
    /// falling back to `COLLIE_PACK_BIN_DIR` or the directory of this executable (`/app/bin` in the Flatpak).
    pub fn locate() -> Self {
        let fallback_dir = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(Path::to_path_buf))
            .unwrap_or_else(|| "/app/bin".into());
        Self::locate_with(|key| std::env::var_os(key), fallback_dir)
    }

    fn locate_with(
        mut env: impl FnMut(&str) -> Option<std::ffi::OsString>,
        fallback_dir: PathBuf,
    ) -> Self {
        let mut env_path = |key: &str| env(key).filter(|v| !v.is_empty()).map(PathBuf::from);
        let dir = env_path("COLLIE_PACK_BIN_DIR").unwrap_or(fallback_dir);
        let binary = |name| dir.join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
        let whistle =
            env_path("COLLIE_PACK_BIN_WHISTLE").unwrap_or_else(|| binary("collie-whistle"));
        let colliesocket =
            env_path("COLLIE_PACK_BIN_MOLLYSOCKET").unwrap_or_else(|| binary("colliesocket"));
        let barkup = env_path("COLLIE_PACK_BIN_BARKUP").unwrap_or_else(|| binary("collie-barkup"));
        let tunnel = env_path("COLLIE_PACK_BIN_TUNNEL").unwrap_or_else(|| binary("pack-tunnel"));
        let cloudflared =
            env_path("COLLIE_PACK_BIN_CLOUDFLARED").unwrap_or_else(|| binary("cloudflared"));
        Bins {
            whistle,
            colliesocket,
            barkup,
            tunnel,
            cloudflared,
            ..Bins::runtime_tools()
        }
    }

    /// Return the `pack-tunnel` binary when it should be used for SSH reverse-tunnel routes.
    ///
    /// On Android, `pack-tunnel` is always required (never falls back to system `ssh`).
    /// On desktop, `pack-tunnel` is preferred when present on disk; otherwise system `ssh` is used.
    pub fn tunnel_bin(&self) -> Option<&Path> {
        if cfg!(target_os = "android") {
            (!self.tunnel.as_os_str().is_empty()).then_some(self.tunnel.as_path())
        } else {
            (!self.tunnel.as_os_str().is_empty() && self.tunnel.is_file())
                .then_some(self.tunnel.as_path())
        }
    }

    /// Sidecar paths left empty, runtime tools by name: for building [`Bins`] in tests.
    pub fn runtime_tools() -> Self {
        Bins {
            whistle: PathBuf::new(),
            colliesocket: PathBuf::new(),
            barkup: PathBuf::new(),
            tunnel: PathBuf::new(),
            cloudflared: PathBuf::new(),
            ssh: "ssh".into(),
        }
    }
}

/// Ports and supervision mode the supervisor uses. Tests pick free ones.
#[derive(Clone, Debug)]
pub struct Settings {
    pub whistle_port: u16,
    pub public_whistle_port: u16,
    pub colliesocket_port: u16,
    pub ready_port: u16,
    /// Optional loopback-only port for CollieSocket's isolated `/v1/recovery/check-pending`
    /// and `/v1/recovery/ack` endpoints. Closed (`None`) by default.
    pub recovery_port: Option<u16>,
    /// Bind loopback listener sockets in `pack-core` and pass them to sidecars as inherited FDs
    /// (`WHISTLE_LISTEN_FD`, `READY_LISTEN_FD`) instead of inspecting `/proc/<pid>/net/tcp`.
    /// Enabled by default on Android where `/proc/*/net/tcp` is blocked by SELinux.
    pub inherit_listener_fds: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            whistle_port: WHISTLE_PORT,
            public_whistle_port: PUBLIC_WHISTLE_PORT,
            colliesocket_port: COLLIESOCKET_PORT,
            ready_port: COLLIESOCKET_READY_PORT,
            recovery_port: None,
            inherit_listener_fds: cfg!(target_os = "android"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::ffi::OsString;

    #[test]
    fn from_env_headless_honors_explicit_android_overrides_without_home() {
        let vars: HashMap<&str, OsString> = HashMap::from([
            (
                "COLLIE_PACK_DATA_DIR",
                "/data/user/0/dev.collie.pack/files".into(),
            ),
            (
                "COLLIE_PACK_RUNTIME_DIR",
                "/data/user/0/dev.collie.pack/cache/run".into(),
            ),
        ]);
        let dirs = Dirs::from_env_headless_with(|k| vars.get(k).cloned()).unwrap();
        assert_eq!(
            dirs.data,
            PathBuf::from("/data/user/0/dev.collie.pack/files")
        );
        assert_eq!(
            dirs.runtime,
            PathBuf::from("/data/user/0/dev.collie.pack/cache/run")
        );
    }

    #[test]
    fn bins_locate_honors_per_binary_overrides() {
        let vars: HashMap<&str, OsString> = HashMap::from([
            ("COLLIE_PACK_BIN_DIR", "/fallback/bin".into()),
            (
                "COLLIE_PACK_BIN_MOLLYSOCKET",
                "/jni/libmollysocket.so".into(),
            ),
            (
                "COLLIE_PACK_BIN_WHISTLE",
                "/jni/libcollie_whistle.so".into(),
            ),
            ("COLLIE_PACK_BIN_TUNNEL", "/jni/libpack_tunnel.so".into()),
            (
                "COLLIE_PACK_BIN_CLOUDFLARED",
                "/jni/libcloudflared.so".into(),
            ),
        ]);
        let bins = Bins::locate_with(|k| vars.get(k).cloned(), PathBuf::from("/app/bin"));
        assert_eq!(bins.colliesocket, PathBuf::from("/jni/libmollysocket.so"));
        assert_eq!(bins.whistle, PathBuf::from("/jni/libcollie_whistle.so"));
        assert_eq!(bins.tunnel, PathBuf::from("/jni/libpack_tunnel.so"));
        assert_eq!(bins.cloudflared, PathBuf::from("/jni/libcloudflared.so"));
        assert_eq!(bins.barkup, PathBuf::from("/fallback/bin/collie-barkup"));
    }
}
