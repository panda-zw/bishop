//! Thin wrapper over the system `ssh` binary.
//!
//! Why not russh: the system ssh honors `~/.ssh/config` (ProxyJump, host aliases,
//! IdentityFile, ssh-agent) with no extra work, and matches the CLI's auth surface
//! exactly. We enable ControlMaster multiplexing so repeated commands reuse a single
//! TCP+auth handshake per host.
//!
//! Every non-interactive ssh invocation builds its arguments through
//! [`build_args`], so they all get the same safety options: `BatchMode` (never
//! hang on a prompt), keepalives (a dead master is noticed within ~45 s after
//! the Mac sleeps), `StrictHostKeyChecking=accept-new` (first contact with a
//! new server works, a changed key still fails) and `--` before the
//! destination so a repo-supplied host can't be read as an ssh option.

use anyhow::{anyhow, Result};
use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;
use tokio::io::{AsyncWriteExt, BufReader};
use tokio::process::{Child, Command};

/// Default overall limit for one-shot commands (`exec`).
pub const EXEC_TIMEOUT: Duration = Duration::from_secs(60);

/// ControlPath must stay well under 104 bytes on macOS (Unix socket limit).
/// `~/.ssh/bishop/` is short + stable; we prepend nothing else so total path
/// stays ~50 chars even with long usernames.
fn control_dir() -> PathBuf {
    crate::paths::ssh_control_dir()
}

/// Per-call ssh options beyond the shared defaults.
#[derive(Debug, Clone, Default)]
pub struct SshOpts {
    pub port: Option<u16>,
    pub identity_file: Option<String>,
    /// Seconds for `ConnectTimeout`. Defaults to 10.
    pub connect_timeout: Option<u32>,
    /// Reuse/create a ControlMaster connection. Off for connection tests so
    /// they exercise a fresh login instead of an existing master.
    pub no_multiplex: bool,
    /// Force a remote pty (`-tt`). Used by long-running streams so that
    /// killing the local client hangs up the remote process too.
    pub tty: bool,
}

/// Options shared by every non-interactive ssh call (no destination).
pub fn common_options(connect_timeout: u32) -> Vec<String> {
    vec![
        "-o".into(), "BatchMode=yes".into(),
        "-o".into(), format!("ConnectTimeout={}", connect_timeout),
        "-o".into(), "ServerAliveInterval=15".into(),
        "-o".into(), "ServerAliveCountMax=3".into(),
        "-o".into(), "StrictHostKeyChecking=accept-new".into(),
    ]
}

/// Build the full argv (minus the `ssh` program) for `user@host command`.
pub fn build_args(user: &str, host: &str, opts: &SshOpts, command: &str) -> Result<Vec<String>> {
    crate::validate::ssh_token("SSH user", user).map_err(|e| anyhow!(e))?;
    crate::validate::ssh_token("SSH host", host).map_err(|e| anyhow!(e))?;

    let mut args = common_options(opts.connect_timeout.unwrap_or(10));
    if opts.no_multiplex {
        args.extend(["-o".into(), "ControlMaster=no".into(), "-o".into(), "ControlPath=none".into()]);
    } else {
        let cp = control_dir().join("%C").to_string_lossy().to_string();
        args.extend([
            "-o".into(), "ControlMaster=auto".into(),
            "-o".into(), format!("ControlPath={}", cp),
            "-o".into(), "ControlPersist=600".into(),
        ]);
    }
    if let Some(port) = opts.port {
        args.extend(["-p".into(), port.to_string()]);
    }
    if let Some(id) = opts.identity_file.as_deref().filter(|s| !s.is_empty()) {
        if id.starts_with('-') {
            return Err(anyhow!("identity file can't start with '-'"));
        }
        args.extend(["-i".into(), id.to_string(), "-o".into(), "IdentitiesOnly=yes".into()]);
    }
    if opts.tty {
        args.push("-tt".into());
    }
    args.push("--".into());
    args.push(format!("{}@{}", user, host));
    args.push(command.to_string());
    Ok(args)
}

/// An ssh failure that keeps the raw stderr (for the error catalog and power
/// users) next to a short friendly message (what `Display` shows).
#[derive(Debug, Clone)]
pub struct SshError {
    pub raw: String,
    pub friendly: String,
}

