//! Enrollment files carry the Signal linked-device password, so a copy is private (mode 0600, as CollieSocket
//! insists), small, and deleted as soon as CollieSocket has read it.
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

/// CollieSocket rejects files over 8 KiB; so do we, before copying.
pub const MAX_BYTES: u64 = 8192;

/// The sender's public enrollment metadata. Endpoint topics and key material never enter Pack's status.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct Device {
    pub account_id: Option<String>,
    pub device_id: Option<u32>,
    pub receiver_id: Option<String>,
    pub label: Option<String>,
    pub mode: String,
    pub enrollment_version: Option<u32>,
    pub selected_event_version: Option<u32>,
    pub has_control_key: Option<bool>,
    pub subscription_epoch: Option<u64>,
    pub instance: Option<String>,
    pub endpoint_origin: Option<String>,
    pub active: Option<bool>,
    pub state: Option<String>,
    pub is_primary: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capabilities: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub product: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub installation_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enrollment_generation: Option<u64>,
}

impl Device {
    pub fn unverified() -> Self {
        Self {
            account_id: None,
            device_id: None,
            receiver_id: None,
            label: None,
            mode: "unverified".into(),
            enrollment_version: None,
            selected_event_version: None,
            has_control_key: None,
            subscription_epoch: None,
            instance: None,
            endpoint_origin: None,
            active: None,
            state: None,
            is_primary: None,
            capabilities: None,
            product: None,
            installation_id: None,
            enrollment_generation: None,
        }
    }
}

pub fn status(colliesocket: &Path, config: &Path, env: &[(String, String)]) -> Option<Vec<Device>> {
    #[derive(Deserialize)]
    struct Status {
        enrollments: Vec<Device>,
    }
    let (status, out, _) = run_cli(
        crate::process::colliesocket_command(colliesocket)
            .arg("-c")
            .arg(config)
            .args(["enrollment", "status"])
            .envs(env.iter().cloned()),
        Duration::from_secs(1),
    )
    .ok()?;
    if !status.success() {
        return None;
    }
    let mut result: Status = serde_json::from_str(&out).ok()?;
    let legacy_accounts: std::collections::HashSet<_> = result
        .enrollments
        .iter()
        .filter(|device| device.receiver_id.is_none() && device.mode != "encrypted_v4")
        .filter_map(|device| device.account_id.clone())
        .collect();
    for device in &mut result.enrollments {
        if device.state.is_none() && device.active == Some(true) {
            device.state = Some("active".into());
        }
        if device.is_primary.is_none()
            && device
                .account_id
                .as_ref()
                .is_some_and(|account| legacy_accounts.contains(account))
        {
            device.is_primary = Some(device.receiver_id.is_none());
        }
        device.endpoint_origin = device.endpoint_origin.as_deref().and_then(|s| {
            let url = url::Url::parse(s).ok()?;
            (matches!(url.scheme(), "http" | "https")
                && url.username().is_empty()
                && url.password().is_none()
                && url.path() == "/"
                && url.query().is_none()
                && url.fragment().is_none())
            .then(|| url.origin().ascii_serialization())
        });
    }
    Some(result.enrollments)
}

/// A bridge can appear in several receiver rows. Count distinct accounts.
pub(crate) fn select_bridge<'a>(
    devices: &'a [Device],
    account: Option<&str>,
) -> Result<(&'a str, u32), String> {
    let mut bridges = devices.iter().filter_map(|device| {
        let (id, bridge) = (device.account_id.as_deref()?, device.device_id?);
        ((2..=i32::MAX as u32).contains(&bridge)
            && device.active == Some(true)
            && matches!(
                device.mode.as_str(),
                "encrypted_v1" | "encrypted_v2" | "encrypted_v3" | "encrypted_v4" | "molly_primary"
            )
            && account.is_none_or(|account| account == id))
        .then_some((id, bridge))
    });
    let selected = bridges
        .next()
        .ok_or("CollieSocket could not find a paired account. Check Accounts & devices.")?;
    if bridges.any(|bridge| bridge != selected) {
        return Err("Choose an account to add a linked device".into());
    }
    Ok(selected)
}

