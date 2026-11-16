//! KUnifiedPush's provider setting, over D-Bus only. Editing its config file does not reach a running
//! distributor (first demonstrated in Pack PR #8), and the Flatpak has no access to that file anyway.
use std::collections::{BTreeMap, HashMap};
use zbus::{
    blocking::{Connection, Proxy},
    zvariant::{OwnedValue, Value},
};

pub const BUS_NAME: &str = "org.unifiedpush.Distributor.kde";
const PATH: &str = "/Management";
const IFACE: &str = "org.kde.kunifiedpush.Management";
/// The only provider type Collie Whistle speaks (it is ntfy-compatible).
const TYPE: &str = "Ntfy";

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Current {
    /// No provider configured.
    Unset,
    /// Already pointing at the URL we would set.
    Ours,
    /// Something else: replacing it needs the user's say-so.
    Other {
        provider: String,
        config: BTreeMap<String, String>,
    },
}

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    /// The distributor is not on the bus. The app cannot start it from the sandbox.
    NotRunning,
    /// A different provider is set and `replace` was not given.
    NeedsConfirmation(Current),
    Bus(String),
}
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::NotRunning => write!(
                f,
                "KUnifiedPush is not running. Start it in System Settings, Push notifications."
            ),
            Error::NeedsConfirmation(_) => write!(f, "another push provider is set"),
            Error::Bus(e) => write!(f, "{e}"),
        }
    }
}

fn map_err(e: zbus::Error) -> Error {
    let text = e.to_string();
    if text.contains("ServiceUnknown")
        || text.contains("NameHasNoOwner")
        || text.contains("not provided by any .service")
    {
        Error::NotRunning
    } else {
        Error::Bus(text)
    }
}

fn same_url(a: &str, b: &str) -> bool {
    a.trim_end_matches('/') == b.trim_end_matches('/')
}

pub struct Kup {
    conn: Connection,
}

impl Kup {
    pub fn session() -> Result<Self, Error> {
        Ok(Kup {
            conn: Connection::session().map_err(map_err)?,
        })
    }
    pub fn with_connection(conn: Connection) -> Self {
        Kup { conn }
    }

