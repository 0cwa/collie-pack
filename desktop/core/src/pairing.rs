//! Pack's local control for CollieSocket's single-use pairing contract.
use crate::{enrollment::Device, paths::Dirs, remote::EndpointPolicy};
use base64::{
    engine::general_purpose::{STANDARD as BASE64, URL_SAFE_NO_PAD},
    Engine,
};
use qrcodegen::{QrCode, QrCodeEcc};
use serde_json::{json, Value};
use std::{
    io::{BufRead, Read, Write},
    process::Stdio,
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

#[cfg(windows)]
pub fn read_request_file(path: &std::path::Path) -> Result<Vec<u8>, String> {
    let mut file = collie_windows_private_files::open_file(path, false)
        .map_err(|_| "cannot securely open sealed pairing request".to_owned())?;
    read_bounded(&mut file)
}

#[cfg(unix)]
pub fn read_request_file(path: &std::path::Path) -> Result<Vec<u8>, String> {
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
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
    let mut child = crate::process::colliesocket_command(colliesocket)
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

/// Fixed pairing/v1 and Signal transport codes that Pack may show. Anything else is a diagnostic.
const CONTRACT_CODES: &[&str] = &[
    "invalid_offer",
    "invalid_request",
    "invalid_envelope",
    "unsupported_intent",
    "invalid_session",
    "session_expired",
    "session_consumed",
    "invalid_json",
    "input_too_large",
    "invalid_enrollment",
    "invalid_endpoint",
    "unsupported_version",
    "capability_required",
    "encryption_required",
    "invalid_key",
    "idempotency_conflict",
    "epoch_conflict",
    "capacity_exceeded",
    "queue_full",
    "state_unavailable",
    "not_found",
    "cancelled",
    "signal_unavailable",
    "signal_protocol_error",
    "bridge_unavailable",
];

/// Return the pinned code that equals `code`, so only fixed text leaves this module.
pub fn contract_code(code: &str) -> Option<&'static str> {
    CONTRACT_CODES.iter().copied().find(|known| *known == code)
}

fn pairing_error(diagnostic: &[u8]) -> &'static str {
    const FALLBACK: &str = "CollieSocket pairing failed or is unsupported by this sidecar";
    let Ok(value) = serde_json::from_slice::<Value>(diagnostic) else {
        return FALLBACK;
    };
    value
        .as_object()
        .filter(|fields| fields.len() == 1)
        .and_then(|fields| fields.get("error"))
        .and_then(Value::as_str)
        .and_then(contract_code)
        .unwrap_or(FALLBACK)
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

pub fn offer_path(offer: &str) -> Result<(i32, String), String> {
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

/// The longest JSON line Pack accepts from `pairing listen-signal`.
const MAX_SIGNAL_LINE_BYTES: usize = 16 * 1024;
/// The longest QR payload Pack renders. A transport 2 wrapper adds about 150 bytes to the offer.
const MAX_QR_PAYLOAD_BYTES: usize = 2048;

/// One `offer` event from `pairing listen-signal`, checked against the pinned interface.
#[derive(Debug, Clone, PartialEq)]
pub struct SignalOffer {
    pub session_id: String,
    pub expires_at: i64,
    pub offer_json: String,
    pub offer: Value,
    pub qr_payload: String,
    pub bridge_device_id: Option<u64>,
    pub account_tag: Option<String>,
}

fn is_valid_account_tag(tag: &str) -> bool {
    tag.len() == 22
        && URL_SAFE_NO_PAD
            .decode(tag)
            .is_ok_and(|bytes| bytes.len() == 16 && URL_SAFE_NO_PAD.encode(&bytes) == tag)
}

#[derive(Debug, Clone, PartialEq)]
pub enum SignalEvent {
    Offer(SignalOffer),
    /// A `pair_bridge` request was rejected; the session stays open.
    Rejected {
        session_id: String,
        error: &'static str,
    },
    /// The run's last line. `error` is a pinned code when `ok` is false.
    Result {
        ok: bool,
        session_id: Option<String>,
        error: Option<&'static str>,
    },
}

/// Start CollieSocket's Signal-native pairing listener (pinned host interface version 1).
///
/// Standard input stays piped: dropping the returned child's stdin cancels the session.
/// Standard error carries only logs, so it is discarded.
pub fn listen_signal(
    dirs: &Dirs,
    colliesocket: &std::path::Path,
    env: &[(String, String)],
    host_label: &str,
    ttl_seconds: u16,
    provider_origin: Option<&str>,
    receiver_account: Option<&str>,
) -> Result<std::process::Child, String> {
    let mut args: Vec<String> = vec![
        "pairing".into(),
        "listen-signal".into(),
        "--host-label".into(),
        host_label.into(),
        "--ttl-seconds".into(),
        ttl_seconds.to_string(),
        "--cancel-on-stdin-close".into(),
    ];
    if let Some(account) = receiver_account {
        args.extend([
            "--intent".into(),
            "add_receiver".into(),
            "--account-id".into(),
            account.into(),
        ]);
    }
    if let Some(origin) = provider_origin {
        args.extend(["--provider-origin".into(), origin.into()]);
    }
    // Unlike `pairing create`, this process also submits the request, so it keeps the
    // service's endpoint policy: never widen MOLLY_ALLOWED_ENDPOINTS here.
    crate::process::colliesocket_command(colliesocket)
        .arg("-c")
        .arg(dirs.colliesocket_config())
        .args(args)
        .envs(env.iter().cloned())
        .env("RUST_LOG", "off")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| "CollieSocket Signal pairing is unavailable".to_string())
}

/// Read the next known event. `Ok(None)` means end of output; unknown events are skipped.
pub fn read_signal_event(
    reader: &mut impl std::io::BufRead,
) -> Result<Option<SignalEvent>, String> {
    loop {
        let mut line = Vec::new();
        let count = reader
            .by_ref()
            .take(MAX_SIGNAL_LINE_BYTES as u64 + 1)
            .read_until(b'\n', &mut line)
            .map_err(|_| "cannot read CollieSocket Signal pairing output")?;
        if count == 0 {
            return Ok(None);
        }
        if line.last() != Some(&b'\n') {
            return Err(
                "CollieSocket returned an oversized or truncated Signal pairing event".into(),
            );
        }
        let text = std::str::from_utf8(&line)
            .map_err(|_| "CollieSocket returned an invalid Signal pairing event")?;
        if let Some(event) = parse_signal_event(text.trim_end_matches(['\r', '\n']))? {
            return Ok(Some(event));
        }
    }
}

/// Parse one stdout line. `Ok(None)` is an event this version of Pack does not know.
pub fn parse_signal_event(line: &str) -> Result<Option<SignalEvent>, String> {
    const INVALID: &str = "CollieSocket returned an invalid Signal pairing event";
    let value: Value = serde_json::from_str(line).map_err(|_| INVALID)?;
    let text = |name: &str| value.get(name).and_then(Value::as_str);
    let session_id = text("session_id")
        .filter(|id| !id.is_empty())
        .map(str::to_owned);
    match text("event").ok_or(INVALID)? {
        "offer" => {
            let session_id = session_id.ok_or(INVALID)?;
            let offer_json = text("offer_json").ok_or(INVALID)?.to_owned();
            let qr_payload = text("qr_payload").ok_or(INVALID)?.to_owned();
            let expires_at = value["expires_at"].as_i64().ok_or(INVALID)?;
            let intent = text("intent").ok_or(INVALID)?;
            if offer_json.len() > 1024 || qr_payload.len() > MAX_QR_PAYLOAD_BYTES {
                return Err(INVALID.into());
            }
            let offer: Value = serde_json::from_str(&offer_json).map_err(|_| INVALID)?;
            let qr: Value = serde_json::from_str(&qr_payload).map_err(|_| INVALID)?;
            let transport = match qr["collie_pairing_transport"].as_u64() {
                Some(2) => 2,
                Some(3) => 3,
                _ => return Err(INVALID.into()),
            };
            let (bridge_device_id, account_tag) = match intent {
                "pair_bridge" => {
                    if value.get("account_tag").is_some() || qr.get("account_tag").is_some() {
                        return Err(INVALID.into());
                    }
                    let address = text("signal_provisioning_uuid").ok_or(INVALID)?;
                    if address.is_empty()
                        || address.len() > 64
                        || !address
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b"-_=".contains(&b))
                        || qr["signal_provisioning_uuid"].as_str() != Some(address)
                    {
                        return Err(INVALID.into());
                    }
                    (None, None)
                }
                "add_receiver" => {
                    let id = value["bridge_device_id"]
                        .as_u64()
                        .filter(|id| (2..=2_147_483_647).contains(id))
                        .ok_or(INVALID)?;
                    if qr["bridge_device_id"].as_u64() != Some(id)
                        || qr["signal_bridge_submit"] != Value::Bool(true)
                    {
                        return Err(INVALID.into());
                    }
                    let account_tag = match transport {
                        2 => {
                            if value.get("account_tag").is_some() || qr.get("account_tag").is_some()
                            {
                                return Err(INVALID.into());
                            }
                            None
                        }
                        3 => {
                            let tag = qr["account_tag"]
                                .as_str()
                                .filter(|tag| is_valid_account_tag(tag))
                                .ok_or(INVALID)?;
                            if text("account_tag") != Some(tag) {
                                return Err(INVALID.into());
                            }
                            Some(tag.to_owned())
                        }
                        _ => return Err(INVALID.into()),
                    };
                    (Some(id), account_tag)
                }
                _ => return Err(INVALID.into()),
            };
            // The QR must carry this exact offer text as its last member.
            if offer["session_id"].as_str() != Some(session_id.as_str())
                || offer["expires_at"].as_i64() != Some(expires_at)
                || offer["intent"].as_str() != Some(intent)
                || !qr_payload.ends_with(&format!(",\"offer\":{offer_json}}}"))
            {
                return Err(INVALID.into());
            }
            Ok(Some(SignalEvent::Offer(SignalOffer {
                session_id,
                expires_at,
                offer_json,
                offer,
                qr_payload,
                bridge_device_id,
                account_tag,
            })))
        }
        "rejected" => Ok(Some(SignalEvent::Rejected {
            session_id: session_id.ok_or(INVALID)?,
            error: text("error")
                .and_then(contract_code)
                .unwrap_or("invalid_request"),
        })),
        "result" => {
            let ok = value["ok"].as_bool().ok_or(INVALID)?;
            // Only a failure before CollieSocket created a session may omit its ID.
            if ok && session_id.is_none() {
                return Err(INVALID.into());
            }
            Ok(Some(SignalEvent::Result {
                ok,
                session_id,
                // An unknown failure code is reported as the generic relay failure.
                error: (!ok).then(|| {
                    text("error")
                        .and_then(contract_code)
                        .unwrap_or("state_unavailable")
                }),
            }))
        }
        _ => Ok(None),
    }
}

