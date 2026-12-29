use base64::{engine::general_purpose::STANDARD as BASE64, Engine};
use pack_core::{
    client, compact_offer,
    enrollment::{self, ImportOutcome},
    pairing,
    paths::{Bins, Dirs, Settings},
    phone_link::PhoneLink,
    proto::{PairingIntent, PhoneProvider, Reply, Request, Status},
    recovery::{self, DeliveryMode, RecoveryCommandParams, Zeroizing},
    remote::{Check, EndpointPolicy, Route},
    remote_erase, supervisor,
    terminal_qr::{self, Terminal},
};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    fs,
    io::{Read, Write},
    net::{Shutdown, SocketAddr, TcpListener, TcpStream},
    os::unix::fs::PermissionsExt,
    os::unix::process::CommandExt,
    path::Path,
    process::{Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc, Mutex,
    },
    thread,
    time::{Duration, Instant},
};

#[path = "headless/controls.rs"]
mod controls;

static PAIRING_INTERRUPTED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);
extern "C" fn pairing_interrupt(_: libc::c_int) {
    PAIRING_INTERRUPTED.store(true, std::sync::atomic::Ordering::SeqCst);
}

const HELP: &str = "Collie Pack headless\n\
Usage:\n\
  collie-pack-headless daemon [--exit-on-stdin-eof]\n\
  collie-pack-headless healthcheck\n\
  collie-pack-headless status [--json]\n\
  collie-pack-headless logs-path [--json]\n\
  collie-pack-headless logs <name> [--lines <count>]\n\
  collie-pack-headless link-qr\n\
  collie-pack-headless devices [--json]\n\
  collie-pack-headless devices revoke [--account-id <uuid>] --receiver-id <uuid>\n\
  collie-pack-headless enroll <file>\n\
  collie-pack-headless pair start [--intent pair-bridge|add-receiver] [--account-id <uuid>] [--host-label <label>] [--ttl <seconds>] [--listen <addr:port>] [--submit-url <url>] [--json]\n\
  collie-pack-headless pair status <session_id>\n\
  collie-pack-headless pair submit [--file <path> | --stdin]\n\
  collie-pack-headless pair cancel <session_id>\n\
  collie-pack-headless relay pause|resume\n\
  collie-pack-headless local-server on|off\n\
  collie-pack-headless molly [status | on [--origin https://<host>] | off]\n\
  collie-pack-headless molly connect [--origin https://<host>] [--replace] [--stdin]\n\
  collie-pack-headless route show|clear|check\n\
  collie-pack-headless route login|ssh-key\n\
  collie-pack-headless route set tuns --user <name> [--name <tunnel>] [--allow-external]\n\
  collie-pack-headless route set cloudflare --hostname <host> [--token-stdin] [--allow-external]\n\
  collie-pack-headless route set funnel --hostname <host> [--allow-external]\n\
  collie-pack-headless route set url --url https://<host> [--allow-external]\n\
  collie-pack-headless phones [list | code | paste --stdin]\n\
  collie-pack-headless phones approve --phone <id> --code <shown-on-phone>\n\
  collie-pack-headless phones lock --phone <id> [--passphrase-stdin]\n\
  collie-pack-headless phones erase --phone <id> --confirm <phone-name> [--passphrase-stdin]\n\
  collie-pack-headless phones cancel --command <id>\n\
  collie-pack-headless phones remove --phone <id>\n\
  collie-pack-headless recovery configure (https://<host> <loopback-port> | off)\n\
  collie-pack-headless recovery keygen [--replace] [--passphrase-stdin] [--json]\n\
  collie-pack-headless recovery fingerprint [--json]\n\
  collie-pack-headless recovery enroll-receipt --device-fingerprint <shown-on-phone> (--receipt-file <path> | --stdin) [--json]\n\
  collie-pack-headless recovery reachability --account-id <id> --receiver-id <id> [--origin https://<host>] [--json]\n\
  collie-pack-headless recovery lock [--account-id <uuid>] [--receiver-id <uuid>] --product <id> --installation-id <uuid> --generation <n> [--delivery-mode bounded_ttl] [--ttl <seconds>] [--passphrase-stdin] [--json]\n\
  collie-pack-headless recovery erase [--account-id <uuid>] [--receiver-id <uuid>] --product <id> --installation-id <uuid> --generation <n> --confirm <label-or-installation-id> [--delivery-mode bounded_ttl|until_reconnect] [--ttl <seconds>] [--passphrase-stdin] [--json]\n\
  collie-pack-headless recovery status --command-id <uuid> [--json]\n\
  collie-pack-headless recovery cancel --command-id <uuid> [--json]\n\
  collie-pack-headless web [--listen <loopback-addr:port>] (default 127.0.0.1:18090)\n";

fn main() {
    if let Err(error) = run(std::env::args().skip(1).collect()) {
        // Not eprintln!, which panics once the terminal has hung up.
        let _ = writeln!(std::io::stderr(), "collie-pack-headless: {error}");
        std::process::exit(1);
    }
}

fn run(args: Vec<String>) -> Result<(), String> {
    if args.is_empty()
        || args
            .first()
            .is_some_and(|c| matches!(c.as_str(), "--help" | "-h" | "help"))
    {
        print!("{HELP}");
        return Ok(());
    }
    let dirs = Dirs::from_env_headless()?;
    run_with_dirs(args, &dirs)
}

fn run_with_dirs(args: Vec<String>, dirs: &Dirs) -> Result<(), String> {
    let Some(command) = args.first().map(String::as_str) else {
        print!("{HELP}");
        return Ok(());
    };
    if matches!(command, "--help" | "-h" | "help") {
        print!("{HELP}");
        return Ok(());
    }
    match command {
        "daemon" => daemon_command(dirs, &args[1..]),
        "healthcheck" => healthcheck_command(dirs, &args[1..]),
        "status" => {
            let status = status(dirs)?;
            if args.iter().any(|a| a == "--json") {
                println!("{}", status_json(&status)?);
            } else {
                print_status(&status);
            }
            Ok(())
        }
        "logs-path" => logs_path(dirs, args.iter().any(|a| a == "--json")),
        "logs" => controls::logs(dirs, &args[1..]),
        "molly" => controls::molly(dirs, &args[1..]),
        "relay" => controls::relay(dirs, &args[1..]),
        "local-server" => controls::local_server(dirs, &args[1..]),
        "devices" if args.get(1).is_some_and(|arg| arg == "revoke") => {
            revoke_device(dirs, &args[2..])
        }
        "devices" => {
            let status = status(dirs)?;
            if args.iter().any(|a| a == "--json") {
                println!("{}", devices_json(&status)?);
            } else {
                print_devices(&status);
            }
            Ok(())
        }
        "link-qr" => {
            ensure_supervisor(dirs)?;
            let reply = client::request(dirs, &Request::PhoneLink, Duration::from_secs(8))?;
            let link: PhoneLink = reply_detail(reply)?;
            println!("{}\n", link.link);
            print!("{}", qr_picture(&[&link.link], "the link above"));
            Ok(())
        }
        "enroll" => {
            let path = args
                .get(1)
                .ok_or("usage: collie-pack-headless enroll <file>")?;
            enroll(dirs, Path::new(path))
        }
        "pair" => pair_command(dirs, &args[1..]),
        "phones" => phones_command(dirs, &Bins::locate(), &args[1..], None),
        "recovery" => recovery_command(dirs, &Bins::locate(), &args[1..]),
        "route" => route_command(dirs, &args[1..]),
        "check-route" => route_check(dirs),
        "web" => web_command(dirs, &args[1..]),
        other => Err(format!("unknown command {other:?}\n{HELP}")),
    }
}

fn healthcheck_command(dirs: &Dirs, args: &[String]) -> Result<(), String> {
    if !args.is_empty() {
        return Err("usage: collie-pack-headless healthcheck".into());
    }
    let status = probe_health(dirs, Duration::from_secs(2))?;
    println!("{status}");
    Ok(())
}

/// Bounded read-only supervisor IPC liveness probe. Never spawns a daemon, never calls
/// CollieSocket to refresh enrollment, and never returns account IDs, device labels,
/// endpoints, or tokens.
fn probe_health(dirs: &Dirs, timeout: Duration) -> Result<&'static str, &'static str> {
    match client::request(dirs, &Request::Ping, timeout) {
        Ok(reply) if reply.ok && reply.status.is_none() && reply.detail.is_none() => Ok("ok"),
        Ok(_) => Err("unhealthy"),
        Err(_) => Err("unavailable"),
    }
}

fn daemon_command(dirs: &Dirs, args: &[String]) -> Result<(), String> {
    let mut exit_on_stdin_eof = false;
    for arg in args {
        match arg.as_str() {
            "--exit-on-stdin-eof" => exit_on_stdin_eof = true,
            other => return Err(format!("unknown daemon option {other:?}")),
        }
    }
    let shutdown = Arc::new(AtomicBool::new(false));
    if exit_on_stdin_eof {
        let shutdown = Arc::clone(&shutdown);
        thread::Builder::new()
            .name("stdin-eof".into())
            .spawn(move || {
                let mut stdin = std::io::stdin().lock();
                let mut buf = [0u8; 64];
                loop {
                    match stdin.read(&mut buf) {
                        Ok(0) => break,
                        Ok(_) => continue,
                        Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                        Err(_) => break,
                    }
                }
                shutdown.store(true, Ordering::SeqCst);
            })
            .map_err(|e| format!("cannot start stdin monitor: {e}"))?;
    }
    match supervisor::run_headless_with_shutdown(
        dirs.clone(),
        Bins::locate(),
        Settings::default(),
        shutdown,
    ) {
        Ok(()) => Ok(()),
        Err(supervisor::Error::AlreadyRunning) => Err("the supervisor is already running".into()),
        Err(error) => Err(error.to_string()),
    }
}

/// Creating a Signal offer waits up to 20 seconds for Signal before falling back to Paste.
const PAIRING_CREATE_TIMEOUT: Duration = Duration::from_secs(40);

/// What `pair start` has already shown from the Signal listener.
#[derive(Default)]
struct SignalSeen {
    offer_seq: u64,
    rejected_seq: u64,
    error: bool,
}

impl SignalSeen {
    fn from(signal: &Value) -> Self {
        Self {
            offer_seq: signal["offer_seq"].as_u64().unwrap_or_default(),
            rejected_seq: signal["rejected_seq"].as_u64().unwrap_or_default(),
            error: signal["error"].is_string(),
        }
    }

    /// The new QR text when the listener printed another offer.
    fn update(&mut self, signal: &Value) -> Option<String> {
        let seq = signal["offer_seq"].as_u64()?;
        let qr = signal["payload_json"].as_str()?;
        (seq > self.offer_seq).then(|| {
            self.offer_seq = seq;
            qr.to_owned()
        })
    }

    fn rejected(&mut self, signal: &Value) -> Option<String> {
        let seq = signal["rejected_seq"].as_u64()?;
        let code = signal["rejected"].as_str()?;
        (seq > self.rejected_seq).then(|| {
            self.rejected_seq = seq;
            code.to_owned()
        })
    }

    fn error(&mut self, signal: &Value) -> Option<String> {
        let code = signal["error"].as_str()?;
        (!self.error && code != "cancelled").then(|| {
            self.error = true;
            code.to_owned()
        })
    }
}

/// Write a `pair start` line without panicking on a hung-up terminal.
/// With `interrupt`, a failed write counts as Ctrl-C: nobody can follow this pairing any more.
fn pair_line(mut out: impl Write, interrupt: bool, line: std::fmt::Arguments) {
    if writeln!(out, "{line}").is_err() && interrupt {
        PAIRING_INTERRUPTED.store(true, Ordering::SeqCst);
    }
}

/// Ignores write errors: the terminal may already be gone (SIGHUP), and the outcome still stands.
fn report_paired(device: &Value) {
    if let Some(mode @ ("encrypted_v3" | "encrypted_v4")) = device["mode"].as_str() {
        let origin = device["endpoint_origin"]
            .as_str()
            .unwrap_or("origin unverified");
        let _ = writeln!(
            std::io::stderr(),
            "Phone paired! Verified {mode} enrollment · {origin}."
        );
    } else {
        let _ = writeln!(
            std::io::stderr(),
            "Phone paired! Device status could not yet be verified."
        );
    }
}

/// Cancel after Ctrl-C and report what happened: Signal may have delivered the request first.
fn cancel_interrupted_pairing(dirs: &Dirs, session_id: &str) -> Result<(), String> {
    report_interrupted_pairing(
        dirs,
        Request::PairingCancel {
            session_id: session_id.to_owned(),
        },
    )
}

/// Send `cancel` (a session or a create cancel) and report whether Signal paired the phone first.
fn report_interrupted_pairing(dirs: &Dirs, cancel: Request) -> Result<(), String> {
    let reply = client::request(dirs, &cancel, Duration::from_secs(20))
    .and_then(reply_detail::<Value>)
    .map_err(|e| {
        format!("Pack could not confirm the pairing was cancelled ({e}). The QR may work until it expires.")
    })?;
    if reply["state"] == "consumed" {
        report_paired(&reply["enrollment"]);
    } else {
        let _ = writeln!(std::io::stderr(), "Pairing cancelled.");
    }
    Ok(())
}