pub(crate) fn revoke(
    colliesocket: &Path,
    config: &Path,
    env: &[(String, String)],
    account: &str,
    receiver: &str,
) -> Result<serde_json::Value, String> {
    let (status, out, _) = run_cli(
        crate::process::colliesocket_command(colliesocket)
            .arg("-c")
            .arg(config)
            .args([
                "enrollment",
                "revoke",
                "--account-id",
                account,
                "--receiver-id",
                receiver,
            ])
            .envs(env.iter().cloned()),
        Duration::from_secs(5),
    )?;
    if !status.success() {
        return Err("CollieSocket could not revoke the receiver. Check the account and receiver IDs and sidecar version.".into());
    }
    #[derive(Deserialize)]
    struct Receipt {
        revoked: bool,
    }
    let receipt: Receipt = serde_json::from_str(&out)
        .map_err(|_| "CollieSocket returned an invalid revocation receipt")?;
    Ok(serde_json::json!({"revoked": receipt.revoked}))
}

/// Copy `src` (typically a path from the file chooser portal) to a new 0600 file in `incoming`.
pub fn stage_copy(src: &Path, incoming: &Path) -> Result<PathBuf, String> {
    let mut data = Vec::new();
    fs::File::open(src)
        .map_err(|e| format!("cannot open {}: {e}", src.display()))?
        .take(MAX_BYTES + 1)
        .read_to_end(&mut data)
        .map_err(|e| e.to_string())?;
    if data.len() as u64 > MAX_BYTES {
        return Err("the file is too large to be an enrollment".into());
    }
    stage_bytes(&data, incoming)
}

/// Stage bytes received through an authenticated local transport using the same private-copy rules as a file import.
pub fn stage_bytes(data: &[u8], incoming: &Path) -> Result<PathBuf, String> {
    if data.len() as u64 > MAX_BYTES {
        return Err("the file is too large to be an enrollment".into());
    }
    crate::private::directory(incoming)
        .map_err(|e| format!("cannot create {}: {e}", incoming.display()))?;
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let dest = incoming.join(format!("enrollment-{}-{nanos}.json", std::process::id()));
    let mut out = crate::private::file_options()
        .create_new(true)
        .open(&dest)
        .map_err(|e| e.to_string())?;
    let written = out.write_all(data).and_then(|_| out.sync_all());
    if let Err(e) = written {
        let _ = fs::remove_file(&dest);
        return Err(e.to_string());
    }
    Ok(dest)
}

/// What the window shows after the import button: kept apart so a success is never read as "nothing chosen",
/// and a staged copy that could not be deleted is reported without turning an accepted import into a failure.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum ImportOutcome {
    Cancelled,
    Imported {
        cleanup_warning: Option<String>,
    },
    Failed {
        error: String,
        cleanup_warning: Option<String>,
    },
}

/// Delete a staged copy. `Some(message)` when it is still there afterwards.
pub fn remove_copy(copy: &Path) -> Option<String> {
    match fs::remove_file(copy) {
        Ok(()) => None,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => Some(format!(
            "the private staged copy {} could not be deleted ({e}); Pack tries again when it next starts",
            copy.display()
        )),
    }
}

/// Run `colliesocket -c <config> enrollment import --file <copy>` and delete the copy, whatever happens.
/// Returns CollieSocket's JSON answer on success or its message on failure, and separately whether the copy remains.
pub fn import(
    colliesocket: &Path,
    config: &Path,
    copy: &Path,
    timeout: Duration,
) -> (Result<serde_json::Value, String>, Option<String>) {
    import_with_env(colliesocket, config, copy, timeout, &[])
}

pub(crate) fn import_with_env(
    colliesocket: &Path,
    config: &Path,
    copy: &Path,
    timeout: Duration,
    env: &[(String, String)],
) -> (Result<serde_json::Value, String>, Option<String>) {
    let result = run_cli(
        crate::process::colliesocket_command(colliesocket)
            .arg("-c")
            .arg(config)
            .args(["enrollment", "import", "--file"])
            .arg(copy)
            .envs(env.iter().cloned()),
        timeout,
    )
    .and_then(|(status, out, err)| {
        // CollieSocket prints a short error code (never the file's content).
        if status.success() {
            serde_json::from_str(out.trim())
                .or_else(|_| Ok(serde_json::Value::String(out.trim().to_string())))
        } else {
            let msg = format!("{} {}", out.trim(), err.trim()).trim().to_string();
            Err(if msg.is_empty() {
                format!("import failed ({status})")
            } else {
                msg
            })
        }
    });
    (result, remove_copy(copy))
}

