//! Pack's default pairing transport against a fake `pairing listen-signal` (pinned host interface 1).
//! The fake prints the interface's JSON lines when the test asks it to; no Signal server is used.
use pack_core::{
    client,
    paths::{Bins, Dirs, Settings},
    proto::{PairingIntent, Reply, Request},
    supervisor,
};
use serde_json::{json, Value};
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};

const ACI: &str = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";

fn script(path: &Path, body: &str) {
    fs::write(
        path,
        format!("#!/bin/sh\n[ -n \"$TEST_SCRIPT_PROBE\" ] && exit 0\n{body}\n"),
    )
    .unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    // Wait until no concurrently forked test process still holds the file open for writing.
    for _ in 0..200 {
        match std::process::Command::new(path)
            .env("TEST_SCRIPT_PROBE", "1")
            .status()
        {
            Ok(_) => return,
            Err(e) if e.raw_os_error() == Some(libc::ETXTBSY) => {
                thread::sleep(Duration::from_millis(10))
            }
            Err(e) => panic!("cannot run {}: {e}", path.display()),
        }
    }
    panic!("{} stayed busy", path.display());
}

fn wait_for(what: &str, mut f: impl FnMut() -> bool) {
    let t = Instant::now();
    while t.elapsed() < Duration::from_secs(10) {
        if f() {
            return;
        }
        thread::sleep(Duration::from_millis(50));
    }
    panic!("timed out waiting for {what}");
}

/// The fake CollieSocket. `listen-signal` reads its lines from files and acts on `do-*` trigger files.
fn fake_colliesocket(path: &Path, d: &Path) {
    script(
        path,
        &format!(
            r#"D={d}
case "$3:$4" in
enrollment:status) cat "$D/enrollments" 2>/dev/null || echo '{{"enrollments":[]}}'; exit 0;;
pairing:listen-signal)
  printf '%s\n' "$*" > "$D/listen.args"
  printf '%s' "${{MOLLY_ALLOWED_ENDPOINTS-unset}}" > "$D/listen.env"
  echo $$ > "$D/listen.pid"
  echo active > "$D/state"
  case "$(cat "$D/mode" 2>/dev/null)" in
  fail) cat "$D/fail.line"; exit 1;;
  old) echo "error: unrecognized subcommand 'listen-signal'" >&2; exit 2;;
  esac
  # Keep this session's own cancel results: a later prepare() rewrites the shared files.
  cp "$D/cancelled.line" "$D/cancelled.$$"; cp "$D/stuck.line" "$D/stuck.$$"
  exec 3<&0
  (cat <&3 >/dev/null; : > "$D/stdin-closed.$$") >/dev/null 2>&1 &
  exec 3<&-
  # slow: hold the first offer until the test asks for it (Signal is slow to answer).
  if [ -e "$D/slow" ]; then
    : > "$D/waiting.$$"
    while [ ! -e "$D/do-offer" ]; do
      if [ -e "$D/stdin-closed.$$" ]; then echo cancelled > "$D/state"; cat "$D/cancelled.$$"; exit 1; fi
      sleep 0.05
    done
    rm -f "$D/do-offer"
  fi
  cat "$D/offer1.line"
  while :; do
    if [ -e "$D/stdin-closed.$$" ]; then
      # CollieSocket reports what the cancellation really did.
      if [ -e "$D/cancel-fails" ]; then cat "$D/stuck.$$"; exit 1; fi
      echo cancelled > "$D/state"; cat "$D/cancelled.$$"; exit 1
    fi
    for step in rotate reject reject-other accept late-accept drop crash; do
      if [ -e "$D/do-$step" ]; then
        rm -f "$D/do-$step"
        case $step in
        rotate) cat "$D/offer2.line";;
        reject) cat "$D/rejected.line";;
        accept) echo consumed > "$D/state"; cat "$D/ok.line"; exit 0;;
        drop) cat "$D/unavailable.line"; exit 1;;
        reject-other) cat "$D/rejected-other.line";;
        late-accept) echo consumed > "$D/state"; sleep 1; cat "$D/ok.line"; exit 0;;
        crash) kill -9 $$;;
        esac
      fi
    done
    sleep 0.05
  done;;
