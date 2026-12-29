//! Trusted local controller for `remote-control/v1` owner-authorized recovery.
//!
//! The owner Ed25519 signing seed is encrypted at rest using PBKDF2-HMAC-SHA256
//! (>= 210,000 iterations, random 16-byte salt) and AES-256-GCM (random 12-byte
//! nonce), stored in a `0600` file inside a `0700` directory separated from
//! `colliesocket` relay state. No plaintext seed is ever stored on disk.
//!
//! Fresh local unlock is required for every signing operation: the passphrase
//! is requested per operation, used to decrypt the seed in memory, and both
//! passphrase/key material and the decrypted seed are zeroized immediately
//! after signing. Neither passphrases nor seeds are ever logged, placed in CLI
//! arguments, exposed in the headless web API, or handed to `colliesocket`.

use crate::{
    enrollment::{self, Device},
    paths::{Bins, Dirs},
};
use colliesocket_recovery::{
    b64url_decode_canonical, b64url_encode, encode_payload, encode_receipt_transcript,
    format_uuidv4, generate_keypair, parse_uuidv4, public_key_fingerprint, public_key_from_seed,
    random_uuidv4, sign_command, verify_bytes, PUBLIC_KEY_BYTES, SEED_BYTES, SIGNATURE_BYTES,
};
use ring::{
    aead::{self, Aad, LessSafeKey, Nonce, UnboundKey},
    pbkdf2,
    rand::{SecureRandom, SystemRandom},
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::BTreeSet,
    fmt, fs,
    io::{ErrorKind, Read, Write},
    num::NonZeroU32,
    path::Path,
    time::Duration,
};
use zeroize::Zeroize;

pub use colliesocket_recovery::{Action, Command, DeliveryMode, MAX_LIFETIME_SECONDS};
pub use zeroize::Zeroizing;

pub const CANCEL_WARNING: &str = "Cancellation is best-effort until the device commits";

const MAX_KEY_FILE_BYTES: u64 = 4096;
const KEY_ENVELOPE_VERSION: u32 = 1;
const KEY_ENVELOPE_KDF: &str = "pbkdf2-hmac-sha256";
const KEY_ENVELOPE_CIPHER: &str = "aes-256-gcm";
const MIN_PBKDF2_ITERATIONS: u32 = 210_000;
const MAX_PBKDF2_ITERATIONS: u32 = 10_000_000;
const DEFAULT_PBKDF2_ITERATIONS: u32 = 210_000;
const SALT_BYTES: usize = 16;
const NONCE_BYTES: usize = 12;
const AES_256_KEY_BYTES: usize = 32;
const GCM_TAG_BYTES: usize = 16;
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
        self.0.zeroize();
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SealedKeyEnvelope {
    version: u32,
    kdf: String,
    iterations: u32,
    cipher: String,
    salt: String,
    nonce: String,
    public_key: String,
    ciphertext: String,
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
    Acked,
    Expired,
    ProviderRejected,
    Gone,
    Cancelled,
    Failed,
    Unknown,
}

