//! `docker logs -f` streaming over SSH.
//!
//! Events: `logs:<id>` (one or more lines joined by `\n`), and once at the
//! end `logs:<id>:end` with `{ ok, message }`.
//!
//! The remote command runs under `ssh -tt`. Without a remote pty, killing
//! the local ssh client only closed the channel: `docker logs -f` on a quiet
//! container never wrote again, never got SIGPIPE, and kept running on the
//! server forever. With a pty, closing the channel hangs up the terminal and
//! the kernel sends SIGHUP to the remote process. (A pty merges the remote
//! stderr into stdout; local `[stderr]` lines are ssh's own messages.)

use crate::config::project::load_project;
use crate::ssh::{self, SshOpts};
use crate::stream::{self, CancelMap};
use crate::validate;
use serde::Serialize;
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use parking_lot::Mutex;
use tauri::{AppHandle, Emitter, State};
use tokio::sync::{mpsc, oneshot};

#[derive(Default)]
pub struct LogStreams {
    cancels: CancelMap,
}

/// Payload of `logs:<id>:end` / `metrics:<id>:end`.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct StreamEnd {
    pub ok: bool,
    pub message: Option<String>,
}

/// ssh prints this on stderr when a `-tt` session closes; it's noise.
fn is_ssh_noise(line: &str) -> bool {
    let l = line.trim_start_matches("[stderr] ");
    (l.starts_with("Connection to ") && l.ends_with(" closed.")) || l.trim().is_empty()
}

/// Run `cmd` on the host under `ssh -tt` until it exits or `cancel` fires.
/// Every output line (stderr prefixed with `[stderr] `) goes to `on_line`.
/// Returns how the stream ended.
pub(crate) async fn run_ssh_stream(
    user: &str,
    host: &str,
    cmd: &str,
    on_line: impl FnMut(String) + Send + 'static,
    mut cancel: oneshot::Receiver<()>,
) -> StreamEnd {
    let opts = SshOpts { tty: true, ..Default::default() };
    let streaming = match ssh::spawn_stream(user, host, &opts, cmd) {
        Ok(s) => s,
        Err(e) => return StreamEnd { ok: false, message: Some(format!("{:#}", e)) },
    };
    let ssh::StreamingChild { mut child, stdin, stdout, stderr } = streaming;
    // Held open for the life of the stream: EOF on a pty's input is
    // pointless and some remotes treat it as end of session.
    let _stdin = stdin;

    let (tx, mut rx) = mpsc::unbounded_channel::<String>();
    let mut readers = vec![
        tokio::spawn(stream::read_lines(stdout, "", tx.clone())),
        tokio::spawn(stream::read_lines(stderr, "[stderr] ", tx)),
    ];

    let tail: Arc<Mutex<VecDeque<String>>> = Arc::new(Mutex::new(VecDeque::new()));
    let tail_c = tail.clone();
    let mut on_line = on_line;
    let consumer = tokio::spawn(async move {
        while let Some(line) = rx.recv().await {
            if is_ssh_noise(&line) {
                continue;
            }
            {
                let mut t = tail_c.lock();
                t.push_back(line.clone());
                if t.len() > 3 { t.pop_front(); }
            }
            on_line(line);
        }
    });

    let mut stopped = false;
    let status = tokio::select! {
        s = child.wait() => s.ok(),
        _ = stream::cancelled(&mut cancel) => {
            stopped = true;
            let _ = child.start_kill();
            child.wait().await.ok()
        }
    };

    let drain = async {
        for r in readers.iter_mut() { let _ = r.await; }
    };
    let _ = tokio::time::timeout(Duration::from_secs(2), drain).await;
    for r in &readers { r.abort(); }
    let _ = consumer.await;

    if stopped {
        return StreamEnd { ok: true, message: None };
    }
    match status {
        Some(s) if s.success() => StreamEnd { ok: true, message: Some("The stream ended.".into()) },
        other => {
            let last: Vec<String> = tail.lock().iter().cloned().collect();
            let code = other.and_then(|s| s.code());
            StreamEnd { ok: false, message: Some(stop_reason(&last, code)) }
        }
    }
}

