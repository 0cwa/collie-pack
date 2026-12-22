//! KUnifiedPush's provider setting, over D-Bus only. Editing its config file does not reach a running
//! distributor (first demonstrated in Pack PR #8), and the Flatpak has no access to that file anyway.
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashMap},
    fs, io,
    os::unix::fs::DirBuilderExt,
    path::Path,
};
use zbus::{block_on, Connection, OwnedVariant, Proxy, Variant};

pub const BUS_NAME: &str = "org.unifiedpush.Distributor.kde";
const PATH: &str = "/Management";
const IFACE: &str = "org.kde.kunifiedpush.Management";
/// The only provider type Collie Whistle speaks (it is ntfy-compatible).
const TYPE: &str = "Ntfy";
type Settings = BTreeMap<String, String>;

#[derive(Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
enum RestorePhase {
    #[default]
    NotRequested,
    RequestUncertain,
    Acknowledged,
}

fn read_restore_phase<'de, D: serde::Deserializer<'de>>(
    input: D,
) -> Result<RestorePhase, D::Error> {
    #[derive(serde::Deserialize)]
    #[serde(untagged)]
    enum SavedPhase {
        Phase(RestorePhase),
        LegacyRestoring(bool),
    }

    use serde::Deserialize;
    Ok(match SavedPhase::deserialize(input)? {
        SavedPhase::Phase(phase) => phase,
        // The old flag was written before the D-Bus call.
        SavedPhase::LegacyRestoring(true) => RestorePhase::RequestUncertain,
        SavedPhase::LegacyRestoring(false) => RestorePhase::NotRequested,
    })
}

#[derive(serde::Serialize, serde::Deserialize)]
struct RestorePoint {
    provider: String,
    url: Option<String>,
    auth: Option<String>,
    pack_settings: [u8; 32],
    // Seeing the previous provider proves completion only after we requested restore.
    #[serde(default, alias = "restoring", deserialize_with = "read_restore_phase")]
    phase: RestorePhase,
}

impl RestorePoint {
    fn read(path: &Path) -> Result<Option<Self>, Error> {
        match fs::read(path) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map(Some)
                .map_err(|_| Error::Restore("Pack could not read the saved KDE provider.")),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(_) => Err(Error::Restore(
                "Pack could not read the saved KDE provider.",
            )),
        }
    }

    fn save(&self, path: &Path, replace: bool) -> Result<(), Error> {
        (|| -> io::Result<()> {
            let dir = path
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or(Path::new("."));
            fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(dir)?;
            let directory = fs::File::open(dir)?;
            let file = tempfile::NamedTempFile::new_in(dir)?;
            serde_json::to_writer(&file, self)?;
            file.as_file().sync_all()?;
            if replace {
                file.persist(path)?;
            } else {
                file.persist_noclobber(path)?;
            }
            let synced = directory.sync_all();
            if synced.is_err() && !replace {
                let _ = fs::remove_file(path);
            }
            synced
        })()
        .map_err(|_| {
            Error::Restore("Pack could not save KDE’s previous provider, so no changes were made.")
        })
    }
}

fn fingerprint(config: &Settings) -> [u8; 32] {
    Sha256::digest(serde_json::to_vec(config).expect("string settings serialize")).into()
}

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

#[derive(Clone, serde::Serialize)]
pub struct ProviderDetails {
    pub provider: String,
    pub url: Option<String>,
    pub auth_method: Option<String>,
}

impl ProviderDetails {
    fn new(provider: &str, url: Option<&String>, auth: Option<&String>) -> Self {
        Self {
            provider: provider.into(),
            url: url.and_then(|value| {
                let mut url = url::Url::parse(value).ok()?;
                if !matches!(url.scheme(), "http" | "https") {
                    return None;
                }
                url.set_username("").ok()?;
                url.set_password(None).ok()?;
                url.set_query(None);
                url.set_fragment(None);
                Some(url.as_str().trim_end_matches('/').into())
            }),
            auth_method: auth.cloned(),
        }
    }
}

