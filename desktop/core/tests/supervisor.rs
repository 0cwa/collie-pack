//! The supervisor end to end with fake sidecars: lock, socket, restart, enrollment import, stop.
use pack_core::{
    client, enrollment,
    paths::{Bins, Dirs, Settings},
    proto::Request,
    remote::{EndpointPolicy, Route},
    supervisor,
};
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::Path,
    sync::Barrier,
    thread,
    time::{Duration, Instant},
};

fn script(path: &Path, body: &str) {
    fs::write(path, format!("#!/bin/sh\n{body}\n")).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

fn wait_for(what: &str, mut f: impl FnMut() -> bool) {
    let t = Instant::now();
    while t.elapsed() < Duration::from_secs(10) {
        if f() {
            return;
        }
        thread::sleep(Duration::from_millis(100));
    }
    panic!("timed out waiting for {what}");
}

#[cfg(feature = "desktop")]
#[test]
fn enabled_backups_wait_for_private_storage_and_stop_cancels_the_retry() {
    let tmp = tempfile::tempdir().unwrap();
    let dirs = Dirs::new(tmp.path().join("data"), tmp.path().join("run"));
    let root = dirs.data.join("barkup");
    let data = root.join("data");
    let state = root.join("state");
    for dir in [&root, &data, &state] {
        fs::create_dir_all(dir).unwrap();
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700)).unwrap();
    }
    fs::write(dirs.local_provider_preference(), "off").unwrap();
    let flag = dirs.data.join("barkup-enabled");
    fs::write(&flag, "phone").unwrap();
    fs::write(data.join("archive"), "retained").unwrap();
    let bins = Bins {
        colliesocket: tmp.path().join("colliesocket"),
        barkup: tmp.path().join("collie-barkup"),
        ..Bins::runtime_tools()
    };
    script(&bins.colliesocket, "echo '[]'");
    script(
        &bins.barkup,
        r#"[ "$BARKUP_BIND" = 127.0.0.1:18082 ] && [ "$BARKUP_PHONE_PORT" = 18083 ] &&
           [ -z "$BARKUP_TUNNEL_KEY" ] && [ -f "$BARKUP_DATA/archive" ] || exit 1
           echo started >> "$BARKUP_STATE_DIR/starts"
           exec sleep 60"#,
    );
    let status = || client::status(&dirs).unwrap().barkup.unwrap();
    let waiting = || {
        let service = status().service.unwrap();
        service.pid.is_none()
            && service
                .last_exit
                .is_some_and(|e| e.contains("backup folder"))
    };
    let start = || {
        let d = dirs.clone();
        let b = bins.clone();
        let supervisor = thread::spawn(move || supervisor::run(d, b, Settings::default()));
        wait_for("the socket", || client::status(&dirs).is_ok());
        wait_for("the first storage check", waiting);
        let b = status();
        assert!(b.enabled && b.phone && !b.tunnel);
        supervisor
    };
    let request = |req| {
        let reply = client::request(&dirs, &req, Duration::from_secs(5)).unwrap();
        assert!(reply.ok, "{:?}", reply.error);
    };
    fs::set_permissions(&data, fs::Permissions::from_mode(0o755)).unwrap();
    let sup = start();
    fs::set_permissions(&data, fs::Permissions::from_mode(0o700)).unwrap();
    let starts = state.join("starts");
    wait_for("Barkup after storage returns", || starts.exists());
    assert_eq!(fs::read_to_string(&flag).unwrap(), "phone");

    // A crash must not start a fresh archive in place of temporarily missing storage.
    let pid = status().service.unwrap().pid.unwrap();
    let offline = tmp.path().join("offline");
    fs::rename(&data, &offline).unwrap();
    assert_eq!(unsafe { libc::kill(pid as i32, libc::SIGKILL) }, 0);
    wait_for("the next storage check", waiting);
    assert!(!data.exists());
    fs::rename(&offline, &data).unwrap();
    wait_for("Barkup after a crash", || {
        fs::read_to_string(&starts).unwrap().lines().count() == 2
    });
    request(Request::Stop);
    sup.join().unwrap().unwrap();

    fs::rename(&data, &offline).unwrap();
    let sup = start();
    let set = |enabled| Request::SetBarkup {
        enabled,
        phone: false,
        tunnel: false,
        keep_tunnel: false,
    };
    request(set(false));
    let retry = || client::request(&dirs, &set(true), Duration::from_secs(5)).unwrap();
    assert!(!retry().ok);
    assert!(!data.exists());
    fs::rename(&offline, &data).unwrap();
    fs::rename(&root, &offline).unwrap();
    assert!(!retry().ok);
    assert!(!root.exists());
    fs::rename(&offline, &root).unwrap();
    thread::sleep(Duration::from_millis(1500)); // Past the first retry.
    let stopped = status();
    assert!(!stopped.enabled && stopped.service.is_none());
    assert!(!flag.exists());
    assert_eq!(fs::read_to_string(&starts).unwrap(), "started\nstarted\n");
    assert_eq!(
        fs::read_to_string(data.join("archive")).unwrap(),
        "retained"
    );
    request(Request::Stop);
    sup.join().unwrap().unwrap();
}

