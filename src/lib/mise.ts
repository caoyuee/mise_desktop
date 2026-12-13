/**
 * Typed invoke layer over the Tauri commands (src-tauri/src/commands/mise.rs).
 * Serde emits camelCase JSON, so these interfaces mirror the Rust structs.
 */
import { invoke } from "@tauri-apps/api/core";

// ---------------------------------------------------------------------------
// Shared enums
// ---------------------------------------------------------------------------

export type HealthLevel = "healthy" | "info" | "warning" | "critical";
export type HistoryStatus = "success" | "failure" | "canceled";
export type ToolRemoteState = "pending" | "ready" | "unavailable";
export type ConfigRuntimeSettingType = "string" | "integer" | "boolean";
export type ShellEnvironmentSource = "shell" | "desktopFallback" | "unsupported";
export type WindowsShimPathSource = "present" | "missing" | "unsupported";

// ---------------------------------------------------------------------------
// Tools + dashboard
// ---------------------------------------------------------------------------

export interface InlineNotice {
  title: string;
  message: string;
  level: HealthLevel;
  commandPreview: string | null;
}

export interface ToolVersionRecord {
  version: string;
  channel: string;
  note: string;
  commandPreview: string;
  level: HealthLevel;
  isInstalled: boolean;
  isActive: boolean;
  isRecommended: boolean;
  isAlias: boolean;
}

export interface ToolProjectImpact {
  projectName: string;
  path: string;
  requestedVersion: string;
  resolvedVersion: string;
  reason: string;
  level: HealthLevel;
}

export interface ToolCommandAction {
  label: string;
  summary: string;
  command: string;
  level: HealthLevel;
}

export interface ToolRecord {
  id: string;
  name: string;
  category: string;
  description: string;
  activeVersion: string;
  requestedVersion: string;
  source: string;
  strategy: string;
  latestStableVersion: string;
  latestPreviewVersion: string;
  installedVersions: ToolVersionRecord[];
  remoteVersions: ToolVersionRecord[];
  projectImpacts: ToolProjectImpact[];
  quickActions: ToolCommandAction[];
  commandPreview: string;
  level: HealthLevel;
  notices: InlineNotice[];
  updateVersion: string | null;
  remoteState: ToolRemoteState;
}

export interface DashboardToolSummary {
  activeToolCount: number;
  installedToolCount: number;
  commandPreview: string;
}

export interface EnvironmentSignal {
  title: string;
  value: string;
  detail: string;
  level: HealthLevel;
}

// ---------------------------------------------------------------------------
// Query refs
// ---------------------------------------------------------------------------

export interface MiseSourceRef {
  type: string;
  path?: string | null;
}

export interface MiseInstalledToolVersionRef {
  tool: string;
  version: string;
  installed: boolean;
  active: boolean;
  requestedVersion?: string | null;
  installPath?: string | null;
  source?: MiseSourceRef | null;
}

export interface MiseRemoteToolVersionRef {
  tool: string;
  version: string;
  rolling: boolean;
  createdAt?: string | null;
}

export interface MiseCurrentToolRef {
  tool: string;
  version: string;
  rawLine: string;
}

export interface MiseResolvedExecutableRef {
  subject: string;
  command: string;
  exitCode: number;
  stdout: string;
  stderr: string;
}

export interface ShellEnvironmentLoadResult {
  source: ShellEnvironmentSource;
  environment: Record<string, string> | null;
  detail: string | null;
}

export interface WindowsShimPathStatus {
  source: WindowsShimPathSource;
  shimPath: string | null;
  detail: string | null;
  commandPreview: string | null;
}

// ---------------------------------------------------------------------------
// History + scan directories + projects
// ---------------------------------------------------------------------------

export interface HistoryEntry {
  command: string;
  timestamp: string;
  detail: string;
  level: HealthLevel;
  status: HistoryStatus;
  exitCode: number | null;
  durationMs: number | null;
  stdout: string | null;
  stderr: string | null;
  stdoutSnippet: string | null;
  stderrSnippet: string | null;
}

export interface ScanDirectoryRecord {
  path: string;
  enabled: boolean;
}

export interface ProjectToolBinding {
  name: string;
  projectVersion: string;
  globalVersion: string;
  source: string;
  declaredInProject: boolean;
  declaredInGlobal: boolean;
}

