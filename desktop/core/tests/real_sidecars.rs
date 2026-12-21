//! Against real sidecar binaries, each skipped unless its variable names one:
//! * `COLLIESOCKET_BIN`: CollieSocket accepts the key file and config Pack writes, and signs with the public key that
//!   Pack puts in the phone link.
//! * `COLLIE_WHISTLE_BIN`: the public provider, run as Pack runs it, passes Pack's route check, and the phone's
//!   ntfy login (any user, the token as password) can subscribe.
use pack_core::{
    paths::{Dirs, Settings},
    phone_link, remote, supervisor,
};
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::Path,
    process::Command,
    thread,
    time::{Duration, Instant},
};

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

#[test]
fn public_provider_passes_the_route_check() {
    let Some(bin) = std::env::var_os("COLLIE_WHISTLE_BIN") else {
        eprintln!("COLLIE_WHISTLE_BIN is not set; skipped");
        return;
    };
    let tmp = tempfile::tempdir().unwrap();
    let files = remote::Files {
        dir: tmp.path().join("remote"),
    };
    files
        .save(
            &remote::Route::Url {
                url: "https://push.example.org".into(),
            },
            None,
            remote::EndpointPolicy::SelfHostedOnly,
        )
        .unwrap();
    let token = files.provider_token_value().unwrap();
    let port = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    };
    let mut child = Command::new(bin)
        .env("WHISTLE_LISTEN", format!("127.0.0.1:{port}"))
        .env("WHISTLE_TOKEN", &token)
        .spawn()
        .unwrap();
    let base = format!("http://127.0.0.1:{port}");
    let t = Instant::now();
    let check = loop {
        let c = remote::check(&base, Duration::from_secs(2)).unwrap();
        if c.reachable || t.elapsed() > Duration::from_secs(10) {
            break c;
        }
        thread::sleep(Duration::from_millis(100));
    };
    let login = Command::new("curl")
        .args(["-sS", "-o", "/dev/null", "-w", "%{http_code}", "-u"])
        .arg(format!("collie:{token}"))
        .arg(format!("{base}/pack-auth-check/json?poll=1"))
        .output()
        .unwrap();
    let _ = child.kill();
    let _ = child.wait();
    assert!(check.reachable && check.subscribers_need_token, "{check:?}");
    assert_eq!(String::from_utf8_lossy(&login.stdout), "200");
}

#[test]
#[ignore = "requires the pinned COLLIESOCKET_BIN"]
fn molly_private_import_restart_and_pause() {
    use pack_core::{
        client,
        paths::Bins,
        proto::{MollyParameters, Request},
    };
    let tmp = tempfile::tempdir().unwrap();
    let dirs = Dirs::new(tmp.path().join("data"), tmp.path().join("run"));
    fs::create_dir_all(&dirs.data).unwrap();
    fs::write(dirs.relay_paused(), b"").unwrap();
    let bins = Bins {
        colliesocket: std::env::var_os("COLLIESOCKET_BIN").unwrap().into(),
        whistle: "/bin/false".into(),
        ..Bins::runtime_tools()
    };
    let start = || {
        let d = dirs.clone();
        let b = bins.clone();
        let handle = thread::spawn(move || supervisor::run_headless(d, b, Settings::default()));
        let deadline = Instant::now() + Duration::from_secs(8);
        while client::status(&dirs).is_err() {
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(50));
        }
        handle
    };
    let send = |req| client::request(&dirs, &req, Duration::from_secs(15)).unwrap();
    let origin = "https://127.0.0.1:1";
    let import = |replace| {
        let line = format!("connection add aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa 2 synthetic-molly-password {origin}/private-topic");
        Request::SetMolly {
            origin: Some(origin.into()),
            parameters: Some(MollyParameters(line)),
            replace,
        }
    };
    let handle = start();
    assert!(send(Request::PhoneLink).ok);
    assert!(!format!("{:?}", import(false)).contains("synthetic-molly-password"));
    let reply = send(import(false));
    assert!(reply.ok, "{:?}", reply.error);
    assert_eq!(reply.detail.unwrap()["provider_accepted"], false);
    let status = reply.status.unwrap();
    assert_eq!(status.devices[0].mode, "molly_primary");
    assert!(!status.relay_enabled);
    assert!(!serde_json::to_string(&status)
        .unwrap()
        .contains("private-topic"));
    let offer = send(Request::PairingCreate {
        host_label: "Pack".into(),
        ttl_seconds: 120,
        intent: pack_core::proto::PairingIntent::AddReceiver,
        account_id: None,
        listen: None,
        submit_url: None,
        request_id: None,
    });
    assert!(offer.ok, "{:?}", offer.error);
    let detail = offer.detail.unwrap();
    assert_eq!(detail["bridge_device_id"], 2);
    assert_eq!(detail["offer"]["provider_origin"], origin);
    assert!(!send(import(false)).ok);
    assert!(send(import(true)).ok);
    assert!(send(Request::Stop).ok);
    handle.join().unwrap().unwrap();
    let handle = start();
    assert_eq!(
        client::status(&dirs).unwrap().molly_origin.as_deref(),
        Some(origin)
    );
    let toggle = |origin| {
        send(Request::SetMolly {
            origin,
            parameters: None,
            replace: false,
        })
        .status
        .unwrap()
    };
    assert!(toggle(None).molly_origin.is_none());
    assert_eq!(
        toggle(Some(origin.into())).molly_origin.as_deref(),
        Some(origin)
    );
    assert!(send(Request::Stop).ok);
    handle.join().unwrap().unwrap();
}
