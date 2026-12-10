//! `docker stats` streaming for live CPU/memory of app containers.
//! One ssh process per stream, emitting one `--format json` object per
//! `metrics:<id>` event, and `metrics:<id>:end` with `{ ok, message }` once
//! the stream ends.
//!
//! Runs under `ssh -tt` (see logs.rs) so stopping the stream also stops
//! `docker stats` on the server. In a tty, docker stats redraws the screen
//! with ANSI escapes, so each JSON object is cut out of its line.

use crate::commands::logs::run_ssh_stream;
use crate::config::project::load_project;
use crate::stream::CancelMap;
use crate::validate;
use std::path::PathBuf;
use tauri::{AppHandle, Emitter, State};

#[derive(Default)]
pub struct MetricsStreams {
    cancels: CancelMap,
}

/// The `{…}` part of a docker stats line, without screen-control escapes.
fn json_object(line: &str) -> Option<&str> {
    let start = line.find('{')?;
    let end = line.rfind('}')?;
    (end > start).then(|| &line[start..=end])
}

#[tauri::command]
pub async fn start_metrics(
    app: AppHandle,
    streams: State<'_, MetricsStreams>,
    project_path: String,
    env: String,
    stream_id: Option<String>,
) -> Result<String, String> {
    let stream_id = validate::stream_id(stream_id)?;
    let proj = load_project(&PathBuf::from(&project_path)).map_err(|e| format!("{:#}", e))?;
    let environment = proj.remotes.into_iter().find(|e| e.name == env)
        .ok_or_else(|| format!("environment '{}' not found", env))?;

    let event = format!("metrics:{}", stream_id);
    let end_event = format!("metrics:{}:end", stream_id);
    let (cancel_rx, registration) = streams.cancels.register(&stream_id)?;

    let user = environment.ssh_user.clone();
    let host = environment.ssh_host.clone();
    // docker stats streams one JSON object per line per container.
    let cmd = "docker stats --no-trunc --format '{{json .}}'";

    let app_handle = app.clone();
    tokio::spawn(async move {
        let _registration = registration;
        let app_out = app_handle.clone();
        let on_line = move |line: String| {
            if line.starts_with("[stderr] ") {
                return;
            }
            if let Some(obj) = json_object(&line) {
                let _ = app_out.emit(&event, obj.to_string());
            }
        };
        let end = run_ssh_stream(&user, &host, cmd, on_line, cancel_rx).await;
        let _ = app_handle.emit(&end_event, end);
    });

    Ok(stream_id)
}

#[tauri::command]
pub async fn stop_metrics(streams: State<'_, MetricsStreams>, stream_id: String) -> Result<(), String> {
    streams.cancels.cancel(&stream_id);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::json_object;

    #[test]
    fn cuts_json_out_of_tty_redraws() {
        assert_eq!(json_object("\x1b[2J\x1b[H{\"Name\":\"a\"}\x1b[K"), Some("{\"Name\":\"a\"}"));
        assert_eq!(json_object("{\"Name\":\"a\"}"), Some("{\"Name\":\"a\"}"));
        assert_eq!(json_object("\x1b[2J\x1b[H"), None);
        assert_eq!(json_object("} {"), None);
    }
}
