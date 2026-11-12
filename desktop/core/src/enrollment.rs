//! Enrollment files carry the Signal linked-device password, so a copy is private (mode 0600, as CollieSocket
//! insists), small, and deleted as soon as CollieSocket has read it.
use std::{
    fs::{self, OpenOptions},
    io::{Read, Write},
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

/// CollieSocket rejects files over 8 KiB; so do we, before copying.
pub const MAX_BYTES: u64 = 8192;

/// Copy `src` (typically a path from the file chooser portal) to a new 0600 file in `incoming`.
pub fn stage_copy(src: &Path, incoming: &Path) -> Result<PathBuf, String> {
    fs::create_dir_all(incoming)
        .map_err(|e| format!("cannot create {}: {e}", incoming.display()))?;
    fs::set_permissions(incoming, fs::Permissions::from_mode(0o700)).map_err(|e| e.to_string())?;
    let mut data = Vec::new();
    fs::File::open(src)
        .map_err(|e| format!("cannot open {}: {e}", src.display()))?
        .take(MAX_BYTES + 1)
        .read_to_end(&mut data)
        .map_err(|e| e.to_string())?;
    if data.len() as u64 > MAX_BYTES {
        return Err("the file is too large to be an enrollment".into());
    }
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let dest = incoming.join(format!("enrollment-{}-{nanos}.json", std::process::id()));
    let mut out = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&dest)
        .map_err(|e| e.to_string())?;
    let written = out.write_all(&data).and_then(|_| out.sync_all());
    if let Err(e) = written {
        let _ = fs::remove_file(&dest);
        return Err(e.to_string());
    }
    Ok(dest)
}

/// Run `colliesocket -c <config> enrollment import --file <copy>` and delete the copy, whatever happens.
/// Returns CollieSocket's JSON answer on success, or its message on failure.
pub fn import(
    colliesocket: &Path,
    config: &Path,
    copy: &Path,
    timeout: Duration,
) -> Result<serde_json::Value, String> {
    let result = run_import(colliesocket, config, copy, timeout);
    let _ = fs::remove_file(copy);
    result
}

fn run_import(
    colliesocket: &Path,
    config: &Path,
    copy: &Path,
    timeout: Duration,
) -> Result<serde_json::Value, String> {
    let mut child = Command::new(colliesocket)
        .arg("-c")
        .arg(config)
        .args(["enrollment", "import", "--file"])
        .arg(copy)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("cannot run {}: {e}", colliesocket.display()))?;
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
                return Err("CollieSocket did not finish the import in time".into());
            }
            None => std::thread::sleep(Duration::from_millis(50)),
        }
    };
    let (out, err) = (
        out.join().unwrap_or_default(),
        err.join().unwrap_or_default(),
    );
    // CollieSocket prints a short error code (never the file's content); pass it on as is.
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
}

#[cfg(test)]
mod tests {
    use super::*;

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
        fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
        fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
        p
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
        let v = import(&bin, Path::new("/cfg.toml"), &copy, Duration::from_secs(5)).unwrap();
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
        let e = import(&bin, Path::new("/cfg.toml"), &copy, Duration::from_secs(5)).unwrap_err();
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
        .is_err());
        assert!(!copy.exists());
    }
}
