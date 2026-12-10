//! .env viewer/editor. Fetches `<app_dir>/.env` over SSH, parses into
//! structured entries, and flags secret keys (same pattern as the CLI:
//! SECRET|PASSWORD|KEY|TOKEN). Masking happens in the frontend — we return
//! full values plus an `is_secret` flag.

use crate::config::project::load_project;
use crate::ssh;
use crate::types::Environment;
use once_cell::sync::Lazy;
use parking_lot::Mutex;
use serde::Serialize;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

#[derive(Debug, Serialize, Clone)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum EnvLine {
    Comment { text: String },
    Blank,
    Var { key: String, value: String, is_secret: bool },
    Raw { text: String },
}

#[tauri::command]
pub async fn get_env_vars(project_path: String, env: String) -> Result<Vec<EnvLine>, String> {
    let proj = load_project(&PathBuf::from(&project_path)).map_err(|e| format!("{:#}", e))?;
    let environment = proj.remotes.into_iter().find(|e| e.name == env)
        .ok_or_else(|| format!("environment '{}' not found", env))?;

    let cmd = format!("cat {}/.env", shell_quote(&environment.app_dir));
    let stdout = ssh::exec(&environment.ssh_user, &environment.ssh_host, &cmd).await
        .map_err(|e| format!("{:#}", e))?;

    Ok(parse_env(&stdout))
}

fn parse_env(content: &str) -> Vec<EnvLine> {
    content.lines().map(|line| {
        let trimmed = line.trim_end();
        if trimmed.is_empty() { return EnvLine::Blank; }
        if trimmed.starts_with('#') { return EnvLine::Comment { text: trimmed.to_string() }; }
        if let Some((key, value)) = trimmed.split_once('=') {
            let key = key.trim();
            if is_valid_key(key) {
                return EnvLine::Var {
                    key: key.to_string(),
                    value: value.to_string(),
                    is_secret: is_secret_key(key),
                };
            }
        }
        EnvLine::Raw { text: trimmed.to_string() }
    }).collect()
}

fn is_valid_key(k: &str) -> bool {
    !k.is_empty() && k.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
}

fn is_secret_key(k: &str) -> bool {
    let u = k.to_uppercase();
    u.contains("SECRET") || u.contains("PASSWORD") || u.contains("KEY") || u.contains("TOKEN")
}

fn shell_quote(s: &str) -> String {
    let escaped = s.replace('\'', "'\\''");
    format!("'{}'", escaped)
}

/// Validate key: uppercase letters, digits, underscores, must not start with digit.
fn validate_key(key: &str) -> Result<(), String> {
    if key.is_empty() {
        return Err("key is empty".into());
    }
    if key.chars().next().map(|c| c.is_ascii_digit()).unwrap_or(false) {
        return Err("key must not start with a digit".into());
    }
    if !key.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_') {
        return Err("key must be uppercase letters, digits, or underscores".into());
    }
    Ok(())
}

async fn read_env_file(env: &Environment) -> Result<String, anyhow::Error> {
    let cmd = format!("cat {}/.env", shell_quote(&env.app_dir));
    ssh::exec(&env.ssh_user, &env.ssh_host, &cmd).await
}

/// Remote script that replaces `.env` with the bytes on stdin. The content
/// never appears on a command line (where `ps` could see it). A random temp
/// name avoids collisions, `umask 077` + `chmod 600` keep the file private
/// (a plain `mv` used to leave it 0644), and the previous file is kept as
/// `.env.bak` (also 0600).
fn write_env_script(app_dir: &str) -> String {
    format!(
        "cd {dir} || exit 1; umask 077; t=$(mktemp .env.bishop.XXXXXX) || exit 1; \
         if cat > \"$t\" && chmod 600 \"$t\" \
            && {{ [ ! -f .env ] || {{ cp -p .env .env.bak && chmod 600 .env.bak; }}; }} \
            && mv -f \"$t\" .env; then exit 0; fi; \
         rm -f \"$t\"; exit 1",
        dir = shell_quote(app_dir),
    )
}

