//! Against a real CollieSocket binary, when `COLLIESOCKET_BIN` names one (skipped otherwise): it accepts the key file
//! and config Pack writes, and signs with the public key that Pack puts in the phone link.
use pack_core::{
    paths::{Dirs, Settings},
    phone_link, supervisor,
};
use std::{fs, os::unix::fs::PermissionsExt, path::Path, process::Command};

#[test]
fn colliesocket_signs_with_the_key_in_the_phone_link() {
    let Some(bin) = std::env::var_os("COLLIESOCKET_BIN") else {
        eprintln!("COLLIESOCKET_BIN is not set; skipped");
        return;
    };
    let tmp = tempfile::tempdir().unwrap();
    let dirs = Dirs::new(tmp.path().join("data"), tmp.path().join("run"));
    let dir = dirs.colliesocket_dir();
    fs::create_dir_all(&dir).unwrap();
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
    let public = phone_link::ensure_key(&dirs.vapid_key()).unwrap();
    fs::write(
        dirs.colliesocket_config(),
        supervisor::default_colliesocket_config(&dirs, &Settings::default()),
    )
    .unwrap();
    fs::set_permissions(
        dirs.colliesocket_config(),
        fs::Permissions::from_mode(0o600),
    )
    .unwrap();
    let out = Command::new(&bin)
        .arg("-c")
        .arg(dirs.colliesocket_config())
        .args(["vapid", "test", "https://ntfy.example/topic"])
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(
        text.contains(&format!(",k={public}")),
        "stdout: {text} stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        phone_link::configured_phone_link(Path::new(&bin), &dirs.colliesocket_config())
            .unwrap()
            .link
            .contains(&public)
    );

    // The UI must use an explicitly configured identity, even when Pack's own key file also exists.
    let private = "DSqYuWchrB6yIMYJtidvqANeRQic4uWy34afzZRsZnI";
    let configured_public =
        "BOniQ9xHBPNY9gnQW4o-16vHqOb40pEIMifyUdFsxAgyzVkFMguxw0QrdbZcq8hRjN2zpeInRvKVPlkzABvuTnI";
    fs::write(
        dirs.colliesocket_config(),
        format!("vapid_privkey = \"{private}\"\n"),
    )
    .unwrap();
    assert_eq!(
        phone_link::configured_phone_link(Path::new(&bin), &dirs.colliesocket_config())
            .unwrap()
            .link,
        phone_link::airgapped_link(configured_public)
    );

    // CollieSocket gives a configured key file precedence over an inline private key.
    fs::write(
        dirs.colliesocket_config(),
        format!(
            "vapid_privkey = \"{private}\"\nvapid_key_file = {:?}\n",
            dirs.vapid_key().display().to_string()
        ),
    )
    .unwrap();
    assert_eq!(
        phone_link::configured_phone_link(Path::new(&bin), &dirs.colliesocket_config())
            .unwrap()
            .link,
        phone_link::airgapped_link(&public)
    );
}
