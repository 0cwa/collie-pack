//! The relay's identity for the phone: a VAPID key of Pack's own, and the `mollysocket://link` that hands its public
//! half to Collie IM.
//!
//! Collie IM recognizes a relay by this public key, not by an address, so every Pack install needs a key of its own,
//! kept for as long as CollieSocket's database is. It lives next to that database and is removed with it.
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use p256::{elliptic_curve::sec1::ToEncodedPoint, SecretKey};
use qrcodegen::{QrCode, QrCodeEcc};
use serde::Serialize;
use std::{
    fs::{self, OpenOptions},
    io::{Read, Write},
    os::unix::fs::OpenOptionsExt,
    path::Path,
};

/// Public key of the 32-byte private key `private` (base64url, as CollieSocket stores it): the uncompressed P-256
/// point, base64url without padding, which is the 87 characters Collie IM expects.
pub fn public_key(private: &str) -> Result<String, String> {
    let bytes = URL_SAFE_NO_PAD
        .decode(private.trim_end())
        .map_err(|_| "the VAPID key file is not base64url")?;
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

/// The link Collie IM scans to use this relay in air-gapped mode: Pack has no web server for the phone to reach, so
/// the phone exports its enrollment as a file instead.
pub fn airgapped_link(public_key: &str) -> String {
    format!("mollysocket://link?vapid={public_key}&type=airgapped")
}

/// What the window shows: the link as text, and as a QR code drawn from `path` (an SVG path of the dark modules,
/// one unit per module, inside a `size` x `size` box without the quiet zone).
#[derive(Serialize, Debug, Clone, PartialEq)]
pub struct PhoneLink {
    pub link: String,
    pub size: i32,
    pub path: String,
}

pub fn phone_link(key_file: &Path) -> Result<PhoneLink, String> {
    let private = fs::read_to_string(key_file)
        .map_err(|e| format!("cannot read {}: {e}", key_file.display()))?;
    let link = airgapped_link(&public_key(&private)?);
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
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("vapid.key");
        fs::write(&path, PRIVATE).unwrap();
        let l = phone_link(&path).unwrap();
        // Collie IM: scheme mollysocket, authority link, a vapid of 87 characters, type airgapped.
        assert_eq!(
            l.link,
            format!("mollysocket://link?vapid={PUBLIC}&type=airgapped")
        );
        assert!(l.size >= 21 && l.path.starts_with('M'));
        let back = QrCode::encode_text(&l.link, QrCodeEcc::Medium).unwrap();
        assert_eq!(back.size(), l.size);
    }
}
