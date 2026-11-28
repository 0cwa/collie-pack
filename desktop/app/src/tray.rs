//! KDE's system tray item lives with the desktop supervisor.
use pack_core::paths::APP_ID;
use std::{
    process::{Command, Stdio},
    thread,
};
use zbus::{
    blocking::{connection::Builder, Proxy},
    fdo,
};

const ITEM_PATH: &str = "/StatusNotifierItem";
const WATCHER: &str = "org.kde.StatusNotifierWatcher";

struct PackTray;

#[zbus::interface(name = "org.kde.StatusNotifierItem")]
impl PackTray {
    #[zbus(property)]
    fn id(&self) -> &str {
        APP_ID
    }

    #[zbus(property)]
    fn title(&self) -> &str {
        "Collie Pack"
    }

    #[zbus(property)]
    fn category(&self) -> &str {
        "ApplicationStatus"
    }

    #[zbus(property)]
    fn status(&self) -> &str {
        "Active"
    }

    #[zbus(property)]
    fn icon_name(&self) -> &str {
        APP_ID
    }

    #[zbus(property)]
    fn item_is_menu(&self) -> bool {
        false
    }

    fn activate(&self, _x: i32, _y: i32) -> fdo::Result<()> {
        let open_window = || {
            Command::new(std::env::current_exe()?)
                .arg("window")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .spawn()
        };
        let mut window = open_window().map_err(|error| fdo::Error::Failed(error.to_string()))?;
        thread::spawn(move || {
            let _ = window.wait();
        });
        Ok(())
    }
}

pub fn start() {
    thread::spawn(|| {
        if let Err(error) = serve() {
            eprintln!("Collie Pack system tray unavailable: {error}");
        }
    });
}

fn serve() -> zbus::Result<()> {
    let connection = Builder::session()?.serve_at(ITEM_PATH, PackTray)?.build()?;
    let watcher = Proxy::new(&connection, WATCHER, "/StatusNotifierWatcher", WATCHER)?;
    let mut owners = watcher.receive_owner_changed()?;
    // Subscribe first so a watcher that starts during the initial registration cannot be missed.
    let _ = watcher.call::<_, _, ()>("RegisterStatusNotifierItem", &(ITEM_PATH,));
    while let Some(owner) = owners.next() {
        if owner.is_some() {
            let _ = watcher.call::<_, _, ()>("RegisterStatusNotifierItem", &(ITEM_PATH,));
        }
    }
    Ok(())
}
