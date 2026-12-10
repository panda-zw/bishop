//! Per-terminal scrollback persistence. Raw bytes (with ANSI escapes) saved
//! under `<config_dir>/sessions/<file>.txt`.
//!
//! Keys are opaque to the backend — the frontend picks a stable identifier
//! (e.g. "saved:<uuid>", "alias:<alias>", "user@host", or a per-tab key).
//! The file name is a readable sanitized prefix plus a hash of the exact key,
//! so different keys never share a file (the old mapping turned every
//! unusual character into `_`, so e.g. "a:b" and "a/b" collided).
//!
//! Files are private (0600 in a 0700 folder), written atomically, and capped
//! at 512 KB, keeping the most recent output.

use base64::{engine::general_purpose::STANDARD as B64, Engine as _};
use serde::Serialize;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

/// Largest scrollback kept per terminal; older output is dropped.
const MAX_SCROLLBACK: usize = 512 * 1024;

fn sessions_dir() -> Result<PathBuf, String> {
    let base = crate::paths::config_dir()
        .map_err(|e| format!("{:#}", e))?
        .join("sessions");
    fs::create_dir_all(&base).map_err(|e| format!("mkdir: {}", e))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&base, fs::Permissions::from_mode(0o700));
    }
    Ok(base)
}

/// The pre-hash file name: alnum + `-_.@` kept, everything else `_`.
/// Only used to find files written by older versions.
fn legacy_name(key: &str) -> String {
    let mut out = String::with_capacity(key.len());
    for c in key.chars() {
        if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '@') {
            out.push(c);
        } else {
            out.push('_');
        }
    }
    if out.len() > 160 { out.truncate(160); }
    format!("{}.txt", out)
}

/// 64-bit FNV-1a: tiny, and stable across Rust versions (unlike
/// `DefaultHasher`), which matters because it names files on disk.
fn fnv1a64(data: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in data {
        h ^= *b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

/// Collision-free file name for `key`: sanitized readable prefix (≤ 60
/// chars, no leading dot) + `-` + 16 hex digits of the key's hash.
fn file_name(key: &str) -> String {
    let mut prefix: String = key
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '@') { c } else { '_' })
        .take(60)
        .collect();
    prefix = prefix.trim_start_matches('.').to_string();
    if prefix.is_empty() {
        prefix.push_str("session");
    }
    format!("{}-{:016x}.txt", prefix, fnv1a64(key.as_bytes()))
}

fn session_file(key: &str) -> Result<PathBuf, String> {
    Ok(sessions_dir()?.join(file_name(key)))
}

/// Keep at most `max` bytes, from the end. The cut moves forward to the
/// next newline (when one is near) so replay doesn't start mid escape
/// sequence or mid UTF-8 character.
fn keep_tail(bytes: &[u8], max: usize) -> &[u8] {
    if bytes.len() <= max {
        return bytes;
    }
    let start = bytes.len() - max;
    let window = &bytes[start..(start + 4096).min(bytes.len())];
    match window.iter().position(|&b| b == b'\n') {
        Some(i) => &bytes[start + i + 1..],
        None => {
            // No newline nearby: at least don't start inside a UTF-8 sequence.
            let mut s = start;
            while s < bytes.len() && (bytes[s] & 0b1100_0000) == 0b1000_0000 {
                s += 1;
            }
            &bytes[s..]
        }
    }
}

/// Write `bytes` to `path` with mode 0600 via a temp file + rename.
fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let tmp = path.with_extension(format!("tmp-{}", uuid::Uuid::new_v4().simple()));
    let res = (|| {
        let mut opts = fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut f = opts.open(&tmp)?;
        f.write_all(bytes)?;
        fs::rename(&tmp, path)
    })();
    if res.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    res
}

/// Adopt a scrollback file written under the old naming scheme.
fn migrate_legacy(dir: &Path, key: &str, path: &Path) {
    let legacy = dir.join(legacy_name(key));
    if !path.exists() && legacy.is_file() && fs::rename(&legacy, path).is_ok() {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
        }
    }
}

#[derive(Debug, Serialize)]
pub struct Scrollback {
    /// Raw bytes of the scrollback, base64-encoded. Empty string if none.
    pub data: String,
    /// Unix seconds of last save, or 0 if no prior session.
    pub saved_at: u64,
}