fn pair_command(dirs: &Dirs, args: &[String]) -> Result<(), String> {
    let action = args
        .first()
        .map(String::as_str)
        .ok_or("usage: collie-pack-headless pair start|status|submit|cancel")?;
    let request = match action {
        "start" => {
            let mut host = pairing::default_host_label();
            let mut ttl: u16 = 300;
            let mut as_json = false;
            let mut listen = None;
            let mut submit_url = None;
            let mut intent = PairingIntent::default();
            let mut account_id = None;
            let mut i = 1;
            while i < args.len() {
                match args[i].as_str() {
                    "--intent" => {
                        i += 1;
                        intent = match args.get(i).map(String::as_str) {
                            Some("pair-bridge") => PairingIntent::PairBridge,
                            Some("add-receiver") => PairingIntent::AddReceiver,
                            _ => return Err("--intent must be pair-bridge or add-receiver".into()),
                        };
                    }
                    "--account-id" => {
                        i += 1;
                        account_id =
                            Some(args.get(i).ok_or("--account-id requires a UUID")?.clone());
                    }
                    "--host-label" => {
                        i += 1;
                        host = args.get(i).ok_or("--host-label requires a value")?.clone();
                    }
                    "--ttl" => {
                        i += 1;
                        ttl = args
                            .get(i)
                            .ok_or("--ttl requires a value")?
                            .parse()
                            .map_err(|_| "--ttl must be an integer from 1 to 600")?;
                    }
                    "--json" => as_json = true,
                    "--listen" => {
                        i += 1;
                        let value = args.get(i).ok_or("--listen requires addr:port")?.clone();
                        value
                            .parse::<SocketAddr>()
                            .map_err(|_| "--listen must be addr:port")?;
                        listen = Some(value);
                    }
                    "--submit-url" => {
                        i += 1;
                        submit_url =
                            Some(args.get(i).ok_or("--submit-url requires a URL")?.clone());
                    }
                    option => return Err(format!("unknown pair start option {option:?}")),
                }
                i += 1;
            }
            if !(1..=600).contains(&ttl) {
                return Err("--ttl must be between 1 and 600 seconds".into());
            }
            PAIRING_INTERRUPTED.store(false, std::sync::atomic::Ordering::SeqCst);
            // Closing the terminal cancels the QR like Ctrl-C does.
            for signal in [libc::SIGINT, libc::SIGHUP] {
                unsafe {
                    libc::signal(signal, pairing_interrupt as *const () as libc::sighandler_t);
                }
            }
            ensure_supervisor(dirs)?;
            if PAIRING_INTERRUPTED.load(std::sync::atomic::Ordering::SeqCst) {
                let _ = writeln!(std::io::stderr(), "Pairing cancelled.");
                return Ok(());
            }
            // Pack may wait for Signal's first offer: run the create on a worker so Ctrl-C can cancel it by ID.
            let request_id = make_token()?;
            let create = Request::PairingCreate {
                host_label: host,
                ttl_seconds: ttl,
                intent,
                account_id,
                listen,
                submit_url,
                request_id: Some(request_id.clone()),
            };
            let (created, reply) = mpsc::channel();
            let worker_dirs = dirs.clone();
            thread::spawn(move || {
                let _ = created.send(client::request(
                    &worker_dirs,
                    &create,
                    PAIRING_CREATE_TIMEOUT,
                ));
            });
            let reply = loop {
                match reply.recv_timeout(Duration::from_millis(100)) {
                    Ok(reply) => break reply?,
                    Err(mpsc::RecvTimeoutError::Timeout) => {
                        if PAIRING_INTERRUPTED.swap(false, std::sync::atomic::Ordering::SeqCst) {
                            return report_interrupted_pairing(
                                dirs,
                                Request::PairingCancelCreate { request_id },
                            );
                        }
                    }
                    Err(mpsc::RecvTimeoutError::Disconnected) => {
                        return Err("pairing create stopped without a reply".into())
                    }
                }
            };
            let detail: Value = reply_detail(reply)?;
            let offer = detail
                .get("payload_json")
                .or_else(|| detail.get("offer_json"))
                .and_then(Value::as_str)
                .ok_or("pairing offer missing")?;
            let offer_value = detail.get("offer").ok_or("pairing offer missing")?;
            let session_id = offer_value["session_id"]
                .as_str()
                .ok_or("pairing session id missing")?
                .to_owned();
            let expires_at = offer_value["expires_at"]
                .as_i64()
                .ok_or("pairing expiry missing")?;
            // Ctrl-C while Pack was still creating the QR: cancel it before it is ever shown.
            if PAIRING_INTERRUPTED.swap(false, std::sync::atomic::Ordering::SeqCst) {
                return cancel_interrupted_pairing(dirs, &session_id);
            }
            if as_json {
                pair_line(std::io::stdout(), true, format_args!("{offer}"));
            } else {
                pair_line(
                    std::io::stdout(),
                    true,
                    format_args!(
                        "Session: {session_id}\nExpires: {expires_at}\n{}",
                        pairing_code(offer)
                    ),
                );
            }
            // Stderr carries only notes with --json, so losing it must not cancel a script's pairing.
            let note = |line: std::fmt::Arguments| pair_line(std::io::stderr(), !as_json, line);
            if let Some(code) = detail["signal_error"].as_str() {
                note(format_args!("Signal delivery is unavailable ({code})."));
            }
            if detail["transport"] == "signal"
                || serde_json::from_str::<Value>(offer)
                    .is_ok_and(|payload| payload["submit_url"].is_string())
            {
                note(format_args!("Waiting for phone to scan and approve… If Collie IM cannot send it, use pair submit with its shared request."));
            } else {
                note(format_args!(
                    "Scan the offer and use pair submit to import the sealed request."
                ));
            }
            let mut signal_seen = SignalSeen::from(&detail["signal"]);
            let mut unfinished_polls = 0;
            loop {
                if PAIRING_INTERRUPTED.swap(false, std::sync::atomic::Ordering::SeqCst) {
                    return cancel_interrupted_pairing(dirs, &session_id);
                }
                let reply = client::request(
                    dirs,
                    &Request::PairingStatus {
                        session_id: session_id.clone(),
                    },
                    Duration::from_secs(10),
                );
                if PAIRING_INTERRUPTED.swap(false, std::sync::atomic::Ordering::SeqCst) {
                    return cancel_interrupted_pairing(dirs, &session_id);
                }
                let reply = reply?;
                let status: Value = reply_detail(reply)?;
                let state = status["state"].as_str().unwrap_or("unknown").to_owned();
                let signal = &status["signal"];
                if let Some(qr) = signal_seen.update(signal) {
                    if as_json {
                        pair_line(std::io::stdout(), true, format_args!("{qr}"));
                    } else {
                        note(format_args!(
                            "{}",
                            if signal["error"].is_string() {
                                "Signal delivery stopped. This QR works with pair submit and the request shared from Collie IM:"
                            } else {
                                "Signal moved this QR to a new address. Scan the new code:"
                            }
                        ));
                        pair_line(
                            std::io::stdout(),
                            true,
                            format_args!("{}", pairing_code(&qr)),
                        );
                    }
                }
                if let Some(code) = signal_seen.rejected(signal) {
                    note(format_args!("CollieSocket rejected a pairing request from Signal ({code}). The QR stays active."));
                }
                if let Some(code) = (state == "active")
                    .then(|| signal_seen.error(signal))
                    .flatten()
                {
                    note(format_args!("Signal delivery stopped ({code}). Use pair submit with the request shared from Collie IM."));
                }
                // Wait briefly for Pack to record a Signal-delivered enrollment before reporting it.
                if state == "consumed"
                    && signal.is_object()
                    && signal["finished"] != true
                    && unfinished_polls < 10
                {
                    unfinished_polls += 1;
                    thread::sleep(Duration::from_millis(500));
                    continue;
                }
                match state.as_str() {
                    "consumed" => {
                        report_paired(&status["enrollment"]);
                        return Ok(());
                    }
                    "active" if pairing::unix_now() < expires_at => {
                        thread::sleep(Duration::from_millis(500))
                    }
                    "active" | "expired" => {
                        note(format_args!("Pairing offer expired."));
                        return Ok(());
                    }
                    other => {
                        note(format_args!("Pairing session {other}."));
                        return Ok(());
                    }
                }
            }
        }
        "status" | "cancel" => {
            if args.len() != 2 {
                return Err("pair status/cancel requires one session id".into());
            }
            let id = args
                .get(1)
                .ok_or("pair status/cancel requires a session id")?
                .clone();
            if action == "status" {
                Request::PairingStatus { session_id: id }
            } else {
                Request::PairingCancel { session_id: id }
            }
        }
        "submit" => {
            let stdin = std::io::stdin();
            let bytes = pair_submit_input(&args[1..], &mut stdin.lock())?;
            Request::PairingSubmit {
                request_base64: BASE64.encode(bytes),
            }
        }
        _ => return Err(format!("unknown pair action {action:?}")),
    };
    ensure_supervisor(dirs)?;
    let reply = client::request(dirs, &request, Duration::from_secs(60))?;
    let detail: Value = reply_detail(reply)?;
    if action == "submit" {
        if let Some(warning) = detail["warning"].as_str() {
            eprintln!("warning: {warning}");
        }
        println!(
            "{}",
            detail["receipt_json"]
                .as_str()
                .ok_or("pairing receipt missing")?
        );
    } else {
        println!(
            "{}",
            serde_json::to_string_pretty(&detail).map_err(|e| e.to_string())?
        );
    }
    Ok(())
}

fn pair_submit_input(args: &[String], stdin: &mut impl Read) -> Result<Vec<u8>, String> {
    let mut file = None;
    let mut use_stdin = false;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--file" => {
                i += 1;
                file = Some(Path::new(args.get(i).ok_or("--file requires a path")?).to_path_buf());
            }
            "--stdin" => use_stdin = true,
            option => return Err(format!("unknown pair submit option {option:?}")),
        }
        i += 1;
    }
    match (file, use_stdin) {
        (Some(path), false) => pairing::read_request_file(&path),
        (None, _) => pairing::read_request_stdin_from(stdin),
        (Some(_), true) => Err("choose --file <path> or --stdin".into()),
    }
}

fn enroll(dirs: &Dirs, path: &Path) -> Result<(), String> {
    ensure_supervisor(dirs)?;
    let copy = enrollment::stage_copy(path, &dirs.incoming())?;
    let reply = client::request(
        dirs,
        &Request::ImportEnrollment {
            path: copy.display().to_string(),
        },
        Duration::from_secs(60),
    );
    match reply {
        Ok(reply) if reply.ok => {
            println!("Enrollment imported.");
            if let Some(warning) = reply.cleanup_warning {
                eprintln!("warning: {warning}");
            }
            Ok(())
        }
        Ok(reply) => {
            if let Some(warning) = reply.cleanup_warning {
                eprintln!("warning: {warning}");
            }
            let _ = enrollment::remove_copy(&copy);
            Err(reply.error.unwrap_or_else(|| "import failed".into()))
        }
        Err(error) => {
            let cleanup = enrollment::remove_copy(&copy);
            if let Some(warning) = cleanup {
                eprintln!("warning: {warning}");
            }
            Err(error)
        }
    }
}

