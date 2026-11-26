//! Pack's local control for CollieSocket's single-use pairing contract.
use crate::{enrollment::Device, paths::Dirs, remote::EndpointPolicy};
use base64::{engine::general_purpose::STANDARD as BASE64, Engine};
use qrcodegen::{QrCode, QrCodeEcc};
use serde_json::{json, Value};
use std::{
    io::{Read, Write},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

pub const MAX_REQUEST_BYTES: usize = 11_264;
pub const MAX_REQUEST_BASE64_BYTES: usize = MAX_REQUEST_BYTES.div_ceil(3) * 4;

pub fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or_default()
}

pub fn default_host_label() -> String {
    std::fs::read_to_string("/proc/sys/kernel/hostname")
        .ok()
        .and_then(|hostname| {
            let label = hostname.trim();
            let bytes = label.as_bytes();
            (!bytes.is_empty()
                && bytes.len() <= 64
                && bytes[0].is_ascii_alphanumeric()
                && bytes[bytes.len() - 1].is_ascii_alphanumeric()
                && bytes
                    .iter()
                    .all(|b| b.is_ascii_alphanumeric() || b" ._:-".contains(b)))
            .then(|| label.to_owned())
        })
        .unwrap_or_else(|| "This Collie Pack".into())
}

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
        // Keep stderr limited to the pairing command's structured error.
        .env("RUST_LOG", "off")
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|_| {
            "CollieSocket pairing is unavailable; update the sidecar to a pairing v1 build"
                .to_string()
        })?;
    fn read_output(stream: impl Read + Send + 'static, limit: u64) -> thread::JoinHandle<Vec<u8>> {
        thread::spawn(move || {
            let mut bytes = Vec::new();
            let _ = stream.take(limit).read_to_end(&mut bytes);
            bytes
        })
    }
    let out = read_output(child.stdout.take().expect("piped stdout"), 4097);
    let err = read_output(child.stderr.take().expect("piped stderr"), 257);
    let writer = input.map(|input| {
        let input = input.to_vec();
        let mut stdin = child.stdin.take().expect("piped stdin");
        thread::spawn(move || stdin.write_all(&input))
    });
    let deadline = Instant::now() + Duration::from_secs(if input.is_some() { 30 } else { 5 });
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(20)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(if input.is_some() {
                    "Pairing outcome unknown. Check session status and Devices before submitting again."
                } else {
                    "CollieSocket pairing did not finish"
                }
                .into());
            }
        }
    };
    if !status.success() {
        // Forward only fixed codes from the pinned response schema. Never echo diagnostics.
        let diagnostic = err.join().unwrap_or_default();
        return Err(pairing_error(&diagnostic).into());
    }
    if writer.is_some_and(|writer| !matches!(writer.join(), Ok(Ok(())))) {
        return Err("CollieSocket did not read the complete sealed request".into());
    }
    let bytes = out.join().map_err(|_| "CollieSocket pairing failed")?;
    if bytes.len() > 4096 {
        return Err("CollieSocket returned an oversized pairing response".into());
    }
    Ok(bytes)
}

