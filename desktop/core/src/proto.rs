//! What the window and the supervisor say to each other: one JSON line each way over a Unix socket.
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Debug, Clone, Copy, Default, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PairingIntent {
    #[default]
    PairBridge,
    AddReceiver,
}

#[derive(Serialize, Deserialize, Debug, PartialEq)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum Request {
    /// Lightweight liveness probe: returns `ok: true` with no status, account, or enrollment data.
    Ping,
    Status,
    /// Read the phone link in the server's own working directory and environment.
    PhoneLink,
    SetMolly {
        origin: Option<String>,
        parameters: Option<MollyParameters>,
        replace: bool,
    },
    /// Import the enrollment file at `path` (a private copy made by [`crate::enrollment::stage_copy`]).
    /// The supervisor deletes the file whatever the outcome.
    ImportEnrollment {
        path: String,
    },
    PairingCreate {
        host_label: String,
        ttl_seconds: u16,
        #[serde(default)]
        intent: PairingIntent,
        account_id: Option<String>,
        #[serde(default)]
        listen: Option<String>,
        #[serde(default)]
        submit_url: Option<String>,
        /// A random ID the client picks so it can cancel this create before it knows the session.
        #[serde(default)]
        request_id: Option<String>,
    },
    EnrollmentRevoke {
        account_id: Option<String>,
        receiver_id: String,
    },
    PairingStatus {
        session_id: String,
    },
    PairingCancel {
        session_id: String,
    },
    /// Cancel whatever the `pairing_create` with this `request_id` started, even while it still
    /// waits for its first Signal offer. A newer pairing from another create is left alone.
    PairingCancelCreate {
        request_id: String,
    },
    PairingSubmit {
        request_base64: String,
    },
    /// Use `route` to reach the public provider from anywhere. `cloudflare_token` is needed the first time.
    SetRoute {
        route: crate::remote::Route,
        cloudflare_token: Option<String>,
        #[serde(default)]
        endpoint_policy: crate::remote::EndpointPolicy,
    },
    /// Update the endpoint policy (`self_hosted_only` / `allow_external`) on the currently saved route.
    SetEndpointPolicy {
        endpoint_policy: crate::remote::EndpointPolicy,
    },
    /// Stop the public provider and its tunnel (legacy, unconditional management command).
    ClearRoute,
    /// Stop only when the supervisor still owns the route that the client confirmed.
    ClearRouteIf {
        expected_identity: RouteIdentity,
    },
    /// Ensure Pack's Ed25519 SSH tunnel key exists and return its OpenSSH public key string in `detail`.
    SshPublicKey,
    /// Return the configured public Whistle subscriber URL and credentials (`ProviderCredentials`) in `detail`.
    ProviderCredentials,
    SetRelay {
        enabled: bool,
    },
    SetLocalProvider {
        enabled: bool,
    },
    SetBarkup {
        enabled: bool,
        #[serde(default)]
        phone: bool,
        #[serde(default)]
        tunnel: bool,
        /// Ignore `tunnel` and leave access from away as it is now, which the caller may not know.
        #[serde(default)]
        keep_tunnel: bool,
    },
    BarkupPairCreate,
    BarkupPhonePair,
    /// Send a new phone offer to a phone that is already connected. `detail` holds the number to type there and when it
    /// expires, never the offer. It does not turn on phone access.
    BarkupOfferPhone {
        account_id: String,
        receiver_id: String,
    },
    /// Check the public URL from the outside. The reply carries a [`crate::remote::Check`] in `detail`.
    CheckRoute,
    /// Return the Pack host's fixed log locations only when explicitly requested.
    LogsInfo,
    /// Read the most recent lines from a named Pack service log (private control socket only).
    ReadLogs {
        service: String,
        #[serde(default)]
        max_lines: Option<usize>,
    },
    /// Stop the sidecars and exit.
    Stop,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct SidecarStatus {
    /// `running`, `restarting` (exited, waiting to start again), `stopped` or `not-enrolled` (CollieSocket before an import).
    pub state: String,
    pub pid: Option<u32>,
    /// How many times it was started again after exiting.
    pub restarts: u32,
    pub last_exit: Option<String>,
    /// Whether the sidecar answers on its local port.
    pub responding: bool,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct Status {
    pub supervisor_pid: u32,
    #[serde(default)]
    pub pairing_host_label: String,
    pub whistle_url: String,
    pub whistle: SidecarStatus,
    pub colliesocket: SidecarStatus,
    pub enrolled: bool,
    #[serde(default)]
    pub relay_enabled: bool,
    #[serde(default)]
    pub molly_origin: Option<String>,
    #[serde(default)]
    pub molly_incomplete: bool,
    #[serde(default)]
    pub local_provider_enabled: bool,
    #[serde(default)]
    pub devices: Vec<crate::enrollment::Device>,
    #[serde(default)]
    pub devices_verified: bool,
    #[serde(default)]
    pub phone_provider: PhoneProvider,
    /// The public route, when one is set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote: Option<RemoteStatus>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub barkup: Option<BarkupStatus>,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct BarkupStatus {
    #[serde(default)]
    pub phone: bool,
    #[serde(default)]
    pub tunnel: bool,
    pub enabled: bool,
    pub available: bool,
    pub data_dir: std::path::PathBuf,
    pub service: Option<SidecarStatus>,
}

/// The pinned backup/v1 bootstrap. This value is only returned on an explicit pairing request.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BarkupOffer {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub routes: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub certificate: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tunnel: Option<String>,
    pub collie_barkup_pairing: u8,
    pub url: String,
    pub token: String,
    pub expires_at: String,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct RemoteStatus {
    pub route: crate::remote::Route,
    #[serde(default)]
    pub endpoint_policy: crate::remote::EndpointPolicy,
    /// The server URL for the phone's ntfy app.
    pub public_url: String,
    /// Where TLS ends between the phone and the provider.
    pub tls_ends: String,
    pub provider: SidecarStatus,
    /// The tunnel process, when Pack runs one (tuns.sh, Cloudflare).
    pub tunnel: Option<SidecarStatus>,
    /// Revision changes on every committed route mutation; supervisor_pid supplies the incarnation.
    #[serde(default)]
    pub route_revision: u64,
    #[serde(default)]
    pub supervisor_instance: String,
    /// False when the route is saved but its managed provider or tunnel did not start.
    #[serde(default = "default_true")]
    pub active: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_error: Option<String>,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct RouteIdentity {
    pub supervisor_pid: u32,
    pub route_revision: u64,
    #[serde(default)]
    pub supervisor_instance: String,
}

fn default_true() -> bool {
    true
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum RuntimeKind {
    Flatpak,
    NativeDesktop,
    Headless,
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum LogPathSource {
    Supervisor,
    ConfiguredFallback,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct LogFileInfo {
    pub id: String,
    pub file_name: String,
    pub label: String,
    pub exists: bool,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct LogsInfo {
    pub logs_dir: std::path::PathBuf,
    pub runtime_kind: RuntimeKind,
    pub source: LogPathSource,
    pub files: Vec<LogFileInfo>,
}

/// Public Whistle subscriber URL and token returned for [`Request::ProviderCredentials`].
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct ProviderCredentials {
    pub public_url: String,
    pub user: String,
    pub password: String,
    pub tls_ends: String,
}

/// Bounded tail of a Pack-owned service log returned for [`Request::ReadLogs`].
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct LogTail {
    pub service: String,
    pub file_name: String,
    pub lines: Vec<String>,
    pub truncated: bool,
}

#[derive(Serialize, Deserialize, Debug, Clone, Default, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PhoneProvider {
    NoActiveDevice,
    #[default]
    Unverified,
    External,
    DifferentOrigin,
    PublicUnavailable,
    ThisComputer,
}

#[derive(Serialize, Deserialize, Debug, Default)]
pub struct Reply {
    pub ok: bool,
    pub error: Option<String>,
    pub status: Option<Status>,
    /// The command's JSON result, such as a phone link or CollieSocket import response.
    pub detail: Option<serde_json::Value>,
    /// Set when an import's staged copy could not be deleted (on success or failure).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cleanup_warning: Option<String>,
}

impl Reply {
    pub fn err(msg: impl Into<String>) -> Self {
        Reply {
            ok: false,
            error: Some(msg.into()),
            ..Default::default()
        }
    }
}

#[derive(Serialize, Deserialize, PartialEq)]
pub struct MollyParameters(pub String);

impl std::fmt::Debug for MollyParameters {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("[private Molly parameters]")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_remote_status_defaults_to_active_without_route_identity() {
        let status: RemoteStatus = serde_json::from_str(r#"{
            "route":{"kind":"url","url":"https://push.example.org"},
            "endpoint_policy":"self_hosted_only","public_url":"https://push.example.org",
            "tls_ends":"Your proxy","provider":{"state":"running","pid":1,"restarts":0,"last_exit":null,"responding":true},"tunnel":null
        }"#).unwrap();
        assert!(status.active);
        assert_eq!(status.route_revision, 0);
        assert!(status.supervisor_instance.is_empty());
        assert_eq!(status.start_error, None);
    }

    #[test]
    fn old_clear_route_request_keeps_its_wire_shape() {
        let request: Request = serde_json::from_str(r#"{"cmd":"clear_route"}"#).unwrap();
        assert!(matches!(request, Request::ClearRoute));
    }
}
