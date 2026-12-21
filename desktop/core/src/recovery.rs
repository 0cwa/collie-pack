//! Trusted local controller for `remote-control/v1` owner-authorized recovery.
//!
//! The owner Ed25519 signing seed lives strictly on the trusted local desktop
//! client (`0600` file inside a `0700` directory). It is never sent to the
//! supervisor over RPC, never exposed in the web UI or headless HTTP API,
//! never passed as a CLI argument or environment variable, and never handed to
//! `colliesocket`. Signing happens locally in-process; only the signed
//! `remote-control/v1` JSON envelope is sent via stdin to `colliesocket` for
//! relay to a single confirmed active `encrypted_v4` receiver.

use crate::{
    enrollment::{self, Device},
    paths::{Bins, Dirs},
};
use colliesocket_recovery::{
    b64url_decode_canonical, b64url_encode, encode_payload, format_uuidv4, generate_keypair,
    parse_uuidv4, public_key_fingerprint, public_key_from_seed, random_uuidv4, sign_command,
    Action, Command, PUBLIC_KEY_BYTES, SEED_BYTES,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::BTreeSet,
    fmt, fs,
    io::{ErrorKind, Read, Write},
    path::Path,
    sync::atomic::{compiler_fence, Ordering},
    time::Duration,
};

pub use colliesocket_recovery::MAX_LIFETIME_SECONDS;

const MAX_KEY_FILE_BYTES: u64 = 256;
const RELAY_TIMEOUT: Duration = Duration::from_secs(20);
const STATUS_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Clone, PartialEq, Eq)]
struct OwnerSeed([u8; SEED_BYTES]);

impl fmt::Debug for OwnerSeed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[redacted owner recovery seed]")
    }
}

impl Drop for OwnerSeed {
    fn drop(&mut self) {
        zero_bytes(&mut self.0);
    }
}

