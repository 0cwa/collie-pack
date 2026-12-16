//! The relay's identity for the phone: a VAPID key of Pack's own, and the `mollysocket://link` that hands its public
//! half to Collie IM.
//!
//! Collie IM recognizes a relay by this public key, not by an address, so every Pack install needs a key of its own,
//! kept for as long as CollieSocket's database is. It lives next to that database and is removed with it.
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use p256::{elliptic_curve::sec1::ToEncodedPoint, SecretKey};
use qrcodegen::{QrCode, QrCodeEcc};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, OpenOptions},
    io::{Read, Write},
    os::unix::fs::OpenOptionsExt,
    path::Path,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

/// Public key of the 32-byte private key `private` (base64url, as CollieSocket stores it): the uncompressed P-256
/// point, base64url without padding, which is the 87 characters Collie IM expects.
pub fn public_key(private: &str) -> Result<String, String> {
    let bytes = URL_SAFE_NO_PAD
        .decode(private.trim_end())
        .map_err(|_| "the VAPID key file is not base64url")?;
    if bytes.len() != 32 {
        return Err("the VAPID key file is not a P-256 key".into());
    }
    let secret =
        SecretKey::from_slice(&bytes).map_err(|_| "the VAPID key file is not a P-256 key")?;
    Ok(URL_SAFE_NO_PAD.encode(secret.public_key().to_encoded_point(false).as_bytes()))
}

/// Read the key at `path`, creating it (mode 0600, as CollieSocket insists) if it does not exist yet. Returns the
/// public key. An existing key is never replaced: the phone may already know it.
pub fn ensure_key(path: &Path) -> Result<String, String> {
    match fs::read_to_string(path) {
        Ok(k) => return public_key(&k),
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            return Err(format!("cannot read {}: {e}", path.display()))
        }
        Err(_) => {}
    }
    let private = loop {
        let mut bytes = [0u8; 32];
        fs::File::open("/dev/urandom")
            .and_then(|mut f| f.read_exact(&mut bytes))
            .map_err(|e| format!("cannot read random bytes: {e}"))?;
        // Zero or a value past the curve order is not a key; the chance is about 2^-32, so just draw again.
        if SecretKey::from_slice(&bytes).is_ok() {
            break URL_SAFE_NO_PAD.encode(bytes);
        }
    };
    #[cfg(target_os = "android")]
    {
        // Android SELinux denies `link(2)` (`avc: denied { link }`) for `untrusted_app`.
        // `O_CREAT | O_EXCL` (`create_new(true)`) atomically creates the file with mode 0600
        // and returns `AlreadyExists` if another process created the key first.
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(path)
        {
            Ok(mut f) => {
                if let Err(e) = f.write_all(private.as_bytes()).and_then(|_| f.sync_all()) {
                    let _ = fs::remove_file(path);
                    return Err(format!("cannot write {}: {e}", path.display()));
                }
                return public_key(&private);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                return public_key(&fs::read_to_string(path).map_err(|e| e.to_string())?);
            }
            Err(e) => return Err(format!("cannot create {}: {e}", path.display())),
        }
    }

    #[cfg(not(target_os = "android"))]
    {
        let tmp = path.with_extension("tmp");
        let _ = fs::remove_file(&tmp);
        let mut f = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&tmp)
            .map_err(|e| format!("cannot create {}: {e}", tmp.display()))?;
        f.write_all(private.as_bytes())
            .and_then(|_| f.sync_all())
            .map_err(|e| e.to_string())?;
        // A hard link fails if another process created the key in the meantime; then that one is the key.
        let linked = fs::hard_link(&tmp, path);
        let _ = fs::remove_file(&tmp);
        match linked {
            Ok(()) => public_key(&private),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                public_key(&fs::read_to_string(path).map_err(|e| e.to_string())?)
            }
            Err(e) => Err(format!("cannot create {}: {e}", path.display())),
        }
    }
}

/// The link Collie IM scans to use this relay in air-gapped mode: Pack has no web server for the phone to reach, so
/// the phone exports its enrollment as a file instead.
pub fn airgapped_link(public_key: &str) -> String {
    format!("mollysocket://link?vapid={public_key}&type=airgapped")
}

/// What the window shows: the link as text, and as a QR code drawn from `path` (an SVG path of the dark modules,
/// one unit per module, inside a `size` x `size` box without the quiet zone).
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct PhoneLink {
    pub link: String,
    pub size: i32,
    pub path: String,
}

/// Ask the bundled server for its configured public key. Its local `vapid test` command only signs a header:
/// it makes no network request. Let the server own config-file and environment precedence.
pub fn configured_phone_link(colliesocket: &Path, config: &Path) -> Result<PhoneLink, String> {
    let key = configured_public_key(colliesocket, config, Duration::from_secs(5))?;
    qr_link(&key)
}

