//! What the window and the supervisor say to each other: one JSON line each way over a Unix socket.
use serde::{Deserialize, Serialize};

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
    pub whistle_url: String,
    pub whistle: SidecarStatus,
    pub colliesocket: SidecarStatus,
    pub enrolled: bool,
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