fn zero_bytes(buf: &mut [u8]) {
    for b in buf.iter_mut() {
        // SAFETY: `b` is a valid mutable reference to an owned byte in `buf`.
        unsafe { std::ptr::write_volatile(b, 0) };
    }
    compiler_fence(Ordering::SeqCst);
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyInfo {
    pub public_key: String,
    pub fingerprint: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeliveryState {
    Queued,
    AcceptedByProvider,
    Expired,
    ProviderRejected,
    Gone,
    Failed,
    Unknown,
}

impl DeliveryState {
    pub fn parse(value: &str) -> Result<Self, String> {
        match value {
            "queued" => Ok(Self::Queued),
            "accepted_by_provider" => Ok(Self::AcceptedByProvider),
            "expired" => Ok(Self::Expired),
            "provider_rejected" => Ok(Self::ProviderRejected),
            "gone" => Ok(Self::Gone),
            "failed" => Ok(Self::Failed),
            "unknown" => Ok(Self::Unknown),
            other => Err(format!("Unknown recovery delivery state {other:?}")),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::AcceptedByProvider => "accepted_by_provider",
            Self::Expired => "expired",
            Self::ProviderRejected => "provider_rejected",
            Self::Gone => "gone",
            Self::Failed => "failed",
            Self::Unknown => "unknown",
        }
    }

    pub fn summary(self) -> &'static str {
        match self {
            Self::Queued => "Queued locally in CollieSocket — not sent to the push provider yet.",
            Self::AcceptedByProvider => {
                "Accepted by push provider — not proof the device received or ran it"
            }
            Self::Expired => "Expired before the push provider accepted it.",
            Self::ProviderRejected => "Rejected by the push provider (HTTP 401/403).",
            Self::Gone => "Push address is gone (HTTP 404/410) — device route marked stale.",
            Self::Failed => "Delivery failed before provider acceptance.",
            Self::Unknown => "Unknown command ID — no record in CollieSocket.",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ValidatedTarget {
    pub account_id: String,
    pub receiver_id: String,
    pub label: Option<String>,
    pub device_id: Option<u32>,
    pub endpoint_origin: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub product: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub installation_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enrollment_generation: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecoveryCommandParams {
    pub account_id: Option<String>,
    pub receiver_id: Option<String>,
    pub product: String,
    pub installation_id: String,
    pub enrollment_generation: u64,
    pub ttl_seconds: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecoveryDeliveryResult {
    pub command_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub receiver_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub product: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub installation_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enrollment_generation: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub issued_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<i64>,
    pub state: DeliveryState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub http_status: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<i64>,
    pub device_receipt_verified: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn key_info_from_public(pk: &[u8; PUBLIC_KEY_BYTES]) -> KeyInfo {
    KeyInfo {
        public_key: b64url_encode(pk),
        fingerprint: public_key_fingerprint(pk),
    }
}

/// Read the local owner public key and human-comparable fingerprint if generated.
/// Never returns the private signing seed.
pub fn key_info(dirs: &Dirs) -> Result<Option<KeyInfo>, String> {
    let key_path = dirs.recovery_key();
    match fs::symlink_metadata(&key_path) {
        Ok(_) => read_seed(&key_path).map(|seed| {
            let pk = public_key_from_seed(&seed.0);
            Some(key_info_from_public(&pk))
        }),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("Cannot inspect owner recovery key: {e}")),
    }
}

/// Read the local owner public key and fingerprint, failing if no key exists yet.
pub fn fingerprint(dirs: &Dirs) -> Result<KeyInfo, String> {
    let seed = read_seed(&dirs.recovery_key())?;
    let pk = public_key_from_seed(&seed.0);
    Ok(key_info_from_public(&pk))
}

/// Generate a local owner Ed25519 signing key in `dirs.recovery_key()` (`0600`
/// inside a `0700` directory). Returns only the public key and fingerprint.
pub fn keygen(dirs: &Dirs, replace: bool) -> Result<KeyInfo, String> {
    let recovery_dir = dirs.recovery_dir();
    crate::private::directory(&recovery_dir)
        .map_err(|e| format!("Cannot create recovery directory: {e}"))?;
    let key_path = dirs.recovery_key();
    if !replace && fs::symlink_metadata(&key_path).is_ok() {
        return Err(
            "An owner recovery key already exists on this computer. Pass --replace to overwrite it."
                .into(),
        );
    }

    let (raw_seed, pk) = generate_keypair();
    let seed = OwnerSeed(raw_seed);
    let mut encoded = format!("{}\n", b64url_encode(&seed.0));

    let write_result = if replace {
        let tmp_name = format!(
            "owner-ed25519.key.tmp-{}-{}",
            std::process::id(),
            format_uuidv4(&random_uuidv4())
        );
        let tmp_path = recovery_dir.join(tmp_name);
        let res = (|| -> std::io::Result<()> {
            let mut file = crate::private::file_options()
                .create_new(true)
                .open(&tmp_path)?;
            file.write_all(encoded.as_bytes())?;
            file.sync_all()?;
            drop(file);
            fs::rename(&tmp_path, &key_path)?;
            Ok(())
        })();
        if res.is_err() {
            let _ = fs::remove_file(&tmp_path);
        }
        res
    } else {
        (|| -> std::io::Result<()> {
            let mut file = crate::private::file_options()
                .create_new(true)
                .open(&key_path)?;
            file.write_all(encoded.as_bytes())?;
            file.sync_all()?;
            Ok(())
        })()
    };

    // SAFETY: `encoded` holds the ASCII base64url seed; scrub before dropping.
    zero_bytes(unsafe { encoded.as_bytes_mut() });

    write_result.map_err(|e| format!("Cannot save owner recovery key: {e}"))?;
    Ok(key_info_from_public(&pk))
}

fn read_seed(path: &Path) -> Result<OwnerSeed, String> {
    let mut buf = Vec::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
        let file = fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK)
            .open(path)
            .map_err(|e| {
                if e.kind() == ErrorKind::NotFound {
                    "Owner recovery key not found. Generate one first.".into()
                } else {
                    format!("Cannot open owner recovery key: {e}")
                }
            })?;
        let meta = file
            .metadata()
            .map_err(|e| format!("Cannot inspect owner recovery key: {e}"))?;
        if !meta.is_file()
            || meta.uid() != unsafe { libc::geteuid() }
            || meta.nlink() != 1
            || (meta.mode() & 0o7777) != 0o600
        {
            return Err(
                "Owner recovery key must be a mode-0600 regular file owned by this user.".into(),
            );
        }
        file.take(MAX_KEY_FILE_BYTES + 1)
            .read_to_end(&mut buf)
            .map_err(|e| format!("Cannot read owner recovery key: {e}"))?;
    }
    #[cfg(windows)]
    {
        let file = collie_windows_private_files::open_file(path, false)
            .map_err(|_| "Cannot securely open owner recovery key.".to_owned())?;
        file.take(MAX_KEY_FILE_BYTES + 1)
            .read_to_end(&mut buf)
            .map_err(|e| format!("Cannot read owner recovery key: {e}"))?;
    }

    if buf.len() as u64 > MAX_KEY_FILE_BYTES {
        zero_bytes(&mut buf);
        return Err("Owner recovery key file is too large.".into());
    }
    let decoded_result = (|| -> Result<OwnerSeed, String> {
        let text =
            std::str::from_utf8(&buf).map_err(|_| "Owner recovery key is not valid UTF-8.")?;
        let mut raw =
            b64url_decode_canonical(text.trim()).map_err(|_| "Owner recovery key is malformed.")?;
        if raw.len() != SEED_BYTES {
            zero_bytes(&mut raw);
            return Err("Owner recovery key has an invalid length.".into());
        }
        let mut seed = [0u8; SEED_BYTES];
        seed.copy_from_slice(&raw);
        zero_bytes(&mut raw);
        Ok(OwnerSeed(seed))
    })();
    zero_bytes(&mut buf);
    decoded_result
}

fn is_standard_uuid(value: &str) -> bool {
    let bytes = value.as_bytes();
    if bytes.len() != 36 {
        return false;
    }
    bytes.iter().enumerate().all(|(i, b)| match i {
        8 | 13 | 18 | 23 => *b == b'-',
        _ => b.is_ascii_hexdigit(),
    })
}

/// Validate that the target resolves to a single confirmed active `encrypted_v4`
/// receiver (`mode == "encrypted_v4" && active == Some(true) && account_id.is_some()
/// && receiver_id.is_some()`). Refuses ambiguous targets, multi-account
/// enrollments, legacy, unconfirmed/inactive, and Molly-primary routes.
pub fn validate_target(
    devices: &[Device],
    devices_verified: bool,
    account_id: Option<&str>,
    receiver_id: Option<&str>,
) -> Result<ValidatedTarget, String> {
    if !devices_verified {
        return Err(
            "CollieSocket has not verified enrolled devices yet; cannot select a recovery target."
                .into(),
        );
    }
    if devices.is_empty() {
        return Err("No enrolled devices were found.".into());
    }

    let distinct_accounts: BTreeSet<&str> = devices
        .iter()
        .filter_map(|d| d.account_id.as_deref())
        .filter(|id| !id.is_empty())
        .collect();
    if distinct_accounts.len() > 1 {
        return Err("Multi-account enrollments are not supported for remote recovery yet.".into());
    }

    if let Some(acct) = account_id {
        if !is_standard_uuid(acct) {
            return Err("Account ID must be a valid UUID.".into());
        }
    }
    if let Some(recv) = receiver_id {
        if parse_uuidv4(recv).is_err() {
            return Err("Receiver ID must be a valid UUIDv4.".into());
        }
    }

    let matches: Vec<&Device> = devices
        .iter()
        .filter(|d| account_id.is_none_or(|a| d.account_id.as_deref() == Some(a)))
        .filter(|d| receiver_id.is_none_or(|r| d.receiver_id.as_deref() == Some(r)))
        .collect();
    if matches.is_empty() {
        return Err("Target device was not found among enrolled devices.".into());
    }

    let selected = if receiver_id.is_some() {
        if matches.len() > 1 {
            return Err("Target receiver is ambiguous across multiple device rows.".into());
        }
        matches[0]
    } else {
        let active_v4: Vec<&Device> = matches
            .iter()
            .copied()
            .filter(|d| {
                d.mode == "encrypted_v4"
                    && d.active == Some(true)
                    && d.state.as_deref().is_none_or(|s| s == "active")
                    && d.account_id.as_deref().is_some_and(|s| !s.is_empty())
                    && d.receiver_id.as_deref().is_some_and(|s| !s.is_empty())
            })
            .collect();
        if active_v4.len() > 1 {
            return Err(
                "Target is ambiguous: multiple active encrypted_v4 receivers exist. Specify a receiver ID."
                    .into(),
            );
        }
        if active_v4.is_empty() {
            return Err(refusal_reason(&matches));
        }
        active_v4[0]
    };

    if selected.mode == "molly_primary" {
        return Err("Molly-primary routes cannot be targeted by remote recovery.".into());
    }
    if selected.mode != "encrypted_v4" {
        return Err(format!(
            "Only confirmed active encrypted_v4 receivers can be targeted (got {}).",
            selected.mode
        ));
    }
    if selected.active != Some(true) || selected.state.as_deref().is_some_and(|s| s != "active") {
        return Err(
            "Target encrypted_v4 receiver is inactive or unconfirmed; cannot send recovery command."
                .into(),
        );
    }
    let Some(acct) = selected.account_id.as_deref().filter(|s| !s.is_empty()) else {
        return Err("Target device has no account ID.".into());
    };
    let Some(recv) = selected.receiver_id.as_deref().filter(|s| !s.is_empty()) else {
        return Err("Target device has no receiver ID.".into());
    };

    Ok(ValidatedTarget {
        account_id: acct.to_owned(),
        receiver_id: recv.to_owned(),
        label: selected.label.clone(),
        device_id: selected.device_id,
        endpoint_origin: selected.endpoint_origin.clone(),
        product: selected.product.clone(),
        installation_id: selected.installation_id.clone(),
        enrollment_generation: selected.enrollment_generation,
    })
}

fn refusal_reason(matches: &[&Device]) -> String {
    if matches.iter().any(|d| d.mode == "molly_primary")
        && !matches.iter().any(|d| d.mode == "encrypted_v4")
    {
        return "Molly-primary routes cannot be targeted by remote recovery.".into();
    }
    if matches.iter().any(|d| d.mode == "encrypted_v4") {
        return "No active confirmed encrypted_v4 receiver is available for this target.".into();
    }
    "Only confirmed active encrypted_v4 receivers can be targeted (legacy and unconfirmed routes are refused)."
        .into()
}

fn validate_erase_confirmation(
    confirmation: &str,
    target: &ValidatedTarget,
    installation_id: &str,
) -> Result<(), String> {
    if confirmation.is_empty() {
        return Err(
            "Erase confirmation is required and must match the device label or installation ID."
                .into(),
        );
    }
    let matches_install = confirmation == installation_id;
    let matches_label = target
        .label
        .as_deref()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .is_some_and(|label| confirmation == label);
    if !matches_install && !matches_label {
        return Err(
            "Erase confirmation does not match the device label or installation ID.".into(),
        );
    }
    Ok(())
}

pub fn sign_and_relay_lock(
    dirs: &Dirs,
    params: RecoveryCommandParams,
) -> Result<RecoveryDeliveryResult, String> {
    let bins = Bins::locate();
    sign_and_relay_with(dirs, &bins, None, Action::Lock, params, None)
}

pub fn sign_and_relay_erase(
    dirs: &Dirs,
    params: RecoveryCommandParams,
    confirmation: &str,
) -> Result<RecoveryDeliveryResult, String> {
    let bins = Bins::locate();
    sign_and_relay_with(dirs, &bins, None, Action::Erase, params, Some(confirmation))
}

/// Shared local signing + relay dispatch helper. When `override_devices` is `None`,
/// enrolled devices are queried directly from `colliesocket`.
pub fn sign_and_relay_with(
    dirs: &Dirs,
    bins: &Bins,
    override_devices: Option<(&[Device], bool)>,
    action: Action,
    params: RecoveryCommandParams,
    erase_confirmation: Option<&str>,
) -> Result<RecoveryDeliveryResult, String> {
    if !(1..=MAX_LIFETIME_SECONDS).contains(&params.ttl_seconds) {
        return Err(format!(
            "Recovery command TTL must be between 1 and {MAX_LIFETIME_SECONDS} seconds (24 hours)."
        ));
    }
    let install_bytes = parse_uuidv4(&params.installation_id)
        .map_err(|_| "Installation ID must be a valid lowercase UUIDv4.".to_string())?;
    let issued_at = unix_now();
    let expires_at = issued_at
        .checked_add(params.ttl_seconds)
        .ok_or("Recovery expiry timestamp overflow.")?;
    let command_bytes = random_uuidv4();
    let command_id = format_uuidv4(&command_bytes);

    let cmd = Command::new(
        action,
        params.product.clone(),
        install_bytes,
        params.enrollment_generation,
        command_bytes,
        issued_at,
        expires_at,
    )
    .map_err(|e| format!("Invalid recovery command parameters ({}).", e.code()))?;

    let relay_env = crate::supervisor::relay_env_for_dirs(dirs);
    let target = if let Some((devices, verified)) = override_devices {
        validate_target(
            devices,
            verified,
            params.account_id.as_deref(),
            params.receiver_id.as_deref(),
        )?
    } else {
        let fetched =
            enrollment::status(&bins.colliesocket, &dirs.colliesocket_config(), &relay_env);
        match fetched {
            Some(devices) => validate_target(
                &devices,
                true,
                params.account_id.as_deref(),
                params.receiver_id.as_deref(),
            )?,
            None => validate_target(&[], false, None, None)?,
        }
    };

    if let Some(expected_product) = target.product.as_deref() {
        if expected_product != params.product {
            return Err(format!(
                "Product mismatch: enrolled device requires {expected_product:?}."
            ));
        }
    }
    if let Some(expected_install) = target.installation_id.as_deref() {
        if expected_install != params.installation_id {
            return Err("Installation ID does not match the enrolled device.".into());
        }
    }
    if let Some(expected_gen) = target.enrollment_generation {
        if expected_gen != params.enrollment_generation {
            return Err(format!(
                "Enrollment generation mismatch: enrolled device is at generation {expected_gen}."
            ));
        }
    }

    if action == Action::Erase {
        validate_erase_confirmation(
            erase_confirmation.unwrap_or(""),
            &target,
            &params.installation_id,
        )?;
    }

    let seed = read_seed(&dirs.recovery_key())?;
    let frame = sign_command(&seed.0, &cmd)
        .map_err(|e| format!("Cannot sign recovery command ({}).", e.code()))?;
    drop(seed);
    let payload_bytes = encode_payload(&frame)
        .map_err(|e| format!("Cannot encode recovery envelope ({}).", e.code()))?;

    let (status, out, err) = enrollment::run_with_input(
        crate::process::command(&bins.colliesocket)
            .arg("-c")
            .arg(dirs.colliesocket_config())
            .args([
                "recovery",
                "relay",
                "--account-id",
                &target.account_id,
                "--receiver-id",
                &target.receiver_id,
                "--stdin",
            ])
            .envs(relay_env),
        RELAY_TIMEOUT,
        Some(&payload_bytes),
    )?;

    if !status.success() {
        let code = parse_colliesocket_error(&out, &err);
        if code.as_deref() == Some("delivery_failed") {
            return Ok(RecoveryDeliveryResult {
                command_id,
                account_id: Some(target.account_id),
                receiver_id: Some(target.receiver_id),
                action: Some(action.as_str().into()),
                product: Some(params.product),
                installation_id: Some(params.installation_id),
                enrollment_generation: Some(params.enrollment_generation),
                issued_at: Some(issued_at),
                expires_at: Some(expires_at),
                state: DeliveryState::Failed,
                http_status: None,
                updated_at: Some(unix_now()),
                device_receipt_verified: false,
                detail: Some("delivery_failed".into()),
            });
        }
        return Err(format_relay_error(code.as_deref(), &out, &err));
    }

    let value: Value = serde_json::from_str(out.trim())
        .map_err(|_| "CollieSocket returned an invalid recovery relay receipt.".to_string())?;
    let state_str = value["state"]
        .as_str()
        .ok_or("CollieSocket recovery relay receipt is missing state.")?;
    let state = DeliveryState::parse(state_str)?;

    Ok(RecoveryDeliveryResult {
        command_id: value["command_id"]
            .as_str()
            .unwrap_or(&command_id)
            .to_owned(),
        account_id: value["account_id"]
            .as_str()
            .map(str::to_owned)
            .or(Some(target.account_id)),
        receiver_id: value["receiver_id"]
            .as_str()
            .map(str::to_owned)
            .or(Some(target.receiver_id)),
        action: value["action"]
            .as_str()
            .map(str::to_owned)
            .or_else(|| Some(action.as_str().into())),
        product: Some(params.product),
        installation_id: Some(params.installation_id),
        enrollment_generation: Some(params.enrollment_generation),
        issued_at: Some(issued_at),
        expires_at: value["expires_at"].as_i64().or(Some(expires_at)),
        state,
        http_status: value["http_status"]
            .as_u64()
            .and_then(|v| u16::try_from(v).ok()),
        updated_at: value["updated_at"].as_i64(),
        device_receipt_verified: false,
        detail: None,
    })
}

pub fn recovery_status(dirs: &Dirs, command_id: &str) -> Result<RecoveryDeliveryResult, String> {
    let bins = Bins::locate();
    recovery_status_with(dirs, &bins, command_id)
}

pub fn recovery_status_with(
    dirs: &Dirs,
    bins: &Bins,
    command_id: &str,
) -> Result<RecoveryDeliveryResult, String> {
    if parse_uuidv4(command_id).is_err() {
        return Err("Command ID must be a valid lowercase UUIDv4.".into());
    }
    let (status, out, err) = enrollment::run_with_input(
        crate::process::command(&bins.colliesocket)
            .arg("-c")
            .arg(dirs.colliesocket_config())
            .args(["recovery", "status", "--command-id", command_id]),
        STATUS_TIMEOUT,
        None,
    )?;
    if !status.success() {
        let code = parse_colliesocket_error(&out, &err);
        return Err(format_relay_error(code.as_deref(), &out, &err));
    }
    let value: Value = serde_json::from_str(out.trim())
        .map_err(|_| "CollieSocket returned an invalid recovery status.".to_string())?;
    let state_str = value["state"]
        .as_str()
        .ok_or("CollieSocket recovery status is missing state.")?;
    let state = DeliveryState::parse(state_str)?;

    Ok(RecoveryDeliveryResult {
        command_id: value["command_id"]
            .as_str()
            .unwrap_or(command_id)
            .to_owned(),
        account_id: value["account_id"].as_str().map(str::to_owned),
        receiver_id: value["receiver_id"].as_str().map(str::to_owned),
        action: None,
        product: None,
        installation_id: None,
        enrollment_generation: None,
        issued_at: value["issued_at"].as_i64(),
        expires_at: value["expires_at"].as_i64(),
        state,
        http_status: value["http_status"]
            .as_u64()
            .and_then(|v| u16::try_from(v).ok()),
        updated_at: value["updated_at"].as_i64(),
        device_receipt_verified: false,
        detail: None,
    })
}

fn parse_colliesocket_error(out: &str, err: &str) -> Option<String> {
    for text in [err.trim(), out.trim()] {
        if let Ok(value) = serde_json::from_str::<Value>(text) {
            if let Some(code) = value["error"].as_str() {
                return Some(code.to_owned());
            }
        }
    }
    None
}

fn format_relay_error(code: Option<&str>, out: &str, err: &str) -> String {
    match code {
        Some("receiver_not_active_v4") => {
            "CollieSocket rejected the target: receiver is not an active encrypted_v4 device."
                .into()
        }
        Some("receiver_changed") => {
            "Target device enrollment changed before delivery; refresh devices and try again."
                .into()
        }
        Some("invalid_target") => "CollieSocket rejected the account or receiver ID.".into(),
        Some(other) => format!("CollieSocket recovery failed ({other})."),
        None => {
            let detail = format!("{} {}", out.trim(), err.trim()).trim().to_string();
            if detail.is_empty() {
                "CollieSocket recovery command failed.".into()
            } else {
                format!("CollieSocket recovery failed: {detail}")
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use colliesocket_recovery::verify_payload;
    use std::os::unix::fs::PermissionsExt;

    const ACCOUNT_A: &str = "11111111-1111-4111-8111-111111111111";
    const ACCOUNT_B: &str = "22222222-2222-4222-8222-222222222222";
    const RECEIVER_1: &str = "33333333-3333-4333-8333-333333333333";
    const RECEIVER_2: &str = "44444444-4444-4444-8444-444444444444";
    const INSTALL_ID: &str = "55555555-5555-4555-8555-555555555555";

    fn test_dirs(root: &Path) -> Dirs {
        Dirs::new(root.join("data"), root.join("run"))
    }

    fn v4_device(account: &str, receiver: &str, label: Option<&str>) -> Device {
        Device {
            account_id: Some(account.into()),
            device_id: Some(2),
            receiver_id: Some(receiver.into()),
            label: label.map(str::to_owned),
            mode: "encrypted_v4".into(),
            enrollment_version: Some(4),
            selected_event_version: Some(4),
            has_control_key: Some(true),
            subscription_epoch: Some(1),
            endpoint_origin: Some("https://push.example.org".into()),
            active: Some(true),
            state: Some("active".into()),
            is_primary: Some(false),
            ..Device::unverified()
        }
    }

    #[test]
    fn keygen_writes_0600_file_in_0700_dir_and_matches_fingerprint_without_leaking_seed() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = test_dirs(tmp.path());

        assert_eq!(key_info(&dirs).unwrap(), None);
        let generated = keygen(&dirs, false).unwrap();
        assert!(!generated.public_key.is_empty());
        assert!(generated.fingerprint.contains('-'));

        let dir_mode = fs::metadata(dirs.recovery_dir())
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        let key_mode = fs::metadata(dirs.recovery_key())
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(dir_mode, 0o700);
        assert_eq!(key_mode, 0o600);

        let raw_seed = fs::read_to_string(dirs.recovery_key()).unwrap();
        assert!(!generated.public_key.contains(raw_seed.trim()));
        assert!(!generated.fingerprint.contains(raw_seed.trim()));

        let info = key_info(&dirs).unwrap().unwrap();
        assert_eq!(info, generated);
        assert_eq!(fingerprint(&dirs).unwrap(), generated);

        let seed = read_seed(&dirs.recovery_key()).unwrap();
        assert!(!format!("{seed:?}").contains(raw_seed.trim()));

        // Refusing silent overwrite unless replace=true.
        assert!(keygen(&dirs, false).is_err());
        let rotated = keygen(&dirs, true).unwrap();
        assert_ne!(rotated, generated);
        assert_eq!(
            fs::metadata(dirs.recovery_key())
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
    }

    #[test]
    fn validate_target_refuses_ambiguous_multi_account_legacy_unconfirmed_and_molly_primary() {
        let v4 = v4_device(ACCOUNT_A, RECEIVER_1, Some("Pixel 9"));
        assert_eq!(
            validate_target(std::slice::from_ref(&v4), true, None, None)
                .unwrap()
                .receiver_id,
            RECEIVER_1
        );

        // Unverified status.
        assert!(validate_target(std::slice::from_ref(&v4), false, None, None).is_err());

        // Ambiguous: two active encrypted_v4 receivers without receiver_id.
        let v4_second = v4_device(ACCOUNT_A, RECEIVER_2, Some("Backup phone"));
        let err = validate_target(&[v4.clone(), v4_second.clone()], true, None, None).unwrap_err();
        assert!(err.contains("ambiguous"), "{err}");
        // Disambiguating by receiver_id succeeds.
        assert_eq!(
            validate_target(
                &[v4.clone(), v4_second],
                true,
                Some(ACCOUNT_A),
                Some(RECEIVER_2)
            )
            .unwrap()
            .receiver_id,
            RECEIVER_2
        );

        // Multi-account enrollment refused even if one receiver is selected.
        let other_account = v4_device(ACCOUNT_B, RECEIVER_2, Some("Work"));
        let err = validate_target(
            &[v4.clone(), other_account],
            true,
            Some(ACCOUNT_A),
            Some(RECEIVER_1),
        )
        .unwrap_err();
        assert!(err.contains("Multi-account"), "{err}");

        // Legacy and older encrypted versions refused.
        for legacy_mode in [
            "legacy_unkeyed",
            "encrypted_v1",
            "encrypted_v2",
            "encrypted_v3",
        ] {
            let mut dev = v4.clone();
            dev.mode = legacy_mode.into();
            assert!(
                validate_target(&[dev], true, Some(ACCOUNT_A), Some(RECEIVER_1)).is_err(),
                "{legacy_mode} should be refused"
            );
        }

        // Molly-primary refused.
        let molly = Device {
            account_id: Some(ACCOUNT_A.into()),
            device_id: Some(1),
            receiver_id: None,
            mode: "molly_primary".into(),
            active: Some(true),
            state: Some("active".into()),
            ..Device::unverified()
        };
        let err = validate_target(&[molly], true, Some(ACCOUNT_A), None).unwrap_err();
        assert!(err.contains("Molly-primary"), "{err}");

        // Inactive, unconfirmed, stale, revoked refused.
        for (active, state) in [
            (Some(false), Some("active")),
            (None, Some("active")),
            (Some(true), Some("stale")),
            (Some(true), Some("revoked")),
            (Some(true), Some("provider_rejected")),
        ] {
            let mut dev = v4.clone();
            dev.active = active;
            dev.state = state.map(str::to_owned);
            assert!(
                validate_target(&[dev], true, Some(ACCOUNT_A), Some(RECEIVER_1)).is_err(),
                "active={active:?} state={state:?} should be refused"
            );
        }
    }

    #[test]
    fn erase_refuses_missing_or_mismatched_confirmation_and_accepts_label_or_install_id() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = test_dirs(tmp.path());
        keygen(&dirs, false).unwrap();
        let v4 = v4_device(ACCOUNT_A, RECEIVER_1, Some("Pixel 9"));
        let bins = Bins {
            colliesocket: tmp.path().join("missing-colliesocket"),
            ..Bins::runtime_tools()
        };

        for bad_confirm in [
            "",
            "   ",
            "pixel 9",
            "wrong",
            "55555555-5555-4555-8555-555555555556",
        ] {
            let err = sign_and_relay_with(
                &dirs,
                &bins,
                Some((std::slice::from_ref(&v4), true)),
                Action::Erase,
                RecoveryCommandParams {
                    account_id: Some(ACCOUNT_A.into()),
                    receiver_id: Some(RECEIVER_1.into()),
                    product: "collieim-android".into(),
                    installation_id: INSTALL_ID.into(),
                    enrollment_generation: 1,
                    ttl_seconds: 3600,
                },
                Some(bad_confirm),
            )
            .unwrap_err();
            assert!(err.contains("confirmation"), "{bad_confirm:?}: {err}");
        }

        // Unlabeled device must not match an empty string and requires installation_id.
        let unlabeled = v4_device(ACCOUNT_A, RECEIVER_1, Some("   "));
        let err = sign_and_relay_with(
            &dirs,
            &bins,
            Some((std::slice::from_ref(&unlabeled), true)),
            Action::Erase,
            RecoveryCommandParams {
                account_id: Some(ACCOUNT_A.into()),
                receiver_id: Some(RECEIVER_1.into()),
                product: "collieim-android".into(),
                installation_id: INSTALL_ID.into(),
                enrollment_generation: 1,
                ttl_seconds: 3600,
            },
            Some("   "),
        )
        .unwrap_err();
        assert!(err.contains("confirmation"), "{err}");

        // Valid label and valid installation_id pass confirmation validation and reach relay spawn.
        for good_confirm in ["Pixel 9", INSTALL_ID] {
            let err = sign_and_relay_with(
                &dirs,
                &bins,
                Some((std::slice::from_ref(&v4), true)),
                Action::Erase,
                RecoveryCommandParams {
                    account_id: Some(ACCOUNT_A.into()),
                    receiver_id: Some(RECEIVER_1.into()),
                    product: "collieim-android".into(),
                    installation_id: INSTALL_ID.into(),
                    enrollment_generation: 1,
                    ttl_seconds: 3600,
                },
                Some(good_confirm),
            )
            .unwrap_err();
            assert!(
                err.contains("cannot run CollieSocket"),
                "{good_confirm}: {err}"
            );
        }
    }

    #[test]
    fn rejects_out_of_range_ttl() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = test_dirs(tmp.path());
        keygen(&dirs, false).unwrap();
        let v4 = v4_device(ACCOUNT_A, RECEIVER_1, Some("Pixel 9"));
        let bins = Bins {
            colliesocket: tmp.path().join("missing-colliesocket"),
            ..Bins::runtime_tools()
        };

        for bad_ttl in [-10, 0, MAX_LIFETIME_SECONDS + 1] {
            let err = sign_and_relay_with(
                &dirs,
                &bins,
                Some((std::slice::from_ref(&v4), true)),
                Action::Lock,
                RecoveryCommandParams {
                    account_id: Some(ACCOUNT_A.into()),
                    receiver_id: Some(RECEIVER_1.into()),
                    product: "collieim-android".into(),
                    installation_id: INSTALL_ID.into(),
                    enrollment_generation: 1,
                    ttl_seconds: bad_ttl,
                },
                None,
            )
            .unwrap_err();
            assert!(err.contains("TTL"), "ttl={bad_ttl}: {err}");
        }
    }

    #[test]
    fn local_signing_and_relay_never_leak_seed_and_map_all_delivery_states() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = test_dirs(tmp.path());
        let key = keygen(&dirs, false).unwrap();
        let seed_b64 = fs::read_to_string(dirs.recovery_key()).unwrap();
        let seed_b64 = seed_b64.trim().to_owned();
        let pk_bytes: [u8; 32] = b64url_decode_canonical(&key.public_key)
            .unwrap()
            .try_into()
            .unwrap();
        let v4 = v4_device(ACCOUNT_A, RECEIVER_1, Some("Pixel 9"));

        let captured_envelope = tmp.path().join("captured-envelope.json");
        let captured_args = tmp.path().join("captured-args.txt");
        let state_file = tmp.path().join("state.txt");
        let fake = tmp.path().join("colliesocket");
        crate::test_script(
            &fake,
            &format!(
                r#"printf '%s\n' "$*" > "{args}"
if [ "$3" = recovery ] && [ "$4" = relay ]; then
  cat > "{env_out}"
  st=$(cat "{state_file}")
  printf '{{"command_id":"55555555-5555-4555-8555-555555555555","account_id":"%s","receiver_id":"%s","action":"lock","expires_at":1766303600,"state":"%s","http_status":202,"device_receipt_verified":true}}' "$6" "$8" "$st"
  exit 0
fi
if [ "$3" = recovery ] && [ "$4" = status ]; then
  st=$(cat "{state_file}")
  printf '{{"command_id":"%s","state":"%s","device_receipt_verified":true}}' "$6" "$st"
  exit 0
fi
exit 1"#,
                args = captured_args.display(),
                env_out = captured_envelope.display(),
                state_file = state_file.display(),
            ),
        );
        let bins = Bins {
            colliesocket: fake,
            ..Bins::runtime_tools()
        };

        for state_name in [
            "queued",
            "accepted_by_provider",
            "expired",
            "provider_rejected",
            "gone",
            "failed",
        ] {
            fs::write(&state_file, state_name).unwrap();
            let res = sign_and_relay_with(
                &dirs,
                &bins,
                Some((std::slice::from_ref(&v4), true)),
                Action::Lock,
                RecoveryCommandParams {
                    account_id: Some(ACCOUNT_A.into()),
                    receiver_id: Some(RECEIVER_1.into()),
                    product: "collieim-android-trailblazer".into(),
                    installation_id: INSTALL_ID.into(),
                    enrollment_generation: 3,
                    ttl_seconds: 86_400,
                },
                None,
            )
            .unwrap();

            assert_eq!(res.state, DeliveryState::parse(state_name).unwrap());
            // Even if fake stdout reported true, Pack forces device_receipt_verified = false.
            assert!(!res.device_receipt_verified);

            let args_text = fs::read_to_string(&captured_args).unwrap();
            assert!(!args_text.contains(&seed_b64));
            assert!(args_text.contains("recovery relay --account-id"));
            assert!(args_text.contains("--stdin"));

            let envelope = fs::read(&captured_envelope).unwrap();
            let envelope_str = std::str::from_utf8(&envelope).unwrap();
            assert!(!envelope_str.contains(&seed_b64));
            let cmd = verify_payload(
                &envelope,
                &pk_bytes,
                "collieim-android-trailblazer",
                parse_uuidv4(INSTALL_ID).unwrap(),
                3,
                unix_now(),
            )
            .unwrap();
            assert_eq!(cmd.action, Action::Lock);
            assert_eq!(cmd.expires_at - cmd.issued_at, 86_400);
        }

        // Also verify recovery_status maps all 7 states (including unknown) with device_receipt_verified=false.
        for state_name in [
            "queued",
            "accepted_by_provider",
            "expired",
            "provider_rejected",
            "gone",
            "failed",
            "unknown",
        ] {
            fs::write(&state_file, state_name).unwrap();
            let st = recovery_status_with(&dirs, &bins, INSTALL_ID).unwrap();
            assert_eq!(st.state, DeliveryState::parse(state_name).unwrap());
            assert!(!st.device_receipt_verified);
        }
    }
}