/// The QR text and its drawing for one Signal offer, exactly as CollieSocket printed it.
pub fn signal_qr(offer: &SignalOffer) -> Result<Value, String> {
    let (size, path) = offer_path(&offer.qr_payload)?;
    Ok(json!({"payload_json": offer.qr_payload, "size": size, "path": path}))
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

    fn signal_offer(intent: &str, extra: &str, qr_member: &str) -> (String, String, String) {
        let offer = format!(
            r#"{{"pairing_version":1,"session_id":"s-1","intent":"{intent}","expires_at":1767225600}}"#
        );
        let qr = format!(r#"{{"collie_pairing_transport":2,{qr_member},"offer":{offer}}}"#);
        let line =
            json!({"event":"offer","intent":intent,"session_id":"s-1","expires_at":1767225600,
            "offer_json":offer,"qr_payload":qr,"unknown_member":true})
            .to_string();
        let line = format!("{},{extra}}}", line.trim_end_matches('}'));
        (line, qr, offer)
    }

    #[test]
    fn signal_offers_keep_the_exact_qr_text_and_bind_the_offer() {
        let address = r#""signal_provisioning_uuid":"q-_9Zz0aB1cD2eF3gH4iJw==""#;
        let (line, qr, offer) = signal_offer("pair_bridge", address, address);
        let Some(SignalEvent::Offer(parsed)) = parse_signal_event(&line).unwrap() else {
            panic!("not an offer");
        };
        assert_eq!(parsed.qr_payload, qr);
        assert_eq!(parsed.offer_json, offer);
        assert_eq!(parsed.bridge_device_id, None);
        let drawn = signal_qr(&parsed).unwrap();
        assert_eq!(drawn["payload_json"], qr);
        let (size, path) = offer_path(&qr).unwrap();
        assert_eq!(
            (drawn["size"].clone(), drawn["path"].clone()),
            (json!(size), json!(path))
        );

        let (line, _, _) = signal_offer(
            "add_receiver",
            r#""bridge_device_id":2"#,
            r#""bridge_device_id":2,"signal_bridge_submit":true"#,
        );
        let Some(SignalEvent::Offer(parsed)) = parse_signal_event(&line).unwrap() else {
            panic!("not an offer");
        };
        assert_eq!(parsed.bridge_device_id, Some(2));

        for (intent, extra, qr_member) in [
            // The QR names another address than the event.
            (
                "pair_bridge",
                address,
                r#""signal_provisioning_uuid":"other""#,
            ),
            // Address characters outside base64url.
            (
                "pair_bridge",
                r#""signal_provisioning_uuid":"a/b""#,
                r#""signal_provisioning_uuid":"a/b""#,
            ),
            (
                "add_receiver",
                r#""bridge_device_id":1"#,
                r#""bridge_device_id":1,"signal_bridge_submit":true"#,
            ),
            (
                "add_receiver",
                r#""bridge_device_id":2"#,
                r#""bridge_device_id":2"#,
            ),
            ("pair_bridge", "\"x\":1", address),
        ] {
            let (line, _, _) = signal_offer(intent, extra, qr_member);
            assert!(parse_signal_event(&line).is_err(), "accepted {line}");
        }
        // The QR must embed the event's exact offer text.
        let (line, _, _) = signal_offer("pair_bridge", address, address);
        let respaced = line.replace(r#"\"offer\":{"#, r#"\"offer\": {"#);
        assert!(parse_signal_event(&respaced).is_err());
    }

    fn signal_offer_with_transport(
        transport: u64,
        intent: &str,
        extra: &str,
        qr_member: &str,
    ) -> (String, String, String) {
        let offer = format!(
            r#"{{"pairing_version":1,"session_id":"s-1","intent":"{intent}","expires_at":1767225600}}"#
        );
        let qr =
            format!(r#"{{"collie_pairing_transport":{transport},{qr_member},"offer":{offer}}}"#);
        let line =
            json!({"event":"offer","intent":intent,"session_id":"s-1","expires_at":1767225600,
            "offer_json":offer,"qr_payload":qr,"unknown_member":true})
            .to_string();
        let line = if extra.is_empty() {
            line
        } else {
            format!("{},{extra}}}", line.trim_end_matches('}'))
        };
        (line, qr, offer)
    }

    #[test]
    fn signal_offers_validate_transport_3_account_tag() {
        let valid_tag = "AAECAwQFBgcICQoLDA0ODw";
        let address = r#""signal_provisioning_uuid":"q-_9Zz0aB1cD2eF3gH4iJw==""#;

        // Transport 3 add_receiver with valid canonical 16-byte account_tag succeeds.
        let (line, qr, offer) = signal_offer_with_transport(
            3,
            "add_receiver",
            &format!(r#""bridge_device_id":2,"account_tag":"{valid_tag}""#),
            &format!(
                r#""bridge_device_id":2,"signal_bridge_submit":true,"account_tag":"{valid_tag}""#
            ),
        );
        let Some(SignalEvent::Offer(parsed)) = parse_signal_event(&line).unwrap() else {
            panic!("not an offer");
        };
        assert_eq!(parsed.qr_payload, qr);
        assert_eq!(parsed.offer_json, offer);
        assert_eq!(parsed.bridge_device_id, Some(2));
        assert_eq!(parsed.account_tag.as_deref(), Some(valid_tag));
        assert_eq!(signal_qr(&parsed).unwrap()["payload_json"], qr);

        // Transport 3 pair_bridge without account_tag succeeds.
        let (line, qr, _) = signal_offer_with_transport(3, "pair_bridge", address, address);
        let Some(SignalEvent::Offer(parsed)) = parse_signal_event(&line).unwrap() else {
            panic!("not an offer");
        };
        assert_eq!(parsed.qr_payload, qr);
        assert_eq!(parsed.bridge_device_id, None);
        assert_eq!(parsed.account_tag, None);

        // Transport 3 add_receiver rejects missing, mismatched, padded, wrong-length, or non-canonical account_tag.
        let non_canonical_tag = "AAECAwQFBgcICQoLDA0ODx";
        let padded_22_tag = "AAECAwQFBgcICQoLDA0O==";
        let padded_24_tag = "AAECAwQFBgcICQoLDA0ODw==";
        let short_tag = "AAECAwQFBgcICQoLDA0OD";
        let long_tag = "AAECAwQFBgcICQoLDA0ODwA";
        let bad_char_tag = "AAECAwQFBgcICQoLDA0O+w";
        let other_tag = "Dw4NDAsKCQgHBgUEAwIBAA";
        for (transport, intent, extra, qr_member) in [
            // Missing account_tag on transport 3 add_receiver.
            (
                3,
                "add_receiver",
                r#""bridge_device_id":2"#,
                r#""bridge_device_id":2,"signal_bridge_submit":true"#,
            ),
            // Missing account_tag in event on transport 3 add_receiver.
            (
                3,
                "add_receiver",
                r#""bridge_device_id":2"#,
                r#""bridge_device_id":2,"signal_bridge_submit":true,"account_tag":"AAECAwQFBgcICQoLDA0ODw""#,
            ),
            // Mismatched account_tag between event and QR.
            (
                3,
                "add_receiver",
                &format!(r#""bridge_device_id":2,"account_tag":"{other_tag}""#),
                &format!(
                    r#""bridge_device_id":2,"signal_bridge_submit":true,"account_tag":"{valid_tag}""#
                ),
            ),
            // Wrong length / padding / non-canonical trailing bits / non-base64url.
            (
                3,
                "add_receiver",
                &format!(r#""bridge_device_id":2,"account_tag":"{short_tag}""#),
                &format!(
                    r#""bridge_device_id":2,"signal_bridge_submit":true,"account_tag":"{short_tag}""#
                ),
            ),
            (
                3,
                "add_receiver",
                &format!(r#""bridge_device_id":2,"account_tag":"{long_tag}""#),
                &format!(
                    r#""bridge_device_id":2,"signal_bridge_submit":true,"account_tag":"{long_tag}""#
                ),
            ),
            (
                3,
                "add_receiver",
                &format!(r#""bridge_device_id":2,"account_tag":"{padded_22_tag}""#),
                &format!(
                    r#""bridge_device_id":2,"signal_bridge_submit":true,"account_tag":"{padded_22_tag}""#
                ),
            ),
            (
                3,
                "add_receiver",
                &format!(r#""bridge_device_id":2,"account_tag":"{padded_24_tag}""#),
                &format!(
                    r#""bridge_device_id":2,"signal_bridge_submit":true,"account_tag":"{padded_24_tag}""#
                ),
            ),
            (
                3,
                "add_receiver",
                &format!(r#""bridge_device_id":2,"account_tag":"{non_canonical_tag}""#),
                &format!(
                    r#""bridge_device_id":2,"signal_bridge_submit":true,"account_tag":"{non_canonical_tag}""#
                ),
            ),
            (
                3,
                "add_receiver",
                &format!(r#""bridge_device_id":2,"account_tag":"{bad_char_tag}""#),
                &format!(
                    r#""bridge_device_id":2,"signal_bridge_submit":true,"account_tag":"{bad_char_tag}""#
                ),
            ),
            // account_tag rejected on pair_bridge (transport 2 and 3) and on transport 2 add_receiver.
            (
                3,
                "pair_bridge",
                &format!(r#"{address},"account_tag":"{valid_tag}""#),
                &format!(r#"{address},"account_tag":"{valid_tag}""#),
            ),
            (
                2,
                "pair_bridge",
                &format!(r#"{address},"account_tag":"{valid_tag}""#),
                &format!(r#"{address},"account_tag":"{valid_tag}""#),
            ),
            (
                2,
                "add_receiver",
                &format!(r#""bridge_device_id":2,"account_tag":"{valid_tag}""#),
                &format!(
                    r#""bridge_device_id":2,"signal_bridge_submit":true,"account_tag":"{valid_tag}""#
                ),
            ),
            (
                2,
                "add_receiver",
                r#""bridge_device_id":2"#,
                &format!(
                    r#""bridge_device_id":2,"signal_bridge_submit":true,"account_tag":"{valid_tag}""#
                ),
            ),
            (
                2,
                "add_receiver",
                &format!(r#""bridge_device_id":2,"account_tag":"{valid_tag}""#),
                r#""bridge_device_id":2,"signal_bridge_submit":true"#,
            ),
            // Unsupported transport version.
            (
                4,
                "add_receiver",
                &format!(r#""bridge_device_id":2,"account_tag":"{valid_tag}""#),
                &format!(
                    r#""bridge_device_id":2,"signal_bridge_submit":true,"account_tag":"{valid_tag}""#
                ),
            ),
        ] {
            let (line, _, _) = signal_offer_with_transport(transport, intent, extra, qr_member);
            assert!(parse_signal_event(&line).is_err(), "accepted {line}");
        }
    }

    #[test]
    fn signal_events_expose_only_fixed_codes_and_skip_unknown_events() {
        assert_eq!(
            parse_signal_event(
                r#"{"event":"rejected","session_id":"s-1","error":"invalid_endpoint"}"#
            ),
            Ok(Some(SignalEvent::Rejected {
                session_id: "s-1".into(),
                error: "invalid_endpoint"
            }))
        );
        assert_eq!(
            parse_signal_event(r#"{"event":"result","ok":false,"error":"PRIVATE-DIAGNOSTIC"}"#),
            Ok(Some(SignalEvent::Result {
                ok: false,
                session_id: None,
                error: Some("state_unavailable")
            }))
        );
        assert_eq!(
            parse_signal_event(r#"{"event":"result","ok":true,"session_id":"s-1","response":{}}"#),
            Ok(Some(SignalEvent::Result {
                ok: true,
                session_id: Some("s-1".into()),
                error: None
            }))
        );
        assert_eq!(parse_signal_event(r#"{"event":"progress"}"#), Ok(None));
        for line in [
            "not json",
            "[]",
            r#"{"ok":true,"session_id":"s-1"}"#,
            r#"{"event":"result","ok":true}"#,
            r#"{"event":"result","ok":true,"session_id":""}"#,
            r#"{"event":"rejected","session_id":"","error":"invalid_endpoint"}"#,
        ] {
            assert!(parse_signal_event(line).is_err(), "accepted {line}");
        }

        let mut output = std::io::Cursor::new(
            b"{\"event\":\"later\"}\n{\"event\":\"result\",\"ok\":false,\"error\":\"signal_unavailable\"}\n".to_vec(),
        );
        assert_eq!(
            read_signal_event(&mut output),
            Ok(Some(SignalEvent::Result {
                ok: false,
                session_id: None,
                error: Some("signal_unavailable")
            }))
        );
        assert_eq!(read_signal_event(&mut output), Ok(None));
        let oversized = format!(
            "{{\"event\":\"x\",\"pad\":\"{}\"}}\n",
            "a".repeat(MAX_SIGNAL_LINE_BYTES)
        );
        assert!(read_signal_event(&mut std::io::Cursor::new(oversized)).is_err());
        assert!(
            read_signal_event(&mut std::io::Cursor::new(b"{\"event\":\"result\"".to_vec()))
                .is_err()
        );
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
