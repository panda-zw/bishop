//! `settings.json`: the user's project list and saved hosts.
//!
//! A settings file that fails to parse is never silently replaced: `load`
//! returns an error (after keeping a `settings.json.bad-<ts>` copy), and
//! `update` refuses to save over it. Writes go through a temp file + rename,
//! and every read-modify-write holds a process-wide lock.

use anyhow::{anyhow, Context, Result};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Settings {
    #[serde(default)]
    pub project_paths: Vec<String>,
    #[serde(default)]
    pub saved_hosts: Vec<SavedHost>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SavedHost {
    #[serde(default)]
    pub id: String,
    pub label: String,
    pub user: String,
    pub host: String,
    #[serde(default)]
    pub port: Option<u16>,
    #[serde(default)]
    pub identity: Option<String>,
    #[serde(default)]
    pub proxy_jump: Option<String>,
    #[serde(default)]
    pub initial_cwd: Option<String>,
    #[serde(default)]
    pub notes: Option<String>,
    /// If true, the terminal wraps the shell in a named tmux session so it
    /// survives disconnects. Requires tmux installed on the remote.
    #[serde(default)]
    pub use_tmux: bool,
    /// Tmux session name (auto-derived from label if empty). Stable across
    /// reconnects.
    #[serde(default)]
    pub tmux_session: Option<String>,
}

/// Serializes every read-modify-write of settings.json in this process.
static LOCK: Mutex<()> = Mutex::new(());

fn settings_path() -> Result<PathBuf> {
    Ok(crate::paths::config_dir()?.join("settings.json"))
}

/// Read the settings. A missing file is the default (empty) settings; an
/// unreadable one is an error.
pub fn load() -> Result<Settings> {
    let _g = LOCK.lock();
    load_from(&settings_path()?)
}

/// Read, modify and atomically save the settings under the process-wide lock.
/// Refuses to run when the current file can't be read, so a corrupt file is
/// never overwritten with defaults.
pub fn update<T>(f: impl FnOnce(&mut Settings) -> Result<T>) -> Result<T> {
    let _g = LOCK.lock();
    update_at(&settings_path()?, f)
}

fn load_from(path: &Path) -> Result<Settings> {
    if !path.exists() {
        return Ok(Settings::default());
    }
    let bytes = fs::read(path).with_context(|| {
        format!("Your settings file couldn't be read ({})", path.display())
    })?;
    match serde_json::from_slice::<Settings>(&bytes) {
        Ok(s) => Ok(s),
        Err(e) => {
            let backup = backup_bad_file(path, &bytes);
            let kept = match &backup {
                Some(b) => format!(" A copy was saved as {}.", b.display()),
                None => String::new(),
            };
            Err(anyhow!(
                "Your settings file couldn't be read: {} ({}).{} Fix or delete {} and reopen Bishop; \
                 until then Bishop won't change it.",
                e,
                path.display(),
                kept,
                path.display()
            ))
        }
    }
}

fn update_at<T>(path: &Path, f: impl FnOnce(&mut Settings) -> Result<T>) -> Result<T> {
    let mut settings = load_from(path)?;
    let out = f(&mut settings)?;
    write_atomic(path, serde_json::to_string_pretty(&settings)?.as_bytes())?;
    Ok(out)
}

/// Keep one copy of an unparseable settings file next to it. Skips the copy
/// when an identical backup already exists, so repeated loads don't pile up.
fn backup_bad_file(path: &Path, bytes: &[u8]) -> Option<PathBuf> {
    let dir = path.parent()?;
    let name = path.file_name()?.to_string_lossy().to_string();
    let prefix = format!("{}.bad-", name);
    if let Ok(entries) = fs::read_dir(dir) {
        for e in entries.flatten() {
            if e.file_name().to_string_lossy().starts_with(&prefix)
                && fs::read(e.path()).map(|b| b == bytes).unwrap_or(false)
            {
                return Some(e.path());
            }
        }
    }
    let ts = chrono::Utc::now().format("%Y%m%dT%H%M%S");
    let backup = dir.join(format!("{}{}", prefix, ts));
    match fs::write(&backup, bytes) {
        Ok(()) => Some(backup),
        Err(e) => {
            tracing::warn!("couldn't back up unreadable settings to {}: {}", backup.display(), e);
            None
        }
    }
}

/// Write `bytes` to `path` via a temp file in the same directory + rename,
/// so a crash mid-write never leaves a truncated file behind.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    let dir = path.parent().ok_or_else(|| anyhow!("no parent dir for {}", path.display()))?;
    let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let tmp = dir.join(format!(".{}.tmp-{}-{}", name, std::process::id(), uuid::Uuid::new_v4().simple()));
    let res = (|| -> Result<()> {
        let mut f = fs::File::create(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        fs::rename(&tmp, path)?;
        Ok(())
    })();
    if res.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    res.with_context(|| format!("couldn't write {}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmpdir() -> PathBuf {
        let d = std::env::temp_dir().join(format!("bishop-store-test-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn missing_file_is_default_and_update_creates_it() {
        let d = tmpdir();
        let p = d.join("settings.json");
        assert!(load_from(&p).unwrap().project_paths.is_empty());
        update_at(&p, |s| { s.project_paths.push("/x".into()); Ok(()) }).unwrap();
        assert_eq!(load_from(&p).unwrap().project_paths, vec!["/x".to_string()]);
        // No temp files left behind.
        let names: Vec<_> = fs::read_dir(&d).unwrap().flatten().map(|e| e.file_name()).collect();
        assert_eq!(names.len(), 1);
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn corrupt_file_is_backed_up_once_and_never_overwritten() {
        let d = tmpdir();
        let p = d.join("settings.json");
        fs::write(&p, b"{ not json").unwrap();
        let e = load_from(&p).unwrap_err().to_string();
        assert!(e.starts_with("Your settings file couldn't be read"), "{}", e);
        assert!(load_from(&p).is_err());
        let r = update_at(&p, |s| { s.project_paths.push("/y".into()); Ok(()) });
        assert!(r.is_err());
        assert_eq!(fs::read(&p).unwrap(), b"{ not json");
        let backups: Vec<_> = fs::read_dir(&d).unwrap().flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with("settings.json.bad-"))
            .collect();
        assert_eq!(backups.len(), 1);
        assert_eq!(fs::read(backups[0].path()).unwrap(), b"{ not json");
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn failing_mutator_does_not_write() {
        let d = tmpdir();
        let p = d.join("settings.json");
        let r: Result<()> = update_at(&p, |_| Err(anyhow!("nope")));
        assert!(r.is_err());
        assert!(!p.exists());
        fs::remove_dir_all(&d).unwrap();
    }
}
