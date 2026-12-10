mod audit;
mod commands;
mod config;
mod db;
mod deploy_script;
mod errors;
mod fsutil;
mod paths;
mod runner;
mod shell_path;
mod ssh;
mod stream;
mod tray;
mod quit_guard;
mod types;
mod validate;

use commands::check::CheckStreams;
use commands::deploy::DeployStreams;
use commands::logs::LogStreams;
use commands::metrics::MetricsStreams;
use commands::step::StepStreams;
use commands::terminal::TerminalSessions;
use db::Db;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tauri::{Manager, RunEvent};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};

/// Set once the user agreed to quit while deploys were running.
static QUIT_CONFIRMED: AtomicBool = AtomicBool::new(false);
/// A "quit anyway?" dialog is on screen.
static QUIT_PROMPT_OPEN: AtomicBool = AtomicBool::new(false);

/// Handle an exit request: if deploy/check/setup scripts are running, ask
/// first (and keep running unless the user agrees). Returns true when the
/// exit should be prevented for now.
fn confirm_exit(app: &tauri::AppHandle, code: Option<i32>) -> bool {
    let restarting = code == Some(tauri::RESTART_EXIT_CODE);
    if restarting || QUIT_CONFIRMED.load(Ordering::SeqCst) || runner::running_count() == 0 {
        return false;
    }
    if !QUIT_PROMPT_OPEN.swap(true, Ordering::SeqCst) {
        tray::show_window(app);
        let handle = app.clone();
        let n = runner::running_count();
        let detail = if n == 1 {
            "Quitting stops it, and it may leave the server half-updated.".to_string()
        } else {
            format!("{} tasks are running. Quitting stops them, and may leave servers half-updated.", n)
        };
        app.dialog()
            .message(detail)
            .title("A deploy is still running. Quit anyway?")
            .kind(MessageDialogKind::Warning)
            .buttons(MessageDialogButtons::OkCancelCustom("Quit".into(), "Keep running".into()))
            .show(move |quit| {
                QUIT_PROMPT_OPEN.store(false, Ordering::SeqCst);
                if quit {
                    QUIT_CONFIRMED.store(true, Ordering::SeqCst);
                    handle.exit(0);
                }
            });
    }
    true
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env()
            .unwrap_or_else(|_| "info".into()))
        .init();

    // Apps opened from Finder get a minimal PATH without docker/op/brew
    // tools; resolve the login shell's PATH in the background.
    shell_path::warm();

    // Migrate legacy overlord/ directories before any code reads config.
    paths::migrate_legacy_dirs();

    tauri::Builder::default()
        // Must be the first plugin: a second launch hands over to the running
        // instance (which shows its window) and exits, so two trays never
        // share the DB and settings.
        .plugin(tauri_plugin_single_instance::init(|app, _argv, _cwd| {
            tray::show_window(app);
        }))
        .plugin(tauri_plugin_shell::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_fs::init())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_window_state::Builder::default().build())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_process::init())
        .setup(|app| {
            // Never panic on a bad history DB: move it aside or fall back to
            // memory, and tell the user.
            let opened = Db::open_or_recover();
            match opened.db.mark_interrupted() {
                Ok(n) if n > 0 => tracing::info!("marked {} unfinished deploys as interrupted", n),
                Ok(_) => {}
                Err(e) => tracing::warn!("couldn't mark unfinished deploys: {:#}", e),
            }
            app.manage(opened.db);
            if let Some(warning) = opened.warning {
                app.dialog()
                    .message(warning)
                    .title("Deploy history")
                    .kind(MessageDialogKind::Warning)
                    .show(|_| {});
            }
            tray::init(app.handle())?;
            quit_guard::install(app.handle());
            std::thread::spawn(commands::paste::prune_local_pastes);
            Ok(())
        })
        .on_window_event(|window, event| {
            match event {
                // On close-request, hide the window instead of quitting so the
                // tray stays useful. Quit via tray menu or ⌘Q.
                tauri::WindowEvent::CloseRequested { api, .. } if window.label() == "main" => {
                    let _ = window.hide();
                    api.prevent_close();
                }
                // Pick up projects/hosts/ssh-config changes made elsewhere.
                tauri::WindowEvent::Focused(true) if window.label() == "main" => {
                    if let Err(e) = tray::refresh(window.app_handle()) {
                        tracing::warn!("tray refresh failed: {}", e);
                    }
                }
                _ => {}
            }
        })
        .manage(LogStreams::default())
        .manage(DeployStreams::default())
        .manage(CheckStreams::default())
        .manage(StepStreams::default())
        .manage(TerminalSessions::default())
        .manage(MetricsStreams::default())
        .manage(commands::monitor::MonitorState::default())
        .invoke_handler(tauri::generate_handler![
            commands::projects::list_projects,
            commands::projects::add_project,
            commands::projects::remove_project,
            commands::projects::ping_env,
            commands::containers::get_containers,
            commands::logs::start_log_stream,
            commands::logs::stop_log_stream,
            commands::deploy::start_deploy,
            commands::deploy::cancel_deploy,
            commands::deploy::restart_service,
            commands::env_vars::get_env_vars,
            commands::env_vars::set_env_var,
            commands::env_vars::delete_env_var,
            commands::history::list_deploys,
            commands::history::get_deploy_log,
            commands::check::start_health_check,
            commands::check::cancel_health_check,
            commands::terminal::start_terminal,
            commands::terminal::term_write,
            commands::terminal::term_resize,
            commands::terminal::term_close,
            commands::metrics::start_metrics,
            commands::metrics::stop_metrics,
            commands::monitor::monitor_server,
            commands::monitor::monitor_history,
            commands::monitor::monitor_alert,
            commands::onepassword::op_status,
            commands::onepassword::op_read,
            commands::init_project::init_project,
            commands::init_project::update_remote,
            commands::step::start_cli_step,
            commands::step::cancel_cli_step,
            commands::hosts::list_saved_hosts,
            commands::hosts::add_saved_host,
            commands::hosts::update_saved_host,
            commands::hosts::remove_saved_host,
            commands::hosts::list_ssh_config_hosts,
            commands::scrollback::read_scrollback,
            commands::scrollback::write_scrollback,
            commands::scrollback::clear_scrollback,
            commands::scaffold::has_compose_file,
            commands::scaffold::read_compose_file,
            commands::scaffold::write_compose_file,
            commands::scaffold::has_dockerfile,
            commands::scaffold::read_dockerfile,
            commands::scaffold::write_dockerfile,
            commands::scaffold::has_shared_files,
            commands::scaffold::shared_file_status,
            commands::scaffold::read_shared_compose,
            commands::scaffold::write_shared_compose,
            commands::scaffold::read_shared_traefik,
            commands::scaffold::write_shared_traefik,
            commands::scaffold::read_shared_init_db,
            commands::scaffold::write_shared_init_db,
            commands::scaffold::has_dockerignore,
            commands::scaffold::read_dockerignore,
            commands::scaffold::write_dockerignore,
            tray::refresh_tray,
            tray::set_tray_tooltip,
            deploy_script::install_deploy_script,
            deploy_script::has_local_deploy_script,
            commands::ssh_test::test_ssh,
            commands::sample::clone_sample,
            commands::paste::paste_file_local,
            commands::paste::paste_file_remote,
        ])
        .build(tauri::generate_context!())
        .expect("error while building tauri application")
        .run(|app, event| match event {
            RunEvent::ExitRequested { api, code, .. } => {
                if confirm_exit(app, code) {
                    api.prevent_exit();
                }
            }
            // Scripts run in their own process groups, so they'd outlive the
            // app: stop them (SIGTERM, then SIGKILL after a short grace).
            RunEvent::Exit => runner::kill_all_blocking(Duration::from_millis(1500)),
            // Clicking the Dock icon while the window is hidden shows it.
            #[cfg(target_os = "macos")]
            RunEvent::Reopen { .. } => tray::show_window(app),
            _ => {}
        });
}