pairing:create) printf '%s' "${{MOLLY_ALLOWED_ENDPOINTS-unset}}" > "$D/create.env"; echo active > "$D/state"; cat "$D/create.offer"; exit 0;;
pairing:status) printf '{{"session_id":"%s","state":"%s"}}\n' "$5" "$(cat "$D/state" 2>/dev/null || echo active)"; exit 0;;
pairing:cancel) echo "$5" >> "$D/cancels"
  case "$(cat "$D/state" 2>/dev/null)" in
  consumed) echo '{{"error":"session_consumed"}}' >&2; exit 1;;
  cancelled) echo '{{"error":"invalid_session"}}' >&2; exit 1;;
  esac
  echo cancelled > "$D/state"; printf '{{"session_id":"%s","state":"cancelled"}}\n' "$5"; exit 0;;
pairing:submit) cat > "$D/submitted"; echo consumed > "$D/state"; echo '{{"pairing_version":1,"ciphertext":"receipt"}}'; exit 0;;
esac
exec sleep 600"#,
            d = d.display()
        ),
    );
}

struct Session {
    id: String,
    offer_json: String,
    qr: [String; 2],
}

/// Write the lines the fake prints for one session and return what Pack must show.
fn prepare(d: &Path, id: &str, intent: &str) -> Session {
    prepare_transport(d, id, intent, 2, None)
}

fn prepare_transport(
    d: &Path,
    id: &str,
    intent: &str,
    transport: u64,
    account_tag: Option<&str>,
) -> Session {
    let expires_at = pack_core::pairing::unix_now() + 300;
    let offer_json = json!({
        "pairing_version": 1, "session_id": id, "intent": intent, "expires_at": expires_at,
        "host_label": "Signal proof", "vapid_public_key": "vapid", "server_public_key": "server"
    })
    .to_string();
    let offer_line = |address: &str| {
        let (qr, mut line) = if intent == "pair_bridge" {
            (
                format!("{{\"collie_pairing_transport\":{transport},\"signal_provisioning_uuid\":\"{address}\",\"offer\":{offer_json}}}"),
                json!({"signal_provisioning_uuid": address}),
            )
        } else if let Some(tag) = account_tag {
            (
                format!("{{\"collie_pairing_transport\":{transport},\"bridge_device_id\":2,\"signal_bridge_submit\":true,\"account_tag\":\"{tag}\",\"offer\":{offer_json}}}"),
                json!({"bridge_device_id": 2, "account_tag": tag}),
            )
        } else {
            (
                format!("{{\"collie_pairing_transport\":{transport},\"bridge_device_id\":2,\"signal_bridge_submit\":true,\"offer\":{offer_json}}}"),
                json!({"bridge_device_id": 2}),
            )
        };
        for (key, value) in [
            ("event", json!("offer")),
            ("intent", json!(intent)),
            ("session_id", json!(id)),
            ("expires_at", json!(expires_at)),
            ("offer_json", json!(offer_json)),
            ("qr_payload", json!(qr)),
            ("future_member", json!("ignored")),
        ] {
            line[key] = value;
        }
        (qr, line.to_string())
    };
    let (qr1, line1) = offer_line("q-_9Zz0aB1cD2eF3gH4iJw==");
    let (qr2, line2) = offer_line("Zz0aB1cD2eF3gH4iJwq-_9==");
    let write = |name: &str, line: String| fs::write(d.join(name), line + "\n").unwrap();
    write(
        "offer1.line",
        format!("{{\"event\":\"future_event\",\"session_id\":\"{id}\"}}\n{line1}"),
    );
    write("offer2.line", line2);
    write(
        "rejected.line",
        json!({"event":"rejected","session_id":id,"error":"invalid_endpoint"}).to_string(),
    );
    write(
        "ok.line",
        json!({"event":"result","ok":true,"session_id":id,"intent":intent,"state":"consumed"})
            .to_string(),
    );
    write(
        "unavailable.line",
        json!({"event":"result","ok":false,"session_id":id,"error":"signal_unavailable"})
            .to_string(),
    );
    write(
        "cancelled.line",
        json!({"event":"result","ok":false,"session_id":id,"error":"cancelled"}).to_string(),
    );
    write(
        "stuck.line",
        json!({"event":"result","ok":false,"session_id":id,"error":"state_unavailable"})
            .to_string(),
    );
    write(
        "rejected-other.line",
        json!({"event":"rejected","session_id":id,"error":"invalid_session"}).to_string(),
    );
    fs::write(d.join("create.offer"), format!("{offer_json}\n")).unwrap();
    Session {
        id: id.into(),
        offer_json,
        qr: [qr1, qr2],
    }
}