impl DeliveryState {
    pub fn parse(value: &str) -> Result<Self, String> {
        match value {
            "queued" => Ok(Self::Queued),
            "accepted_by_provider" => Ok(Self::AcceptedByProvider),
            "acked" => Ok(Self::Acked),
            "expired" => Ok(Self::Expired),
            "provider_rejected" => Ok(Self::ProviderRejected),
            "gone" => Ok(Self::Gone),
            "cancelled" => Ok(Self::Cancelled),
            "failed" => Ok(Self::Failed),
            "unknown" => Ok(Self::Unknown),
            other => Err(format!("Unknown recovery delivery state {other:?}")),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::AcceptedByProvider => "accepted_by_provider",
            Self::Acked => "acked",
            Self::Expired => "expired",
            Self::ProviderRejected => "provider_rejected",
            Self::Gone => "gone",
            Self::Cancelled => "cancelled",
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
            Self::Acked => "CollieSocket reported a device reply. This does not verify completion.",
            Self::Expired => "Expired before the push provider accepted it.",
            Self::ProviderRejected => "Rejected by the push provider (HTTP 401/403).",
            Self::Gone => "Push address is gone (HTTP 404/410) — device route marked stale.",
            Self::Cancelled => {
                "Cancelled on CollieSocket relay. Cancellation is best-effort until the device commits."
            }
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
    #[serde(default)]
    pub erase_only: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecoveryOptInReceipt {
    pub protocol: String,
    pub account_id: String,
    pub receiver_id: String,
    pub product: String,
    pub installation_id: String,
    pub enrollment_generation: u64,
    pub controller_public_key: String,
    pub device_public_key: String,
    pub device_signature: String,
    pub erase_allowed: bool,
    pub erase_after_unlink_consented: bool,
    pub reachability: String,
    pub capabilities: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecoveryCommandParams {
    pub account_id: Option<String>,
    pub receiver_id: Option<String>,
    pub product: String,
    pub installation_id: String,
    pub enrollment_generation: u64,
    pub delivery_mode: DeliveryMode,
    pub ttl_seconds: Option<i64>,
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
    pub delivery_mode: Option<String>,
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
    /// The relay reports the outcome. Pack has no independently verified device signature here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ack_outcome: Option<String>,
    #[serde(default)]
    pub wipe_completion_verified: bool,
    pub device_receipt_verified: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecoveryReceiptEnrollResult {
    pub receipt: RecoveryOptInReceipt,
    pub device_fingerprint: String,
    pub relay_confirmed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grant_revision: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecoveryCancelResult {
    pub command_id: String,
    pub cancelled_on_relay: bool,
    pub device_cancelled_verified: bool,
    pub warning: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RecoveryReachability {
    Armed,
    Unreachable,
    Unsupported,
}

impl RecoveryReachability {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Armed => "armed",
            Self::Unreachable => "unreachable",
            Self::Unsupported => "unsupported",
        }
    }

    pub fn summary(self) -> &'static str {
        match self {
            Self::Armed => {
                "CollieSocket recorded a check from this phone for its current enrollment. Delivery is not guaranteed."
            }
            Self::Unreachable => {
                "No confirmed recovery check is available for this phone."
            }
            Self::Unsupported => {
                "Recovery is not configured for this phone."
            }
        }
    }
}

/// Evaluate recovery reachability given only a port and origin (without enrolled
/// receipt state).
///
/// Returns `Unsupported` when `recovery_port` or `recovery_origin` is unset or non-HTTPS,
/// and `Unreachable` otherwise. Never claims `Armed` without a recorded
/// phone-authenticated check from an enrolled receipt.
pub fn recovery_reachability(
    recovery_port: Option<u16>,
    recovery_origin: Option<&str>,
) -> RecoveryReachability {
    recovery_reachability_with_timeout(recovery_port, recovery_origin, Duration::from_secs(2))
}

pub fn recovery_reachability_with_timeout(
    recovery_port: Option<u16>,
    recovery_origin: Option<&str>,
    _timeout: Duration,
) -> RecoveryReachability {
    let Some(_port) = recovery_port.filter(|&port| port != 0) else {
        return RecoveryReachability::Unsupported;
    };
    let Some(raw_origin) = recovery_origin.map(str::trim).filter(|s| !s.is_empty()) else {
        return RecoveryReachability::Unsupported;
    };
    if crate::remote::https_origin(raw_origin).is_err() {
        return RecoveryReachability::Unsupported;
    }
    RecoveryReachability::Unreachable
}

/// Parse an explicit `recovery_port = <port>` from `colliesocket/config.toml` text.
pub fn parse_configured_recovery_port(config_toml: &str) -> Option<u16> {
    for line in config_toml.lines() {
        let stripped = line.split('#').next().unwrap_or("").trim();
        let Some((key, value)) = stripped.split_once('=') else {
            continue;
        };
        if key.trim() == "recovery_port" {
            return value.trim().parse::<u16>().ok().filter(|&p| p != 0);
        }
    }
    None
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct RecoveryEndpoint {
    pub origin: String,
    pub port: u16,
}

impl RecoveryEndpoint {
    fn validated(self) -> Result<Self, String> {
        use crate::paths::{
            BARKUP_PORT, COLLIESOCKET_PORT, COLLIESOCKET_READY_PORT, PUBLIC_WHISTLE_PORT,
            WHISTLE_PORT,
        };
        if matches!(
            self.port,
            WHISTLE_PORT
                | PUBLIC_WHISTLE_PORT
                | BARKUP_PORT
                | COLLIESOCKET_PORT
                | COLLIESOCKET_READY_PORT
                | 18090
        ) {
            return Err("Choose a port that Pack does not already use.".into());
        }
        if self.port < 1024 {
            return Err("Choose a loopback port from 1024 to 65535.".into());
        }
        Ok(Self {
            origin: crate::remote::https_origin(&self.origin)?,
            port: self.port,
        })
    }
}

pub fn recovery_endpoint(dirs: &Dirs) -> Result<Option<RecoveryEndpoint>, String> {
    let path = dirs.recovery_dir().join("endpoint.json");
    if !path.try_exists().map_err(|e| e.to_string())? {
        return Ok(None);
    }
    let bytes = read_private_bounded_file(&path, "Missing recovery settings", "Recovery settings")?;
    let endpoint: RecoveryEndpoint =
        serde_json::from_slice(&bytes).map_err(|_| "Invalid recovery settings")?;
    endpoint.validated().map(Some)
}

pub fn configure_endpoint(dirs: &Dirs, endpoint: Option<RecoveryEndpoint>) -> Result<(), String> {
    let path = dirs.recovery_dir().join("endpoint.json");
    if let Some(endpoint) = endpoint {
        let bytes = serde_json::to_vec(&endpoint.validated()?).map_err(|e| e.to_string())?;
        crate::private::directory(&dirs.recovery_dir()).map_err(|e| e.to_string())?;
        crate::remote::write_private(&path, &bytes)
    } else {
        match fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e.to_string()),
        }
    }
}

// The notification origin need not forward recovery requests.
pub fn configured_recovery_origin(dirs: &Dirs, explicit_origin: Option<&str>) -> Option<String> {
    match explicit_origin {
        Some(raw) => crate::remote::https_origin(raw).ok(),
        None => recovery_endpoint(dirs).ok().flatten().map(|e| e.origin),
    }
}

/// Configuration alone cannot establish that any particular phone has checked in.
pub fn recovery_reachability_for_dirs(
    dirs: &Dirs,
    recovery_origin: Option<&str>,
) -> RecoveryReachability {
    recovery_reachability_for_dirs_with_timeout(dirs, recovery_origin, Duration::from_secs(2))
}

pub fn recovery_reachability_for_dirs_with_timeout(
    dirs: &Dirs,
    recovery_origin: Option<&str>,
    timeout: Duration,
) -> RecoveryReachability {
    let port = fs::read_to_string(dirs.colliesocket_config())
        .ok()
        .and_then(|text| parse_configured_recovery_port(&text));
    recovery_reachability_with_timeout(port, recovery_origin, timeout)
}

pub(crate) fn unix_now() -> i64 {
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

fn envelope_aad(
    version: u32,
    iterations: u32,
    salt: &[u8; SALT_BYTES],
    nonce: &[u8; NONCE_BYTES],
    pk: &[u8; PUBLIC_KEY_BYTES],
) -> Vec<u8> {
    let mut aad = Vec::with_capacity(24 + 4 + 4 + SALT_BYTES + NONCE_BYTES + PUBLIC_KEY_BYTES);
    aad.extend_from_slice(b"COLLIEPACK-OWNER-KEY-V1\0");
    aad.extend_from_slice(&version.to_be_bytes());
    aad.extend_from_slice(&iterations.to_be_bytes());
    aad.extend_from_slice(salt);
    aad.extend_from_slice(nonce);
    aad.extend_from_slice(pk);
    aad
}

fn seal_seed(
    seed: &OwnerSeed,
    pk: &[u8; PUBLIC_KEY_BYTES],
    passphrase: &str,
) -> Result<Zeroizing<String>, String> {
    if passphrase.is_empty() {
        return Err("Recovery key passphrase must not be empty.".into());
    }
    let rng = SystemRandom::new();
    let mut salt = [0u8; SALT_BYTES];
    let mut nonce = [0u8; NONCE_BYTES];
    rng.fill(&mut salt)
        .map_err(|_| "Cannot generate random salt for owner recovery key.".to_string())?;
    rng.fill(&mut nonce)
        .map_err(|_| "Cannot generate random nonce for owner recovery key.".to_string())?;

    let iterations = NonZeroU32::new(DEFAULT_PBKDF2_ITERATIONS).expect("non-zero iterations");
    let mut wrapping_key = Zeroizing::new([0u8; AES_256_KEY_BYTES]);
    pbkdf2::derive(
        pbkdf2::PBKDF2_HMAC_SHA256,
        iterations,
        &salt,
        passphrase.as_bytes(),
        &mut *wrapping_key,
    );

    let unbound = UnboundKey::new(&aead::AES_256_GCM, &*wrapping_key)
        .map_err(|_| "Cannot initialize AES-256-GCM key for owner recovery key.".to_string())?;
    let sealing_key = LessSafeKey::new(unbound);
    drop(wrapping_key);

    let aad = envelope_aad(
        KEY_ENVELOPE_VERSION,
        DEFAULT_PBKDF2_ITERATIONS,
        &salt,
        &nonce,
        pk,
    );
    let mut in_out = Zeroizing::new(Vec::with_capacity(SEED_BYTES + GCM_TAG_BYTES));
    in_out.extend_from_slice(&seed.0);
    sealing_key
        .seal_in_place_append_tag(
            Nonce::assume_unique_for_key(nonce),
            Aad::from(&aad),
            &mut *in_out,
        )
        .map_err(|_| "Cannot encrypt owner recovery key.".to_string())?;

    let envelope = SealedKeyEnvelope {
        version: KEY_ENVELOPE_VERSION,
        kdf: KEY_ENVELOPE_KDF.into(),
        iterations: DEFAULT_PBKDF2_ITERATIONS,
        cipher: KEY_ENVELOPE_CIPHER.into(),
        salt: b64url_encode(&salt),
        nonce: b64url_encode(&nonce),
        public_key: b64url_encode(pk),
        ciphertext: b64url_encode(&in_out),
    };
    let mut json = serde_json::to_string_pretty(&envelope)
        .map_err(|e| format!("Cannot serialize sealed owner recovery key: {e}"))?;
    json.push('\n');
    Ok(Zeroizing::new(json))
}

fn read_private_bounded_file(
    path: &Path,
    not_found_msg: &str,
    label: &str,
) -> Result<Zeroizing<Vec<u8>>, String> {
    let mut buf = Zeroizing::new(Vec::new());
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
        let file = fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK)
            .open(path)
            .map_err(|e| {
                if e.kind() == ErrorKind::NotFound {
                    not_found_msg.to_owned()
                } else {
                    format!("Cannot open {label}: {e}")
                }
            })?;
        let meta = file
            .metadata()
            .map_err(|e| format!("Cannot inspect {label}: {e}"))?;
        if !meta.is_file()
            || meta.uid() != unsafe { libc::geteuid() }
            || meta.nlink() != 1
            || (meta.mode() & 0o7777) != 0o600
        {
            return Err(format!(
                "{label} must be a mode-0600 regular file owned by this user."
            ));
        }
        file.take(MAX_KEY_FILE_BYTES + 1)
            .read_to_end(&mut buf)
            .map_err(|e| format!("Cannot read {label}: {e}"))?;
    }
    #[cfg(windows)]
    {
        let file = collie_windows_private_files::open_file(path, false)
            .map_err(|_| format!("Cannot securely open {label}."))?;
        file.take(MAX_KEY_FILE_BYTES + 1)
            .read_to_end(&mut buf)
            .map_err(|e| format!("Cannot read {label}: {e}"))?;
    }

    if buf.len() as u64 > MAX_KEY_FILE_BYTES {
        return Err(format!("{label} file is too large."));
    }
    Ok(buf)
}

fn read_private_key_file(path: &Path) -> Result<Zeroizing<Vec<u8>>, String> {
    read_private_bounded_file(
        path,
        "Owner recovery key not found. Generate one first.",
        "Owner recovery key",
    )
}

struct ParsedEnvelope {
    version: u32,
    iterations: u32,
    salt: [u8; SALT_BYTES],
    nonce: [u8; NONCE_BYTES],
    public_key: [u8; PUBLIC_KEY_BYTES],
    ciphertext: Vec<u8>,
}

fn decode_fixed<const N: usize>(value: &str, label: &str) -> Result<[u8; N], String> {
    let raw = b64url_decode_canonical(value)
        .map_err(|_| format!("Owner recovery key {label} is malformed."))?;
    raw.try_into()
        .map_err(|_| format!("Owner recovery key {label} has an invalid length."))
}

fn parse_sealed_envelope(bytes: &[u8]) -> Result<ParsedEnvelope, String> {
    let text = std::str::from_utf8(bytes)
        .map_err(|_| "Owner recovery key is not valid UTF-8.".to_string())?;
    let env: SealedKeyEnvelope = serde_json::from_str(text).map_err(|_| {
        "Owner recovery key is malformed or uses an unsupported unencrypted format; recreate it with keygen --replace."
            .to_string()
    })?;
    if env.version != KEY_ENVELOPE_VERSION {
        return Err(format!(
            "Unsupported owner recovery key envelope version {}.",
            env.version
        ));
    }
    if env.kdf != KEY_ENVELOPE_KDF {
        return Err("Unsupported owner recovery key KDF.".into());
    }
    if env.cipher != KEY_ENVELOPE_CIPHER {
        return Err("Unsupported owner recovery key cipher.".into());
    }
    if !(MIN_PBKDF2_ITERATIONS..=MAX_PBKDF2_ITERATIONS).contains(&env.iterations) {
        return Err("Owner recovery key PBKDF2 iteration count is out of allowed bounds.".into());
    }
    let salt: [u8; SALT_BYTES] = decode_fixed(&env.salt, "salt")?;
    let nonce: [u8; NONCE_BYTES] = decode_fixed(&env.nonce, "nonce")?;
    let public_key: [u8; PUBLIC_KEY_BYTES] = decode_fixed(&env.public_key, "public_key")?;
    let ciphertext = b64url_decode_canonical(&env.ciphertext)
        .map_err(|_| "Owner recovery key ciphertext is malformed.".to_string())?;
    if ciphertext.len() != SEED_BYTES + GCM_TAG_BYTES {
        return Err("Owner recovery key ciphertext has an invalid length.".into());
    }
    Ok(ParsedEnvelope {
        version: env.version,
        iterations: env.iterations,
        salt,
        nonce,
        public_key,
        ciphertext,
    })
}

fn unseal_seed(path: &Path, passphrase: &str) -> Result<OwnerSeed, String> {
    if passphrase.is_empty() {
        return Err("Recovery key passphrase must not be empty.".into());
    }
    let buf = read_private_key_file(path)?;
    let parsed = parse_sealed_envelope(&buf)?;
    drop(buf);

    let iterations = NonZeroU32::new(parsed.iterations).ok_or("Invalid PBKDF2 iteration count.")?;
    let mut wrapping_key = Zeroizing::new([0u8; AES_256_KEY_BYTES]);
    pbkdf2::derive(
        pbkdf2::PBKDF2_HMAC_SHA256,
        iterations,
        &parsed.salt,
        passphrase.as_bytes(),
        &mut *wrapping_key,
    );

    let unbound = UnboundKey::new(&aead::AES_256_GCM, &*wrapping_key)
        .map_err(|_| "Cannot initialize AES-256-GCM key for owner recovery key.".to_string())?;
    let opening_key = LessSafeKey::new(unbound);
    drop(wrapping_key);

    let aad = envelope_aad(
        parsed.version,
        parsed.iterations,
        &parsed.salt,
        &parsed.nonce,
        &parsed.public_key,
    );
    let mut ct_buf = Zeroizing::new(parsed.ciphertext);
    let plaintext = opening_key
        .open_in_place(
            Nonce::assume_unique_for_key(parsed.nonce),
            Aad::from(&aad),
            &mut ct_buf,
        )
        .map_err(|_| {
            "Invalid recovery key passphrase or corrupted owner recovery key.".to_string()
        })?;
    if plaintext.len() != SEED_BYTES {
        return Err("Decrypted owner recovery seed has an invalid length.".into());
    }
    let mut seed_bytes = [0u8; SEED_BYTES];
    seed_bytes.copy_from_slice(plaintext);
    drop(ct_buf);

    let seed = OwnerSeed(seed_bytes);
    if public_key_from_seed(&seed.0) != parsed.public_key {
        return Err("Decrypted owner recovery seed does not match envelope public key.".into());
    }
    Ok(seed)
}

/// Read the local owner public key and human-comparable fingerprint if generated.
/// Never returns the private signing seed or requires the passphrase.
pub fn key_info(dirs: &Dirs) -> Result<Option<KeyInfo>, String> {
    let key_path = dirs.recovery_key();
    match fs::symlink_metadata(&key_path) {
        Ok(_) => {
            let buf = read_private_key_file(&key_path)?;
            let parsed = parse_sealed_envelope(&buf)?;
            Ok(Some(key_info_from_public(&parsed.public_key)))
        }
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("Cannot inspect owner recovery key: {e}")),
    }
}

/// Read the local owner public key and fingerprint, failing if no key exists yet.
pub fn fingerprint(dirs: &Dirs) -> Result<KeyInfo, String> {
    let buf = read_private_key_file(&dirs.recovery_key())?;
    let parsed = parse_sealed_envelope(&buf)?;
    Ok(key_info_from_public(&parsed.public_key))
}

/// Generate a passphrase-sealed local owner Ed25519 signing key in
/// `dirs.recovery_key()` (`0600` inside a `0700` directory).
/// Returns only the public key and fingerprint.
pub fn keygen(dirs: &Dirs, passphrase: &str, replace: bool) -> Result<KeyInfo, String> {
    if passphrase.is_empty() {
        return Err("Recovery key passphrase must not be empty.".into());
    }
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
    let sealed = seal_seed(&seed, &pk, passphrase)?;
    drop(seed);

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
            file.write_all(sealed.as_bytes())?;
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
            file.write_all(sealed.as_bytes())?;
            file.sync_all()?;
            Ok(())
        })()
    };

    write_result.map_err(|e| format!("Cannot save owner recovery key: {e}"))?;
    Ok(key_info_from_public(&pk))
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

fn recovery_grant_path(dirs: &Dirs, account_id: &str, receiver_id: &str) -> std::path::PathBuf {
    dirs.recovery_grants_dir()
        .join(format!("{account_id}_{receiver_id}.json"))
}

fn verify_recovery_receipt_bytes(
    dirs: &Dirs,
    receipt_bytes: &[u8],
) -> Result<RecoveryOptInReceipt, String> {
    let receipt = parse_device_receipt(receipt_bytes)?;
    let local_key = key_info(dirs)?.ok_or_else(|| {
        "Create a local owner recovery key on this computer before enrolling a recovery receipt."
            .to_string()
    })?;
    if receipt.controller_public_key != local_key.public_key {
        return Err(
            "Recovery opt-in receipt controller public key does not match this computer's owner recovery key."
                .into(),
        );
    }

    Ok(receipt)
}