export interface ProjectRecord {
  name: string;
  path: string;
  scanRootPath: string;
  configPath: string;
  configPaths: string[];
  environment: string;
  lastScan: string;
  commandPreview: string;
  bindings: ProjectToolBinding[];
  level: HealthLevel;
  notes: string;
}

// ---------------------------------------------------------------------------
// Actions
// ---------------------------------------------------------------------------

export type MiseActionProgressEventType =
  "commandStarted" | "output" | "commandFinished" | "lockfileCleanup";

export interface MiseActionProgressEvent {
  type: MiseActionProgressEventType;
  command: string;
  commandIndex: number;
  totalCommands: number;
  output: string | null;
  outputSource: "stdout" | "stderr" | null;
  exitCode: number | null;
  lockfileCleanupReport?: MiseLockfileCleanupReport | null;
}

export interface MiseLockfileCleanupReport {
  removedPaths: string[];
  failedPaths: string[];
  detectedPaths: string[];
}

export interface ExecutedMiseCommandPayload {
  command: string;
  stdout: string;
  stderr: string;
  exitCode: number;
  durationMs: number;
}

export interface MiseActionResultPayload {
  script: string;
  commands: ExecutedMiseCommandPayload[];
  lockfileCleanupReport: MiseLockfileCleanupReport;
  isSuccess: boolean;
  exitCode: number;
  durationMs: number;
  stdout: string;
  stderr: string;
  stdoutSnippet: string | null;
  stderrSnippet: string | null;
}

// ---------------------------------------------------------------------------
// Self-update
// ---------------------------------------------------------------------------

export interface MiseSelfUpdateInfo {
  currentVersion: string;
  latestVersion: string;
  tagName: string;
  releaseUrl: string;
  hasUpdate: boolean;
  installSource: string;
  upgradeCommand: string;
  executable: string;
  arguments: string[];
  workingDirectory: string | null;
  usesPackageManager: boolean;
  useMiseProcessService: boolean;
}

export interface MiseSelfUpdateRunPayload {
  command: string;
  stdout: string;
  stderr: string;
  exitCode: number;
  durationMs: number;
  isSuccess: boolean;
  stdoutSnippet: string | null;
  stderrSnippet: string | null;
}

// ---------------------------------------------------------------------------
// Config
// ---------------------------------------------------------------------------

export interface ConfigItem {
  label: string;
  value: string;
  detail: string;
  level: HealthLevel;
  isEditable: boolean;
}

export interface ConfigSectionData {
  title: string;
  description: string;
  rawSnippet: string;
  items: ConfigItem[];
}

export interface ConfigDocumentData {
  id: string;
  title: string;
  path: string;
  content: string;
  description: string;
  commandPreview: string;
  exists: boolean;
}

export interface ConfigRuntimeSetting {
  key: string;
  label: string;
  value: string;
  defaultValue: string;
  detail: string;
  type: ConfigRuntimeSettingType;
  isSet: boolean;
}

export interface ConfigRuntimeSettingsData {
  document: ConfigDocumentData;
  settings: ConfigRuntimeSetting[];
}

export interface ConfigProxySetting {
  key: string;
  label: string;
  value: string;
  placeholder: string;
  detail: string;
  isSet: boolean;
  requiresUri: boolean;
}

export interface ConfigProxySettingsData {
  document: ConfigDocumentData;
  settings: ConfigProxySetting[];
}

export interface ConfigSavePreview {
  document: ConfigDocumentData;
  nextContent: string;
  diffPreview: string;
  commandPreview: string;
  hasChanges: boolean;
  createsFile: boolean;
}

export interface ConfigWorkspaceData {
  sections: ConfigSectionData[];
  documents: ConfigDocumentData[];
  runtimeSettings: ConfigRuntimeSettingsData | null;
  proxySettings: ConfigProxySettingsData | null;
}

// ---------------------------------------------------------------------------
// Commands
// ---------------------------------------------------------------------------

