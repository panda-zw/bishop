//! Drop/paste → file handlers for the terminal pane.
//!
//! The frontend sends raw bytes + a filename hint; we sanitize the name,
//! stamp it with a timestamp and a random suffix, and either:
//!   - save under `<config_dir>/pasted-files/` (local tabs), or
//!   - upload over ssh stdin to `~/.bishop-pasted/` on the remote (ssh tabs).
//!
//! Both directories are private (0700, files 0600) and files older than 7
//! days are pruned (locally at startup, remotely on each upload). The old
//! remote location was a predictable `/tmp/bishop-pasted`, where another
//! user could pre-create a symlink for `cat >` to follow.
//!
//! The returned path is what the frontend types into the PTY (shell-quoted on
//! the JS side), so the user can immediately reference the file in a command.

use crate::commands::terminal::TerminalTarget;
use crate::paths;
use crate::ssh;
use base64::{engine::general_purpose::STANDARD as B64, Engine as _};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// 50 MB hard cap. Anything larger and the user should scp directly from the
/// terminal rather than round-trip through the webview.
const MAX_BYTES: usize = 50 * 1024 * 1024;

/// Pasted files are kept this long.
const RETENTION: Duration = Duration::from_secs(7 * 24 * 60 * 60);

fn too_big(bytes: usize) -> String {
    format!(
        "file is {:.1} MB — limit is {} MB. Transfer it directly with scp instead.",
        bytes as f64 / 1_048_576.0,
        MAX_BYTES / 1_048_576,
    )
}

/// Enforce the size cap, then decode. The base64 length is checked first so
/// an oversized payload is rejected without decoding (and allocating) it.
fn decode_and_check(data_b64: &str) -> Result<Vec<u8>, String> {
    let max_encoded = MAX_BYTES.div_ceil(3) * 4;
    if data_b64.len() > max_encoded {
        return Err(too_big(data_b64.len() / 4 * 3));
    }
    let bytes = B64.decode(data_b64.as_bytes())
        .map_err(|e| format!("bad base64: {}", e))?;
    if bytes.len() > MAX_BYTES {
        return Err(too_big(bytes.len()));
    }
    Ok(bytes)
}

/// Strip anything that isn't `[A-Za-z0-9._-]` to a single underscore, trim
/// leading dots (so we don't create hidden files), cap at 96 chars, and
/// prefix with a Unix timestamp and a random tag so pastes never collide.
fn sanitize_filename(raw: &str) -> String {
    let base = std::path::Path::new(raw)
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "pasted".to_string());

    let cleaned: String = base
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '.' || c == '_' || c == '-' { c } else { '_' })
        .collect();
    let trimmed = cleaned.trim_start_matches('.').trim_start_matches('_');
    let mut final_name = if trimmed.is_empty() { "pasted" } else { trimmed }.to_string();
    if final_name.len() > 96 {
        final_name.truncate(96);
    }

    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let tag = &uuid::Uuid::new_v4().simple().to_string()[..8];
    format!("{}-{}-{}", ts, tag, final_name)
}

/// Single-quote a value for safe inclusion in a remote shell command.
fn shell_quote(s: &str) -> String {
    let escaped = s.replace('\'', "'\\''");
    format!("'{}'", escaped)
}

fn local_dir() -> Result<PathBuf, String> {
    let dir = paths::config_dir()
        .map_err(|e| format!("config dir: {}", e))?
        .join("pasted-files");
    fs::create_dir_all(&dir).map_err(|e| format!("create {}: {}", dir.display(), e))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&dir, fs::Permissions::from_mode(0o700));
    }
    Ok(dir)
}

/// Create `path` (which must not exist) readable only by the user and write
/// `bytes` to it.
fn write_private_new(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut opts = fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut f = opts.open(path)?;
    f.write_all(bytes)?;
    f.sync_all()
}

/// Delete files in `dir` last modified more than `max_age` ago.
fn prune_dir(dir: &Path, max_age: Duration, now: SystemTime) -> usize {
    let Ok(entries) = fs::read_dir(dir) else { return 0 };
    let mut removed = 0;
    for e in entries.flatten() {
        let Ok(meta) = e.metadata() else { continue };
        if !meta.is_file() {
            continue;
        }
        let old = meta
            .modified()
            .ok()
            .and_then(|m| now.duration_since(m).ok())
            .map(|age| age > max_age)
            .unwrap_or(false);
        if old && fs::remove_file(e.path()).is_ok() {
            removed += 1;
        }
    }
    removed
}

/// Remove local pasted files older than 7 days. Called once at startup.
pub fn prune_local_pastes() {
    if let Ok(dir) = local_dir() {
        let n = prune_dir(&dir, RETENTION, SystemTime::now());
        if n > 0 {
            tracing::info!("removed {} pasted files older than 7 days", n);
        }
    }
}

/// Remote script: private dir under $HOME, prune old pastes, refuse to
/// follow an existing file or symlink (`set -C`), write stdin, print the path.
fn remote_upload_script(name: &str) -> String {
    format!(
        "umask 077; set -C; d=\"$HOME/.bishop-pasted\"; \
         mkdir -p \"$d\" && [ -d \"$d\" ] && [ ! -L \"$d\" ] && chmod 700 \"$d\" || exit 1; \
         find \"$d\" -type f -mtime +7 -exec rm -f {{}} + 2>/dev/null; \
         f=\"$d\"/{name}; cat > \"$f\" && printf '%s\\n' \"$f\"",
        name = shell_quote(name),
    )
}