fn parse_device_receipt(receipt_bytes: &[u8]) -> Result<RecoveryOptInReceipt, String> {
    if receipt_bytes.len() > 3072 {
        return Err("Recovery opt-in receipt is too large.".into());
    }
    let text = std::str::from_utf8(receipt_bytes)
        .map_err(|_| "Recovery opt-in receipt is not valid UTF-8.".to_string())?;
    let receipt: RecoveryOptInReceipt = serde_json::from_str(text)
        .map_err(|_| "Recovery opt-in receipt is malformed.".to_string())?;
    if receipt.protocol != colliesocket_recovery::PROTOCOL_DISCRIMINANT {
        return Err("Recovery opt-in receipt has an unsupported protocol.".into());
    }
    if !receipt
        .capabilities
        .iter()
        .any(|c| c == colliesocket_recovery::PROTOCOL_DISCRIMINANT)
    {
        return Err("Recovery opt-in receipt is missing remote-control/v1 capability.".into());
    }
    let acct_b = parse_uuidv4(&receipt.account_id)
        .map_err(|_| "Recovery opt-in receipt account_id must be a valid UUIDv4.".to_string())?;
    let recv_b = parse_uuidv4(&receipt.receiver_id)
        .map_err(|_| "Recovery opt-in receipt receiver_id must be a valid UUIDv4.".to_string())?;
    let inst_b = parse_uuidv4(&receipt.installation_id).map_err(|_| {
        "Recovery opt-in receipt installation_id must be a valid UUIDv4.".to_string()
    })?;
    if receipt.enrollment_generation < 1 {
        return Err("Recovery opt-in receipt enrollment_generation must be >= 1.".into());
    }
    if !matches!(
        receipt.reachability.as_str(),
        "armed" | "unreachable" | "unsupported"
    ) {
        return Err("Recovery opt-in receipt has an invalid reachability value.".into());
    }
    if receipt.erase_after_unlink_consented && !receipt.erase_allowed {
        return Err("Recovery opt-in receipt cannot consent to post-unlink erase when erase_allowed is false.".into());
    }

    let ctrl_pk: [u8; PUBLIC_KEY_BYTES] =
        decode_fixed(&receipt.controller_public_key, "controller_public_key")?;
    let dev_pk: [u8; PUBLIC_KEY_BYTES] =
        decode_fixed(&receipt.device_public_key, "device_public_key")?;
    let dev_sig: [u8; SIGNATURE_BYTES] =
        decode_fixed(&receipt.device_signature, "device_signature")?;

    let transcript = encode_receipt_transcript(
        &acct_b,
        &recv_b,
        &receipt.product,
        &inst_b,
        receipt.enrollment_generation,
        &ctrl_pk,
        receipt.erase_allowed,
        receipt.erase_after_unlink_consented,
        &receipt.reachability,
    )
    .map_err(|e| {
        format!(
            "Recovery opt-in receipt transcript is invalid ({}).",
            e.code()
        )
    })?;
    verify_bytes(&dev_pk, &transcript, &dev_sig)
        .map_err(|_| "Recovery opt-in receipt has an invalid device signature.".to_string())?;

    Ok(receipt)
}

fn validate_receipt_for_save(
    dirs: &Dirs,
    receipt_bytes: &[u8],
) -> Result<RecoveryOptInReceipt, String> {
    let receipt = verify_recovery_receipt_bytes(dirs, receipt_bytes)?;
    let dest = recovery_grant_path(dirs, &receipt.account_id, &receipt.receiver_id);
    if fs::symlink_metadata(&dest).is_ok() {
        let existing_bytes =
            read_private_bounded_file(&dest, "Recovery grant not found.", "Recovery opt-in grant")?;
        if let Ok(existing) = verify_recovery_receipt_bytes(dirs, &existing_bytes) {
            if receipt.enrollment_generation < existing.enrollment_generation {
                return Err(
                    "Recovery opt-in receipt enrollment generation cannot roll back.".into(),
                );
            }
            if receipt.enrollment_generation == existing.enrollment_generation
                && (receipt.controller_public_key != existing.controller_public_key
                    || receipt.device_public_key != existing.device_public_key
                    || receipt.installation_id != existing.installation_id
                    || receipt.product != existing.product
                    || receipt.erase_allowed != existing.erase_allowed
                    || receipt.erase_after_unlink_consented
                        != existing.erase_after_unlink_consented)
            {
                return Err(
                    "Recovery opt-in receipt cannot change identity, key, or consent within the same enrollment generation."
                        .into(),
                );
            }
        }
    }
    Ok(receipt)
}

/// Verify and persist a device-signed `remote-control/v1` opt-in receipt under
/// `dirs.recovery_grants_dir()` (`0600` inside `0700`).
pub fn save_verified_recovery_receipt(
    dirs: &Dirs,
    receipt_bytes: &[u8],
) -> Result<RecoveryOptInReceipt, String> {
    let receipt = validate_receipt_for_save(dirs, receipt_bytes)?;
    write_verified_recovery_receipt(dirs, &receipt)?;
    Ok(receipt)
}

fn write_verified_recovery_receipt(
    dirs: &Dirs,
    receipt: &RecoveryOptInReceipt,
) -> Result<(), String> {
    crate::private::directory(&dirs.recovery_dir())
        .map_err(|e| format!("Cannot create recovery directory: {e}"))?;
    let grants_dir = dirs.recovery_grants_dir();
    crate::private::directory(&grants_dir)
        .map_err(|e| format!("Cannot create recovery grants directory: {e}"))?;

    let dest = recovery_grant_path(dirs, &receipt.account_id, &receipt.receiver_id);
    let serialized = serde_json::to_string(receipt)
        .map_err(|e| format!("Cannot serialize verified recovery receipt: {e}"))?;

    let tmp_name = format!(
        "{}_{}.json.tmp-{}-{}",
        receipt.account_id,
        receipt.receiver_id,
        std::process::id(),
        format_uuidv4(&random_uuidv4())
    );
    let tmp_path = grants_dir.join(tmp_name);
    let res = (|| -> std::io::Result<()> {
        let mut file = crate::private::file_options()
            .create_new(true)
            .open(&tmp_path)?;
        file.write_all(serialized.as_bytes())?;
        file.sync_all()?;
        drop(file);
        fs::rename(&tmp_path, &dest)?;
        Ok(())
    })();
    if res.is_err() {
        let _ = fs::remove_file(&tmp_path);
    }
    res.map_err(|e| format!("Cannot save verified recovery receipt: {e}"))?;
    Ok(())
}

/// Verify a device-signed `remote-control/v1` opt-in receipt, forward it to
/// `colliesocket recovery confirm-grant --stdin` when relay config is present,
/// and persist the verified local grant via [`save_verified_recovery_receipt`].
pub fn enroll_recovery_receipt(
    dirs: &Dirs,
    receipt_bytes: &[u8],
) -> Result<RecoveryReceiptEnrollResult, String> {
    let bins = Bins::locate();
    enroll_recovery_receipt_with(dirs, &bins, receipt_bytes)
}

/// Same as [`enroll_recovery_receipt`], using explicit sidecar binary paths.
pub fn enroll_recovery_receipt_with(
    dirs: &Dirs,
    bins: &Bins,
    receipt_bytes: &[u8],
) -> Result<RecoveryReceiptEnrollResult, String> {
    let validated = validate_receipt_for_save(dirs, receipt_bytes)?;
    let dev_pk: [u8; PUBLIC_KEY_BYTES] =
        decode_fixed(&validated.device_public_key, "device_public_key")?;
    let device_fingerprint = public_key_fingerprint(&dev_pk);

    let (relay_confirmed, grant_revision) = if dirs.colliesocket_config().is_file() {
        let relay_env = crate::supervisor::relay_env_for_dirs(dirs);
        let (status, out, err) = enrollment::run_with_input(
            crate::process::colliesocket_command(&bins.colliesocket)
                .arg("-c")
                .arg(dirs.colliesocket_config())
                .args(["recovery", "confirm-grant", "--stdin"])
                .envs(relay_env),
            STATUS_TIMEOUT,
            Some(receipt_bytes),
        )?;
        if !status.success() {
            let code = parse_colliesocket_error(&out, &err);
            return Err(format_relay_error(code.as_deref(), &out, &err));
        }
        let value: Value = serde_json::from_str(out.trim()).map_err(|_| {
            "CollieSocket returned an invalid recovery grant confirmation receipt.".to_string()
        })?;
        if value["status"].as_str() != Some("confirmed") {
            return Err("CollieSocket did not confirm the recovery grant.".into());
        }
        (true, value["grant_revision"].as_u64())
    } else {
        (false, None)
    };

    let receipt = save_verified_recovery_receipt(dirs, receipt_bytes)?;
    Ok(RecoveryReceiptEnrollResult {
        receipt,
        device_fingerprint,
        relay_confirmed,
        grant_revision,
    })
}

/// Remove a locally cached verified recovery grant for `(account_id, receiver_id)`.
pub fn revoke_local_recovery_grant(
    dirs: &Dirs,
    account_id: &str,
    receiver_id: &str,
) -> Result<bool, String> {
    if parse_uuidv4(account_id).is_err() || parse_uuidv4(receiver_id).is_err() {
        return Err("Account ID and receiver ID must be valid UUIDv4 values.".into());
    }
    let path = recovery_grant_path(dirs, account_id, receiver_id);
    match fs::remove_file(&path) {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(false),
        Err(e) => Err(format!("Cannot remove local recovery grant: {e}")),
    }
}

fn read_verified_grant(
    dirs: &Dirs,
    account_id: &str,
    receiver_id: &str,
) -> Result<Option<RecoveryOptInReceipt>, String> {
    let grant = read_device_grant(dirs, account_id, receiver_id)?;
    let owner = key_info(dirs)?;
    Ok(grant.filter(|r| {
        owner
            .as_ref()
            .is_some_and(|key| key.public_key == r.controller_public_key)
    }))
}

// A rotated controller can still inspect and cancel old requests. Signing
// always takes the stricter read_verified_grant path above.
fn read_device_grant(
    dirs: &Dirs,
    account_id: &str,
    receiver_id: &str,
) -> Result<Option<RecoveryOptInReceipt>, String> {
    if parse_uuidv4(account_id).is_err() || parse_uuidv4(receiver_id).is_err() {
        return Ok(None);
    }
    let path = recovery_grant_path(dirs, account_id, receiver_id);
    match fs::symlink_metadata(&path) {
        Ok(_) => {}
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("Cannot inspect recovery grant: {e}")),
    }
    let bytes =
        read_private_bounded_file(&path, "Recovery grant not found.", "Recovery opt-in grant")?;
    let receipt = parse_device_receipt(&bytes)?;
    if receipt.account_id != account_id || receipt.receiver_id != receiver_id {
        return Err("Recovery opt-in grant identity does not match filename.".into());
    }
    Ok(Some(receipt))
}

fn read_consented_unlinked_erase_grant(
    dirs: &Dirs,
    account_id: &str,
    receiver_id: &str,
) -> Result<Option<RecoveryOptInReceipt>, String> {
    Ok(read_verified_grant(dirs, account_id, receiver_id)?
        .filter(|r| r.erase_allowed && r.erase_after_unlink_consented))
}

/// Check whether `(account_id, receiver_id)` has a cryptographically verified local
/// recovery opt-in receipt permitting erase-only recovery after messaging unlink.
pub fn has_consented_unlinked_erase_grant(
    dirs: &Dirs,
    account_id: &str,
    receiver_id: &str,
) -> Result<bool, String> {
    Ok(read_consented_unlinked_erase_grant(dirs, account_id, receiver_id)?.is_some())
}

fn list_grants(dirs: &Dirs, for_display: bool) -> Result<Vec<RecoveryOptInReceipt>, String> {
    let grants_dir = dirs.recovery_grants_dir();
    let entries = match fs::read_dir(&grants_dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(format!("Cannot inspect recovery grants directory: {e}")),
    };
    let mut names = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|e| format!("Cannot read recovery grants directory: {e}"))?;
        let name = entry.file_name();
        let Some(name_str) = name.to_str() else {
            continue;
        };
        if name_str.ends_with(".json") {
            names.push(name_str.to_owned());
        }
    }
    names.sort();
    let mut out = Vec::new();
    for name_str in names {
        let stem = name_str.trim_end_matches(".json");
        let Some((acct, recv)) = stem.split_once('_') else {
            continue;
        };
        let entry = if for_display {
            // A damaged file must not hide cancellation on other installations.
            read_device_grant(dirs, acct, recv).unwrap_or_default()
        } else {
            read_verified_grant(dirs, acct, recv)?
        };
        if let Some(grant) = entry {
            out.push(grant);
        }
    }
    Ok(out)
}

