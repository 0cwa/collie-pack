//! Remote lock and erase for the owner's phones (`remote-control/v2`).
//!
//! CollieSocket stores the phones and delivers commands. It cannot create one: only this
//! computer holds the owner key, and it asks for the passphrase each time (see [`crate::recovery`]).
//! A phone counts only after the owner compared its code and approved it here.

use crate::{
    enrollment, pairing,
    paths::{Bins, Dirs},
    recovery,
};
use colliesocket_recovery::{
    b64url_encode, parse_uuidv4, random_uuidv4, Action, Command, DeliveryMode, MAX_LIFETIME_SECONDS,
};
use serde_json::{json, Value};
use std::time::Duration;

/// Sending waits for the push server.
const TIMEOUT: Duration = Duration::from_secs(20);
const MAX_OFFER_BYTES: usize = 3072;

fn socket(dirs: &Dirs, bins: &Bins, args: &[&str], input: Option<&[u8]>) -> Result<Value, String> {
    let (status, out, err) = enrollment::run_with_input(
        crate::process::colliesocket_command(&bins.colliesocket)
            .arg("-c")
            .arg(dirs.colliesocket_config())
            .arg("remote")
            .args(args)
            .envs(crate::supervisor::relay_env_for_dirs(dirs)),
        TIMEOUT,
        input,
    )?;
    if status.success() {
        serde_json::from_str(out.trim())
            .map_err(|_| "CollieSocket returned an answer Pack does not understand.".into())
    } else {
        Err(explain(
            recovery::parse_colliesocket_error(&out, &err).as_deref(),
        ))
    }
}

fn explain(code: Option<&str>) -> String {
    match code {
        Some("fingerprint_mismatch") => "The codes do not match. Do not approve this phone.",
        Some("invalid_enrollment") => "These are not valid pairing details from Collie IM.",
        Some("invalid_endpoint") => "CollieSocket does not allow this phone's push server.",
        Some("action_not_allowed") => "The phone does not allow this. Turn it on in Collie IM.",
        Some("erase_already_pending") => "An erase is already waiting for this phone.",
        Some("not_found") => "This phone is no longer paired. Refresh the list.",
        Some("phone_not_approved") => "Approve this phone first.",
        Some("phone_removed") => {
            "This phone was removed. Remove the pairing in Collie IM and pair it again."
        }
        Some("offer_outdated") => {
            "These pairing details are out of date. Copy them from the phone again."
        }
        Some("pairing_mismatch") => {
            "These pairing details do not belong to the phone Pack already knows."
        }
        Some(other) => return format!("CollieSocket could not do this ({other})."),
        None => "CollieSocket could not do this.",
    }
    .into()
}

fn checked_id(id: &str) -> Result<&str, String> {
    parse_uuidv4(id)
        .map(|_| id)
        .map_err(|_| "Unknown phone or command.".into())
}

/// Phones waiting for approval and paired phones, each with its recent commands.
pub fn phones(dirs: &Dirs, bins: &Bins) -> Result<Vec<Value>, String> {
    if !dirs.colliesocket_config().exists() {
        return Ok(Vec::new());
    }
    match socket(dirs, bins, &["list"], None)?["phones"].take() {
        Value::Array(phones) => Ok(phones),
        _ => Err("CollieSocket returned an answer Pack does not understand.".into()),
    }
}

/// The code Collie IM scans. It is the public half of the owner key, so it is safe to show.
pub fn add_phone(dirs: &Dirs) -> Result<Value, String> {
    let key = recovery::key_info(dirs)?.ok_or("Choose a passphrase first.")?;
    let (size, path) = pairing::offer_path(&key.public_key)?;
    Ok(json!({"code": key.public_key, "fingerprint": key.fingerprint, "size": size, "path": path}))
}

/// Pairing details copied from the phone, for when it cannot reach CollieSocket itself.
pub fn paste(dirs: &Dirs, bins: &Bins, details: &str) -> Result<Value, String> {
    let details = details.trim();
    if details.is_empty() || details.len() > MAX_OFFER_BYTES {
        return Err(explain(Some("invalid_enrollment")));
    }
    socket(dirs, bins, &["offer", "--stdin"], Some(details.as_bytes()))
}

pub fn approve(dirs: &Dirs, bins: &Bins, id: &str, fingerprint: &str) -> Result<Value, String> {
    let phone = find(dirs, bins, id)?;
    require_own_key(dirs, &phone)?;
    let args = [
        "approve",
        "--installation-id",
        id,
        "--fingerprint",
        fingerprint,
    ];
    socket(dirs, bins, &args, None)
}

pub fn remove(dirs: &Dirs, bins: &Bins, id: &str) -> Result<Value, String> {
    let args = ["remove", "--installation-id", checked_id(id)?];
    socket(dirs, bins, &args, None)
}

pub fn cancel(dirs: &Dirs, bins: &Bins, command_id: &str) -> Result<Value, String> {
    let args = ["cancel", "--command-id", checked_id(command_id)?];
    socket(dirs, bins, &args, None)
}

