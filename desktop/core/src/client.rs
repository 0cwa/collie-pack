//! The window's side: talk to the supervisor, and start it when it is not running.
#[cfg(all(feature = "desktop", target_os = "linux"))]
use crate::portal;
use crate::{
    paths::Dirs,
    proto::{Reply, Request},
};
use std::{
    io::{Read, Write},
    path::Path,
    process::Stdio,
    time::{Duration, Instant},
};

#[cfg(unix)]
use std::os::unix::{io::FromRawFd, net::UnixStream, process::CommandExt};
#[cfg(windows)]
use uds_windows::UnixStream;

const MAX_REPLY_BYTES: usize = 16 * 1024 * 1024;

fn remaining_timeout(deadline: Instant) -> Result<Duration, String> {
    let remaining = deadline.saturating_duration_since(Instant::now());
    if remaining.is_zero() {
        Err("timed out waiting for the supervisor".into())
    } else {
        Ok(remaining)
    }
}

#[cfg(unix)]
fn connect_with_deadline(path: &Path, deadline: Instant) -> Result<UnixStream, String> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;

    let bytes = path.as_os_str().as_bytes();
    let c_path = CString::new(bytes).map_err(|e| format!("invalid socket path ({e})"))?;
    let mut addr: libc::sockaddr_un = unsafe { std::mem::zeroed() };
    addr.sun_family = libc::AF_UNIX as libc::sa_family_t;
    if bytes.len() >= addr.sun_path.len() {
        return Err("socket path is too long".into());
    }
    unsafe {
        std::ptr::copy_nonoverlapping(c_path.as_ptr(), addr.sun_path.as_mut_ptr(), bytes.len() + 1);
    }

    let fd = unsafe { libc::socket(libc::AF_UNIX, libc::SOCK_STREAM, 0) };
    if fd < 0 {
        return Err(format!(
            "the supervisor is not running ({})",
            std::io::Error::last_os_error()
        ));
    }
    // Wrap immediately so any early return closes the descriptor.
    let stream = unsafe { UnixStream::from_raw_fd(fd) };

    let set_flags = |nonblock: bool| -> Result<(), String> {
        let fd_flags = unsafe { libc::fcntl(fd, libc::F_GETFD) };
        if fd_flags < 0 {
            return Err(std::io::Error::last_os_error().to_string());
        }
        if unsafe { libc::fcntl(fd, libc::F_SETFD, fd_flags | libc::FD_CLOEXEC) } < 0 {
            return Err(std::io::Error::last_os_error().to_string());
        }
        let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
        if flags < 0 {
            return Err(std::io::Error::last_os_error().to_string());
        }
        let new_flags = if nonblock {
            flags | libc::O_NONBLOCK
        } else {
            flags & !libc::O_NONBLOCK
        };
        if unsafe { libc::fcntl(fd, libc::F_SETFL, new_flags) } < 0 {
            return Err(std::io::Error::last_os_error().to_string());
        }
        Ok(())
    };
    set_flags(true)?;

    let addr_len =
        (std::mem::offset_of!(libc::sockaddr_un, sun_path) + bytes.len() + 1) as libc::socklen_t;

    loop {
        let _ = remaining_timeout(deadline)?;
        let rc = unsafe { libc::connect(fd, (&addr as *const libc::sockaddr_un).cast(), addr_len) };
        if rc == 0 {
            break;
        }
        let err = std::io::Error::last_os_error();
        match err.raw_os_error() {
            Some(code) if code == libc::EINTR => continue,
            Some(code) if code == libc::EINPROGRESS => {
                loop {
                    let rem = remaining_timeout(deadline)?;
                    let timeout_ms = rem.as_millis().clamp(1, i32::MAX as u128) as libc::c_int;
                    let mut pfd = libc::pollfd {
                        fd,
                        events: libc::POLLOUT,
                        revents: 0,
                    };
                    let ready = unsafe { libc::poll(&mut pfd, 1, timeout_ms) };
                    if ready < 0 {
                        let poll_err = std::io::Error::last_os_error();
                        if poll_err.raw_os_error() == Some(libc::EINTR) {
                            continue;
                        }
                        return Err(format!("the supervisor is not running ({poll_err})"));
                    }
                    if ready == 0 {
                        let _ = remaining_timeout(deadline)?;
                        continue;
                    }
                    let mut so_error: libc::c_int = 0;
                    let mut opt_len = std::mem::size_of::<libc::c_int>() as libc::socklen_t;
                    let gs = unsafe {
                        libc::getsockopt(
                            fd,
                            libc::SOL_SOCKET,
                            libc::SO_ERROR,
                            (&mut so_error as *mut libc::c_int).cast(),
                            &mut opt_len,
                        )
                    };
                    if gs < 0 {
                        return Err(format!(
                            "the supervisor is not running ({})",
                            std::io::Error::last_os_error()
                        ));
                    }
                    if so_error != 0 {
                        return Err(format!(
                            "the supervisor is not running ({})",
                            std::io::Error::from_raw_os_error(so_error)
                        ));
                    }
                    break;
                }
                break;
            }
            Some(code) if code == libc::EAGAIN => {
                let rem = remaining_timeout(deadline)?;
                std::thread::sleep(rem.min(Duration::from_millis(5)));
                continue;
            }
            _ => return Err(format!("the supervisor is not running ({err})")),
        }
    }

    set_flags(false)?;
    Ok(stream)
}

