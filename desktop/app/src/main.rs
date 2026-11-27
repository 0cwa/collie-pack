//! Collie Pack for Linux/KDE.
//!
//! * `collie-pack` (or `window`): the window. A client: it never owns a sidecar.
//! * `collie-pack daemon`: the supervisor (no window, no GTK). Started by the window through the Flatpak portal,
//!   and at login by the autostart entry the Background portal writes.
use pack_core::{
    client,
    enrollment::{self, ImportOutcome},
    kup::{self, Current, Kup},
    paths::{whistle_url, Bins, Dirs, Settings},
    phone_link::PhoneLink,
    portal,
    proto::{Request, Status},
    remote::{Check, EndpointPolicy, Route},
    supervisor,
};
use serde::Serialize;
use std::{sync::Mutex, time::Duration};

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
    match supervisor::run(dirs, Bins::locate(), Settings::default()) {
        Ok(()) => {}
        Err(supervisor::Error::AlreadyRunning) => eprintln!("the supervisor is already running"),
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(1)
        }
    }
}

#[derive(Default, Serialize, Clone)]
struct Background {
    asked: bool,
    result: Option<portal::BackgroundResult>,
    error: Option<String>,
}

struct App {
    dirs: Dirs,
    background: Mutex<Background>,
    kup_review: Mutex<(u32, Option<Current>)>,
}

fn ask_background(app: &App) {
    let r = portal::request_background(
        "Keep push notifications arriving after you close the window, and start hosting at login.",
        &["collie-pack", "daemon"],
    );
    let mut b = app.background.lock().unwrap();
    b.asked = true;
    match r {
        Ok(res) => {
            b.result = Some(res);
            b.error = None;
        }
        Err(e) => {
            b.result = None;
            b.error = Some(e);
        }
    }
    let _ = std::fs::write(app.dirs.background_flag(), b"");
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
        _ => Err(reply
            .error
            .unwrap_or_else(|| "the supervisor did not answer".into())),
    }
}

fn pairing_reply(app: &App, req: Request) -> Result<serde_json::Value, String> {
    let reply = client::request(&app.dirs, &req, Duration::from_secs(60))?;
    match (reply.ok, reply.detail) {
        (true, Some(value)) => Ok(value),
        _ => Err(reply
            .error
            .unwrap_or_else(|| "pairing request failed".into())),
    }
}