export const miseApi = {
  version: () => invoke<string>("mise_version"),

  fetchTools: () => invoke<ToolRecord[]>("mise_fetch_tools"),
  hydrateTool: (tool: ToolRecord) => invoke<ToolRecord>("mise_hydrate_tool", { tool }),
  environmentSignals: () => invoke<EnvironmentSignal[]>("mise_environment_signals"),
  dashboardToolSummary: () => invoke<DashboardToolSummary>("mise_dashboard_tool_summary"),
  currentTools: () => invoke<MiseCurrentToolRef[]>("mise_current_tools"),
  outdated: () => invoke<Record<string, unknown>>("mise_outdated"),
  settings: () => invoke<Record<string, unknown>>("mise_settings"),
  /** Resolved global config path (MISE_CONFIG_DIR / XDG_CONFIG_HOME aware). */
  globalConfigPath: () => invoke<string>("mise_global_config_path"),
  environment: () => invoke<Record<string, string>>("mise_environment"),
  which: (subject: string) => invoke<MiseResolvedExecutableRef>("mise_which", { subject }),
  shellWhich: (subject: string) =>
    invoke<MiseResolvedExecutableRef>("mise_shell_which", { subject }),
  lsRemote: (tool: string) => invoke<MiseRemoteToolVersionRef[]>("mise_ls_remote", { tool }),
  shellEnvironment: () => invoke<ShellEnvironmentLoadResult>("mise_shell_environment"),
  executablePath: () =>
    invoke<{
      resolvedPath: string;
      configuredPath: string | null;
      recommendedInstallCommand: string;
    }>("mise_executable_path"),
  windowsShimStatus: () => invoke<WindowsShimPathStatus>("mise_windows_shim_status"),

  fetchProjects: (directories: ScanDirectoryRecord[]) =>
    invoke<ProjectRecord[]>("mise_fetch_projects", { directories }),

  runActionScript: (script: string, workingDirectory?: string | null) =>
    invoke<MiseActionResultPayload>("mise_run_action_script", {
      script,
      workingDirectory: workingDirectory ?? null,
    }),

  checkSelfUpdate: () => invoke<MiseSelfUpdateInfo>("mise_check_self_update"),
  runSelfUpdate: () => invoke<MiseSelfUpdateRunPayload>("mise_run_self_update"),

  fetchHistory: () => invoke<HistoryEntry[]>("mise_fetch_history"),
  appendHistoryEntry: (entry: HistoryEntry) => invoke<void>("mise_append_history_entry", { entry }),

  fetchScanDirectories: () => invoke<ScanDirectoryRecord[]>("mise_fetch_scan_directories"),
  addScanDirectory: (path: string) =>
    invoke<ScanDirectoryRecord[]>("mise_add_scan_directory", { path }),
  removeScanDirectory: (path: string) =>
    invoke<ScanDirectoryRecord[]>("mise_remove_scan_directory", { path }),
  setScanDirectoryEnabled: (path: string, enabled: boolean) =>
    invoke<ScanDirectoryRecord[]>("mise_set_scan_directory_enabled", {
      path,
      enabled,
    }),

  fetchConfigWorkspace: (
    projectPath?: string | null,
    projectConfigPath?: string | null,
    projectName?: string | null,
    includeProjectConfig?: boolean,
  ) =>
    invoke<ConfigWorkspaceData>("mise_fetch_config_workspace", {
      projectPath: projectPath ?? null,
      projectConfigPath: projectConfigPath ?? null,
      projectName: projectName ?? null,
      includeProjectConfig: includeProjectConfig ?? false,
    }),
  previewConfigDocumentSave: (document: ConfigDocumentData, nextContent: string) =>
    invoke<ConfigSavePreview>("mise_preview_config_document_save", {
      document,
      nextContent,
    }),
  previewRuntimeSettingsSave: (
    document: ConfigDocumentData,
    values: Record<string, string | null>,
  ) =>
    invoke<ConfigSavePreview>("mise_preview_runtime_settings_save", {
      document,
      values,
    }),
  previewProxySettingsSave: (document: ConfigDocumentData, values: Record<string, string | null>) =>
    invoke<ConfigSavePreview>("mise_preview_proxy_settings_save", {
      document,
      values,
    }),
  saveConfigDocument: (document: ConfigDocumentData, nextContent: string) =>
    invoke<void>("mise_save_config_document", { document, nextContent }),
  watchConfigPaths: (paths: string[]) => invoke<void>("mise_watch_config_paths", { paths }),
};
