//! Drive the real temporary listener. The pinned contract's Python tooling acts as the phone.
use pack_core::{
    client,
    paths::{Bins, Dirs, Settings},
    proto::{PairingIntent, Reply, Request},
    supervisor,
};
use serde_json::Value;
use std::{
    env, fs,
    io::{BufRead, BufReader, Read, Write},
    net::{SocketAddr, TcpStream},
    panic::{catch_unwind, resume_unwind},
    path::Path,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

fn request(dirs: &Dirs, command: Request) -> Reply {
    let reply = client::request(dirs, &command, Duration::from_secs(15)).unwrap();
    assert!(reply.ok, "Pack rejected command: {:?}", reply.error);
    reply
}

fn new_pairing(dirs: &Dirs, ttl_seconds: u16) -> (String, Value, SocketAddr) {
    let reply = request(
        dirs,
        Request::PairingCreate {
            host_label: "Rust pairing proof".into(),
            ttl_seconds,
            intent: PairingIntent::PairBridge,
            account_id: None,
            listen: Some("127.0.0.1:0".into()),
            submit_url: None,
            request_id: None,
        },
    );
    let detail = reply.detail.unwrap();
    let qr: Value = serde_json::from_str(detail["payload_json"].as_str().unwrap()).unwrap();
    assert_eq!(qr["collie_pairing_transport"], 1);
    assert_eq!(qr["offer"], detail["offer"]);
    let url = url::Url::parse(qr["submit_url"].as_str().unwrap()).unwrap();
    assert_eq!(url.path(), "/pairing/v1/submit");
    let addr = SocketAddr::from(([127, 0, 0, 1], url.port().unwrap()));
    let id = qr["offer"]["session_id"].as_str().unwrap().to_owned();
    (id, qr["offer"].clone(), addr)
}

fn post(addr: SocketAddr, body: &[u8], declared_length: usize) -> (u16, String) {
    let mut stream = TcpStream::connect_timeout(&addr, Duration::from_secs(2)).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(12)))
        .unwrap();
    write!(
        stream,
        "POST /pairing/v1/submit HTTP/1.1\r\nHost: {addr}\r\nContent-Type: application/json\r\nContent-Length: {declared_length}\r\n\r\n"
    )
    .unwrap();
    stream.write_all(body).unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).unwrap();
    let (head, body) = response.split_once("\r\n\r\n").unwrap();
    assert!(head.contains("\r\nContent-Type: application/json\r\n"));
    let code = head.split_whitespace().nth(1).unwrap().parse().unwrap();
    (code, body.into())
}

fn assert_closed(addr: SocketAddr) {
    let deadline = Instant::now() + Duration::from_secs(4);
    loop {
        match TcpStream::connect_timeout(&addr, Duration::from_millis(250)) {
            Err(error) if error.kind() == std::io::ErrorKind::ConnectionRefused => return,
            _ if Instant::now() >= deadline => panic!("pairing listener still reachable"),
            _ => thread::sleep(Duration::from_millis(30)),
        }
    }
}

#[test]
#[ignore = "requires the pinned CollieSocket binary and pairing conformance Python environment"]
fn pinned_socket_http_pairing_returns_authenticated_receipt_and_closes() {
    let socket =
        env::var_os("COLLIESOCKET_BIN").expect("set COLLIESOCKET_BIN to the pinned binary");
    let source =
        env::var_os("COLLIESOCKET_SOURCE").expect("set COLLIESOCKET_SOURCE to the pinned checkout");
    let python = env::var_os("PACK_PAIRING_PYTHON")
        .expect("set PACK_PAIRING_PYTHON to the conformance interpreter");
    let scratch = env::var_os("PACK_TEST_SCRATCH").expect("set PACK_TEST_SCRATCH");
    let tmp = tempfile::tempdir_in(scratch).unwrap();
    let dirs = Dirs::new(tmp.path().join("data"), tmp.path().join("run"));
    fs::create_dir_all(&dirs.data).unwrap();
    fs::write(dirs.relay_paused(), b"").unwrap();

    let daemon_dirs = dirs.clone();
    let daemon = thread::spawn(move || {
        supervisor::run_headless(
            daemon_dirs,
            Bins {
                colliesocket: socket.into(),
                ..Bins::runtime_tools()
            },
            Settings::default(),
        )
    });
    let start = Instant::now();
    while client::status(&dirs).is_err() {
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "Pack did not start"
        );
        thread::sleep(Duration::from_millis(30));
    }
    let result = catch_unwind(|| {
        let (cancelled, _, addr) = new_pairing(&dirs, 60);
        let mut slow = TcpStream::connect(addr).unwrap();
        slow.write_all(b"POST /pairing/v1/submit HTTP/1.1\r\n")
            .unwrap();
        request(
            &dirs,
            Request::PairingCancel {
                session_id: cancelled,
            },
        );
        assert_closed(addr);

        let (_, _, addr) = new_pairing(&dirs, 1);
        assert_closed(addr);

        let (id, offer, addr) = new_pairing(&dirs, 60);
        let wrong = br#"{"session_id":"00000000-0000-4000-8000-000000000000"}"#;
        assert_eq!(
            post(addr, wrong, wrong.len()),
            (400, r#"{"error":"invalid_session"}"#.into())
        );
        assert_eq!(
            post(addr, b"", 11265),
            (413, r#"{"error":"input_too_large"}"#.into())
        );

        let desktop = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let mut phone = Command::new(python)
            .args([
                "-u",
                "-c",
                r#"
import json, runpy, sys
from pathlib import Path
tools = runpy.run_path(sys.argv[1])
contract = tools["load_contract"](Path(sys.argv[2]))
offer = json.loads(sys.stdin.readline())
fixture = json.loads(Path(sys.argv[3]).read_text())
fixture["subscription"]["endpoint"] = "https://1.1.1.1/topic"
key, request, wire = tools["seal"](contract, offer, fixture)
sys.stdout.buffer.write(wire + b"\n")
receipt = contract.open_receipt(offer, request, json.loads(sys.stdin.readline()), key)
assert receipt["status"] == "accepted" and receipt["selected_event_version"] == 3
"#,
            ])
            .arg(desktop.join("test/pairing-sidecar-proof.py"))
            .arg(source)
            .arg(desktop.join("test/fixtures/enrollment-keyed-v3.json"))
            .env("PYTHONDONTWRITEBYTECODE", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut phone_input = phone.stdin.take().unwrap();
        writeln!(phone_input, "{offer}").unwrap();
        let mut sealed = Vec::new();
        BufReader::new(phone.stdout.take().unwrap())
            .read_until(b'\n', &mut sealed)
            .unwrap();
        assert_eq!(sealed.pop(), Some(b'\n'));
        let (code, receipt) = post(addr, &sealed, sealed.len());
        assert_eq!(code, 200);
        writeln!(phone_input, "{receipt}").unwrap();
        drop(phone_input);
        assert!(
            phone.wait().unwrap().success(),
            "phone rejected the receipt"
        );

        assert_closed(addr);
        let status = request(&dirs, Request::PairingStatus { session_id: id })
            .detail
            .unwrap();
        assert_eq!(status["state"], "consumed");
        assert_eq!(status["enrollment"]["mode"], "encrypted_v3");
        assert_eq!(status["enrollment"]["endpoint_origin"], "https://1.1.1.1");
    });
    let _ = client::request(&dirs, &Request::Stop, Duration::from_secs(5));
    daemon.join().unwrap().unwrap();
    if let Err(panic) = result {
        resume_unwind(panic);
    }
}