fn run_cli(
    command: &mut Command,
    timeout: Duration,
) -> Result<(std::process::ExitStatus, String, String), String> {
    run_with_input(command, timeout, None)
}

pub(crate) fn run_with_input(
    command: &mut Command,
    timeout: Duration,
    input: Option<&[u8]>,
) -> Result<(std::process::ExitStatus, String, String), String> {
    let mut child = command
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("cannot run CollieSocket: {e}"))?;
    if let Some(bytes) = input {
        if child.stdin.take().unwrap().write_all(bytes).is_err() {
            let _ = child.kill();
            let _ = child.wait();
            return Err("CollieSocket did not accept the private input.".into());
        }
    }
    let mut stdout = child.stdout.take().unwrap();
    let mut stderr = child.stderr.take().unwrap();
    let out = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = stdout.read_to_string(&mut s);
        s
    });
    let err = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = stderr.read_to_string(&mut s);
        s
    });
    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait().map_err(|e| e.to_string())? {
            Some(s) => break s,
            None if Instant::now() > deadline => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("CollieSocket did not finish in time".into());
            }
            None => std::thread::sleep(Duration::from_millis(50)),
        }
    };
    let (out, err) = (
        out.join().unwrap_or_default(),
        err.join().unwrap_or_default(),
    );
    Ok((status, out, err))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn copy_is_private_and_bounded() {
        let d = tempfile::tempdir().unwrap();
        let src = d.path().join("e.json");
        fs::write(&src, b"{\"a\":1}").unwrap(); // default mode (not 0600) on purpose
        fs::set_permissions(&src, fs::Permissions::from_mode(0o644)).unwrap();
        let copy = stage_copy(&src, &d.path().join("in")).unwrap();
        assert_eq!(
            fs::metadata(&copy).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(
            fs::metadata(d.path().join("in"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o700
        );
        assert_eq!(fs::read(&copy).unwrap(), b"{\"a\":1}");
        fs::write(&src, vec![b' '; 9000]).unwrap();
        assert!(stage_copy(&src, &d.path().join("in")).is_err());
        assert_eq!(
            fs::read_dir(d.path().join("in")).unwrap().count(),
            1,
            "no partial copy left"
        );
    }

    fn fake(dir: &Path, body: &str) -> PathBuf {
        let p = dir.join("fake-colliesocket");
        crate::test_script(&p, body);
        p
    }

    #[test]
    fn bridge_selection_counts_accounts_instead_of_receivers() {
        let primary = Device {
            account_id: Some("first".into()),
            device_id: Some(2),
            mode: "encrypted_v3".into(),
            active: Some(true),
            ..Device::unverified()
        };
        let linked = Device {
            receiver_id: Some("linked".into()),
            mode: "encrypted_v4".into(),
            ..primary.clone()
        };
        let other = Device {
            account_id: Some("second".into()),
            device_id: Some(3),
            ..primary.clone()
        };
        let revoked = Device {
            active: Some(false),
            state: Some("revoked".into()),
            ..other.clone()
        };
        let unsupported_bridge_id = Device {
            device_id: Some(i32::MAX as u32 + 1),
            ..other.clone()
        };
        let mut devices = vec![primary, linked, revoked, unsupported_bridge_id];
        assert_eq!(select_bridge(&devices, None).unwrap(), ("first", 2));
        assert!(select_bridge(&devices, Some("second")).is_err());
        devices.push(other);
        assert!(select_bridge(&devices, None).is_err());
        assert_eq!(
            select_bridge(&devices, Some("second")).unwrap(),
            ("second", 3)
        );
    }

    #[test]
    fn import_passes_the_cli_arguments_and_deletes_the_copy() {
        let d = tempfile::tempdir().unwrap();
        let src = d.path().join("e.json");
        fs::write(&src, b"{}").unwrap();
        let copy = stage_copy(&src, &d.path().join("in")).unwrap();
        // The fake checks it was handed a 0600 regular file and echoes its arguments.
        let bin = fake(
            d.path(),
            "[ \"$(stat -c %a \"$6\")\" = 600 ] || exit 3\nprintf '{\"args\":\"%s\"}' \"$*\"",
        );
        let (v, left) = import(&bin, Path::new("/cfg.toml"), &copy, Duration::from_secs(5));
        let v = v.unwrap();
        assert_eq!(left, None);
        assert!(v["args"]
            .as_str()
            .unwrap()
            .starts_with("-c /cfg.toml enrollment import --file "));
        assert!(!copy.exists(), "copy must be deleted");
    }

    #[test]
    fn failed_import_reports_and_still_deletes_the_copy() {
        let d = tempfile::tempdir().unwrap();
        let src = d.path().join("e.json");
        fs::write(&src, b"{}").unwrap();
        let copy = stage_copy(&src, &d.path().join("in")).unwrap();
        let bin = fake(
            d.path(),
            "echo '{\"error\":\"invalid_enrollment\"}'; exit 1",
        );
        let (e, left) = import(&bin, Path::new("/cfg.toml"), &copy, Duration::from_secs(5));
        let e = e.unwrap_err();
        assert_eq!(left, None);
        assert!(e.contains("invalid_enrollment"));
        assert!(!copy.exists());
        // and when the program cannot even start
        let copy = stage_copy(&src, &d.path().join("in")).unwrap();
        assert!(import(
            &d.path().join("missing"),
            Path::new("/c"),
            &copy,
            Duration::from_secs(1)
        )
        .0
        .is_err());
        assert!(!copy.exists());
    }

    /// The staged copy's directory is made read-only so the copy cannot be deleted.
    fn undeletable(d: &Path) -> (PathBuf, PathBuf, PathBuf) {
        let src = d.join("e.json");
        fs::write(&src, b"{}").unwrap();
        let incoming = d.join("in");
        let copy = stage_copy(&src, &incoming).unwrap();
        fs::set_permissions(&incoming, fs::Permissions::from_mode(0o500)).unwrap();
        (src, incoming, copy)
    }

    #[test]
    fn undeleted_copy_is_reported_without_changing_the_import_result() {
        if unsafe { libc::geteuid() } == 0 {
            return; // root ignores directory permissions
        }
        let d = tempfile::tempdir().unwrap();
        let (src, incoming, copy) = undeletable(d.path());
        let ok = fake(d.path(), "echo '{\"imported\":true}'");
        let (r, left) = import(&ok, Path::new("/c"), &copy, Duration::from_secs(5));
        assert_eq!(
            r.unwrap()["imported"],
            true,
            "accepted import stays accepted"
        );
        assert!(left.unwrap().contains("could not be deleted"));
        assert!(copy.exists());

        let bad = fake(
            d.path(),
            "echo '{\"error\":\"invalid_enrollment\"}'; exit 1",
        );
        let (r, left) = import(&bad, Path::new("/c"), &copy, Duration::from_secs(5));
        assert!(r.unwrap_err().contains("invalid_enrollment"));
        assert!(left.is_some());

        // The original is untouched and can be staged again once the directory is writable.
        fs::set_permissions(&incoming, fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(fs::read(&src).unwrap(), b"{}");
        let again = stage_copy(&src, &incoming).unwrap();
        assert_eq!(remove_copy(&again), None);
        assert_eq!(remove_copy(&again), None, "already gone is not a warning");
    }

    #[test]
    fn outcomes_serialize_distinctly() {
        let j = |o: &ImportOutcome| serde_json::to_value(o).unwrap();
        assert_eq!(
            j(&ImportOutcome::Cancelled),
            serde_json::json!({"outcome": "cancelled"})
        );
        assert_eq!(
            j(&ImportOutcome::Imported {
                cleanup_warning: None
            }),
            serde_json::json!({"outcome": "imported", "cleanup_warning": null})
        );
        assert_eq!(
            j(&ImportOutcome::Failed {
                error: "x".into(),
                cleanup_warning: Some("w".into())
            }),
            serde_json::json!({"outcome": "failed", "error": "x", "cleanup_warning": "w"})
        );
    }
}
