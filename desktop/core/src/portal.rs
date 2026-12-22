//! XDG desktop portal calls (all work from a Flatpak without extra permissions):
//! Flatpak `Spawn`, Background `RequestBackground`.
use std::collections::HashMap;
use zbus::{
    block_on, export::ordered_stream::OrderedStreamExt, Connection, Fd, Message, OwnedVariant,
    Proxy, Variant,
};

const DEST: &str = "org.freedesktop.portal.Desktop";
const DESKTOP: &str = "/org/freedesktop/portal/desktop";

pub fn in_flatpak() -> bool {
    std::path::Path::new("/.flatpak-info").exists()
}

/// Ask the Flatpak portal to run `argv` in a new instance of this app (same permissions). The new process is a
/// child of the portal, not of the caller, so it keeps running after the caller exits.
pub fn spawn_in_new_instance(argv: &[&str]) -> Result<u32, String> {
    let cwd = b"/\0".to_vec();
    let argv: Vec<Vec<u8>> = argv.iter().map(|a| format!("{a}\0").into_bytes()).collect();
    let fds: HashMap<u32, Fd> = HashMap::new();
    let envs: HashMap<&str, &str> = HashMap::new();
    let options: HashMap<&str, Variant> = HashMap::new();
    block_on(async {
        let conn = Connection::session().await?;
        Proxy::new(
            &conn,
            "org.freedesktop.portal.Flatpak",
            "/org/freedesktop/portal/Flatpak",
            "org.freedesktop.portal.Flatpak",
        )
        .await?
        .call("Spawn", &(cwd, argv, fds, envs, 0u32, options))
        .await
    })
    .map_err(|e: zbus::Error| e.to_string())
}

/// Call a portal method that answers through a Request object and wait for its `Response` signal.
/// `call` sends the method call with the options dictionary it is given (which carries our `handle_token`).
async fn request(
    conn: &Connection,
    interface: &str,
    call: impl AsyncFnOnce(&Proxy<'_>, HashMap<String, Variant<'static>>) -> zbus::Result<Message>,
    mut options: HashMap<String, Variant<'static>>,
) -> Result<(u32, HashMap<String, OwnedVariant>), String> {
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
    options.insert("handle_token".into(), Variant::from(token.clone()));
    let path = format!("/org/freedesktop/portal/desktop/request/{sender}/{token}");
    // Subscribe before calling, or a fast answer is missed.
    let req = Proxy::new(conn, DEST, path, "org.freedesktop.portal.Request")
        .await
        .map_err(|e| e.to_string())?;
    let mut responses = req
        .receive_signal("Response")
        .await
        .map_err(|e| e.to_string())?;
    let p = Proxy::new(conn, DEST, DESKTOP, interface.to_string())
        .await
        .map_err(|e| e.to_string())?;
    call(&p, options).await.map_err(|e| e.to_string())?;
    let sig = responses
        .next()
        .await
        .ok_or("the portal closed without answering")?;
    sig.body()
        .deserialize::<(u32, HashMap<String, OwnedVariant>)>()
        .map_err(|e| e.to_string())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum BackgroundOutcome {
    Answered { background: bool, autostart: bool },
    Cancelled,
    Failed { code: u32 },
}

fn parse_background_response(
    code: u32,
    results: &HashMap<String, OwnedVariant>,
) -> BackgroundOutcome {
    if code == 1 {
        return BackgroundOutcome::Cancelled;
    }
    if code != 0 {
        return BackgroundOutcome::Failed { code };
    }
    let flag = |k: &str| {
        results
            .get(k)
            .and_then(|v| bool::try_from(v.try_clone().ok()?).ok())
            .unwrap_or(false)
    };
    BackgroundOutcome::Answered {
        background: flag("background"),
        autostart: flag("autostart"),
    }
}

/// Ask to keep running after the window closes and to start at login with `commandline`. The desktop shows its own
/// dialog; the answer is what the user chose.
pub fn request_background(reason: &str, commandline: &[&str]) -> Result<BackgroundOutcome, String> {
    let mut o: HashMap<String, Variant<'static>> = HashMap::new();
    o.insert("reason".into(), Variant::from(reason.to_string()));
    o.insert("autostart".into(), Variant::from(true));
    o.insert(
        "commandline".into(),
        Variant::from(
            commandline
                .iter()
                .map(|s| s.to_string())
                .collect::<Vec<_>>(),
        ),
    );
    o.insert("dbus-activatable".into(), Variant::from(false));
    let (code, results) = block_on(async {
        let conn = Connection::session().await.map_err(|e| e.to_string())?;
        request(
            &conn,
            "org.freedesktop.portal.Background",
            async |p, o| {
                p.call_method("RequestBackground", &(String::new(), o))
                    .await
            },
            o,
        )
        .await
    })?;
    Ok(parse_background_response(code, &results))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn background_response_distinguishes_answer_cancel_and_failure() {
        let mut results = HashMap::new();
        results.insert("background".into(), OwnedVariant::from(true));
        results.insert("autostart".into(), OwnedVariant::from(true));
        assert_eq!(
            parse_background_response(0, &results),
            BackgroundOutcome::Answered {
                background: true,
                autostart: true
            }
        );
        results.insert("autostart".into(), OwnedVariant::from(false));
        assert_eq!(
            parse_background_response(0, &results),
            BackgroundOutcome::Answered {
                background: true,
                autostart: false
            }
        );
        assert_eq!(
            parse_background_response(1, &HashMap::new()),
            BackgroundOutcome::Cancelled
        );
        assert_eq!(
            parse_background_response(2, &HashMap::new()),
            BackgroundOutcome::Failed { code: 2 }
        );
        assert_eq!(
            parse_background_response(0, &HashMap::new()),
            BackgroundOutcome::Answered {
                background: false,
                autostart: false
            }
        );
    }
}