fn configured_public_key(
    colliesocket: &Path,
    config: &Path,
    timeout: Duration,
) -> Result<String, String> {
    let mut child = Command::new(colliesocket)
        .arg("-c")
        .arg(config)
        .args(["vapid", "test", "https://phone-link.invalid"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| "cannot read the relay key: CollieSocket could not start")?;
    let stdout = child.stdout.take().unwrap();
    let (sender, receiver) = std::sync::mpsc::sync_channel(1);
    thread::spawn(move || {
        let mut header = String::new();
        let result = stdout
            .take(4097)
            .read_to_string(&mut header)
            .map(|_| header);
        let _ = sender.send(result);
    });
    let deadline = Instant::now() + timeout;
    let result = (|| {
        let status = loop {
            match child.try_wait().map_err(|_| "cannot read the relay key")? {
                Some(status) => break status,
                None if Instant::now() >= deadline => {
                    return Err("CollieSocket did not return the relay key in time".into());
                }
                None => thread::sleep(Duration::from_millis(20)),
            }
        };
        if !status.success() {
            return Err("cannot read the relay key: check CollieSocket's configuration".into());
        }
        // A normal VAPID header is under 1 KiB. Never forward raw output, which might include configuration.
        let header = receiver
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .map_err(|_| "CollieSocket did not return the relay key in time")?
            .map_err(|_| "CollieSocket returned an invalid relay key")?;
        if header.len() > 4096 {
            return Err("CollieSocket returned an invalid relay key".into());
        }
        key_from_header(&header)
    })();
    if result.is_err() {
        let _ = child.kill();
        let _ = child.wait();
    }
    result
}

fn key_from_header(header: &str) -> Result<String, String> {
    let invalid = "CollieSocket returned an invalid relay key";
    let header = header.trim().strip_prefix("vapid t=").ok_or(invalid)?;
    let (_, key) = header.split_once(",k=").ok_or(invalid)?;
    let bytes = URL_SAFE_NO_PAD.decode(key).map_err(|_| invalid)?;
    if bytes.len() != 65 || bytes[0] != 4 || p256::PublicKey::from_sec1_bytes(&bytes).is_err() {
        return Err(invalid.into());
    }
    Ok(key.to_string())
}

pub fn phone_link(key_file: &Path) -> Result<PhoneLink, String> {
    let private = fs::read_to_string(key_file)
        .map_err(|e| format!("cannot read {}: {e}", key_file.display()))?;
    qr_link(&public_key(&private)?)
}

fn qr_link(public_key: &str) -> Result<PhoneLink, String> {
    let link = airgapped_link(public_key);
    let qr = QrCode::encode_text(&link, QrCodeEcc::Medium).map_err(|e| format!("{e:?}"))?;
    let size = qr.size();
    let mut path = String::new();
    for y in 0..size {
        for x in 0..size {
            if qr.get_module(x, y) {
                path.push_str(&format!("M{x} {y}h1v1h-1z"));
            }
        }
    }
    Ok(PhoneLink { link, size, path })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    // CollieSocket's own test vector (src/vapid.rs).
    const PRIVATE: &str = "DSqYuWchrB6yIMYJtidvqANeRQic4uWy34afzZRsZnI";
    const PUBLIC: &str =
        "BOniQ9xHBPNY9gnQW4o-16vHqOb40pEIMifyUdFsxAgyzVkFMguxw0QrdbZcq8hRjN2zpeInRvKVPlkzABvuTnI";

    #[test]
    fn public_key_matches_colliesocket() {
        assert_eq!(public_key(PRIVATE).unwrap(), PUBLIC);
        assert_eq!(public_key(&format!("{PRIVATE}\n")).unwrap(), PUBLIC);
        assert!(public_key("not a key").is_err());
        assert!(public_key(&URL_SAFE_NO_PAD.encode([0u8; 32])).is_err());
    }

    #[test]
    fn key_is_created_once_private_and_kept() {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("vapid.key");
        let first = ensure_key(&path).unwrap();
        assert_eq!(first.len(), 87);
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        let private = fs::read_to_string(&path).unwrap();
        assert_eq!(URL_SAFE_NO_PAD.decode(&private).unwrap().len(), 32);
        assert_eq!(ensure_key(&path).unwrap(), first, "an existing key is kept");
        assert_eq!(fs::read_to_string(&path).unwrap(), private);
        assert_eq!(
            fs::read_dir(d.path()).unwrap().count(),
            1,
            "no temporary file left"
        );
        // A different install gets a different key.
        assert_ne!(ensure_key(&d.path().join("other.key")).unwrap(), first);
    }

    #[test]
    fn link_is_what_collie_im_parses() {
        let l = qr_link(&public_key(PRIVATE).unwrap()).unwrap();
        // Collie IM: scheme mollysocket, authority link, a vapid of 87 characters, type airgapped.
        assert_eq!(
            l.link,
            format!("mollysocket://link?vapid={PUBLIC}&type=airgapped")
        );
        assert!(l.size >= 21 && l.path.starts_with('M'));
        let back = QrCode::encode_text(&l.link, QrCodeEcc::Medium).unwrap();
        assert_eq!(back.size(), l.size);
    }

    #[test]
    fn configured_key_comes_from_the_server_and_output_is_not_an_error_message() {
        let d = tempfile::tempdir().unwrap();
        let config = d.path().join("custom config.toml");
        fs::write(&config, format!("vapid_privkey = \"{PRIVATE}\"\n")).unwrap();
        let server = d.path().join("colliesocket");
        fs::write(
            &server,
            format!(
                "#!/bin/sh\n[ \"$1\" = -c ] && [ -f \"$2\" ] && [ \"$3\" = vapid ] && [ \"$4\" = test ] && [ \"$5\" = https://phone-link.invalid ] || exit 2\nprintf 'vapid t=signature,k={PUBLIC}\\n'\n"
            ),
        )
        .unwrap();
        fs::set_permissions(&server, fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(
            configured_phone_link(&server, &config).unwrap().link,
            airgapped_link(PUBLIC),
            "no Pack-generated key file is needed for an existing server key"
        );

        fs::write(&server, format!("#!/bin/sh\necho '{PRIVATE}'\nexit 1\n")).unwrap();
        let error = configured_phone_link(&server, &config).unwrap_err();
        assert!(error.contains("configuration"));
        assert!(!error.contains(PRIVATE));
    }

    #[test]
    fn a_stalled_key_query_times_out() {
        let d = tempfile::tempdir().unwrap();
        let server = d.path().join("colliesocket");
        fs::write(&server, "#!/bin/sh\nexec sleep 30\n").unwrap();
        fs::set_permissions(&server, fs::Permissions::from_mode(0o700)).unwrap();
        let started = Instant::now();
        let error = configured_public_key(
            &server,
            &d.path().join("config.toml"),
            Duration::from_millis(30),
        )
        .unwrap_err();
        assert!(error.contains("in time"));
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn invalid_server_key_output_is_rejected() {
        assert_eq!(
            key_from_header(&format!("vapid t=signature,k={PUBLIC}\n")).unwrap(),
            PUBLIC
        );
        for invalid in [
            PRIVATE.to_string(),
            format!("error,k={PUBLIC}"),
            "vapid t=signature,k=bad".into(),
            format!("vapid t=signature,k={PUBLIC},extra=value"),
            format!("vapid t=signature,k={}", URL_SAFE_NO_PAD.encode([0u8; 65])),
        ] {
            let error = key_from_header(&invalid).unwrap_err();
            assert_eq!(error, "CollieSocket returned an invalid relay key");
        }
    }

    fn splitmix64(state: &mut u64) -> u64 {
        *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = *state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn property_config() -> (u64, usize) {
        let seed = std::env::var("COLLIE_PROPERTY_SEED")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(20261216);
        let runs = std::env::var("COLLIE_PROPERTY_RUNS")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(300);
        (seed, runs)
    }

    #[test]
    fn property_public_key_accepts_valid_p256_and_rejects_malformed_inputs() {
        let (seed, runs) = property_config();
        let mut rng = seed;
        for case in 0..runs {
            let mut raw = [0u8; 32];
            for i in 0..4 {
                raw[i * 8..(i + 1) * 8].copy_from_slice(&splitmix64(&mut rng).to_le_bytes());
            }
            let encoded = URL_SAFE_NO_PAD.encode(raw);
            if SecretKey::from_slice(&raw).is_ok() {
                let pub_key = public_key(&encoded)
                    .unwrap_or_else(|e| panic!("seed={seed} case={case}: valid key failed: {e}"));
                assert_eq!(
                    pub_key.len(),
                    87,
                    "seed={seed} case={case}: unexpected pubkey len"
                );
                assert!(
                    !pub_key.contains('='),
                    "seed={seed} case={case}: padded pubkey"
                );
            } else {
                assert!(public_key(&encoded).is_err(), "seed={seed} case={case}");
            }
            // Wrong-length base64url strings must always fail without panicking.
            let short_len = ((splitmix64(&mut rng) % 31) + 1) as usize;
            let short = URL_SAFE_NO_PAD.encode(&raw[..short_len]);
            let short_res = public_key(&short);
            assert!(
                short_res.is_err(),
                "seed={seed} case={case} short_len={short_len} short={short} res={short_res:?}"
            );
        }
    }
}