    fn proxy(&self) -> Result<Proxy<'_>, Error> {
        Proxy::new(&self.conn, BUS_NAME, PATH, IFACE).map_err(map_err)
    }

    /// Read the provider id and its configuration. Never changes anything.
    pub fn current(&self, our_url: &str) -> Result<Current, Error> {
        let p = self.proxy()?;
        let id: String = p.call("pushProviderId", &()).map_err(map_err)?;
        if id.is_empty() {
            return Ok(Current::Unset);
        }
        let raw: HashMap<String, OwnedValue> = p
            .call("pushProviderConfiguration", &(id.as_str(),))
            .map_err(map_err)?;
        let config: BTreeMap<String, String> = raw
            .into_iter()
            .map(|(k, v)| {
                let text = String::try_from(v.try_clone().unwrap_or(v))
                    .unwrap_or_else(|_| "(not text)".into());
                (k, text)
            })
            .collect();
        if id == TYPE
            && config
                .get("Url")
                .map(|u| same_url(u, our_url))
                .unwrap_or(false)
        {
            return Ok(Current::Ours);
        }
        Ok(Current::Other {
            provider: id,
            config,
        })
    }

    /// Point KUnifiedPush at `our_url`. A different provider requires the exact state shown in the confirmation.
    /// If it changed after the prompt appeared, return the current state without writing so the caller can ask again.
    /// KUnifiedPush re-registers every client with the new provider, so apps get new endpoints.
    pub fn apply(&self, our_url: &str, confirmed: Option<Current>) -> Result<Current, Error> {
        let before = self.current(our_url)?;
        if confirmed
            .as_ref()
            .is_some_and(|expected| expected != &before)
        {
            return Ok(before);
        }
        if matches!(before, Current::Other { .. }) && confirmed.as_ref() != Some(&before) {
            return Err(Error::NeedsConfirmation(before));
        }
        if before != Current::Ours {
            let mut cfg: HashMap<&str, Value> = HashMap::new();
            cfg.insert("Url", Value::from(our_url));
            self.proxy()?
                .call::<_, _, ()>("setPushProvider", &(TYPE, cfg))
                .map_err(map_err)?;
        }
        let after = self.current(our_url)?;
        if after != Current::Ours {
            return Err(Error::Bus(format!(
                "KUnifiedPush did not accept the setting: {after:?}"
            )));
        }
        Ok(after)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{BufRead, BufReader},
        process::{Child, Command, Stdio},
        sync::{Arc, Mutex},
    };
    use zbus::blocking::connection::Builder;

    pub struct Bus(Child, pub String);
    impl Bus {
        pub fn start() -> Bus {
            let mut c = Command::new("dbus-daemon")
                .args(["--session", "--nofork", "--print-address=1"])
                .stdout(Stdio::piped())
                .spawn()
                .expect("dbus-daemon is needed for these tests");
            let mut addr = String::new();
            BufReader::new(c.stdout.take().unwrap())
                .read_line(&mut addr)
                .unwrap();
            Bus(c, addr.trim().to_string())
        }
        pub fn conn(&self) -> Connection {
            Builder::address(self.1.as_str()).unwrap().build().unwrap()
        }
    }
    impl Drop for Bus {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    /// Stands in for KUnifiedPush's Management interface.
    struct Fake {
        id: Arc<Mutex<String>>,
        url: Arc<Mutex<String>>,
        include_url: Arc<Mutex<bool>>,
        sets: Arc<Mutex<u32>>,
    }
    #[zbus::interface(name = "org.kde.kunifiedpush.Management")]
    impl Fake {
        #[zbus(name = "pushProviderId")]
        fn id(&self) -> String {
            self.id.lock().unwrap().clone()
        }
        #[zbus(name = "pushProviderConfiguration")]
        fn config(&self, _provider: String) -> HashMap<String, OwnedValue> {
            let mut m = HashMap::new();
            if *self.include_url.lock().unwrap() {
                m.insert(
                    "Url".to_string(),
                    OwnedValue::try_from(Value::from(self.url.lock().unwrap().clone())).unwrap(),
                );
            }
            m
        }
        #[zbus(name = "setPushProvider")]
        fn set(&self, provider: String, cfg: HashMap<String, OwnedValue>) {
            *self.id.lock().unwrap() = provider;
            *self.url.lock().unwrap() = String::try_from(cfg["Url"].try_clone().unwrap()).unwrap();
            *self.sets.lock().unwrap() += 1;
        }
    }

    struct Rig {
        _bus: Bus,
        kup: Kup,
        _svc: Connection,
        id: Arc<Mutex<String>>,
        url: Arc<Mutex<String>>,
        sets: Arc<Mutex<u32>>,
    }
    fn rig(id: &str, url: &str) -> Rig {
        rig_with_url(id, Some(url))
    }
    fn rig_with_url(id: &str, url: Option<&str>) -> Rig {
        let bus = Bus::start();
        let (url, include_url) = (url.unwrap_or_default().to_string(), url.is_some());
        let (i, u, include, s) = (
            Arc::new(Mutex::new(id.to_string())),
            Arc::new(Mutex::new(url)),
            Arc::new(Mutex::new(include_url)),
            Arc::new(Mutex::new(0)),
        );
        let svc = Builder::address(bus.1.as_str())
            .unwrap()
            .serve_at(
                PATH,
                Fake {
                    id: i.clone(),
                    url: u.clone(),
                    include_url: include.clone(),
                    sets: s.clone(),
                },
            )
            .unwrap()
            .name(BUS_NAME)
            .unwrap()
            .build()
            .unwrap();
        let kup = Kup::with_connection(bus.conn());
        Rig {
            _bus: bus,
            kup,
            _svc: svc,
            id: i,
            url: u,
            sets: s,
        }
    }
    const OURS: &str = "http://127.0.0.1:18080";

    #[test]
    fn sets_when_nothing_is_configured() {
        let r = rig("", "");
        assert_eq!(r.kup.current(OURS).unwrap(), Current::Unset);
        assert_eq!(r.kup.apply(OURS, None).unwrap(), Current::Ours);
        assert_eq!(
            (
                r.id.lock().unwrap().as_str(),
                r.url.lock().unwrap().as_str()
            ),
            ("Ntfy", OURS)
        );
    }

    #[test]
    fn a_different_provider_is_not_replaced_without_confirmation() {
        let r = rig("Ntfy", "https://ntfy.example/");
        let e = r.kup.apply(OURS, None).unwrap_err();
        match e {
            Error::NeedsConfirmation(Current::Other { provider, config }) => {
                assert_eq!(provider, "Ntfy");
                assert_eq!(config["Url"], "https://ntfy.example/");
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(*r.sets.lock().unwrap(), 0, "declining must not write");
        assert_eq!(r.url.lock().unwrap().as_str(), "https://ntfy.example/");
        let confirmed = Current::Other {
            provider: "Ntfy".into(),
            config: BTreeMap::from([("Url".into(), "https://ntfy.example/".into())]),
        };
        assert_eq!(r.kup.apply(OURS, Some(confirmed)).unwrap(), Current::Ours);
        assert_eq!(r.url.lock().unwrap().as_str(), OURS);
    }

    #[test]
    fn ntfy_without_a_url_is_not_treated_as_unset() {
        let r = rig_with_url("Ntfy", None);
        assert_eq!(
            r.kup.current(OURS).unwrap(),
            Current::Other {
                provider: "Ntfy".into(),
                config: BTreeMap::new()
            }
        );
        assert!(matches!(
            r.kup.apply(OURS, None),
            Err(Error::NeedsConfirmation(Current::Other { .. }))
        ));
        assert_eq!(
            *r.sets.lock().unwrap(),
            0,
            "malformed existing provider must not be overwritten"
        );

        let r = rig("Ntfy", "");
        assert_eq!(
            r.kup.current(OURS).unwrap(),
            Current::Other {
                provider: "Ntfy".into(),
                config: BTreeMap::from([("Url".into(), String::new())]),
            }
        );
        assert!(matches!(
            r.kup.apply(OURS, None),
            Err(Error::NeedsConfirmation(Current::Other { .. }))
        ));
        assert_eq!(
            *r.sets.lock().unwrap(),
            0,
            "empty provider URL must not be overwritten"
        );
    }

    #[test]
    fn confirmation_only_applies_to_the_provider_state_the_user_saw() {
        let r = rig("Ntfy", "https://old.example/");
        let confirmed = r.kup.current(OURS).unwrap();
        *r.id.lock().unwrap() = "OtherProvider".into();
        *r.url.lock().unwrap() = "https://new.example/".into();
        let current = Current::Other {
            provider: "OtherProvider".into(),
            config: BTreeMap::from([("Url".into(), "https://new.example/".into())]),
        };

        assert_eq!(r.kup.apply(OURS, Some(confirmed)).unwrap(), current);
        assert_eq!(
            *r.sets.lock().unwrap(),
            0,
            "stale confirmation must not replace the new provider"
        );
        assert_eq!(r.url.lock().unwrap().as_str(), "https://new.example/");
    }

    #[test]
    fn already_ours_is_left_alone() {
        let r = rig("Ntfy", "http://127.0.0.1:18080/");
        assert_eq!(r.kup.apply(OURS, None).unwrap(), Current::Ours);
        assert_eq!(*r.sets.lock().unwrap(), 0);
    }

    #[test]
    fn missing_distributor_is_reported() {
        let bus = Bus::start();
        let kup = Kup::with_connection(bus.conn());
        assert_eq!(kup.current(OURS).unwrap_err(), Error::NotRunning);
        assert_eq!(kup.apply(OURS, None).unwrap_err(), Error::NotRunning);
    }
}