fn ensure_supervisor(dirs: &Dirs) -> Result<(), String> {
    if client::status(dirs).is_ok() {
        return Ok(());
    }
    fs::create_dir_all(&dirs.runtime).map_err(|e| e.to_string())?;
    fs::set_permissions(&dirs.runtime, fs::Permissions::from_mode(0o700))
        .map_err(|e| e.to_string())?;
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let mut child = Command::new(exe)
        .arg("daemon")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .map_err(|e| format!("cannot start the supervisor: {e}"))?;
    thread::spawn(move || {
        let _ = child.wait();
    });
    let deadline = std::time::Instant::now() + Duration::from_secs(15);
    while std::time::Instant::now() < deadline {
        if client::status(dirs).is_ok() {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    Err("the supervisor did not start".into())
}

fn status(dirs: &Dirs) -> Result<Status, String> {
    ensure_supervisor(dirs)?;
    client::status(dirs)
}

fn logs_info(dirs: &Dirs) -> pack_core::proto::LogsInfo {
    match client::request(dirs, &Request::LogsInfo, Duration::from_secs(3)) {
        Ok(reply) if reply.ok => reply
            .detail
            .and_then(|d| serde_json::from_value(d).ok())
            .unwrap_or_else(|| {
                pack_core::paths::logs_info(
                    dirs,
                    pack_core::proto::RuntimeKind::Headless,
                    pack_core::proto::LogPathSource::ConfiguredFallback,
                )
            }),
        _ => pack_core::paths::logs_info(
            dirs,
            pack_core::proto::RuntimeKind::Headless,
            pack_core::proto::LogPathSource::ConfiguredFallback,
        ),
    }
}

fn logs_path(dirs: &Dirs, as_json: bool) -> Result<(), String> {
    let info = logs_info(dirs);
    if as_json {
        println!(
            "{}",
            serde_json::to_string_pretty(&info).map_err(|e| e.to_string())?
        );
    } else {
        println!("Pack host log directory: {}", info.logs_dir.display());
        if info.source == pack_core::proto::LogPathSource::ConfiguredFallback {
            println!("The supervisor is not reachable; this is the expected location from this command's configuration.");
        }
        for file in info.files {
            println!(
                "{}: {} ({})",
                file.label,
                info.logs_dir.join(file.file_name).display(),
                if file.exists {
                    "present"
                } else {
                    "not created yet"
                }
            );
        }
    }
    Ok(())
}

fn sidecar_label(s: &pack_core::proto::SidecarStatus) -> String {
    let responding = if s.responding { ", ready" } else { "" };
    format!("{}{} (restarts: {})", s.state, responding, s.restarts)
}

fn status_lines(status: &Status) -> Vec<String> {
    let active: Vec<_> = status
        .devices
        .iter()
        .filter(|d| d.active != Some(false))
        .collect();
    let relay_summary = if !status.devices_verified {
        "mode unverified"
    } else if active.is_empty() {
        "no active enrollment"
    } else {
        "enrollment mode verified"
    };
    let mut lines = vec![format!("Relay: {relay_summary}")];
    if status.devices_verified && active.is_empty() {
        lines.push("Endpoint origin: no active enrollment".into());
    } else if status.devices_verified {
        for device in active {
            let mode = &device.mode;
            let origin = device.endpoint_origin.as_deref().unwrap_or("unverified");
            let mismatch = status.phone_provider == PhoneProvider::DifferentOrigin;
            lines.push(format!("Enrollment mode: {mode}"));
            lines.push(format!(
                "Endpoint origin: {origin}{}",
                if mismatch {
                    " (mismatch with configured public origin)"
                } else {
                    ""
                }
            ));
        }
    } else {
        lines.push("Endpoint origin: unverified".into());
    }
    if status.devices_verified {
        lines.extend(status.devices.iter().map(device_line));
    }
    lines.push(format!(
        "CollieSocket: {}{}",
        sidecar_label(&status.colliesocket),
        if status.relay_enabled { "" } else { ", paused" }
    ));
    if status.molly_origin.is_some() || status.molly_incomplete {
        lines.push(controls::molly_line(status));
    }
    lines.push(format!(
        "Collie Whistle: {}",
        sidecar_label(&status.whistle)
    ));
    lines.push(format!(
        "Public route: {}",
        status
            .remote
            .as_ref()
            .map(|r| r.public_url.as_str())
            .unwrap_or("off")
    ));
    lines
}

fn print_status(status: &Status) {
    for line in status_lines(status) {
        println!("{line}");
    }
}

fn status_json(status: &Status) -> Result<String, String> {
    serde_json::to_string_pretty(status).map_err(|e| e.to_string())
}

fn devices_json(status: &Status) -> Result<String, String> {
    serde_json::to_string_pretty(
        &json!({"verified": status.devices_verified, "devices": status.devices}),
    )
    .map_err(|e| e.to_string())
}

fn print_devices(status: &Status) {
    if !status.devices_verified {
        println!("Enrollment status: unverified");
        return;
    }
    if status.devices.is_empty() {
        println!("No devices enrolled.");
        return;
    }
    for d in &status.devices {
        println!("{}", device_line(d));
    }
}

fn device_line(device: &enrollment::Device) -> String {
    let state = device.state.as_deref().unwrap_or(match device.active {
        Some(true) => "active",
        Some(false) => "inactive",
        None => "unverified",
    });
    format!(
        "device={} receiver_id={} label={:?} state={} active={} mode={} origin={}",
        device
            .device_id
            .map_or_else(|| "unknown".into(), |id| id.to_string()),
        device.receiver_id.as_deref().unwrap_or("none"),
        device.label.as_deref().unwrap_or(""),
        state,
        device
            .active
            .map_or_else(|| "unknown".into(), |active| active.to_string()),
        device.mode,
        device.endpoint_origin.as_deref().unwrap_or("unverified"),
    )
}

fn read_passphrase_from_reader(reader: &mut dyn Read) -> Result<Zeroizing<String>, String> {
    const MAX_PASSPHRASE_BYTES: usize = 4096;
    let mut raw = Zeroizing::new(Vec::new());
    reader
        .take((MAX_PASSPHRASE_BYTES + 1) as u64)
        .read_to_end(&mut raw)
        .map_err(|e| format!("cannot read recovery passphrase from stdin: {e}"))?;
    if raw.len() > MAX_PASSPHRASE_BYTES {
        return Err("recovery passphrase is too long".into());
    }
    let text = std::str::from_utf8(&raw)
        .map_err(|_| "recovery passphrase must be valid UTF-8".to_string())?;
    let mut value = Zeroizing::new(text.to_owned());
    while value.ends_with('\n') || value.ends_with('\r') {
        value.pop();
    }
    if value.is_empty() {
        return Err("recovery passphrase must not be empty".into());
    }
    Ok(value)
}

/// Prompt on standard error and read one line without echoing it.
/// `None` when standard input is not a terminal.
fn read_hidden_line(prompt: &str) -> Result<Option<Zeroizing<String>>, String> {
    use std::io::BufRead;
    if unsafe { libc::isatty(libc::STDIN_FILENO) } != 1 {
        return Ok(None);
    }
    struct EchoGuard {
        fd: libc::c_int,
        orig: libc::termios,
        active: bool,
    }
    impl Drop for EchoGuard {
        fn drop(&mut self) {
            if self.active {
                unsafe {
                    libc::tcsetattr(self.fd, libc::TCSANOW, &self.orig);
                }
            }
        }
    }
    let mut orig: libc::termios = unsafe { std::mem::zeroed() };
    let mut guard = EchoGuard {
        fd: libc::STDIN_FILENO,
        orig,
        active: false,
    };
    if unsafe { libc::tcgetattr(libc::STDIN_FILENO, &mut orig) } == 0 {
        guard.orig = orig;
        let mut no_echo = orig;
        no_echo.c_lflag &= !libc::ECHO;
        if unsafe { libc::tcsetattr(libc::STDIN_FILENO, libc::TCSANOW, &no_echo) } == 0 {
            guard.active = true;
        }
    }

    let _ = write!(std::io::stderr(), "{prompt}");
    let _ = std::io::stderr().flush();
    let mut line = Zeroizing::new(String::new());
    let read_res = std::io::stdin().lock().read_line(&mut line);
    drop(guard);
    let _ = writeln!(std::io::stderr());
    read_res.map_err(|e| format!("cannot read the hidden input: {e}"))?;
    while line.ends_with('\n') || line.ends_with('\r') {
        line.pop();
    }
    Ok(Some(line))
}

fn prompt_passphrase_tty(prompt: &str) -> Result<Zeroizing<String>, String> {
    let line = read_hidden_line(prompt)?.ok_or(
        "Recovery passphrase requires an interactive terminal prompt or --passphrase-stdin.",
    )?;
    if line.is_empty() {
        return Err("recovery passphrase must not be empty".into());
    }
    Ok(line)
}

fn read_recovery_passphrase(
    passphrase_stdin: bool,
    confirm: bool,
    override_stdin: Option<&mut dyn Read>,
) -> Result<Zeroizing<String>, String> {
    if passphrase_stdin {
        return match override_stdin {
            Some(reader) => read_passphrase_from_reader(reader),
            None => read_passphrase_from_reader(&mut std::io::stdin().lock()),
        };
    }
    if override_stdin.is_some() {
        return Err(
            "Recovery passphrase requires an interactive terminal prompt or --passphrase-stdin."
                .into(),
        );
    }
    let first = prompt_passphrase_tty("Recovery key passphrase: ")?;
    if confirm {
        let second = prompt_passphrase_tty("Confirm recovery key passphrase: ")?;
        if *first != *second {
            return Err("Recovery key passphrases do not match.".into());
        }
    }
    Ok(first)
}

fn reject_secret_cli_flag(flag: &str) -> Option<&'static str> {
    match flag {
        "--passphrase" | "--password" | "--seed" => Some(
            "Passphrases and seeds cannot be passed as CLI arguments; use an interactive prompt or --passphrase-stdin.",
        ),
        _ => None,
    }
}

/// Remote lock and erase. Prints CollieSocket's JSON, which holds no secrets.
fn phones_command(
    dirs: &Dirs,
    bins: &Bins,
    args: &[String],
    passphrase_input: Option<&mut dyn Read>,
) -> Result<(), String> {
    const USAGE: &str =
        "usage: collie-pack-headless phones list|code|paste|approve|lock|erase|cancel|remove";
    let command = args.first().map_or("list", String::as_str);
    let mut options = HashMap::new();
    let mut from_stdin = false;
    let mut rest = args.iter().skip(1);
    while let Some(option) = rest.next() {
        match option.as_str() {
            "--stdin" | "--passphrase-stdin" => from_stdin = true,
            "--phone" | "--code" | "--confirm" | "--command" => {
                let value = rest.next().ok_or(USAGE)?;
                if options.insert(option.as_str(), value.as_str()).is_some() {
                    return Err(format!("{option} was given twice"));
                }
            }
            other => return Err(format!("unknown phones option {other:?}\n{USAGE}")),
        }
    }
    let get = |name: &str| {
        options
            .get(name)
            .copied()
            .ok_or_else(|| format!("missing {name}\n{USAGE}"))
    };
    let result = match command {
        "list" => serde_json::json!({"phones": remote_erase::phones(dirs, bins)?}),
        "code" => {
            let shown = remote_erase::add_phone(dirs)?;
            let code = shown["code"].as_str().unwrap_or_default();
            println!("{code}\n");
            print!("{}", qr_picture(&[code], "the text above"));
            return Ok(());
        }
        "paste" if from_stdin => {
            let mut details = String::new();
            std::io::stdin()
                .take(4096)
                .read_to_string(&mut details)
                .map_err(|e| format!("cannot read pairing details: {e}"))?;
            remote_erase::paste(dirs, bins, &details)?
        }
        "approve" => remote_erase::approve(dirs, bins, get("--phone")?, get("--code")?)?,
        "remove" => remote_erase::remove(dirs, bins, get("--phone")?)?,
        "cancel" => remote_erase::cancel(dirs, bins, get("--command")?)?,
        "lock" | "erase" => {
            let action = if command == "lock" {
                recovery::Action::Lock
            } else {
                get("--confirm")?;
                recovery::Action::Erase
            };
            let phone = get("--phone")?;
            let passphrase = read_recovery_passphrase(from_stdin, false, passphrase_input)?;
            let confirm = options.get("--confirm").copied();
            remote_erase::send(dirs, bins, phone, action, confirm, &passphrase)?
        }
        _ => return Err(USAGE.into()),
    };
    println!("{result}");
    Ok(())
}

fn recovery_command(dirs: &Dirs, bins: &Bins, args: &[String]) -> Result<(), String> {
    recovery_command_with_input(dirs, bins, args, None)
}

fn read_bounded_receipt(reader: &mut dyn Read) -> Result<Vec<u8>, String> {
    const MAX_RECEIPT_BYTES: u64 = 3072;
    let mut buf = Vec::new();
    reader
        .take(MAX_RECEIPT_BYTES + 1)
        .read_to_end(&mut buf)
        .map_err(|e| format!("cannot read recovery opt-in receipt: {e}"))?;
    if buf.len() as u64 > MAX_RECEIPT_BYTES {
        return Err("Recovery opt-in receipt is too large.".into());
    }
    Ok(buf)
}

fn recovery_command_with_input(
    dirs: &Dirs,
    bins: &Bins,
    args: &[String],
    passphrase_input: Option<&mut dyn Read>,
) -> Result<(), String> {
    const USAGE: &str =
        "usage: collie-pack-headless recovery configure|keygen|fingerprint|enroll-receipt|reachability|lock|erase|status|cancel";
    let action = args.first().map(String::as_str).ok_or(USAGE)?;
    match action {
        "configure" => {
            let endpoint = match &args[1..] {
                [off] if off == "off" => None,
                [origin, port] => Some(recovery::RecoveryEndpoint {
                    origin: origin.clone(),
                    port: port.parse().map_err(|_| "Invalid recovery port")?,
                }),
                _ => return Err("Specify an HTTPS origin and loopback port, or off.".into()),
            };
            recovery::configure_endpoint(dirs, endpoint)?;
            println!("Restart the Pack daemon to apply recovery settings.");
            Ok(())
        }
        "keygen" => {
            let mut replace = false;
            let mut as_json = false;
            let mut passphrase_stdin = false;
            for arg in &args[1..] {
                if let Some(msg) = reject_secret_cli_flag(arg.as_str()) {
                    return Err(msg.into());
                }
                match arg.as_str() {
                    "--replace" => replace = true,
                    "--passphrase-stdin" => passphrase_stdin = true,
                    "--json" => as_json = true,
                    other => return Err(format!("unknown recovery keygen option {other:?}")),
                }
            }
            let passphrase = read_recovery_passphrase(passphrase_stdin, true, passphrase_input)?;
            let info = recovery::keygen(dirs, &passphrase, replace)?;
            drop(passphrase);
            if as_json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&info).map_err(|e| e.to_string())?
                );
            } else {
                println!("Public key: {}", info.public_key);
                println!("Fingerprint: {}", info.fingerprint);
            }
            Ok(())
        }
        "fingerprint" => {
            let mut as_json = false;
            for arg in &args[1..] {
                match arg.as_str() {
                    "--json" => as_json = true,
                    other => return Err(format!("unknown recovery fingerprint option {other:?}")),
                }
            }
            let info = recovery::fingerprint(dirs)?;
            if as_json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&info).map_err(|e| e.to_string())?
                );
            } else {
                println!("Public key: {}", info.public_key);
                println!("Fingerprint: {}", info.fingerprint);
            }
            Ok(())
        }
        "enroll-receipt" => {
            const ENROLL_USAGE: &str =
                "usage: collie-pack-headless recovery enroll-receipt --device-fingerprint <shown-on-phone> (--receipt-file <path> | --stdin) [--json]";
            let mut expected = None;
            let mut receipt_file: Option<std::path::PathBuf> = None;
            let mut use_stdin = false;
            let mut as_json = false;
            let mut i = 1;
            while i < args.len() {
                match args[i].as_str() {
                    "--device-fingerprint" => {
                        if expected.is_some() {
                            return Err("provide only one device fingerprint".into());
                        }
                        i += 1;
                        expected = Some(args.get(i).ok_or(ENROLL_USAGE)?);
                    }
                    "--receipt-file" => {
                        i += 1;
                        receipt_file = Some(std::path::PathBuf::from(
                            args.get(i).ok_or("--receipt-file requires a path")?,
                        ));
                    }
                    "--stdin" => use_stdin = true,
                    "--json" => as_json = true,
                    other => {
                        return Err(format!("unknown recovery enroll-receipt option {other:?}"))
                    }
                }
                i += 1;
            }
            let expected = expected
                .ok_or("enter the fingerprint shown on the phone with --device-fingerprint")?;
            let receipt_bytes = match (receipt_file, use_stdin) {
                (Some(_), true) => return Err("choose --receipt-file <path> or --stdin".into()),
                (None, false) => return Err(ENROLL_USAGE.into()),
                (Some(path), false) => {
                    let mut file = fs::File::open(&path)
                        .map_err(|e| format!("cannot open recovery opt-in receipt: {e}"))?;
                    read_bounded_receipt(&mut file)?
                }
                (None, true) => match passphrase_input {
                    Some(reader) => read_bounded_receipt(reader)?,
                    None => read_bounded_receipt(&mut std::io::stdin().lock())?,
                },
            };
            // Compare the independent phone display before saving or forwarding the receipt.
            let receipt: recovery::RecoveryOptInReceipt =
                serde_json::from_slice(&receipt_bytes).map_err(|_| "Invalid recovery receipt")?;
            let key = colliesocket_recovery::b64url_decode_canonical(&receipt.device_public_key)
                .map_err(|_| "Invalid device public key")?
                .try_into()
                .map_err(|_| "Invalid device public key length")?;
            if !colliesocket_recovery::public_key_fingerprint(&key).eq_ignore_ascii_case(expected) {
                return Err("Device fingerprint does not match the phone".into());
            }
            let enrolled = recovery::enroll_recovery_receipt_with(dirs, bins, &receipt_bytes)?;
            if as_json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&enrolled).map_err(|e| e.to_string())?
                );
            } else {
                println!("Account ID: {}", enrolled.receipt.account_id);
                println!("Receiver ID: {}", enrolled.receipt.receiver_id);
                println!("Product: {}", enrolled.receipt.product);
                println!("Installation ID: {}", enrolled.receipt.installation_id);
                println!(
                    "Enrollment generation: {}",
                    enrolled.receipt.enrollment_generation
                );
                println!("Device fingerprint: {}", enrolled.device_fingerprint);
                println!("Compare this device fingerprint with the phone screen out-of-band.");
                println!("Erase allowed: {}", enrolled.receipt.erase_allowed);
                println!(
                    "Erase after unlink consented: {}",
                    enrolled.receipt.erase_after_unlink_consented
                );
                println!("Reachability: {}", enrolled.receipt.reachability);
                println!("Relay confirmed: {}", enrolled.relay_confirmed);
                if let Some(rev) = enrolled.grant_revision {
                    println!("Grant revision: {rev}");
                }
            }
            Ok(())
        }
        "reachability" => {
            let mut account = None;
            let mut receiver = None;
            let mut explicit_origin: Option<String> = None;
            let mut as_json = false;
            let mut i = 1;
            while i < args.len() {
                match args[i].as_str() {
                    "--account-id" | "--receiver-id" => {
                        let dest = if args[i] == "--account-id" {
                            &mut account
                        } else {
                            &mut receiver
                        };
                        i += 1;
                        if dest
                            .replace(args.get(i).ok_or("missing recovery target")?)
                            .is_some()
                        {
                            return Err("duplicate recovery target".into());
                        }
                    }
                    "--origin" => {
                        i += 1;
                        explicit_origin = Some(
                            args.get(i)
                                .ok_or("--origin requires an HTTPS origin URL")?
                                .clone(),
                        );
                    }
                    "--json" => as_json = true,
                    other => return Err(format!("unknown recovery reachability option {other:?}")),
                }
                i += 1;
            }
            let origin = recovery::configured_recovery_origin(dirs, explicit_origin.as_deref());
            let target = recovery::query_target_status(
                dirs,
                bins,
                account.ok_or("--account-id required")?,
                receiver.ok_or("--receiver-id required")?,
            )?;
            let reachability = target.reachability;
            if as_json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&json!({
                        "reachability": reachability,
                        "pending": target.pending,
                        "origin": origin,
                        "summary": reachability.summary(),
                    }))
                    .map_err(|e| e.to_string())?
                );
            } else {
                println!(
                    "Reachability: {} ({})",
                    reachability.as_str(),
                    reachability.summary()
                );
                for pending in target.pending {
                    if let Some(id) = pending["command_id"].as_str() {
                        println!("Pending command {id}");
                    }
                }
            }
            Ok(())
        }
        "lock" | "erase" => {
            let mut account_id = None;
            let mut receiver_id = None;
            let mut product = None;
            let mut installation_id = None;
            let mut generation: Option<u64> = None;
            let mut delivery_mode = DeliveryMode::BoundedTtl;
            let mut ttl_explicit: Option<i64> = None;
            let mut confirm: Option<String> = None;
            let mut passphrase_stdin = false;
            let mut as_json = false;
            let mut i = 1;
            while i < args.len() {
                if let Some(msg) = reject_secret_cli_flag(args[i].as_str()) {
                    return Err(msg.into());
                }
                match args[i].as_str() {
                    "--account-id" => {
                        i += 1;
                        account_id =
                            Some(args.get(i).ok_or("--account-id requires a UUID")?.clone());
                    }
                    "--receiver-id" => {
                        i += 1;
                        receiver_id =
                            Some(args.get(i).ok_or("--receiver-id requires a UUID")?.clone());
                    }
                    "--product" => {
                        i += 1;
                        product = Some(args.get(i).ok_or("--product requires a value")?.clone());
                    }
                    "--installation-id" => {
                        i += 1;
                        installation_id = Some(
                            args.get(i)
                                .ok_or("--installation-id requires a UUIDv4")?
                                .clone(),
                        );
                    }
                    "--generation" => {
                        i += 1;
                        let raw = args.get(i).ok_or("--generation requires an integer")?;
                        generation = Some(
                            raw.parse::<u64>()
                                .map_err(|_| "--generation must be a positive integer")?,
                        );
                    }
                    "--delivery-mode" => {
                        i += 1;
                        let raw = args
                            .get(i)
                            .ok_or("--delivery-mode requires bounded_ttl or until_reconnect")?;
                        delivery_mode = match raw.as_str() {
                            "bounded_ttl" => DeliveryMode::BoundedTtl,
                            "until_reconnect" => DeliveryMode::UntilReconnect,
                            _ => {
                                return Err(
                                    "--delivery-mode must be bounded_ttl or until_reconnect".into(),
                                )
                            }
                        };
                    }
                    "--ttl" => {
                        i += 1;
                        let raw = args.get(i).ok_or("--ttl requires seconds")?;
                        ttl_explicit = Some(
                            raw.parse::<i64>()
                                .map_err(|_| "--ttl must be an integer from 1 to 86400")?,
                        );
                    }
                    "--confirm" if action == "erase" => {
                        i += 1;
                        confirm = Some(
                            args.get(i)
                                .ok_or("--confirm requires the device label or installation ID")?
                                .clone(),
                        );
                    }
                    "--passphrase-stdin" => passphrase_stdin = true,
                    "--json" => as_json = true,
                    other => return Err(format!("unknown recovery {action} option {other:?}")),
                }
                i += 1;
            }
            if delivery_mode == DeliveryMode::UntilReconnect && action != "erase" {
                return Err(
                    "until_reconnect delivery is only allowed for erase commands (lock requires bounded_ttl)."
                        .into(),
                );
            }
            if delivery_mode == DeliveryMode::UntilReconnect && ttl_explicit.is_some() {
                return Err(
                    "--ttl cannot be combined with --delivery-mode until_reconnect.".into(),
                );
            }
            let ttl_seconds = match delivery_mode {
                DeliveryMode::BoundedTtl => Some(ttl_explicit.unwrap_or(3600)),
                DeliveryMode::UntilReconnect => None,
            };
            let params = RecoveryCommandParams {
                account_id,
                receiver_id,
                product: product.ok_or("--product is required")?,
                installation_id: installation_id.ok_or("--installation-id is required")?,
                enrollment_generation: generation.ok_or("--generation is required")?,
                delivery_mode,
                ttl_seconds,
            };
            let passphrase = read_recovery_passphrase(passphrase_stdin, false, passphrase_input)?;
            let result = if action == "lock" {
                recovery::sign_and_relay_with(
                    dirs,
                    bins,
                    None,
                    colliesocket_recovery::Action::Lock,
                    params,
                    None,
                    &passphrase,
                )?
            } else {
                let confirmation = confirm
                    .as_deref()
                    .ok_or("--confirm <label-or-installation-id> is required for erase")?;
                recovery::sign_and_relay_with(
                    dirs,
                    bins,
                    None,
                    colliesocket_recovery::Action::Erase,
                    params,
                    Some(confirmation),
                    &passphrase,
                )?
            };
            drop(passphrase);
            print_recovery_result(&result, as_json)
        }
        "status" => {
            let mut command_id = None;
            let mut as_json = false;
            let mut i = 1;
            while i < args.len() {
                match args[i].as_str() {
                    "--command-id" => {
                        i += 1;
                        command_id =
                            Some(args.get(i).ok_or("--command-id requires a UUIDv4")?.clone());
                    }
                    "--json" => as_json = true,
                    other => return Err(format!("unknown recovery status option {other:?}")),
                }
                i += 1;
            }
            let command_id = command_id.ok_or("--command-id is required")?;
            let result = recovery::recovery_status_with(dirs, bins, &command_id)?;
            print_recovery_result(&result, as_json)
        }
        "cancel" => {
            let mut command_id = None;
            let mut as_json = false;
            let mut i = 1;
            while i < args.len() {
                match args[i].as_str() {
                    "--command-id" => {
                        i += 1;
                        command_id =
                            Some(args.get(i).ok_or("--command-id requires a UUIDv4")?.clone());
                    }
                    "--json" => as_json = true,
                    other => return Err(format!("unknown recovery cancel option {other:?}")),
                }
                i += 1;
            }
            let command_id = command_id.ok_or("--command-id is required")?;
            let result = recovery::recovery_cancel_with(dirs, bins, &command_id)?;
            if as_json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&result).map_err(|e| e.to_string())?
                );
            } else {
                println!("Command ID: {}", result.command_id);
                println!("Cancelled on relay: {}", result.cancelled_on_relay);
                println!(
                    "Device cancelled verified: {}",
                    result.device_cancelled_verified
                );
                println!("Warning: {}", result.warning);
            }
            Ok(())
        }
        other => Err(format!("unknown recovery subcommand {other:?}\n{USAGE}")),
    }
}

