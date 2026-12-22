//! A one-use display for Collie's existing Signal linking QR. No supervisor, files or public route.
use rustls::{ServerConfig, ServerConnection, StreamOwned};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    io::{Read, Write},
    net::{Ipv4Addr, TcpListener, TcpStream},
    sync::{mpsc, Arc, Mutex},
    time::{Duration, Instant},
};

const LIFETIME: Duration = Duration::from_secs(120);
const EXPIRED: &str = "The code expired. Start again in Collie Pack.";

fn sha256_hex(data: impl AsRef<[u8]>) -> String {
    Sha256::digest(data)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

// Match Pack's existing ring TLS backend on every desktop platform.
#[allow(deprecated)]
fn provider() -> Arc<rustls::crypto::CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

#[derive(Default)]
pub struct Mirror(Mutex<Option<Session>>);

struct Session {
    id: String,
    received: mpsc::Receiver<(Code, Instant)>,
    _cancel_on_drop: mpsc::Sender<()>,
}

#[derive(Serialize)]
pub struct Code {
    size: i32,
    path: String,
    check: Option<String>,
}

fn code(text: &str) -> Result<Code, String> {
    let (size, path) = pack_core::pairing::offer_path(text)?;
    Ok(Code {
        size,
        path,
        check: None,
    })
}

#[derive(Serialize)]
pub struct Offer {
    id: String,
    qr: Code,
    seconds: u64,
    #[cfg(test)]
    #[serde(skip)]
    fixture: (String, rustls::pki_types::CertificateDer<'static>),
}

#[tauri::command]
pub fn mirror_hosts() -> Result<Vec<(Ipv4Addr, String)>, String> {
    let mut hosts: Vec<_> = if_addrs::get_if_addrs()
        .map_err(|_| "Couldn’t read this computer’s network addresses.")?
        .into_iter()
        .filter_map(|interface| match interface.ip() {
            std::net::IpAddr::V4(ip) if ip.is_private() => Some((ip, interface.name)),
            _ => None,
        })
        .collect();
    hosts.sort();
    hosts.dedup_by_key(|entry| entry.0);
    Ok(hosts)
}

#[tauri::command]
pub fn mirror_start(state: tauri::State<'_, Mirror>, host: Ipv4Addr) -> Result<Offer, String> {
    if !mirror_hosts()?.iter().any(|entry| entry.0 == host) {
        return Err("Choose a private address on this computer.".into());
    }
    let mut active = state.0.lock().unwrap();
    let (offer, session) = start(host, LIFETIME)?;
    *active = Some(session);
    Ok(offer)
}

fn start(host: Ipv4Addr, lifetime: Duration) -> Result<(Offer, Session), String> {
    let failure = "Couldn’t start a private connection. Check your network and try again.";
    let listener = TcpListener::bind((host, 0)).map_err(|_| failure)?;
    listener.set_nonblocking(true).map_err(|_| failure)?;
    let port = listener.local_addr().map_err(|_| failure)?.port();
    let cert = rcgen::generate_simple_self_signed(vec![host.to_string()]).map_err(|_| failure)?;
    let pin = sha256_hex(cert.cert.der());
    let config = ServerConfig::builder_with_provider(provider())
        .with_safe_default_protocol_versions()
        .map_err(|_| failure)?
        .with_no_client_auth()
        .with_single_cert(
            vec![cert.cert.der().clone()],
            rustls::pki_types::PrivatePkcs8KeyDer::from(cert.signing_key.serialize_der()).into(),
        )
        .map_err(|_| failure)?;
    let mut secret = [0u8; 32];
    getrandom::fill(&mut secret).map_err(|_| failure)?;
    let token = sha256_hex(secret);
    let id = getrandom::u64().map_err(|_| failure)?.to_string();
    let uri = format!("collie-mirror://v1?host={host}&port={port}&pin={pin}&token={token}");
    let qr = code(&uri)?;
    let (tx, received) = mpsc::channel();
    let (cancel, stopped) = mpsc::channel();
    let until = Instant::now() + lifetime;
    std::thread::Builder::new()
        .name("link-display".into())
        .spawn(move || {
            let config = Arc::new(config);
            let live = || {
                Instant::now() < until
                    && matches!(stopped.try_recv(), Err(mpsc::TryRecvError::Empty))
            };
            // Keep a stalled handshake from blocking the phone, without spawning
            // workers or giving more than one connection an acknowledgement.
            let mut peers = Vec::new();
            while live() {
                if peers.len() < 4 {
                    match listener.accept() {
                        Ok((socket, peer)) if peer.ip().is_loopback()
                            || matches!(peer.ip(), std::net::IpAddr::V4(ip) if ip.is_private()) => {
                            if let Some(peer) = Peer::new(socket, &config) {
                                peers.push(peer);
                            }
                        }
                        Ok(_) => {}
                        Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {}
                        Err(_) => break,
                    }
                }
                let mut i = 0;
                while i < peers.len() {
                    match peers[i].step(&token, live) {
                        Ok(Some(qr)) => {
                            let _ = tx.send((qr, Instant::now() + Duration::from_secs(40)));
                            return;
                        }
                        Ok(None) => i += 1,
                        Err(()) => { peers.swap_remove(i); }
                    }
                }
                std::thread::sleep(Duration::from_millis(15));
            }
        })
        .map_err(|_| failure)?;
    Ok((
        Offer {
            id: id.clone(),
            qr,
            seconds: lifetime.as_secs(),
            #[cfg(test)]
            fixture: (uri, cert.cert.der().clone()),
        },
        Session {
            id,
            received,
            _cancel_on_drop: cancel,
        },
    ))
}

fn linking_code(text: &str) -> Option<Code> {
    if !text.starts_with("sgnl://linkdevice?")
        || !text.bytes().all(|b| b.is_ascii_graphic())
        || text.contains('#')
    {
        return None;
    }
    let url = url::Url::parse(text).ok()?;
    let mut keys = std::collections::HashSet::new();
    for (name, value) in url.query_pairs() {
        if !matches!(name.as_ref(), "uuid" | "pub_key" | "capabilities")
            || value.is_empty()
            || !keys.insert(name)
        {
            return None;
        }
    }
    if !keys.contains("uuid") || !keys.contains("pub_key") {
        return None;
    }
    let mut qr = code(text).ok()?;
    qr.check = Some(sha256_hex(text.as_bytes())[..8].to_owned());
    Some(qr)
}

struct Peer {
    tls: StreamOwned<ServerConnection, TcpStream>,
    deadline: Instant,
    request: Vec<u8>,
}

impl Peer {
    fn new(socket: TcpStream, config: &Arc<ServerConfig>) -> Option<Self> {
        socket.set_nonblocking(true).ok()?;
        Some(Self {
            tls: StreamOwned::new(ServerConnection::new(config.clone()).ok()?, socket),
            deadline: Instant::now() + Duration::from_secs(6),
            request: Vec::new(),
        })
    }

    fn step(&mut self, token: &str, live: impl Fn() -> bool) -> Result<Option<Code>, ()> {
        if Instant::now() >= self.deadline {
            return Err(());
        }
        let mut buf = [0; 1024];
        match self.tls.read(&mut buf) {
            Ok(0) => return Err(()),
            Ok(n) => self.request.extend_from_slice(&buf[..n]),
            Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => return Ok(None),
            Err(_) => return Err(()),
        }
        if self.request.len() > 1024 {
            return Err(());
        }
        if self.request.len() <= token.len() + 1 {
            return Ok(None);
        }
        let body = self
            .request
            .strip_prefix(token.as_bytes())
            .and_then(|b| b.strip_prefix(b"\n"))
            .ok_or(())?;
        let Some(line) = body.strip_suffix(b"\n") else {
            return Ok(None);
        };
        let qr = linking_code(std::str::from_utf8(line).map_err(|_| ())?).ok_or(())?;
        if !live() {
            return Err(());
        }
        self.tls.write_all(b"OK\n").map_err(|_| ())?;
        self.tls.flush().map_err(|_| ())?;
        Ok(Some(qr))
    }
}

#[derive(Serialize)]
pub struct Display {
    #[serde(flatten)]
    qr: Code,
    remaining_ms: u64,
}

fn poll(
    received: &mpsc::Receiver<(Code, Instant)>,
    now: Instant,
) -> Result<Option<Display>, String> {
    match received.try_recv() {
        Ok((qr, deadline)) if deadline > now => Ok(Some(Display {
            qr,
            remaining_ms: deadline.duration_since(now).as_millis() as u64,
        })),
        Err(mpsc::TryRecvError::Empty) => Ok(None),
        _ => Err(EXPIRED.into()),
    }
}

#[tauri::command]
pub fn mirror_poll(state: tauri::State<'_, Mirror>, id: String) -> Result<Option<Display>, String> {
    let mut active = state.0.lock().unwrap();
    let session = active.as_ref().filter(|s| s.id == id).ok_or(EXPIRED)?;
    let result = poll(&session.received, Instant::now());
    if !matches!(result, Ok(None)) {
        *active = None;
    }
    result
}

#[tauri::command]
pub fn mirror_stop(state: tauri::State<'_, Mirror>, id: String) {
    let mut active = state.0.lock().unwrap();
    if active.as_ref().is_some_and(|s| s.id == id) {
        *active = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustls::{ClientConfig, ClientConnection, RootCertStore};
    use std::collections::HashMap;

    const LINK: &str =
        "sgnl://linkdevice?uuid=one%2Btwo&pub_key=example%3D&capabilities=backup5,nopni,nopni2";

    #[test]
    fn only_a_linking_qr_can_be_displayed() {
        for invalid in [
            "https://example.test",
            "sgnl://linkdevice?uuid=x",
            "sgnl://linkdevice?uuid=x&pub_key=y&uuid=z",
            "sgnl://linkdevice?uuid=x&pub_key=y\nextra",
        ] {
            assert!(linking_code(invalid).is_none());
        }
    }

    #[test]
    fn local_tls_transfer_is_pinned_and_one_use() {
        let (offer, session) = start(Ipv4Addr::LOCALHOST, LIFETIME).unwrap();
        let (uri, cert) = offer.fixture;
        let url = url::Url::parse(&uri).unwrap();
        let fields: HashMap<_, _> = url.query_pairs().collect();
        assert_eq!(fields["pin"], sha256_hex(&cert));
        assert_eq!(fields["token"].len(), 64);
        let mut roots = RootCertStore::empty();
        roots.add(cert).unwrap();
        let config = Arc::new(
            ClientConfig::builder_with_provider(provider())
                .with_safe_default_protocol_versions()
                .unwrap()
                .with_root_certificates(roots)
                .with_no_client_auth(),
        );
        let addr = (Ipv4Addr::LOCALHOST, fields["port"].parse::<u16>().unwrap());
        let _stalled = TcpStream::connect(addr).unwrap();
        for token in [&"0".repeat(64), fields["token"].as_ref()] {
            let socket = TcpStream::connect(addr).unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            let client = ClientConnection::new(config.clone(), Ipv4Addr::LOCALHOST.into()).unwrap();
            let mut tls = StreamOwned::new(client, socket);
            writeln!(tls, "{token}\n{LINK}").unwrap();
            let mut ack = [0; 3];
            if token == fields["token"] {
                tls.read_exact(&mut ack).unwrap();
                assert_eq!(&ack, b"OK\n");
            } else {
                assert!(tls.read_exact(&mut ack).is_err());
            }
        }
        let display = session
            .received
            .recv_timeout(Duration::from_secs(1))
            .unwrap();
        let (qr, deadline) = display;
        assert!(deadline > Instant::now());
        assert_eq!(qr.path, code(LINK).unwrap().path);
        assert_eq!(qr.check.unwrap(), sha256_hex(LINK)[..8]);
        assert!(matches!(
            session.received.recv_timeout(Duration::from_secs(1)),
            Err(mpsc::RecvTimeoutError::Disconnected)
        ));
        assert!(TcpStream::connect(addr).is_err());
    }

    #[test]
    fn delayed_poll_respects_receipt_time_after_listener_exit() {
        let start = Instant::now();
        for elapsed in [39_999, 40_000] {
            let (tx, rx) = mpsc::channel();
            tx.send((code(LINK).unwrap(), start + Duration::from_secs(40)))
                .unwrap();
            drop(tx);
            let result = poll(&rx, start + Duration::from_millis(elapsed));
            if elapsed == 39_999 {
                assert_eq!(result.unwrap().unwrap().remaining_ms, 1);
            } else {
                assert!(result.is_err());
            }
        }
    }

    #[test]
    fn cancellation_and_expiry_close_the_listener() {
        for lifetime in [Duration::from_millis(50), LIFETIME] {
            let (offer, session) = start(Ipv4Addr::LOCALHOST, lifetime).unwrap();
            let uri = url::Url::parse(&offer.fixture.0).unwrap();
            let port = uri
                .query_pairs()
                .find(|(k, _)| k == "port")
                .unwrap()
                .1
                .parse::<u16>()
                .unwrap();
            if lifetime == LIFETIME {
                drop(session._cancel_on_drop);
            }
            assert!(matches!(
                session.received.recv_timeout(Duration::from_secs(1)),
                Err(mpsc::RecvTimeoutError::Disconnected)
            ));
            assert!(TcpStream::connect((Ipv4Addr::LOCALHOST, port)).is_err());
        }
    }
}
