use crate::config::{project, store};
use crate::ssh;
use crate::types::Project;
use std::path::{Path, PathBuf};

fn err(e: anyhow::Error) -> String { format!("{:#}", e) }

/// Placeholder for a stored project that can't be loaded, so the UI can show
/// why and let the user remove it instead of it silently disappearing.
fn broken_project(path: &str, e: &anyhow::Error) -> Project {
    let name = Path::new(path)
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| path.to_string());
    Project {
        path: path.to_string(),
        name,
        git_repo: None,
        remotes: vec![],
        error: Some(format!("{:#}", e)),
    }
}

#[tauri::command]
pub fn list_projects() -> Result<Vec<Project>, String> {
    let settings = store::load().map_err(err)?;
    let mut out = Vec::new();
    for p in &settings.project_paths {
        match project::load_project(&PathBuf::from(p)) {
            Ok(proj) => out.push(proj),
            Err(e) => {
                tracing::warn!("stored project {} failed to load: {:#}", p, e);
                out.push(broken_project(p, &e));
            }
        }
    }
    Ok(out)
}

#[tauri::command]
pub fn add_project(path: String) -> Result<Project, String> {
    let proj = project::load_project(&PathBuf::from(&path)).map_err(err)?;
    store::update(|settings| {
        if !settings.project_paths.iter().any(|p| p == &proj.path) {
            settings.project_paths.push(proj.path.clone());
        }
        Ok(())
    })
    .map_err(err)?;
    Ok(proj)
}

/// Removes by the stored path string, so it also works for projects that no
/// longer load (their `path` is the stored string as-is).
#[tauri::command]
pub fn remove_project(path: String) -> Result<(), String> {
    store::update(|settings| {
        settings.project_paths.retain(|p| p != &path);
        Ok(())
    })
    .map_err(err)
}

#[tauri::command]
pub async fn ping_env(project_path: String, env: String) -> Result<bool, String> {
    let proj = project::load_project(&PathBuf::from(&project_path)).map_err(err)?;
    let environment = proj.remotes.into_iter().find(|e| e.name == env)
        .ok_or_else(|| format!("environment '{}' not found", env))?;
    Ok(ssh::reachable(&environment.ssh_user, &environment.ssh_host).await)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn broken_project_keeps_stored_path_and_folder_name() {
        let p = broken_project("/Users/me/gone/my-app", &anyhow::anyhow!("no .deploy/"));
        assert_eq!(p.path, "/Users/me/gone/my-app");
        assert_eq!(p.name, "my-app");
        assert!(p.remotes.is_empty());
        assert_eq!(p.error.as_deref(), Some("no .deploy/"));
        let json = serde_json::to_value(&p).unwrap();
        assert_eq!(json["error"], "no .deploy/");
        let ok = Project { error: None, ..p };
        assert!(serde_json::to_value(&ok).unwrap().get("error").is_none());
    }
}