fn print_recovery_result(
    result: &recovery::RecoveryDeliveryResult,
    as_json: bool,
) -> Result<(), String> {
    if as_json {
        println!(
            "{}",
            serde_json::to_string_pretty(result).map_err(|e| e.to_string())?
        );
    } else {
        println!("Command ID: {}", result.command_id);
        if let Some(mode) = &result.delivery_mode {
            println!("Delivery mode: {mode}");
        }
        println!(
            "State: {} ({})",
            result.state.as_str(),
            result.state.summary()
        );
        if let Some(outcome) = &result.ack_outcome {
            println!("Device reply reported by CollieSocket: {outcome}");
            if result.action.as_deref() == Some("erase") {
                println!("Erasure has not been independently verified.");
            }
        }
        if let Some(expires_at) = result.expires_at {
            println!("Expires at (Unix UTC): {expires_at}");
        }
        if let Some(status) = result.http_status {
            println!("Provider HTTP status: {status}");
        }
        println!(
            "Device receipt verified: {}",
            result.device_receipt_verified
        );
    }
    Ok(())
}

fn revoke_device(dirs: &Dirs, args: &[String]) -> Result<(), String> {
    const USAGE: &str =
        "usage: collie-pack-headless devices revoke [--account-id <uuid>] --receiver-id <uuid>";
    let mut account_id = None;
    let mut receiver_id = None;
    for pair in args.chunks(2) {
        match pair {
            [flag, id] if flag == "--account-id" && account_id.is_none() => {
                account_id = Some(id.clone())
            }
            [flag, id] if flag == "--receiver-id" && receiver_id.is_none() => {
                receiver_id = Some(id.clone())
            }
            _ => return Err(USAGE.into()),
        }
    }
    let receiver_id = receiver_id.ok_or(USAGE)?;
    ensure_supervisor(dirs)?;
    let receipt: Value = reply_detail(client::request(
        dirs,
        &Request::EnrollmentRevoke {
            account_id,
            receiver_id,
        },
        Duration::from_secs(15),
    )?)?;
    println!("{receipt}");
    Ok(())
}

fn reply_detail<T: serde::de::DeserializeOwned>(reply: Reply) -> Result<T, String> {
    if !reply.ok {
        return Err(reply.error.unwrap_or_else(|| "request failed".into()));
    }
    serde_json::from_value(reply.detail.ok_or("supervisor returned no result")?)
        .map_err(|e| e.to_string())
}

/// The QR code for the first of `texts` that fits this terminal, or why there is none.
fn qr_picture(texts: &[&str], instead: &str) -> String {
    terminal_qr::printable_qr(texts, &Terminal::stdout(), instead)
}

/// A pairing offer as the window shows it: the text its Copy button gives, then
/// the QR code, without a final newline.
fn pairing_code(offer: &str) -> String {
    let compact = compact_offer::encode(offer);
    // The short form also makes a smaller code, for narrow terminals.
    let mut texts = vec![offer];
    texts.extend(compact.as_deref());
    let copy = compact.as_deref().unwrap_or(offer);
    let picture = qr_picture(&texts, "the text above");
    format!(
        "Private and single-use: anyone with this code can try to pair until it expires.\n\
         Copy into Collie IM:\n{copy}\n\n{}",
        picture.trim_end()
    )
}

fn route_command(dirs: &Dirs, args: &[String]) -> Result<(), String> {
    match args.first().map(String::as_str) {
        Some("show") => {
            let status = status(dirs)?;
            match status.remote {
                Some(r) => println!(
                    "{}\nTLS ends at {}; endpoint policy: {}",
                    r.public_url,
                    r.tls_ends,
                    if r.endpoint_policy == EndpointPolicy::AllowExternal {
                        "allow_external"
                    } else {
                        "origin + up=1 only"
                    }
                ),
                None => println!("Public route is off."),
            }
            Ok(())
        }
        Some("clear") => {
            ensure_supervisor(dirs)?;
            route_request(dirs, Request::ClearRoute).map(|_| println!("Public route cleared."))
        }
        Some("check") => route_check(dirs),
        Some("set") => route_set(dirs, &args[1..]),
        Some("login") if args.len() == 1 => controls::login(dirs),
        Some("ssh-key") if args.len() == 1 => controls::ssh_key(dirs),
        _ => Err("usage: collie-pack-headless route show|set|clear|check|login|ssh-key".into()),
    }
}

fn route_set(dirs: &Dirs, args: &[String]) -> Result<(), String> {
    let kind = args
        .first()
        .ok_or("route set requires tuns, cloudflare, funnel or url")?;
    let mut opts = HashMap::new();
    let mut allow_external = false;
    let mut token_stdin = false;
    let mut i = 1;
    while i < args.len() {
        let key = &args[i];
        if key == "--allow-external" {
            allow_external = true;
            i += 1;
            continue;
        }
        if key == "--token-stdin" {
            token_stdin = true;
            i += 1;
            continue;
        }
        let value = args
            .get(i + 1)
            .ok_or_else(|| format!("missing value for {key}"))?;
        if opts.insert(key.as_str(), value.as_str()).is_some() {
            return Err(format!("duplicate option {key}"));
        }
        i += 2;
    }
    let route = match kind.as_str() {
        "tuns" => Route::Tuns {
            user: opt(&opts, "--user")?,
            name: opts.get("--name").copied().unwrap_or("collie").into(),
        },
        "cloudflare" => Route::Cloudflare {
            hostname: opt(&opts, "--hostname")?,
        },
        "funnel" => Route::Funnel {
            hostname: opt(&opts, "--hostname")?,
        },
        "url" => Route::Url {
            url: opt(&opts, "--url")?,
        },
        _ => return Err(format!("unknown route kind {kind:?}")),
    };
    let token = if matches!(&route, Route::Cloudflare { .. }) {
        if token_stdin {
            let mut value = String::new();
            std::io::stdin()
                .read_to_string(&mut value)
                .map_err(|e| e.to_string())?;
            Some(value.trim().to_string())
        } else {
            std::env::var("COLLIE_PACK_CLOUDFLARE_TOKEN").ok()
        }
    } else {
        None
    };
    if route.uses_ssh() {
        dirs.remote().ensure_ssh_key()?;
    }
    ensure_supervisor(dirs)?;
    route_request(
        dirs,
        Request::SetRoute {
            route,
            cloudflare_token: token,
            endpoint_policy: if allow_external {
                EndpointPolicy::AllowExternal
            } else {
                EndpointPolicy::SelfHostedOnly
            },
        },
    )?;
    println!("Public route saved.");
    Ok(())
}

fn opt<'a>(opts: &HashMap<&'a str, &'a str>, name: &str) -> Result<String, String> {
    opts.get(name)
        .map(|v| (*v).to_string())
        .ok_or_else(|| format!("route set requires {name}"))
}

fn route_request(dirs: &Dirs, req: Request) -> Result<Status, String> {
    let reply = client::request(dirs, &req, Duration::from_secs(25))?;
    if reply.ok {
        reply.status.ok_or("supervisor returned no status".into())
    } else {
        Err(reply.error.unwrap_or_else(|| "route request failed".into()))
    }
}

fn route_check(dirs: &Dirs) -> Result<(), String> {
    ensure_supervisor(dirs)?;
    let reply = client::request(dirs, &Request::CheckRoute, Duration::from_secs(45))?;
    let check: Check = reply_detail(reply)?;
    println!(
        "Pack route observation: {} Phone delivery is separate; use Test my push in Collie IM.",
        check.detail
    );
    if check.reachable && check.subscribers_need_token {
        Ok(())
    } else {
        Err("the expected health and anonymous-denial responses were not both observed".into())
    }
}

fn web_command(dirs: &Dirs, args: &[String]) -> Result<(), String> {
    let mut addr: SocketAddr = "127.0.0.1:18090".parse().unwrap();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--listen" => {
                addr = args
                    .get(i + 1)
                    .ok_or("--listen needs an address")?
                    .parse()
                    .map_err(|_| "invalid listen address")?;
                i += 2;
            }
            "--allow-non-loopback" => {
                return Err(
                    "--allow-non-loopback was removed. Use a loopback --listen address and a local TLS reverse proxy or secure tunnel for remote access."
                        .into(),
                );
            }
            other => return Err(format!("unknown web option {other:?}")),
        }
    }
    if !addr.ip().is_loopback() {
        return Err("the web UI only listens on loopback addresses (127.0.0.1 or ::1)".into());
    }
    let listener = TcpListener::bind(addr).map_err(|e| format!("cannot listen on {addr}: {e}"))?;
    let addr = listener.local_addr().map_err(|e| e.to_string())?;
    let token = make_token()?;
    println!("Web UI: http://{addr}/");
    println!("Session token: {token}");
    println!("Keep this session open. The token grants control of this Pack instance.");
    std::io::stdout().flush().ok();
    const WORKERS: usize = 8;
    const OVERLOAD_QUEUE: usize = 32;
    const OVERLOAD_WORKERS: usize = 2;
    let (pending, accepted) = mpsc::sync_channel::<(TcpStream, Instant)>(WORKERS);
    let overload = start_overload_responders(OVERLOAD_QUEUE, OVERLOAD_WORKERS);
    let accepted = Arc::new(Mutex::new(accepted));
    let dirs = Arc::new(dirs.clone());
    let token = Arc::new(token);
    for _ in 0..WORKERS {
        let (accepted, dirs, token) = (accepted.clone(), dirs.clone(), token.clone());
        thread::spawn(move || loop {
            let connection = accepted.lock().unwrap().recv();
            let Ok((mut stream, deadline)) = connection else {
                return;
            };
            let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
            let _ = serve_http(&mut stream, &dirs, &token, deadline);
        });
    }
    for connection in listener.incoming() {
        match connection {
            Ok(stream) => {
                enqueue_web_connection(
                    &pending,
                    &overload,
                    stream,
                    Instant::now() + Duration::from_secs(10),
                );
            }
            Err(e) => eprintln!("web connection failed: {e}"),
        }
    }
    Ok(())
}

fn start_overload_responders(queue_size: usize, workers: usize) -> mpsc::SyncSender<TcpStream> {
    let (tx, rx) = mpsc::sync_channel::<TcpStream>(queue_size);
    let rx = Arc::new(Mutex::new(rx));
    for _ in 0..workers {
        let rx = rx.clone();
        thread::spawn(move || loop {
            let Ok(stream) = rx.lock().unwrap().recv() else {
                return;
            };
            reject_overloaded_connection(stream);
        });
    }
    tx
}

fn reject_overloaded_connection(mut stream: TcpStream) {
    const MAX_DRAIN_BYTES: usize = 16 * 1024;
    let _ = stream.set_write_timeout(Some(Duration::from_millis(500)));
    let _ = respond(
        &mut stream,
        503,
        "text/plain; charset=utf-8",
        b"service unavailable",
    );
    let _ = stream.flush();
    // Signal EOF on the write half while draining unread request bytes briefly so
    // HTTP clients read the 503 cleanly instead of hitting TCP RST.
    let _ = stream.shutdown(Shutdown::Write);
    let drain_deadline = Instant::now() + Duration::from_millis(250);
    let mut buf = [0u8; 1024];
    let mut drained = 0usize;
    while drained < MAX_DRAIN_BYTES {
        let remaining = drain_deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() || stream.set_read_timeout(Some(remaining)).is_err() {
            break;
        }
        let limit = (MAX_DRAIN_BYTES - drained).min(buf.len());
        match stream.read(&mut buf[..limit]) {
            Ok(0) => break,
            Ok(n) => drained += n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
}

fn enqueue_web_connection(
    pending: &mpsc::SyncSender<(TcpStream, Instant)>,
    overload: &mpsc::SyncSender<TcpStream>,
    stream: TcpStream,
    deadline: Instant,
) {
    if let Err(
        mpsc::TrySendError::Full((stream, _)) | mpsc::TrySendError::Disconnected((stream, _)),
    ) = pending.try_send((stream, deadline))
    {
        let _ = overload.try_send(stream);
    }
}

fn make_token() -> Result<String, String> {
    let mut bytes = [0u8; 32];
    fs::File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut bytes))
        .map_err(|e| e.to_string())?;
    Ok(BASE64
        .encode(bytes)
        .replace('+', "-")
        .replace('/', "_")
        .trim_end_matches('=')
        .to_string())
}

struct HttpRequest {
    method: String,
    path: String,
    headers: HashMap<String, String>,
    body: Vec<u8>,
}

fn read_before(
    stream: &mut TcpStream,
    buffer: &mut [u8],
    deadline: Instant,
) -> Result<usize, String> {
    let remaining = deadline.saturating_duration_since(Instant::now());
    if remaining.is_zero() {
        return Err("HTTP request timed out".into());
    }
    stream
        .set_read_timeout(Some(remaining))
        .map_err(|e| e.to_string())?;
    stream.read(buffer).map_err(|e| e.to_string())
}

fn read_http(stream: &mut TcpStream, deadline: Instant) -> Result<HttpRequest, String> {
    const MAX_HEADERS: usize = 32 * 1024;
    let mut request = Vec::new();
    let mut buffer = [0; 4096];
    let headers_end = loop {
        let start = request.len().saturating_sub(3);
        let received = read_before(stream, &mut buffer, deadline)?;
        if received == 0 {
            return Err("incomplete HTTP headers".into());
        }
        request.extend_from_slice(&buffer[..received]);
        if let Some(end) = request[start..].windows(4).position(|w| w == b"\r\n\r\n") {
            let end = start + end + 4;
            if end <= MAX_HEADERS {
                break end;
            }
        }
        if request.len() >= MAX_HEADERS {
            return Err("HTTP headers too large".into());
        }
    };
    let head = std::str::from_utf8(&request[..headers_end]).map_err(|_| "invalid HTTP headers")?;
    let mut lines = head.split("\r\n");
    let mut start_line = lines.next().ok_or("empty request")?.split_whitespace();
    let method = start_line.next().ok_or("invalid request")?.to_string();
    let path = start_line.next().ok_or("invalid request")?.to_string();
    let mut headers = HashMap::new();
    for line in lines.filter(|l| !l.is_empty()) {
        if let Some((key, value)) = line.split_once(':') {
            let name = key.trim().to_ascii_lowercase();
            if matches!(
                name.as_str(),
                "content-length" | "transfer-encoding" | "authorization"
            ) && headers.contains_key(&name)
            {
                return Err(format!("duplicate {name} header"));
            }
            headers.insert(name, value.trim().to_string());
        }
    }
    if headers.contains_key("transfer-encoding") {
        return Err("transfer encoding is unsupported".into());
    }
    let len = headers
        .get("content-length")
        .map(|l| l.parse::<usize>().map_err(|_| "invalid Content-Length"))
        .transpose()?
        .unwrap_or(0);
    if len > 64 * 1024 {
        return Err("request body too large".into());
    }
    let mut body = request.split_off(headers_end);
    body.truncate(len);
    while body.len() < len {
        let remaining = (len - body.len()).min(buffer.len());
        let received = read_before(stream, &mut buffer[..remaining], deadline)?;
        if received == 0 {
            return Err("incomplete HTTP body".into());
        }
        body.extend_from_slice(&buffer[..received]);
    }
    Ok(HttpRequest {
        method,
        path,
        headers,
        body,
    })
}

fn serve_http(
    stream: &mut TcpStream,
    dirs: &Dirs,
    token: &str,
    deadline: Instant,
) -> Result<(), String> {
    match read_http(stream, deadline) {
        Ok(req) => {
            let result = dispatch_http(&req, dirs, token);
            respond(stream, result.0, result.1, &result.2)
        }
        Err(error) => respond(stream, 400, "text/plain; charset=utf-8", error.as_bytes()),
    }
}

fn is_recovery_http_path(path: &str) -> bool {
    let clean = path.split('?').next().unwrap_or(path);
    clean == "/recovery"
        || clean.starts_with("/recovery/")
        || clean.starts_with("/recovery_")
        || clean == "/api/recovery"
        || clean.starts_with("/api/recovery/")
        || clean.starts_with("/api/recovery_")
}