#[tauri::command]
fn pairing_create(
    app: tauri::State<App>,
    host_label: String,
    ttl_seconds: Option<u16>,
    intent: Option<pack_core::proto::PairingIntent>,
    account_id: Option<String>,
) -> Result<serde_json::Value, String> {
    pairing_reply(
        &app,
        Request::PairingCreate {
            host_label,
            ttl_seconds: ttl_seconds.unwrap_or(300),
            intent: intent.unwrap_or_default(),
            account_id,
            listen: None,
            submit_url: None,
        },
    )
}
#[tauri::command]
fn enrollment_revoke(
    app: tauri::State<App>,
    account_id: Option<String>,
    receiver_id: String,
) -> Result<serde_json::Value, String> {
    pairing_reply(
        &app,
        Request::EnrollmentRevoke {
            account_id,
            receiver_id,
        },
    )
}
#[tauri::command]
fn pairing_status(app: tauri::State<App>, session_id: String) -> Result<serde_json::Value, String> {
    pairing_reply(&app, Request::PairingStatus { session_id })
}
#[tauri::command]
fn pairing_cancel(app: tauri::State<App>, session_id: String) -> Result<serde_json::Value, String> {
    pairing_reply(&app, Request::PairingCancel { session_id })
}
#[tauri::command]
fn pairing_submit(
    app: tauri::State<App>,
    request_base64: String,
) -> Result<serde_json::Value, String> {
    let bytes = pack_core::pairing::decode_request_base64(&request_base64)?;
    pairing_reply(
        &app,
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
    if let Route::Tuns { .. } = route {
        app.dirs
            .remote()
            .ensure_ssh_key(&Bins::runtime_tools().ssh_keygen)?;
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
fn clear_route(app: tauri::State<App>) -> Result<Status, String> {
    route_request(&app, Request::ClearRoute)
}

#[tauri::command]
fn set_relay(app: tauri::State<App>, enabled: bool) -> Result<Status, String> {
    route_request(&app, Request::SetRelay { enabled })
}

#[tauri::command]
fn set_local_provider(app: tauri::State<App>, enabled: bool) -> Result<Status, String> {
    route_request(&app, Request::SetLocalProvider { enabled })
}

#[tauri::command]
async fn set_barkup(app: tauri::State<'_, App>, enabled: bool) -> Result<Status, String> {
    let dirs = app.dirs.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let reply = client::request(
            &dirs,
            &Request::SetBarkup { enabled },
            Duration::from_secs(20),
        )?;
        reply.status.ok_or_else(|| {
            reply
                .error
                .unwrap_or_else(|| "The supervisor did not answer".into())
        })
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
async fn barkup_pair_create(
    app: tauri::State<'_, App>,
) -> Result<pack_core::proto::BarkupOffer, String> {
    let dirs = app.dirs.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let reply = client::request(&dirs, &Request::BarkupPairCreate, Duration::from_secs(20))?;
        let detail = reply.detail.ok_or_else(|| {
            reply
                .error
                .unwrap_or_else(|| "The supervisor did not return a pairing offer".into())
        })?;
        serde_json::from_value(detail)
            .map_err(|_| "The supervisor returned an invalid pairing offer".into())
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
fn check_route(app: tauri::State<App>) -> Result<Check, String> {
    let reply = client::request(&app.dirs, &Request::CheckRoute, Duration::from_secs(40))?;
    match (reply.ok, reply.detail) {
        (true, Some(d)) => serde_json::from_value(d).map_err(|e| e.to_string()),
        _ => Err(reply.error.unwrap_or_else(|| "check failed".into())),
    }
}

/// Pack's public SSH key, for the user to add to their pico.sh account (made on first request).
#[tauri::command]
fn tuns_ssh_key(app: tauri::State<App>) -> Result<String, String> {
    app.dirs
        .remote()
        .ensure_ssh_key(&Bins::runtime_tools().ssh_keygen)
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

#[derive(Serialize)]
struct KupView {
    state: &'static str,
    current: Option<kup::ProviderDetails>,
    saved: Option<kup::ProviderDetails>,
    revision: u32,
    message: Option<String>,
}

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

fn local_url() -> String {
    whistle_url(Settings::default().whistle_port)
}

fn saved_provider(app: &App) -> std::path::PathBuf {
    app.dirs.data.join("previous-kde-provider.json")
}

/// Read-only: what KUnifiedPush uses now.
#[tauri::command]
fn kup_status(app: tauri::State<App>) -> KupView {
    kup_view(
        &app,
        Kup::session().and_then(|k| k.current(&local_url())),
        None,
    )
}

/// Compare with the settings displayed by the window without transferring credentials.
#[tauri::command]
fn kup_apply(app: tauri::State<App>, revision: u32) -> KupView {
    let expected = {
        let review = app.kup_review.lock().unwrap();
        (review.0 == revision).then(|| review.1.clone()).flatten()
    };
    let review_again = "KDE settings changed. Review the current provider before switching.";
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
                    return Err("Pack’s local provider did not start. Check its status before switching KDE.".into());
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

#[tauri::command]
fn background_status(app: tauri::State<App>) -> Background {
    let mut b = app.background.lock().unwrap().clone();
    if !b.asked && app.dirs.background_flag().exists() {
        b.asked = true;
    }
    b
}

#[tauri::command]
fn request_background(app: tauri::State<App>) {
    ask_background(&app);
}

/// The link (and QR code) Collie IM scans to use this computer's CollieSocket. The supervisor creates the key on
/// its first start; before that there is nothing to show.
#[tauri::command]
async fn get_phone_link(app: tauri::State<'_, App>) -> Result<PhoneLink, String> {
    let dirs = app.dirs.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let reply = client::request(&dirs, &Request::PhoneLink, Duration::from_secs(6))?;
        match (reply.ok, reply.detail) {
            (true, Some(link)) => serde_json::from_value(link)
                .map_err(|_| "invalid phone link from the supervisor".into()),
            _ => Err(reply
                .error
                .unwrap_or_else(|| "could not read the relay key".into())),
        }
    })
    .await
    .map_err(|_| "could not read the relay key".to_string())?
}

/// File chooser (portal) -> private 0600 copy -> the supervisor runs CollieSocket's own `enrollment import --file`
/// on it and deletes it. The original file is never touched.
#[tauri::command]
fn import_enrollment(app: tauri::State<App>) -> ImportOutcome {
    let failed = |error: String, cleanup_warning| ImportOutcome::Failed {
        error,
        cleanup_warning,
    };
    let chosen = match portal::choose_file("Choose the enrollment file") {
        Ok(Some(c)) => c,
        Ok(None) => return ImportOutcome::Cancelled,
        Err(e) => return failed(e, None),
    };
    let copy = match enrollment::stage_copy(&chosen, &app.dirs.incoming()) {
        Ok(c) => c,
        Err(e) => return failed(e, None),
    };
    let reply = match client::request(
        &app.dirs,
        &Request::ImportEnrollment {
            path: copy.display().to_string(),
        },
        Duration::from_secs(60),
    ) {
        Ok(r) => r,
        Err(e) => return failed(e, enrollment::remove_copy(&copy)),
    };
    if reply.ok {
        ImportOutcome::Imported {
            cleanup_warning: reply.cleanup_warning,
        }
    } else {
        failed(
            reply.error.unwrap_or_else(|| "import failed".into()),
            reply.cleanup_warning,
        )
    }
}

fn window() {
    let dirs = Dirs::from_env().unwrap_or_else(|e| {
        eprintln!("{e}");
        std::process::exit(1)
    });
    let first_run = !dirs.background_flag().exists();
    tauri::Builder::default()
        .manage(App {
            dirs,
            background: Mutex::new(Background::default()),
            kup_review: Mutex::new((0, None)),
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
            kup_status,
            kup_apply,
            kup_restore,
            background_status,
            request_background,
            get_phone_link,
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
            check_route,
            tuns_ssh_key,
            phone_login,
            import_enrollment
        ])
        .run(tauri::generate_context!())
        .expect("error while running the window");
}