async fn write_env_file(env: &Environment, content: &str) -> Result<(), anyhow::Error> {
    let cmd = write_env_script(&env.app_dir);
    ssh::exec_stdin(&env.ssh_user, &env.ssh_host, &cmd, content.as_bytes()).await.map(|_| ())
}

/// Values are written as `KEY=value` lines; a line break would inject extra
/// variables (or break the file), so reject it.
fn validate_value(value: &str) -> Result<(), String> {
    if value.contains('\n') || value.contains('\r') || value.contains('\0') {
        return Err("Values can't contain line breaks.".into());
    }
    Ok(())
}

/// One lock per (project, env): two edits from the app could otherwise both
/// read the old file and the second write would drop the first change.
type EditLocks = HashMap<(String, String), Arc<tokio::sync::Mutex<()>>>;
static EDIT_LOCKS: Lazy<Mutex<EditLocks>> = Lazy::new(|| Mutex::new(HashMap::new()));

fn edit_lock(project_path: &str, env: &str) -> Arc<tokio::sync::Mutex<()>> {
    EDIT_LOCKS
        .lock()
        .entry((project_path.to_string(), env.to_string()))
        .or_default()
        .clone()
}

fn upsert_line(content: &str, key: &str, value: &str) -> String {
    let mut found = false;
    let mut out = String::with_capacity(content.len() + key.len() + value.len() + 2);
    let had_trailing_newline = content.ends_with('\n');

    for (i, line) in content.lines().enumerate() {
        if i > 0 { out.push('\n'); }
        if !found && line_key(line) == Some(key) {
            out.push_str(key);
            out.push('=');
            out.push_str(value);
            found = true;
        } else {
            out.push_str(line);
        }
    }

    if !found {
        if !out.is_empty() { out.push('\n'); }
        out.push_str(key);
        out.push('=');
        out.push_str(value);
        out.push('\n');
    } else if had_trailing_newline {
        out.push('\n');
    }

    out
}

fn delete_line(content: &str, key: &str) -> String {
    let had_trailing_newline = content.ends_with('\n');
    let mut out = String::with_capacity(content.len());
    let mut first = true;
    for line in content.lines() {
        if line_key(line) == Some(key) { continue; }
        if !first { out.push('\n'); }
        out.push_str(line);
        first = false;
    }
    if had_trailing_newline && !out.is_empty() { out.push('\n'); }
    out
}

fn line_key(line: &str) -> Option<&str> {
    let trimmed = line.trim_start();
    if trimmed.starts_with('#') { return None; }
    let (k, _) = trimmed.split_once('=')?;
    let k = k.trim();
    if is_valid_key(k) { Some(k) } else { None }
}

#[tauri::command]
pub async fn set_env_var(
    project_path: String,
    env: String,
    key: String,
    value: String,
) -> Result<(), String> {
    validate_key(&key)?;
    validate_value(&value)?;
    let proj = load_project(&PathBuf::from(&project_path)).map_err(|e| format!("{:#}", e))?;
    let lock = edit_lock(&proj.path, &env);
    let environment = proj.remotes.into_iter().find(|e| e.name == env)
        .ok_or_else(|| format!("environment '{}' not found", env))?;

    let _guard = lock.lock().await;
    let current = read_env_file(&environment).await.map_err(|e| format!("{:#}", e))?;
    let updated = upsert_line(&current, &key, &value);
    write_env_file(&environment, &updated).await.map_err(|e| format!("{:#}", e))?;
    Ok(())
}

