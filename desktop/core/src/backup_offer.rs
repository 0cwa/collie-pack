//! Hands Collie Barkup's one-time phone offer to a phone that CollieSocket already reaches (`backup-offer/v1`).
//!
//! The offer holds a token that connects its holder to the backup server. It goes to CollieSocket through a pipe,
//! never as an argument, and no part of it may reach a file, a log, an error or the window.
use crate::{
    enrollment,
    paths::{Bins, Dirs},
    proto::BarkupOffer,
    recovery::{parse_colliesocket_error, Zeroizing},
};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::time::Duration;

/// CollieSocket gives the push server ten seconds.
const TIMEOUT: Duration = Duration::from_secs(20);

/// The contract's error codes. The window explains each one, so nothing else that CollieSocket prints is passed on.
const CODES: [&str; 14] = [
    "pipe_required",
    "offer_too_large",
    "invalid_offer",
    "offer_expired",
    "account_not_allowed",
    "no_such_receiver",
    "receiver_id_required",
    "receiver_inactive",
    "receiver_not_encrypted_v4",
    "receiver_changed",
    "destination_not_allowed",
    "provider_refused",
    "provider_unreachable",
    "state_unavailable",
];

#[derive(Deserialize)]
struct Sent {
    confirmation_code: String,
    provider_accepted: bool,
}

/// The number the owner types on the phone, which computes it from the line it received.
fn confirmation_code(line: &str) -> String {
    let mut hash = Sha256::new();
    hash.update(b"collie-backup-offer/v1:confirm\0");
    hash.update(line.as_bytes());
    let mut number = [0; 8];
    number.copy_from_slice(&hash.finalize()[..8]);
    format!("{:06}", u64::from_be_bytes(number) % 1_000_000)
}

/// Send `offer` once and return the number for it, or an error code.
pub(crate) fn send(
    dirs: &Dirs,
    bins: &Bins,
    env: &[(String, String)],
    offer: &BarkupOffer,
    account: &str,
    receiver: &str,
) -> Result<String, String> {
    let line = Zeroizing::new(serde_json::to_string(offer).map_err(|_| "invalid_offer")?);
    let (status, out, err) = enrollment::run_with_input(
        crate::process::command(&bins.colliesocket)
            .arg("-c")
            .arg(dirs.colliesocket_config())
            .args(["backup", "offer", "--account-id", account])
            .args(["--receiver-id", receiver, "--stdin"])
            .envs(env.iter().cloned()),
        TIMEOUT,
        Some(line.as_bytes()),
    )
    .map_err(|_| "no_answer")?;
    if !status.success() {
        let code = parse_colliesocket_error(&out, &err);
        return Err(CODES
            .into_iter()
            .find(|known| code.as_deref() == Some(known))
            .unwrap_or("no_answer")
            .into());
    }
    let sent: Sent = serde_json::from_str(out.trim()).map_err(|_| "no_answer")?;
    let code = confirmation_code(&line);
    if !sent.provider_accepted {
        return Err("no_answer".into());
    }
    if sent.confirmation_code != code {
        return Err("number_mismatch".into());
    }
    Ok(code)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    const TOKEN: &str = "SYNTHETIC-TOKEN";

    #[test]
    fn numbers_match_the_contract() {
        // Computed with Python's hashlib. test/backup-offer-proof.py also compares with the contract's phone.
        for (line, code) in [("{}", "095820"), ("{\"a\":14}", "093939")] {
            assert_eq!(confirmation_code(line), code);
        }
    }

    fn offer() -> BarkupOffer {
        serde_json::from_value(serde_json::json!({
            "collie_barkup_pairing": 1, "url": "https://192.168.1.10:18083",
            "routes": ["https://192.168.1.10:18083"], "certificate": "AA==",
            "tunnel": "https://push.example.org", "token": TOKEN,
            "expires_at": "2030-01-01T00:00:00Z",
        }))
        .unwrap()
    }

    /// Runs `answer` as CollieSocket, after recording its arguments and input.
    fn send_to(answer: &str) -> (Result<String, String>, String, String) {
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("colliesocket");
        let root = dir.path().display();
        crate::test_script(
            &bin,
            &format!("echo \"$*\" > '{root}/args'\ncat > '{root}/input'\n{answer}"),
        );
        let mut bins = Bins::locate();
        bins.colliesocket = bin;
        let dirs = Dirs::new(dir.path(), dir.path());
        let result = send(&dirs, &bins, &[], &offer(), "account", "receiver");
        let read = |name| fs::read_to_string(dir.path().join(name)).unwrap();
        (result, read("args"), read("input"))
    }

    #[test]
    fn the_offer_goes_through_the_pipe_and_the_number_belongs_to_that_line() {
        let line = serde_json::to_string(&offer()).unwrap();
        let code = confirmation_code(&line);
        let accepted = |code: &str| {
            format!("echo '{{\"confirmation_code\":\"{code}\",\"provider_accepted\":true}}'")
        };
        let (result, args, input) = send_to(&accepted(&code));
        assert_eq!(result.unwrap(), code);
        assert_eq!(input, line);
        assert!(args
            .trim()
            .ends_with("backup offer --account-id account --receiver-id receiver --stdin"));
        assert!(!args.contains(TOKEN));
        let other = if code == "000000" { "000001" } else { "000000" };
        assert_eq!(send_to(&accepted(other)).0.unwrap_err(), "number_mismatch");
    }

    #[test]
    fn only_known_codes_are_passed_on() {
        for code in CODES {
            let (result, ..) = send_to(&format!("echo '{{\"error\":\"{code}\"}}' >&2; exit 1"));
            assert_eq!(result.unwrap_err(), code);
        }
        for answer in [
            &format!("echo '{{\"error\":\"{TOKEN}\"}}' >&2; exit 1"),
            &format!("echo 'error: {TOKEN}' >&2; exit 2"),
            &format!("echo '{TOKEN}'"),
            "echo '{\"confirmation_code\":\"000000\",\"provider_accepted\":false}'",
        ] {
            assert_eq!(send_to(answer).0.unwrap_err(), "no_answer");
        }
    }
}