fn dispatch_http(req: &HttpRequest, dirs: &Dirs, token: &str) -> (u16, &'static str, Vec<u8>) {
    if req.path.starts_with("/api/") {
        let auth = req
            .headers
            .get("authorization")
            .map(String::as_str)
            .unwrap_or("");
        if !constant_eq(auth.strip_prefix("Bearer ").unwrap_or(""), token) {
            return (
                401,
                "application/json; charset=utf-8",
                br#"{"error":"unauthorized"}"#.to_vec(),
            );
        }
        if is_recovery_http_path(&req.path) {
            return (
                403,
                "application/json; charset=utf-8",
                br#"{"error":"remote recovery signing and control are disabled on the headless web server"}"#.to_vec(),
            );
        }
        api_request(req, dirs)
    } else if is_recovery_http_path(&req.path) {
        (
            403,
            "application/json; charset=utf-8",
            br#"{"error":"remote recovery signing and control are disabled on the headless web server"}"#.to_vec(),
        )
    } else if req.method != "GET" {
        (
            405,
            "text/plain; charset=utf-8",
            b"method not allowed".to_vec(),
        )
    } else {
        static_file(&req.path).unwrap_or((404, "text/plain; charset=utf-8", b"not found".to_vec()))
    }
}

fn constant_eq(a: &str, b: &str) -> bool {
    let mut diff = a.len() ^ b.len();
    for i in 0..a.len().max(b.len()) {
        diff |= a.as_bytes().get(i).copied().unwrap_or(0) as usize
            ^ b.as_bytes().get(i).copied().unwrap_or(0) as usize;
    }
    diff == 0
}

fn api_request(req: &HttpRequest, dirs: &Dirs) -> (u16, &'static str, Vec<u8>) {
    let value = match serde_json::from_slice::<Value>(&req.body) {
        Ok(v) => v,
        Err(_) => Value::Null,
    };
    let result: Result<Value, String> = (|| match (req.method.as_str(), req.path.as_str()) {
        ("GET", "/api/status") | ("POST", "/api/supervisor_status") => {
            serde_json::to_value(client::status(dirs).ok()).map_err(|e| e.to_string())
        }
        ("POST", "/api/logs_info") => {
            serde_json::to_value(logs_info(dirs)).map_err(|e| e.to_string())
        }
        ("POST", "/api/start_hosting") => {
            ensure_supervisor(dirs)?;
            Ok(Value::Null)
        }
        ("POST", "/api/stop_hosting") => {
            client::request(dirs, &Request::Stop, Duration::from_secs(5))?;
            Ok(Value::Null)
        }
        ("POST", "/api/set_relay") => serde_json::to_value(route_request(
            dirs,
            Request::SetRelay {
                enabled: value
                    .get("enabled")
                    .and_then(Value::as_bool)
                    .ok_or("enabled is required")?,
            },
        )?)
        .map_err(|e| e.to_string()),
        ("POST", "/api/clear_route") => {
            let expected_identity = value
                .get("expectedIdentity")
                .cloned()
                .map(serde_json::from_value)
                .transpose()
                .map_err(|e| e.to_string())?;
            let request = expected_identity.map_or(Request::ClearRoute, |expected_identity| {
                Request::ClearRouteIf { expected_identity }
            });
            serde_json::to_value(route_request(dirs, request)?).map_err(|e| e.to_string())
        }
        ("POST", "/api/set_route") => {
            let route: Route =
                serde_json::from_value(value.get("route").cloned().ok_or("route is required")?)
                    .map_err(|e| e.to_string())?;
            let token = value
                .get("cloudflareToken")
                .and_then(Value::as_str)
                .map(str::to_owned);
            let policy = value
                .get("endpointPolicy")
                .cloned()
                .map(serde_json::from_value)
                .transpose()
                .map_err(|e| e.to_string())?
                .unwrap_or_default();
            if route.uses_ssh() {
                dirs.remote().ensure_ssh_key()?;
            }
            serde_json::to_value(route_request(
                dirs,
                Request::SetRoute {
                    route,
                    cloudflare_token: token,
                    endpoint_policy: policy,
                },
            )?)
            .map_err(|e| e.to_string())
        }
        ("POST", "/api/check_route") => {
            let reply = client::request(dirs, &Request::CheckRoute, Duration::from_secs(45))?;
            let check: Check = reply_detail(reply)?;
            serde_json::to_value(check).map_err(|e| e.to_string())
        }
        ("POST", "/api/get_phone_link") => {
            let reply = client::request(dirs, &Request::PhoneLink, Duration::from_secs(8))?;
            serde_json::to_value(reply_detail::<PhoneLink>(reply)?).map_err(|e| e.to_string())
        }
        ("POST", "/api/tuns_ssh_key") => {
            serde_json::to_value(dirs.remote().ensure_ssh_key()?).map_err(|e| e.to_string())
        }
        ("POST", "/api/phone_login") => {
            let files = dirs.remote();
            let result = files
                .load()
                .and_then(|_| files.provider_token_value())
                .map(|password| json!({"user":"collie","password":password}));
            Ok(result.unwrap_or(Value::Null))
        }
        ("POST", "/api/import_enrollment") => {
            let encoded = value
                .get("contents_base64")
                .and_then(Value::as_str)
                .ok_or("enrollment content is required")?;
            let data = BASE64
                .decode(encoded)
                .map_err(|_| "invalid enrollment upload")?;
            let copy = enrollment::stage_bytes(&data, &dirs.incoming())?;
            let reply = client::request(
                dirs,
                &Request::ImportEnrollment {
                    path: copy.display().to_string(),
                },
                Duration::from_secs(60),
            );
            let outcome = match reply {
                Ok(r) if r.ok => ImportOutcome::Imported {
                    cleanup_warning: r.cleanup_warning,
                },
                Ok(r) => {
                    let _ = enrollment::remove_copy(&copy);
                    ImportOutcome::Failed {
                        error: r.error.unwrap_or_else(|| "import failed".into()),
                        cleanup_warning: r.cleanup_warning,
                    }
                }
                Err(e) => ImportOutcome::Failed {
                    error: e,
                    cleanup_warning: enrollment::remove_copy(&copy),
                },
            };
            serde_json::to_value(outcome).map_err(|e| e.to_string())
        }
        ("POST", "/api/pairing_create") => {
            #[derive(serde::Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct Create {
                host_label: String,
                ttl_seconds: Option<u16>,
                intent: Option<PairingIntent>,
                account_id: Option<String>,
                request_id: Option<String>,
            }
            let create: Create = serde_json::from_value(value).map_err(|e| e.to_string())?;
            let ttl_seconds = create.ttl_seconds.unwrap_or(300);
            if !(1..=600).contains(&ttl_seconds) {
                return Err("ttlSeconds must be from 1 to 600".into());
            }
            let reply = client::request(
                dirs,
                &Request::PairingCreate {
                    host_label: create.host_label,
                    ttl_seconds,
                    intent: create.intent.unwrap_or_default(),
                    account_id: create.account_id,
                    listen: None,
                    submit_url: None,
                    request_id: create.request_id,
                },
                PAIRING_CREATE_TIMEOUT,
            )?;
            reply_detail(reply)
        }
        ("POST", "/api/enrollment_revoke") => {
            #[derive(serde::Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct Revoke {
                account_id: Option<String>,
                receiver_id: String,
            }
            let revoke: Revoke = serde_json::from_value(value).map_err(|e| e.to_string())?;
            reply_detail(client::request(
                dirs,
                &Request::EnrollmentRevoke {
                    account_id: revoke.account_id,
                    receiver_id: revoke.receiver_id,
                },
                Duration::from_secs(15),
            )?)
        }
        ("POST", "/api/pairing_status") => {
            let session_id = value
                .get("sessionId")
                .and_then(Value::as_str)
                .ok_or("sessionId is required")?
                .to_owned();
            reply_detail(client::request(
                dirs,
                &Request::PairingStatus { session_id },
                Duration::from_secs(10),
            )?)
        }
        ("POST", "/api/pairing_cancel") => {
            // A page that closes while its create is still running only knows the create's request ID.
            let request = match (
                value.get("sessionId").and_then(Value::as_str),
                value.get("requestId").and_then(Value::as_str),
            ) {
                (Some(session_id), None) => Request::PairingCancel {
                    session_id: session_id.to_owned(),
                },
                (None, Some(request_id)) => Request::PairingCancelCreate {
                    request_id: request_id.to_owned(),
                },
                _ => return Err("sessionId or requestId is required".into()),
            };
            reply_detail(client::request(dirs, &request, Duration::from_secs(10))?)
        }
        ("POST", "/api/pairing_submit") => {
            let encoded = value
                .get("requestBase64")
                .and_then(Value::as_str)
                .ok_or("requestBase64 is required")?;
            let bytes = pairing::decode_request_base64(encoded)?;
            reply_detail(client::request(
                dirs,
                &Request::PairingSubmit {
                    request_base64: pairing::encode_request(&bytes),
                },
                Duration::from_secs(60),
            )?)
        }
        _ => Err("unknown API command".into()),
    })();
    match result {
        Ok(value) => (
            200,
            "application/json; charset=utf-8",
            serde_json::to_vec(&value).unwrap_or_else(|_| b"null".to_vec()),
        ),
        Err(error) if error == "unknown API command" => (
            404,
            "application/json; charset=utf-8",
            br#"{"error":"unknown API command"}"#.to_vec(),
        ),
        Err(error) => (
            400,
            "application/json; charset=utf-8",
            serde_json::to_vec(&json!({"error":error})).unwrap_or_default(),
        ),
    }
}

fn static_file(path: &str) -> Option<(u16, &'static str, Vec<u8>)> {
    let (mime, body): (&str, &[u8]) = match path.split('?').next()? {
        "/" | "/index.html" => (
            "text/html; charset=utf-8",
            include_bytes!("../../../ui/index.html"),
        ),
        "/style.css" => (
            "text/css; charset=utf-8",
            include_bytes!("../../../ui/style.css"),
        ),
        "/shared.js" => (
            "text/javascript; charset=utf-8",
            include_bytes!("../../../ui/shared.js"),
        ),
        "/i18n.js" => (
            "text/javascript; charset=utf-8",
            include_bytes!("../../../ui/i18n.js"),
        ),
        "/app.js" => (
            "text/javascript; charset=utf-8",
            include_bytes!("../../../ui/app.js"),
        ),
        "/assets/collie-icon.png" => (
            "image/png",
            include_bytes!("../../../ui/assets/collie-icon.png"),
        ),
        "/assets/manrope.ttf" => ("font/ttf", include_bytes!("../../../ui/assets/manrope.ttf")),
        "/assets/sora.ttf" => ("font/ttf", include_bytes!("../../../ui/assets/sora.ttf")),
        path => (
            "application/json; charset=utf-8",
            translation(path.strip_prefix("/i18n/")?.strip_suffix(".json")?)?,
        ),
    };
    Some((200, mime, body.to_vec()))
}

/// The page's text in one language. `desktop/test/translations.mjs` checks this list.
fn translation(language: &str) -> Option<&'static [u8]> {
    macro_rules! languages {
        ($($name:literal)*) => {
            match language {
                $($name => Some(include_bytes!(concat!("../../../ui/i18n/", $name, ".json"))),)*
                _ => None,
            }
        };
    }
    languages!(
        "ar" "bs" "ca" "cs" "de" "el" "es" "et" "fi" "fr"
        "ga" "gl" "he" "hr" "hu" "id" "it" "ja" "ko" "lt"
        "lv" "nb" "nl" "pa" "pl" "pt" "pt-BR" "ro" "ru" "sr"
        "sv" "ta" "tr" "ug" "uk" "vi" "zh-Hans"
    )
}

