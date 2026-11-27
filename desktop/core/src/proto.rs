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
    Status,
    /// Read the phone link in the server's own working directory and environment.
    PhoneLink,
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
    /// Stop the public provider and its tunnel.
    ClearRoute,
    SetRelay {
        enabled: bool,
    },
    SetLocalProvider {
        enabled: bool,
    },
    SetBarkup {
        enabled: bool,
    },
    BarkupPairCreate,
    /// Check the public URL from the outside. The reply carries a [`crate::remote::Check`] in `detail`.
    CheckRoute,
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
    pub enabled: bool,
    pub available: bool,
    pub data_dir: std::path::PathBuf,
    pub service: Option<SidecarStatus>,
}

/// The pinned backup/v1 bootstrap. This value is only returned on an explicit pairing request.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BarkupOffer {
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
