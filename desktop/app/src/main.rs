//! Collie Pack for Linux/KDE.
//!
//! * `collie-pack` (or `window`): the window. A client: it never owns a sidecar.
//! * `collie-pack daemon`: the supervisor (no window, no GTK). Started by the window through the Flatpak portal,
//!   and at login by the autostart entry the Background portal writes.
use pack_core::{
    client, enrollment,
    kup::{self, Current, Kup},
    paths::{whistle_url, Bins, Dirs, Settings},
    portal,
    proto::{Request, Status},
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

#[derive(Serialize)]
struct KupView {
    state: &'static str,
    provider: Option<String>,
    config: Option<std::collections::BTreeMap<String, String>>,
    needs_confirmation: bool,
    message: Option<String>,
}

fn kup_view(r: Result<Current, kup::Error>) -> KupView {
    let mut v = KupView {
        state: "error",
        provider: None,
        config: None,
        needs_confirmation: false,
        message: None,
    };
    match r {
        Ok(Current::Unset) => v.state = "unset",
        Ok(Current::Ours) => v.state = "ours",
        Ok(Current::Other { provider, config }) => {
            v.state = "other";
            v.provider = Some(provider);
            v.config = Some(config);
        }
        Err(kup::Error::NotRunning) => v.state = "not_running",
        Err(kup::Error::NeedsConfirmation(Current::Other { provider, config })) => {
            v.state = "other";
            v.provider = Some(provider);
            v.config = Some(config);
            v.needs_confirmation = true;
        }
        Err(e) => v.message = Some(e.to_string()),
    }
    v
}

fn local_url() -> String {
    whistle_url(Settings::default().whistle_port)
}

/// Read-only: what KUnifiedPush uses now.
#[tauri::command]
fn kup_status() -> KupView {
    kup_view(Kup::session().and_then(|k| k.current(&local_url())))
}

/// A different provider is only replaced when the window returns the exact state shown in its confirmation prompt.
/// The state is read again here, so a stale prompt cannot replace a provider that changed while the prompt was open.
#[tauri::command]
fn kup_apply(confirmation: Option<Current>) -> KupView {
    kup_view(Kup::session().and_then(|k| k.apply(&local_url(), confirmation)))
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

/// File chooser (portal) -> private 0600 copy -> the supervisor runs CollieSocket's own `enrollment import --file`
/// on it and deletes it. `None` when nothing was chosen.
#[tauri::command]
fn import_enrollment(app: tauri::State<App>) -> Result<Option<()>, String> {
    let Some(chosen) = portal::choose_file("Choose the enrollment file")? else {
        return Ok(None);
    };
    let copy = enrollment::stage_copy(&chosen, &app.dirs.incoming())?;
    let reply = match client::request(
        &app.dirs,
        &Request::ImportEnrollment {
            path: copy.display().to_string(),
        },
        Duration::from_secs(60),
    ) {
        Ok(r) => r,
        Err(e) => {
            let _ = std::fs::remove_file(&copy);
            return Err(e);
        }
    };
    if reply.ok {
        Ok(Some(()))
    } else {
        Err(reply.error.unwrap_or_else(|| "import failed".into()))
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
            background_status,
            request_background,
            import_enrollment
        ])
        .run(tauri::generate_context!())
        .expect("error while running the window");
}
