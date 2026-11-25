//! Pack's local control for CollieSocket's single-use pairing contract.
use crate::{paths::Dirs, remote::EndpointPolicy};
use base64::{engine::general_purpose::STANDARD as BASE64, Engine};
use qrcodegen::{QrCode, QrCodeEcc};
use serde_json::{json, Value};
use std::{
    io::{Read, Write},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    process::{Command, Stdio},
    thread,
};

pub const MAX_REQUEST_BYTES: usize = 11_264;
pub const MAX_REQUEST_BASE64_BYTES: usize = MAX_REQUEST_BYTES.div_ceil(3) * 4;

pub fn decode_request_base64(encoded: &str) -> Result<Vec<u8>, String> {
    if encoded.len() > MAX_REQUEST_BASE64_BYTES {
        return Err("sealed pairing request exceeds 11264 bytes".to_string());
    }
    let bytes = BASE64
        .decode(encoded)
        .map_err(|_| "invalid sealed pairing request".to_string())?;
    if bytes.len() > MAX_REQUEST_BYTES {
        return Err("sealed pairing request exceeds 11264 bytes".into());
    }
    Ok(bytes)
}

pub fn encode_request(bytes: &[u8]) -> String {
    BASE64.encode(bytes)
}

pub fn read_request_file(path: &std::path::Path) -> Result<Vec<u8>, String> {
    let mut file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK)
        .open(path)
        .map_err(|_| "cannot securely open sealed pairing request".to_string())?;
    let metadata = file
        .metadata()
        .map_err(|_| "cannot read sealed pairing request metadata")?;
    if !metadata.is_file()
        || metadata.uid() != unsafe { libc::geteuid() }
        || metadata.nlink() != 1
        || metadata.mode() & 0o7777 != 0o600
    {
        return Err("sealed pairing request must be a mode-0600 regular file owned by this user with one hard link".into());
    }
    read_bounded(&mut file)
}

pub fn read_request_stdin() -> Result<Vec<u8>, String> {
    read_request_stdin_from(&mut std::io::stdin().lock())
}

pub fn read_request_stdin_from(reader: &mut impl Read) -> Result<Vec<u8>, String> {
    read_bounded(reader)
}

fn read_bounded(reader: &mut impl Read) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    reader
        .take((MAX_REQUEST_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|_| "cannot read sealed pairing request".to_string())?;
    if bytes.len() > MAX_REQUEST_BYTES {
        return Err("sealed pairing request exceeds 11264 bytes".into());
    }
    Ok(bytes)
}

fn command(
    colliesocket: &std::path::Path,
    config: &std::path::Path,
    env: &[(String, String)],
    args: &[String],
    input: Option<&[u8]>,
) -> Result<Vec<u8>, String> {
    if input.is_some_and(|input| input.len() > MAX_REQUEST_BYTES) {
        return Err("sealed pairing request exceeds 11264 bytes".into());
    }
    let mut child = Command::new(colliesocket)
        .arg("-c")
        .arg(config)
        .args(args)
        .envs(env.iter().cloned())
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        // Pairing requests and CLI diagnostics can contain user supplied values. Never put them in Pack logs/UI.
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| {
            "CollieSocket pairing is unavailable; update the sidecar to a pairing v1 build"
                .to_string()
        })?;
    let stdout = child.stdout.take().expect("piped stdout");
    let reader = thread::spawn(move || {
        use std::io::Read;
        let mut bytes = Vec::new();
        stdout.take(4097).read_to_end(&mut bytes).map(|_| bytes)
    });
    if let Some(input) = input {
        let mut stdin = child.stdin.take().expect("piped stdin");
        if stdin.write_all(input).is_err() {
            drop(stdin);
            let _ = child.kill();
            let _ = child.wait();
            let _ = reader.join();
            return Err("CollieSocket rejected the pairing request".into());
        }
    }
    let status = child
        .wait()
        .map_err(|_| "CollieSocket pairing failed".to_string())?;
    let bytes = reader
        .join()
        .map_err(|_| "CollieSocket pairing failed".to_string())?
        .map_err(|_| "CollieSocket pairing failed".to_string())?;
    if !status.success() {
        return Err("CollieSocket pairing failed or is unsupported by this sidecar".into());
    }
    if bytes.len() > 4096 {
        return Err("CollieSocket returned an oversized pairing response".into());
    }
    Ok(bytes)
}

fn run_json(
    colliesocket: &std::path::Path,
    config: &std::path::Path,
    env: &[(String, String)],
    args: &[String],
    input: Option<&[u8]>,
) -> Result<Value, String> {
    let bytes = command(colliesocket, config, env, args, input)?;
    serde_json::from_slice(&bytes)
        .map_err(|_| "CollieSocket returned an invalid pairing response".into())
}

fn offer_path(offer: &str) -> Result<(i32, String), String> {
    let qr = QrCode::encode_text(offer, QrCodeEcc::Medium)
        .map_err(|_| "pairing offer is too large for a QR code")?;
    let mut path = String::new();
    for y in 0..qr.size() {
        for x in 0..qr.size() {
            if qr.get_module(x, y) {
                path.push_str(&format!("M{x} {y}h1v1h-1z"));
            }
        }
    }
    Ok((qr.size(), path))
}