/// Validate target selection like [`validate_target`], keeping strict active-v4
/// rules for unenrolled devices while allowing previously consented `erase_only`
/// installations (`has_consented_unlinked_erase_grant`) to remain selectable
/// with `erase_only = true` after the messaging receiver disappears.
pub fn validate_target_for_dirs(
    dirs: &Dirs,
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
    let distinct_accounts: BTreeSet<&str> = devices
        .iter()
        .filter_map(|d| d.account_id.as_deref())
        .filter(|id| !id.is_empty())
        .collect();
    if distinct_accounts.len() > 1 && (account_id.is_none() || receiver_id.is_none()) {
        return Err("Multi-account enrollments are not supported for remote recovery yet.".into());
    }

    match validate_target(devices, devices_verified, account_id, receiver_id) {
        Ok(target) => Ok(target),
        Err(active_err) => {
            if active_err.contains("ambiguous") {
                return Err(active_err);
            }
            let grants: Vec<_> = list_grants(dirs, false)?
                .into_iter()
                .filter(|g| g.erase_allowed && g.erase_after_unlink_consented)
                .collect();
            let mut all_accounts: BTreeSet<String> =
                distinct_accounts.iter().map(|s| (*s).to_owned()).collect();
            for g in &grants {
                all_accounts.insert(g.account_id.clone());
            }
            if all_accounts.len() > 1 && (account_id.is_none() || receiver_id.is_none()) {
                return Err(
                    "Multi-account enrollments are not supported for remote recovery yet.".into(),
                );
            }
            let matching_grants: Vec<&RecoveryOptInReceipt> = grants
                .iter()
                .filter(|g| account_id.is_none_or(|a| g.account_id == a))
                .filter(|g| receiver_id.is_none_or(|r| g.receiver_id == r))
                .collect();
            if matching_grants.is_empty() {
                return Err(active_err);
            }
            if matching_grants.len() > 1 {
                return Err(
                    "Target is ambiguous: multiple unlinked erase-only recovery grants exist. Specify a receiver ID."
                        .into(),
                );
            }
            let grant = matching_grants[0];
            let matching_device = devices.iter().find(|d| {
                d.account_id.as_deref() == Some(grant.account_id.as_str())
                    && d.receiver_id.as_deref() == Some(grant.receiver_id.as_str())
            });
            if let Some(dev) = matching_device {
                if dev.mode != "encrypted_v4" {
                    return Err(active_err);
                }
            }
            Ok(ValidatedTarget {
                account_id: grant.account_id.clone(),
                receiver_id: grant.receiver_id.clone(),
                label: matching_device
                    .and_then(|d| d.label.clone())
                    .or_else(|| grant.label.clone()),
                device_id: matching_device.and_then(|d| d.device_id),
                endpoint_origin: matching_device.and_then(|d| d.endpoint_origin.clone()),
                product: Some(grant.product.clone()),
                installation_id: Some(grant.installation_id.clone()),
                enrollment_generation: Some(grant.enrollment_generation),
                erase_only: true,
            })
        }
    }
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
    if distinct_accounts.len() > 1 && (account_id.is_none() || receiver_id.is_none()) {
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
        erase_only: false,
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
    passphrase: &str,
) -> Result<RecoveryDeliveryResult, String> {
    let bins = Bins::locate();
    sign_and_relay_with(dirs, &bins, None, Action::Lock, params, None, passphrase)
}

pub fn sign_and_relay_erase(
    dirs: &Dirs,
    params: RecoveryCommandParams,
    confirmation: &str,
    passphrase: &str,
) -> Result<RecoveryDeliveryResult, String> {
    let bins = Bins::locate();
    sign_and_relay_with(
        dirs,
        &bins,
        None,
        Action::Erase,
        params,
        Some(confirmation),
        passphrase,
    )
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
    passphrase: &str,
) -> Result<RecoveryDeliveryResult, String> {
    if passphrase.is_empty() {
        return Err("Recovery key passphrase must not be empty.".into());
    }
    if params.delivery_mode == DeliveryMode::UntilReconnect && action != Action::Erase {
        return Err(
            "Until-reconnect delivery is only allowed for erase commands (lock requires bounded_ttl)."
                .into(),
        );
    }

    let issued_at = unix_now();
    let expires_at = match params.delivery_mode {
        DeliveryMode::BoundedTtl => {
            let ttl = params.ttl_seconds.unwrap_or(3600);
            if !(1..=MAX_LIFETIME_SECONDS).contains(&ttl) {
                return Err(format!(
                    "Recovery command TTL must be between 1 and {MAX_LIFETIME_SECONDS} seconds (24 hours)."
                ));
            }
            issued_at
                .checked_add(ttl)
                .ok_or("Recovery expiry timestamp overflow.")?
        }
        DeliveryMode::UntilReconnect => {
            if params.ttl_seconds.is_some_and(|ttl| ttl != 0) {
                return Err(
                    "TTL cannot be set for until_reconnect delivery (expires_at is 0).".into(),
                );
            }
            0
        }
    };

    let install_bytes = parse_uuidv4(&params.installation_id)
        .map_err(|_| "Installation ID must be a valid lowercase UUIDv4.".to_string())?;
    let command_bytes = random_uuidv4();
    let command_id = format_uuidv4(&command_bytes);

    let cmd = Command::new_with_mode(
        action,
        params.delivery_mode,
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
        validate_target_for_dirs(
            dirs,
            devices,
            verified,
            params.account_id.as_deref(),
            params.receiver_id.as_deref(),
        )?
    } else {
        let fetched =
            enrollment::status(&bins.colliesocket, &dirs.colliesocket_config(), &relay_env);
        match fetched {
            Some(devices) => validate_target_for_dirs(
                dirs,
                &devices,
                true,
                params.account_id.as_deref(),
                params.receiver_id.as_deref(),
            )?,
            None => validate_target_for_dirs(dirs, &[], false, None, None)?,
        }
    };

    if target.erase_only && action != Action::Erase {
        return Err(
            "Target device has an erase-only recovery grant after messaging receiver removal; lock commands are rejected."
                .into(),
        );
    }
    if target.erase_only && params.delivery_mode != DeliveryMode::UntilReconnect {
        return Err(
            "Disconnected erase-only targets only support until_reconnect delivery; bounded_ttl commands are refused."
                .into(),
        );
    }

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

    // Messaging enrollment alone does not establish recovery consent.
    let receipt = read_verified_grant(dirs, &target.account_id, &target.receiver_id)?
        .ok_or("Enroll the phone's verified recovery receipt before sending a command.")?;
    if receipt.installation_id != params.installation_id
        || receipt.product != params.product
        || receipt.enrollment_generation != params.enrollment_generation
    {
        return Err("Recovery target does not match the verified phone enrollment.".into());
    }
    if action == Action::Erase
        && (!receipt.erase_allowed
            || (params.delivery_mode == DeliveryMode::UntilReconnect
                && !receipt.erase_after_unlink_consented))
    {
        return Err("The phone has not authorized this erase request.".into());
    }

    // Fresh local unlock: unseal seed only for this signing operation and drop immediately.
    let frame = sign_with_owner_key(dirs, passphrase, &cmd)?;
    let payload_bytes = encode_payload(&frame)
        .map_err(|e| format!("Cannot encode recovery envelope ({}).", e.code()))?;

    let (status, out, err) = enrollment::run_with_input(
        crate::process::colliesocket_command(&bins.colliesocket)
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
                delivery_mode: Some(params.delivery_mode.as_str().into()),
                product: Some(params.product),
                installation_id: Some(params.installation_id),
                enrollment_generation: Some(params.enrollment_generation),
                issued_at: Some(issued_at),
                expires_at: (params.delivery_mode == DeliveryMode::BoundedTtl)
                    .then_some(expires_at),
                state: DeliveryState::Failed,
                http_status: None,
                updated_at: Some(unix_now()),
                ack_outcome: None,
                wipe_completion_verified: false,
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
        delivery_mode: value["delivery_mode"]
            .as_str()
            .map(str::to_owned)
            .or_else(|| Some(params.delivery_mode.as_str().into())),
        product: Some(params.product),
        installation_id: Some(params.installation_id),
        enrollment_generation: Some(params.enrollment_generation),
        issued_at: Some(issued_at),
        expires_at: value["expires_at"]
            .as_i64()
            .filter(|&v| v > 0)
            .or((params.delivery_mode == DeliveryMode::BoundedTtl).then_some(expires_at)),
        state,
        http_status: value["http_status"]
            .as_u64()
            .and_then(|v| u16::try_from(v).ok()),
        updated_at: value["updated_at"].as_i64(),
        ack_outcome: None,
        wipe_completion_verified: false,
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
        crate::process::colliesocket_command(&bins.colliesocket)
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

    let ack_outcome = if state == DeliveryState::Acked {
        if value["command_id"].as_str() != Some(command_id) {
            return Err("CollieSocket returned a reply for a different command.".into());
        }
        match value["ack_outcome"].as_str() {
            Some(outcome @ ("accepted" | "rejected" | "failed" | "locked" | "erased")) => {
                Some(outcome.to_owned())
            }
            _ => return Err("CollieSocket returned an unknown device reply.".into()),
        }
    } else {
        None
    };

    Ok(RecoveryDeliveryResult {
        command_id: value["command_id"]
            .as_str()
            .unwrap_or(command_id)
            .to_owned(),
        account_id: value["account_id"].as_str().map(str::to_owned),
        receiver_id: value["receiver_id"].as_str().map(str::to_owned),
        action: value["action"].as_str().map(str::to_owned),
        delivery_mode: value["delivery_mode"].as_str().map(str::to_owned),
        product: None,
        installation_id: None,
        enrollment_generation: None,
        issued_at: value["issued_at"].as_i64(),
        expires_at: value["expires_at"].as_i64().filter(|&v| v > 0),
        state,
        http_status: value["http_status"]
            .as_u64()
            .and_then(|v| u16::try_from(v).ok()),
        updated_at: value["updated_at"].as_i64(),
        ack_outcome,
        wipe_completion_verified: false,
        device_receipt_verified: false,
        detail: None,
    })
}

/// Query read-only observed recovery grant status and reachability for one
/// specific `(account_id, receiver_id)` directly from CollieSocket.
/// Never derives `armed` from `receipt.reachability` or import time.
pub fn query_grant_status(
    dirs: &Dirs,
    account_id: &str,
    receiver_id: &str,
) -> Result<RecoveryReachability, String> {
    let bins = Bins::locate();
    query_grant_status_with(dirs, &bins, account_id, receiver_id)
}

pub fn query_grant_status_with(
    dirs: &Dirs,
    bins: &Bins,
    account_id: &str,
    receiver_id: &str,
) -> Result<RecoveryReachability, String> {
    Ok(query_target_status(dirs, bins, account_id, receiver_id)?.reachability)
}

pub fn query_target_status(
    dirs: &Dirs,
    bins: &Bins,
    account_id: &str,
    receiver_id: &str,
) -> Result<TargetStatus, String> {
    let Some(receipt) = read_device_grant(dirs, account_id, receiver_id)? else {
        return Ok(TargetStatus::unavailable());
    };
    target_status(dirs, bins, &receipt)
}

#[derive(Serialize)]
pub struct RecoveryTargetView {
    account_id: String,
    receiver_id: String,
    product: String,
    installation_id: String,
    enrollment_generation: u64,
    erase_allowed: bool,
    erase_after_unlink_consented: bool,
    #[serde(flatten)]
    status: TargetStatus,
}

/// List verified recovery installations independently of messaging enrollment.
pub fn recovery_targets(dirs: &Dirs, bins: &Bins) -> Result<Vec<RecoveryTargetView>, String> {
    list_grants(dirs, true)?
        .into_iter()
        .map(|r| {
            let status = target_status(dirs, bins, &r)?;
            Ok(RecoveryTargetView {
                account_id: r.account_id,
                receiver_id: r.receiver_id,
                product: r.product,
                installation_id: r.installation_id,
                enrollment_generation: r.enrollment_generation,
                erase_allowed: r.erase_allowed,
                erase_after_unlink_consented: r.erase_after_unlink_consented,
                status,
            })
        })
        .collect()
}

#[derive(Serialize)]
pub struct TargetStatus {
    pub reachability: RecoveryReachability,
    messaging_active: bool,
    unlinked: bool,
    pub pending: Vec<Value>,
}
impl TargetStatus {
    fn unavailable() -> Self {
        Self {
            reachability: RecoveryReachability::Unsupported,
            messaging_active: false,
            unlinked: false,
            pending: Vec::new(),
        }
    }
}

fn target_status(
    dirs: &Dirs,
    bins: &Bins,
    receipt: &RecoveryOptInReceipt,
) -> Result<TargetStatus, String> {
    let config_path = dirs.colliesocket_config();
    if !config_path.is_file() {
        return Ok(TargetStatus::unavailable());
    }
    let account_id = receipt.account_id.as_str();
    let receiver_id = receipt.receiver_id.as_str();
    let (status, out, _) = enrollment::run_with_input(
        crate::process::colliesocket_command(&bins.colliesocket)
            .arg("-c")
            .arg(config_path)
            .args([
                "recovery",
                "grant-status",
                "--account-id",
                account_id,
                "--receiver-id",
                receiver_id,
            ])
            .envs(crate::supervisor::relay_env_for_dirs(dirs)),
        STATUS_TIMEOUT,
        None,
    )?;
    if !status.success() {
        return Ok(TargetStatus::unavailable());
    }
    let value: Value = serde_json::from_str(out.trim())
        .map_err(|_| "CollieSocket returned an invalid recovery grant status.".to_string())?;
    if !matches_grant(receipt, &value) {
        return Ok(TargetStatus::unavailable());
    }
    let pending = value["pending"].as_array().cloned().unwrap_or_default();
    if !key_info(dirs)?.is_some_and(|key| key.public_key == receipt.controller_public_key) {
        return Ok(TargetStatus {
            pending,
            ..TargetStatus::unavailable()
        });
    }
    let unlinked = value["link_state"] == "unlinked";
    let mut reachability = observed_status(receipt, &value);
    if reachability == RecoveryReachability::Armed && value["listener_available"] != true {
        reachability = RecoveryReachability::Unreachable;
    }
    Ok(TargetStatus {
        reachability,
        unlinked,
        messaging_active: !unlinked && value["messaging_active"] == true,
        pending,
    })
}

fn matches_grant(receipt: &RecoveryOptInReceipt, value: &Value) -> bool {
    value["enrolled"] == true
        && value["revoked"] == false
        && value["account_id"] == receipt.account_id
        && value["receiver_id"] == receipt.receiver_id
        && value["installation_id"] == receipt.installation_id
        && value["product"] == receipt.product
        && value["enrollment_generation"] == receipt.enrollment_generation
        && value["erase_allowed"] == receipt.erase_allowed
        && value["erase_after_unlink_consented"] == receipt.erase_after_unlink_consented
        && match value["link_state"].as_str() {
            Some("linked") => true,
            Some("unlinked") => {
                receipt.erase_after_unlink_consented && value["scope"] == "erase_only"
            }
            _ => false,
        }
}

fn observed_status(receipt: &RecoveryOptInReceipt, value: &Value) -> RecoveryReachability {
    if !matches_grant(receipt, value) {
        return RecoveryReachability::Unsupported;
    }
    match value["reachability"].as_str() {
        Some("armed") => RecoveryReachability::Armed,
        Some("unreachable") => RecoveryReachability::Unreachable,
        _ => RecoveryReachability::Unsupported,
    }
}

pub fn recovery_cancel(dirs: &Dirs, command_id: &str) -> Result<RecoveryCancelResult, String> {
    let bins = Bins::locate();
    recovery_cancel_with(dirs, &bins, command_id)
}

pub fn recovery_cancel_with(
    dirs: &Dirs,
    bins: &Bins,
    command_id: &str,
) -> Result<RecoveryCancelResult, String> {
    if parse_uuidv4(command_id).is_err() {
        return Err("Command ID must be a valid lowercase UUIDv4.".into());
    }
    let (status, out, err) = enrollment::run_with_input(
        crate::process::colliesocket_command(&bins.colliesocket)
            .arg("-c")
            .arg(dirs.colliesocket_config())
            .args(["recovery", "cancel", "--command-id", command_id]),
        STATUS_TIMEOUT,
        None,
    )?;
    if !status.success() {
        let code = parse_colliesocket_error(&out, &err);
        return Err(format_relay_error(code.as_deref(), &out, &err));
    }
    let value: Value = serde_json::from_str(out.trim())
        .map_err(|_| "CollieSocket returned an invalid recovery cancel receipt.".to_string())?;
    let cancelled_on_relay = value["cancelled_on_relay"]
        .as_bool()
        .ok_or("CollieSocket recovery cancel receipt is missing cancelled_on_relay.")?;
    Ok(RecoveryCancelResult {
        command_id: value["command_id"]
            .as_str()
            .unwrap_or(command_id)
            .to_owned(),
        cancelled_on_relay,
        device_cancelled_verified: false,
        warning: CANCEL_WARNING.to_owned(),
    })
}

/// Unlock the owner key for this one signature.
pub(crate) fn sign_with_owner_key(
    dirs: &Dirs,
    passphrase: &str,
    command: &Command,
) -> Result<Vec<u8>, String> {
    let seed = unseal_seed(&dirs.recovery_key(), passphrase)?;
    sign_command(&seed.0, command)
        .map_err(|e| format!("Cannot sign recovery command ({}).", e.code()))
}

pub(crate) fn parse_colliesocket_error(out: &str, err: &str) -> Option<String> {
    // CollieSocket logs to the same stream before it prints the error.
    for text in err.lines().rev().chain(out.lines().rev()) {
        if let Ok(value) = serde_json::from_str::<Value>(text.trim()) {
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
        Some("until_reconnect_requires_consent") => {
            "Target device has not consented to until-reconnect erase-only delivery.".into()
        }
        Some("until_reconnect_erase_only") => {
            "Until-reconnect delivery is only allowed for erase commands.".into()
        }
        Some("grant_is_erase_only") => {
            "Target recovery grant is erase-only; lock commands are rejected.".into()
        }
        Some("recovery_not_confirmed") => {
            "Target device does not have a confirmed recovery grant.".into()
        }
        Some("grant_revoked_replay_rejected") => {
            "Recovery grant was revoked for this enrollment generation; re-enroll on the device with a higher generation."
                .into()
        }
        Some("cannot_relink_unlinked_grant") => {
            "An unlinked erase-only recovery grant cannot be re-linked without a new enrollment generation."
                .into()
        }
        Some("generation_rollback") => {
            "Recovery opt-in receipt enrollment generation cannot roll back.".into()
        }
        Some("stale_receipt_cannot_rebind_replacement") => {
            "Stale recovery receipt cannot rebind a replaced receiver without a newer enrollment generation."
                .into()
        }
        Some("grant_change_requires_new_generation") => {
            "Changing recovery grant identity, key, consent, or reachability requires a higher enrollment generation."
                .into()
        }
        Some("invalid_target") => "CollieSocket rejected the account or receiver ID.".into(),
        Some("invalid_command_id") => "CollieSocket rejected the command ID.".into(),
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
    use colliesocket_recovery::{sign_bytes, verify_payload};
    use std::os::unix::fs::PermissionsExt;

    const ACCOUNT_A: &str = "11111111-1111-4111-8111-111111111111";
    const ACCOUNT_B: &str = "22222222-2222-4222-8222-222222222222";
    const RECEIVER_1: &str = "33333333-3333-4333-8333-333333333333";
    const RECEIVER_2: &str = "44444444-4444-4444-8444-444444444444";
    const INSTALL_ID: &str = "55555555-5555-4555-8555-555555555555";
    const TEST_PASSPHRASE: &str = "correct-horse-battery-staple";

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
    fn keygen_seals_seed_with_pbkdf2_aes_gcm_and_never_stores_plaintext_seed() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = test_dirs(tmp.path());

        assert_eq!(key_info(&dirs).unwrap(), None);
        assert!(keygen(&dirs, "", false).is_err());

        let generated = keygen(&dirs, TEST_PASSPHRASE, false).unwrap();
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

        // Sealed key file must be separated from colliesocket relay state.
        assert!(!dirs.colliesocket_dir().exists());

        let raw_bytes = fs::read(dirs.recovery_key()).unwrap();
        let raw_text = String::from_utf8(raw_bytes.clone()).unwrap();
        let env: SealedKeyEnvelope = serde_json::from_str(&raw_text).unwrap();
        assert_eq!(env.version, 1);
        assert_eq!(env.kdf, "pbkdf2-hmac-sha256");
        assert!(env.iterations >= 210_000);
        assert_eq!(env.cipher, "aes-256-gcm");
        assert_eq!(env.public_key, generated.public_key);
        assert_eq!(b64url_decode_canonical(&env.salt).unwrap().len(), 16);
        assert_eq!(b64url_decode_canonical(&env.nonce).unwrap().len(), 12);

        // Unseal seed and confirm neither raw seed bytes nor base64url seed appear on disk.
        let seed = unseal_seed(&dirs.recovery_key(), TEST_PASSPHRASE).unwrap();
        let seed_b64 = b64url_encode(&seed.0);
        assert!(
            !raw_bytes.windows(SEED_BYTES).any(|w| w == seed.0),
            "raw plaintext seed bytes must never appear in sealed key file"
        );
        assert!(
            !raw_text.contains(&seed_b64),
            "base64url plaintext seed must never appear in sealed key file"
        );
        assert!(!raw_text.contains(TEST_PASSPHRASE));
        assert!(!format!("{seed:?}").contains(&seed_b64));

        // key_info and fingerprint read metadata without needing passphrase.
        assert_eq!(key_info(&dirs).unwrap().unwrap(), generated);
        assert_eq!(fingerprint(&dirs).unwrap(), generated);

        // Wrong passphrase is rejected cleanly.
        assert!(unseal_seed(&dirs.recovery_key(), "wrong-passphrase").is_err());

        // Refusing silent overwrite unless replace=true.
        assert!(keygen(&dirs, TEST_PASSPHRASE, false).is_err());
        let rotated = keygen(&dirs, TEST_PASSPHRASE, true).unwrap();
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
    fn receipt_display_survives_key_rotation_and_a_damaged_sibling() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = test_dirs(tmp.path());
        keygen(&dirs, TEST_PASSPHRASE, false).unwrap();
        let mut bytes = make_signed_opt_in_receipt(
            &dirs,
            ACCOUNT_A,
            RECEIVER_1,
            "collieim-android",
            INSTALL_ID,
            1,
            true,
            true,
            None,
        );
        bytes.resize(3072, b' ');
        save_verified_recovery_receipt(&dirs, &bytes).unwrap();
        assert!(read_verified_grant(&dirs, ACCOUNT_A, RECEIVER_1)
            .unwrap()
            .is_some());
        keygen(&dirs, TEST_PASSPHRASE, true).unwrap();
        assert!(read_verified_grant(&dirs, ACCOUNT_A, RECEIVER_1)
            .unwrap()
            .is_none());
        fs::write(recovery_grant_path(&dirs, ACCOUNT_A, RECEIVER_2), b"{").unwrap();
        let visible = list_grants(&dirs, true).unwrap();
        assert_eq!(visible.len(), 1);
        assert_eq!(visible[0].receiver_id, RECEIVER_1);
    }

    #[test]
    fn active_messaging_device_cannot_substitute_for_local_recovery_consent() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = test_dirs(tmp.path());
        keygen(&dirs, TEST_PASSPHRASE, false).unwrap();
        let v4 = v4_device(ACCOUNT_A, RECEIVER_1, Some("Pixel 9"));
        let bins = Bins {
            colliesocket: tmp.path().join("unused"),
            ..Bins::runtime_tools()
        };
        let check = |generation| {
            sign_and_relay_with(
                &dirs,
                &bins,
                Some((std::slice::from_ref(&v4), true)),
                Action::Erase,
                RecoveryCommandParams {
                    account_id: Some(ACCOUNT_A.into()),
                    receiver_id: Some(RECEIVER_1.into()),
                    product: "collieim-android".into(),
                    installation_id: INSTALL_ID.into(),
                    enrollment_generation: generation,
                    delivery_mode: DeliveryMode::UntilReconnect,
                    ttl_seconds: None,
                },
                Some(INSTALL_ID),
                TEST_PASSPHRASE,
            )
            .unwrap_err()
        };
        assert!(check(1).contains("verified recovery receipt"));
        for (generation, allow_erase) in [(1, false), (2, true)] {
            let receipt = make_signed_opt_in_receipt(
                &dirs,
                ACCOUNT_A,
                RECEIVER_1,
                "collieim-android",
                INSTALL_ID,
                generation,
                allow_erase,
                false,
                None,
            );
            save_verified_recovery_receipt(&dirs, &receipt).unwrap();
            assert!(check(generation).contains("not authorized"));
            assert!(check(generation + 1).contains("does not match"));
        }
    }

    #[test]
    fn wrong_passphrase_is_rejected_cleanly_before_signing_or_relay() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = test_dirs(tmp.path());
        keygen(&dirs, TEST_PASSPHRASE, false).unwrap();
        save_verified_recovery_receipt(
            &dirs,
            &make_signed_opt_in_receipt(
                &dirs,
                ACCOUNT_A,
                RECEIVER_1,
                "collieim-android",
                INSTALL_ID,
                1,
                true,
                true,
                None,
            ),
        )
        .unwrap();
        let v4 = v4_device(ACCOUNT_A, RECEIVER_1, Some("Pixel 9"));

        let called = tmp.path().join("colliesocket-called");
        let fake = tmp.path().join("colliesocket");
        crate::test_script(&fake, &format!("touch \"{}\"\nexit 0", called.display()));
        let bins = Bins {
            colliesocket: fake,
            ..Bins::runtime_tools()
        };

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
                delivery_mode: DeliveryMode::BoundedTtl,
                ttl_seconds: Some(3600),
            },
            None,
            "wrong-passphrase",
        )
        .unwrap_err();
        assert!(
            err.contains("Invalid recovery key passphrase"),
            "unexpected error: {err}"
        );
        assert!(
            !called.exists(),
            "colliesocket must not be invoked when passphrase fails"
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

        assert!(validate_target(std::slice::from_ref(&v4), false, None, None).is_err());

        let v4_second = v4_device(ACCOUNT_A, RECEIVER_2, Some("Backup phone"));
        let err = validate_target(&[v4.clone(), v4_second.clone()], true, None, None).unwrap_err();
        assert!(err.contains("ambiguous"), "{err}");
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

        let other_account = v4_device(ACCOUNT_B, RECEIVER_2, Some("Work"));
        let mixed = [v4.clone(), other_account];
        assert!(validate_target(&mixed, true, None, None).is_err());
        let selected = validate_target(&mixed, true, Some(ACCOUNT_A), Some(RECEIVER_1)).unwrap();
        assert_eq!(selected.account_id, ACCOUNT_A);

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
    fn until_reconnect_rejects_lock_and_accepts_erase_with_matching_confirmation() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = test_dirs(tmp.path());
        let key = keygen(&dirs, TEST_PASSPHRASE, false).unwrap();
        let pk_bytes: [u8; 32] = b64url_decode_canonical(&key.public_key)
            .unwrap()
            .try_into()
            .unwrap();
        save_verified_recovery_receipt(
            &dirs,
            &make_signed_opt_in_receipt(
                &dirs,
                ACCOUNT_A,
                RECEIVER_1,
                "collieim-android",
                INSTALL_ID,
                1,
                true,
                true,
                None,
            ),
        )
        .unwrap();
        let v4 = v4_device(ACCOUNT_A, RECEIVER_1, Some("Pixel 9"));

        let captured_envelope = tmp.path().join("until-reconnect-envelope.json");
        let fake = tmp.path().join("colliesocket");
        crate::test_script(
            &fake,
            &format!(
                r#"if [ "$3" = recovery ] && [ "$4" = relay ]; then
  cat > "{env_out}"
  printf '{{"command_id":"55555555-5555-4555-8555-555555555555","account_id":"%s","receiver_id":"%s","action":"erase","delivery_mode":"until_reconnect","expires_at":0,"state":"queued","device_receipt_verified":false}}' "$6" "$8"
  exit 0
fi
exit 1"#,
                env_out = captured_envelope.display(),
            ),
        );
        let bins = Bins {
            colliesocket: fake,
            ..Bins::runtime_tools()
        };

        // Lock with until_reconnect must be rejected.
        let lock_err = sign_and_relay_with(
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
                delivery_mode: DeliveryMode::UntilReconnect,
                ttl_seconds: None,
            },
            None,
            TEST_PASSPHRASE,
        )
        .unwrap_err();
        assert!(lock_err.contains("erase"), "{lock_err}");

        // Erase with until_reconnect and bad confirmation must be rejected.
        let bad_erase_err = sign_and_relay_with(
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
                delivery_mode: DeliveryMode::UntilReconnect,
                ttl_seconds: None,
            },
            Some("wrong-label"),
            TEST_PASSPHRASE,
        )
        .unwrap_err();
        assert!(bad_erase_err.contains("confirmation"), "{bad_erase_err}");

        // Erase with until_reconnect and matching confirmation succeeds and encodes DeliveryMode::UntilReconnect + expires_at=0.
        let res = sign_and_relay_with(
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
                delivery_mode: DeliveryMode::UntilReconnect,
                ttl_seconds: None,
            },
            Some("Pixel 9"),
            TEST_PASSPHRASE,
        )
        .unwrap();
        assert_eq!(res.delivery_mode.as_deref(), Some("until_reconnect"));
        assert_eq!(res.expires_at, None);
        assert_eq!(res.state, DeliveryState::Queued);
        assert!(!res.device_receipt_verified);

        let envelope = fs::read(&captured_envelope).unwrap();
        let cmd = verify_payload(
            &envelope,
            &pk_bytes,
            "collieim-android",
            parse_uuidv4(INSTALL_ID).unwrap(),
            1,
            unix_now(),
        )
        .unwrap();
        assert_eq!(cmd.action, Action::Erase);
        assert_eq!(cmd.delivery_mode, DeliveryMode::UntilReconnect);
        assert_eq!(cmd.expires_at, 0);
    }

    #[test]
    fn erase_refuses_missing_or_mismatched_confirmation_and_accepts_label_or_install_id() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = test_dirs(tmp.path());
        keygen(&dirs, TEST_PASSPHRASE, false).unwrap();
        save_verified_recovery_receipt(
            &dirs,
            &make_signed_opt_in_receipt(
                &dirs,
                ACCOUNT_A,
                RECEIVER_1,
                "collieim-android",
                INSTALL_ID,
                1,
                true,
                true,
                None,
            ),
        )
        .unwrap();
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
                    delivery_mode: DeliveryMode::BoundedTtl,
                    ttl_seconds: Some(3600),
                },
                Some(bad_confirm),
                TEST_PASSPHRASE,
            )
            .unwrap_err();
            assert!(err.contains("confirmation"), "{bad_confirm:?}: {err}");
        }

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
                delivery_mode: DeliveryMode::BoundedTtl,
                ttl_seconds: Some(3600),
            },
            Some("   "),
            TEST_PASSPHRASE,
        )
        .unwrap_err();
        assert!(err.contains("confirmation"), "{err}");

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
                    delivery_mode: DeliveryMode::BoundedTtl,
                    ttl_seconds: Some(3600),
                },
                Some(good_confirm),
                TEST_PASSPHRASE,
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
        keygen(&dirs, TEST_PASSPHRASE, false).unwrap();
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
                    delivery_mode: DeliveryMode::BoundedTtl,
                    ttl_seconds: Some(bad_ttl),
                },
                None,
                TEST_PASSPHRASE,
            )
            .unwrap_err();
            assert!(err.contains("TTL"), "ttl={bad_ttl}: {err}");
        }
    }

    #[test]
    fn local_signing_and_relay_never_leak_seed_and_map_all_delivery_states() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = test_dirs(tmp.path());
        let key = keygen(&dirs, TEST_PASSPHRASE, false).unwrap();
        let seed = unseal_seed(&dirs.recovery_key(), TEST_PASSPHRASE).unwrap();
        let seed_b64 = b64url_encode(&seed.0);
        drop(seed);
        let pk_bytes: [u8; 32] = b64url_decode_canonical(&key.public_key)
            .unwrap()
            .try_into()
            .unwrap();
        save_verified_recovery_receipt(
            &dirs,
            &make_signed_opt_in_receipt(
                &dirs,
                ACCOUNT_A,
                RECEIVER_1,
                "collieim-android-trailblazer",
                INSTALL_ID,
                3,
                true,
                true,
                None,
            ),
        )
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
  printf '{{"command_id":"55555555-5555-4555-8555-555555555555","account_id":"%s","receiver_id":"%s","action":"lock","delivery_mode":"bounded_ttl","expires_at":1766303600,"state":"%s","http_status":202,"device_receipt_verified":true}}' "$6" "$8" "$st"
  exit 0
