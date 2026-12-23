#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
//! Collie Pack for Linux/KDE.
//!
//! * `collie-pack` (or `window`): the window. A client: it never owns a sidecar.
//! * `collie-pack daemon`: the supervisor (no window, no GTK). Started by the window through the Flatpak portal,
//!   and at login by the autostart entry the Background portal writes.
mod mirror;
use pack_core::{
    client,
    paths::{Bins, Dirs, Settings},
    proto::{Request, Status},
    remote::{Check, EndpointPolicy, Route},
    supervisor,
};
#[cfg(target_os = "linux")]
use pack_core::{
    kup::{self, Current, Kup},
    paths::whistle_url,
    portal,
};
#[cfg(target_os = "linux")]
use serde::Deserialize;
use serde::Serialize;
use serde_json::Value;
use std::{sync::Mutex, time::Duration};

#[cfg(target_os = "linux")]
mod tray;

fn main() {
    match std::env::args().nth(1).as_deref() {
        Some("daemon") => daemon(),
        None | Some("window") => window(),
        Some(other) => {
            eprintln!("usage: collie-pack [window | daemon] (got {other:?})");
            std::process::exit(2);
        }
    }
}

fn daemon() {
    let dirs = Dirs::from_env().unwrap_or_else(|e| {
        eprintln!("{e}");
        std::process::exit(1)
    });
    match supervisor::run_with_ready_callback(dirs, Bins::locate(), Settings::default(), || {
        #[cfg(target_os = "linux")]
        tray::start();
    }) {
        Ok(()) => {}
        Err(supervisor::Error::AlreadyRunning) => eprintln!("the supervisor is already running"),
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(1)
        }
    }
}

#[cfg(target_os = "linux")]
#[derive(Debug, Serialize, Deserialize, Clone)]
struct BackgroundHistory {
    schema: u32,
    reported_at_unix: u64,
    background: bool,
    autostart: bool,
}

#[cfg(target_os = "linux")]
#[derive(Default, Serialize, Clone)]
struct Background {
    asked: bool,
    outcome: Option<portal::BackgroundOutcome>,
    last_answered: Option<BackgroundHistory>,
    last_answered_this_session: bool,
    error: Option<String>,
    history_error: Option<String>,
    flag_error: Option<String>,
}

struct App {
    dirs: Dirs,
    #[cfg(target_os = "linux")]
    background: Mutex<Background>,
    #[cfg(target_os = "linux")]
    kup_review: Mutex<(u32, Option<Current>)>,
    /// The pairing this window shows or is still creating, cancelled when the window exits.
    pairing: Mutex<WindowPairing>,
}

#[derive(Default)]
struct WindowPairing {
    /// The session whose QR this window shows.
    session: Option<String>,
    /// The request ID of a create whose QR the window has not received yet.
    creating: Option<String>,
}

#[cfg(target_os = "linux")]
fn ask_background(app: &App) {
    let launcher = if std::env::var_os("APPIMAGE").is_some() {
        client::launcher().ok()
    } else {
        None
    };
    let command = launcher
        .as_deref()
        .and_then(std::path::Path::to_str)
        .unwrap_or("collie-pack");
    let r = portal::request_background(
        "Keep Collie Pack’s background services running after you close the window, and start them automatically when you log in.",
        &[command, "daemon"],
    );
    let mut b = app.background.lock().unwrap();
    b.asked = true;
    match r {
        Ok(outcome) => {
            if let portal::BackgroundOutcome::Answered {
                background,
                autostart,
            } = outcome
            {
                let history = BackgroundHistory {
                    schema: 1,
                    reported_at_unix: std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .unwrap_or_default()
                        .as_secs(),
                    background,
                    autostart,
                };
                b.last_answered_this_session = true;
                b.last_answered = Some(history.clone());
                match save_background_history(&app.dirs.background_result(), &history) {
                    Ok(()) => {
                        b.history_error = None;
                    }
                    Err(e) => b.history_error = Some(e),
                }
            }
            b.outcome = Some(outcome);
            b.error = None;
        }
        Err(e) => {
            b.outcome = None;
            b.error = Some(e);
        }
    }
    if let Err(e) = std::fs::write(app.dirs.background_flag(), b"") {
        b.flag_error = Some(format!("Could not record the first-run request flag: {e}"));
    } else {
        b.flag_error = None;
    }
}

