//! Command layer: thin Tauri handlers that delegate to the domain services.
//! All state lives in `MiseState` (process + query seams), so the frontend
//! sees a stable command surface regardless of the backend implementation.

use crate::action::{
    MiseActionProgressEvent, MiseActionProgressEventType, MiseActionResultPayload, MiseActionRunner,
};
use crate::config::MiseConfigService;
use crate::config_watch::CONFIG_WATCH_EVENT;
use crate::domain::MiseCliService;
use crate::history::HistoryStore;
use crate::models::{
    ConfigDocumentData, ConfigProxySettingsUpdate, ConfigRuntimeSettingsUpdate, ConfigSavePreview,
    ConfigWorkspaceData, DashboardToolSummary, EnvironmentSignal, HistoryEntry, MiseCurrentToolRef,
    MiseRemoteToolVersionRef, MiseResolvedExecutableRef, ProjectRecord, ScanDirectoryRecord,
    ShellEnvironmentLoadResult, ToolRecord, WindowsShimPathStatus,
};
use crate::process::{
    LocalMiseProcess, MiseCommandOutputSource, MiseOutputCallback, MiseProcessApi,
};
use crate::project_scan::LocalProjectScan;
use crate::query::{LocalMiseQuery, MiseQueryApi};
use crate::scan_directory::ScanDirectoryStore;
use crate::self_update;
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use tauri::{AppHandle, Emitter, State};

pub use crate::config_watch::MiseConfigWatchState;

/// Shared application state, port of the Dart service singletons.
pub struct MiseState {
    process: Arc<dyn MiseProcessApi>,
    query: Arc<dyn MiseQueryApi>,
    service: MiseCliService,
    action: MiseActionRunner,
    history: HistoryStore,
    scan_directories: ScanDirectoryStore,
    project_scan: LocalProjectScan,
}

impl MiseState {
    pub fn new(configured_executable_path: Option<String>) -> Self {
        let process: Arc<dyn MiseProcessApi> =
            Arc::new(LocalMiseProcess::new(configured_executable_path));
        let query: Arc<dyn MiseQueryApi> = Arc::new(LocalMiseQuery::new(process.clone()));
        let service = MiseCliService::new(process.clone(), query.clone());
        let action = MiseActionRunner::new(process.clone());
        let project_scan = LocalProjectScan::new(query.clone());
        Self {
            process,
            query,
            service,
            action,
            history: HistoryStore::default(),
            scan_directories: ScanDirectoryStore::default(),
            project_scan,
        }
    }
}

/// Port of `MiseActionService.runScript` — streams progress as
/// `mise-action-progress` window events and returns the full result.
/// Port of `ProjectScanService.fetchProjects` — scans the enabled roots for
/// mise workspaces and resolves each tool binding against the global config
/// and live `mise ls` output run inside the workspace.
#[tauri::command]
pub async fn mise_fetch_projects(
    state: State<'_, MiseState>,
    directories: Vec<ScanDirectoryRecord>,
) -> Result<Vec<ProjectRecord>, String> {
    Ok(state.project_scan.fetch_projects(&directories).await)
}

#[tauri::command]
pub async fn mise_run_action_script(
    app: AppHandle,
    state: State<'_, MiseState>,
    script: String,
    working_directory: Option<String>,
) -> Result<MiseActionResultPayload, String> {
    let on_progress = Arc::new(move |event: &MiseActionProgressEvent| {
        // Best-effort emission: a closed window must not fail the action.
        let _ = app.emit("mise-action-progress", event.clone());
    });
    state
        .action
        .run_script(&script, working_directory.as_deref(), Some(on_progress))
        .await
        .map(|result| result.to_payload())
        .map_err(error_message)
}

fn self_update_progress_event(
    event_type: MiseActionProgressEventType,
    command: &str,
    output: Option<String>,
    output_source: Option<MiseCommandOutputSource>,
    exit_code: Option<i32>,
) -> MiseActionProgressEvent {
    MiseActionProgressEvent {
        event_type,
        command: command.to_string(),
        command_index: 1,
        total_commands: 1,
        output,
        output_source,
        exit_code,
        lockfile_cleanup_report: None,
    }
}

/// Port of `MiseSelfUpdateService.checkForUpdate`.
#[tauri::command]
pub async fn mise_check_self_update(
    state: State<'_, MiseState>,
) -> Result<self_update::MiseSelfUpdateInfo, String> {
    self_update::check_for_update(state.process.as_ref()).await
}

