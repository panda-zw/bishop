use crate::types::Environment;
use anyhow::{anyhow, Result};
use std::fs;
use std::path::Path;

/// Remote file format matches the ./deploy script:
///   user@host:app-name.domain
/// where app-name is everything up to the first '.', domain is the rest.
/// If there's no '.', domain is empty.
pub fn parse_remote_file(env_name: &str, file_path: &Path) -> Result<Environment> {
    let raw = fs::read_to_string(file_path)?;
    let raw: String = raw.chars().filter(|c| !c.is_whitespace()).collect();
    if raw.is_empty() {
        return Err(anyhow!("remote file {} is empty", env_name));
    }

    let (ssh_part, app_part) = raw
        .split_once(':')
        .ok_or_else(|| anyhow!("remote '{}' missing ':' separator", env_name))?;

    let (ssh_user, ssh_host) = ssh_part
        .split_once('@')
        .ok_or_else(|| anyhow!("remote '{}' ssh part missing '@'", env_name))?;

    let (app_name, domain) = match app_part.split_once('.') {
        Some((name, dom)) => (name.to_string(), Some(dom.to_string())),
        None => (app_part.to_string(), None),
    };

    // These values end up in ssh argv and remote paths. A cloned repo is
    // untrusted input: `-oProxyCommand=…@host` would otherwise run a local
    // command as soon as the project is opened (the sidebar pings it).
    crate::validate::ssh_token("SSH user", ssh_user)
        .and_then(|_| crate::validate::ssh_token("SSH host", ssh_host))
        .and_then(|_| crate::validate::app_name(&app_name))
        .and_then(|_| domain.as_deref().map(crate::validate::domain).unwrap_or(Ok(())))
        .map_err(|e| anyhow!("remote '{}': {}", env_name, e))?;

    let app_dir = format!("/opt/apps/{}", app_name);

    Ok(Environment {
        name: env_name.to_string(),
        ssh_user: ssh_user.to_string(),
        ssh_host: ssh_host.to_string(),
        app_name,
        domain,
        app_dir,
    })
}

pub fn list_remotes(project_path: &Path) -> Result<Vec<Environment>> {
    let dir = project_path.join(".deploy").join("remotes");
    if !dir.is_dir() {
        return Ok(vec![]);
    }
    let mut envs = Vec::new();
    for entry in fs::read_dir(&dir)? {
        let entry = entry?;
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let name = match path.file_name().and_then(|s| s.to_str()) {
            Some(n) if !n.starts_with('.') => n.to_string(),
            _ => continue,
        };
        match parse_remote_file(&name, &path) {
            Ok(env) => envs.push(env),
            Err(e) => tracing::warn!("skipping remote {}: {}", name, e),
        }
    }
    envs.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(envs)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(content: &str) -> Result<Environment> {
        let dir = std::env::temp_dir().join(format!("bishop-remote-test-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&dir).unwrap();
        let f = dir.join("staging");
        fs::write(&f, content).unwrap();
        let r = parse_remote_file("staging", &f);
        let _ = fs::remove_dir_all(&dir);
        r
    }

    #[test]
    fn parses_valid_remote() {
        let e = parse("deploy@1.2.3.4:myapp.example.com\n").unwrap();
        assert_eq!(e.ssh_user, "deploy");
        assert_eq!(e.ssh_host, "1.2.3.4");
        assert_eq!(e.app_name, "myapp");
        assert_eq!(e.domain.as_deref(), Some("example.com"));
        assert_eq!(e.app_dir, "/opt/apps/myapp");
    }

    #[test]
    fn rejects_option_injection() {
        assert!(parse("-oProxyCommand=touch$IFS/tmp/x@h:app").is_err());
        assert!(parse("root@-oProxyCommand=x:app").is_err());
        assert!(parse("root@host:-app").is_err());
        assert!(parse("root@host:app.ex$(id).com").is_err());
    }
}
