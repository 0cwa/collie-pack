//! XDG desktop portal calls (all work from a Flatpak without extra permissions):
//! Flatpak `Spawn`, Background `RequestBackground`, FileChooser `OpenFile`.
use std::{collections::HashMap, path::PathBuf};
use zbus::{
    blocking::{Connection, Proxy},
    zvariant::{Fd, OwnedValue, Value},
};

const DEST: &str = "org.freedesktop.portal.Desktop";
const DESKTOP: &str = "/org/freedesktop/portal/desktop";

pub fn in_flatpak() -> bool {
    std::path::Path::new("/.flatpak-info").exists()
}

/// Ask the Flatpak portal to run `argv` in a new instance of this app (same permissions). The new process is a
/// child of the portal, not of the caller, so it keeps running after the caller exits.
pub fn spawn_in_new_instance(argv: &[&str]) -> Result<u32, String> {
    let conn = Connection::session().map_err(|e| e.to_string())?;
    let p = Proxy::new(
        &conn,
        "org.freedesktop.portal.Flatpak",
        "/org/freedesktop/portal/Flatpak",
        "org.freedesktop.portal.Flatpak",
    )
    .map_err(|e| e.to_string())?;
    let cwd = b"/\0".to_vec();
    let argv: Vec<Vec<u8>> = argv.iter().map(|a| format!("{a}\0").into_bytes()).collect();
    let fds: HashMap<u32, Fd> = HashMap::new();
    let envs: HashMap<&str, &str> = HashMap::new();
    let options: HashMap<&str, Value> = HashMap::new();
    p.call("Spawn", &(cwd, argv, fds, envs, 0u32, options))
        .map_err(|e| e.to_string())
}

/// Call a portal method that answers through a Request object and wait for its `Response` signal.
/// `call` sends the method call with the options dictionary it is given (which carries our `handle_token`).
fn request(
    conn: &Connection,
    interface: &str,
    call: impl FnOnce(&Proxy<'_>, HashMap<String, Value<'static>>) -> zbus::Result<zbus::Message>,
    mut options: HashMap<String, Value<'static>>,
) -> Result<(u32, HashMap<String, OwnedValue>), String> {
    let sender = conn
        .unique_name()
        .ok_or("no bus name")?
        .trim_start_matches(':')
        .replace('.', "_");
    let token = format!(
        "pack{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.subsec_nanos())
            .unwrap_or(0)
    );
    options.insert("handle_token".into(), Value::from(token.clone()));
    let path = format!("/org/freedesktop/portal/desktop/request/{sender}/{token}");
    // Subscribe before calling, or a fast answer is missed.
    let req = Proxy::new(conn, DEST, path, "org.freedesktop.portal.Request")
        .map_err(|e| e.to_string())?;
    let mut responses = req.receive_signal("Response").map_err(|e| e.to_string())?;
    let p = Proxy::new(conn, DEST, DESKTOP, interface.to_string()).map_err(|e| e.to_string())?;
    call(&p, options).map_err(|e| e.to_string())?;
    let sig = responses
        .next()
        .ok_or("the portal closed without answering")?;
    sig.body()
        .deserialize::<(u32, HashMap<String, OwnedValue>)>()
        .map_err(|e| e.to_string())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub struct BackgroundResult {
    /// The user allowed running in the background.
    pub background: bool,
    /// The portal installed the autostart entry.
    pub autostart: bool,
}

/// Ask to keep running after the window closes and to start at login with `commandline`. The desktop shows its own
/// dialog; the answer is what the user chose.
pub fn request_background(reason: &str, commandline: &[&str]) -> Result<BackgroundResult, String> {
    let conn = Connection::session().map_err(|e| e.to_string())?;
    let mut o: HashMap<String, Value<'static>> = HashMap::new();
    o.insert("reason".into(), Value::from(reason.to_string()));
    o.insert("autostart".into(), Value::from(true));
    o.insert(
        "commandline".into(),
        Value::from(
            commandline
                .iter()
                .map(|s| s.to_string())
                .collect::<Vec<_>>(),
        ),
    );
    o.insert("dbus-activatable".into(), Value::from(false));
    let (code, results) = request(
        &conn,
        "org.freedesktop.portal.Background",
        |p, o| p.call_method("RequestBackground", &(String::new(), o)),
        o,
    )?;
    if code != 0 {
        return Ok(BackgroundResult {
            background: false,
            autostart: false,
        });
    }
    let flag = |k: &str| {
        results
            .get(k)
            .and_then(|v| bool::try_from(v.try_clone().ok()?).ok())
            .unwrap_or(false)
    };
    Ok(BackgroundResult {
        background: flag("background"),
        autostart: flag("autostart"),
    })
}

/// The portal's file chooser. `None` if the user cancelled. In a Flatpak the returned path is a document-portal
/// path (`/run/user/<uid>/doc/...`) that this app can read.
pub fn choose_file(title: &str) -> Result<Option<PathBuf>, String> {
    let conn = Connection::session().map_err(|e| e.to_string())?;
    let mut o: HashMap<String, Value<'static>> = HashMap::new();
    o.insert("modal".into(), Value::from(true));
    let title = title.to_string();
    let (code, results) = request(
        &conn,
        "org.freedesktop.portal.FileChooser",
        |p, o| p.call_method("OpenFile", &(String::new(), title, o)),
        o,
    )?;
    if code != 0 {
        return Ok(None);
    }
    let uris = results
        .get("uris")
        .and_then(|v| Vec::<String>::try_from(v.try_clone().ok()?).ok())
        .unwrap_or_default();
    Ok(uris.first().and_then(|u| file_uri_to_path(u)))
}

pub fn file_uri_to_path(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    let rest = rest.strip_prefix("localhost").unwrap_or(rest);
    let bytes = rest.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 3 <= bytes.len() {
            let h = std::str::from_utf8(&bytes[i + 1..i + 3]).ok()?;
            out.push(u8::from_str_radix(h, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    use std::os::unix::ffi::OsStringExt;
    Some(PathBuf::from(std::ffi::OsString::from_vec(out)))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn uris_decode() {
        assert_eq!(
            file_uri_to_path("file:///run/user/1000/doc/ab/My%20file.json").unwrap(),
            PathBuf::from("/run/user/1000/doc/ab/My file.json")
        );
        assert_eq!(
            file_uri_to_path("file:///a%2").unwrap_or_default(),
            PathBuf::from("/a%2")
        );
        assert!(file_uri_to_path("https://x/y").is_none());
    }
}