/// Port of `MiseSelfUpdateService.selfUpdate` — detects the install source,
/// streams `mise-action-progress` events like `mise_run_action_script` and
/// returns the run result for the history entry.
#[tauri::command]
pub async fn mise_run_self_update(
    app: AppHandle,
    state: State<'_, MiseState>,
) -> Result<self_update::MiseSelfUpdateRunPayload, String> {
    let runner = self_update::LocalSystemCommandRunner::new();
    let upgrade =
        self_update::detect_upgrade_command_for_current_install(state.process.as_ref(), &runner)
            .await;

    let _ = app.emit(
        "mise-action-progress",
        self_update_progress_event(
            MiseActionProgressEventType::CommandStarted,
            &upgrade.display_command,
            None,
            None,
            None,
        ),
    );

    let app_for_output = app.clone();
    let command = upgrade.display_command.clone();
    let on_output: Arc<MiseOutputCallback> = Arc::new(move |chunk| {
        // Best-effort emission: a closed window must not fail the action.
        let _ = app_for_output.emit(
            "mise-action-progress",
            self_update_progress_event(
                MiseActionProgressEventType::Output,
                &command,
                Some(chunk.text.clone()),
                Some(chunk.source),
                None,
            ),
        );
    });

    let result =
        self_update::run_upgrade(state.process.as_ref(), &runner, &upgrade, Some(on_output)).await;

    let _ = app.emit(
        "mise-action-progress",
        self_update_progress_event(
            MiseActionProgressEventType::CommandFinished,
            &upgrade.display_command,
            None,
            None,
            Some(result.exit_code),
        ),
    );

    Ok(result.to_payload())
}

/// Port of `HistoryService.fetchHistory`.
#[tauri::command]
pub fn mise_fetch_history(state: State<'_, MiseState>) -> Vec<HistoryEntry> {
    state.history.fetch_history()
}

/// Port of `HistoryService.appendEntry`.
#[tauri::command]
pub fn mise_append_history_entry(state: State<'_, MiseState>, entry: HistoryEntry) {
    state.history.append_entry(&entry);
}

/// Port of `ScanDirectoryService.fetchDirectories`.
#[tauri::command]
pub fn mise_fetch_scan_directories(state: State<'_, MiseState>) -> Vec<ScanDirectoryRecord> {
    state.scan_directories.fetch_directories()
}

/// Port of `ScanDirectoryService.addDirectory`.
#[tauri::command]
pub fn mise_add_scan_directory(
    state: State<'_, MiseState>,
    path: String,
) -> Vec<ScanDirectoryRecord> {
    state.scan_directories.add_directory(&path)
}

/// Port of `ScanDirectoryService.removeDirectory`.
#[tauri::command]
pub fn mise_remove_scan_directory(
    state: State<'_, MiseState>,
    path: String,
) -> Vec<ScanDirectoryRecord> {
    state.scan_directories.remove_directory(&path)
}

/// Port of `ScanDirectoryService.setDirectoryEnabled`.
#[tauri::command]
pub fn mise_set_scan_directory_enabled(
    state: State<'_, MiseState>,
    path: String,
    enabled: bool,
) -> Vec<ScanDirectoryRecord> {
    state.scan_directories.set_directory_enabled(&path, enabled)
}

fn error_message(error: crate::process::MiseProcessError) -> String {
    error.to_string()
}

/// Port of the P0 `mise_version` smoke command (kept for the version chip).
#[tauri::command]
pub async fn mise_version(state: State<'_, MiseState>) -> Result<String, String> {
    let result = state
        .process
        .run(&crate::process::MiseCommandRequest::new(["--version"]))
        .await
        .map_err(error_message)?;
    Ok(result.stdout.trim().to_string())
}

/// Port of `MiseCliService.fetchTools` + hydration of every tool.
#[tauri::command]
pub async fn mise_fetch_tools(state: State<'_, MiseState>) -> Result<Vec<ToolRecord>, String> {
    let tools = state.service.fetch_tools().await.map_err(error_message)?;
    let mut hydrated = Vec::with_capacity(tools.len());
    for tool in tools {
        hydrated.push(state.service.hydrate_tool_remote_state(tool).await);
    }
    Ok(hydrated)
}

/// Port of `MiseCliService.hydrateToolRemoteState` for one tool record.
#[tauri::command]
pub async fn mise_hydrate_tool(
    state: State<'_, MiseState>,
    tool: ToolRecord,
) -> Result<ToolRecord, String> {
    Ok(state.service.hydrate_tool_remote_state(tool).await)
}

/// Port of `MiseCliService.fetchEnvironmentSignals`.
#[tauri::command]
pub async fn mise_environment_signals(
    state: State<'_, MiseState>,
) -> Result<Vec<EnvironmentSignal>, String> {
    Ok(state.service.fetch_environment_signals().await)
}

/// Port of `MiseCliService.fetchDashboardToolSummary`.
#[tauri::command]
pub async fn mise_dashboard_tool_summary(
    state: State<'_, MiseState>,
) -> Result<DashboardToolSummary, String> {
    Ok(state.service.fetch_dashboard_tool_summary().await)
}

/// Port of `MiseQueryService.fetchCurrentTools`.
#[tauri::command]
pub async fn mise_current_tools(
    state: State<'_, MiseState>,
) -> Result<Vec<MiseCurrentToolRef>, String> {
    state
        .query
        .fetch_current_tools()
        .await
        .map_err(error_message)
}