#[tauri::command]
pub fn read_scrollback(host_key: String) -> Result<Scrollback, String> {
    let dir = sessions_dir()?;
    let path = dir.join(file_name(&host_key));
    migrate_legacy(&dir, &host_key, &path);
    if !path.exists() {
        return Ok(Scrollback { data: String::new(), saved_at: 0 });
    }
    let bytes = fs::read(&path).map_err(|e| format!("read: {}", e))?;
    let saved_at = fs::metadata(&path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0);
    Ok(Scrollback { data: B64.encode(keep_tail(&bytes, MAX_SCROLLBACK)), saved_at })
}

#[tauri::command]
pub fn write_scrollback(host_key: String, data: String) -> Result<(), String> {
    // A base64 string longer than this decodes to more than we'd keep
    // anyway; refuse absurd payloads before decoding them.
    if data.len() > 64 * 1024 * 1024 {
        return Err("scrollback too large".into());
    }
    let bytes = B64.decode(data.as_bytes()).map_err(|e| format!("bad base64: {}", e))?;
    let path = session_file(&host_key)?;
    write_private(&path, keep_tail(&bytes, MAX_SCROLLBACK)).map_err(|e| format!("write: {}", e))
}

#[tauri::command]
pub fn clear_scrollback(host_key: String) -> Result<(), String> {
    let dir = sessions_dir()?;
    for p in [dir.join(file_name(&host_key)), dir.join(legacy_name(&host_key))] {
        if p.exists() {
            fs::remove_file(&p).map_err(|e| format!("remove: {}", e))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distinct_keys_get_distinct_files() {
        let keys = ["a:b", "a/b", "a b", "a_b", "saved:123", "user@host", "user@host:2"];
        let names: std::collections::HashSet<_> = keys.iter().map(|k| file_name(k)).collect();
        assert_eq!(names.len(), keys.len());
        // The legacy mapping collided on these.
        assert_eq!(legacy_name("a:b"), legacy_name("a/b"));
    }

    #[test]
    fn names_are_stable_safe_and_bounded() {
        assert_eq!(file_name("user@host"), file_name("user@host"));
        assert_eq!(fnv1a64(b""), 0xcbf2_9ce4_8422_2325);
        assert_eq!(fnv1a64(b"a"), 0xaf63_dc4c_8601_ec8c);
        let n = file_name(&"x/".repeat(500));
        assert!(n.len() <= 60 + 1 + 16 + 4);
        assert!(!n.contains('/'));
        assert!(!file_name("../../etc").starts_with('.'));
        assert!(file_name("").starts_with("session-"));
    }

    #[test]
    fn keep_tail_caps_at_a_line_boundary() {
        let mut data = Vec::new();
        for i in 0..100 { data.extend_from_slice(format!("line {}\n", i).as_bytes()); }
        let kept = keep_tail(&data, 50);
        assert!(kept.len() <= 50);
        assert!(kept.starts_with(b"line "));
        assert!(kept.ends_with(b"line 99\n"));
        assert_eq!(keep_tail(b"short", 50), b"short");
    }

    #[test]
    fn keep_tail_never_starts_mid_utf8() {
        let data = "é".repeat(100); // 2 bytes each, no newlines
        let kept = keep_tail(data.as_bytes(), 51);
        assert!(std::str::from_utf8(kept).is_ok());
    }

    #[cfg(unix)]
    #[test]
    fn writes_are_private_and_legacy_files_are_adopted() {
        use std::os::unix::fs::PermissionsExt;
        let d = std::env::temp_dir().join(format!("bishop-sb-test-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&d).unwrap();
        let key = "alias:prod";
        fs::write(d.join(legacy_name(key)), b"old output").unwrap();
        let path = d.join(file_name(key));
        migrate_legacy(&d, key, &path);
        assert_eq!(fs::read(&path).unwrap(), b"old output");
        assert!(!d.join(legacy_name(key)).exists());
        assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        write_private(&path, b"new").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"new");
        assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(fs::read_dir(&d).unwrap().count(), 1);
        fs::remove_dir_all(&d).unwrap();
    }
}
