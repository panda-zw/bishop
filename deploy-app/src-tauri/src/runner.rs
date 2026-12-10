//! Runs the deploy CLI (`deploy <env>`, `deploy check <env>`, setup steps)
//! and streams its output.
//!
//! The script runs in its own process group. Cancelling used to kill only
//! bash; ssh, `docker build/push` and the remote script kept running, and
//! the pipe readers (held open by those survivors) blocked forever, leaving
//! the history row "running". Now cancel sends SIGTERM to the whole group,
//! then SIGKILL after a grace period, and the readers get a short deadline
//! after the script exits before they're abandoned (a ControlPersist ssh
//! master can inherit the pipes and keep them open for minutes).

use crate::stream::{self, LogCap, Sink};
use once_cell::sync::Lazy;
use parking_lot::Mutex;
use std::collections::HashMap;
use std::path::PathBuf;
use std::process::{ExitStatus, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
use tokio::process::Command;
use tokio::sync::{mpsc, oneshot};

/// Time between SIGTERM and SIGKILL when cancelling.
const KILL_GRACE: Duration = Duration::from_secs(5);
/// How long output readers may outlive the script.
const READER_GRACE: Duration = Duration::from_secs(2);

pub struct ScriptRun {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub cwd: PathBuf,
    pub envs: Vec<(String, String)>,
    /// Keep a (size-capped) copy of the output and return it.
    pub capture_log: bool,
}

pub struct Outcome {
    pub status: Option<ExitStatus>,
    pub cancelled: bool,
    pub log: String,
}

impl Outcome {
    pub fn ok(&self) -> bool {
        !self.cancelled && self.status.map(|s| s.success()).unwrap_or(false)
    }
    pub fn code(&self) -> Option<i32> {
        self.status.and_then(|s| s.code())
    }
}

/// Process groups of scripts that are running right now, so quitting the app
/// can ask first and then stop them.
static RUNNING: Lazy<Mutex<HashMap<u64, i32>>> = Lazy::new(|| Mutex::new(HashMap::new()));
static NEXT_ID: AtomicU64 = AtomicU64::new(1);

struct RunningGuard(u64);

impl Drop for RunningGuard {
    fn drop(&mut self) {
        RUNNING.lock().remove(&self.0);
    }
}

fn track(pgid: i32) -> RunningGuard {
    let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    RUNNING.lock().insert(id, pgid);
    RunningGuard(id)
}

/// Number of deploy/check/step scripts still running.
pub fn running_count() -> usize {
    RUNNING.lock().len()
}

fn signal_group(pgid: i32, sig: i32) -> bool {
    if pgid <= 1 {
        return false;
    }
    // SAFETY: plain syscall; pgid is a group we created with process_group(0).
    unsafe { libc::killpg(pgid, sig) == 0 }
}

fn group_alive(pgid: i32) -> bool {
    signal_group(pgid, 0)
}

/// Stop every running script group: SIGTERM, wait up to `grace`, then
/// SIGKILL what's left. Blocking; used when the app quits.
pub fn kill_all_blocking(grace: Duration) {
    let groups: Vec<i32> = RUNNING.lock().values().copied().collect();
    if groups.is_empty() {
        return;
    }
    for &g in &groups {
        signal_group(g, libc::SIGTERM);
    }
    let start = std::time::Instant::now();
    while start.elapsed() < grace && groups.iter().any(|&g| group_alive(g)) {
        std::thread::sleep(Duration::from_millis(50));
    }
    for &g in &groups {
        signal_group(g, libc::SIGKILL);
    }
}

/// Run the script to completion (or until `cancel` fires), streaming its
/// output (batched lines) to `sink`.
pub async fn run(spec: ScriptRun, sink: Sink, mut cancel: oneshot::Receiver<()>) -> Outcome {
    let mut cmd = Command::new(&spec.program);
    cmd.args(&spec.args)
        .current_dir(&spec.cwd)
        .env("PATH", crate::shell_path::get())
        .env("DEPLOY_PROJECT_ROOT", &spec.cwd)
        .envs(spec.envs.iter().map(|(k, v)| (k.as_str(), v.as_str())))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0)
        .kill_on_drop(true);

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            let msg = format!("[spawn error: {}]", e);
            sink(msg.clone());
            return Outcome { status: None, cancelled: false, log: msg };
        }
    };
    // With process_group(0) the child's pid is its process-group id.
    let pgid = child.id().map(|p| p as i32).unwrap_or(0);
    let _running = track(pgid);

    let (tx, rx) = mpsc::unbounded_channel::<String>();
    let mut readers = Vec::new();
    if let Some(out) = child.stdout.take() {
        readers.push(tokio::spawn(stream::read_lines(out, "", tx.clone())));
    }
    if let Some(err) = child.stderr.take() {
        readers.push(tokio::spawn(stream::read_lines(err, "", tx.clone())));
    }
    drop(tx);
    let log = spec.capture_log.then(|| LogCap::new(LogCap::DEPLOY_HEAD, LogCap::DEPLOY_TAIL));
    let emitter = tokio::spawn(stream::emit_lines(sink, rx, log));

    let mut cancelled = false;
    let status = tokio::select! {
        s = child.wait() => s.ok(),
        _ = stream::cancelled(&mut cancel) => {
            cancelled = true;
            let deadline = tokio::time::Instant::now() + KILL_GRACE;
            signal_group(pgid, libc::SIGTERM);
            let s = match tokio::time::timeout_at(deadline, child.wait()).await {
                Ok(s) => s.ok(),
                Err(_) => {
                    signal_group(pgid, libc::SIGKILL);
                    let _ = child.start_kill();
                    child.wait().await.ok()
                }
            };
            // bash is gone; let the rest of the group (ssh, docker) finish
            // shutting down within the grace period, then force it.
            while group_alive(pgid) && tokio::time::Instant::now() < deadline {
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            signal_group(pgid, libc::SIGKILL);
            s
        }
    };

    // The script is gone; give readers a moment to drain what's buffered,
    // then stop waiting on pipes some other process may still hold.
    let drain = async {
        for r in readers.iter_mut() {
            let _ = r.await;
        }
    };
    if tokio::time::timeout(READER_GRACE, drain).await.is_err() {
        tracing::debug!("output readers still open {:?} after exit; abandoning them", READER_GRACE);
    }
    for r in &readers {
        r.abort();
    }
    let log = emitter.await.ok().flatten().unwrap_or_default();

    Outcome { status, cancelled, log }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    fn collecting_sink() -> (Sink, Arc<Mutex<Vec<String>>>) {
        let got = Arc::new(Mutex::new(Vec::new()));
        let g = got.clone();
        (Arc::new(move |s: String| g.lock().push(s)), got)
    }

    fn sh(script: &str, capture_log: bool) -> ScriptRun {
        ScriptRun {
            program: "/bin/sh".into(),
            args: vec!["-c".into(), script.into()],
            cwd: std::env::temp_dir(),
            envs: vec![("BISHOP_TEST_VAR".into(), "hello".into())],
            capture_log,
        }
    }

    #[tokio::test]
    async fn streams_output_and_captures_log() {
        let (sink, got) = collecting_sink();
        let (_tx, rx) = oneshot::channel();
        let out = run(sh("echo \"$BISHOP_TEST_VAR\"; printf 'bad \\377\\n' >&2; exit 3", true), sink, rx).await;
        assert!(!out.ok());
        assert!(!out.cancelled);
        assert_eq!(out.code(), Some(3));
        let lines: Vec<String> = got.lock().join("\n").split('\n').map(String::from).collect();
        assert!(lines.contains(&"hello".to_string()), "{:?}", lines);
        assert!(lines.contains(&"bad \u{fffd}".to_string()), "{:?}", lines);
        assert!(out.log.contains("hello\n"));
    }

    #[tokio::test]
    async fn cancel_kills_the_whole_group_even_if_bash_ignores_term() {
        let (sink, _got) = collecting_sink();
        let (tx, rx) = oneshot::channel();
        let started = std::time::Instant::now();
        let task = tokio::spawn(run(
            sh("trap '' TERM; sleep 60 & echo $!; wait; sleep 60", false),
            sink,
            rx,
        ));
        tokio::time::sleep(Duration::from_millis(300)).await;
        tx.send(()).unwrap();
        let out = tokio::time::timeout(Duration::from_secs(15), task).await.unwrap().unwrap();
        assert!(out.cancelled);
        assert!(!out.ok());
        // TERM ignored → SIGKILL after the grace period, not 60 s.
        assert!(started.elapsed() < Duration::from_secs(12));
    }

    #[tokio::test]
    async fn does_not_hang_when_a_daemon_keeps_the_pipes_open() {
        let (sink, _got) = collecting_sink();
        let (_tx, rx) = oneshot::channel();
        let started = std::time::Instant::now();
        // The backgrounded sleep inherits stdout/stderr, like a ControlPersist
        // ssh master would, and outlives the script.
        let out = run(sh("echo done; (sleep 30 &) ; exit 0", false), sink, rx).await;
        assert!(out.ok());
        assert!(started.elapsed() < Duration::from_secs(10));
    }

    #[tokio::test]
    async fn spawn_error_is_reported() {
        let (sink, got) = collecting_sink();
        let (_tx, rx) = oneshot::channel();
        let mut spec = sh("true", false);
        spec.program = "/nonexistent/bishop-test".into();
        let out = run(spec, sink, rx).await;
        assert!(!out.ok());
        assert!(got.lock()[0].starts_with("[spawn error:"));
    }

    #[test]
    fn signal_group_refuses_init_and_self_groups() {
        assert!(!signal_group(0, 0));
        assert!(!signal_group(1, 0));
    }

    /// The process-group plumbing: a child in its own group with a
    /// backgrounded grandchild; killpg reaches both.
    #[tokio::test]
    async fn killpg_reaches_grandchildren() {
        use tokio::io::AsyncBufReadExt;
        let mut child = Command::new("sh")
            .arg("-c")
            .arg("sleep 30 & echo $!; wait")
            .stdout(Stdio::piped())
            .process_group(0)
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let pgid = child.id().unwrap() as i32;
        let mut out = tokio::io::BufReader::new(child.stdout.take().unwrap());
        let mut line = String::new();
        out.read_line(&mut line).await.unwrap();
        let grandchild: i32 = line.trim().parse().unwrap();
        // SAFETY: getpgid is a plain syscall.
        assert_eq!(unsafe { libc::getpgid(grandchild) }, pgid);

        assert!(signal_group(pgid, libc::SIGTERM));
        // (sh itself may exit 0 here: its `wait` returns once sleep died.)
        tokio::time::timeout(Duration::from_secs(5), child.wait()).await.unwrap().unwrap();
        // The backgrounded sleep was in the same group and got SIGTERM too.
        let mut gone = false;
        for _ in 0..100 {
            // SAFETY: signal 0 only checks for existence.
            if unsafe { libc::kill(grandchild, 0) } != 0 { gone = true; break; }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        if !gone {
            signal_group(pgid, libc::SIGKILL);
        }
        assert!(gone, "grandchild survived killpg");
    }
}
