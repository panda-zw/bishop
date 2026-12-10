//! Health check runner — shells out to `./deploy check <env>` and streams
//! output. No history recording; this is transient read-only diagnostics.
//!
//! Events: `health:<id>` (one or more lines joined by `\n`),
//! `health:<id>:done` with `{ ok, code }`.

use crate::config::project::load_project;
use crate::deploy_script;
use crate::runner::{self, ScriptRun};
use crate::stream::{self, CancelMap};
use crate::validate;
use std::path::PathBuf;
use tauri::{AppHandle, Emitter, State};

#[derive(Default)]
pub struct CheckStreams {
    cancels: CancelMap,
}

#[derive(serde::Serialize, Clone)]
struct CheckDone { ok: bool, code: Option<i32> }

#[tauri::command]
pub async fn start_health_check(
    app: AppHandle,
    streams: State<'_, CheckStreams>,
    project_path: String,
    env: String,
    stream_id: Option<String>,
) -> Result<String, String> {
    let stream_id = validate::stream_id(stream_id)?;
    let project_dir = PathBuf::from(&project_path);
    let script = deploy_script::resolve(&app, &project_dir)
        .map_err(|e| format!("{:#}", e))?;
    let proj = load_project(&project_dir).map_err(|e| format!("{:#}", e))?;
    if !proj.remotes.iter().any(|e| e.name == env) {
        return Err(format!("environment '{}' not found", env));
    }

    let event = format!("health:{}", stream_id);
    let done_event = format!("health:{}:done", stream_id);
    let (cancel_rx, registration) = streams.cancels.register(&stream_id)?;

    let app_handle = app.clone();
    tokio::spawn(async move {
        let _registration = registration;
        let outcome = runner::run(ScriptRun {
            program: script,
            args: vec!["check".into(), env],
            cwd: project_dir,
            envs: vec![],
            capture_log: false,
        }, stream::event_sink(&app_handle, event), cancel_rx).await;
        let _ = app_handle.emit(&done_event, CheckDone { ok: outcome.ok(), code: outcome.code() });
    });

    Ok(stream_id)
}

#[tauri::command]
pub async fn cancel_health_check(streams: State<'_, CheckStreams>, stream_id: String) -> Result<(), String> {
    streams.cancels.cancel(&stream_id);
    Ok(())
}
