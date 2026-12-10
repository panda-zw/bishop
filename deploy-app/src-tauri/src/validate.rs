//! Input validation shared by commands that turn renderer- or repo-supplied
//! values into ssh arguments, file contents or event names.

/// SSH user or host: `[A-Za-z0-9._-]`, non-empty, no leading `-` (which ssh
/// would read as an option, e.g. `-oProxyCommand=…`).
pub fn ssh_token(field: &str, v: &str) -> Result<(), String> {
    if v.is_empty() {
        return Err(format!("{} is required", field));
    }
    if v.starts_with('-') {
        return Err(format!("{} can't start with '-'", field));
    }
    if !v.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-')) {
        return Err(format!("{} may only contain letters, digits, '.', '_' and '-'", field));
    }
    Ok(())
}

/// App name: like an ssh token but without dots, because the remote file
/// format `user@host:app.domain` splits the app name at the first dot.
pub fn app_name(v: &str) -> Result<(), String> {
    if v.is_empty() {
        return Err("App name is required".into());
    }
    if v.starts_with('-') {
        return Err("App name can't start with '-'".into());
    }
    if !v.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-')) {
        return Err("App name may only contain letters, digits, '_' and '-'".into());
    }
    Ok(())
}

/// Domain: `[A-Za-z0-9.-_]`, must not start with `-` or `.`.
pub fn domain(v: &str) -> Result<(), String> {
    if v.starts_with('-') || v.starts_with('.') {
        return Err("Domain can't start with '-' or '.'".into());
    }
    if !v.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-')) {
        return Err("Domain may only contain letters, digits, '.', '_' and '-'".into());
    }
    Ok(())
}

/// A deliberately simple email check: one `@`, a non-empty local part made of
/// safe characters, and a dotted domain. It also keeps shell/YAML
/// metacharacters out of `ACME_EMAIL`.
pub fn email(v: &str) -> Result<(), String> {
    let bad = || Err(format!("'{}' doesn't look like an email address", v));
    let Some((local, dom)) = v.split_once('@') else { return bad() };
    if local.is_empty() || local.len() > 64 || dom.len() > 253 {
        return bad();
    }
    if !local.chars().all(|c| c.is_ascii_alphanumeric() || "._%+-".contains(c)) {
        return bad();
    }
    let labels: Vec<&str> = dom.split('.').collect();
    if labels.len() < 2
        || labels.iter().any(|l| {
            l.is_empty()
                || l.starts_with('-')
                || !l.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
        })
    {
        return bad();
    }
    Ok(())
}

/// Resolve the stream id for a stream-starting command. The frontend may pick
/// the id itself (so it can register listeners before invoking); it must then
/// be a canonical hyphenated UUID, which is also safe in Tauri event names.
pub fn stream_id(given: Option<String>) -> Result<String, String> {
    match given {
        None => Ok(uuid::Uuid::new_v4().to_string()),
        Some(s) => {
            let ok = s.len() == 36
                && s.chars().all(|c| c.is_ascii_hexdigit() || c == '-')
                && uuid::Uuid::parse_str(&s).is_ok();
            if ok { Ok(s) } else { Err(format!("invalid stream id {:?}", s)) }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ssh_tokens() {
        assert!(ssh_token("host", "example.com").is_ok());
        assert!(ssh_token("host", "10.0.0.1").is_ok());
        assert!(ssh_token("user", "deploy_user-1").is_ok());
        assert!(ssh_token("host", "").is_err());
        assert!(ssh_token("host", "-oProxyCommand=x").is_err());
        assert!(ssh_token("host", "a b").is_err());
        assert!(ssh_token("user", "a@b").is_err());
        assert!(ssh_token("host", "h:22").is_err());
        assert!(ssh_token("host", "a\nb").is_err());
    }

    #[test]
    fn app_names() {
        assert!(app_name("my-app_2").is_ok());
        assert!(app_name("my.app").is_err());
        assert!(app_name("-x").is_err());
        assert!(app_name("").is_err());
    }

    #[test]
    fn domains() {
        assert!(domain("example.com").is_ok());
        assert!(domain("a-b.example.co.uk").is_ok());
        assert!(domain(".example.com").is_err());
        assert!(domain("-x.com").is_err());
        assert!(domain("ex ample.com").is_err());
        assert!(domain("x.com/$(id)").is_err());
    }

    #[test]
    fn emails() {
        assert!(email("ops@example.org").is_ok());
        assert!(email("first.last+tag@mail.example.co").is_ok());
        assert!(email("nope").is_err());
        assert!(email("a@b").is_err());
        assert!(email("@b.com").is_err());
        assert!(email("a b@c.com").is_err());
        assert!(email("a@c.com'; rm -rf /").is_err());
        assert!(email("a@-c.com").is_err());
    }

    #[test]
    fn stream_ids() {
        let generated = stream_id(None).unwrap();
        assert_eq!(generated.len(), 36);
        let given = "123e4567-e89b-12d3-a456-426614174000".to_string();
        assert_eq!(stream_id(Some(given.clone())).unwrap(), given);
        assert!(stream_id(Some("not-a-uuid".into())).is_err());
        assert!(stream_id(Some("{123e4567-e89b-12d3-a456-426614174000}".into())).is_err());
        assert!(stream_id(Some("123e4567e89b12d3a456426614174000".into())).is_err());
        assert!(stream_id(Some("x23e4567-e89b-12d3-a456-42661417400:".into())).is_err());
    }
}