fn find(dirs: &Dirs, bins: &Bins, id: &str) -> Result<Value, String> {
    checked_id(id)?;
    phones(dirs, bins)?
        .into_iter()
        .find(|phone| phone["installation_id"] == id)
        .ok_or_else(|| explain(Some("not_found")))
}

fn require_own_key(dirs: &Dirs, phone: &Value) -> Result<(), String> {
    let key = recovery::key_info(dirs)?.ok_or("Choose a passphrase first.")?;
    if phone["controller_public_key"] == key.public_key.as_str() {
        Ok(())
    } else {
        Err("This phone is paired with a different key. Remove it and pair it again.".into())
    }
}

/// What the owner types before an erase: the phone's name, or the end of its ID when it has none.
pub fn erase_confirmation(phone: &Value) -> String {
    let label = phone["label"].as_str().unwrap_or("").trim();
    if label.is_empty() {
        let id = phone["installation_id"].as_str().unwrap_or("");
        id.get(id.len().saturating_sub(8)..)
            .unwrap_or("")
            .to_owned()
    } else {
        label.to_owned()
    }
}

/// A lock is dropped if the phone stays offline for a day: a surprise lock weeks later helps nobody.
/// An erase keeps waiting until the owner cancels it.
fn command(phone: &Value, action: Action, now: i64) -> Result<Command, String> {
    let (mode, expires_at) = match action {
        Action::Lock => (DeliveryMode::BoundedTtl, now + MAX_LIFETIME_SECONDS),
        Action::Erase => (DeliveryMode::UntilReconnect, 0),
    };
    let text = |name: &str| phone[name].as_str().unwrap_or("").to_owned();
    Command::new_with_mode(
        action,
        mode,
        text("product"),
        parse_uuidv4(&text("installation_id")).map_err(|_| "Unknown phone or command.")?,
        phone["generation"].as_u64().unwrap_or(0),
        random_uuidv4(),
        now,
        expires_at,
    )
    .map_err(|e| format!("Pack could not create the command ({}).", e.code()))
}