#[cfg(target_os = "linux")]
fn save_background_history(
    path: &std::path::Path,
    history: &BackgroundHistory,
) -> Result<(), String> {
    use std::{fs::OpenOptions, io::Write, os::unix::fs::OpenOptionsExt};
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let temp = path.with_extension(format!("tmp-{}", std::process::id()));
    let bytes = serde_json::to_vec(history).map_err(|e| e.to_string())?;
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&temp)
        .map_err(|e| e.to_string())?;
    let result = (|| {
        file.write_all(&bytes)?;
        file.sync_all()?;
        std::fs::rename(&temp, path)?;
        Ok::<_, std::io::Error>(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    result.map_err(|e| e.to_string())
}

#[cfg(target_os = "linux")]
fn load_background_history(path: &std::path::Path) -> Option<BackgroundHistory> {
    let value: serde_json::Value = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
    if value.get("schema")?.as_u64()? != 1 {
        return None;
    }
    serde_json::from_value(value).ok()
}

#[cfg(target_os = "linux")]
#[cfg(test)]
mod background_history_tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn scratch() -> std::path::PathBuf {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "pack-background-history-{}-{nonce}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn history_is_private_atomic_and_schema_gated() {
        let dir = scratch();
        let path = dir.join("background-result.json");
        let record = BackgroundHistory {
            schema: 1,
            reported_at_unix: 123,
            background: true,
            autostart: false,
        };
        save_background_history(&path, &record).unwrap();
        let loaded = load_background_history(&path).unwrap();
        assert_eq!(loaded.schema, 1);
        assert_eq!(loaded.reported_at_unix, 123);
        assert!(loaded.background);
        assert!(!loaded.autostart);
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        let reopened = Background {
            last_answered: Some(loaded),
            ..Background::default()
        };
        assert_eq!(
            reopened.last_answered.as_ref().unwrap().reported_at_unix,
            123
        );
        assert!(!reopened.last_answered_this_session);

        std::fs::write(
            &path,
            r#"{"schema":99,"reported_at_unix":123,"background":true,"autostart":true}"#,
        )
        .unwrap();
        assert!(load_background_history(&path).is_none());
        assert!(load_background_history(&dir.join("missing.json")).is_none());

        let directory_target = dir.join("target-directory");
        std::fs::create_dir(&directory_target).unwrap();
        assert!(save_background_history(&directory_target, &record).is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }
}

#[tauri::command]
fn supervisor_status(app: tauri::State<App>) -> Result<Status, String> {
    client::status(&app.dirs)
}

#[tauri::command]
fn start_hosting(app: tauri::State<App>) -> Result<(), String> {
    client::ensure_supervisor(&app.dirs)
}

#[tauri::command]
fn stop_hosting(app: tauri::State<App>) -> Result<(), String> {
    client::request(&app.dirs, &Request::Stop, Duration::from_secs(5)).map(|_| ())
}

/// Send a route request; the supervisor answers with its new status.
fn route_request(app: &App, req: Request) -> Result<Status, String> {
    let reply = client::request(&app.dirs, &req, Duration::from_secs(20))?;
    match (reply.ok, reply.status) {
        (true, Some(s)) => Ok(s),
        _ => Err(reply.error.unwrap_or_else(|| {
            "Background services did not answer. Try again or check local logs.".into()
        })),
    }
}

fn pairing_reply(dirs: &Dirs, req: Request) -> Result<serde_json::Value, String> {
    let reply = client::request(dirs, &req, Duration::from_secs(60))?;
    match (reply.ok, reply.detail) {
        (true, Some(value)) => Ok(value),
        _ => Err(reply
            .error
            .unwrap_or_else(|| "The pairing request did not complete.".into())),
    }
}

// Only open the two public download pages. Never pass account or relay data to the browser.
#[tauri::command]
async fn open_collie_download(url: String) -> Result<(), String> {
    if !matches!(
        url.as_str(),
        "https://repo.collie.im/" | "https://collie.im/#get"
    ) {
        return Err("Unknown download page.".into());
    }
    tauri::async_runtime::spawn_blocking(move || {
        #[cfg(target_os = "linux")]
        let mut browser = std::process::Command::new("gio");
        #[cfg(target_os = "linux")]
        browser.arg("open");
        #[cfg(target_os = "macos")]
        let mut browser = std::process::Command::new("/usr/bin/open");
        #[cfg(windows)]
        let mut browser = {
            use std::os::windows::process::CommandExt;
            let mut command = std::process::Command::new("rundll32.exe");
            command
                .creation_flags(0x08000000)
                .arg("url.dll,FileProtocolHandler");
            command
        };
        if browser
            .arg(url)
            .status()
            .is_ok_and(|status| status.success())
        {
            Ok(())
        } else {
            Err("Could not open the browser.".to_string())
        }
    })
    .await
    .map_err(|_| "Could not start the browser.".to_string())?
}

#[tauri::command]
async fn molly_link(app: tauri::State<'_, App>) -> Result<serde_json::Value, String> {
    let dirs = app.dirs.clone();
    tauri::async_runtime::spawn_blocking(move || pairing_reply(&dirs, Request::PhoneLink))
        .await
        .map_err(|_| "Could not load the Molly link.")?
}

#[tauri::command]
async fn set_molly(
    app: tauri::State<'_, App>,
    origin: Option<String>,
    parameters: Option<String>,
    replace: bool,
) -> Result<serde_json::Value, String> {
    let dirs = app.dirs.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let request = Request::SetMolly {
            origin,
            parameters: parameters.map(pack_core::proto::MollyParameters),
            replace,
        };
        let reply = client::request(&dirs, &request, Duration::from_secs(60))?;
        if !reply.ok {
            return Err(reply
                .error
                .unwrap_or_else(|| "Molly settings could not be saved.".into()));
        }
        Ok(serde_json::json!({
            "status": reply.status,
            "provider_accepted": reply.detail.and_then(|v| v["provider_accepted"].as_bool()),
        }))
    })
    .await
    .map_err(|_| "Could not save Molly settings.")?
}

