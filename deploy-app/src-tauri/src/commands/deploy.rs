//! Deploy + restart commands.
//!
//! Deploy shells out to the project's `./deploy <env>` script (we don't reimplement
//! it — the script is the canonical engine). Stdout+stderr are merged and streamed
//! as `deploy:<stream_id>` Tauri events (several lines per event, joined by `\n`).
//! A final `deploy:<stream_id>:done` event carries the exit status.
//!
//! Only one deploy per (project, env) runs at a time.
//!
//! Restart hits the remote directly via SSH, matching the CLI's restart command.

use crate::audit;
use crate::config::project::load_project;
use crate::db::Db;
use crate::deploy_script;
use crate::errors;
use crate::runner::{self, ScriptRun};
use crate::ssh;
use crate::stream::{self, CancelMap};
use crate::validate;
use chrono::Utc;
use parking_lot::Mutex;
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;
use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_notification::NotificationExt;

type ActiveSet = Arc<Mutex<HashSet<(String, String)>>>;

#[derive(Default)]
pub struct DeployStreams {
    cancels: CancelMap,
    /// `(canonical project path, env)` pairs with a deploy in flight.
    active: ActiveSet,
}

/// Holds a `(project, env)` slot in [`DeployStreams::active`] and frees it
/// when the deploy task ends (however it ends).
struct ActiveDeploy {
    set: ActiveSet,
    key: (String, String),
}

impl ActiveDeploy {
    fn claim(set: &ActiveSet, project: &str, env: &str) -> Result<Self, String> {
        let key = (project.to_string(), env.to_string());
        if !set.lock().insert(key.clone()) {
            return Err(format!("A deploy to {} is already running.", env));
        }
        Ok(Self { set: set.clone(), key })
    }
}

impl Drop for ActiveDeploy {
    fn drop(&mut self) {
        self.set.lock().remove(&self.key);
    }
}

#[tauri::command]
pub async fn start_deploy(
    app: AppHandle,
    streams: State<'_, DeployStreams>,
    project_path: String,
    env: String,
    stream_id: Option<String>,
) -> Result<String, String> {
    let stream_id = validate::stream_id(stream_id)?;
    let project_dir = PathBuf::from(&project_path);
    let script = deploy_script::resolve(&app, &project_dir)
        .map_err(|e| format!("{:#}", e))?;

    // Validate env name is real.
    let proj = load_project(&project_dir).map_err(|e| format!("{:#}", e))?;
    if !proj.remotes.iter().any(|e| e.name == env) {
        return Err(format!("environment '{}' not found", env));
    }
    let active = ActiveDeploy::claim(&streams.active, &proj.path, &env)?;

    let event = format!("deploy:{}", stream_id);
    let done_event = format!("deploy:{}:done", stream_id);
    let error_event = format!("deploy:{}:error", stream_id);

    let (cancel_rx, registration) = streams.cancels.register(&stream_id)?;

    let started_at = Utc::now();
    let actor = audit::actor_id();
    let db = app.state::<Db>().inner().clone();
    let deploy_id = match db.insert_start(&project_path, &env, started_at, &actor) {
        Ok(id) => Some(id),
        Err(e) => { tracing::warn!("failed to record deploy start: {}", e); None }
    };

    audit::audit("deploy.start", serde_json::json!({
        "project_path": project_path,
        "env": env,
        "deploy_id": deploy_id,
    }));

    let app_handle = app.clone();
    tokio::spawn(async move {
        let _active = active;
        let _registration = registration;
        let outcome = runner::run(ScriptRun {
            program: script,
            args: vec![env.clone()],
            cwd: project_dir,
            envs: vec![],
            capture_log: true,
        }, stream::event_sink(&app_handle, event), cancel_rx).await;

        let ok = outcome.ok();
        let code = outcome.code();
        let cancelled = outcome.cancelled;
        let status_str = if cancelled { "cancelled" } else if ok { "success" } else { "failed" };
        // Head + tail capped (see LogCap) so memory, SQLite and IPC stay bounded.
        let log = outcome.log;

        if let Some(id) = deploy_id {
            if let Err(e) = db.update_finish(id, Utc::now(), status_str, code, &log) {
                tracing::warn!("failed to record deploy finish: {}", e);
            }
        }

        // Translate raw bash/docker/ssh output into a structured error if we
        // recognize the failure shape. Emits *before* the `done` event so the
        // frontend can stage the banner before marking the task finished.
        if !ok && !cancelled {
            if let Some(err) = errors::match_log_error(&log) {
                audit::audit("deploy.error_matched", serde_json::json!({
                    "deploy_id": deploy_id,
                    "code": err.code,
                }));
                let _ = app_handle.emit(&error_event, &err);
            }
        }

        audit::audit("deploy.finish", serde_json::json!({
            "deploy_id": deploy_id,
            "status": status_str,
            "exit_code": code,
        }));

        notify_deploy_done(&app_handle, &env, status_str);

        let _ = app_handle.emit(&done_event, DeployDone { ok, code });
    });

    Ok(stream_id)
}

