//! SSH connectivity probe used by the onboarding wizard before it runs the
//! slow setup-server command — failing here is cheap (seconds) and lets the
//! user fix their ~/.ssh/config, DNS, or firewall before burning 3–5 minutes.
//!
//! The structured result shape matches `BishopError` on the failure path so
//! the frontend can render the same ErrorBanner it uses for deploys.

use crate::errors::{match_error, BishopError};
use crate::ssh::{self, SshError, SshOpts};
use serde::Serialize;
use std::time::Duration;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SshTestResult {
    pub ok: bool,
    /// On success the output of `uname -a`; on failure a short friendly
    /// description of the ssh error.
    pub message: Option<String>,
    /// Structured failure when we recognize the error shape.
    pub error: Option<BishopError>,
    /// Raw ssh stderr (or exception text) — always present on failure.
    pub raw: Option<String>,
}

#[tauri::command]
pub async fn test_ssh(
    user: String,
    host: String,
    port: Option<u16>,
    identity_file: Option<String>,
) -> Result<SshTestResult, String> {
    // A fresh connection (no ControlMaster reuse), so the test proves the
    // credentials work rather than piggy-backing on an existing master.
    let opts = SshOpts {
        port,
        identity_file: identity_file.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()),
        connect_timeout: Some(10),
        no_multiplex: true,
        tty: false,
    };
    // `uname -a` is cheap, ubiquitous, and gives the frontend something to
    // show ("Connected to Linux ip-… 5.15.0-… x86_64") as positive feedback.
    match ssh::exec_opts(user.trim(), host.trim(), &opts, "uname -a", Duration::from_secs(30)).await {
        Ok(out) => Ok(SshTestResult {
            ok: true,
            message: Some(out.trim().to_string()),
            error: None,
            raw: None,
        }),
        Err(e) => {
            // Match the catalog against ssh's own stderr: the friendly text
            // doesn't contain the phrases the catalog looks for.
            let (raw, friendly) = match e.downcast_ref::<SshError>() {
                Some(se) => (se.raw.clone(), se.friendly.clone()),
                None => (format!("{:#}", e), format!("{:#}", e)),
            };
            Ok(SshTestResult {
                ok: false,
                message: Some(friendly),
                error: match_error(&raw),
                raw: Some(raw),
            })
        }
    }
}