impl Current {
    pub fn details(&self, pack_url: &str) -> Option<ProviderDetails> {
        match self {
            Self::Unset => None,
            Self::Ours => Some(ProviderDetails {
                provider: TYPE.into(),
                url: Some(pack_url.into()),
                auth_method: Some("None".into()),
            }),
            Self::Other { provider, config } => Some(ProviderDetails::new(
                provider,
                config.get("Url"),
                config.get("AuthMethod"),
            )),
        }
    }
}

pub fn saved_details(path: &Path) -> Result<Option<ProviderDetails>, Error> {
    Ok(RestorePoint::read(path)?.map(|point| {
        ProviderDetails::new(&point.provider, point.url.as_ref(), point.auth.as_ref())
    }))
}

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    /// The distributor is not on the bus. The app cannot start it from the sandbox.
    NotRunning,
    /// A different provider is set and `replace` was not given.
    NeedsConfirmation(Current),
    Restore(&'static str),
    Bus(String),
}
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::NotRunning => write!(
                f,
                "KUnifiedPush is not running. Enable Push notifications in KDE System Settings."
            ),
            Error::NeedsConfirmation(_) => {
                write!(f, "Another KDE push provider is currently selected.")
            }
            Error::Restore(message) => f.write_str(message),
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
        Error::Bus("KDE did not respond to the push settings request. Try again or check KDE System Settings.".into())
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
            conn: block_on(Connection::session()).map_err(map_err)?,
        })
    }
    pub fn with_connection(conn: Connection) -> Self {
        Kup { conn }
    }

    fn call<B, R>(&self, method: &str, body: &B) -> Result<R, Error>
    where
        B: serde::Serialize + zbus::wire::DynamicType,
        R: for<'d> zbus::wire::DynamicDeserialize<'d>,
    {
        block_on(async {
            Proxy::new(&self.conn, BUS_NAME, PATH, IFACE)
                .await?
                .call(method, body)
                .await
        })
        .map_err(map_err)
    }

    /// Read the provider id and its configuration. Never changes anything.
    pub fn current(&self, our_url: &str) -> Result<Current, Error> {
        let id = self.provider()?;
        if id.is_empty() {
            return Ok(Current::Unset);
        }
        let config = self.settings(&id)?;
        if id == TYPE
            && config.get("Url").is_some_and(|u| same_url(u, our_url))
            && config.get("AuthMethod").is_none_or(|value| value == "None")
        {
            return Ok(Current::Ours);
        }
        Ok(Current::Other {
            provider: id,
            config,
        })
    }

    fn provider(&self) -> Result<String, Error> {
        self.call("pushProviderId", &())
    }

    fn settings(&self, provider: &str) -> Result<Settings, Error> {
        let raw: HashMap<String, OwnedVariant> =
            self.call("pushProviderConfiguration", &(provider,))?;
        raw.into_iter()
            .map(|(key, value)| {
                String::try_from(value)
                    .map(|value| (key, value))
                    .map_err(|_| {
                        Error::Restore(
                            "Pack cannot compare these KDE push settings. Change them in KDE System Settings instead.",
                        )
                    })
            })
            .collect()
    }

    fn set(&self, provider: &str, config: &Settings) -> Result<(), Error> {
        let values: HashMap<&str, Variant<'_>> = config
            .iter()
            .map(|(key, value)| (key.as_str(), Variant::from(value.as_str())))
            .collect();
        self.call("setPushProvider", &(provider, values))
    }

    /// Point KUnifiedPush at `our_url`. A different provider requires the exact state shown in the confirmation.
    /// If it changed after the prompt appeared, return the current state without writing so the caller can ask again.
    /// KUnifiedPush re-registers every client with the new provider, so apps get new endpoints.
    pub fn apply(
        &self,
        our_url: &str,
        confirmed: Option<Current>,
        saved: &Path,
    ) -> Result<Current, Error> {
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
        let provider = match before {
            Current::Ours => return Ok(Current::Ours),
            Current::Unset => String::new(),
            Current::Other { ref provider, .. } => provider.clone(),
        };
        let ntfy = self.settings(TYPE)?;
        let config = Settings::from([
            ("Url".into(), our_url.into()),
            ("AuthMethod".into(), "None".into()),
        ]);
        let mut expected = ntfy.clone();
        expected.extend(config.clone());
        let record = RestorePoint {
            url: (provider == TYPE)
                .then(|| ntfy.get("Url").cloned())
                .flatten(),
            auth: (provider == TYPE)
                .then(|| ntfy.get("AuthMethod").cloned())
                .flatten(),
            provider,
            pack_settings: fingerprint(&expected),
            phase: RestorePhase::NotRequested,
        };
        if RestorePoint::read(saved)?.is_some() {
            return Err(Error::Restore("A previous KDE provider is already saved. Restore it or check KDE System Settings before switching again."));
        }
        record.save(saved, false)?;
        let unchanged: Result<bool, Error> =
            (|| Ok(self.current(our_url)? == before && self.settings(TYPE)? == ntfy))();
        if !matches!(unchanged, Ok(true)) {
            fs::remove_file(saved).map_err(|_| {
                Error::Restore("Pack could not clear the unused KDE restore point.")
            })?;
            return Err(unchanged.err().unwrap_or(Error::Restore(
                "KDE push settings changed before Pack switched providers. Review the current provider and try again.",
            )));
        }
        self.set(TYPE, &config)?;
        let after = self.current(our_url)?;
        if after != Current::Ours {
            return Err(Error::Restore("KDE has not confirmed switching to Pack yet. Wait a moment or check KDE System Settings."));
        }
        Ok(after)
    }

    pub fn restore(&self, our_url: &str, saved: &Path) -> Result<Current, Error> {
        let mut point = RestorePoint::read(saved)?
            .ok_or(Error::Restore("Pack has no saved KDE provider to restore."))?;
        let current = self.current(our_url)?;
        let mut settings = Settings::new();
        if point.provider == TYPE {
            settings.insert("Url".into(), point.url.clone().unwrap_or_default());
            settings.insert(
                "AuthMethod".into(),
                point.auth.clone().unwrap_or_else(|| "None".into()),
            );
        }
        if current != Current::Ours && point.phase == RestorePhase::NotRequested {
            return Err(Error::Restore(
                "KDE has not confirmed switching to Pack yet, so your previous provider is still saved. Wait a moment and try again.",
            ));
        }
        if current == Current::Ours && point.phase != RestorePhase::Acknowledged {
            if fingerprint(&self.settings(TYPE)?) != point.pack_settings {
                return Err(Error::Restore(
                    "KDE push settings were changed outside Pack. Restore them in KDE System Settings instead.",
                ));
            }
            if point.phase == RestorePhase::NotRequested {
                point.phase = RestorePhase::RequestUncertain;
                point.save(saved, true)?;
            }
            // An interrupted call may never have reached KDE. A retry is safe to
            // attempt only while the complete Pack settings still match.
            self.set(&point.provider, &settings)?;
            point.phase = RestorePhase::Acknowledged;
            point.save(saved, true)?;
        }
        let provider = self.provider()?;
        let actual = if provider == TYPE {
            self.settings(TYPE)?
        } else {
            Settings::new()
        };
        if provider != point.provider
            || settings
                .iter()
                .any(|(key, value)| actual.get(key) != Some(value))
        {
            return Err(Error::Restore(
                "KDE has not confirmed restoring the previous provider yet. Check KDE System Settings and try again.",
            ));
        }
        fs::remove_file(saved).map_err(|_| {
            Error::Restore("Previous KDE provider restored, but Pack could not remove its saved restore record.")
        })?;
        self.current(our_url)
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
    use zbus::connection::Builder;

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
            block_on(Builder::address(self.1.as_str()).build()).unwrap()
        }
    }
    impl Drop for Bus {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    #[derive(Default)]
    struct Hooks {
        defer_switch: bool,
        queued_provider: Option<String>,
        change_after_save: Option<std::path::PathBuf>,
        non_text: bool,
    }

    /// Stands in for KUnifiedPush's Management interface.
    struct Fake {
        id: Arc<Mutex<String>>,
        url: Arc<Mutex<String>>,
        auth: Arc<Mutex<Option<String>>>,
        secret: Arc<Mutex<Option<String>>>,
        include_url: Arc<Mutex<bool>>,
        sets: Arc<Mutex<u32>>,
        hooks: Arc<Mutex<Hooks>>,
    }
    #[zbus::interface(name = "org.kde.kunifiedpush.Management")]
    impl Fake {
        #[zbus(name = "pushProviderId")]
        fn id(&self) -> String {
            let mut hooks = self.hooks.lock().unwrap();
            let mut id = self.id.lock().unwrap();
            if hooks
                .change_after_save
                .as_ref()
                .is_some_and(|path| path.is_file())
            {
                hooks.change_after_save = None;
                *id = "Gotify".into();
            }
            id.clone()
        }
        #[zbus(name = "pushProviderConfiguration")]
        fn config(&self, _provider: String) -> HashMap<String, OwnedVariant> {
            let mut m = HashMap::new();
            if *self.include_url.lock().unwrap() {
                m.insert(
                    "Url".to_string(),
                    OwnedVariant::try_from(Variant::from(self.url.lock().unwrap().clone()))
                        .unwrap(),
                );
            }
            if let Some(auth) = self.auth.lock().unwrap().as_ref() {
                m.insert(
                    "AuthMethod".into(),
                    OwnedVariant::try_from(Variant::from(auth.clone())).unwrap(),
                );
            }
            if let Some(secret) = self.secret.lock().unwrap().as_ref() {
                m.insert(
                    "Secret".into(),
                    OwnedVariant::try_from(Variant::from(secret.clone())).unwrap(),
                );
            }
            if self.hooks.lock().unwrap().non_text {
                m.insert("Unrecognised".into(), OwnedVariant::from(42u32));
            }
            m
        }
        #[zbus(name = "setPushProvider")]
        fn set(&self, provider: String, cfg: HashMap<String, OwnedVariant>) {
            {
                let mut hooks = self.hooks.lock().unwrap();
                if std::mem::take(&mut hooks.defer_switch) {
                    hooks.queued_provider = Some(provider);
                } else {
                    *self.id.lock().unwrap() = provider;
                }
            }
            if let Some(url) = cfg.get("Url") {
                *self.url.lock().unwrap() = String::try_from(url.try_clone().unwrap()).unwrap();
                *self.include_url.lock().unwrap() = true;
            }
            if let Some(auth) = cfg.get("AuthMethod") {
                *self.auth.lock().unwrap() =
                    Some(String::try_from(auth.try_clone().unwrap()).unwrap());
            }
            *self.sets.lock().unwrap() += 1;
        }
    }

    struct Rig {
        _bus: Bus,
        kup: Kup,
        _svc: Connection,
        id: Arc<Mutex<String>>,
        url: Arc<Mutex<String>>,
        auth: Arc<Mutex<Option<String>>>,
        secret: Arc<Mutex<Option<String>>>,
        sets: Arc<Mutex<u32>>,
        data: tempfile::TempDir,
        hooks: Arc<Mutex<Hooks>>,
    }
    impl Rig {
        fn saved(&self) -> std::path::PathBuf {
            self.data.path().join("previous-provider.json")
        }

        fn apply(&self, confirmed: Option<Current>) -> Result<Current, Error> {
            self.kup.apply(OURS, confirmed, &self.saved())
        }

        fn restore(&self) -> Result<Current, Error> {
            self.kup.restore(OURS, &self.saved())
        }

        fn run_queued_switch(&self) {
            let provider = self.hooks.lock().unwrap().queued_provider.take().unwrap();
            *self.id.lock().unwrap() = provider;
        }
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
        let auth = Arc::new(Mutex::new(None));
        let secret = Arc::new(Mutex::new(None));
        let hooks = Arc::new(Mutex::new(Hooks::default()));
        let svc = block_on(
            Builder::address(bus.1.as_str())
                .serve_at(
                    PATH,
                    Fake {
                        id: i.clone(),
                        url: u.clone(),
                        auth: auth.clone(),
                        secret: secret.clone(),
                        include_url: include.clone(),
                        sets: s.clone(),
                        hooks: hooks.clone(),
                    },
                )
                .name(BUS_NAME)
                .build(),
        )
        .unwrap();
        let kup = Kup::with_connection(bus.conn());
        Rig {
            _bus: bus,
            kup,
            _svc: svc,
            id: i,
            url: u,
            auth,
            secret,
            sets: s,
            data: tempfile::tempdir().unwrap(),
            hooks,
        }
    }
    const OURS: &str = "http://127.0.0.1:18080";

    #[test]
    fn sets_when_nothing_is_configured() {
        let r = rig("", "");
        assert_eq!(r.kup.current(OURS).unwrap(), Current::Unset);
        assert_eq!(r.apply(None).unwrap(), Current::Ours);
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
        let e = r.apply(None).unwrap_err();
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
        assert_eq!(r.apply(Some(confirmed)).unwrap(), Current::Ours);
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
            r.apply(None),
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
            r.apply(None),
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

        assert_eq!(r.apply(Some(confirmed)).unwrap(), current);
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
        assert_eq!(r.apply(None).unwrap(), Current::Ours);
        assert_eq!(*r.sets.lock().unwrap(), 0);
        assert!(!r.saved().exists());
    }

    #[test]
    fn restores_previous_ntfy_after_reopening_pack() {
        use std::os::unix::fs::PermissionsExt;

        let r = rig("Ntfy", "https://old.example/");
        *r.auth.lock().unwrap() = Some("Bearer".into());
        *r.secret.lock().unwrap() = Some("fixture-previous-secret".into());
        let original = r.kup.current(OURS).unwrap();
        assert_eq!(r.apply(Some(original.clone())).unwrap(), Current::Ours);
        assert_eq!(r.auth.lock().unwrap().as_deref(), Some("None"));
        assert_eq!(
            fs::metadata(r.saved()).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert!(!fs::read_to_string(r.saved())
            .unwrap()
            .contains("fixture-previous-secret"));
        let reopened = Kup::with_connection(r._bus.conn());
        assert_eq!(reopened.restore(OURS, &r.saved()).unwrap(), original);
        assert!(!r.saved().exists());
    }

    #[test]
    fn restores_unset_provider() {
        let r = rig("", "");
        assert_eq!(r.apply(None).unwrap(), Current::Ours);
        assert_eq!(r.restore().unwrap(), Current::Unset);
        assert!(!r.saved().exists());
    }

    #[test]
    fn restore_keeps_the_record_while_switch_to_pack_is_queued() {
        let r = rig("", "");
        r.hooks.lock().unwrap().defer_switch = true;
        assert!(matches!(r.apply(None), Err(Error::Restore(_))));
        assert_eq!(r.kup.current(OURS).unwrap(), Current::Unset);
        assert!(matches!(r.restore(), Err(Error::Restore(_))));
        assert!(r.saved().is_file());
        assert_eq!(*r.sets.lock().unwrap(), 1);
        r.run_queued_switch();
        assert_eq!(r.restore().unwrap(), Current::Unset);
        assert!(!r.saved().exists());
    }

    #[test]
    fn queued_restore_is_confirmed_after_reopening_pack() {
        let r = rig("", "");
        assert_eq!(r.apply(None).unwrap(), Current::Ours);
        r.hooks.lock().unwrap().defer_switch = true;
        assert!(matches!(r.restore(), Err(Error::Restore(_))));
        assert!(r.saved().is_file());
        assert!(matches!(r.restore(), Err(Error::Restore(_))));
        assert_eq!(
            *r.sets.lock().unwrap(),
            2,
            "a queued restore is not requested twice"
        );
        r.run_queued_switch();
        let reopened = Kup::with_connection(r._bus.conn());
        assert_eq!(reopened.restore(OURS, &r.saved()).unwrap(), Current::Unset);
        assert!(!r.saved().exists());
    }

    #[test]
    fn restore_can_retry_after_exit_before_the_dbus_request() {
        let r = rig("", "");
        assert_eq!(r.apply(None).unwrap(), Current::Ours);
        let mut saved = RestorePoint::read(&r.saved()).unwrap().unwrap();
        saved.phase = RestorePhase::RequestUncertain;
        saved.save(&r.saved(), true).unwrap();
        assert_eq!(*r.sets.lock().unwrap(), 1);

        let reopened = Kup::with_connection(r._bus.conn());
        assert_eq!(reopened.restore(OURS, &r.saved()).unwrap(), Current::Unset);
        assert_eq!(*r.sets.lock().unwrap(), 2);
        assert!(!r.saved().exists());
    }

    #[test]
    fn recognizes_completed_restore_from_a_legacy_record() {
        let r = rig("", "");
        assert_eq!(r.apply(None).unwrap(), Current::Ours);
        let mut saved: serde_json::Value =
            serde_json::from_slice(&fs::read(r.saved()).unwrap()).unwrap();
        let fields = saved.as_object_mut().unwrap();
        fields.remove("phase");
        fields.insert("restoring".into(), false.into());
        let pending: RestorePoint = serde_json::from_value(saved.clone()).unwrap();
        assert!(pending.phase == RestorePhase::NotRequested);
        saved["restoring"] = true.into();
        fs::write(r.saved(), serde_json::to_vec(&saved).unwrap()).unwrap();

        r.kup.set("", &Settings::new()).unwrap();
        let reopened = Kup::with_connection(r._bus.conn());
        assert_eq!(reopened.restore(OURS, &r.saved()).unwrap(), Current::Unset);
        assert_eq!(*r.sets.lock().unwrap(), 2);
        assert!(!r.saved().exists());
    }

    #[test]
    fn known_prewrite_abort_does_not_leave_a_restore_point() {
        let r = rig("", "");
        r.hooks.lock().unwrap().change_after_save = Some(r.saved());
        assert!(matches!(r.apply(None), Err(Error::Restore(_))));
        assert_eq!(*r.sets.lock().unwrap(), 0);
        assert!(!r.saved().exists());
        let confirmed = r.kup.current(OURS).unwrap();
        assert_eq!(r.apply(Some(confirmed)).unwrap(), Current::Ours);
    }

    #[test]
    fn non_text_settings_cannot_be_confirmed_or_overwritten() {
        let r = rig("Ntfy", "https://old.example/");
        r.hooks.lock().unwrap().non_text = true;
        assert!(matches!(r.apply(None), Err(Error::Restore(_))));
        assert_eq!(*r.sets.lock().unwrap(), 0);
        assert!(!r.saved().exists());
    }

    #[test]
    fn restoring_does_not_overwrite_an_external_change() {
        let r = rig("Ntfy", "https://old.example/");
        let original = r.kup.current(OURS).unwrap();
        assert_eq!(r.apply(Some(original)).unwrap(), Current::Ours);
        *r.url.lock().unwrap() = "https://new.example/".into();
        assert!(matches!(r.restore(), Err(Error::Restore(_))));
        assert_eq!(r.url.lock().unwrap().as_str(), "https://new.example/");
        assert_eq!(*r.sets.lock().unwrap(), 1);
        assert!(r.saved().exists());
    }

    #[test]
    fn changed_ntfy_credentials_block_restore_even_on_the_same_url() {
        let r = rig("Ntfy", "https://old.example/");
        *r.auth.lock().unwrap() = Some("Bearer".into());
        *r.secret.lock().unwrap() = Some("fixture-previous-secret".into());
        assert_eq!(
            r.apply(Some(r.kup.current(OURS).unwrap())).unwrap(),
            Current::Ours
        );
        *r.secret.lock().unwrap() = Some("fixture-new-secret".into());
        assert!(matches!(r.restore(), Err(Error::Restore(_))));
        assert_eq!(*r.sets.lock().unwrap(), 1);
        assert_eq!(r.auth.lock().unwrap().as_deref(), Some("None"));
    }

    #[test]
    fn missing_distributor_is_reported() {
        let bus = Bus::start();
        let kup = Kup::with_connection(bus.conn());
        assert_eq!(kup.current(OURS).unwrap_err(), Error::NotRunning);
        let data = tempfile::tempdir().unwrap();
        assert_eq!(
            kup.apply(OURS, None, &data.path().join("previous-provider.json"))
                .unwrap_err(),
            Error::NotRunning
        );
    }
}