#[tauri::command]
pub async fn paste_file_local(
    data: String,
    filename: String,
) -> Result<String, String> {
    let bytes = decode_and_check(&data)?;
    let sanitized = sanitize_filename(&filename);
    let dir = local_dir()?;
    let dest = dir.join(&sanitized);
    write_private_new(&dest, &bytes).map_err(|e| format!("write {}: {}", dest.display(), e))?;
    Ok(dest.to_string_lossy().into_owned())
}

#[tauri::command]
pub async fn paste_file_remote(
    target: TerminalTarget,
    data: String,
    filename: String,
) -> Result<String, String> {
    let bytes = decode_and_check(&data)?;
    let sanitized = sanitize_filename(&filename);
    let args = target.to_exec_args(&remote_upload_script(&sanitized))?;

    let out = ssh::exec_with_stdin(&args, &bytes, Duration::from_secs(600))
        .await
        .map_err(|e| format!("upload to remote failed: {}", e))?;
    out.lines()
        .map(str::trim)
        .rfind(|l| l.ends_with(&sanitized))
        .map(str::to_string)
        .ok_or_else(|| "upload to remote failed: no path was reported".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_strips_path_and_specials() {
        let s = sanitize_filename("../../../../etc/passwd; rm -rf");
        assert!(!s.contains('/'));
        assert!(!s.contains(';'));
        assert!(!s.contains(".."));
        // Last component preserved after path stripping + special→_ mapping.
        assert!(s.contains("passwd"));
    }

    #[test]
    fn sanitize_preserves_safe_filename() {
        let s = sanitize_filename("screenshot 1.png");
        assert!(s.ends_with("screenshot_1.png"));
    }

    #[test]
    fn sanitize_trims_leading_dots() {
        let s = sanitize_filename(".hidden.txt");
        assert!(!s.contains("-.hidden"));
        assert!(s.contains("hidden.txt"));
    }

    #[test]
    fn sanitize_caps_length_and_is_unique() {
        let long = "a".repeat(500);
        let s = sanitize_filename(&long);
        let mut parts = s.splitn(3, '-');
        let (_ts, tag, name) = (parts.next().unwrap(), parts.next().unwrap(), parts.next().unwrap());
        assert_eq!(tag.len(), 8);
        assert_eq!(name.len(), 96);
        assert_ne!(sanitize_filename("x"), sanitize_filename("x"));
    }

    #[test]
    fn size_cap_rejects_oversize_before_decoding() {
        let oversize = B64.encode(vec![0u8; MAX_BYTES + 1]);
        assert!(decode_and_check(&oversize).is_err());
        // Not valid base64 at all, but too long: rejected by length alone.
        let junk = "!".repeat(MAX_BYTES / 3 * 4 + 8);
        assert!(decode_and_check(&junk).unwrap_err().contains("limit is 50 MB"));
    }

    #[test]
    fn size_cap_allows_max() {
        let at_limit = B64.encode(vec![0u8; MAX_BYTES]);
        assert!(decode_and_check(&at_limit).is_ok());
    }

    #[cfg(unix)]
    #[test]
    fn local_files_are_private_and_never_overwritten() {
        use std::os::unix::fs::PermissionsExt;
        let d = std::env::temp_dir().join(format!("bishop-paste-test-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&d).unwrap();
        let f = d.join("a.txt");
        write_private_new(&f, b"hi").unwrap();
        assert_eq!(fs::metadata(&f).unwrap().permissions().mode() & 0o777, 0o600);
        assert!(write_private_new(&f, b"again").is_err());
        assert_eq!(fs::read(&f).unwrap(), b"hi");
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn prune_removes_only_old_files() {
        let d = std::env::temp_dir().join(format!("bishop-prune-test-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&d).unwrap();
        fs::write(d.join("new"), b"x").unwrap();
        let future = SystemTime::now() + Duration::from_secs(8 * 24 * 3600);
        assert_eq!(prune_dir(&d, RETENTION, SystemTime::now()), 0);
        assert_eq!(prune_dir(&d, RETENTION, future), 1);
        assert!(!d.join("new").exists());
        fs::remove_dir_all(&d).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn remote_script_writes_privately_under_home() {
        use std::io::Write as _;
        use std::os::unix::fs::PermissionsExt;
        let home = std::env::temp_dir().join(format!("bishop-home-test-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&home).unwrap();
        let name = sanitize_filename("it's a file.txt");
        let mut child = std::process::Command::new("sh")
            .arg("-c").arg(remote_upload_script(&name))
            .env("HOME", &home)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn().unwrap();
        child.stdin.take().unwrap().write_all(b"payload").unwrap();
        let out = child.wait_with_output().unwrap();
        assert!(out.status.success());
        let path = String::from_utf8(out.stdout).unwrap().trim().to_string();
        assert_eq!(path, format!("{}/.bishop-pasted/{}", home.display(), name));
        assert_eq!(fs::read(&path).unwrap(), b"payload");
        assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        let dmode = fs::metadata(home.join(".bishop-pasted")).unwrap().permissions().mode() & 0o777;
        assert_eq!(dmode, 0o700);
        fs::remove_dir_all(&home).unwrap();
    }
}