pub fn create(
    dirs: &Dirs,
    colliesocket: &std::path::Path,
    env: &[(String, String)],
    host_label: &str,
    ttl_seconds: u16,
    provider_origin: Option<&str>,
) -> Result<Value, String> {
    let mut args = vec![
        "pairing".into(),
        "create".into(),
        "--host-label".into(),
        host_label.into(),
        "--ttl-seconds".into(),
        ttl_seconds.to_string(),
    ];
    if let Some(origin) = provider_origin {
        args.extend(["--provider-origin".into(), origin.into()]);
    }
    let bytes = command(colliesocket, &dirs.colliesocket_config(), env, &args, None)?;
    let raw = std::str::from_utf8(&bytes)
        .map_err(|_| "CollieSocket returned an invalid pairing offer")?;
    let offer = raw.trim_end_matches(['\r', '\n']);
    if offer.len() > 1024 {
        return Err("CollieSocket returned an oversized pairing offer".into());
    }
    let value: Value = serde_json::from_str(offer)
        .map_err(|_| "CollieSocket returned an invalid pairing offer")?;
    let (size, path) = offer_path(offer)?;
    Ok(json!({"offer_json": offer, "size": size, "path": path, "offer": value}))
}

pub fn status(
    dirs: &Dirs,
    colliesocket: &std::path::Path,
    env: &[(String, String)],
    id: &str,
) -> Result<Value, String> {
    run_json(
        colliesocket,
        &dirs.colliesocket_config(),
        env,
        &["pairing".into(), "status".into(), id.into()],
        None,
    )
}

pub fn cancel(
    dirs: &Dirs,
    colliesocket: &std::path::Path,
    env: &[(String, String)],
    id: &str,
) -> Result<Value, String> {
    run_json(
        colliesocket,
        &dirs.colliesocket_config(),
        env,
        &["pairing".into(), "cancel".into(), id.into()],
        None,
    )
}

pub fn submit(
    dirs: &Dirs,
    colliesocket: &std::path::Path,
    env: &[(String, String)],
    bytes: &[u8],
) -> Result<String, String> {
    if bytes.len() > MAX_REQUEST_BYTES {
        return Err("sealed pairing request exceeds 11264 bytes".into());
    }
    let result = command(
        colliesocket,
        &dirs.colliesocket_config(),
        env,
        &["pairing".into(), "submit".into(), "--stdin".into()],
        Some(bytes),
    )?;
    let raw = std::str::from_utf8(&result)
        .map_err(|_| "CollieSocket returned an invalid pairing receipt")?
        .trim_end_matches(['\r', '\n'])
        .to_owned();
    let _: Value = serde_json::from_str(&raw)
        .map_err(|_| "CollieSocket returned an invalid pairing receipt")?;
    Ok(raw)
}

pub fn provider_origin(policy: EndpointPolicy, origin: Option<&str>) -> Option<String> {
    if policy == EndpointPolicy::SelfHostedOnly {
        origin.map(str::to_owned)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs,
        os::unix::{ffi::OsStrExt, fs::PermissionsExt},
    };

    #[test]
    fn sealed_input_is_bounded_and_preserved_byte_for_byte() {
        let bytes = b"{\"ciphertext\":\"YQ\"}";
        assert_eq!(
            decode_request_base64(&encode_request(bytes)).unwrap(),
            bytes
        );
        assert!(decode_request_base64(&encode_request(&vec![0; MAX_REQUEST_BYTES + 1])).is_err());
        assert!(decode_request_base64(&"A".repeat(MAX_REQUEST_BASE64_BYTES + 1)).is_err());
        assert!(read_bounded(&mut std::io::Cursor::new(vec![0; MAX_REQUEST_BYTES + 1])).is_err());
        assert_eq!(
            read_bounded(&mut std::io::Cursor::new(bytes)).unwrap(),
            bytes
        );
    }

    #[test]
    fn file_input_requires_private_owned_regular_file_without_links() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("request.json");
        fs::write(&path, b"{}\n").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(read_request_file(&path).unwrap(), b"{}\n");
        fs::set_permissions(&path, fs::Permissions::from_mode(0o4600)).unwrap();
        assert!(read_request_file(&path).is_err());
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        let link = dir.path().join("symlink.json");
        std::os::unix::fs::symlink(&path, &link).unwrap();
        assert!(read_request_file(&link).is_err());
        let fifo = dir.path().join("request.fifo");
        let fifo_path = std::ffi::CString::new(fifo.as_os_str().as_bytes()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(fifo_path.as_ptr(), 0o600) }, 0);
        assert!(read_request_file(&fifo).is_err());
        fs::hard_link(&path, dir.path().join("hardlink.json")).unwrap();
        assert!(read_request_file(&path).is_err());
    }

    #[test]
    fn only_self_hosted_policy_advertises_the_provider_origin() {
        let origin = "https://push.example.org";
        assert_eq!(
            provider_origin(EndpointPolicy::SelfHostedOnly, Some(origin)).as_deref(),
            Some(origin)
        );
        assert_eq!(
            provider_origin(EndpointPolicy::AllowExternal, Some(origin)),
            None
        );
        assert_eq!(provider_origin(EndpointPolicy::SelfHostedOnly, None), None);
    }

    #[test]
    fn submit_sends_only_exact_stdin_and_discards_sidecar_diagnostics() {
        let dir = tempfile::tempdir().unwrap();
        let binary = dir.path().join("colliesocket");
        let capture = dir.path().join("stdin.bin");
        crate::test_script(
            &binary,
            &format!(
                "cat > \"$PAIR_CAPTURE\"\nprintf '{{\"pairing_version\":1}}'\nprintf 'PRIVATE-DIAGNOSTIC' >&2"
            ),
        );
        let secret_request = b"{\"ciphertext\":\"synthetic-sealed-bytes\"}";
        let receipt = submit(
            &Dirs::new(dir.path().join("data"), dir.path().join("runtime")),
            &binary,
            &[("PAIR_CAPTURE".into(), capture.display().to_string())],
            secret_request,
        )
        .unwrap();
        assert_eq!(fs::read(capture).unwrap(), secret_request);
        assert_eq!(receipt, "{\"pairing_version\":1}");
        assert!(!receipt.contains("PRIVATE-DIAGNOSTIC"));
    }
}
