//! Collie Pack desktop, the part without a window.
//!
//! * [`supervisor`] runs Collie Whistle and CollieSocket as child processes in a process of its own,
//!   restarts them, and answers a window over a Unix socket ([`proto`], [`client`]).
//! * [`kup`] reads and changes KUnifiedPush's provider over D-Bus.
//! * [`portal`] is the Flatpak/XDG portal calls: start the supervisor, ask to run in the background
//!   at login.
//! * [`phone_link`] keeps the relay's VAPID key and builds the link Collie IM scans.
//! * [`remote`] is the optional public route to a second, token-guarded provider: tuns.sh, Cloudflare Tunnel,
//!   Tailscale Funnel or a URL the user serves.
//! * [`terminal_qr`] draws the headless command's QR codes and [`compact_offer`] builds its pairing text.
//! * [`enrollment`] stages a CLI enrollment file as a private copy and hands it to CollieSocket.
//! * [`remote_erase`] pairs phones for remote lock and erase and sends the signed commands.
//! * [`recovery`] manages the local owner Ed25519 key and signs `remote-control/v1` commands locally.

mod backup_offer;
mod barkup;
pub mod client;
#[cfg(all(unix, feature = "headless"))]
pub mod compact_offer;
pub mod enrollment;
#[cfg(all(feature = "desktop", target_os = "linux"))]
pub mod kup;
mod molly;
pub mod pairing;
pub mod paths;
pub mod phone_link;
#[cfg(all(feature = "desktop", target_os = "linux"))]
pub mod portal;
mod private;
mod process;
pub mod proto;
pub mod recovery;
pub mod remote;
pub mod remote_erase;
pub mod sidecar;
pub mod supervisor;
#[cfg(all(unix, feature = "headless"))]
pub mod terminal_qr;
#[cfg(windows)]
mod windows_job;

/// Write an executable `#!/bin/sh` script for a test, and return once it can be run.
///
/// Tests run in parallel threads: a thread that forks while this file is still open for writing hands the open file
/// to its child, and running the script fails with "Text file busy" until that child has exec'd. So probe it first.
#[cfg(test)]
pub(crate) fn test_script(path: &std::path::Path, body: &str) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::write(
        path,
        format!("#!/bin/sh\n[ -n \"$TEST_SCRIPT_PROBE\" ] && exit 0\n{body}\n"),
    )
    .unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    for _ in 0..200 {
        match std::process::Command::new(path)
            .env("TEST_SCRIPT_PROBE", "1")
            .status()
        {
            Ok(_) => return,
            Err(e) if e.raw_os_error() == Some(libc::ETXTBSY) => {
                std::thread::sleep(std::time::Duration::from_millis(10))
            }
            Err(e) => panic!("cannot run {}: {e}", path.display()),
        }
    }
    panic!("{} stayed busy", path.display());
}