fn respond(stream: &mut TcpStream, status: u16, mime: &str, body: &[u8]) -> Result<(), String> {
    let reason = match status {
        200 => "OK",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        503 => "Service Unavailable",
        _ => "Error",
    };
    write!(stream, "HTTP/1.1 {status} {reason}\r\nContent-Type: {mime}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nReferrer-Policy: no-referrer\r\nConnection: close\r\n\r\n", body.len()).map_err(|e| e.to_string())?;
    stream.write_all(body).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{BufRead, BufReader},
        net::{IpAddr, Ipv4Addr},
        os::{
            fd::AsRawFd,
            unix::net::{UnixListener, UnixStream},
        },
        path::PathBuf,
        sync::{
            atomic::{AtomicBool, Ordering},
            Arc,
        },
        thread,
    };

    fn test_status() -> Status {
        let sidecar = pack_core::proto::SidecarStatus {
            state: "stopped".into(),
            pid: None,
            restarts: 0,
            last_exit: None,
            responding: false,
        };
        Status {
            supervisor_pid: 10,
            pairing_host_label: "Test Pack".into(),
            whistle_url: "http://127.0.0.1:18080".into(),
            whistle: sidecar.clone(),
            colliesocket: sidecar,
            enrolled: false,
            relay_enabled: false,
            molly_origin: None,
            molly_incomplete: false,
            local_provider_enabled: false,
            devices: vec![],
            devices_verified: true,
            phone_provider: PhoneProvider::NoActiveDevice,
            remote: None,
            barkup: None,
        }
    }

    fn receive(listener: &UnixListener) -> (UnixStream, Request) {
        let (stream, _) = listener.accept().unwrap();
        let mut line = String::new();
        BufReader::new(stream.try_clone().unwrap())
            .read_line(&mut line)
            .unwrap();
        let request = serde_json::from_str(line.trim()).unwrap();
        (stream, request)
    }

    fn send(stream: &mut UnixStream, reply: Reply) {
        writeln!(stream, "{}", serde_json::to_string(&reply).unwrap()).unwrap();
    }

    fn ok_status() -> Reply {
        Reply {
            ok: true,
            status: Some(test_status()),
            ..Reply::default()
        }
    }

    /// Tests that run `pair start` share the process-wide Ctrl-C flag, so they take turns.
    static PAIR_START: Mutex<()> = Mutex::new(());

    fn dirs_for_test(root: &Path) -> Dirs {
        let dirs = Dirs::new(root.join("data"), root.join("runtime"));
        fs::create_dir_all(&dirs.runtime).unwrap();
        dirs
    }

    #[test]
    fn status_formats_verified_mode_origin_mismatch_and_services() {
        let mut status = test_status();
        status.colliesocket.state = "running".into();
        status.colliesocket.responding = true;
        status.phone_provider = PhoneProvider::DifferentOrigin;
        status.devices.push(pack_core::enrollment::Device {
            account_id: None,
            device_id: Some(3),
            mode: "encrypted_v3".into(),
            enrollment_version: Some(3),
            selected_event_version: Some(3),
            has_control_key: Some(true),
            subscription_epoch: Some(1),
            instance: None,
            endpoint_origin: Some("https://ntfy.example.org".into()),
            active: Some(true),
            ..enrollment::Device::unverified()
        });
        status.remote = Some(pack_core::proto::RemoteStatus {
            route: Route::Url {
                url: "https://push.example.org".into(),
            },
            endpoint_policy: EndpointPolicy::SelfHostedOnly,
            public_url: "https://push.example.org".into(),
            tls_ends: "reverse proxy".into(),
            provider: status.whistle.clone(),
            tunnel: None,
            route_revision: 1,
            supervisor_instance: "test-instance".into(),
            active: true,
            start_error: None,
        });

        let text = status_lines(&status).join("\n");
        assert!(text.contains("enrollment mode verified"));
        assert!(text.contains("Enrollment mode: encrypted_v3"));
        assert!(text.contains("https://ntfy.example.org (mismatch with configured public origin)"));
        assert!(text.contains("CollieSocket: running, ready"));
        assert!(text.contains("Collie Whistle: stopped"));

        let json: Value = serde_json::from_str(&status_json(&status).unwrap()).unwrap();
        assert_eq!(
            json["devices"][0]["endpoint_origin"],
            "https://ntfy.example.org"
        );
        let devices: Value = serde_json::from_str(&devices_json(&status).unwrap()).unwrap();
        assert_eq!(devices["verified"], true);
        assert_eq!(devices["devices"][0]["mode"], "encrypted_v3");
    }

    #[test]
    fn status_without_active_device_does_not_claim_an_enrollment_mode() {
        let text = status_lines(&test_status()).join("\n");
        assert!(text.contains("Relay: no active enrollment"));
        assert!(text.contains("Endpoint origin: no active enrollment"));
    }

    #[test]
    fn pairing_code_offers_the_window_copy_text_and_falls_back_to_the_offer() {
        let transport_2 = r#"{"collie_pairing_transport":2,"signal_provisioning_uuid":"q-_9Zz0aB1cD2eF3gH4iJw==","offer":{"expires_at":1767225600,"host_label":"Home bridge","intent":"pair_bridge","pairing_version":1,"provider_origin":"https://push.example.org","server_public_key":"AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8","session_id":"00000000-0000-4000-8000-000000000001","vapid_public_key":"BAABAgMEBQYHCAkKCwwNDg8QERITFBUWFxgZGhscHR4fICEiIyQlJicoKSorLC0uLzAxMjM0NTY3ODk6Ozw9Pj8"}}"#;
        let shown = pairing_code(transport_2);
        assert!(shown.starts_with("Private and single-use"));
        assert!(shown.contains("\nCopy into Collie IM:\ncollie-pair-2:AgIAAAAA"));
        assert!(!shown.contains("signal_provisioning_uuid"));

        let transport_1 = r#"{"collie_pairing_transport":1,"bridge_device_id":2,"offer":{}}"#;
        assert!(
            pairing_code(transport_1).contains(&format!("\nCopy into Collie IM:\n{transport_1}\n"))
        );
    }

    #[test]
    fn route_set_command_parses_policy_and_reaches_supervisor() {
        let d = tempfile::tempdir().unwrap();
        let dirs = dirs_for_test(d.path());
        let listener = UnixListener::bind(dirs.socket()).unwrap();
        let server = thread::spawn(move || {
            let mut requests = Vec::new();
            for _ in 0..2 {
                let (mut stream, request) = receive(&listener);
                requests.push(request);
                send(&mut stream, ok_status());
            }
            requests
        });

        run_with_dirs(
            [
                "route",
                "set",
                "url",
                "--url",
                "https://push.example.org",
                "--allow-external",
            ]
            .into_iter()
            .map(str::to_string)
            .collect(),
            &dirs,
        )
        .unwrap();
        let requests = server.join().unwrap();
        assert!(matches!(&requests[0], Request::Status));
        assert!(matches!(
            &requests[1],
            Request::SetRoute {
                route: Route::Url { url },
                endpoint_policy: EndpointPolicy::AllowExternal,
                ..
            } if url == "https://push.example.org"
        ));
    }

    /// Run one command against a stand-in supervisor and return what it was asked.
    fn requests_from(args: &[&str], replies: Vec<Reply>) -> (Result<(), String>, Vec<Request>) {
        let d = tempfile::tempdir().unwrap();
        let dirs = dirs_for_test(d.path());
        let listener = UnixListener::bind(dirs.socket()).unwrap();
        let server = thread::spawn(move || {
            let mut requests = Vec::new();
            for reply in replies {
                let (mut stream, request) = receive(&listener);
                requests.push(request);
                send(&mut stream, reply);
            }
            requests
        });
        let result = run_with_dirs(args.iter().map(|a| a.to_string()).collect(), &dirs);
        (result, server.join().unwrap())
    }

    #[test]
    fn switches_send_the_requests_the_window_sends() {
        for (args, on) in [(["relay", "pause"], false), (["relay", "resume"], true)] {
            let (result, requests) = requests_from(&args, vec![ok_status(), ok_status()]);
            result.unwrap();
            assert!(matches!(requests[1], Request::SetRelay { enabled } if enabled == on));
        }
        for (args, on) in [
            (["local-server", "on"], true),
            (["local-server", "off"], false),
        ] {
            let (result, requests) = requests_from(&args, vec![ok_status(), ok_status()]);
            result.unwrap();
            assert!(matches!(requests[1], Request::SetLocalProvider { enabled } if enabled == on));
        }
        let (result, requests) = requests_from(&["molly", "off"], vec![ok_status(), ok_status()]);
        result.unwrap();
        assert!(matches!(
            requests[1],
            Request::SetMolly {
                origin: None,
                parameters: None,
                replace: false
            }
        ));
        let (result, requests) = requests_from(
            &["molly", "on", "--origin", "https://push.example.org"],
            vec![ok_status(), ok_status(), ok_status(), ok_status()],
        );
        result.unwrap();
        assert!(matches!(
            &requests[3],
            Request::SetMolly { origin: Some(origin), parameters: None, replace: false }
                if origin == "https://push.example.org"
        ));
    }

    #[test]
    fn molly_commands_do_not_echo_a_line_given_as_an_argument() {
        let d = tempfile::tempdir().unwrap();
        let dirs = dirs_for_test(d.path());
        let args = ["molly", "connect", "connection add made-up-password"];
        let error = run_with_dirs(args.iter().map(|a| a.to_string()).collect(), &dirs).unwrap_err();
        assert!(error.starts_with("usage:"));
        assert!(!error.contains("made-up-password"));
    }

    #[test]
    fn molly_words_and_status_match_the_window() {
        let mut status = test_status();
        assert_eq!(controls::molly_line(&status), "Molly notifications off");
        assert!(!status_lines(&status).join("\n").contains("Molly"));

        status.molly_origin = Some("https://push.example.org".into());
        assert_eq!(
            controls::molly_line(&status),
            "Molly settings saved. Resume CollieSocket to receive notifications."
        );
        assert!(status_lines(&status)
            .join("\n")
            .contains("CollieSocket: stopped (restarts: 0), paused\nMolly settings saved."));

        status.relay_enabled = true;
        status.colliesocket.responding = true;
        assert_eq!(
            controls::molly_line(&status),
            "Molly notifications on · https://push.example.org"
        );
        assert!(!status_lines(&status).join("\n").contains("paused"));
    }

    #[test]
    fn route_clear_command_reaches_the_supervisor() {
        let d = tempfile::tempdir().unwrap();
        let dirs = dirs_for_test(d.path());
        let listener = UnixListener::bind(dirs.socket()).unwrap();
        let server = thread::spawn(move || {
            let mut requests = Vec::new();
            for _ in 0..2 {
                let (mut stream, request) = receive(&listener);
                requests.push(request);
                send(&mut stream, ok_status());
            }
            requests
        });

        run_with_dirs(vec!["route".into(), "clear".into()], &dirs).unwrap();
        let requests = server.join().unwrap();
        assert!(matches!(&requests[0], Request::Status));
        assert!(matches!(&requests[1], Request::ClearRoute));
    }

    #[test]
    fn pair_cli_start_status_submit_and_cancel_use_the_supervisor() {
        let _turn = PAIR_START.lock().unwrap_or_else(|e| e.into_inner());
        let d = tempfile::tempdir().unwrap();
        let dirs = dirs_for_test(d.path());
        let request_file = d.path().join("sealed-request.json");
        let exact = br#"{"pairing_version":1,"ciphertext":"sealed"}"#;
        fs::write(&request_file, exact).unwrap();
        fs::set_permissions(&request_file, fs::Permissions::from_mode(0o600)).unwrap();
        let listener = UnixListener::bind(dirs.socket()).unwrap();
        let expected = exact.to_vec();
        let server = thread::spawn(move || {
            let mut pair_requests = Vec::new();
            for index in 0..12 {
                let (mut stream, request) = receive(&listener);
                if matches!(index, 0 | 3 | 6 | 8 | 10) {
                    assert!(matches!(request, Request::Status));
                    send(&mut stream, ok_status());
                    continue;
                }
                match (index, &request) {
                    (
                        1,
                        Request::PairingCreate {
                            host_label,
                            ttl_seconds,
                            ..
                        },
                    ) => {
                        assert_eq!(host_label, "Lab Pack");
                        assert_eq!(*ttl_seconds, 25);
                    }
                    (
                        4,
                        Request::PairingCreate {
                            host_label,
                            ttl_seconds,
                            ..
                        },
                    ) => {
                        assert_eq!(host_label, &pairing::default_host_label());
                        assert_eq!(*ttl_seconds, 300);
                    }
                    (2, Request::PairingStatus { session_id }) => assert_eq!(session_id, "s-1"),
                    (5, Request::PairingStatus { session_id }) => assert_eq!(session_id, "s-2"),
                    (7, Request::PairingStatus { session_id }) => assert_eq!(session_id, "s-1"),
                    (9, Request::PairingSubmit { request_base64 }) => {
                        assert_eq!(BASE64.decode(request_base64).unwrap(), expected)
                    }
                    (11, Request::PairingCancel { session_id }) => assert_eq!(session_id, "s-1"),
                    other => panic!("unexpected CLI request {other:?}"),
                }
                pair_requests.push(request);
                let detail = if index == 1 || index == 4 {
                    let session = if index == 1 { "s-1" } else { "s-2" };
                    json!({"offer_json":"{}","offer":{"session_id":session,"expires_at":pairing::unix_now()+50},"payload_json":"{}","size":21,"path":""})
                } else if index == 9 {
                    json!({"receipt_json":"{\"receipt\":true}"})
                } else {
                    json!({"state": if index == 2 || index == 5 { "consumed" } else { "active" }})
                };
                send(
                    &mut stream,
                    Reply {
                        ok: true,
                        detail: Some(detail),
                        ..Reply::default()
                    },
                );
            }
            pair_requests
        });
        run_with_dirs(
            vec![
                "pair".into(),
                "start".into(),
                "--host-label".into(),
                "Lab Pack".into(),
                "--ttl".into(),
                "25".into(),
                "--json".into(),
            ],
            &dirs,
        )
        .unwrap();
        run_with_dirs(vec!["pair".into(), "start".into()], &dirs).unwrap();
        run_with_dirs(vec!["pair".into(), "status".into(), "s-1".into()], &dirs).unwrap();
        run_with_dirs(
            vec![
                "pair".into(),
                "submit".into(),
                "--file".into(),
                request_file.display().to_string(),
            ],
            &dirs,
        )
        .unwrap();
        assert_eq!(
            pair_submit_input(
                &["--stdin".into()],
                &mut std::io::Cursor::new(exact.to_vec())
            )
            .unwrap(),
            exact.to_vec()
        );
        assert_eq!(
            pair_submit_input(&[], &mut std::io::Cursor::new(exact)),
            Ok(exact.to_vec())
        );
        run_with_dirs(vec!["pair".into(), "cancel".into(), "s-1".into()], &dirs).unwrap();
        let requests = server.join().unwrap();
        assert!(matches!(requests[0], Request::PairingCreate { .. }));
        assert!(matches!(requests[1], Request::PairingStatus { .. }));
        assert!(matches!(requests[2], Request::PairingCreate { .. }));
        assert!(matches!(requests[3], Request::PairingStatus { .. }));
        assert!(matches!(requests[4], Request::PairingStatus { .. }));
        assert!(matches!(requests[5], Request::PairingSubmit { .. }));
        assert!(matches!(requests[6], Request::PairingCancel { .. }));
    }

    #[test]
    fn pair_start_ctrl_c_cancels_a_create_still_waiting_for_signal() {
        // The command runs in a child test process whose stderr has no reader, as after a
        // closed terminal: reporting the outcome must not panic.
        const CHILD: &str = "COLLIE_TEST_CLOSED_STDERR";
        if std::env::var_os(CHILD).is_none() {
            let (stderr, peer) = UnixStream::pair().unwrap();
            drop(peer);
            let child = Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "tests::pair_start_ctrl_c_cancels_a_create_still_waiting_for_signal",
                    "--nocapture",
                ])
                .env(CHILD, "1")
                .stderr(Stdio::from(std::os::fd::OwnedFd::from(stderr)))
                .output()
                .unwrap();
            let stdout = String::from_utf8_lossy(&child.stdout);
            assert!(child.status.success(), "{stdout}");
            assert!(stdout.contains("1 passed"), "{stdout}");
            return;
        }
        let _turn = PAIR_START.lock().unwrap_or_else(|e| e.into_inner());
        // "consumed": Signal paired the phone before the cancel arrived.
        for state in ["not_active", "consumed"] {
            let d = tempfile::tempdir().unwrap();
            let dirs = dirs_for_test(d.path());
            let listener = UnixListener::bind(dirs.socket()).unwrap();
            let server = thread::spawn(move || {
                let (mut stream, request) = receive(&listener);
                assert!(matches!(request, Request::Status));
                send(&mut stream, ok_status());
                // Hold the create open, as Pack does while it waits for Signal's first offer.
                let (_create, request) = receive(&listener);
                let Request::PairingCreate {
                    request_id: Some(created),
                    ..
                } = request
                else {
                    panic!("expected a pairing create with a request ID, got {request:?}");
                };
                PAIRING_INTERRUPTED.store(true, Ordering::SeqCst);
                let (mut stream, request) = receive(&listener);
                match request {
                    Request::PairingCancelCreate { request_id } => assert_eq!(request_id, created),
                    other => panic!("expected a create cancel, got {other:?}"),
                }
                send(
                    &mut stream,
                    Reply {
                        ok: true,
                        detail: Some(json!({"request_id": created, "state": state})),
                        ..Reply::default()
                    },
                );
            });
            let started = Instant::now();
            run_with_dirs(vec!["pair".into(), "start".into()], &dirs).unwrap();
            assert!(started.elapsed() < Duration::from_secs(5));
            server.join().unwrap();
        }
    }

    /// Stdout and stderr with no reader, as after a closed terminal, until dropped.
    struct HungUp([libc::c_int; 2]);

    impl HungUp {
        fn new() -> Self {
            let (broken, peer) = UnixStream::pair().unwrap();
            drop(peer);
            let saved = [1, 2].map(|fd| {
                let saved = unsafe { libc::dup(fd) };
                assert!(saved >= 0);
                assert_eq!(unsafe { libc::dup2(broken.as_raw_fd(), fd) }, fd);
                saved
            });
            Self(saved)
        }
    }

    impl Drop for HungUp {
        fn drop(&mut self) {
            for (saved, fd) in self.0.into_iter().zip([1, 2]) {
                unsafe {
                    libc::dup2(saved, fd);
                    libc::close(saved);
                }
            }
        }
    }

    #[test]
    fn pair_start_cancels_the_session_when_the_terminal_stops_taking_output() {
        // A child test process, so that swapping its stdout and stderr touches no other test.
        // --nocapture makes print! and eprintln! reach them, and panic if the code still uses them.
        const CHILD: &str = "COLLIE_TEST_HUNG_UP_TERMINAL";
        if std::env::var_os(CHILD).is_none() {
            let child = Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "tests::pair_start_cancels_the_session_when_the_terminal_stops_taking_output",
                    "--nocapture",
                ])
                .env(CHILD, "1")
                .output()
                .unwrap();
            let stdout = String::from_utf8_lossy(&child.stdout);
            let stderr = String::from_utf8_lossy(&child.stderr);
            assert!(child.status.success(), "{stdout}{stderr}");
            assert!(stdout.contains("1 passed"), "{stdout}{stderr}");
            return;
        }
        let _turn = PAIR_START.lock().unwrap_or_else(|e| e.into_inner());
        // The terminal hangs up, or the --json reader goes away, before the first QR or before a
        // replacement QR in the wait loop.
        for (during_wait, flag) in [
            (false, None),
            (true, None),
            (false, Some("--json")),
            (true, Some("--json")),
        ] {
            let d = tempfile::tempdir().unwrap();
            let dirs = dirs_for_test(d.path());
            let listener = UnixListener::bind(dirs.socket()).unwrap();
            let (hang_up, hung_up) = mpsc::channel();
            if !during_wait {
                hang_up.send(HungUp::new()).unwrap();
            }
            let server = thread::spawn(move || {
                let reply = |stream: &mut UnixStream, detail: Value| {
                    send(
                        stream,
                        Reply {
                            ok: true,
                            detail: Some(detail),
                            ..Reply::default()
                        },
                    )
                };
                let (mut stream, request) = receive(&listener);
                assert!(matches!(request, Request::Status));
                send(&mut stream, ok_status());
                let (mut stream, request) = receive(&listener);
                assert!(matches!(request, Request::PairingCreate { .. }));
                reply(
                    &mut stream,
                    json!({"payload_json":"{}","offer":{"session_id":"s-1","expires_at":pairing::unix_now()+50}}),
                );
                if during_wait {
                    let (mut stream, request) = receive(&listener);
                    assert!(matches!(request, Request::PairingStatus { .. }));
                    hang_up.send(HungUp::new()).unwrap();
                    reply(
                        &mut stream,
                        json!({"state":"active","signal":{"offer_seq":1,"payload_json":"{}"}}),
                    );
                }
                let (mut stream, request) = receive(&listener);
                match request {
                    Request::PairingCancel { session_id } => assert_eq!(session_id, "s-1"),
                    other => panic!("expected a session cancel, got {other:?}"),
                }
                reply(&mut stream, json!({"state":"cancelled"}));
            });
            let args = ["pair", "start"].into_iter().chain(flag);
            let result = run_with_dirs(args.map(str::to_owned).collect(), &dirs);
            // Restores the real stdout and stderr, so that a failure below can be reported.
            drop(hung_up.try_recv());
            result.unwrap();
            server.join().unwrap();
        }
    }

    #[test]
    fn enroll_command_stages_private_copy_and_cleans_up_after_import() {
        let d = tempfile::tempdir().unwrap();
        let dirs = dirs_for_test(d.path());
        let source = d.path().join("source-enrollment.json");
        let contents = br#"{"subscription":{"endpoint":"https://push.example.org/topic?up=1"}}"#;
        fs::write(&source, contents).unwrap();
        let listener = UnixListener::bind(dirs.socket()).unwrap();
        let server = thread::spawn(move || {
            let (mut stream, request) = receive(&listener);
            assert!(matches!(request, Request::Status));
            send(&mut stream, ok_status());

            let (mut stream, request) = receive(&listener);
            let Request::ImportEnrollment { path } = request else {
                panic!("expected enrollment import request");
            };
            let staged = Path::new(&path);
            assert_eq!(fs::read(staged).unwrap(), contents);
            assert_eq!(
                fs::metadata(staged).unwrap().permissions().mode() & 0o777,
                0o600
            );
            fs::remove_file(staged).unwrap();
            send(
                &mut stream,
                Reply {
                    ok: true,
                    ..Reply::default()
                },
            );
            PathBuf::from(path)
        });

        run_with_dirs(vec!["enroll".into(), source.display().to_string()], &dirs).unwrap();
        assert!(!server.join().unwrap().exists());
        assert!(fs::read_dir(dirs.incoming()).unwrap().next().is_none());
    }

    #[test]
    fn check_route_command_reports_only_verified_reachability() {
        let d = tempfile::tempdir().unwrap();
        let dirs = dirs_for_test(d.path());
        let listener = UnixListener::bind(dirs.socket()).unwrap();
        let server = thread::spawn(move || {
            let (mut stream, request) = receive(&listener);
            assert!(matches!(request, Request::Status));
            send(&mut stream, ok_status());
            let (mut stream, request) = receive(&listener);
            assert!(matches!(request, Request::CheckRoute));
            send(
                &mut stream,
                Reply {
                    ok: true,
                    detail: Some(
                        serde_json::to_value(Check {
                            reachable: true,
                            subscribers_need_token: true,
                            detail: "health passed; anonymous subscription rejected".into(),
                            health_result: "healthy".into(),
                            anonymous_result: "whistle_denied_anonymous".into(),
                            route_identity: None,
                            superseded: false,
                        })
                        .unwrap(),
                    ),
                    ..Reply::default()
                },
            );
        });
        run_with_dirs(vec!["check-route".into()], &dirs).unwrap();
        server.join().unwrap();
    }

    #[test]
    fn web_rejects_non_loopback_binding_with_or_without_removed_opt_in() {
        let d = tempfile::tempdir().unwrap();
        let dirs = dirs_for_test(d.path());
        // Reserve the port so a regression fails without opening a network listener.
        let reserved = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("0.0.0.0:{}", reserved.local_addr().unwrap().port());
        let mut args = vec!["--listen".into(), address, "--allow-non-loopback".into()];
        let error = web_command(&dirs, &args).unwrap_err();
        assert!(
            error.contains("--allow-non-loopback was removed"),
            "{error}"
        );

        args.pop();
        let error = web_command(&dirs, &args).unwrap_err();
        assert!(error.contains("only listens on loopback"), "{error}");
        assert!(!dirs.socket().exists());
    }
    #[test]
    fn web_bind_failure_does_not_start_hosting() {
        let dir = tempfile::tempdir().unwrap();
        let dirs = Dirs::new(dir.path().join("data"), dir.path().join("run"));
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap().to_string();
        let error = web_command(&dirs, &["--listen".into(), address]).unwrap_err();

        assert!(error.contains("cannot listen"));
        assert!(!dirs.runtime.exists());
        assert!(!dirs.data.exists());
    }

    #[test]
    fn auth_comparison_requires_exact_token() {
        assert!(constant_eq("secret", "secret"));
        assert!(!constant_eq("secret", "secreT"));
        assert!(!constant_eq("secret", "secretx"));
    }
    #[test]
    fn static_server_contains_same_ui_assets() {
        assert_eq!(
            static_file("/index.html").unwrap().2,
            include_bytes!("../../../ui/index.html")
        );
        assert!(static_file("/../Cargo.toml").is_none());
        let (_, mime, french) = static_file("/i18n/fr.json").expect("French text");
        assert_eq!(mime, "application/json; charset=utf-8");
        assert!(serde_json::from_slice::<Value>(&french)
            .unwrap()
            .is_object());
        assert!(static_file("/i18n/xx.json").is_none());
        let html = std::str::from_utf8(&static_file("/").unwrap().2)
            .unwrap()
            .to_string();
        let js = std::str::from_utf8(include_bytes!("../../../ui/app.js")).unwrap();
        assert!(html.contains("data-capability=\"desktop\""));
        let (_, mime, icon) = static_file("/assets/collie-icon.png").expect("Pack icon");
        assert!(html.contains("src=\"assets/collie-icon.png\""));
        assert_eq!(mime, "image/png");
        assert!(icon.starts_with(b"\x89PNG\r\n\x1a\n"));
        assert!(js.contains("document.body.classList.add('headless')"));
    }
    #[test]
    fn web_api_requires_bearer_auth_before_dispatch() {
        let d = tempfile::tempdir().unwrap();
        let dirs = Dirs::new(d.path().join("data"), d.path().join("runtime"));
        for path in [
            "/api/pairing_create",
            "/api/pairing_status",
            "/api/pairing_cancel",
            "/api/pairing_submit",
            "/api/logs_info",
        ] {
            for authorization in [None, Some("Bearer wrong")] {
                let mut headers = HashMap::new();
                if let Some(value) = authorization {
                    headers.insert("authorization".into(), value.into());
                }
                let request = HttpRequest {
                    method: "POST".into(),
                    path: path.into(),
                    headers,
                    body: b"{}".to_vec(),
                };
                assert_eq!(dispatch_http(&request, &dirs, "expected").0, 401, "{path}");
            }
        }
        assert!(!dirs.socket().exists());
    }

    #[test]
    fn logs_location_is_on_demand_and_behind_web_session_auth() {
        let d = tempfile::tempdir().unwrap();
        let dirs = Dirs::new(d.path().join("data"), d.path().join("runtime"));
        let req = HttpRequest {
            method: "POST".into(),
            path: "/api/logs_info".into(),
            headers: HashMap::from([("authorization".into(), "Bearer expected".into())]),
            body: b"{}".to_vec(),
        };
        let (status, _, body) = dispatch_http(&req, &dirs, "expected");
        assert_eq!(status, 200);
        let value: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(value["source"], "configured_fallback");
        assert_eq!(value["logs_dir"], dirs.logs().display().to_string());
        assert_eq!(value["files"].as_array().unwrap().len(), 6);
        assert!(!dirs.socket().exists());
    }

    #[test]
    fn authenticated_pairing_routes_forward_every_command_and_exact_submit_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let dirs = dirs_for_test(dir.path());
        let listener = UnixListener::bind(dirs.socket()).unwrap();
        let exact = br#"{"pairing_version":1,"ciphertext":"abc"}"#.to_vec();
        let encoded = BASE64.encode(&exact);
        let bad_ttl = HttpRequest {
            method: "POST".into(),
            path: "/api/pairing_create".into(),
            headers: HashMap::from([("authorization".into(), "Bearer expected".into())]),
            body: br#"{"hostLabel":"Test Pack","ttlSeconds":-1}"#.to_vec(),
        };
        assert_eq!(dispatch_http(&bad_ttl, &dirs, "expected").0, 400);
        let too_long_ttl = HttpRequest {
            method: "POST".into(),
            path: "/api/pairing_create".into(),
            headers: HashMap::from([("authorization".into(), "Bearer expected".into())]),
            body: br#"{"hostLabel":"Test Pack","ttlSeconds":601}"#.to_vec(),
        };
        assert_eq!(dispatch_http(&too_long_ttl, &dirs, "expected").0, 400);
        let oversized = HttpRequest {
            method: "POST".into(),
            path: "/api/pairing_submit".into(),
            headers: HashMap::from([("authorization".into(), "Bearer expected".into())]),
            body: serde_json::to_vec(&json!({
                "requestBase64": BASE64.encode(vec![0; pairing::MAX_REQUEST_BYTES + 1])
            }))
            .unwrap(),
        };
        assert_eq!(dispatch_http(&oversized, &dirs, "expected").0, 400);
        let server = thread::spawn(move || {
            for expected in 0..6 {
                let (mut stream, request) = receive(&listener);
                match (expected, request) {
                    (
                        0,
                        Request::PairingCreate {
                            host_label,
                            ttl_seconds,
                            ..
                        },
                    ) => {
                        assert_eq!(host_label, "Test Pack");
                        assert_eq!(ttl_seconds, 45);
                    }
                    (
                        1,
                        Request::PairingCreate {
                            host_label,
                            ttl_seconds,
                            request_id,
                            ..
                        },
                    ) => {
                        assert_eq!(host_label, "Default Pack");
                        assert_eq!(ttl_seconds, 300);
                        assert_eq!(request_id.as_deref(), Some("create-1"));
                    }
                    (2, Request::PairingStatus { session_id }) => {
                        assert_eq!(session_id, "session-1")
                    }
                    (3, Request::PairingCancel { session_id }) => {
                        assert_eq!(session_id, "session-1")
                    }
                    (4, Request::PairingSubmit { request_base64 }) => {
                        assert_eq!(BASE64.decode(request_base64).unwrap(), exact)
                    }
                    (5, Request::PairingCancelCreate { request_id }) => {
                        assert_eq!(request_id, "create-1")
                    }
                    other => panic!("unexpected API request: {other:?}"),
                }
                let detail = if expected == 4 {
                    json!({"receipt_json":"{\"receipt\":true}"})
                } else {
                    json!({"state":"active"})
                };
                send(
                    &mut stream,
                    Reply {
                        ok: true,
                        detail: Some(detail),
                        ..Reply::default()
                    },
                );
            }
        });
        let calls = [
            (
                "/api/pairing_create",
                json!({"hostLabel":"Test Pack","ttlSeconds":45}),
            ),
            (
                "/api/pairing_create",
                json!({"hostLabel":"Default Pack","requestId":"create-1"}),
            ),
            ("/api/pairing_status", json!({"sessionId":"session-1"})),
            ("/api/pairing_cancel", json!({"sessionId":"session-1"})),
            ("/api/pairing_submit", json!({"requestBase64":encoded})),
            ("/api/pairing_cancel", json!({"requestId":"create-1"})),
        ];
        for (path, body) in calls {
            let request = HttpRequest {
                method: "POST".into(),
                path: path.into(),
                headers: HashMap::from([("authorization".into(), "Bearer expected".into())]),
                body: serde_json::to_vec(&body).unwrap(),
            };
            let (status, _, response) = dispatch_http(&request, &dirs, "expected");
            assert_eq!(
                status,
                200,
                "{path}: {}",
                String::from_utf8_lossy(&response)
            );
            if path == "/api/pairing_submit" {
                assert_eq!(
                    serde_json::from_slice::<Value>(&response).unwrap()["receipt_json"],
                    "{\"receipt\":true}"
                );
            }
        }
        server.join().unwrap();
    }

    #[test]
    fn web_serves_the_shared_page_and_authenticates_status_on_the_wire() {
        let dir = tempfile::tempdir().unwrap();
        let dirs = dirs_for_test(dir.path());
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = thread::spawn(move || {
            for _ in 0..4 {
                let (mut stream, _) = listener.accept().unwrap();
                serve_http(
                    &mut stream,
                    &dirs,
                    "expected",
                    Instant::now() + Duration::from_secs(2),
                )
                .unwrap();
            }
            assert!(
                !dirs.socket().exists(),
                "polling must leave stopped services stopped"
            );
        });
        let request = |method: &str, path: &str, auth: &str| {
            let mut stream = TcpStream::connect(addr).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            write!(
                stream,
                "{method} {path} HTTP/1.1\r\nHost: localhost\r\n{auth}\r\n"
            )
            .unwrap();
            let mut response = String::new();
            stream.read_to_string(&mut response).unwrap();
            response
        };
        let page = request("GET", "/", "");
        assert!(page.starts_with("HTTP/1.1 200"));
        assert!(page.ends_with(include_str!("../../../ui/index.html")));
        for auth in ["", "Authorization: Bearer wrong\r\n"] {
            assert!(request("POST", "/api/supervisor_status", auth).starts_with("HTTP/1.1 401"));
        }
        let status = request(
            "POST",
            "/api/supervisor_status",
            "Authorization: Bearer expected\r\n",
        );
        assert!(status.starts_with("HTTP/1.1 200"));
        assert!(status.ends_with("\r\n\r\nnull"));
        server.join().unwrap();
    }

    #[test]
    fn authenticated_route_mutation_reaches_the_supervisor() {
        let d = tempfile::tempdir().unwrap();
        let dirs = Dirs::new(d.path().join("data"), d.path().join("runtime"));
        fs::create_dir_all(&dirs.runtime).unwrap();
        let listener = UnixListener::bind(dirs.socket()).unwrap();
        let saw_mutation = Arc::new(AtomicBool::new(false));
        let observed = saw_mutation.clone();
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut line = String::new();
            BufReader::new(stream.try_clone().unwrap())
                .read_line(&mut line)
                .unwrap();
            let request: Request = serde_json::from_str(line.trim()).unwrap();
            if matches!(request, Request::SetRoute { .. }) {
                observed.store(true, Ordering::SeqCst);
            }
            let reply = Reply {
                ok: true,
                status: Some(test_status()),
                ..Reply::default()
            };
            writeln!(stream, "{}", serde_json::to_string(&reply).unwrap()).unwrap();
        });
        let request = HttpRequest {
            method: "POST".into(),
            path: "/api/set_route".into(),
            headers: HashMap::from([("authorization".into(), "Bearer expected".into())]),
            body: br#"{"route":{"kind":"url","url":"https://push.example.org"},"endpointPolicy":"self_hosted_only"}"#.to_vec(),
        };
        assert_eq!(dispatch_http(&request, &dirs, "expected").0, 200);
        server.join().unwrap();
        assert!(saw_mutation.load(Ordering::SeqCst));
    }
    #[test]
    fn loopback_guard_covers_both_address_families() {
        assert!(IpAddr::V4(Ipv4Addr::LOCALHOST).is_loopback());
        assert!("::1".parse::<IpAddr>().unwrap().is_loopback());
    }

    #[test]
    fn web_server_rejects_recovery_endpoints_with_403() {
        let d = tempfile::tempdir().unwrap();
        let dirs = Dirs::new(d.path().join("data"), d.path().join("runtime"));
        for path in [
            "/api/recovery",
            "/api/recovery_key_info",
            "/api/recovery_keygen",
            "/api/recovery_enroll_receipt",
            "/api/recovery_reachability",
            "/api/recovery_lock",
            "/api/recovery_erase",
            "/api/recovery_status",
            "/api/recovery_cancel",
            "/api/recovery/enroll-receipt",
            "/api/recovery/reachability",
            "/api/recovery/lock",
            "/api/recovery/cancel",
        ] {
            let unauth = HttpRequest {
                method: "POST".into(),
                path: path.into(),
                headers: HashMap::new(),
                body: b"{}".to_vec(),
            };
            assert_eq!(dispatch_http(&unauth, &dirs, "expected").0, 401, "{path}");

            let authed = HttpRequest {
                method: "POST".into(),
                path: path.into(),
                headers: HashMap::from([("authorization".into(), "Bearer expected".into())]),
                body: b"{}".to_vec(),
            };
            let (status, _, body) = dispatch_http(&authed, &dirs, "expected");
            assert_eq!(status, 403, "{path}");
            assert!(
                String::from_utf8_lossy(&body).contains("disabled on the headless web server"),
                "{path}"
            );
        }
        for path in [
            "/recovery",
            "/recovery/enroll-receipt",
            "/recovery/reachability",
            "/recovery/lock",
            "/recovery_status",
            "/recovery_enroll_receipt",
            "/recovery_reachability",
            "/recovery/cancel",
        ] {
            let req = HttpRequest {
                method: "GET".into(),
                path: path.into(),
                headers: HashMap::new(),
                body: Vec::new(),
            };
            assert_eq!(dispatch_http(&req, &dirs, "expected").0, 403, "{path}");
        }
        assert!(!dirs.socket().exists());
    }

    fn signed_phone_receipt(
        dirs: &Dirs,
        acct: &str,
        recv: &str,
        install: &str,
        generation: u64,
    ) -> (Vec<u8>, String) {
        let key_info = recovery::key_info(dirs).unwrap().unwrap();

        let (dev_seed, dev_pk) = colliesocket_recovery::generate_keypair();
        let ctrl_pk_vec =
            colliesocket_recovery::b64url_decode_canonical(&key_info.public_key).unwrap();
        let ctrl_pk: [u8; colliesocket_recovery::PUBLIC_KEY_BYTES] =
            ctrl_pk_vec.try_into().unwrap();
        let transcript = colliesocket_recovery::encode_receipt_transcript(
            &colliesocket_recovery::parse_uuidv4(acct).unwrap(),
            &colliesocket_recovery::parse_uuidv4(recv).unwrap(),
            "collieim-android",
            &colliesocket_recovery::parse_uuidv4(install).unwrap(),
            generation,
            &ctrl_pk,
            true,
            true,
            "armed",
        )
        .unwrap();
        let sig = colliesocket_recovery::sign_bytes(&dev_seed, &transcript).unwrap();
        let receipt_json = serde_json::to_vec_pretty(&serde_json::json!({
            "protocol": colliesocket_recovery::PROTOCOL_DISCRIMINANT,
            "account_id": acct,
            "receiver_id": recv,
            "product": "collieim-android",
            "installation_id": install,
            "enrollment_generation": generation,
            "controller_public_key": key_info.public_key,
            "device_public_key": colliesocket_recovery::b64url_encode(&dev_pk),
            "device_signature": colliesocket_recovery::b64url_encode(&sig),
            "erase_allowed": true,
            "erase_after_unlink_consented": true,
            "reachability": "armed",
            "capabilities": [colliesocket_recovery::PROTOCOL_DISCRIMINANT],
            "label": "Pixel 9"
        }))
        .unwrap();

        let fingerprint = colliesocket_recovery::public_key_fingerprint(&dev_pk);
        (receipt_json, fingerprint)
    }

    #[test]
    fn recovery_cli_keygen_fingerprint_lock_erase_status_and_cancel() {
        let d = tempfile::tempdir().unwrap();
        let dirs = dirs_for_test(d.path());
        let fake = d.path().join("colliesocket");
        let acct = "11111111-1111-4111-8111-111111111111";
        let recv = "33333333-3333-4333-8333-333333333333";
        let install = "55555555-5555-4555-8555-555555555555";
        let cmd_id = "66666666-6666-4666-8666-666666666666";
        let script = format!(
            r#"if [ "$3" = enrollment ] && [ "$4" = status ]; then
  printf '{{"enrollments":[{{"account_id":"{acct}","device_id":2,"receiver_id":"{recv}","label":"Pixel 9","mode":"encrypted_v4","active":true,"state":"active","endpoint_origin":"https://push.example.org"}}]}}'
  exit 0
fi
if [ "$3" = recovery ] && [ "$4" = relay ]; then
  cat >/dev/null
  printf '{{"command_id":"{cmd_id}","account_id":"{acct}","receiver_id":"{recv}","action":"lock","delivery_mode":"bounded_ttl","expires_at":1766303600,"state":"accepted_by_provider","http_status":202,"device_receipt_verified":false}}'
  exit 0
fi
if [ "$3" = recovery ] && [ "$4" = status ]; then
  printf '{{"command_id":"%s","state":"unknown","device_receipt_verified":false}}' "$6"
  exit 0
fi
if [ "$3" = recovery ] && [ "$4" = cancel ]; then
  printf '{{"command_id":"%s","cancelled_on_relay":true,"device_cancelled_verified":false,"warning":"cancellation_is_best_effort_until_device_commits"}}' "$6"
  exit 0
fi
exit 1"#
        );
        std::fs::write(&fake, format!("#!/bin/sh\n{script}\n")).unwrap();
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
        let bins = Bins {
            colliesocket: fake,
            ..Bins::runtime_tools()
        };

        // Reject --passphrase CLI flag.
        assert!(recovery_command_with_input(
            &dirs,
            &bins,
            &[
                "keygen".into(),
                "--passphrase".into(),
                "should-not-allow".into()
            ],
            Some(&mut b"pass\n".as_slice()),
        )
        .is_err());

        // Keygen with --passphrase-stdin.
        recovery_command_with_input(
            &dirs,
            &bins,
            &[
                "keygen".into(),
                "--passphrase-stdin".into(),
                "--json".into(),
            ],
            Some(&mut b"correct-horse-passphrase\n".as_slice()),
        )
        .unwrap();
        recovery_command(&dirs, &bins, &["fingerprint".into()]).unwrap();

        let (receipt, _) = signed_phone_receipt(&dirs, acct, recv, install, 1);
        recovery::save_verified_recovery_receipt(&dirs, &receipt).unwrap();
        // Wrong passphrase rejected cleanly.
        assert!(recovery_command_with_input(
            &dirs,
            &bins,
            &[
                "lock".into(),
                "--product".into(),
                "collieim-android".into(),
                "--installation-id".into(),
                install.into(),
                "--generation".into(),
                "1".into(),
                "--passphrase-stdin".into(),
            ],
            Some(&mut b"wrong-passphrase\n".as_slice()),
        )
        .is_err());

        // Correct passphrase lock succeeds.
        recovery_command_with_input(
            &dirs,
            &bins,
            &[
                "lock".into(),
                "--product".into(),
                "collieim-android".into(),
                "--installation-id".into(),
                install.into(),
                "--generation".into(),
                "1".into(),
                "--ttl".into(),
                "3600".into(),
                "--passphrase-stdin".into(),
                "--json".into(),
            ],
            Some(&mut b"correct-horse-passphrase\n".as_slice()),
        )
        .unwrap();

        // Lock with until_reconnect rejected.
        assert!(recovery_command_with_input(
            &dirs,
            &bins,
            &[
                "lock".into(),
                "--product".into(),
                "collieim-android".into(),
                "--installation-id".into(),
                install.into(),
                "--generation".into(),
                "1".into(),
                "--delivery-mode".into(),
                "until_reconnect".into(),
                "--passphrase-stdin".into(),
            ],
            Some(&mut b"correct-horse-passphrase\n".as_slice()),
        )
        .is_err());

        // Erase with until_reconnect + --ttl rejected.
        assert!(recovery_command_with_input(
            &dirs,
            &bins,
            &[
                "erase".into(),
                "--product".into(),
                "collieim-android".into(),
                "--installation-id".into(),
                install.into(),
                "--generation".into(),
                "1".into(),
                "--delivery-mode".into(),
                "until_reconnect".into(),
                "--ttl".into(),
                "3600".into(),
                "--confirm".into(),
                "Pixel 9".into(),
                "--passphrase-stdin".into(),
            ],
            Some(&mut b"correct-horse-passphrase\n".as_slice()),
        )
        .is_err());

        // Erase with wrong confirm rejected.
        assert!(recovery_command_with_input(
            &dirs,
            &bins,
            &[
                "erase".into(),
                "--product".into(),
                "collieim-android".into(),
                "--installation-id".into(),
                install.into(),
                "--generation".into(),
                "1".into(),
                "--confirm".into(),
                "wrong".into(),
                "--passphrase-stdin".into(),
            ],
            Some(&mut b"correct-horse-passphrase\n".as_slice()),
        )
        .is_err());

        // Erase with until_reconnect and matching confirm succeeds.
        recovery_command_with_input(
            &dirs,
            &bins,
            &[
                "erase".into(),
                "--product".into(),
                "collieim-android".into(),
                "--installation-id".into(),
                install.into(),
                "--generation".into(),
                "1".into(),
                "--delivery-mode".into(),
                "until_reconnect".into(),
                "--confirm".into(),
                "Pixel 9".into(),
                "--passphrase-stdin".into(),
            ],
            Some(&mut b"correct-horse-passphrase\n".as_slice()),
        )
        .unwrap();

        recovery_command(
            &dirs,
            &bins,
            &["status".into(), "--command-id".into(), cmd_id.into()],
        )
        .unwrap();
        recovery_command(
            &dirs,
            &bins,
            &["cancel".into(), "--command-id".into(), cmd_id.into()],
        )
        .unwrap();
    }

    #[test]
    fn recovery_cli_enroll_receipt_and_reachability() {
        let d = tempfile::tempdir().unwrap();
        let dirs = dirs_for_test(d.path());
        let missing_bins = Bins {
            colliesocket: d.path().join("missing-colliesocket"),
            ..Bins::runtime_tools()
        };

        recovery_command_with_input(
            &dirs,
            &missing_bins,
            &["keygen".into(), "--passphrase-stdin".into()],
            Some(&mut b"correct-horse-passphrase\n".as_slice()),
        )
        .unwrap();
        let acct = "11111111-1111-4111-8111-111111111111";
        let recv = "33333333-3333-4333-8333-333333333333";
        let install = "55555555-5555-4555-8555-555555555555";
        let (receipt_json, fingerprint) = signed_phone_receipt(&dirs, acct, recv, install, 2);
        // Missing or conflicting input flags must be rejected.
        assert!(recovery_command_with_input(
            &dirs,
            &missing_bins,
            &["enroll-receipt".into()],
            None,
        )
        .is_err());
        assert!(recovery_command_with_input(
            &dirs,
            &missing_bins,
            &[
                "enroll-receipt".into(),
                "--device-fingerprint".into(),
                fingerprint.clone(),
                "--receipt-file".into(),
                d.path().join("r.json").display().to_string(),
                "--stdin".into(),
            ],
            Some(&mut receipt_json.as_slice()),
        )
        .is_err());

        for args in [
            vec!["enroll-receipt".into(), "--stdin".into()],
            vec![
                "enroll-receipt".into(),
                "--stdin".into(),
                "--device-fingerprint".into(),
                "wrong".into(),
            ],
        ] {
            let err = recovery_command_with_input(
                &dirs,
                &missing_bins,
                &args,
                Some(&mut receipt_json.as_slice()),
            )
            .unwrap_err();
            assert!(err.contains("fingerprint"));
            assert!(!recovery::has_consented_unlinked_erase_grant(&dirs, acct, recv).unwrap());
        }
        // --stdin saves locally without invoking colliesocket when relay config is absent.
        recovery_command_with_input(
            &dirs,
            &missing_bins,
            &[
                "enroll-receipt".into(),
                "--device-fingerprint".into(),
                fingerprint.clone(),
                "--stdin".into(),
                "--json".into(),
            ],
            Some(&mut receipt_json.as_slice()),
        )
        .unwrap();
        assert!(recovery::has_consented_unlinked_erase_grant(&dirs, acct, recv).unwrap());

        // --receipt-file forwards to `colliesocket recovery confirm-grant --stdin` when relay config exists.
        assert!(recovery::revoke_local_recovery_grant(&dirs, acct, recv).unwrap());
        fs::create_dir_all(dirs.colliesocket_dir()).unwrap();
        fs::write(
            dirs.colliesocket_config(),
            pack_core::supervisor::default_colliesocket_config(&dirs, &Settings::default()),
        )
        .unwrap();
        let receipt_file = d.path().join("receipt.json");
        fs::write(&receipt_file, &receipt_json).unwrap();

        let forwarded = d.path().join("forwarded.json");
        let fake = d.path().join("colliesocket");
        fs::write(
            &fake,
            format!(
                r#"#!/bin/sh
if [ "$3" = recovery ] && [ "$4" = confirm-grant ] && [ "$5" = --stdin ]; then
  cat > "{out}"
  printf '{{"protocol":"remote-control/v1","account_id":"{acct}","receiver_id":"{recv}","grant_revision":1,"status":"confirmed"}}'
  exit 0
fi
exit 1
"#,
                out = forwarded.display(),
            ),
        )
        .unwrap();
        fs::set_permissions(&fake, fs::Permissions::from_mode(0o755)).unwrap();
        let relay_bins = Bins {
            colliesocket: fake,
            ..Bins::runtime_tools()
        };

        recovery_command_with_input(
            &dirs,
            &relay_bins,
            &[
                "enroll-receipt".into(),
                "--device-fingerprint".into(),
                fingerprint.clone(),
                "--receipt-file".into(),
                receipt_file.display().to_string(),
            ],
            None,
        )
        .unwrap();
        assert_eq!(fs::read(&forwarded).unwrap(), receipt_json);
        assert!(recovery::has_consented_unlinked_erase_grant(&dirs, acct, recv).unwrap());

        assert!(
            recovery_command_with_input(&dirs, &relay_bins, &["reachability".into()], None)
                .is_err()
        );
        // Require both target identifiers for either origin form.
        recovery_command_with_input(
            &dirs,
            &relay_bins,
            &[
                "reachability".into(),
                "--account-id".into(),
                acct.into(),
                "--receiver-id".into(),
                recv.into(),
                "--json".into(),
            ],
            None,
        )
        .unwrap();
        recovery_command_with_input(
            &dirs,
            &relay_bins,
            &[
                "reachability".into(),
                "--account-id".into(),
                acct.into(),
                "--receiver-id".into(),
                recv.into(),
                "--origin".into(),
                "https://push.example.org".into(),
            ],
            None,
        )
        .unwrap();
    }

    #[test]
    fn http_rejects_duplicate_framing_and_authorization_headers_with_400() {
        let d = tempfile::tempdir().unwrap();
        let dirs = dirs_for_test(d.path());
        for raw in [
            "POST /api/status HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer secret\r\nContent-Length: 2\r\nContent-Length: 2\r\n\r\n{}",
            "POST /api/status HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer secret\r\nTransfer-Encoding: chunked\r\nTransfer-Encoding: identity\r\n\r\n",
            "GET /api/status HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer a\r\nAuthorization: Bearer b\r\n\r\n",
        ] {
            let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
            let addr = listener.local_addr().unwrap();
            let mut client = TcpStream::connect(addr).unwrap();
            let (mut server, _) = listener.accept().unwrap();
            client.write_all(raw.as_bytes()).unwrap();
            client.shutdown(std::net::Shutdown::Write).unwrap();
            serve_http(
                &mut server,
                &dirs,
                "secret",
                Instant::now() + Duration::from_secs(2),
            )
            .unwrap();
            drop(server);
            let mut response = String::new();
            client.read_to_string(&mut response).unwrap();
            assert!(
                response.starts_with("HTTP/1.1 400 Bad Request\r\n"),
                "expected 400 for duplicate header, got: {response}"
            );
            assert!(response.contains("Connection: close\r\n"));
        }
    }

    #[test]
    fn http_returns_503_when_worker_queue_is_saturated() {
        let (pending, _rx) = mpsc::sync_channel::<(TcpStream, Instant)>(1);
        let overload = start_overload_responders(4, 1);
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let addr = listener.local_addr().unwrap();

        let _c1 = TcpStream::connect(addr).unwrap();
        let (s1, _) = listener.accept().unwrap();
        enqueue_web_connection(
            &pending,
            &overload,
            s1,
            Instant::now() + Duration::from_secs(10),
        );

        let mut c2 = TcpStream::connect(addr).unwrap();
        c2.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        // Send a real HTTP GET request without closing the client write half first;
        // unread request bytes must be drained so the client receives clean EOF, not RST.
        let padding = "x".repeat(1024);
        write!(
            c2,
            "GET / HTTP/1.1\r\nHost: 127.0.0.1\r\nUser-Agent: test-client\r\nX-Pad: {padding}\r\n\r\n"
        )
        .unwrap();
        c2.flush().unwrap();

        let (s2, _) = listener.accept().unwrap();
        enqueue_web_connection(
            &pending,
            &overload,
            s2,
            Instant::now() + Duration::from_secs(10),
        );

        let mut response = String::new();
        c2.read_to_string(&mut response)
            .expect("client should read complete 503 cleanly to EOF without ConnectionReset");
        assert!(
            response.starts_with("HTTP/1.1 503 Service Unavailable\r\n"),
            "expected 503 when saturated, got: {response}"
        );
        assert!(response.contains("Connection: close\r\n"));
        assert!(response.ends_with("\r\n\r\nservice unavailable"));
    }

    #[test]
    fn healthcheck_fails_cleanly_without_spawning_daemon_when_socket_missing() {
        let d = tempfile::tempdir().unwrap();
        let dirs = dirs_for_test(d.path());
        assert!(!dirs.socket().exists());
        assert_eq!(
            probe_health(&dirs, Duration::from_millis(200)),
            Err("unavailable")
        );
        let err = run_with_dirs(vec!["healthcheck".into()], &dirs).unwrap_err();
        assert_eq!(err, "unavailable");
        assert!(
            !dirs.socket().exists(),
            "healthcheck must never auto-start a daemon"
        );
    }

    #[test]
    fn healthcheck_returns_minimal_ok_without_leaking_account_or_device_data() {
        let d = tempfile::tempdir().unwrap();
        let dirs = dirs_for_test(d.path());
        let listener = UnixListener::bind(dirs.socket()).unwrap();
        let handle = thread::spawn(move || {
            let (mut stream, req) = receive(&listener);
            assert!(matches!(req, Request::Ping));
            send(
                &mut stream,
                Reply {
                    ok: true,
                    ..Reply::default()
                },
            );
        });
        let output = probe_health(&dirs, Duration::from_secs(2)).unwrap();
        handle.join().unwrap();
        assert_eq!(output, "ok");
    }

    #[test]
    fn healthcheck_rejects_unexpected_status_payload() {
        let d = tempfile::tempdir().unwrap();
        let dirs = dirs_for_test(d.path());
        let listener = UnixListener::bind(dirs.socket()).unwrap();
        let handle = thread::spawn(move || {
            let (mut stream, req) = receive(&listener);
            assert!(matches!(req, Request::Ping));
            send(
                &mut stream,
                Reply {
                    ok: true,
                    status: Some(test_status()),
                    ..Reply::default()
                },
            );
        });
        assert_eq!(
            probe_health(&dirs, Duration::from_secs(2)),
            Err("unhealthy")
        );
        handle.join().unwrap();
    }

    #[test]
    fn healthcheck_times_out_when_supervisor_is_unresponsive() {
        let d = tempfile::tempdir().unwrap();
        let dirs = dirs_for_test(d.path());
        let listener = UnixListener::bind(dirs.socket()).unwrap();
        let hold = thread::spawn(move || {
            let (_stream, _) = listener.accept().unwrap();
            thread::sleep(Duration::from_millis(500));
        });
        let started = Instant::now();
        assert_eq!(
            probe_health(&dirs, Duration::from_millis(150)),
            Err("unavailable")
        );
        assert!(started.elapsed() < Duration::from_secs(2));
        hold.join().unwrap();
    }
}