#[cfg(windows)]
fn connect_with_deadline(path: &Path, deadline: Instant) -> Result<UnixStream, String> {
    let _ = remaining_timeout(deadline)?;
    let stream =
        UnixStream::connect(path).map_err(|e| format!("the supervisor is not running ({e})"))?;
    let _ = remaining_timeout(deadline)?;
    Ok(stream)
}

fn write_all_with_deadline(
    conn: &mut UnixStream,
    mut buf: &[u8],
    deadline: Instant,
) -> Result<(), String> {
    while !buf.is_empty() {
        let rem = remaining_timeout(deadline)?;
        conn.set_write_timeout(Some(rem))
            .map_err(|e| e.to_string())?;
        match conn.write(buf) {
            Ok(0) => return Err("closed while writing request".into()),
            Ok(n) => buf = &buf[n..],
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e.to_string()),
        }
    }
    Ok(())
}

fn read_line_with_deadline(conn: &mut UnixStream, deadline: Instant) -> Result<String, String> {
    let mut out = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        let rem = remaining_timeout(deadline)?;
        conn.set_read_timeout(Some(rem))
            .map_err(|e| e.to_string())?;
        match conn.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                let slice = &chunk[..n];
                if let Some(pos) = slice.iter().position(|&b| b == b'\n') {
                    out.extend_from_slice(&slice[..=pos]);
                    break;
                }
                if out.len() + slice.len() > MAX_REPLY_BYTES {
                    return Err("reply exceeded maximum size".into());
                }
                out.extend_from_slice(slice);
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e.to_string()),
        }
    }
    String::from_utf8(out).map_err(|e| format!("bad reply: {e}"))
}

pub fn request(dirs: &Dirs, req: &Request, timeout: Duration) -> Result<Reply, String> {
    let deadline = Instant::now() + timeout;
    let _ = remaining_timeout(deadline)?;
    let mut conn = connect_with_deadline(&dirs.socket(), deadline)?;
    let mut payload = serde_json::to_vec(req).map_err(|e| e.to_string())?;
    payload.push(b'\n');
    write_all_with_deadline(&mut conn, &payload, deadline)?;
    let line = read_line_with_deadline(&mut conn, deadline)?;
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

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::{os::unix::net::UnixListener, thread};

    #[test]
    fn request_fails_immediately_when_timeout_is_zero() {
        let d = tempfile::tempdir().unwrap();
        let dirs = Dirs::new(d.path().join("data"), d.path().join("run"));
        let err = request(&dirs, &Request::Ping, Duration::ZERO).unwrap_err();
        assert!(err.contains("timed out"), "unexpected error: {err}");
    }

    #[test]
    fn request_enforces_single_overall_deadline_across_trickled_chunks() {
        let d = tempfile::tempdir().unwrap();
        let dirs = Dirs::new(d.path().join("data"), d.path().join("run"));
        std::fs::create_dir_all(&dirs.runtime).unwrap();
        let listener = UnixListener::bind(dirs.socket()).unwrap();
        let server = thread::spawn(move || {
            let (mut conn, _) = listener.accept().unwrap();
            let mut req_buf = [0u8; 256];
            let _ = conn.read(&mut req_buf);
            // Trickle bytes faster than the timeout per chunk, but slower than the overall deadline.
            for chunk in [b"{\"ok\":" as &[u8], b"true", b"   ", b"   ", b"}\n"] {
                if conn.write_all(chunk).is_err() {
                    break;
                }
                let _ = conn.flush();
                thread::sleep(Duration::from_millis(80));
            }
        });

        let started = Instant::now();
        let err = request(&dirs, &Request::Ping, Duration::from_millis(200)).unwrap_err();
        let elapsed = started.elapsed();
        assert!(
            err.contains("timed out")
                || err.contains("Resource temporarily unavailable")
                || err.contains("WouldBlock"),
            "expected timeout error, got: {err}"
        );
        assert!(
            elapsed < Duration::from_millis(600),
            "expected single deadline around 200ms, took {elapsed:?}"
        );
        let _ = server.join();
    }

    #[test]
    fn request_ping_succeeds_within_deadline() {
        let d = tempfile::tempdir().unwrap();
        let dirs = Dirs::new(d.path().join("data"), d.path().join("run"));
        std::fs::create_dir_all(&dirs.runtime).unwrap();
        let listener = UnixListener::bind(dirs.socket()).unwrap();
        let server = thread::spawn(move || {
            let (mut conn, _) = listener.accept().unwrap();
            let mut req_buf = [0u8; 256];
            let n = conn.read(&mut req_buf).unwrap();
            let req: Request = serde_json::from_slice(req_buf[..n].trim_ascii()).unwrap();
            assert!(matches!(req, Request::Ping));
            let reply = Reply {
                ok: true,
                ..Reply::default()
            };
            writeln!(conn, "{}", serde_json::to_string(&reply).unwrap()).unwrap();
        });

        let reply = request(&dirs, &Request::Ping, Duration::from_secs(2)).unwrap();
        assert!(reply.ok);
        assert!(reply.status.is_none());
        assert!(reply.detail.is_none());
        server.join().unwrap();
    }
}