fn pairing_error(diagnostic: &[u8]) -> &str {
    const FALLBACK: &str = "CollieSocket pairing failed or is unsupported by this sidecar";
    let Ok(value) = serde_json::from_slice::<Value>(diagnostic) else {
        return FALLBACK;
    };
    match value
        .as_object()
        .filter(|fields| fields.len() == 1)
        .and_then(|fields| fields.get("error"))
        .and_then(Value::as_str)
    {
        Some("invalid_offer") => "invalid_offer",
        Some("invalid_request") => "invalid_request",
        Some("invalid_envelope") => "invalid_envelope",
        Some("unsupported_intent") => "unsupported_intent",
        Some("invalid_session") => "invalid_session",
        Some("session_expired") => "session_expired",
        Some("session_consumed") => "session_consumed",
        Some("invalid_json") => "invalid_json",
        Some("input_too_large") => "input_too_large",
        Some("invalid_enrollment") => "invalid_enrollment",
        Some("invalid_endpoint") => "invalid_endpoint",
        Some("unsupported_version") => "unsupported_version",
        Some("capability_required") => "capability_required",
        Some("encryption_required") => "encryption_required",
        Some("invalid_key") => "invalid_key",
        Some("idempotency_conflict") => "idempotency_conflict",
        Some("epoch_conflict") => "epoch_conflict",
        Some("capacity_exceeded") => "capacity_exceeded",
        Some("queue_full") => "queue_full",
        Some("state_unavailable") => "state_unavailable",
        _ => FALLBACK,
    }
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

/// Return the exact offer bytes or the one-scan wrapper, with QR metadata for that payload.
pub fn transport_offer(detail: &Value, submit_url: Option<&str>) -> Result<Value, String> {
    let offer = detail
        .get("offer_json")
        .and_then(Value::as_str)
        .ok_or("pairing offer missing")?;
    let bridge_device_id = detail["bridge_device_id"].as_u64();
    let payload = if submit_url.is_some() || bridge_device_id.is_some() {
        let mut wrapper = String::from("{\"collie_pairing_transport\":1");
        if let Some(url) = submit_url {
            let url = serde_json::to_string(url).map_err(|_| "invalid pairing URL")?;
            wrapper.push_str(&format!(",\"submit_url\":{url}"));
        }
        if let Some(id) = bridge_device_id {
            wrapper.push_str(&format!(",\"bridge_device_id\":{id}"));
        }
        format!("{wrapper},\"offer\":{offer}}}")
    } else {
        offer.to_owned()
    };
    let (size, path) = offer_path(&payload)?;
    let mut result = detail.clone();
    result["payload_json"] = Value::String(payload);
    result["size"] = json!(size);
    result["path"] = json!(path);
    Ok(result)
}

pub fn create(
    dirs: &Dirs,
    colliesocket: &std::path::Path,
    env: &[(String, String)],
    host_label: &str,
    ttl_seconds: u16,
    provider_origin: Option<&str>,
    receiver_account: Option<&str>,
) -> Result<Value, String> {
    let mut args = vec![
        "pairing".into(),
        "create".into(),
        "--host-label".into(),
        host_label.into(),
        "--ttl-seconds".into(),
        ttl_seconds.to_string(),
    ];
    if let Some(account) = receiver_account {
        args.extend([
            "--intent".into(),
            "add_receiver".into(),
            "--account-id".into(),
            account.into(),
        ]);
    }
    let mut create_env = env.to_vec();
    if let Some(origin) = provider_origin {
        args.extend(["--provider-origin".into(), origin.into()]);
    } else {
        // Suppress the sidecar's implicit single-origin offer for this command only.
        // Submission still applies the service's configured endpoint policy.
        create_env.push(("MOLLY_ALLOWED_ENDPOINTS".into(), "[\"*\"]".into()));
    }
    let bytes = command(
        colliesocket,
        &dirs.colliesocket_config(),
        &create_env,
        &args,
        None,
    )?;
    let raw = std::str::from_utf8(&bytes)
        .map_err(|_| "CollieSocket returned an invalid pairing offer")?;
    let offer = raw.trim_end_matches(['\r', '\n']);
    if offer.len() > 1024 {
        return Err("CollieSocket returned an oversized pairing offer".into());
    }
    let value: Value = serde_json::from_str(offer)
        .map_err(|_| "CollieSocket returned an invalid pairing offer")?;
    Ok(json!({"offer_json": offer, "offer": value}))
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

pub(crate) fn imported_device<'a>(before: &[Device], after: &'a [Device]) -> Option<&'a Device> {
    let mut changed = after.iter().filter(|device| {
        device.active == Some(true)
            && matches!(device.mode.as_str(), "encrypted_v3" | "encrypted_v4")
            && !before.contains(device)
    });
    let device = changed.next()?;
    changed.next().is_none().then_some(device)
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
    fn transport_wrapper_embeds_the_exact_offer_and_qr_matches_payload() {
        let exact = r#"{"pairing_version":1,"session_id":"00000000-0000-4000-8000-000000000000"}"#;
        let detail = json!({"offer_json":exact,"offer":{"session_id":"00000000-0000-4000-8000-000000000000"}});
        let wrapped =
            transport_offer(&detail, Some("http://192.168.1.42:4567/pairing/v1/submit")).unwrap();
        let payload = wrapped["payload_json"].as_str().unwrap();
        assert!(payload.ends_with(&format!(",\"offer\":{exact}}}")));
        let parsed: Value = serde_json::from_str(payload).unwrap();
        assert_eq!(parsed["collie_pairing_transport"], 1);
        assert_eq!(parsed["offer"]["session_id"], detail["offer"]["session_id"]);
        let (size, path) = offer_path(payload).unwrap();
        assert_eq!(wrapped["size"], size);
        assert_eq!(wrapped["path"], path);
        let offline = transport_offer(&detail, None).unwrap();
        assert_eq!(offline["payload_json"], exact);
        let mut linked = detail;
        linked["bridge_device_id"] = json!(2);
        let url = "http://192.168.1.42:4567/pairing/v1/submit";
        assert_eq!(
            transport_offer(&linked, Some(url)).unwrap()["payload_json"],
            format!("{{\"collie_pairing_transport\":1,\"submit_url\":\"{url}\",\"bridge_device_id\":2,\"offer\":{exact}}}")
        );
        assert_eq!(
            transport_offer(&linked, None).unwrap()["payload_json"],
            format!("{{\"collie_pairing_transport\":1,\"bridge_device_id\":2,\"offer\":{exact}}}")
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
    fn verification_requires_a_unique_changed_v3_enrollment() {
        let existing = Device {
            mode: "encrypted_v3".into(),
            active: Some(true),
            endpoint_origin: Some("https://existing.example".into()),
            ..Device::unverified()
        };
        let imported = Device {
            endpoint_origin: Some("https://new.example".into()),
            ..existing.clone()
        };
        let other = Device {
            device_id: Some(8),
            ..imported.clone()
        };
        let before = std::slice::from_ref(&existing);
        assert_eq!(imported_device(before, before), None);
        assert_eq!(
            imported_device(before, &[existing.clone(), imported.clone()]),
            Some(&imported)
        );
        assert_eq!(imported_device(before, &[imported, other]), None);
    }

    #[test]
    fn submit_sends_only_exact_stdin_and_discards_sidecar_diagnostics() {
        let dir = tempfile::tempdir().unwrap();
        let binary = dir.path().join("colliesocket");
        let capture = dir.path().join("stdin.bin");
        crate::test_script(
            &binary,
            r#"test "$RUST_LOG" = off || exit 1
cat > "$PAIR_CAPTURE"
printf '{"pairing_version":1}'
printf 'PRIVATE-DIAGNOSTIC' >&2"#,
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

    #[test]
    fn pairing_errors_expose_only_fixed_contract_codes() {
        assert_eq!(
            pairing_error(br#"{"error":"session_consumed"}"#),
            "session_consumed"
        );
        for diagnostic in [
            br#"{"error":"PRIVATE-DIAGNOSTIC"}"#.as_slice(),
            br#"{"error":"invalid_session","detail":"PRIVATE-DIAGNOSTIC"}"#,
            b"PRIVATE-DIAGNOSTIC",
        ] {
            assert!(!pairing_error(diagnostic).contains("PRIVATE-DIAGNOSTIC"));
        }
    }
}
