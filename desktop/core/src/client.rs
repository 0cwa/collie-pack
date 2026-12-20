//! The window's side: talk to the supervisor, and start it when it is not running.
#[cfg(all(feature = "desktop", target_os = "linux"))]
use crate::portal;
use crate::{
    paths::Dirs,
    proto::{Reply, Request},
};
use std::{
    io::{BufRead, BufReader, Write},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

#[cfg(unix)]
use std::os::unix::{net::UnixStream, process::CommandExt};
#[cfg(windows)]
use uds_windows::UnixStream;

pub fn request(dirs: &Dirs, req: &Request, timeout: Duration) -> Result<Reply, String> {
    let mut conn = UnixStream::connect(dirs.socket())
        .map_err(|e| format!("the supervisor is not running ({e})"))?;
    conn.set_read_timeout(Some(timeout))
        .and_then(|_| conn.set_write_timeout(Some(Duration::from_secs(5))))
        .map_err(|e| e.to_string())?;
    writeln!(conn, "{}", serde_json::to_string(req).unwrap()).map_err(|e| e.to_string())?;
    let mut line = String::new();
    BufReader::new(conn)
        .read_line(&mut line)
        .map_err(|e| e.to_string())?;
    serde_json::from_str(line.trim()).map_err(|e| format!("bad reply: {e}"))
}

pub fn status(dirs: &Dirs) -> Result<crate::proto::Status, String> {
    let r = request(dirs, &Request::Status, Duration::from_secs(5))?;
    r.status
        .ok_or_else(|| r.error.unwrap_or_else(|| "no status".into()))
}

/// Start the supervisor if it is not answering, and wait for it. In a Flatpak the Flatpak portal starts a second
/// instance of the app, which is then not a child of the window. Elsewhere the executable is re-run as a detached
/// session leader. Either way the window can exit without stopping it.
pub fn ensure_supervisor(dirs: &Dirs) -> Result<(), String> {
    if status(dirs).is_ok() {
        return Ok(());
    }
    #[cfg(all(feature = "desktop", target_os = "linux"))]
    if portal::in_flatpak() {
        portal::spawn_in_new_instance(&["/app/bin/collie-pack", "daemon"])
            .map_err(|e| format!("Flatpak portal Spawn: {e}"))?;
    } else {
        spawn_detached()?;
    }
    #[cfg(not(all(feature = "desktop", target_os = "linux")))]
    spawn_detached()?;
    let deadline = Instant::now() + Duration::from_secs(15);
    while Instant::now() < deadline {
        if status(dirs).is_ok() {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    Err("the supervisor did not start".into())
}

/// Re-enter the AppImage launcher so a detached process owns its own mount.
pub fn launcher() -> std::io::Result<std::path::PathBuf> {
    if let Some(image) = std::env::var_os("APPIMAGE") {
        let path = std::path::PathBuf::from(image);
        if path.is_absolute() && std::env::var_os("APPDIR").is_some() {
            return Ok(path);
        }
    }
    std::env::current_exe()
}

fn spawn_detached() -> Result<(), String> {
    let exe = launcher().map_err(|e| e.to_string())?;
    let mut cmd = Command::new(exe);
    cmd.arg("daemon")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut cmd, 0x08000000); // CREATE_NO_WINDOW
    #[cfg(unix)]
    unsafe {
        cmd.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    cmd.spawn().map(|_| ()).map_err(|e| e.to_string())
}