fn request(dirs: &Dirs, command: Request) -> Reply {
    client::request(dirs, &command, Duration::from_secs(40)).unwrap()
}

fn create(dirs: &Dirs, intent: PairingIntent) -> Value {
    let reply = create_as(dirs, intent, None);
    assert!(reply.ok, "Pack rejected pairing_create: {:?}", reply.error);
    reply.detail.unwrap()
}

/// pairing_create with the client's request ID, returning the raw reply.
fn create_as(dirs: &Dirs, intent: PairingIntent, request_id: Option<&str>) -> Reply {
    request(
        dirs,
        Request::PairingCreate {
            host_label: "Signal proof".into(),
            ttl_seconds: 300,
            intent,
            account_id: None,
            listen: None,
            submit_url: None,
            request_id: request_id.map(str::to_owned),
        },
    )
}

fn cancel_create(dirs: &Dirs, request_id: &str) -> Value {
    let reply = request(
        dirs,
        Request::PairingCancelCreate {
            request_id: request_id.into(),
        },
    );
    assert!(reply.ok, "{:?}", reply.error);
    reply.detail.unwrap()
}

fn status(dirs: &Dirs, id: &str) -> Value {
    let reply = request(
        dirs,
        Request::PairingStatus {
            session_id: id.into(),
        },
    );
    assert!(reply.ok, "{:?}", reply.error);
    reply.detail.unwrap()
}

/// The running listener's /proc entry and the file its fake writes when its stdin closes.
fn listener(d: &Path) -> (PathBuf, PathBuf) {
    let pid = fs::read_to_string(d.join("listen.pid")).unwrap();
    let pid = pid.trim();
    (
        PathBuf::from(format!("/proc/{pid}")),
        d.join(format!("stdin-closed.{pid}")),
    )
}

fn trigger(d: &Path, step: &str) {
    fs::write(d.join(format!("do-{step}")), b"").unwrap();
}

