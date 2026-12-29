//! Local desktop enrollment. Only account IDs and the chosen origin persist in Pack.
use crate::{
    enrollment::{self, Device},
    paths::Dirs,
    remote::{self, EndpointPolicy, PublicConfig},
};
use serde::{Deserialize, Serialize};
use std::{fs, path::Path, time::Duration};

#[derive(Serialize, Deserialize)]
pub(crate) struct Policy {
    pub origin: String,
    accounts: Vec<String>,
}

fn valid_id(id: &str) -> bool {
    id.len() == 36
        && id.bytes().enumerate().all(|(i, b)| match i {
            8 | 13 | 18 | 23 => b == b'-',
            _ => b.is_ascii_digit() || (b'a'..=b'f').contains(&b),
        })
}

impl Policy {
    pub fn new(
        origin: &str,
        devices: &[Device],
        line: Option<&str>,
        replace: bool,
    ) -> Result<Self, String> {
        let origin = remote::https_origin(origin)?;
        let incoming = if let Some(line) = line {
            if line.len() > 4096 {
                return Err("Molly parameters are too long.".into());
            }
            let fields: Vec<_> = line.split(' ').collect();
            let ["connection", "add", id, _, _, endpoint] = fields.as_slice() else {
                return Err("Paste the complete connection add line from Molly.".into());
            };
            if !valid_id(id)
                || url::Url::parse(endpoint)
                    .ok()
                    .is_none_or(|u| u.origin().ascii_serialization() != origin)
            {
                return Err("Check the account and push server in Molly’s parameters.".into());
            }
            if replace
                && !devices
                    .iter()
                    .any(|d| d.mode == "molly_primary" && d.account_id.as_deref() == Some(*id))
            {
                return Err("There is no Molly primary for this account to replace.".into());
            }
            Some(*id)
        } else {
            if replace || !devices.iter().any(|d| d.mode == "molly_primary") {
                return Err("Paste Molly’s server parameters first.".into());
            }
            None
        };
        let mut accounts = vec![];
        for device in devices {
            let id = device
                .account_id
                .as_deref()
                .filter(|s| valid_id(s))
                .ok_or("Verify existing accounts before enabling Molly.")?;
            // Replacement retires all receivers of this account in CollieSocket.
            if !(replace && incoming == Some(id))
                && device.active == Some(true)
                && device.endpoint_origin.as_deref() != Some(&origin)
            {
                return Err(
                    "All active devices must use the same push server. Pack cannot move multiple Molly accounts one at a time. Keep the existing server.".into(),
                );
            }
            accounts.push(id.to_owned());
        }
        if let Some(id) = incoming {
            accounts.push(id.to_owned());
        }
        accounts.sort();
        accounts.dedup();
        Ok(Self { origin, accounts })
    }

    pub fn covers(&self, devices: &[Device]) -> bool {
        devices
            .iter()
            .filter(|d| d.mode == "molly_primary" && d.active == Some(true))
            .all(|d| {
                d.endpoint_origin.as_ref() == Some(&self.origin)
                    && d.account_id
                        .as_ref()
                        .is_some_and(|id| self.accounts.contains(id))
            })
    }

    pub fn compatible(&self, route: Option<&PublicConfig>) -> bool {
        route.is_none_or(|r| {
            r.endpoint_policy == EndpointPolicy::AllowExternal
                || r.route.public_url() == self.origin
        })
    }

    pub fn load(dirs: &Dirs) -> Option<Self> {
        let p: Self =
            serde_json::from_slice(&fs::read(dirs.data.join("molly-primary.json")).ok()?).ok()?;
        (remote::https_origin(&p.origin).ok()? == p.origin
            && !p.accounts.is_empty()
            && p.accounts.iter().all(|id| valid_id(id)))
        .then_some(p)
    }

    pub fn save(dirs: &Dirs, policy: Option<&Self>) -> Result<(), String> {
        let path = dirs.data.join("molly-primary.json");
        if let Some(p) = policy {
            return remote::write_private(&path, &serde_json::to_vec(p).unwrap());
        }
        match fs::remove_file(path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                Err("Could not disable Molly wakes.".into())
            }
            _ => Ok(()),
        }
    }

    pub fn apply(&self, env: &mut Vec<(String, String)>) {
        env.retain(|(key, _)| key != "MOLLY_ALLOWED_ENDPOINTS" && key != "MOLLY_MOLLY_PRIMARY");
        env.extend([
            ("MOLLY_MOLLY_PRIMARY".into(), "true".into()),
            (
                "MOLLY_ALLOWED_UUIDS".into(),
                serde_json::json!(self.accounts).to_string(),
            ),
            (
                "MOLLY_ALLOWED_ENDPOINTS".into(),
                serde_json::json!([self.origin]).to_string(),
            ),
        ]);
    }
}

pub(crate) fn import(
    bin: &Path,
    dirs: &Dirs,
    env: &[(String, String)],
    line: &str,
    replace: bool,
) -> Result<bool, String> {
    let mut command = crate::process::colliesocket_command(bin);
    command
        .arg("-c")
        .arg(dirs.colliesocket_config())
        .args(["connection", "import-molly"])
        .envs(env.iter().cloned());
    if replace {
        command.arg("--replace");
    }
    let (status, out, _) =
        enrollment::run_with_input(&mut command, Duration::from_secs(40), Some(line.as_bytes()))?;
    let receipt: serde_json::Value = serde_json::from_str(&out).unwrap_or_default();
    if !status.success() || receipt["registered"] != true || receipt["mode"] != "molly_primary" {
        return Err("CollieSocket did not confirm registration. Check the parameters, existing account and installed sidecar version.".into());
    }
    Ok(receipt["provider_accepted"] == true)
}
