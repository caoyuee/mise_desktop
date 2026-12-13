mod action;
mod commands;
mod config;
mod config_watch;
mod domain;
mod history;
mod models;
mod process;
mod project_scan;
mod query;
mod scan_directory;
mod self_update;
mod shellenv;
mod version;

pub fn run() {
    tauri::Builder::default()
        .manage(commands::mise::MiseState::new(None))
        .manage(commands::mise::MiseConfigWatchState::new())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_process::init())
        .invoke_handler(tauri::generate_handler![
            commands::mise::mise_version,
            commands::mise::mise_fetch_tools,
            commands::mise::mise_hydrate_tool,
            commands::mise::mise_environment_signals,
            commands::mise::mise_dashboard_tool_summary,
            commands::mise::mise_current_tools,
            commands::mise::mise_outdated,
            commands::mise::mise_settings,
            commands::mise::mise_global_config_path,
            commands::mise::mise_environment,
            commands::mise::mise_which,
            commands::mise::mise_shell_which,
            commands::mise::mise_ls_remote,
            commands::mise::mise_shell_environment,
            commands::mise::mise_executable_path,
            commands::mise::mise_windows_shim_status,
            commands::mise::mise_fetch_projects,
            commands::mise::mise_run_action_script,
            commands::mise::mise_check_self_update,
            commands::mise::mise_run_self_update,
            commands::mise::mise_fetch_history,
            commands::mise::mise_append_history_entry,
            commands::mise::mise_fetch_scan_directories,
            commands::mise::mise_add_scan_directory,
            commands::mise::mise_remove_scan_directory,
            commands::mise::mise_set_scan_directory_enabled,
            commands::mise::mise_fetch_config_workspace,
            commands::mise::mise_preview_config_document_save,
            commands::mise::mise_preview_runtime_settings_save,
            commands::mise::mise_preview_proxy_settings_save,
            commands::mise::mise_save_config_document,
            commands::mise::mise_watch_config_paths,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