#[tauri::command]
pub async fn start_log_stream(
    app: AppHandle,
    streams: State<'_, LogStreams>,
    project_path: String,
    env: String,
    service: String,
    stream_id: Option<String>,
) -> Result<String, String> {
    let stream_id = validate::stream_id(stream_id)?;
    let proj = load_project(&PathBuf::from(&project_path)).map_err(|e| format!("{:#}", e))?;
    let environment = proj.remotes.into_iter().find(|e| e.name == env)
        .ok_or_else(|| format!("environment '{}' not found", env))?;

    let event = format!("logs:{}", stream_id);
    let end_event = format!("logs:{}:end", stream_id);

    let user = environment.ssh_user.clone();
    let host = environment.ssh_host.clone();
    let cmd = format!("docker logs -f --tail 200 --timestamps -- {}", shell_quote(&service));

    let (cancel_rx, registration) = streams.cancels.register(&stream_id)?;

    let app_handle = app.clone();
    tokio::spawn(async move {
        let _registration = registration;
        let (tx, rx) = mpsc::unbounded_channel::<String>();
        let emitter = tokio::spawn(stream::emit_lines(stream::event_sink(&app_handle, event), rx, None));
        let end = run_ssh_stream(&user, &host, &cmd, move |line| { let _ = tx.send(line); }, cancel_rx).await;
        // The sender lives in the consumer, which has finished: the emitter
        // flushes the last batch and ends before the end event goes out.
        let _ = emitter.await;
        let _ = app_handle.emit(&end_event, end);
    });

    Ok(stream_id)
}

#[tauri::command]
pub async fn stop_log_stream(streams: State<'_, LogStreams>, stream_id: String) -> Result<(), String> {
    streams.cancels.cancel(&stream_id);
    Ok(())
}

fn shell_quote(s: &str) -> String {
    let escaped = s.replace('\'', "'\\''");
    format!("'{}'", escaped)
}

/// Why a log stream stopped, in a sentence. The reason is in ssh's own
/// messages (the `[stderr] ` lines); the app's last log lines aren't the
/// reason, so they're left out.
fn stop_reason(tail: &[String], code: Option<i32>) -> String {
    let ssh_said = tail.iter().rev()
        .filter_map(|l| l.strip_prefix("[stderr] "))
        .map(str::trim)
        .find(|l| !l.is_empty());
    if let Some(msg) = ssh_said {
        let host = |rest: &str| rest.split_whitespace().next().unwrap_or("").to_string();
        if let Some(rest) = msg.strip_prefix("Shared connection to ") {
            return format!("The connection to {} closed, often a brief network drop.", host(rest));
        }
        if let Some(rest) = msg.strip_prefix("Connection to ") {
            return format!("The connection to {} closed, often a brief network drop.", host(rest));
        }
        if msg.contains("timed out") || msg.contains("Broken pipe") || msg.contains("reset by peer") {
            return format!("The connection to the server was lost ({}).", msg.trim_end_matches('.'));
        }
        return msg.to_string();
    }
    match code {
        Some(c) => format!("It stopped with exit code {}.", c),
        None => "It stopped unexpectedly.".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_ssh_close_noise() {
        assert!(is_ssh_noise("[stderr] Connection to 1.2.3.4 closed."));
        assert!(is_ssh_noise(""));
        assert!(!is_ssh_noise("[stderr] Permission denied (publickey)."));
        assert!(!is_ssh_noise("2026-01-01T00:00:00Z app started"));
    }

    #[test]
    fn stop_reason_uses_ssh_messages_not_app_logs() {
        let t = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(
            stop_reason(&t(&["2026-12-10T12:40:31Z \x1b[32m[Nest] LOG", "[stderr] Shared connection to 23.88.53.150 closed."]), Some(255)),
            "The connection to 23.88.53.150 closed, often a brief network drop.");
        assert_eq!(stop_reason(&t(&["[stderr] Connection to example.com closed by remote host."]), Some(255)),
            "The connection to example.com closed, often a brief network drop.");
        assert_eq!(stop_reason(&t(&["just app output"]), Some(1)), "It stopped with exit code 1.");
        assert_eq!(stop_reason(&[], None), "It stopped unexpectedly.");
        assert_eq!(stop_reason(&t(&["[stderr] Error: No such container: x"]), Some(1)), "Error: No such container: x");
    }

    #[test]
    fn end_payload_shape() {
        let v = serde_json::to_value(StreamEnd { ok: true, message: None }).unwrap();
        assert_eq!(v, serde_json::json!({ "ok": true, "message": null }));
    }
}