#[test]
fn supervises_restarts_imports_and_stops() {
    let tmp = tempfile::tempdir().unwrap();
    let bin = tmp.path().join("bin");
    fs::create_dir(&bin).unwrap();
    script(&bin.join("collie-whistle"), "exec sleep 600");
    // Fake CollieSocket: `-c cfg enrollment import --file F` requires a 0600 file; `-c cfg server` runs.
    script(&bin.join("colliesocket"), "if [ \"$3\" = vapid ]; then printf 'vapid t=signature,k=BOniQ9xHBPNY9gnQW4o-16vHqOb40pEIMifyUdFsxAgyzVkFMguxw0QrdbZcq8hRjN2zpeInRvKVPlkzABvuTnI\\n'; exit 0; fi\nif [ \"$3:$4\" = enrollment:status ]; then cat \"$(dirname \"$2\")/test-status.json\"; exit $?; fi\nif [ \"$3\" = enrollment ]; then [ \"$(stat -c %a \"$6\")\" = 600 ] && echo '{\"status\":\"accepted\"}' && exit 0; exit 1; fi\nexec sleep 600");
    let dirs = Dirs::new(tmp.path().join("data"), tmp.path().join("run"));
    // Fake cloudflared: records its arguments and token, then stays up like a connected tunnel.
    let seen = tmp.path().join("cloudflared.seen");
    script(
        &bin.join("cloudflared"),
        &format!(
            "echo \"$* token=$TUNNEL_TOKEN\" > {}\nexec sleep 600",
            seen.display()
        ),
    );
    let bins = Bins {
        whistle: bin.join("collie-whistle"),
        colliesocket: bin.join("colliesocket"),
        cloudflared: bin.join("cloudflared"),
        ..Bins::runtime_tools()
    };

    // A staged copy left behind by an earlier import that could not delete it.
    let leftover = enrollment::stage_copy(
        &{
            let p = tmp.path().join("old.json");
            fs::write(&p, b"{}").unwrap();
            p
        },
        &dirs.incoming(),
    )
    .unwrap();

    let d = dirs.clone();
    let b = bins.clone();
    let sup = thread::spawn(move || supervisor::run(d, b, Settings::default()));
    wait_for("the socket", || client::status(&dirs).is_ok());
    assert!(!leftover.exists(), "startup removes retained staged copies");

    // Only one supervisor per user.
    assert!(matches!(
        supervisor::run(dirs.clone(), bins.clone(), Settings::default()),
        Err(supervisor::Error::AlreadyRunning)
    ));

    let st = client::status(&dirs).unwrap();
    let logs = client::request(&dirs, &Request::LogsInfo, Duration::from_secs(3)).unwrap();
    let logs: pack_core::proto::LogsInfo = serde_json::from_value(logs.detail.unwrap()).unwrap();
    assert_eq!(logs.logs_dir, dirs.logs());
    assert_eq!(logs.source, pack_core::proto::LogPathSource::Supervisor);
    assert_eq!(st.whistle.state, "stopped");
    assert!(!st.local_provider_enabled);
    assert!(st.remote.is_none());
    let set_local = |enabled| {
        client::request(
            &dirs,
            &Request::SetLocalProvider { enabled },
            Duration::from_secs(10),
        )
        .unwrap()
    };
    assert!(set_local(true).ok);
    wait_for("explicit local provider start", || {
        client::status(&dirs).unwrap().whistle.pid.is_some()
    });
    let st = client::status(&dirs).unwrap();
    assert_eq!(st.colliesocket.state, "not-enrolled");
    assert!(!st.enrolled);
    assert_eq!(st.whistle_url, "http://127.0.0.1:18080");
    let cfg = fs::read_to_string(dirs.colliesocket_config()).unwrap();
    // The relay has a private VAPID key of its own, and CollieSocket's config points at it.
    assert_eq!(
        fs::metadata(dirs.vapid_key()).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert!(cfg.contains("vapid_key_file = "));
    assert!(pack_core::phone_link::phone_link(&dirs.vapid_key())
        .unwrap()
        .link
        .ends_with("&type=airgapped"));
    // Ask the supervisor's selected server, not the window's or Pack's unrelated generated key file.
    let reply = client::request(&dirs, &Request::PhoneLink, Duration::from_secs(6)).unwrap();
    assert!(reply.ok, "{:?}", reply.error);
    let link: pack_core::phone_link::PhoneLink =
        serde_json::from_value(reply.detail.unwrap()).unwrap();
    assert_eq!(
        link.link,
        pack_core::phone_link::airgapped_link(
            "BOniQ9xHBPNY9gnQW4o-16vHqOb40pEIMifyUdFsxAgyzVkFMguxw0QrdbZcq8hRjN2zpeInRvKVPlkzABvuTnI"
        )
    );

    assert!(cfg.contains("webserver = false") && cfg.contains("push_only = false"));
    assert_eq!(
        fs::metadata(dirs.colliesocket_dir())
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o700
    );

    // Kill Whistle: it comes back with a new pid.
    let old = st.whistle.pid.unwrap();
    unsafe { libc::kill(old as i32, libc::SIGKILL) };
    wait_for("whistle restart", || {
        client::status(&dirs)
            .map(|s| s.whistle.pid.is_some_and(|p| p != old) && s.whistle.restarts == 1)
            .unwrap_or(false)
    });

    // A file outside incoming/ is refused (and left alone).
    let stray = tmp.path().join("stray.json");
    fs::write(&stray, b"{}").unwrap();
    let r = client::request(
        &dirs,
        &Request::ImportEnrollment {
            path: stray.display().to_string(),
        },
        Duration::from_secs(5),
    )
    .unwrap();
    assert!(!r.ok);
    assert!(stray.exists());

    // Import: the copy is deleted and CollieSocket starts.
    let src = tmp.path().join("enrollment.json");
    fs::write(&src, b"{}").unwrap();
    let copy = enrollment::stage_copy(&src, &dirs.incoming()).unwrap();
    let r = client::request(
        &dirs,
        &Request::ImportEnrollment {
            path: copy.display().to_string(),
        },
        Duration::from_secs(20),
    )
    .unwrap();
    assert!(r.ok, "{:?}", r.error);
    assert!(!copy.exists());
    assert_eq!(r.cleanup_warning, None);
    wait_for("colliesocket", || {
        client::status(&dirs)
            .map(|s| s.colliesocket.state == "running" && s.enrolled)
            .unwrap_or(false)
    });
    let cs_pid = client::status(&dirs).unwrap().colliesocket.pid.unwrap();

    // A public route: a second provider and the tunnel start; the token reaches cloudflared in its environment.
    let set = |token: Option<&str>| {
        client::request(
            &dirs,
            &Request::SetRoute {
                route: Route::Cloudflare {
                    hostname: "Push.Example.org".into(),
                },
                cloudflare_token: token.map(String::from),
                endpoint_policy: EndpointPolicy::SelfHostedOnly,
            },
            Duration::from_secs(10),
        )
        .unwrap()
    };
    let r = set(None);
    assert!(
        !r.ok && r.error.unwrap().contains("token"),
        "the first Cloudflare route needs its token"
    );
    use base64::{engine::general_purpose::STANDARD, Engine};
    let credential = STANDARD
        .encode(br#"{"a":"test","t":"12345678-1234-1234-1234-123456789abc","s":"dGVzdA=="}"#);
    let r = set(Some(&credential));
    assert!(r.ok, "{:?}", r.error);
    let st = r.status.unwrap();
    assert!(!st.devices_verified);
    assert_eq!(st.devices[0].mode, "unverified");
    assert_eq!(st.devices[0].endpoint_origin, None);
    assert_eq!(
        st.phone_provider,
        pack_core::proto::PhoneProvider::Unverified
    );
    let remote = st.remote.unwrap();
    assert_eq!(remote.endpoint_policy, EndpointPolicy::SelfHostedOnly);
    assert_eq!(remote.public_url, "https://push.example.org");
    assert_eq!(remote.tls_ends, "Cloudflare");
    assert!(remote.active && remote.route_revision > 0 && !remote.supervisor_instance.is_empty());
    let supervisor_pid = st.supervisor_pid;
    let initial_identity = (remote.route_revision, remote.supervisor_instance.clone());
    // A committed same-URL resave receives a new revision even when the destination is unchanged.
    assert!(set(None).ok);
    let resaved = client::status(&dirs).unwrap().remote.unwrap();
    assert_eq!(resaved.public_url, remote.public_url);
    assert_eq!(resaved.supervisor_instance, initial_identity.1);
    assert_eq!(resaved.route_revision, initial_identity.0 + 1);
    let stale_clear = client::request(
        &dirs,
        &Request::ClearRouteIf {
            expected_identity: pack_core::proto::RouteIdentity {
                supervisor_pid,
                supervisor_instance: initial_identity.1.clone(),
                route_revision: initial_identity.0,
            },
        },
        Duration::from_secs(10),
    )
    .unwrap();
    assert!(
        !stale_clear.ok,
        "a clear confirmed for an older same-URL revision must be rejected"
    );
    assert_eq!(
        client::status(&dirs)
            .unwrap()
            .remote
            .unwrap()
            .route_revision,
        resaved.route_revision
    );
    wait_for("tunnel", || {
        fs::read_to_string(&seen)
            .is_ok_and(|s| s.trim() == format!("tunnel --no-autoupdate run token={credential}"))
    });
    let tunnel_pid = client::status(&dirs)
        .unwrap()
        .remote
        .unwrap()
        .tunnel
        .unwrap()
        .pid
        .unwrap();
    let pause = client::request(
        &dirs,
        &Request::SetRelay { enabled: false },
        Duration::from_secs(10),
    )
    .unwrap();
    let st = pause.status.unwrap();
    assert!(!st.relay_enabled);
    assert_eq!(st.colliesocket.state, "stopped");
    assert!(st.local_provider_enabled && st.remote.is_some());
    assert!(set_local(false).ok);
    assert!(client::status(&dirs).unwrap().remote.is_some());
    assert!(
        client::request(
            &dirs,
            &Request::SetRelay { enabled: true },
            Duration::from_secs(10)
        )
        .unwrap()
        .ok
    );
    fs::write(dirs.colliesocket_dir().join("test-status.json"), r#"{"enrollments":[{"device_id":2,"account_id":"account","mode":"encrypted_v3","selected_event_version":3,"has_control_key":true,"endpoint_origin":"https://EXTERNAL.example:443/","active":true},{"device_id":3,"mode":"legacy_unkeyed","endpoint_origin":"https://push.example.org","active":false}]}"#).unwrap();
    wait_for("both receiver records and endpoint mismatch", || {
        let st = client::status(&dirs).unwrap();
        st.devices_verified
            && st.devices.len() == 2
            && st.devices[0].endpoint_origin.as_deref() == Some("https://external.example")
            && st.phone_provider == pack_core::proto::PhoneProvider::DifferentOrigin
    });
    // Clearing stops both and forgets the Cloudflare token.
    let revision_before_clear = client::status(&dirs)
        .unwrap()
        .remote
        .unwrap()
        .route_revision;
    let r = client::request(&dirs, &Request::ClearRoute, Duration::from_secs(10)).unwrap();
    assert!(r.ok && r.status.unwrap().remote.is_none());
    assert!(unsafe { libc::kill(tunnel_pid as i32, 0) } != 0);
    assert!(!dirs.remote().cloudflare_token().exists());

    // Clearing and recreating the same public URL changes its authoritative identity.
    let recreate = client::request(
        &dirs,
        &Request::SetRoute {
            route: Route::Url {
                url: "https://push.example.org".into(),
            },
            cloudflare_token: None,
            endpoint_policy: EndpointPolicy::SelfHostedOnly,
        },
        Duration::from_secs(10),
    )
    .unwrap();
    assert!(recreate.ok, "{:?}", recreate.error);
    let recreated = recreate.status.unwrap().remote.unwrap();
    assert_eq!(recreated.public_url, "https://push.example.org");
    assert_eq!(recreated.route_revision, revision_before_clear + 2);
    assert!(
        client::request(&dirs, &Request::ClearRoute, Duration::from_secs(10))
            .unwrap()
            .ok
    );

    // Saving a route while clearing the previous one must leave matching live and saved settings.
    for _ in 0..4 {
        assert!(set(Some(&credential)).ok);
        let start = Barrier::new(2);
        thread::scope(|scope| {
            let clear = scope.spawn(|| {
                start.wait();
                client::request(&dirs, &Request::ClearRoute, Duration::from_secs(10))
                    .unwrap()
                    .ok
            });
            start.wait();
            let reply = client::request(
                &dirs,
                &Request::SetRoute {
                    route: Route::Url {
                        url: "https://another.example.org".into(),
                    },
                    cloudflare_token: None,
                    endpoint_policy: EndpointPolicy::AllowExternal,
                },
                Duration::from_secs(10),
            )
            .unwrap();
            assert!(reply.ok, "{:?}", reply.error);
            assert!(clear.join().unwrap());
        });
        assert_eq!(
            client::status(&dirs).unwrap().remote.map(|r| r.route),
            dirs.remote().load().map(|c| c.route),
            "the live route and the route restored after restart must agree"
        );
    }

    // Remove the connector credential to simulate a failed startup; the committed route stays visible and editable.
    assert!(set(Some(&credential)).ok);
    let first_instance = client::status(&dirs)
        .unwrap()
        .remote
        .unwrap()
        .supervisor_instance;
    fs::remove_file(dirs.remote().cloudflare_token()).unwrap();

    // Stop: both sidecars end and the socket goes away; a new supervisor starts with CollieSocket already wanted.
    client::request(&dirs, &Request::Stop, Duration::from_secs(5)).unwrap();
    sup.join().unwrap().unwrap();
    assert!(unsafe { libc::kill(cs_pid as i32, 0) } != 0);
    assert!(client::status(&dirs).is_err());
    let d = dirs.clone();
    let sup2 = thread::spawn(move || supervisor::run(d, bins, Settings::default()));
    wait_for("colliesocket after restart of the supervisor", || {
        client::status(&dirs)
            .map(|s| s.colliesocket.state == "running")
            .unwrap_or(false)
    });
    wait_for("the saved inactive route after startup failure", || {
        client::status(&dirs)
            .map(|s| s.remote.is_some_and(|r| !r.active))
            .unwrap_or(false)
    });
    let inactive = client::status(&dirs).unwrap().remote.unwrap();
    assert_eq!(
        inactive.route,
        Route::Cloudflare {
            hostname: "push.example.org".into()
        }
    );
    assert!(inactive
        .start_error
        .as_deref()
        .is_some_and(|e| e.contains("token")));
    assert_ne!(inactive.supervisor_instance, first_instance);
    let inactive_revision = inactive.route_revision;
    let restarted_instance = inactive.supervisor_instance;
    fs::write(dirs.remote().cloudflare_token(), &credential).unwrap();
    let retry = set(None);
    assert!(retry.ok, "{:?}", retry.error);
    let retried = retry.status.unwrap().remote.unwrap();
    assert!(retried.active);
    assert_eq!(retried.supervisor_instance, restarted_instance);
    assert_eq!(retried.route_revision, inactive_revision + 1);
    let restarted_identity = client::status(&dirs).unwrap().remote.unwrap();
    assert_eq!(restarted_identity.supervisor_instance, restarted_instance);
    client::request(&dirs, &Request::Stop, Duration::from_secs(5)).unwrap();
    sup2.join().unwrap().unwrap();
}

#[test]
fn compose_socket_actions_and_enrollment_cache_invalidation() {
    let tmp = tempfile::tempdir().unwrap();
    let bin = tmp.path().join("bin");
    fs::create_dir(&bin).unwrap();
    let status_calls = tmp.path().join("status.calls");
    script(&bin.join("collie-whistle"), "exec sleep 600");
    script(
        &bin.join("colliesocket"),
        &format!(
            "if [ \"$3:$4\" = enrollment:status ]; then echo x >> {}; echo '{{\"enrollments\":[]}}'; exit 0; fi\nexec sleep 600",
            status_calls.display()
        ),
    );
    let dirs = Dirs::new(tmp.path().join("data"), tmp.path().join("run"));
    let bins = Bins {
        whistle: bin.join("collie-whistle"),
        colliesocket: bin.join("colliesocket"),
        ..Bins::runtime_tools()
    };
    let d = dirs.clone();
    let b = bins.clone();
    let sup = thread::spawn(move || supervisor::run_headless(d, b, Settings::default()));
    wait_for("supervisor socket", || client::status(&dirs).is_ok());

    // Multiple status calls within 30s must not fork colliesocket repeatedly.
    let initial_calls = fs::read_to_string(&status_calls).unwrap().lines().count();
    for _ in 0..5 {
        let st = client::status(&dirs).unwrap();
        assert!(st.devices_verified);
    }
    let cached_calls = fs::read_to_string(&status_calls).unwrap().lines().count();
    assert_eq!(
        cached_calls, initial_calls,
        "verified enrollment status must be cached for 30s"
    );

    // SshPublicKey creates and returns Pack's pure-Rust Ed25519 key over supervisor.sock.
    let key_reply = client::request(&dirs, &Request::SshPublicKey, Duration::from_secs(5)).unwrap();
    assert!(key_reply.ok, "{:?}", key_reply.error);
    let pubkey = key_reply.detail.unwrap()["public_key"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(pubkey.starts_with("ssh-ed25519 "));

    // ProviderCredentials fails cleanly before a route is saved.
    let no_creds =
        client::request(&dirs, &Request::ProviderCredentials, Duration::from_secs(5)).unwrap();
    assert!(!no_creds.ok);

    // Saving a route immediately invalidates the enrollment cache and enables ProviderCredentials + SetEndpointPolicy.
    let set = client::request(
        &dirs,
        &Request::SetRoute {
            route: Route::Url {
                url: "https://push.example.org".into(),
            },
            cloudflare_token: None,
            endpoint_policy: EndpointPolicy::SelfHostedOnly,
        },
        Duration::from_secs(10),
    )
    .unwrap();
    assert!(set.ok, "{:?}", set.error);
    let after_route_calls = fs::read_to_string(&status_calls).unwrap().lines().count();
    assert!(
        after_route_calls > cached_calls,
        "route mutation must invalidate cached enrollment status"
    );

    let creds_reply =
        client::request(&dirs, &Request::ProviderCredentials, Duration::from_secs(5)).unwrap();
    assert!(creds_reply.ok, "{:?}", creds_reply.error);
    let creds: pack_core::proto::ProviderCredentials =
        serde_json::from_value(creds_reply.detail.unwrap()).unwrap();
    assert_eq!(creds.public_url, "https://push.example.org");
    assert_eq!(creds.user, "collie");
    assert_eq!(creds.password.len(), 64);

    // Toggle AllowExternal via SetEndpointPolicy without re-sending the full route.
    let policy_reply = client::request(
        &dirs,
        &Request::SetEndpointPolicy {
            endpoint_policy: EndpointPolicy::AllowExternal,
        },
        Duration::from_secs(10),
    )
    .unwrap();
    assert!(policy_reply.ok, "{:?}", policy_reply.error);
    assert_eq!(
        policy_reply.status.unwrap().remote.unwrap().endpoint_policy,
        EndpointPolicy::AllowExternal
    );

    // ReadLogs returns recent lines for known services and rejects unknown names.
    let logs_reply = client::request(
        &dirs,
        &Request::ReadLogs {
            service: "supervisor".into(),
            max_lines: Some(20),
        },
        Duration::from_secs(5),
    )
    .unwrap();
    assert!(logs_reply.ok, "{:?}", logs_reply.error);
    let tail: pack_core::proto::LogTail =
        serde_json::from_value(logs_reply.detail.unwrap()).unwrap();
    assert_eq!(tail.service, "supervisor");
    assert!(tail.lines.iter().any(|l| l.contains("supervisor started")));
    let bad_logs = client::request(
        &dirs,
        &Request::ReadLogs {
            service: "../secret".into(),
            max_lines: None,
        },
        Duration::from_secs(5),
    )
    .unwrap();
    assert!(!bad_logs.ok);

    client::request(&dirs, &Request::Stop, Duration::from_secs(5)).unwrap();
    sup.join().unwrap().unwrap();
}

#[test]
fn inherited_listener_fds_verify_sidecars_without_proc_net_tcp() {
    let tmp = tempfile::tempdir().unwrap();
    let bin = tmp.path().join("bin");
    fs::create_dir(&bin).unwrap();
    let ready_seen = tmp.path().join("ready.fd");
    let whistle_seen = tmp.path().join("whistle.fd");
    // Tiny python3/sh helper: if python3 is available, accept on the inherited FD and serve /v1/health or /readyz.
    // Even without python3, we still check that READY_LISTEN_FD and WHISTLE_LISTEN_FD were passed open.
    script(
        &bin.join("collie-whistle"),
        &format!(
            "echo \"fd=$WHISTLE_LISTEN_FD\" > {}\nexec python3 -c 'import os, socket; s = socket.fromfd(int(os.environ[\"WHISTLE_LISTEN_FD\"]), socket.AF_INET, socket.SOCK_STREAM)\nwhile True:\n c, _ = s.accept(); c.recv(512); c.sendall(b\"HTTP/1.1 200 OK\\r\\nContent-Length: 16\\r\\nConnection: close\\r\\n\\r\\n{{\\\"healthy\\\":true}}\"); c.close()'",
            whistle_seen.display()
        ),
    );
    script(
        &bin.join("colliesocket"),
        &format!(
            "if [ \"$3:$4\" = enrollment:status ]; then echo '{{\"enrollments\":[{{\"device_id\":2,\"mode\":\"encrypted_v3\",\"active\":true}}]}}'; exit 0; fi\necho \"fd=$READY_LISTEN_FD\" > {}\nexec python3 -c 'import os, socket; s = socket.fromfd(int(os.environ[\"READY_LISTEN_FD\"]), socket.AF_INET, socket.SOCK_STREAM)\nwhile True:\n c, _ = s.accept(); c.recv(512); c.sendall(b\"HTTP/1.1 200 OK\\r\\nContent-Length: 2\\r\\nConnection: close\\r\\n\\r\\nok\"); c.close()'",
            ready_seen.display()
        ),
    );
    let free_port = || {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    };
    let settings = Settings {
        whistle_port: free_port(),
        public_whistle_port: free_port(),
        colliesocket_port: free_port(),
        ready_port: free_port(),
        recovery_port: None,
        inherit_listener_fds: true,
    };
    let dirs = Dirs::new(tmp.path().join("data"), tmp.path().join("run"));
    let bins = Bins {
        whistle: bin.join("collie-whistle"),
        colliesocket: bin.join("colliesocket"),
        ..Bins::runtime_tools()
    };
    let d = dirs.clone();
    let b = bins.clone();
    let sup = thread::spawn(move || supervisor::run_headless(d, b, settings));
    wait_for("supervisor socket", || client::status(&dirs).is_ok());

    wait_for("colliesocket ready via READY_LISTEN_FD", || {
        client::status(&dirs)
            .map(|s| s.colliesocket.responding)
            .unwrap_or(false)
    });
    assert!(fs::read_to_string(&ready_seen).unwrap().starts_with("fd="));

    let set = client::request(
        &dirs,
        &Request::SetRoute {
            route: Route::Url {
                url: "https://push.example.org".into(),
            },
            cloudflare_token: None,
            endpoint_policy: EndpointPolicy::SelfHostedOnly,
        },
        Duration::from_secs(10),
    )
    .unwrap();
    assert!(set.ok, "{:?}", set.error);
    wait_for("public whistle ready via WHISTLE_LISTEN_FD", || {
        client::status(&dirs)
            .ok()
            .and_then(|s| s.remote)
            .is_some_and(|r| r.provider.responding)
    });
    assert!(fs::read_to_string(&whistle_seen)
        .unwrap()
        .starts_with("fd="));

    client::request(&dirs, &Request::Stop, Duration::from_secs(5)).unwrap();
    sup.join().unwrap().unwrap();
}

#[cfg(feature = "headless")]
#[test]
fn headless_daemon_exits_cleanly_on_stdin_eof() {
    use std::process::{Command, Stdio};
    let tmp = tempfile::tempdir().unwrap();
    let bin = tmp.path().join("bin");
    fs::create_dir(&bin).unwrap();
    script(&bin.join("collie-whistle"), "exec sleep 600");
    script(
        &bin.join("colliesocket"),
        "if [ \"$3:$4\" = enrollment:status ]; then echo '{\"enrollments\":[]}'; exit 0; fi\nexec sleep 600",
    );
    let data = tmp.path().join("data");
    let runtime = tmp.path().join("run");
    let dirs = Dirs::new(&data, &runtime);
    let mut child = Command::new(env!("CARGO_BIN_EXE_collie-pack-headless"))
        .args(["daemon", "--exit-on-stdin-eof"])
        .env_remove("HOME")
        .env_remove("XDG_DATA_HOME")
        .env_remove("XDG_RUNTIME_DIR")
        .env("COLLIE_PACK_DATA_DIR", &data)
        .env("COLLIE_PACK_RUNTIME_DIR", &runtime)
        .env("COLLIE_PACK_BIN_WHISTLE", bin.join("collie-whistle"))
        .env("COLLIE_PACK_BIN_MOLLYSOCKET", bin.join("colliesocket"))
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    wait_for("headless daemon socket", || client::status(&dirs).is_ok());
    // Closing stdin simulates Android :host PackHostService being SIGKILL'd.
    drop(child.stdin.take());
    wait_for("headless daemon exit after stdin EOF", || {
        child.try_wait().unwrap().is_some()
    });
    let exit = child.wait().unwrap();
    assert!(exit.success(), "expected clean exit on stdin EOF: {exit:?}");
    assert!(
        !dirs.socket().exists(),
        "supervisor socket must be cleaned up on stdin EOF shutdown"
    );
}
