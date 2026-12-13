mod action;
mod commands;
mod domain;
mod history;
mod models;
mod process;
mod query;
mod scan_directory;
mod shellenv;
mod version;

pub fn run() {
    tauri::Builder::default()
        .manage(commands::mise::MiseState::new(None))
        .plugin(tauri_plugin_opener::init())
        .invoke_handler(tauri::generate_handler![
            commands::mise::mise_version,
            commands::mise::mise_fetch_tools,
            commands::mise::mise_hydrate_tool,
            commands::mise::mise_environment_signals,
            commands::mise::mise_dashboard_tool_summary,
            commands::mise::mise_current_tools,
            commands::mise::mise_outdated,
            commands::mise::mise_settings,
            commands::mise::mise_environment,
            commands::mise::mise_which,
            commands::mise::mise_shell_which,
            commands::mise::mise_ls_remote,
            commands::mise::mise_shell_environment,
            commands::mise::mise_executable_path,
            commands::mise::mise_windows_shim_status,
            commands::mise::mise_run_action_script,
            commands::mise::mise_fetch_history,
            commands::mise::mise_append_history_entry,
            commands::mise::mise_fetch_scan_directories,
            commands::mise::mise_add_scan_directory,
            commands::mise::mise_remove_scan_directory,
            commands::mise::mise_set_scan_directory_enabled,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