fi
if [ "$3" = recovery ] && [ "$4" = status ]; then
  st=$(cat "{state_file}")
  printf '{{"command_id":"%s","state":"%s","ack_outcome":"rejected","device_receipt_verified":true,"wipe_completion_verified":true}}' "$6" "$st"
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
            "cancelled",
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
                    delivery_mode: DeliveryMode::BoundedTtl,
                    ttl_seconds: Some(86_400),
                },
                None,
                TEST_PASSPHRASE,
            )
            .unwrap();

            assert_eq!(res.state, DeliveryState::parse(state_name).unwrap());
            assert!(!res.device_receipt_verified);

            let args_text = fs::read_to_string(&captured_args).unwrap();
            assert!(!args_text.contains(&seed_b64));
            assert!(!args_text.contains(TEST_PASSPHRASE));
            assert!(args_text.contains("recovery relay --account-id"));
            assert!(args_text.contains("--stdin"));

            let envelope = fs::read(&captured_envelope).unwrap();
            let envelope_str = std::str::from_utf8(&envelope).unwrap();
            assert!(!envelope_str.contains(&seed_b64));
            assert!(!envelope_str.contains(TEST_PASSPHRASE));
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
            assert_eq!(cmd.delivery_mode, DeliveryMode::BoundedTtl);
            assert_eq!(cmd.expires_at - cmd.issued_at, 86_400);
        }

        for state_name in [
            "queued",
            "accepted_by_provider",
            "expired",
            "provider_rejected",
            "gone",
            "cancelled",
            "failed",
            "unknown",
        ] {
            fs::write(&state_file, state_name).unwrap();
            let st = recovery_status_with(&dirs, &bins, INSTALL_ID).unwrap();
            assert_eq!(st.state, DeliveryState::parse(state_name).unwrap());
            assert!(!st.device_receipt_verified);
            assert!(st.ack_outcome.is_none());
        }
        fs::write(&state_file, "acked").unwrap();
        let reply = recovery_status_with(&dirs, &bins, INSTALL_ID).unwrap();
        assert_eq!(reply.state, DeliveryState::Acked);
        assert_eq!(reply.ack_outcome.as_deref(), Some("rejected"));
        assert!(!reply.device_receipt_verified);
        assert!(!reply.wipe_completion_verified);
    }

    #[test]
    fn cancel_surfaces_best_effort_warning_and_device_cancelled_verified_false() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = test_dirs(tmp.path());
        let captured_args = tmp.path().join("cancel-args.txt");
        let fake = tmp.path().join("colliesocket");
        crate::test_script(
            &fake,
            &format!(
                r#"printf '%s\n' "$*" > "{args}"
if [ "$3" = recovery ] && [ "$4" = cancel ]; then
  printf '{{"command_id":"%s","cancelled_on_relay":true,"device_cancelled_verified":true,"warning":"cancellation_is_best_effort_until_device_commits"}}' "$6"
  exit 0
fi
exit 1"#,
                args = captured_args.display(),
            ),
        );
        let bins = Bins {
            colliesocket: fake,
            ..Bins::runtime_tools()
        };

        let res = recovery_cancel_with(&dirs, &bins, INSTALL_ID).unwrap();
        assert_eq!(res.command_id, INSTALL_ID);
        assert!(res.cancelled_on_relay);
        assert!(!res.device_cancelled_verified);
        assert_eq!(res.warning, CANCEL_WARNING);

        let args_text = fs::read_to_string(&captured_args).unwrap();
        assert!(args_text.contains("recovery cancel --command-id"));
        assert!(args_text.contains(INSTALL_ID));
    }

    #[allow(clippy::too_many_arguments)]
    fn make_signed_opt_in_receipt_with(
        controller_pk_b64: &str,
        account_id: &str,
        receiver_id: &str,
        product: &str,
        installation_id: &str,
        generation: u64,
        erase_allowed: bool,
        erase_after_unlink_consented: bool,
        reachability: &str,
        label: Option<&str>,
    ) -> (Vec<u8>, String) {
        let ctrl_pk: [u8; PUBLIC_KEY_BYTES] = b64url_decode_canonical(controller_pk_b64)
            .unwrap()
            .try_into()
            .unwrap();
        let (dev_seed, dev_pk) = generate_keypair();
        let transcript = encode_receipt_transcript(
            &parse_uuidv4(account_id).unwrap(),
            &parse_uuidv4(receiver_id).unwrap(),
            product,
            &parse_uuidv4(installation_id).unwrap(),
            generation,
            &ctrl_pk,
            erase_allowed,
            erase_after_unlink_consented,
            reachability,
        )
        .unwrap();
        let sig = sign_bytes(&dev_seed, &transcript).unwrap();
        let receipt = RecoveryOptInReceipt {
            protocol: colliesocket_recovery::PROTOCOL_DISCRIMINANT.into(),
            account_id: account_id.into(),
            receiver_id: receiver_id.into(),
            product: product.into(),
            installation_id: installation_id.into(),
            enrollment_generation: generation,
            controller_public_key: controller_pk_b64.to_owned(),
            device_public_key: b64url_encode(&dev_pk),
            device_signature: b64url_encode(&sig),
            erase_allowed,
            erase_after_unlink_consented,
            reachability: reachability.into(),
            capabilities: vec![colliesocket_recovery::PROTOCOL_DISCRIMINANT.into()],
            label: label.map(str::to_owned),
        };
        (
            serde_json::to_vec(&receipt).unwrap(),
            public_key_fingerprint(&dev_pk),
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn make_signed_opt_in_receipt(
        dirs: &Dirs,
        account_id: &str,
        receiver_id: &str,
        product: &str,
        installation_id: &str,
        generation: u64,
        erase_allowed: bool,
        erase_after_unlink_consented: bool,
        label: Option<&str>,
    ) -> Vec<u8> {
        let controller_pk_b64 = key_info(dirs).unwrap().unwrap().public_key;
        make_signed_opt_in_receipt_with(
            &controller_pk_b64,
            account_id,
            receiver_id,
            product,
            installation_id,
            generation,
            erase_allowed,
            erase_after_unlink_consented,
            "armed",
            label,
        )
        .0
    }

    #[test]
    fn recovery_endpoint_is_opt_in_and_rejects_invalid_updates() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = test_dirs(tmp.path());
        assert_eq!(recovery_endpoint(&dirs).unwrap(), None);
        let good = RecoveryEndpoint {
            origin: "https://recovery.example.org".into(),
            port: 18022,
        };
        configure_endpoint(&dirs, Some(good.clone())).unwrap();
        for (origin, port) in [
            ("http://example.org", 18022),
            ("https://example.org/admin", 18022),
            ("https://example.org", 0),
            ("https://example.org", crate::paths::COLLIESOCKET_READY_PORT),
        ] {
            assert!(configure_endpoint(
                &dirs,
                Some(RecoveryEndpoint {
                    origin: origin.into(),
                    port
                })
            )
            .is_err());
            assert_eq!(recovery_endpoint(&dirs).unwrap(), Some(good.clone()));
        }
        configure_endpoint(&dirs, None).unwrap();
        assert_eq!(configured_recovery_origin(&dirs, None), None);
    }

    #[test]
    fn reachability_helper_distinguishes_unsupported_unreachable_and_armed() {
        assert_eq!(
            recovery_reachability(None, Some("https://push.example.org")),
            RecoveryReachability::Unsupported
        );
        assert_eq!(
            recovery_reachability(Some(0), Some("https://push.example.org")),
            RecoveryReachability::Unsupported
        );
        assert_eq!(
            recovery_reachability(Some(18022), None),
            RecoveryReachability::Unsupported
        );
        assert_eq!(
            recovery_reachability(Some(18022), Some("http://127.0.0.1:18022")),
            RecoveryReachability::Unsupported
        );
        assert_eq!(
            recovery_reachability(Some(18022), Some("https://push.example.org/path")),
            RecoveryReachability::Unsupported
        );
        // Without an enrolled phone-authenticated receipt, recovery_reachability must NEVER return Armed.
        assert_eq!(
            recovery_reachability(Some(18022), Some("https://push.example.org")),
            RecoveryReachability::Unreachable
        );
        assert_eq!(RecoveryReachability::Unsupported.as_str(), "unsupported");
        assert_eq!(RecoveryReachability::Unreachable.as_str(), "unreachable");
        assert_eq!(RecoveryReachability::Armed.as_str(), "armed");

        let tmp = tempfile::tempdir().unwrap();
        let dirs = test_dirs(tmp.path());
        keygen(&dirs, TEST_PASSPHRASE, false).unwrap();

        let listener = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
        let live_port = listener.local_addr().unwrap().port();
        let origin = "https://push.example.org";

        // Missing config -> Unsupported.
        assert_eq!(
            recovery_reachability_for_dirs(&dirs, Some(origin)),
            RecoveryReachability::Unsupported
        );
        fs::create_dir_all(dirs.colliesocket_dir()).unwrap();
        // Default config without recovery_port -> Unsupported.
        fs::write(
            dirs.colliesocket_config(),
            crate::supervisor::default_colliesocket_config(
                &dirs,
                &crate::paths::Settings::default(),
            ),
        )
        .unwrap();
        assert_eq!(
            recovery_reachability_for_dirs(&dirs, Some(origin)),
            RecoveryReachability::Unsupported
        );

        // Configured recovery_port + HTTPS origin, but no enrolled receipt -> Unreachable.
        fs::write(
            dirs.colliesocket_config(),
            crate::supervisor::default_colliesocket_config(
                &dirs,
                &crate::paths::Settings {
                    recovery_port: Some(live_port),
                    ..crate::paths::Settings::default()
                },
            ),
        )
        .unwrap();
        assert_eq!(
            recovery_reachability_for_dirs(&dirs, Some(origin)),
            RecoveryReachability::Unreachable
        );
        // Non-HTTPS or missing origin stays Unsupported even with recovery_port configured.
        assert_eq!(
            recovery_reachability_for_dirs(&dirs, None),
            RecoveryReachability::Unsupported
        );
        assert_eq!(
            recovery_reachability_for_dirs(&dirs, Some("http://push.example.org")),
            RecoveryReachability::Unsupported
        );

        // Enrolled receipt with reachability="unreachable" (no phone-authenticated check) -> Unreachable.
        let key = key_info(&dirs).unwrap().unwrap();
        let (unarmed_receipt, _) = make_signed_opt_in_receipt_with(
            &key.public_key,
            ACCOUNT_A,
            RECEIVER_1,
            "collieim-android",
            INSTALL_ID,
            1,
            true,
            false,
            "unreachable",
            Some("Pixel 9"),
        );
        save_verified_recovery_receipt(&dirs, &unarmed_receipt).unwrap();
        assert_eq!(
            recovery_reachability_for_dirs(&dirs, Some(origin)),
            RecoveryReachability::Unreachable
        );

        // Spoofed phone_authenticated_check_at in untrusted receipt JSON must be rejected when reachability="unreachable".
        let mut spoofed_val: Value = serde_json::from_slice(&unarmed_receipt).unwrap();
        spoofed_val["phone_authenticated_check_at"] = Value::from(1_766_300_000i64);
        let spoofed_bytes = serde_json::to_vec(&spoofed_val).unwrap();
        assert!(save_verified_recovery_receipt(&dirs, &spoofed_bytes).is_err());
        assert_eq!(
            recovery_reachability_for_dirs(&dirs, Some(origin)),
            RecoveryReachability::Unreachable
        );

        // A saved receipt and a local TCP listener cannot establish reachability.
        let armed = make_signed_opt_in_receipt(
            &dirs,
            ACCOUNT_A,
            RECEIVER_1,
            "collieim-android",
            INSTALL_ID,
            2,
            true,
            true,
            Some("Pixel 9"),
        );
        let receipt = save_verified_recovery_receipt(&dirs, &armed).unwrap();
        assert_eq!(
            recovery_reachability_for_dirs(&dirs, Some(origin)),
            RecoveryReachability::Unreachable
        );
        let status = serde_json::json!({
            "account_id": ACCOUNT_A, "receiver_id": RECEIVER_1, "installation_id": INSTALL_ID,
            "product":"collieim-android", "enrollment_generation":2, "revoked":false,
            "erase_allowed":true, "erase_after_unlink_consented":true, "link_state":"unlinked",
            "scope":"erase_only", "enrolled":true, "reachability":"armed"
        });
        assert_eq!(
            observed_status(&receipt, &status),
            RecoveryReachability::Armed
        );
        for field in [
            "account_id",
            "receiver_id",
            "installation_id",
            "product",
            "enrollment_generation",
            "revoked",
            "enrolled",
            "scope",
            "erase_allowed",
            "erase_after_unlink_consented",
        ] {
            let mut other = status.clone();
            other[field] = Value::Null;
            assert_eq!(
                observed_status(&receipt, &other),
                RecoveryReachability::Unsupported,
                "{field}"
            );
        }
        // Rotating the local owner key invalidates prior receipts -> Unreachable.
        keygen(&dirs, TEST_PASSPHRASE, true).unwrap();
        assert_eq!(
            recovery_reachability_for_dirs(&dirs, Some(origin)),
            RecoveryReachability::Unreachable
        );
        drop(listener);
    }

    #[test]
    fn unrelated_localhost_tcp_listener_is_unreachable_not_armed() {
        // Bare silent TCP listener on localhost must NOT produce Armed.
        let silent_listener =
            std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
        let silent_port = silent_listener.local_addr().unwrap().port();
        let silent_origin = format!("https://127.0.0.1:{silent_port}");
        assert_eq!(
            recovery_reachability_with_timeout(
                Some(silent_port),
                Some(&silent_origin),
                Duration::from_millis(150),
            ),
            RecoveryReachability::Unreachable
        );

        // Even with recovery_port pointing at a bare TCP listener, dirs without an enrolled
        // phone-authenticated receipt must return Unreachable, never Armed.
        let tmp = tempfile::tempdir().unwrap();
        let dirs = test_dirs(tmp.path());
        fs::create_dir_all(dirs.colliesocket_dir()).unwrap();
        fs::write(
            dirs.colliesocket_config(),
            crate::supervisor::default_colliesocket_config(
                &dirs,
                &crate::paths::Settings {
                    recovery_port: Some(silent_port),
                    ..crate::paths::Settings::default()
                },
            ),
        )
        .unwrap();
        assert_eq!(
            recovery_reachability_for_dirs_with_timeout(
                &dirs,
                Some(&silent_origin),
                Duration::from_millis(150),
            ),
            RecoveryReachability::Unreachable
        );
        drop(silent_listener);

        // Plaintext HTTP listener serving 200 {"pending":false} on localhost must NOT produce Armed:
        // - http:// origin returns Unsupported (non-HTTPS)
        // - https:// origin returns Unreachable.
        let http_listener =
            std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
        let http_port = http_listener.local_addr().unwrap().port();
        assert_eq!(
            recovery_reachability_with_timeout(
                Some(http_port),
                Some(&format!("http://127.0.0.1:{http_port}")),
                Duration::from_millis(300),
            ),
            RecoveryReachability::Unsupported
        );
        assert_eq!(
            recovery_reachability_with_timeout(
                Some(http_port),
                Some(&format!("https://127.0.0.1:{http_port}")),
                Duration::from_millis(300),
            ),
            RecoveryReachability::Unreachable
        );
        drop(http_listener);
    }

    #[test]
    fn consented_erase_only_installation_remains_selectable_after_receiver_removal() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = test_dirs(tmp.path());
        keygen(&dirs, TEST_PASSPHRASE, false).unwrap();

        let captured_envelope = tmp.path().join("unlinked-erase-envelope.json");
        let fake = tmp.path().join("colliesocket");
        crate::test_script(
            &fake,
            &format!(
                r#"if [ "$3" = recovery ] && [ "$4" = relay ]; then
  cat > "{env_out}"
  printf '{{"command_id":"55555555-5555-4555-8555-555555555555","account_id":"%s","receiver_id":"%s","action":"erase","delivery_mode":"until_reconnect","expires_at":0,"state":"queued","device_receipt_verified":false}}' "$6" "$8"
  exit 0
fi
exit 1"#,
                env_out = captured_envelope.display(),
            ),
        );
        let bins = Bins {
            colliesocket: fake,
            ..Bins::runtime_tools()
        };

        // 1. Unenrolled device: active messaging receiver removed (empty or revoked).
        let mut revoked_unenrolled = v4_device(ACCOUNT_A, RECEIVER_2, Some("Unenrolled"));
        revoked_unenrolled.active = Some(false);
        revoked_unenrolled.state = Some("revoked".into());
        assert!(!has_consented_unlinked_erase_grant(&dirs, ACCOUNT_A, RECEIVER_2).unwrap());

        for devices in [&[][..], &[revoked_unenrolled.clone()][..]] {
            assert!(validate_target(devices, true, Some(ACCOUNT_A), Some(RECEIVER_2)).is_err());
            assert!(validate_target_for_dirs(
                &dirs,
                devices,
                true,
                Some(ACCOUNT_A),
                Some(RECEIVER_2)
            )
            .is_err());
            let err = sign_and_relay_with(
                &dirs,
                &bins,
                Some((devices, true)),
                Action::Erase,
                RecoveryCommandParams {
                    account_id: Some(ACCOUNT_A.into()),
                    receiver_id: Some(RECEIVER_2.into()),
                    product: "collieim-android".into(),
                    installation_id: INSTALL_ID.into(),
                    enrollment_generation: 2,
                    delivery_mode: DeliveryMode::UntilReconnect,
                    ttl_seconds: None,
                },
                Some(INSTALL_ID),
                TEST_PASSPHRASE,
            )
            .unwrap_err();
            assert!(!err.is_empty());
        }

        // Lock-only consent (erase_after_unlink_consented = false) is also rejected after removal.
        let lock_only_receipt = make_signed_opt_in_receipt(
            &dirs,
            ACCOUNT_A,
            RECEIVER_2,
            "collieim-android",
            INSTALL_ID,
            2,
            true,
            false,
            Some("Unenrolled"),
        );
        save_verified_recovery_receipt(&dirs, &lock_only_receipt).unwrap();
        assert!(!has_consented_unlinked_erase_grant(&dirs, ACCOUNT_A, RECEIVER_2).unwrap());
        assert!(
            validate_target_for_dirs(&dirs, &[], true, Some(ACCOUNT_A), Some(RECEIVER_2)).is_err()
        );

        // 2. Consented erase-after-unlink device: verify and store signed receipt.
        let consented_receipt = make_signed_opt_in_receipt(
            &dirs,
            ACCOUNT_A,
            RECEIVER_1,
            "collieim-android",
            INSTALL_ID,
            3,
            true,
            true,
            Some("Pixel 9"),
        );
        save_verified_recovery_receipt(&dirs, &consented_receipt).unwrap();
        assert!(has_consented_unlinked_erase_grant(&dirs, ACCOUNT_A, RECEIVER_1).unwrap());

        // Strict validate_target remains strict for active v4 only.
        let mut revoked_consented = v4_device(ACCOUNT_A, RECEIVER_1, Some("Pixel 9"));
        revoked_consented.active = Some(false);
        revoked_consented.state = Some("revoked".into());
        assert!(validate_target(&[revoked_consented.clone()], true, None, None).is_err());
        assert!(validate_target(&[], true, None, None).is_err());

        // With messaging receiver removed (both empty list and revoked row), consented
        // erase_only installation remains selectable for erase and rejects lock.
        for devices in [&[][..], &[revoked_consented][..]] {
            let selected = validate_target_for_dirs(&dirs, devices, true, None, None).unwrap();
            assert_eq!(selected.account_id, ACCOUNT_A);
            assert_eq!(selected.receiver_id, RECEIVER_1);
            assert!(selected.erase_only);

            let lock_err = sign_and_relay_with(
                &dirs,
                &bins,
                Some((devices, true)),
                Action::Lock,
                RecoveryCommandParams {
                    account_id: None,
                    receiver_id: None,
                    product: "collieim-android".into(),
                    installation_id: INSTALL_ID.into(),
                    enrollment_generation: 3,
                    delivery_mode: DeliveryMode::BoundedTtl,
                    ttl_seconds: Some(3600),
                },
                None,
                TEST_PASSPHRASE,
            )
            .unwrap_err();
            assert!(
                lock_err.contains("erase-only") && lock_err.contains("lock"),
                "unexpected lock error: {lock_err}"
            );

            let res = sign_and_relay_with(
                &dirs,
                &bins,
                Some((devices, true)),
                Action::Erase,
                RecoveryCommandParams {
                    account_id: None,
                    receiver_id: None,
                    product: "collieim-android".into(),
                    installation_id: INSTALL_ID.into(),
                    enrollment_generation: 3,
                    delivery_mode: DeliveryMode::UntilReconnect,
                    ttl_seconds: None,
                },
                Some("Pixel 9"),
                TEST_PASSPHRASE,
            )
            .unwrap();
            assert_eq!(res.account_id.as_deref(), Some(ACCOUNT_A));
            assert_eq!(res.receiver_id.as_deref(), Some(RECEIVER_1));
            assert_eq!(res.state, DeliveryState::Queued);
            assert!(captured_envelope.exists());
            let _ = fs::remove_file(&captured_envelope);
        }

        // Revoking the local recovery grant removes selectability after unlink.
        assert!(revoke_local_recovery_grant(&dirs, ACCOUNT_A, RECEIVER_1).unwrap());
        assert!(!has_consented_unlinked_erase_grant(&dirs, ACCOUNT_A, RECEIVER_1).unwrap());
        assert!(validate_target_for_dirs(&dirs, &[], true, None, None).is_err());
    }

    #[test]
    fn enroll_recovery_receipt_requires_local_key_match_and_surfaces_device_fingerprint() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = test_dirs(tmp.path());
        let missing_bins = Bins {
            colliesocket: tmp.path().join("missing-colliesocket"),
            ..Bins::runtime_tools()
        };

        let (_, other_pk) = generate_keypair();
        let other_pk_b64 = b64url_encode(&other_pk);
        let (other_receipt, _) = make_signed_opt_in_receipt_with(
            &other_pk_b64,
            ACCOUNT_A,
            RECEIVER_1,
            "collieim-android",
            INSTALL_ID,
            1,
            true,
            true,
            "armed",
            Some("Pixel 9"),
        );

        // Must fail when no local owner recovery key has been created yet.
        let no_key_err =
            enroll_recovery_receipt_with(&dirs, &missing_bins, &other_receipt).unwrap_err();
        assert!(
            no_key_err.contains("Create a local owner recovery key"),
            "{no_key_err}"
        );

        // After generating local owner key, a receipt signed for a different controller key must be rejected.
        let local_key = keygen(&dirs, TEST_PASSPHRASE, false).unwrap();
        let mismatch_err =
            enroll_recovery_receipt_with(&dirs, &missing_bins, &other_receipt).unwrap_err();
        assert!(
            mismatch_err.contains("does not match this computer's owner recovery key"),
            "{mismatch_err}"
        );

        // Matching controller key succeeds and surfaces exact device_fingerprint.
        let (matching_receipt, expected_fp) = make_signed_opt_in_receipt_with(
            &local_key.public_key,
            ACCOUNT_A,
            RECEIVER_1,
            "collieim-android",
            INSTALL_ID,
            1,
            true,
            true,
            "armed",
            Some("Pixel 9"),
        );
        let enrolled =
            enroll_recovery_receipt_with(&dirs, &missing_bins, &matching_receipt).unwrap();
        assert_eq!(enrolled.device_fingerprint, expected_fp);
    }

    #[test]
    fn enroll_recovery_receipt_forwards_to_relay_only_when_config_exists() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = test_dirs(tmp.path());
        keygen(&dirs, TEST_PASSPHRASE, false).unwrap();

        let receipt_bytes = make_signed_opt_in_receipt(
            &dirs,
            ACCOUNT_A,
            RECEIVER_1,
            "collieim-android",
            INSTALL_ID,
            1,
            true,
            true,
            Some("Pixel 9"),
        );

        let missing_bins = Bins {
            colliesocket: tmp.path().join("missing-colliesocket"),
            ..Bins::runtime_tools()
        };

        // Without colliesocket config, receipt is verified & saved locally without invoking colliesocket.
        let local_only =
            enroll_recovery_receipt_with(&dirs, &missing_bins, &receipt_bytes).unwrap();
        assert!(!local_only.relay_confirmed);
        let targets = recovery_targets(&dirs, &missing_bins).unwrap();
        assert_eq!(targets.len(), 1);
        assert_eq!(targets[0].installation_id, INSTALL_ID);
        assert_eq!(
            targets[0].status.reachability,
            RecoveryReachability::Unsupported
        );
        assert_eq!(local_only.grant_revision, None);
        assert!(local_only.device_fingerprint.contains('-'));
        assert!(has_consented_unlinked_erase_grant(&dirs, ACCOUNT_A, RECEIVER_1).unwrap());

        // With colliesocket config present, relay rejection must prevent writing a new local grant.
        assert!(revoke_local_recovery_grant(&dirs, ACCOUNT_A, RECEIVER_1).unwrap());
        fs::create_dir_all(dirs.colliesocket_dir()).unwrap();
        fs::write(
            dirs.colliesocket_config(),
            crate::supervisor::default_colliesocket_config(
                &dirs,
                &crate::paths::Settings::default(),
            ),
        )
        .unwrap();

        let rejecting = tmp.path().join("colliesocket-reject");
        crate::test_script(
            &rejecting,
            r#"if [ "$3" = recovery ] && [ "$4" = confirm-grant ] && [ "$5" = --stdin ]; then
  cat >/dev/null
  printf '{"error":"receiver_not_active_v4"}' >&2
  exit 1
fi
exit 1"#,
        );
        let err = enroll_recovery_receipt_with(
            &dirs,
            &Bins {
                colliesocket: rejecting,
                ..Bins::runtime_tools()
            },
            &receipt_bytes,
        )
        .unwrap_err();
        assert!(err.contains("active encrypted_v4"), "{err}");
        assert!(!has_consented_unlinked_erase_grant(&dirs, ACCOUNT_A, RECEIVER_1).unwrap());

        // Accepting relay forwards exact stdin bytes and persists local grant.
        let captured = tmp.path().join("forwarded-receipt.json");
        let accepting = tmp.path().join("colliesocket-accept");
        crate::test_script(
            &accepting,
            &format!(
                r#"if [ "$3" = recovery ] && [ "$4" = confirm-grant ] && [ "$5" = --stdin ]; then
  cat > "{out}"
  printf '{{"protocol":"remote-control/v1","account_id":"{ACCOUNT_A}","receiver_id":"{RECEIVER_1}","grant_revision":4,"status":"confirmed"}}'
  exit 0
fi
exit 1"#,
                out = captured.display(),
            ),
        );
        let confirmed = enroll_recovery_receipt_with(
            &dirs,
            &Bins {
                colliesocket: accepting,
                ..Bins::runtime_tools()
            },
            &receipt_bytes,
        )
        .unwrap();
        assert!(confirmed.relay_confirmed);
        assert_eq!(confirmed.grant_revision, Some(4));
        assert_eq!(confirmed.device_fingerprint, local_only.device_fingerprint);
        assert_eq!(fs::read(&captured).unwrap(), receipt_bytes);
        assert!(has_consented_unlinked_erase_grant(&dirs, ACCOUNT_A, RECEIVER_1).unwrap());
    }
}