#[test]
fn signal_pairing_is_the_default_and_never_outlives_its_session() {
    let tmp = tempfile::tempdir().unwrap();
    let d = tmp.path().join("fake");
    let bin = tmp.path().join("bin");
    fs::create_dir_all(&d).unwrap();
    fs::create_dir_all(&bin).unwrap();
    script(&bin.join("collie-whistle"), "exec sleep 600");
    fake_colliesocket(&bin.join("colliesocket"), &d);
    let dirs = Dirs::new(tmp.path().join("data"), tmp.path().join("run"));
    fs::create_dir_all(&dirs.data).unwrap();
    // Keep the relay service stopped: the fake listener stands in for CollieSocket.
    fs::write(dirs.relay_paused(), b"").unwrap();
    let bins = Bins {
        whistle: bin.join("collie-whistle"),
        colliesocket: bin.join("colliesocket"),
        ..Bins::runtime_tools()
    };
    let daemon_dirs = dirs.clone();
    let daemon =
        thread::spawn(move || supervisor::run_headless(daemon_dirs, bins, Settings::default()));
    wait_for("supervisor socket", || client::status(&dirs).is_ok());

    // 1. pair_bridge uses listen-signal, shows its exact QR and opens no local listener.
    let first = prepare(&d, "11111111-1111-4111-8111-111111111111", "pair_bridge");
    let detail = create(&dirs, PairingIntent::PairBridge);
    assert_eq!(detail["transport"], "signal");
    assert_eq!(
        detail["payload_json"], first.qr[0],
        "QR must be qr_payload byte for byte"
    );
    assert_eq!(detail["offer_json"], first.offer_json);
    assert_eq!(detail["offer"]["session_id"], first.id);
    assert_eq!(detail["signal"]["offer_seq"], 1);
    assert!(detail.get("signal_error").is_none());
    assert!(!detail["payload_json"]
        .as_str()
        .unwrap()
        .contains("submit_url"));
    let args = fs::read_to_string(d.join("listen.args")).unwrap();
    assert!(
        args.contains("pairing listen-signal --host-label Signal proof --ttl-seconds 300 --cancel-on-stdin-close"),
        "{args}"
    );
    assert!(
        !args.contains("--intent"),
        "pair_bridge is the default intent: {args}"
    );
    assert_eq!(
        fs::read_to_string(d.join("listen.env")).unwrap(),
        "unset",
        "the listener submits too, so Pack must not widen the endpoint policy"
    );

    // 2. Signal rotates the address: the next status carries the new QR.
    trigger(&d, "rotate");
    wait_for("rotated QR", || {
        status(&dirs, &first.id)["signal"]["offer_seq"] == 2
    });
    let st = status(&dirs, &first.id);
    assert_eq!(st["signal"]["payload_json"], first.qr[1]);
    assert_eq!(st["state"], "active");

    // 3. A rejected request is reported and the session stays open.
    trigger(&d, "reject");
    wait_for("rejection", || {
        status(&dirs, &first.id)["signal"]["rejected_seq"] == 1
    });
    let st = status(&dirs, &first.id);
    assert_eq!(st["signal"]["rejected"], "invalid_endpoint");
    assert_eq!(st["state"], "active");
    assert!(st["signal"]["error"].is_null());
    // A request for another session (an older QR) is only a rejection: this session stays open.
    trigger(&d, "reject-other");
    wait_for("invalid_session rejection", || {
        status(&dirs, &first.id)["signal"]["rejected_seq"] == 2
    });
    let st = status(&dirs, &first.id);
    assert_eq!(st["signal"]["rejected"], "invalid_session");
    assert_eq!(st["state"], "active");
    assert!(st["signal"]["error"].is_null() && st["signal"]["finished"] == false);
    assert_eq!(
        st["signal"]["payload_json"], first.qr[1],
        "the current QR stays shown"
    );
    assert!(listener(&d).0.exists(), "the listener keeps waiting");

    // 4. An accepted request records the enrollment, and the listener exits.
    fs::write(
        d.join("enrollments"),
        json!({"enrollments":[{"account_id":ACI,"device_id":2,"mode":"encrypted_v3","active":true,
            "endpoint_origin":"https://push.example.test"}]})
        .to_string(),
    )
    .unwrap();
    let (proc, _) = listener(&d);
    trigger(&d, "accept");
    wait_for("finished Signal result", || {
        status(&dirs, &first.id)["signal"]["finished"] == true
    });
    let st = status(&dirs, &first.id);
    assert_eq!(st["state"], "consumed");
    assert_eq!(st["enrollment"]["mode"], "encrypted_v3");
    assert_eq!(
        st["enrollment"]["endpoint_origin"],
        "https://push.example.test"
    );
    assert!(
        st["signal"]["payload_json"].is_null(),
        "a used QR must not stay in Pack's memory"
    );
    assert!(
        dirs.enrolled_flag().exists(),
        "Signal pairing must mark Pack enrolled"
    );
    wait_for("accepted listener exit", || !proc.exists());

    // 5. Cancelling closes the listener's stdin, which cancels the session.
    let cancelled = prepare(&d, "22222222-2222-4222-8222-222222222222", "pair_bridge");
    create(&dirs, PairingIntent::PairBridge);
    let (proc, closed) = listener(&d);
    let reply = request(
        &dirs,
        Request::PairingCancel {
            session_id: cancelled.id.clone(),
        },
    );
    assert!(reply.ok, "{:?}", reply.error);
    wait_for("cancelled listener exit", || !proc.exists());
    assert!(closed.exists(), "cancel must close the listener's stdin");

    // 6. A new QR replaces the previous listener.
    let replaced = prepare(&d, "33333333-3333-4333-8333-333333333333", "pair_bridge");
    create(&dirs, PairingIntent::PairBridge);
    let (proc, closed) = listener(&d);
    prepare(&d, "44444444-4444-4444-8444-444444444444", "pair_bridge");
    create(&dirs, PairingIntent::PairBridge);
    wait_for("replaced listener exit", || !proc.exists());
    assert!(
        closed.exists(),
        "a replaced listener must see its stdin close"
    );
    assert!(fs::read_to_string(d.join("cancels"))
        .unwrap()
        .contains(&replaced.id));

    // 7. Signal stops after the offer: the session stays usable with an offline QR and Paste.
    let dropped = prepare(&d, "55555555-5555-4555-8555-555555555555", "pair_bridge");
    let detail = create(&dirs, PairingIntent::PairBridge);
    assert_eq!(detail["payload_json"], dropped.qr[0]);
    trigger(&d, "drop");
    wait_for("Signal failure", || {
        status(&dirs, &dropped.id)["signal"]["finished"] == true
    });
    let st = status(&dirs, &dropped.id);
    assert_eq!(st["state"], "active");
    assert_eq!(st["signal"]["error"], "signal_unavailable");
    assert_eq!(st["signal"]["offer_seq"], 2);
    assert_eq!(st["signal"]["payload_json"], dropped.offer_json);
    let pasted = format!(
        "{{\"session_id\":\"{}\",\"ciphertext\":\"sealed\"}}",
        dropped.id
    );
    let reply = request(
        &dirs,
        Request::PairingSubmit {
            request_base64: pack_core::pairing::encode_request(pasted.as_bytes()),
        },
    );
    assert!(reply.ok, "Paste must still work: {:?}", reply.error);
    assert_eq!(fs::read_to_string(d.join("submitted")).unwrap(), pasted);

    // 8. A listener that dies without a result is treated as state_unavailable and its session cancelled.
    let crashed = prepare(&d, "66666666-6666-4666-8666-666666666666", "pair_bridge");
    create(&dirs, PairingIntent::PairBridge);
    trigger(&d, "crash");
    wait_for("crash handling", || {
        status(&dirs, &crashed.id)["signal"]["finished"] == true
    });
    assert_eq!(
        status(&dirs, &crashed.id)["signal"]["error"],
        "state_unavailable"
    );
    assert!(fs::read_to_string(d.join("cancels"))
        .unwrap()
        .contains(&crashed.id));

    // 9. Signal unreachable before any offer: fall back to an offline QR with Paste.
    let offline = prepare(&d, "77777777-7777-4777-8777-777777777777", "pair_bridge");
    fs::write(d.join("mode"), "fail").unwrap();
    fs::write(
        d.join("fail.line"),
        "{\"event\":\"result\",\"ok\":false,\"error\":\"signal_unavailable\"}\n",
    )
    .unwrap();
    let detail = create(&dirs, PairingIntent::PairBridge);
    assert_eq!(detail["transport"], "offline");
    assert_eq!(detail["signal_error"], "signal_unavailable");
    assert_eq!(detail["payload_json"], offline.offer_json);
    assert_eq!(fs::read_to_string(d.join("create.env")).unwrap(), "[\"*\"]");

    // 10. A sidecar without listen-signal (exit 2, no result) falls back the same way.
    fs::write(d.join("mode"), "old").unwrap();
    let detail = create(&dirs, PairingIntent::PairBridge);
    assert_eq!(detail["transport"], "offline");
    assert_eq!(detail["signal_error"], "signal_unavailable");

    // 11. A create error that Paste cannot fix is returned as its fixed code.
    fs::write(d.join("mode"), "fail").unwrap();
    fs::write(
        d.join("fail.line"),
        "{\"event\":\"result\",\"ok\":false,\"error\":\"capacity_exceeded\"}\n",
    )
    .unwrap();
    let reply = request(
        &dirs,
        Request::PairingCreate {
            host_label: "Signal proof".into(),
            ttl_seconds: 300,
            intent: PairingIntent::PairBridge,
            account_id: None,
            listen: None,
            submit_url: None,
            request_id: None,
        },
    );
    assert!(!reply.ok);
    assert_eq!(reply.error.as_deref(), Some("capacity_exceeded"));

    // 12. add_receiver targets the account's bridge and shows its bridge_device_id QR.
    fs::remove_file(d.join("mode")).unwrap();
    let linked = prepare(&d, "88888888-8888-4888-8888-888888888888", "add_receiver");
    let detail = create(&dirs, PairingIntent::AddReceiver);
    assert_eq!(detail["transport"], "signal");
    assert_eq!(detail["payload_json"], linked.qr[0]);
    assert_eq!(detail["bridge_device_id"], 2);
    let args = fs::read_to_string(d.join("listen.args")).unwrap();
    assert!(
        args.contains(&format!("--intent add_receiver --account-id {ACI}")),
        "{args}"
    );
    trigger(&d, "accept");
    wait_for("linked device result", || {
        status(&dirs, &linked.id)["signal"]["finished"] == true
    });
    assert_eq!(status(&dirs, &linked.id)["state"], "consumed");

    // 12b. Transport 3 add_receiver carries account_tag verbatim in payload_json.
    let linked_v3 = prepare_transport(
        &d,
        "88888888-8888-4888-8888-888888888889",
        "add_receiver",
        3,
        Some("AAECAwQFBgcICQoLDA0ODw"),
    );
    let detail = create(&dirs, PairingIntent::AddReceiver);
    assert_eq!(detail["transport"], "signal");
    assert_eq!(detail["payload_json"], linked_v3.qr[0]);
    assert_eq!(detail["bridge_device_id"], 2);
    trigger(&d, "accept");
    wait_for("transport 3 linked device result", || {
        status(&dirs, &linked_v3.id)["signal"]["finished"] == true
    });
    assert_eq!(status(&dirs, &linked_v3.id)["state"], "consumed");

    // 13. bridge_unavailable falls back to an offline linked-device QR, so Paste still works.
    let bridge = prepare(&d, "99999999-9999-4999-8999-999999999999", "add_receiver");
    fs::write(d.join("mode"), "fail").unwrap();
    fs::write(
        d.join("fail.line"),
        "{\"event\":\"result\",\"ok\":false,\"error\":\"bridge_unavailable\"}\n",
    )
    .unwrap();
    let detail = create(&dirs, PairingIntent::AddReceiver);
    assert_eq!(detail["signal_error"], "bridge_unavailable");
    assert_eq!(
        detail["payload_json"],
        format!(
            "{{\"collie_pairing_transport\":1,\"bridge_device_id\":2,\"offer\":{}}}",
            bridge.offer_json
        )
    );

    // 14. A cancel that loses the race to a Signal import reports the pairing, not an error.
    fs::remove_file(d.join("mode")).unwrap();
    fs::remove_file(d.join("enrollments")).unwrap();
    let late = prepare(&d, "bbbbbbbb-0000-4000-8000-000000000000", "pair_bridge");
    create(&dirs, PairingIntent::PairBridge);
    fs::write(
        d.join("enrollments"),
        json!({"enrollments":[{"account_id":ACI,"device_id":3,"mode":"encrypted_v3","active":true,
            "endpoint_origin":"https://late.example.test"}]})
        .to_string(),
    )
    .unwrap();
    trigger(&d, "late-accept");
    wait_for("import before cancel", || {
        fs::read_to_string(d.join("state")).is_ok_and(|state| state.trim() == "consumed")
    });
    let reply = request(
        &dirs,
        Request::PairingCancel {
            session_id: late.id.clone(),
        },
    );
    assert!(reply.ok, "{:?}", reply.error);
    let detail = reply.detail.unwrap();
    assert_eq!(detail["state"], "consumed");
    assert_eq!(
        detail["enrollment"]["endpoint_origin"],
        "https://late.example.test"
    );

    // 15. A cancellation CollieSocket could not store (state_unavailable) is retried with pairing cancel.
    let stuck = prepare(&d, "cccccccc-0000-4000-8000-000000000000", "pair_bridge");
    create(&dirs, PairingIntent::PairBridge);
    fs::write(d.join("cancel-fails"), b"").unwrap();
    // Cancelling closes the listener's stdin; it answers state_unavailable for its session.
    let reply = request(
        &dirs,
        Request::PairingCancel {
            session_id: stuck.id.clone(),
        },
    );
    assert!(reply.ok, "{:?}", reply.error);
    wait_for("second pairing cancel", || {
        fs::read_to_string(d.join("cancels"))
            .unwrap()
            .lines()
            .filter(|id| *id == stuck.id)
            .count()
            == 2
    });
    fs::remove_file(d.join("cancel-fails")).unwrap();

    // 16. A window closed while its create still waits for Signal's first offer: cancelling by the
    // create's request ID stops the listener and cancels its session at once.
    prepare(&d, "eeeeeeee-0000-4000-8000-000000000000", "pair_bridge");
    fs::write(d.join("slow"), b"").unwrap();
    fs::remove_file(d.join("listen.pid")).unwrap();
    let creating = {
        let dirs = dirs.clone();
        thread::spawn(move || {
            let started = Instant::now();
            let reply = create_as(&dirs, PairingIntent::PairBridge, Some("create-a"));
            (reply, started.elapsed())
        })
    };
    wait_for("listener holding its first offer", || {
        fs::read_to_string(d.join("listen.pid"))
            .is_ok_and(|pid| d.join(format!("waiting.{}", pid.trim())).exists())
    });
    let (proc, closed) = listener(&d);
    assert_eq!(cancel_create(&dirs, "create-a")["state"], "not_active");
    let (reply, took) = creating.join().unwrap();
    assert!(!reply.ok);
    assert_eq!(reply.error.as_deref(), Some("pairing_cancelled"));
    assert!(
        took < Duration::from_secs(10),
        "the create must stop without waiting for the offer timeout: {took:?}"
    );
    wait_for("cancelled create's listener exit", || !proc.exists());
    assert!(closed.exists(), "the listener must see its stdin close");
    assert_eq!(
        fs::read_to_string(d.join("state")).unwrap().trim(),
        "cancelled"
    );
    fs::remove_file(d.join("slow")).unwrap();

    // A late cancel for that create leaves a newer QR from another window alone.
    let newer = prepare(&d, "ffffffff-0000-4000-8000-000000000000", "pair_bridge");
    let reply = create_as(&dirs, PairingIntent::PairBridge, Some("create-b"));
    assert!(reply.ok, "{:?}", reply.error);
    let (proc, closed) = listener(&d);
    assert_eq!(cancel_create(&dirs, "create-a")["state"], "not_active");
    // A cancel that reaches Pack before its create stops that create, not the shown QR.
    assert_eq!(cancel_create(&dirs, "create-c")["state"], "not_active");
    let reply = create_as(&dirs, PairingIntent::PairBridge, Some("create-c"));
    assert_eq!(reply.error.as_deref(), Some("pairing_cancelled"));
    let reply = create_as(&dirs, PairingIntent::PairBridge, Some("bad id"));
    assert_eq!(reply.error.as_deref(), Some("invalid pairing request ID"));
    assert!(
        proc.exists() && !closed.exists(),
        "the newer listener keeps running"
    );
    assert_eq!(status(&dirs, &newer.id)["state"], "active");

    // A create that finished before the cancel arrived: its session is cancelled like any other.
    assert_eq!(cancel_create(&dirs, "create-b")["state"], "cancelled");
    wait_for("finished create's listener exit", || !proc.exists());
    assert!(closed.exists());

    // 17. Stopping the supervisor cancels an open Signal session before it exits.
    prepare(&d, "dddddddd-0000-4000-8000-000000000000", "pair_bridge");
    create(&dirs, PairingIntent::PairBridge);
    let (proc, closed) = listener(&d);
    let reply = request(&dirs, Request::Stop);
    assert!(reply.ok);
    daemon.join().unwrap().unwrap();
    assert!(
        !proc.exists(),
        "the listener must not outlive the supervisor"
    );
    assert!(closed.exists());
}
