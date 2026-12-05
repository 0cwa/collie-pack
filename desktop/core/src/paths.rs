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

    pub fn from_env() -> Result<Self, String> {
        let home = std::env::var_os("HOME").map(PathBuf::from);
        let data_home = match std::env::var_os("XDG_DATA_HOME") {
            Some(d) if !d.is_empty() => PathBuf::from(d),
            _ => home.ok_or("HOME is not set")?.join(".local/share"),
        };
        let runtime_home =
            std::env::var_os("XDG_RUNTIME_DIR").ok_or("XDG_RUNTIME_DIR is not set")?;
        Ok(Dirs::new(
            data_home.join("collie-pack"),
            Path::new(&runtime_home).join("app").join(APP_ID),
        ))
    }

    /// Native user-service paths for the standalone headless binary. It shares the desktop data directory but
    /// does not require a desktop session's `XDG_RUNTIME_DIR`.
    pub fn from_env_headless() -> Result<Self, String> {
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .ok_or("HOME is not set")?;
        let data_home = std::env::var_os("XDG_DATA_HOME")
            .filter(|d| !d.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".local/share"));
        let data = data_home.join("collie-pack");
        let runtime =
            if let Some(runtime) = std::env::var_os("XDG_RUNTIME_DIR").filter(|p| !p.is_empty()) {
                PathBuf::from(runtime).join("app").join(APP_ID)
            } else {
                let uid = unsafe { libc::geteuid() };
                let user_runtime = PathBuf::from(format!("/run/user/{uid}"));
                if user_runtime.is_dir() {
                    user_runtime.join("app").join(APP_ID)
                } else {
                    data.join("runtime")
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
        ("colliesocket", "colliesocket.log", "CollieSocket relay"),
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
    /// Bundled with Pack, for Cloudflare Tunnel.
    pub cloudflared: PathBuf,
    /// From the runtime (found on `PATH`).
    pub ssh: PathBuf,
    pub ssh_keygen: PathBuf,
    pub curl: PathBuf,
}

impl Bins {
    /// `COLLIE_PACK_BIN_DIR`, else the directory of this executable (`/app/bin` in the Flatpak).
    pub fn locate() -> Self {
        let dir = std::env::var_os("COLLIE_PACK_BIN_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                std::env::current_exe()
                    .ok()
                    .and_then(|p| p.parent().map(Path::to_path_buf))
                    .unwrap_or_else(|| "/app/bin".into())
            });
        Bins {
            whistle: dir.join("collie-whistle"),
            colliesocket: dir.join("colliesocket"),
            barkup: dir.join("collie-barkup"),
            cloudflared: dir.join("cloudflared"),
            ..Bins::runtime_tools()
        }
    }

    /// Sidecar paths left empty, runtime tools by name: for building [`Bins`] in tests.
    pub fn runtime_tools() -> Self {
        Bins {
            whistle: PathBuf::new(),
            colliesocket: PathBuf::new(),
            barkup: PathBuf::new(),
            cloudflared: PathBuf::new(),
            ssh: "ssh".into(),
            ssh_keygen: "ssh-keygen".into(),
            curl: "curl".into(),
        }
    }
}

/// Ports the supervisor uses. Tests pick free ones.
#[derive(Clone, Debug)]
pub struct Settings {
    pub whistle_port: u16,
    pub public_whistle_port: u16,
    pub colliesocket_port: u16,
    pub ready_port: u16,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            whistle_port: WHISTLE_PORT,
            public_whistle_port: PUBLIC_WHISTLE_PORT,
            colliesocket_port: COLLIESOCKET_PORT,
            ready_port: COLLIESOCKET_READY_PORT,
        }
    }
}
