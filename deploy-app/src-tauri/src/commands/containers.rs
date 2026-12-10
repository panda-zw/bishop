use crate::config::project::load_project;
use crate::ssh;
use crate::types::Container;
use serde::Deserialize;
use std::path::PathBuf;

fn err(e: anyhow::Error) -> String { format!("{:#}", e) }

#[derive(Debug, Deserialize)]
struct DockerPsRow {
    #[serde(rename = "Names")]    names: String,
    #[serde(rename = "State")]    state: String,
    #[serde(rename = "Status")]   status: String,
    #[serde(rename = "Image")]    image: String,
    #[serde(rename = "Ports", default)] ports: String,
    #[serde(rename = "Labels", default)] labels: String,
}

/// Compose's project name for a folder: lowercase, only `[a-z0-9_-]`.
/// The CLI runs compose in `/opt/apps/<app>`, so the project is `<app>`.
fn compose_project_name(dir_name: &str) -> String {
    dir_name
        .to_lowercase()
        .chars()
        .filter(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == '_' || *c == '-')
        .collect()
}

/// Value of one label in docker's `k=v,k=v` Labels string. (Other labels'
/// values may contain commas; the compose ones never do.)
fn label<'a>(labels: &'a str, key: &str) -> Option<&'a str> {
    labels
        .split(',')
        .find_map(|kv| kv.strip_prefix(key).and_then(|rest| rest.strip_prefix('=')))
}

/// Does this container belong to the app? Compose-managed containers are
/// matched exactly by their compose project; others only by the exact names
/// the CLI uses. The old `<app>-` prefix match also caught `<app>-staging-*`
/// containers of a different app on the same server.
fn belongs_to_app(row: &DockerPsRow, app_name: &str) -> bool {
    match label(&row.labels, "com.docker.compose.project") {
        Some(project) => project == compose_project_name(app_name),
        None => row.names == app_name || row.names == format!("{}-app", app_name),
    }
}

/// Returns the containers of the environment's compose project (see
/// [`belongs_to_app`]).
#[tauri::command]
pub async fn get_containers(project_path: String, env: String) -> Result<Vec<Container>, String> {
    let proj = load_project(&PathBuf::from(&project_path)).map_err(err)?;
    let env = proj.remotes.into_iter().find(|e| e.name == env)
        .ok_or_else(|| format!("environment '{}' not found", env))?;

    // docker ps emits one JSON object per line (not a JSON array).
    let cmd = "docker ps -a --no-trunc --format '{{json .}}'";
    let stdout = ssh::exec(&env.ssh_user, &env.ssh_host, cmd).await
        .map_err(err)?;

    let mut out = Vec::new();
    for line in stdout.lines() {
        let line = line.trim();
        if line.is_empty() { continue; }
        let row: DockerPsRow = match serde_json::from_str(line) {
            Ok(r) => r,
            Err(e) => { tracing::warn!("docker ps row parse error: {} ({})", e, line); continue; }
        };
        if !belongs_to_app(&row, &env.app_name) {
            continue;
        }
        let health = extract_health(&row.status);
        let ports = row.ports.split(',').map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty()).collect();
        out.push(Container {
            name: row.names,
            state: row.state,
            status: row.status,
            image: row.image,
            ports,
            health,
        });
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(out)
}

fn extract_health(status: &str) -> Option<String> {
    // docker "Status" strings include "(healthy)", "(unhealthy)", "(health: starting)"
    let s = status.to_lowercase();
    if s.contains("(healthy)") { Some("healthy".into()) }
    else if s.contains("(unhealthy)") { Some("unhealthy".into()) }
    else if s.contains("health: starting") { Some("starting".into()) }
    else { None }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(name: &str, labels: &str) -> DockerPsRow {
        DockerPsRow {
            names: name.into(),
            state: "running".into(),
            status: "Up".into(),
            image: "img".into(),
            ports: String::new(),
            labels: labels.into(),
        }
    }

    #[test]
    fn matches_by_compose_project_not_prefix() {
        let mine = row("myapp-app", "com.docker.compose.project=myapp,com.docker.compose.service=app");
        let worker = row("myapp-worker", "traefik.http.routers.x.rule=Host(`a`,`b`),com.docker.compose.project=myapp");
        let other = row("myapp-staging-app", "com.docker.compose.project=myapp-staging");
        let shared = row("shared-postgres", "com.docker.compose.project=shared");
        assert!(belongs_to_app(&mine, "myapp"));
        assert!(belongs_to_app(&worker, "myapp"));
        assert!(!belongs_to_app(&other, "myapp"));
        assert!(!belongs_to_app(&shared, "myapp"));
        assert!(belongs_to_app(&other, "myapp-staging"));
    }

    #[test]
    fn unlabelled_containers_need_an_exact_name() {
        assert!(belongs_to_app(&row("myapp-app", ""), "myapp"));
        assert!(belongs_to_app(&row("myapp", ""), "myapp"));
        assert!(!belongs_to_app(&row("myapp-staging-app", ""), "myapp"));
    }

    #[test]
    fn project_names_are_normalized_like_compose() {
        assert_eq!(compose_project_name("MyApp"), "myapp");
        assert_eq!(compose_project_name("my_app-2"), "my_app-2");
        assert!(belongs_to_app(&row("MyApp-app", "com.docker.compose.project=myapp"), "MyApp"));
    }

    #[test]
    fn parses_docker_ps_json_with_labels() {
        let line = r#"{"Names":"myapp-app","State":"running","Status":"Up 2 hours (healthy)","Image":"ghcr.io/a/b:staging","Ports":"","Labels":"com.docker.compose.project=myapp"}"#;
        let r: DockerPsRow = serde_json::from_str(line).unwrap();
        assert!(belongs_to_app(&r, "myapp"));
        assert_eq!(extract_health(&r.status).as_deref(), Some("healthy"));
    }
}
