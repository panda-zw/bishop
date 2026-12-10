//! Generic streamer for `./deploy <subcommand> <env>` invocations — used by
//! the setup wizard for `setup-server` and `setup-app`. Same shape as the
//! health-check runner but with an arbitrary (validated) subcommand argument.
//!
//! Events: `step:<id>` (one or more lines joined by `\n`),
//! `step:<id>:done` with `{ ok, code }`.

use crate::config::project::load_project;
use crate::deploy_script;
use crate::runner::{self, ScriptRun};
use crate::stream::{self, CancelMap};
use crate::validate;
use std::path::PathBuf;
use tauri::{AppHandle, Emitter, State};

#[derive(Default)]
pub struct StepStreams {
    cancels: CancelMap,
}

#[derive(serde::Serialize, Clone)]
struct StepDone { ok: bool, code: Option<i32> }

/// Whitelist of CLI subcommands the UI is allowed to invoke through this
/// generic runner. Extend deliberately — this is a shell boundary.
const ALLOWED: &[&str] = &["setup-server", "setup-app", "setup-github"];

/// Extra environment for the script. setup-server takes the Let's Encrypt
/// contact from `ACME_EMAIL`; only a valid address is passed through.
fn step_env(subcommand: &str, acme_email: Option<&str>) -> Result<Vec<(String, String)>, String> {
    let mut envs = Vec::new();
    if subcommand == "setup-server" {
        if let Some(email) = acme_email.map(str::trim).filter(|s| !s.is_empty()) {
            validate::email(email)?;
            envs.push(("ACME_EMAIL".to_string(), email.to_string()));
        }
    }
    Ok(envs)
}

#[tauri::command]
pub async fn start_cli_step(
    app: AppHandle,
    streams: State<'_, StepStreams>,
    project_path: String,
    subcommand: String,
    env: String,
    stream_id: Option<String>,
    acme_email: Option<String>,
) -> Result<String, String> {
    if !ALLOWED.contains(&subcommand.as_str()) {
        return Err(format!("subcommand '{}' is not allowed", subcommand));
    }
    let stream_id = validate::stream_id(stream_id)?;
    let envs = step_env(&subcommand, acme_email.as_deref())?;

    let project_dir = PathBuf::from(&project_path);
    let script = deploy_script::resolve(&app, &project_dir)
        .map_err(|e| format!("{:#}", e))?;

    let proj = load_project(&project_dir).map_err(|e| format!("{:#}", e))?;
    if !proj.remotes.iter().any(|e| e.name == env) {
        return Err(format!("environment '{}' not found", env));
    }

    let event = format!("step:{}", stream_id);
    let done_event = format!("step:{}:done", stream_id);
    let (cancel_rx, registration) = streams.cancels.register(&stream_id)?;

    let app_handle = app.clone();
    tokio::spawn(async move {
        let _registration = registration;
        let outcome = runner::run(ScriptRun {
            program: script,
            args: vec![subcommand, env],
            cwd: project_dir,
            envs,
            capture_log: false,
        }, stream::event_sink(&app_handle, event), cancel_rx).await;
        let _ = app_handle.emit(&done_event, StepDone { ok: outcome.ok(), code: outcome.code() });
    });

    Ok(stream_id)
}

#[tauri::command]
pub async fn cancel_cli_step(streams: State<'_, StepStreams>, stream_id: String) -> Result<(), String> {
    streams.cancels.cancel(&stream_id);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn acme_email_only_for_setup_server() {
        assert_eq!(
            step_env("setup-server", Some(" ops@example.org ")).unwrap(),
            vec![("ACME_EMAIL".to_string(), "ops@example.org".to_string())]
        );
        assert!(step_env("setup-server", Some("")).unwrap().is_empty());
        assert!(step_env("setup-server", None).unwrap().is_empty());
        assert!(step_env("setup-app", Some("ops@example.org")).unwrap().is_empty());
        assert!(step_env("setup-server", Some("not an email")).is_err());
    }
}