#[tauri::command]
pub async fn delete_env_var(
    project_path: String,
    env: String,
    key: String,
) -> Result<(), String> {
    validate_key(&key)?;
    let proj = load_project(&PathBuf::from(&project_path)).map_err(|e| format!("{:#}", e))?;
    let lock = edit_lock(&proj.path, &env);
    let environment = proj.remotes.into_iter().find(|e| e.name == env)
        .ok_or_else(|| format!("environment '{}' not found", env))?;

    let _guard = lock.lock().await;
    let current = read_env_file(&environment).await.map_err(|e| format!("{:#}", e))?;
    let updated = delete_line(&current, &key);
    write_env_file(&environment, &updated).await.map_err(|e| format!("{:#}", e))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn upsert_updates_existing() {
        let input = "FOO=1\nBAR=2\n";
        let out = upsert_line(input, "BAR", "99");
        assert_eq!(out, "FOO=1\nBAR=99\n");
    }

    #[test]
    fn upsert_appends_new() {
        let input = "FOO=1\n";
        let out = upsert_line(input, "BAR", "2");
        assert_eq!(out, "FOO=1\nBAR=2\n");
    }

    #[test]
    fn upsert_preserves_comments_and_blanks() {
        let input = "# header\nFOO=1\n\nBAR=2\n";
        let out = upsert_line(input, "FOO", "x");
        assert_eq!(out, "# header\nFOO=x\n\nBAR=2\n");
    }

    #[test]
    fn upsert_handles_value_with_special_chars() {
        let input = "FOO=1\n";
        let out = upsert_line(input, "FOO", "a|b$c 'd\"");
        assert_eq!(out, "FOO=a|b$c 'd\"\n");
    }

    #[test]
    fn rejects_line_breaks_in_values() {
        assert!(validate_value("a b $c 'd").is_ok());
        assert!(validate_value("x\nEVIL=1").is_err());
        assert!(validate_value("x\r").is_err());
    }

    #[test]
    fn validates_keys() {
        assert!(validate_key("DATABASE_URL").is_ok());
        assert!(validate_key("1X").is_err());
        assert!(validate_key("A-B").is_err());
        assert!(validate_key("A B").is_err());
        assert!(validate_key("").is_err());
    }

    #[test]
    fn write_script_is_private_and_atomic() {
        let s = write_env_script("/opt/apps/it's");
        assert!(s.starts_with("cd '/opt/apps/it'\\''s' || exit 1; umask 077;"), "{}", s);
        assert!(s.contains("mktemp"));
        assert!(s.contains("chmod 600"));
        assert!(s.contains("cp -p .env .env.bak"));
        assert!(s.contains("mv -f"));
    }

    #[cfg(unix)]
    #[test]
    fn write_script_runs_under_sh() {
        use std::io::Write as _;
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("bishop-env-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(".env"), "OLD=1\n").unwrap();
        std::fs::set_permissions(dir.join(".env"), std::fs::Permissions::from_mode(0o644)).unwrap();
        let script = write_env_script(dir.to_str().unwrap());
        let mut child = std::process::Command::new("sh")
            .arg("-c").arg(&script)
            .stdin(std::process::Stdio::piped())
            .spawn().unwrap();
        child.stdin.take().unwrap().write_all(b"NEW=it's $x\n").unwrap();
        assert!(child.wait().unwrap().success());
        assert_eq!(std::fs::read_to_string(dir.join(".env")).unwrap(), "NEW=it's $x\n");
        assert_eq!(std::fs::read_to_string(dir.join(".env.bak")).unwrap(), "OLD=1\n");
        let mode = |f: &str| std::fs::metadata(dir.join(f)).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(".env"), 0o600);
        assert_eq!(mode(".env.bak"), 0o600);
        let leftovers = std::fs::read_dir(&dir).unwrap().count();
        assert_eq!(leftovers, 2);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn edit_locks_are_per_project_env() {
        let a = edit_lock("/p", "staging");
        let b = edit_lock("/p", "staging");
        let c = edit_lock("/p", "production");
        assert!(Arc::ptr_eq(&a, &b));
        assert!(!Arc::ptr_eq(&a, &c));
    }

    #[test]
    fn delete_removes_line() {
        let input = "FOO=1\nBAR=2\nBAZ=3\n";
        let out = delete_line(input, "BAR");
        assert_eq!(out, "FOO=1\nBAZ=3\n");
    }
}