#[tauri::command]
async fn pairing_create(
    app: tauri::State<'_, App>,
    host_label: String,
    ttl_seconds: Option<u16>,
    intent: Option<pack_core::proto::PairingIntent>,
    account_id: Option<String>,
    request_id: Option<String>,
) -> Result<serde_json::Value, String> {
    let dirs = app.dirs.clone();
    // If the window exits before the QR arrives, it cancels the create by this ID.
    app.pairing.lock().unwrap().creating = request_id.clone();
    let id = request_id.clone();
    // Waiting for Signal's first offer takes seconds: keep it off the main thread.
    let detail = tauri::async_runtime::spawn_blocking(move || {
        pairing_reply(
            &dirs,
            Request::PairingCreate {
                host_label,
                ttl_seconds: ttl_seconds.unwrap_or(300),
                intent: intent.unwrap_or_default(),
                account_id,
                listen: None,
                submit_url: None,
                request_id: id,
            },
        )
    })
    .await
    .map_err(|error| error.to_string())??;
    let mut pairing = app.pairing.lock().unwrap();
    pairing.session = detail["offer"]["session_id"].as_str().map(str::to_owned);
    if pairing.creating == request_id {
        pairing.creating = None;
    }
    Ok(detail)
}
#[tauri::command]
fn enrollment_revoke(
    app: tauri::State<App>,
    account_id: Option<String>,
    receiver_id: String,
) -> Result<serde_json::Value, String> {
    pairing_reply(
        &app.dirs,
        Request::EnrollmentRevoke {
            account_id,
            receiver_id,
        },
    )
}
#[tauri::command]
fn pairing_status(app: tauri::State<App>, session_id: String) -> Result<serde_json::Value, String> {
    pairing_reply(&app.dirs, Request::PairingStatus { session_id })
}
#[tauri::command]
async fn pairing_cancel(
    app: tauri::State<'_, App>,
    session_id: String,
) -> Result<serde_json::Value, String> {
    let dirs = app.dirs.clone();
    let id = session_id.clone();
    let detail = tauri::async_runtime::spawn_blocking(move || {
        pairing_reply(&dirs, Request::PairingCancel { session_id: id })
    })
    .await
    .map_err(|error| error.to_string())??;
    // Keep an unconfirmed session so the window still cancels it on exit.
    let shown = &mut app.pairing.lock().unwrap().session;
    if shown.as_deref() == Some(session_id.as_str()) && detail["state"] != "active" {
        *shown = None;
    }
    Ok(detail)
}
#[tauri::command]
fn pairing_submit(
    app: tauri::State<App>,
    request_base64: String,
) -> Result<serde_json::Value, String> {
    let bytes = pack_core::pairing::decode_request_base64(&request_base64)?;
    pairing_reply(
        &app.dirs,
        Request::PairingSubmit {
            request_base64: pack_core::pairing::encode_request(&bytes),
        },
    )
}

#[tauri::command]
fn set_route(
    app: tauri::State<App>,
    route: Route,
    cloudflare_token: Option<String>,
    endpoint_policy: EndpointPolicy,
) -> Result<Status, String> {
    if route.uses_ssh() {
        app.dirs.remote().ensure_ssh_key()?;
    }
    route_request(
        &app,
        Request::SetRoute {
            route,
            cloudflare_token,
            endpoint_policy,
        },
    )
}

