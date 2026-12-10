//! Give the app the user's real PATH.
//!
//! An app opened from Finder, the Dock or Spotlight gets launchd's minimal
//! PATH (`/usr/bin:/bin:/usr/sbin:/sbin`), not the one from the user's shell
//! profile. Then `docker`, `op` and anything else from Homebrew, Docker Desktop
//! or OrbStack isn't found: deploys die at `docker build` with exit 127.
//!
//! We ask the user's login shell for its PATH (merging in the usual install
//! folders as a fallback) and pass it to the tools we spawn. Login shells can
//! take seconds to start (nvm, oh-my-zsh), so this runs on a background thread
//! from startup instead of delaying the window; the first command that needs it
//! waits only if it isn't ready yet.

use once_cell::sync::Lazy;
use std::io::Read;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const MARK: &str = "__BISHOP_PATH__";
const SHELL_TIMEOUT: Duration = Duration::from_secs(10);

static RESOLVED: Lazy<String> = Lazy::new(|| {
    let current = std::env::var("PATH").unwrap_or_default();
    if !cfg!(unix) {
        return current;
    }
    let login = login_shell_path();
    if login.is_none() {
        tracing::warn!("couldn't read PATH from the login shell; using fallback folders");
    }
    let home = dirs::home_dir().map(|h| h.to_string_lossy().into_owned());
    let merged = merge(login.as_deref(), &current, home.as_deref());
    tracing::info!("PATH for spawned tools: {}", merged);
    merged
});

/// Start resolving in the background. Call once at startup.
pub fn warm() {
    std::thread::spawn(|| {
        Lazy::force(&RESOLVED);
    });
}

/// The PATH to give child processes (deploy script, docker, op, git). Blocks
/// only if called before the startup resolution has finished.
pub fn get() -> &'static str {
    &RESOLVED
}

/// Run `$SHELL -ilc` and read its PATH. Interactive + login so that both
/// `.zprofile`/`.bash_profile` and `.zshrc`/`.bashrc` are loaded (Homebrew and
/// nvm commonly live in either). The markers skip anything the profile prints.
fn login_shell_path() -> Option<String> {
    let shell = std::env::var("SHELL").ok().filter(|s| !s.is_empty())?;
    let mut child = Command::new(&shell)
        .args(["-ilc", &format!("printf '{MARK}%s{MARK}' \"$PATH\"")])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        // Don't let oh-my-zsh & co. block on an update prompt.
        .env("DISABLE_AUTO_UPDATE", "true")
        .spawn()
        .ok()?;

    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if start.elapsed() < SHELL_TIMEOUT => {
                std::thread::sleep(Duration::from_millis(20))
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
    let mut out = String::new();
    child.stdout.take()?.read_to_string(&mut out).ok()?;
    extract(&out)
}

fn extract(out: &str) -> Option<String> {
    let start = out.find(MARK)? + MARK.len();
    let end = start + out[start..].find(MARK)?;
    let path = out[start..end].trim();
    (!path.is_empty()).then(|| path.to_string())
}

/// Login-shell entries first, then whatever we were launched with, then the
/// common install folders. Duplicates and empty entries are dropped.
fn merge(login: Option<&str>, current: &str, home: Option<&str>) -> String {
    let mut fallback: Vec<String> = vec![
        "/opt/homebrew/bin".into(),
        "/opt/homebrew/sbin".into(),
        "/usr/local/bin".into(),
        "/usr/local/sbin".into(),
        "/Applications/Docker.app/Contents/Resources/bin".into(),
    ];
    if let Some(h) = home {
        fallback.push(format!("{h}/.docker/bin"));
        fallback.push(format!("{h}/.orbstack/bin"));
    }

    let mut seen = std::collections::HashSet::new();
    login
        .unwrap_or("")
        .split(':')
        .chain(current.split(':'))
        .map(str::to_string)
        .chain(fallback)
        .filter(|p| !p.is_empty() && seen.insert(p.clone()))
        .collect::<Vec<_>>()
        .join(":")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_path_between_markers_ignoring_profile_noise() {
        let out = format!("Welcome!\n{MARK}/opt/homebrew/bin:/usr/bin{MARK}");
        assert_eq!(extract(&out).as_deref(), Some("/opt/homebrew/bin:/usr/bin"));
        assert_eq!(extract("no markers"), None);
    }

    #[test]
    fn merges_login_first_and_dedupes() {
        let m = merge(Some("/a:/usr/bin"), "/usr/bin:/bin", Some("/Users/x"));
        assert!(m.starts_with("/a:/usr/bin:/bin:/opt/homebrew/bin:"));
        assert!(m.ends_with(":/Users/x/.docker/bin:/Users/x/.orbstack/bin"));
        assert_eq!(m.matches("/usr/bin").count(), 1);
    }

    /// Manual check: run the test binary under `env -i HOME=… SHELL=…
    /// PATH=/usr/bin:/bin` (what Finder gives the app) with `--ignored`.
    #[test]
    #[ignore]
    fn prints_resolved_path() {
        println!("RESOLVED={}", get());
    }

    #[test]
    fn falls_back_when_login_shell_fails() {
        let m = merge(None, "/usr/bin:/bin", None);
        assert!(m.starts_with("/usr/bin:/bin:/opt/homebrew/bin"));
    }
}