impl std::fmt::Display for SshError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.friendly)
    }
}

impl std::error::Error for SshError {}

/// Run `ssh <args>` with an overall timeout, optionally feeding stdin.
/// On a non-zero exit returns an [`SshError`] built from stderr.
async fn run(
    args: &[String],
    stdin_data: Option<&[u8]>,
    limit: Duration,
    target: &str,
) -> Result<String> {
    let mut child = Command::new("ssh")
        .args(args)
        .stdin(if stdin_data.is_some() { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()?;

    // Write stdin from a separate task so a remote that prints before it
    // reads can't deadlock us against a full stdout pipe.
    let writer = match (stdin_data, child.stdin.take()) {
        (Some(data), Some(mut stdin)) => {
            let data = data.to_vec();
            Some(tokio::spawn(async move {
                let r = stdin.write_all(&data).await;
                let _ = stdin.shutdown().await;
                // Dropping stdin sends EOF so a remote `cat` terminates.
                drop(stdin);
                r
            }))
        }
        _ => None,
    };

    // On timeout the future (and with it the child) is dropped, and
    // kill_on_drop terminates ssh.
    let output = match tokio::time::timeout(limit, child.wait_with_output()).await {
        Ok(out) => out?,
        Err(_) => {
            let raw = format!("ssh {} timed out after {}s", target, limit.as_secs());
            return Err(anyhow::Error::new(SshError { friendly: raw.clone(), raw }));
        }
    };
    if let Some(w) = writer {
        if let Ok(Err(e)) = w.await {
            if output.status.success() {
                return Err(anyhow!("writing to ssh stdin failed: {}", e));
            }
        }
    }
    if !output.status.success() {
        let raw = String::from_utf8_lossy(&output.stderr).trim().to_string();
        let friendly = friendly_ssh_error(target, &raw);
        return Err(anyhow::Error::new(SshError { raw, friendly }));
    }
    Ok(String::from_utf8_lossy(&output.stdout).to_string())
}

/// Run a one-shot command over SSH and return stdout as a String.
/// Times out after [`EXEC_TIMEOUT`]. The error is an [`SshError`] (downcast
/// it to get the raw stderr).
pub async fn exec(user: &str, host: &str, command: &str) -> Result<String> {
    exec_opts(user, host, &SshOpts::default(), command, EXEC_TIMEOUT).await
}

pub async fn exec_opts(
    user: &str,
    host: &str,
    opts: &SshOpts,
    command: &str,
    limit: Duration,
) -> Result<String> {
    let args = build_args(user, host, opts, command)?;
    run(&args, None, limit, &format!("{}@{}", user, host)).await
}

/// Run `command` on `user@host` with `data` on its stdin. Used to send file
/// contents (e.g. `.env`) without putting them on the remote command line.
pub async fn exec_stdin(user: &str, host: &str, command: &str, data: &[u8]) -> Result<String> {
    let args = build_args(user, host, &SshOpts::default(), command)?;
    run(&args, Some(data), EXEC_TIMEOUT, &format!("{}@{}", user, host)).await
}

/// Run ssh with caller-built `args` and pipe `stdin_data` into it. Used for
/// uploading pasted files, where the args come from a terminal target.
/// The caller's args must already end in `-- <destination> <command>`.
pub async fn exec_with_stdin(args: &[String], stdin_data: &[u8], limit: Duration) -> Result<String> {
    run(args, Some(stdin_data), limit, "host").await
}

/// Fast reachability probe — used by the sidebar status dots.
pub async fn reachable(user: &str, host: &str) -> bool {
    let opts = SshOpts { connect_timeout: Some(4), ..Default::default() };
    exec_opts(user, host, &opts, "echo ok", Duration::from_secs(8)).await.is_ok()
}

fn friendly_ssh_error(target: &str, stderr: &str) -> String {
    let s = stderr.to_lowercase();
    if s.contains("permission denied") {
        format!("SSH permission denied for {target} — is your key added (ssh-add) or in ~/.ssh/config?")
    } else if s.contains("connection refused") {
        format!("Connection refused by {target} — is SSH running on that port?")
    } else if s.contains("connection timed out") || s.contains("operation timed out") {
        format!("Connection timed out to {target} — host unreachable or firewalled")
    } else if s.contains("host is down") || s.contains("no route to host") {
        format!("Host {target} is unreachable")
    } else if s.contains("could not resolve hostname") || s.contains("name or service not known") {
        format!("Cannot resolve hostname in {target}")
    } else if s.contains("remote host identification has changed") || s.contains("host key verification failed") {
        format!("The host key for {target} doesn't match ~/.ssh/known_hosts — the server may have been rebuilt")
    } else if stderr.trim().is_empty() {
        format!("ssh {target} failed")
    } else {
        format!("ssh {target} failed: {}", stderr.trim())
    }
}

/// Spawn a long-running SSH command and return the Child plus its output
/// readers. With `opts.tty`, stdin is a pipe that the caller must keep open
/// (dropping it is harmless, but holding it avoids sending EOF to the pty).
pub fn spawn_stream(user: &str, host: &str, opts: &SshOpts, command: &str) -> Result<StreamingChild> {
    let args = build_args(user, host, opts, command)?;

    let mut child = Command::new("ssh")
        .args(&args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .stdin(if opts.tty { Stdio::piped() } else { Stdio::null() })
        .kill_on_drop(true)
        .spawn()?;

    let stdout = child.stdout.take().ok_or_else(|| anyhow!("no stdout"))?;
    let stderr = child.stderr.take().ok_or_else(|| anyhow!("no stderr"))?;
    let stdin = child.stdin.take();

    Ok(StreamingChild {
        child,
        stdin,
        stdout: BufReader::new(stdout),
        stderr: BufReader::new(stderr),
    })
}

pub struct StreamingChild {
    pub child: Child,
    pub stdin: Option<tokio::process::ChildStdin>,
    pub stdout: BufReader<tokio::process::ChildStdout>,
    pub stderr: BufReader<tokio::process::ChildStderr>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pos(args: &[String], s: &str) -> usize {
        args.iter().position(|a| a == s).unwrap_or_else(|| panic!("{} missing in {:?}", s, args))
    }

    #[test]
    fn destination_follows_double_dash() {
        let a = build_args("deploy", "example.com", &SshOpts::default(), "uname -a").unwrap();
        let dd = pos(&a, "--");
        assert_eq!(a[dd + 1], "deploy@example.com");
        assert_eq!(a[dd + 2], "uname -a");
        assert_eq!(a.len(), dd + 3);
        for o in [
            "BatchMode=yes",
            "StrictHostKeyChecking=accept-new",
            "ServerAliveInterval=15",
            "ServerAliveCountMax=3",
            "ControlMaster=auto",
            "ControlPersist=600",
        ] {
            assert!(pos(&a, o) < dd);
        }
    }

    #[test]
    fn rejects_option_like_destinations() {
        assert!(build_args("-oProxyCommand=x", "h", &SshOpts::default(), "true").is_err());
        assert!(build_args("u", "-oProxyCommand=x", &SshOpts::default(), "true").is_err());
        assert!(build_args("u", "h x", &SshOpts::default(), "true").is_err());
        let opts = SshOpts { identity_file: Some("-oFoo".into()), ..Default::default() };
        assert!(build_args("u", "h", &opts, "true").is_err());
    }

    #[test]
    fn port_identity_tty_and_no_multiplex() {
        let opts = SshOpts {
            port: Some(2222),
            identity_file: Some("/Users/me/.ssh/id_ed25519".into()),
            connect_timeout: Some(4),
            no_multiplex: true,
            tty: true,
        };
        let a = build_args("u", "h", &opts, "true").unwrap();
        let dd = pos(&a, "--");
        assert_eq!(a[pos(&a, "-p") + 1], "2222");
        assert_eq!(a[pos(&a, "-i") + 1], "/Users/me/.ssh/id_ed25519");
        assert!(pos(&a, "IdentitiesOnly=yes") < dd);
        assert!(pos(&a, "-tt") < dd);
        assert!(pos(&a, "ConnectTimeout=4") < dd);
        assert!(pos(&a, "ControlPath=none") < dd);
        assert!(!a.iter().any(|x| x == "ControlMaster=auto"));
    }

    #[test]
    fn friendly_errors() {
        assert!(friendly_ssh_error("u@h", "Permission denied (publickey).").contains("permission denied"));
        assert!(friendly_ssh_error("u@h", "").contains("failed"));
    }
}
