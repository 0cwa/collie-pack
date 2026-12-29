//! The window's side: talk to the supervisor, and start it when it is not running.
#[cfg(all(feature = "desktop", target_os = "linux"))]
use crate::portal;
use crate::{
    paths::Dirs,
    proto::{Reply, Request},
};
use std::{
    io::{BufRead, BufReader, Write},
    process::Stdio,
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
        .and_then(|_| conn.set_write_timeout(Some(timeout.min(Duration::from_secs(5)))))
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
    let exe = std::env::current_exe()?;
    #[cfg(target_os = "linux")]
    if let (Some(image), Some(app_dir)) = (std::env::var_os("APPIMAGE"), std::env::var_os("APPDIR"))
    {
        let path = std::path::PathBuf::from(image);
        if path.is_absolute() && exe.starts_with(std::path::Path::new(&app_dir).join("usr/bin")) {
            return Ok(path);
        }
    }
    Ok(exe)
}

fn spawn_detached() -> Result<(), String> {
    let exe = launcher().map_err(|e| e.to_string())?;
    let mut cmd = crate::process::command(exe);
    cmd.arg("daemon")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(unix)]
    unsafe {
        cmd.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    cmd.spawn().map(|_| ()).map_err(|e| e.to_string())
}