#[tauri::command]
pub async fn cancel_deploy(streams: State<'_, DeployStreams>, stream_id: String) -> Result<(), String> {
    streams.cancels.cancel(&stream_id);
    Ok(())
}

#[tauri::command]
pub async fn restart_service(project_path: String, env: String, service: String) -> Result<(), String> {
    let proj = load_project(&PathBuf::from(&project_path)).map_err(|e| format!("{:#}", e))?;
    let environment = proj.remotes.into_iter().find(|e| e.name == env)
        .ok_or_else(|| format!("environment '{}' not found", env))?;

    // Accept either a bare compose service name ("app", "postgres") or a full
    // container name ("myapp-staging-worker") and strip the app_name prefix so
    // `docker compose restart` receives the compose service name it expects.
    let prefix = format!("{}-", environment.app_name);
    let service = service.strip_prefix(&prefix).unwrap_or(&service).to_string();

    // `.env` is NOT sourced: it's data, and sourcing it ran any `$()` or
    // backtick in a value as a shell command on the server. Compose reads the
    // project's `.env` itself for interpolation, and services get it through
    // their `env_file`.
    // Recreate rather than `docker compose restart`: a plain restart reuses
    // the container, so values changed in .env (the env editor restarts the
    // app on close) never took effect. APP_VERSION is set as deploy does, so
    // an image tag of ${APP_VERSION} still resolves.
    let svc = shell_quote(&service);
    let app_dir = &environment.app_dir;
    let cmd = format!(
        "cd {dir} && APP_VERSION={ver} docker compose -f docker-compose.prod.yml up -d --no-deps --force-recreate -- {svc}",
        dir = shell_quote(app_dir),
        ver = shell_quote(&environment.name),
        svc = svc,
    );
    ssh::exec(&environment.ssh_user, &environment.ssh_host, &cmd).await
        .map(|_| ())
        .map_err(|e| format!("{:#}", e))
}

#[derive(serde::Serialize, Clone)]
struct DeployDone {
    ok: bool,
    code: Option<i32>,
}

/// Fire an OS notification only when the main window isn't currently in the
/// foreground — avoids redundant alerts when the user is watching the modal.
fn notify_deploy_done(app: &AppHandle, env: &str, status: &str) {
    let visible_and_focused = app
        .get_webview_window("main")
        .map(|w| matches!((w.is_visible(), w.is_focused()), (Ok(true), Ok(true))))
        .unwrap_or(false);
    if visible_and_focused { return; }

    let (title, body) = match status {
        "success"   => ("Deploy succeeded", format!("{} is live.", env)),
        "failed"    => ("Deploy failed",    format!("{} returned a non-zero exit.", env)),
        "cancelled" => ("Deploy cancelled", format!("{} was cancelled.", env)),
        _           => ("Deploy finished",  format!("{}: {}", env, status)),
    };

    if let Err(e) = app.notification().builder().title(title).body(body).show() {
        tracing::warn!("notification failed: {}", e);
    }
}

fn shell_quote(s: &str) -> String {
    let escaped = s.replace('\'', "'\\''");
    format!("'{}'", escaped)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_deploy_per_project_env() {
        let set: ActiveSet = Default::default();
        let a = ActiveDeploy::claim(&set, "/p", "staging").unwrap();
        let err = ActiveDeploy::claim(&set, "/p", "staging").err().unwrap();
        assert_eq!(err, "A deploy to staging is already running.");
        let _other_env = ActiveDeploy::claim(&set, "/p", "production").unwrap();
        let _other_project = ActiveDeploy::claim(&set, "/q", "staging").unwrap();
        drop(a);
        assert!(ActiveDeploy::claim(&set, "/p", "staging").is_ok());
    }
}