#[tauri::command]
fn clear_route(
    app: tauri::State<App>,
    expected_identity: Option<pack_core::proto::RouteIdentity>,
) -> Result<Status, String> {
    let request = expected_identity.map_or(Request::ClearRoute, |expected_identity| {
        Request::ClearRouteIf { expected_identity }
    });
    route_request(&app, request)
}

#[tauri::command]
fn set_relay(app: tauri::State<App>, enabled: bool) -> Result<Status, String> {
    route_request(&app, Request::SetRelay { enabled })
}

fn parse_delivery_mode(value: Option<&str>) -> Result<pack_core::recovery::DeliveryMode, String> {
    match value.unwrap_or("bounded_ttl") {
        "bounded_ttl" => Ok(pack_core::recovery::DeliveryMode::BoundedTtl),
        "until_reconnect" => Ok(pack_core::recovery::DeliveryMode::UntilReconnect),
        other => Err(format!("Unsupported recovery delivery mode {other:?}")),
    }
}

#[tauri::command]
fn recovery_endpoint(
    app: tauri::State<App>,
) -> Result<Option<pack_core::recovery::RecoveryEndpoint>, String> {
    pack_core::recovery::recovery_endpoint(&app.dirs)
}

#[tauri::command]
fn configure_recovery_endpoint(
    app: tauri::State<App>,
    endpoint: Option<pack_core::recovery::RecoveryEndpoint>,
) -> Result<(), String> {
    pack_core::recovery::configure_endpoint(&app.dirs, endpoint)
}

#[tauri::command]
fn recovery_key_info(
    app: tauri::State<App>,
) -> Result<Option<pack_core::recovery::KeyInfo>, String> {
    pack_core::recovery::key_info(&app.dirs)
}

