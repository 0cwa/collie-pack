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
    b64url_decode_canonical, b64url_encode, encode_payload, format_uuidv4, generate_keypair,
    parse_uuidv4, public_key_fingerprint, public_key_from_seed, random_uuidv4, sign_command,
    PUBLIC_KEY_BYTES, SEED_BYTES,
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
    net::{Ipv4Addr, SocketAddr, TcpStream},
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
    pub device_receipt_verified: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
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
                "Recovery check/ack listener is reachable on loopback; phone reachability still requires an HTTPS proxy or tunnel."
            }
            Self::Unreachable => {
                "Recovery check/ack port is configured, but the loopback listener is unreachable."
            }
            Self::Unsupported => {
                "Recovery check/ack listener is disabled (recovery_port is unset)."
            }
        }
    }
}

/// Probe whether the opt-in loopback-only recovery check/ack listener is armed.
/// Never reports `Armed` when `recovery_port` is unset (`None` or `0`) or unreachable.
pub fn recovery_reachability(recovery_port: Option<u16>) -> RecoveryReachability {
    recovery_reachability_with_timeout(recovery_port, Duration::from_millis(300))
}

pub fn recovery_reachability_with_timeout(
    recovery_port: Option<u16>,
    timeout: Duration,
) -> RecoveryReachability {
    let Some(port) = recovery_port.filter(|&port| port != 0) else {
        return RecoveryReachability::Unsupported;
    };
    let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    if TcpStream::connect_timeout(&addr, timeout).is_ok() {
        RecoveryReachability::Armed
    } else {
        RecoveryReachability::Unreachable
    }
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

/// Inspect `dirs.colliesocket_config()` and return the loopback reachability status
/// for its configured `recovery_port` (`Unsupported` if missing or unset).
pub fn recovery_reachability_for_dirs(dirs: &Dirs) -> RecoveryReachability {
    let Ok(text) = fs::read_to_string(dirs.colliesocket_config()) else {
        return RecoveryReachability::Unsupported;
    };
    recovery_reachability(parse_configured_recovery_port(&text))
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

fn read_private_key_file(path: &Path) -> Result<Zeroizing<Vec<u8>>, String> {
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
        return Err("Owner recovery key file is too large.".into());
    }
    Ok(buf)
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

    // Fresh local unlock: unseal seed only for this signing operation and drop immediately.
    let seed = unseal_seed(&dirs.recovery_key(), passphrase)?;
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
        device_receipt_verified: false,
        detail: None,
    })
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
        crate::process::command(&bins.colliesocket)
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
        Some("until_reconnect_requires_consent") => {
            "Target device has not consented to until-reconnect erase-only delivery.".into()
        }
        Some("until_reconnect_erase_only") => {
            "Until-reconnect delivery is only allowed for erase commands.".into()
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
    use colliesocket_recovery::verify_payload;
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
    fn wrong_passphrase_is_rejected_cleanly_before_signing_or_relay() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = test_dirs(tmp.path());
        keygen(&dirs, TEST_PASSPHRASE, false).unwrap();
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
        let err = validate_target(
            &[v4.clone(), other_account],
            true,
            Some(ACCOUNT_A),
            Some(RECEIVER_1),
        )
        .unwrap_err();
        assert!(err.contains("Multi-account"), "{err}");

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
        }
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

    #[test]
    fn reachability_helper_distinguishes_unsupported_unreachable_and_armed() {
        assert_eq!(
            recovery_reachability(None),
            RecoveryReachability::Unsupported
        );
        assert_eq!(
            recovery_reachability(Some(0)),
            RecoveryReachability::Unsupported
        );
        assert_eq!(RecoveryReachability::Unsupported.as_str(), "unsupported");
        assert_eq!(RecoveryReachability::Unreachable.as_str(), "unreachable");
        assert_eq!(RecoveryReachability::Armed.as_str(), "armed");

        let listener = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        assert_eq!(
            recovery_reachability(Some(port)),
            RecoveryReachability::Armed
        );
        drop(listener);
        assert_eq!(
            recovery_reachability(Some(port)),
            RecoveryReachability::Unreachable
        );

        let tmp = tempfile::tempdir().unwrap();
        let dirs = test_dirs(tmp.path());
        assert_eq!(
            recovery_reachability_for_dirs(&dirs),
            RecoveryReachability::Unsupported
        );
        fs::create_dir_all(dirs.colliesocket_dir()).unwrap();
        fs::write(
            dirs.colliesocket_config(),
            crate::supervisor::default_colliesocket_config(
                &dirs,
                &crate::paths::Settings::default(),
            ),
        )
        .unwrap();
        assert_eq!(
            recovery_reachability_for_dirs(&dirs),
            RecoveryReachability::Unsupported
        );

        let listener = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let live_port = listener.local_addr().unwrap().port();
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
            recovery_reachability_for_dirs(&dirs),
            RecoveryReachability::Armed
        );
        drop(listener);
        assert_eq!(
            recovery_reachability_for_dirs(&dirs),
            RecoveryReachability::Unreachable
        );
    }
}