/// Port of `MiseQueryService.fetchOutdated`.
#[tauri::command]
pub async fn mise_outdated(state: State<'_, MiseState>) -> Result<BTreeMap<String, Value>, String> {
    state.query.fetch_outdated().await.map_err(error_message)
}

/// Port of `MiseQueryService.fetchSettings`.
#[tauri::command]
pub async fn mise_settings(state: State<'_, MiseState>) -> Result<Value, String> {
    state.query.fetch_settings().await.map_err(error_message)
}

/// Port of `MiseQueryService.fetchEnvironment`.
#[tauri::command]
pub async fn mise_environment(
    state: State<'_, MiseState>,
) -> Result<HashMap<String, String>, String> {
    state.query.fetch_environment().await.map_err(error_message)
}

/// Port of `MiseQueryService.fetchExecutable`.
#[tauri::command]
pub async fn mise_which(
    state: State<'_, MiseState>,
    subject: String,
) -> Result<MiseResolvedExecutableRef, String> {
    state
        .query
        .fetch_executable(&subject)
        .await
        .map_err(error_message)
}

/// Port of `MiseQueryService.fetchShellExecutable`.
#[tauri::command]
pub async fn mise_shell_which(
    state: State<'_, MiseState>,
    subject: String,
) -> Result<MiseResolvedExecutableRef, String> {
    state
        .query
        .fetch_shell_executable(&subject)
        .await
        .map_err(error_message)
}

/// Port of `MiseQueryService.fetchRemoteVersions`.
#[tauri::command]
pub async fn mise_ls_remote(
    state: State<'_, MiseState>,
    tool: String,
) -> Result<Vec<MiseRemoteToolVersionRef>, String> {
    state
        .query
        .fetch_remote_versions(&tool)
        .await
        .map_err(error_message)
}

/// Port of `MiseProcessService.inspectShellEnvironment`.
#[tauri::command]
pub async fn mise_shell_environment(
    state: State<'_, MiseState>,
) -> Result<ShellEnvironmentLoadResult, String> {
    Ok(state.process.inspect_shell_environment().await)
}

/// Port of `MiseProcessService.resolveExecutablePath`.
#[tauri::command]
pub async fn mise_executable_path(state: State<'_, MiseState>) -> Result<Value, String> {
    let path = state.process.resolve_executable_path().await;
    let configured = state.process.configured_executable_path();
    let install_command = state.process.recommended_install_command();
    Ok(json!({
        "resolvedPath": path,
        "configuredPath": configured,
        "recommendedInstallCommand": install_command,
    }))
}

/// Port of `MiseProcessService.inspectWindowsShimPath`.
#[tauri::command]
pub async fn mise_windows_shim_status(
    state: State<'_, MiseState>,
) -> Result<WindowsShimPathStatus, String> {
    Ok(state.process.inspect_windows_shim_path().await)
}

/// Port of `ConfigService.fetchWorkspace` — global + project config summary.
#[tauri::command]
pub fn mise_fetch_config_workspace(
    project_path: Option<String>,
    project_config_path: Option<String>,
    project_name: Option<String>,
    include_project_config: Option<bool>,
) -> ConfigWorkspaceData {
    MiseConfigService::new().fetch_workspace(
        project_path,
        project_config_path,
        project_name,
        include_project_config.unwrap_or(false),
    )
}

/// Port of `ConfigService.previewDocumentSave`.
#[tauri::command]
pub fn mise_preview_config_document_save(
    document: ConfigDocumentData,
    next_content: String,
) -> ConfigSavePreview {
    MiseConfigService::new().preview_document_save(&document, &next_content)
}

/// Port of `ConfigService.previewRuntimeSettingsSave`.
#[tauri::command]
pub fn mise_preview_runtime_settings_save(
    update: ConfigRuntimeSettingsUpdate,
) -> ConfigSavePreview {
    MiseConfigService::new().preview_runtime_settings_save(&update)
}

/// Port of `ConfigService.previewProxySettingsSave`.
#[tauri::command]
pub fn mise_preview_proxy_settings_save(update: ConfigProxySettingsUpdate) -> ConfigSavePreview {
    MiseConfigService::new().preview_proxy_settings_save(&update)
}

/// Port of `ConfigService.saveDocument` — the direct GUI write-back.
#[tauri::command]
pub fn mise_save_config_document(
    document: ConfigDocumentData,
    next_content: String,
) -> Result<(), String> {
    MiseConfigService::new()
        .save_document(&document, &next_content)
        .map_err(|error| error.to_string())
}

/// Port of `ConfigWatchService.watchPaths` — replaces the active watcher set
/// and emits `mise-config-changed` after the 320 ms debounce settles.
#[tauri::command]
pub fn mise_watch_config_paths(
    app: AppHandle,
    state: State<'_, MiseConfigWatchState>,
    paths: Vec<String>,
) -> Result<(), String> {
    state.replace(
        paths,
        std::sync::Arc::new(move || {
            let _ = app.emit(CONFIG_WATCH_EVENT, ());
        }),
    )
}