#[tauri::command]
async fn recovery_keygen(
    app: tauri::State<'_, App>,
    passphrase: String,
    replace: Option<bool>,
) -> Result<pack_core::recovery::KeyInfo, String> {
    let passphrase = pack_core::recovery::Zeroizing::new(passphrase);
    let dirs = app.dirs.clone();
    tauri::async_runtime::spawn_blocking(move || {
        pack_core::recovery::keygen(&dirs, &passphrase, replace.unwrap_or(false))
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
async fn recovery_lock(
    app: tauri::State<'_, App>,
    account_id: Option<String>,
    receiver_id: Option<String>,
    product: String,
    installation_id: String,
    enrollment_generation: u64,
    delivery_mode: Option<String>,
    ttl_seconds: Option<i64>,
    passphrase: String,
) -> Result<pack_core::recovery::RecoveryDeliveryResult, String> {
    let passphrase = pack_core::recovery::Zeroizing::new(passphrase);
    let delivery_mode = parse_delivery_mode(delivery_mode.as_deref())?;
    let dirs = app.dirs.clone();
    tauri::async_runtime::spawn_blocking(move || {
        pack_core::recovery::sign_and_relay_lock(
            &dirs,
            pack_core::recovery::RecoveryCommandParams {
                account_id,
                receiver_id,
                product,
                installation_id,
                enrollment_generation,
                delivery_mode,
                ttl_seconds,
            },
            &passphrase,
        )
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
async fn recovery_erase(
    app: tauri::State<'_, App>,
    account_id: Option<String>,
    receiver_id: Option<String>,
    product: String,
    installation_id: String,
    enrollment_generation: u64,
    delivery_mode: Option<String>,
    ttl_seconds: Option<i64>,
    confirmation: String,
    passphrase: String,
) -> Result<pack_core::recovery::RecoveryDeliveryResult, String> {
    let passphrase = pack_core::recovery::Zeroizing::new(passphrase);
    let delivery_mode = parse_delivery_mode(delivery_mode.as_deref())?;
    let dirs = app.dirs.clone();
    tauri::async_runtime::spawn_blocking(move || {
        pack_core::recovery::sign_and_relay_erase(
            &dirs,
            pack_core::recovery::RecoveryCommandParams {
                account_id,
                receiver_id,
                product,
                installation_id,
                enrollment_generation,
                delivery_mode,
                ttl_seconds,
            },
            &confirmation,
            &passphrase,
        )
    })
    .await
    .map_err(|error| error.to_string())?
}

/// CollieSocket runs as a separate process, so none of these may block the window.
async fn remote_erase<T: Send + 'static>(
    app: tauri::State<'_, App>,
    run: impl FnOnce(&pack_core::paths::Dirs, &Bins) -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    let dirs = app.dirs.clone();
    tauri::async_runtime::spawn_blocking(move || run(&dirs, &Bins::locate()))
        .await
        .map_err(|error| error.to_string())?
}

#[tauri::command]
async fn remote_phones(app: tauri::State<'_, App>) -> Result<Vec<Value>, String> {
    remote_erase(app, pack_core::remote_erase::phones).await
}

#[tauri::command]
async fn remote_add_phone(app: tauri::State<'_, App>) -> Result<Value, String> {
    remote_erase(app, |dirs, _| pack_core::remote_erase::add_phone(dirs)).await
}

#[tauri::command]
async fn remote_paste(app: tauri::State<'_, App>, details: String) -> Result<Value, String> {
    remote_erase(app, move |dirs, bins| {
        pack_core::remote_erase::paste(dirs, bins, &details)
    })
    .await
}

#[tauri::command]
async fn remote_approve(
    app: tauri::State<'_, App>,
    installation_id: String,
    fingerprint: String,
) -> Result<Value, String> {
    remote_erase(app, move |dirs, bins| {
        pack_core::remote_erase::approve(dirs, bins, &installation_id, &fingerprint)
    })
    .await
}

#[tauri::command]
async fn remote_remove(
    app: tauri::State<'_, App>,
    installation_id: String,
) -> Result<Value, String> {
    remote_erase(app, move |dirs, bins| {
        pack_core::remote_erase::remove(dirs, bins, &installation_id)
    })
    .await
}

#[tauri::command]
async fn remote_cancel(app: tauri::State<'_, App>, command_id: String) -> Result<Value, String> {
    remote_erase(app, move |dirs, bins| {
        pack_core::remote_erase::cancel(dirs, bins, &command_id)
    })
    .await
}

#[tauri::command]
async fn remote_send(
    app: tauri::State<'_, App>,
    installation_id: String,
    action: String,
    confirmation: Option<String>,
    passphrase: String,
) -> Result<Value, String> {
    let passphrase = pack_core::recovery::Zeroizing::new(passphrase);
    let action = match action.as_str() {
        "lock" => pack_core::recovery::Action::Lock,
        "erase" => pack_core::recovery::Action::Erase,
        _ => return Err("Unknown command.".into()),
    };
    remote_erase(app, move |dirs, bins| {
        pack_core::remote_erase::send(
            dirs,
            bins,
            &installation_id,
            action,
            confirmation.as_deref(),
            &passphrase,
        )
    })
    .await
}

#[tauri::command]
async fn recovery_status(
    app: tauri::State<'_, App>,
    command_id: String,
) -> Result<pack_core::recovery::RecoveryDeliveryResult, String> {
    let dirs = app.dirs.clone();
    tauri::async_runtime::spawn_blocking(move || {
        pack_core::recovery::recovery_status(&dirs, &command_id)
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
async fn recovery_cancel(
    app: tauri::State<'_, App>,
    command_id: String,
) -> Result<pack_core::recovery::RecoveryCancelResult, String> {
    let dirs = app.dirs.clone();
    tauri::async_runtime::spawn_blocking(move || {
        pack_core::recovery::recovery_cancel(&dirs, &command_id)
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
async fn recovery_targets(
    app: tauri::State<'_, App>,
) -> Result<Vec<pack_core::recovery::RecoveryTargetView>, String> {
    let dirs = app.dirs.clone();
    tauri::async_runtime::spawn_blocking(move || {
        pack_core::recovery::recovery_targets(&dirs, &Bins::locate())
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
fn set_local_provider(app: tauri::State<App>, enabled: bool) -> Result<Status, String> {
    route_request(&app, Request::SetLocalProvider { enabled })
}

#[tauri::command]
async fn set_barkup(
    app: tauri::State<'_, App>,
    enabled: bool,
    phone: Option<bool>,
    tunnel: Option<bool>,
    keep_tunnel: Option<bool>,
) -> Result<Status, String> {
    let dirs = app.dirs.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let reply = client::request(
            &dirs,
            &Request::SetBarkup {
                enabled,
                phone: phone.unwrap_or(false),
                tunnel: tunnel.unwrap_or(false),
                keep_tunnel: keep_tunnel.unwrap_or(false),
            },
            Duration::from_secs(20),
        )?;
        reply.status.ok_or_else(|| {
            reply.error.unwrap_or_else(|| {
                "Background services did not answer. Try again or check local logs.".into()
            })
        })
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
async fn barkup_phone_pair(app: tauri::State<'_, App>) -> Result<serde_json::Value, String> {
    let dirs = app.dirs.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let reply = client::request(&dirs, &Request::BarkupPhonePair, Duration::from_secs(20))?;
        let detail = reply.detail.ok_or_else(|| {
            reply
                .error
                .unwrap_or_else(|| "No phone code available.".into())
        })?;
        let (size, path) = pack_core::pairing::offer_path(&detail.to_string())?;
        Ok(serde_json::json!({"size": size, "path": path, "expires_at": detail["expires_at"]}))
    })
    .await
    .map_err(|error| error.to_string())?
}

/// Send a backup offer to a connected phone. Returns the number to type there, not the offer.
#[tauri::command]
async fn barkup_offer_phone(
    app: tauri::State<'_, App>,
    account_id: String,
    receiver_id: String,
) -> Result<Value, String> {
    let dirs = app.dirs.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let request = Request::BarkupOfferPhone {
            account_id,
            receiver_id,
        };
        // Barkup gets 3 seconds and CollieSocket 20.
        offer_answer(client::request(&dirs, &request, Duration::from_secs(30)))
    })
    .await
    .unwrap_or_else(|_| Err("no_answer".into()))
}

/// Without an answer the push may already have been sent. Only the supervisor can say that it was not.
fn offer_answer(reply: Result<pack_core::proto::Reply, String>) -> Result<Value, String> {
    let reply = reply.map_err(|_| "no_answer")?;
    reply
        .detail
        .filter(|_| reply.ok)
        .ok_or_else(|| reply.error.unwrap_or_else(|| "no_answer".into()))
}

#[cfg(test)]
#[test]
fn a_lost_answer_never_claims_that_nothing_was_sent() {
    use pack_core::proto::Reply;
    let lost = offer_answer(Err("Resource temporarily unavailable (os error 11)".into()));
    assert_eq!(lost.unwrap_err(), "no_answer");
    assert_eq!(offer_answer(Ok(Reply::default())).unwrap_err(), "no_answer");
    let refused = offer_answer(Ok(Reply::err("receiver_inactive")));
    assert_eq!(refused.unwrap_err(), "receiver_inactive");
    let sent = Reply {
        ok: true,
        detail: Some(Value::Null),
        ..Default::default()
    };
    assert_eq!(offer_answer(Ok(sent)), Ok(Value::Null));
}

#[tauri::command]
async fn barkup_pair_create(
    app: tauri::State<'_, App>,
) -> Result<pack_core::proto::BarkupOffer, String> {
    let dirs = app.dirs.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let reply = client::request(&dirs, &Request::BarkupPairCreate, Duration::from_secs(20))?;
        let detail = reply.detail.ok_or_else(|| {
            reply.error.unwrap_or_else(|| {
                "Background services did not return a local pairing offer.".into()
            })
        })?;
        serde_json::from_value(detail)
            .map_err(|_| "Background services returned an invalid local pairing offer.".into())
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
async fn check_route(app: tauri::State<'_, App>) -> Result<Check, String> {
    let dirs = app.dirs.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let reply = client::request(&dirs, &Request::CheckRoute, Duration::from_secs(40))?;
        match (reply.ok, reply.detail) {
            (true, Some(d)) => serde_json::from_value(d).map_err(|e| e.to_string()),
            _ => Err(reply
                .error
                .unwrap_or_else(|| "The external route check did not complete.".into())),
        }
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
async fn logs_info(app: tauri::State<'_, App>) -> Result<pack_core::proto::LogsInfo, String> {
    let dirs = app.dirs.clone();
    tauri::async_runtime::spawn_blocking(move || {
        match client::request(&dirs, &Request::LogsInfo, Duration::from_secs(3)) {
            Ok(reply) if reply.ok => reply
                .detail
                .and_then(|d| serde_json::from_value(d).ok())
                .unwrap_or_else(|| {
                    pack_core::paths::logs_info(
                        &dirs,
                        app_log_runtime(),
                        pack_core::proto::LogPathSource::ConfiguredFallback,
                    )
                }),
            _ => pack_core::paths::logs_info(
                &dirs,
                app_log_runtime(),
                pack_core::proto::LogPathSource::ConfiguredFallback,
            ),
        }
    })
    .await
    .map_err(|error| error.to_string())
}

fn app_log_runtime() -> pack_core::proto::RuntimeKind {
    #[cfg(target_os = "linux")]
    if portal::in_flatpak() {
        return pack_core::proto::RuntimeKind::Flatpak;
    }
    pack_core::proto::RuntimeKind::NativeDesktop
}

/// Pack's public SSH key, for the user to add to their pico.sh account (made on first request).
#[tauri::command]
fn tuns_ssh_key(app: tauri::State<App>) -> Result<String, String> {
    app.dirs.remote().ensure_ssh_key()
}

/// What the phone's ntfy app needs for the public provider: any user name, and the token as its password.
#[derive(Serialize)]
struct PhoneLogin {
    user: &'static str,
    password: String,
}

#[tauri::command]
fn phone_login(app: tauri::State<App>) -> Option<PhoneLogin> {
    let files = app.dirs.remote();
    files.load()?;
    Some(PhoneLogin {
        user: "collie",
        password: files.provider_token_value()?,
    })
}

#[cfg(target_os = "linux")]
#[derive(Serialize)]
struct KupView {
    state: &'static str,
    current: Option<kup::ProviderDetails>,
    saved: Option<kup::ProviderDetails>,
    revision: u32,
    message: Option<String>,
}

#[cfg(target_os = "linux")]
fn kup_view(app: &App, r: Result<Current, kup::Error>, message: Option<String>) -> KupView {
    let mut review = app.kup_review.lock().unwrap();
    if review.1.as_ref() != r.as_ref().ok() {
        review.0 = review.0.wrapping_add(1);
        review.1 = r.as_ref().ok().cloned();
    }
    let saved = kup::saved_details(&saved_provider(app));
    let mut v = KupView {
        state: "error",
        current: r
            .as_ref()
            .ok()
            .and_then(|current| current.details(&local_url())),
        saved: saved.as_ref().ok().cloned().flatten(),
        revision: review.0,
        message: message.or_else(|| saved.err().map(|e| e.to_string())),
    };
    match r {
        Ok(Current::Unset) => v.state = "unset",
        Ok(Current::Ours) => v.state = "ours",
        Ok(Current::Other { .. }) => v.state = "other",
        Err(kup::Error::NotRunning) => v.state = "not_running",
        Err(e) => {
            if v.message.is_none() {
                v.message = Some(e.to_string());
            }
        }
    }
    v
}

#[cfg(target_os = "linux")]
fn local_url() -> String {
    whistle_url(Settings::default().whistle_port)
}

#[cfg(target_os = "linux")]
fn saved_provider(app: &App) -> std::path::PathBuf {
    app.dirs.data.join("previous-kde-provider.json")
}

/// Read-only: what KUnifiedPush uses now.
#[cfg(target_os = "linux")]
#[tauri::command]
fn kup_status(app: tauri::State<App>) -> KupView {
    kup_view(
        &app,
        Kup::session().and_then(|k| k.current(&local_url())),
        None,
    )
}

/// Compare with the settings displayed by the window without transferring credentials.
#[cfg(target_os = "linux")]
#[tauri::command]
fn kup_apply(app: tauri::State<App>, revision: u32) -> KupView {
    let expected = {
        let review = app.kup_review.lock().unwrap();
        (review.0 == revision).then(|| review.1.clone()).flatten()
    };
    let review_again = "KDE push settings changed. Review the current provider before switching.";
    let result = (|| -> Result<(), String> {
        let kup = Kup::session().map_err(|e| e.to_string())?;
        let url = local_url();
        let current = kup.current(&url).map_err(|e| e.to_string())?;
        if Some(&current) != expected.as_ref() {
            return Err(review_again.into());
        }
        client::ensure_supervisor(&app.dirs)?;
        let status = route_request(&app, Request::SetLocalProvider { enabled: true })?;
        // Give the new loopback listener time to bind before KDE reconnects its apps.
        if !status.whistle.responding {
            let deadline = std::time::Instant::now() + Duration::from_secs(3);
            loop {
                std::thread::sleep(Duration::from_millis(100));
                if client::status(&app.dirs)?.whistle.responding {
                    break;
                }
                if std::time::Instant::now() >= deadline {
                    return Err("Pack’s local push server did not start in time. Wait for it to be ready and try again.".into());
                }
            }
        }
        if kup
            .apply(&url, expected, &saved_provider(&app))
            .map_err(|e| e.to_string())?
            != Current::Ours
        {
            return Err(review_again.into());
        }
        Ok(())
    })();
    kup_view(
        &app,
        Kup::session().and_then(|k| k.current(&local_url())),
        result.err(),
    )
}

#[cfg(target_os = "linux")]
#[tauri::command]
fn kup_restore(app: tauri::State<App>) -> KupView {
    let result = Kup::session().and_then(|k| k.restore(&local_url(), &saved_provider(&app)));
    let message = if result.is_ok() && client::status(&app.dirs).is_ok() {
        route_request(&app, Request::SetLocalProvider { enabled: false }).err()
    } else {
        None
    };
    kup_view(&app, result, message)
}

#[cfg(target_os = "linux")]
#[tauri::command]
fn background_status(app: tauri::State<App>) -> Background {
    let mut b = app.background.lock().unwrap().clone();
    if !b.asked && app.dirs.background_flag().exists() {
        b.asked = true;
    }
    if b.last_answered.is_none() {
        b.last_answered = load_background_history(&app.dirs.background_result());
    }
    b
}

#[cfg(target_os = "linux")]
#[tauri::command]
fn request_background(app: tauri::State<App>) {
    ask_background(&app);
}

fn window() {
    // GTK uses the program name for the Wayland window's application ID.
    #[cfg(target_os = "linux")]
    glib::set_prgname(Some(pack_core::paths::APP_ID));
    let dirs = Dirs::from_env().unwrap_or_else(|e| {
        eprintln!("{e}");
        std::process::exit(1)
    });
    #[cfg(target_os = "linux")]
    let first_run = !dirs.background_flag().exists();
    #[cfg(target_os = "linux")]
    let last_answered = load_background_history(&dirs.background_result());
    tauri::Builder::default()
        .manage(mirror::Mirror::default())
        .manage(App {
            dirs,
            #[cfg(target_os = "linux")]
            background: Mutex::new(Background {
                last_answered,
                ..Background::default()
            }),
            #[cfg(target_os = "linux")]
            kup_review: Mutex::new((0, None)),
            pairing: Mutex::default(),
        })
        .setup(move |tauri_app| {
            use tauri::Manager;
            // Start the supervisor and, on first run, ask for background and autostart. Neither blocks the window.
            let handle = tauri_app.handle().clone();
            std::thread::spawn(move || {
                let app = handle.state::<App>();
                if let Err(e) = client::ensure_supervisor(&app.dirs) {
                    eprintln!("{e}");
                }
                #[cfg(target_os = "linux")]
                if first_run {
                    ask_background(&app);
                }
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            supervisor_status,
            start_hosting,
            stop_hosting,
            #[cfg(target_os = "linux")]
            kup_status,
            #[cfg(target_os = "linux")]
            kup_apply,
            #[cfg(target_os = "linux")]
            kup_restore,
            #[cfg(target_os = "linux")]
            background_status,
            #[cfg(target_os = "linux")]
            request_background,
            open_collie_download,
            mirror::mirror_hosts,
            mirror::mirror_start,
            mirror::mirror_poll,
            mirror::mirror_stop,
            molly_link,
            set_molly,
            pairing_create,
            enrollment_revoke,
            pairing_status,
            pairing_cancel,
            pairing_submit,
            set_route,
            clear_route,
            set_relay,
            set_local_provider,
            set_barkup,
            barkup_pair_create,
            barkup_phone_pair,
            barkup_offer_phone,
            check_route,
            logs_info,
            tuns_ssh_key,
            phone_login,
            remote_phones,
            remote_add_phone,
            remote_paste,
            remote_approve,
            remote_remove,
            remote_cancel,
            remote_send,
            recovery_endpoint,
            configure_recovery_endpoint,
            recovery_key_info,
            recovery_keygen,
            recovery_targets,
            recovery_lock,
            recovery_erase,
            recovery_status,
            recovery_cancel
        ])
        .build(tauri::generate_context!())
        .expect("error while building the window")
        .run(|handle, event| {
            if let tauri::RunEvent::Exit = event {
                use tauri::Manager;
                // A QR must not outlive its window: cancel the session and its Signal listener.
                let app = handle.state::<App>();
                let pairing = std::mem::take(&mut *app.pairing.lock().unwrap());
                // A create still waiting for Signal: the supervisor stops it, or cancels what it made.
                // Send this first: a session cancel would wait behind that create's Signal wait.
                if let Some(request_id) = pairing.creating {
                    let _ = client::request(
                        &app.dirs,
                        &Request::PairingCancelCreate { request_id },
                        Duration::from_secs(10),
                    );
                }
                if let Some(session_id) = pairing.session {
                    let _ = client::request(
                        &app.dirs,
                        &Request::PairingCancel { session_id },
                        Duration::from_secs(10),
                    );
                }
            }
        });
}