/// Sign with the owner key and hand the command to CollieSocket. `confirmation` is needed for an erase.
pub fn send(
    dirs: &Dirs,
    bins: &Bins,
    id: &str,
    action: Action,
    confirmation: Option<&str>,
    passphrase: &str,
) -> Result<Value, String> {
    let phone = find(dirs, bins, id)?;
    if phone["state"] != "approved" {
        return Err(explain(Some("phone_not_approved")));
    }
    let allowed = match action {
        Action::Lock => &phone["lock_allowed"],
        Action::Erase => &phone["erase_allowed"],
    };
    if allowed != &Value::Bool(true) {
        return Err(explain(Some("action_not_allowed")));
    }
    if action == Action::Erase && confirmation != Some(erase_confirmation(&phone).as_str()) {
        return Err("The confirmation does not match the phone's name.".into());
    }
    require_own_key(dirs, &phone)?;
    let command = command(&phone, action, recovery::unix_now())?;
    let frame = recovery::sign_with_owner_key(dirs, passphrase, &command)?;
    let args = ["send", "--installation-id", id, "--stdin"];
    socket(dirs, bins, &args, Some(b64url_encode(&frame).as_bytes()))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::{fs, os::unix::fs::PermissionsExt, path::Path};

    const ID: &str = "11111111-2222-4333-8444-555555555555";
    const PASS: &str = "synthetic passphrase";

    struct Fixture {
        dirs: Dirs,
        bins: Bins,
        root: tempfile::TempDir,
    }

    /// A stand-in for CollieSocket that lists one phone and records what Pack sends to it.
    fn fixture(phone: Value) -> Fixture {
        let root = tempfile::tempdir().unwrap();
        let dirs = Dirs::new(root.path().join("data"), root.path().join("run"));
        fs::create_dir_all(dirs.colliesocket_config().parent().unwrap()).unwrap();
        fs::write(dirs.colliesocket_config(), "").unwrap();
        let list = root.path().join("list.json");
        fs::write(&list, json!({"phones": [phone]}).to_string()).unwrap();
        let bin = root.path().join("colliesocket");
        fs::write(
            &bin,
            format!(
                "#!/bin/sh\nshift 3\nif [ \"$1\" = list ]; then cat '{list}'; exit; fi\n\
                 echo \"$*\" >> '{root}/calls'\n\
                 case \"$*\" in *--stdin*) cat > '{root}/input';; esac\n\
                 if [ -f '{root}/error' ]; then cat '{root}/error' >&2; exit 1; fi\necho '{{}}'\n",
                list = list.display(),
                root = root.path().display(),
            ),
        )
        .unwrap();
        fs::set_permissions(&bin, fs::Permissions::from_mode(0o755)).unwrap();
        let mut bins = Bins::locate();
        bins.colliesocket = bin;
        Fixture { dirs, bins, root }
    }

    fn phone(key: &str) -> Value {
        json!({"installation_id": ID, "product": "collieim-android-trailblazer", "label": "Pixel",
            "generation": 4, "state": "approved", "lock_allowed": true, "erase_allowed": true,
            "controller_public_key": key})
    }

    fn with_key(change: impl Fn(&mut Value)) -> Fixture {
        let f = fixture(Value::Null);
        let key = recovery::keygen(&f.dirs, PASS, false).unwrap().public_key;
        let mut phone = phone(&key);
        change(&mut phone);
        fs::write(
            f.root.path().join("list.json"),
            json!({"phones": [phone]}).to_string(),
        )
        .unwrap();
        f
    }

    fn sent(root: &Path) -> Option<Command> {
        let text = fs::read_to_string(root.join("input")).ok()?;
        let frame = colliesocket_recovery::b64url_decode_canonical(&text).unwrap();
        let (transcript, _) = frame.split_at(frame.len() - 64);
        Some(
            colliesocket_recovery::decode_transcript(transcript)
                .unwrap()
                .0,
        )
    }

    #[test]
    fn lock_ends_after_a_day_and_erase_waits_until_cancelled() {
        let f = with_key(|_| {});
        send(&f.dirs, &f.bins, ID, Action::Lock, None, PASS).unwrap();
        let lock = sent(f.root.path()).unwrap();
        assert_eq!(lock.action, Action::Lock);
        assert_eq!(lock.enrollment_generation, 4);
        assert_eq!(lock.expires_at - lock.issued_at, MAX_LIFETIME_SECONDS);

        send(&f.dirs, &f.bins, ID, Action::Erase, Some("Pixel"), PASS).unwrap();
        let erase = sent(f.root.path()).unwrap();
        assert_eq!(erase.action, Action::Erase);
        assert_eq!(erase.delivery_mode, DeliveryMode::UntilReconnect);
        assert_eq!(erase.expires_at, 0);
        assert_ne!(lock.command_id, erase.command_id);
    }

    #[test]
    fn nothing_is_sent_without_approval_permission_confirmation_key_and_passphrase() {
        type Change = fn(&mut Value);
        let cases: [(Change, Option<&str>, &str); 6] = [
            (|p| p["state"] = json!("waiting"), Some("Pixel"), PASS),
            (|p| p["erase_allowed"] = json!(false), Some("Pixel"), PASS),
            (|_| {}, None, PASS),
            (|_| {}, Some("Other"), PASS),
            (
                |p| p["controller_public_key"] = json!("other"),
                Some("Pixel"),
                PASS,
            ),
            (|_| {}, Some("Pixel"), "wrong"),
        ];
        for (change, confirmation, passphrase) in cases {
            let f = with_key(change);
            let result = send(
                &f.dirs,
                &f.bins,
                ID,
                Action::Erase,
                confirmation,
                passphrase,
            );
            assert!(result.is_err());
            assert!(!f.root.path().join("calls").exists());
        }
    }

    #[test]
    fn approval_passes_the_compared_code_and_explains_a_mismatch() {
        let f = with_key(|p| p["state"] = json!("waiting"));
        approve(&f.dirs, &f.bins, ID, "AAAA-BBBB").unwrap();
        let calls = fs::read_to_string(f.root.path().join("calls")).unwrap();
        assert_eq!(
            calls.trim(),
            format!("approve --installation-id {ID} --fingerprint AAAA-BBBB")
        );
        fs::write(
            f.root.path().join("error"),
            r#"{"error":"fingerprint_mismatch"}"#,
        )
        .unwrap();
        let error = approve(&f.dirs, &f.bins, ID, "AAAA-CCCC").unwrap_err();
        assert!(error.contains("do not match"));
        let other = with_key(|p| p["controller_public_key"] = json!("other"));
        assert!(approve(&other.dirs, &other.bins, ID, "AAAA-BBBB").is_err());
    }

    #[test]
    fn unnamed_phone_is_confirmed_by_the_end_of_its_id() {
        assert_eq!(
            erase_confirmation(&json!({"label": " ", "installation_id": ID})),
            "55555555"
        );
        assert_eq!(erase_confirmation(&phone("k")), "Pixel");
    }

    #[test]
    fn a_log_line_before_the_error_does_not_hide_the_reason() {
        let err = "[2026-01-01T00:00:00Z INFO  mollysocket::config] Config file supplied\n{\"error\":\"fingerprint_mismatch\"}\n";
        assert_eq!(
            explain(recovery::parse_colliesocket_error("", err).as_deref()),
            "The codes do not match. Do not approve this phone."
        );
    }

    #[test]
    fn phone_code_needs_an_owner_key_and_no_config_means_no_phones() {
        let f = with_key(|_| {});
        let shown = add_phone(&f.dirs).unwrap();
        assert_eq!(shown["code"].as_str().unwrap().len(), 43);
        assert!(shown["size"].as_i64().unwrap() > 20);
        fs::remove_file(f.dirs.colliesocket_config()).unwrap();
        assert!(phones(&f.dirs, &f.bins).unwrap().is_empty());
        let empty = fixture(Value::Null);
        assert!(add_phone(&empty.dirs).is_err());
    }
}
