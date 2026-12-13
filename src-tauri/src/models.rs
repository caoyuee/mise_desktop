//! Domain models ported from `lib/models/app_models.dart` and the query refs
//! from `lib/services/mise_query_service.dart`.
//!
//! All structs serialize with camelCase keys so the frontend TypeScript types
//! mirror this file one to one.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;

// ---------------------------------------------------------------------------
// Health level
// ---------------------------------------------------------------------------

/// Port of `enum HealthLevel`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum HealthLevel {
    Healthy,
    #[default]
    Info,
    Warning,
    Critical,
}

impl HealthLevel {
    /// Port of `HealthLevelPresentation.label`.
    #[allow(dead_code)] // P3: surfaced by the frontend health badges (Dart parity).
    pub fn label(self) -> &'static str {
        match self {
            HealthLevel::Healthy => "正常",
            HealthLevel::Info => "提示",
            HealthLevel::Warning => "注意",
            HealthLevel::Critical => "风险",
        }
    }
}

// ---------------------------------------------------------------------------
// History + scan directories (P2 persistence models)
// ---------------------------------------------------------------------------

/// Port of `enum HistoryStatus`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum HistoryStatus {
    #[default]
    Success,
    Failure,
    Canceled,
}

impl HistoryStatus {
    /// Port of `HistoryStatusPresentation.label`.
    #[allow(dead_code)] // P5: surfaced by the history list (Dart parity).
    pub fn label(self) -> &'static str {
        match self {
            HistoryStatus::Success => "成功",
            HistoryStatus::Failure => "失败",
            HistoryStatus::Canceled => "取消",
        }
    }
}

/// Dart-parity lenient decoding: `timestamp` accepts numbers (or null) and
/// stringifies them like Dart's `?.toString() ?? ''` in `_decodeEntry`.
fn lenient_string<'de, D>(deserializer: D) -> Result<String, D::Error>
where
    D: serde::Deserializer<'de>,
{
    use serde_json::Value;
    let value = Value::deserialize(deserializer)?;
    Ok(match value {
        Value::String(text) => text,
        Value::Number(number) => number.to_string(),
        Value::Null => String::new(),
        other => other.to_string(),
    })
}

/// Port of `class HistoryEntry`. Decodes with Dart-parity defaults: missing
/// fields fall back to `''` / `--:--` / info / success exactly like
/// `history_service.dart::_decodeEntry`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct HistoryEntry {
    #[serde(default)]
    command: String,
    #[serde(default, deserialize_with = "lenient_string")]
    timestamp: String,
    #[serde(default)]
    detail: String,
    level: HealthLevel,
    status: HistoryStatus,
    exit_code: Option<i32>,
    duration_ms: Option<i64>,
    stdout: Option<String>,
    stderr: Option<String>,
    stdout_snippet: Option<String>,
    stderr_snippet: Option<String>,
}

impl HistoryEntry {
    #[allow(dead_code)] // builder kept for Dart parity; consumed by P5 command logging and tests
    pub fn new(
        command: impl Into<String>,
        timestamp: impl Into<String>,
        detail: impl Into<String>,
        level: HealthLevel,
    ) -> Self {
        Self {
            command: command.into(),
            timestamp: timestamp.into(),
            detail: detail.into(),
            level,
            status: HistoryStatus::Success,
            exit_code: None,
            duration_ms: None,
            stdout: None,
            stderr: None,
            stdout_snippet: None,
            stderr_snippet: None,
        }
    }

    #[allow(dead_code)] // builder kept for Dart parity; consumed by P5 command logging and tests
    pub fn with_status(mut self, status: HistoryStatus) -> Self {
        self.status = status;
        self
    }

    #[allow(dead_code)] // builder kept for Dart parity; consumed by P5 command logging and tests
    pub fn with_exit_code(mut self, exit_code: Option<i32>) -> Self {
        self.exit_code = exit_code;
        self
    }

    #[allow(dead_code)] // builder/getter kept for Dart parity; consumed by P5 + tests
    pub fn with_duration_ms(mut self, duration_ms: Option<i64>) -> Self {
        self.duration_ms = duration_ms;
        self
    }

    #[allow(dead_code)] // builder/getter kept for Dart parity; consumed by P5 + tests
    pub fn with_output(
        mut self,
        stdout: Option<String>,
        stderr: Option<String>,
        stdout_snippet: Option<String>,
        stderr_snippet: Option<String>,
    ) -> Self {
        self.stdout = stdout;
        self.stderr = stderr;
        self.stdout_snippet = stdout_snippet;
        self.stderr_snippet = stderr_snippet;
        self
    }

    #[allow(dead_code)] // builder/getter kept for Dart parity; consumed by P5 + tests
    pub fn command(&self) -> &str {
        &self.command
    }

    #[allow(dead_code)] // getter kept for Dart parity; consumed by P5 + tests
    pub fn timestamp(&self) -> &str {
        &self.timestamp
    }

    #[allow(dead_code)] // getter kept for Dart parity; consumed by P5 + tests
    pub fn detail(&self) -> &str {
        &self.detail
    }

    #[allow(dead_code)] // getter kept for Dart parity; consumed by P5 + tests
    pub fn level(&self) -> HealthLevel {
        self.level
    }

    #[allow(dead_code)] // getter kept for Dart parity; consumed by P5 + tests
    pub fn status(&self) -> HistoryStatus {
        self.status
    }

    #[allow(dead_code)] // getter kept for Dart parity; consumed by P5 + tests
    pub fn exit_code(&self) -> Option<i32> {
        self.exit_code
    }

    #[allow(dead_code)] // getter kept for Dart parity; consumed by P5 + tests
    pub fn duration_ms(&self) -> Option<i64> {
        self.duration_ms
    }

    #[allow(dead_code)] // getter kept for Dart parity; consumed by P5 + tests
    pub fn stdout(&self) -> Option<&str> {
        self.stdout.as_deref()
    }

    #[allow(dead_code)] // getter kept for Dart parity; consumed by P5 + tests
    pub fn stderr(&self) -> Option<&str> {
        self.stderr.as_deref()
    }

    #[allow(dead_code)] // getter kept for Dart parity; consumed by P5 + tests
    pub fn stdout_snippet(&self) -> Option<&str> {
        self.stdout_snippet.as_deref()
    }

    #[allow(dead_code)] // getter kept for Dart parity; consumed by P5 + tests
    pub fn stderr_snippet(&self) -> Option<&str> {
        self.stderr_snippet.as_deref()
    }

    /// Port of `HistoryEntry.isFailure`.
    #[allow(dead_code)] // getter kept for Dart parity; consumed by P5 + tests
    pub fn is_failure(&self) -> bool {
        self.status == HistoryStatus::Failure || self.exit_code.is_some_and(|code| code != 0)
    }
}

/// Port of `class ScanDirectoryRecord`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct ScanDirectoryRecord {
    pub(crate) path: String,
    pub(crate) enabled: bool,
}

impl ScanDirectoryRecord {
    pub fn new(path: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            enabled: true,
        }
    }

    pub fn path(&self) -> &str {
        &self.path
    }

    pub fn enabled(&self) -> bool {
        self.enabled
    }

    pub(crate) fn with_enabled(&self, enabled: bool) -> Self {
        Self {
            path: self.path.clone(),
            enabled,
        }
    }
}

// ---------------------------------------------------------------------------
// Shared value objects
// ---------------------------------------------------------------------------

/// Port of `class EnvironmentSignal`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EnvironmentSignal {
    pub title: String,
    pub value: String,
    pub detail: String,
    pub level: HealthLevel,
}

/// Port of `class InlineNotice`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InlineNotice {
    pub title: String,
    pub message: String,
    pub level: HealthLevel,
    pub command_preview: Option<String>,
}

/// Port of `enum ToolRemoteState`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ToolRemoteState {
    #[default]
    Pending,
    Ready,
    Unavailable,
}

/// Port of `class ToolVersionRecord`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolVersionRecord {
    pub version: String,
    pub channel: String,
    pub note: String,
    pub command_preview: String,
    pub level: HealthLevel,
    #[serde(default)]
    pub is_installed: bool,
    #[serde(default)]
    pub is_active: bool,
    #[serde(default)]
    pub is_recommended: bool,
    #[serde(default)]
    pub is_alias: bool,
}

/// Port of `class ToolProjectImpact`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolProjectImpact {
    pub project_name: String,
    pub path: String,
    pub requested_version: String,
    pub resolved_version: String,
    pub reason: String,
    pub level: HealthLevel,
}

/// Port of `class ToolCommandAction`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolCommandAction {
    pub label: String,
    pub summary: String,
    pub command: String,
    pub level: HealthLevel,
}

/// Port of `class ToolRecord`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolRecord {
    pub id: String,
    pub name: String,
    pub category: String,
    pub description: String,
    pub active_version: String,
    pub requested_version: String,
    pub source: String,
    pub strategy: String,
    pub latest_stable_version: String,
    pub latest_preview_version: String,
    pub installed_versions: Vec<ToolVersionRecord>,
    pub remote_versions: Vec<ToolVersionRecord>,
    pub project_impacts: Vec<ToolProjectImpact>,
    pub quick_actions: Vec<ToolCommandAction>,
    pub command_preview: String,
    pub level: HealthLevel,
    #[serde(default)]
    pub notices: Vec<InlineNotice>,
    #[serde(default)]
    pub update_version: Option<String>,
    #[serde(default)]
    pub remote_state: ToolRemoteState,
}

impl ToolRecord {
    /// Port of `ToolRecord.copyWith` restricted to the fields the hydration
    /// step may change; everything else is carried over verbatim.
    #[allow(clippy::too_many_arguments)]
    pub fn with_remote_state(
        mut self,
        latest_stable_version: String,
        latest_preview_version: String,
        remote_versions: Vec<ToolVersionRecord>,
        quick_actions: Vec<ToolCommandAction>,
        command_preview: String,
        level: HealthLevel,
        notices: Vec<InlineNotice>,
        update_version: Option<String>,
        remote_state: ToolRemoteState,
    ) -> Self {
        self.latest_stable_version = latest_stable_version;
        self.latest_preview_version = latest_preview_version;
        self.remote_versions = remote_versions;
        self.quick_actions = quick_actions;
        self.command_preview = command_preview;
        self.level = level;
        self.notices = notices;
        self.update_version = update_version;
        self.remote_state = remote_state;
        self
    }
}

/// Port of `class DashboardToolSummary`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DashboardToolSummary {
    pub active_tool_count: u32,
    pub installed_tool_count: u32,
    pub command_preview: String,
}

// ---------------------------------------------------------------------------
// Query service refs (mise --json payloads)
// ---------------------------------------------------------------------------

/// Port of `class MiseSourceRef`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MiseSourceRef {
    #[serde(rename = "type")]
    pub source_type: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
}

/// Port of `class MiseInstalledToolVersionRef`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct MiseInstalledToolVersionRef {
    pub tool: String,
    pub version: String,
    #[serde(default)]
    pub installed: bool,
    #[serde(default)]
    pub active: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requested_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub install_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<MiseSourceRef>,
}

/// Port of `class MiseRemoteToolVersionRef`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MiseRemoteToolVersionRef {
    pub tool: String,
    pub version: String,
    #[serde(default)]
    pub rolling: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_at: Option<String>,
}

/// Port of `class MiseCurrentToolRef`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MiseCurrentToolRef {
    pub tool: String,
    pub version: String,
    pub raw_line: String,
}

/// Port of `class MiseResolvedExecutableRef`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MiseResolvedExecutableRef {
    pub subject: String,
    pub command: String,
    pub exit_code: i32,
    pub stdout: String,
    pub stderr: String,
}

impl MiseResolvedExecutableRef {
    /// Port of `MiseResolvedExecutableRef.resolvedPath`.
    pub fn resolved_path(&self) -> Option<String> {
        let lines: Vec<&str> = self
            .stdout
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .collect();
        if lines.is_empty() {
            return None;
        }

        for line in lines.iter().rev() {
            if looks_like_executable_path(line) {
                return Some((*line).to_string());
            }
        }

        lines.last().map(|line| (*line).to_string())
    }

    /// Port of `MiseResolvedExecutableRef.isResolved`.
    #[allow(dead_code)] // P2: consulted by the tool action layer.
    pub fn is_resolved(&self) -> bool {
        self.exit_code == 0 && self.resolved_path().is_some()
    }
}

fn looks_like_executable_path(value: &str) -> bool {
    if value.starts_with('/') || value.starts_with("\\\\") {
        return true;
    }
    // Port of RegExp(r'^[A-Za-z]:[\\/]')
    let bytes = value.as_bytes();
    bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'/' || bytes[2] == b'\\')
}

// ---------------------------------------------------------------------------
// Shell environment inspection
// ---------------------------------------------------------------------------

/// Port of `enum ShellEnvironmentSource`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ShellEnvironmentSource {
    Shell,
    #[default]
    DesktopFallback,
    Unsupported,
}

/// Port of `class ShellEnvironmentLoadResult`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ShellEnvironmentLoadResult {
    pub source: ShellEnvironmentSource,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub environment: Option<HashMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

impl ShellEnvironmentLoadResult {
    pub fn fallback(detail: &str) -> Self {
        Self {
            source: ShellEnvironmentSource::DesktopFallback,
            environment: None,
            detail: Some(detail.to_string()),
        }
    }

    /// Successful capture from a login shell.
    pub fn from_login_shell(environment: HashMap<String, String>) -> Self {
        Self {
            source: ShellEnvironmentSource::Shell,
            environment: Some(environment),
            detail: None,
        }
    }

    /// Port of the Windows `unsupported` result.
    #[allow(dead_code)] // P2: used on platforms without login-shell probing (Dart parity).
    pub fn unsupported() -> Self {
        Self {
            source: ShellEnvironmentSource::Unsupported,
            environment: None,
            detail: None,
        }
    }

    /// The captured environment, or an empty map for fallback results.
    pub fn environment(&self) -> HashMap<String, String> {
        self.environment.clone().unwrap_or_default()
    }

    /// Port of `ShellEnvironmentLoadResult.isFromShell`.
    pub fn is_from_shell(&self) -> bool {
        self.source == ShellEnvironmentSource::Shell
    }
}

/// Port of `enum WindowsShimPathSource`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WindowsShimPathSource {
    Present,
    Missing,
    Unsupported,
}

/// Port of `class WindowsShimPathStatus`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WindowsShimPathStatus {
    pub source: WindowsShimPathSource,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shim_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command_preview: Option<String>,
}

impl WindowsShimPathStatus {
    #[allow(dead_code)] // P2: used on platforms without shim probing (Dart parity).
    pub fn unsupported() -> Self {
        Self {
            source: WindowsShimPathSource::Unsupported,
            shim_path: None,
            detail: None,
            command_preview: None,
        }
    }

    pub fn present(shim_path: impl Into<String>) -> Self {
        Self {
            source: WindowsShimPathSource::Present,
            shim_path: Some(shim_path.into()),
            detail: None,
            command_preview: None,
        }
    }

    pub fn missing(
        shim_path: Option<String>,
        detail: impl Into<String>,
        command_preview: Option<String>,
    ) -> Self {
        Self {
            source: WindowsShimPathSource::Missing,
            shim_path,
            detail: Some(detail.into()),
            command_preview,
        }
    }

    /// Port of `WindowsShimPathStatus.isMissing`.
    pub fn is_missing(&self) -> bool {
        self.source == WindowsShimPathSource::Missing
    }
}

/// Port of `class MiseFailureDiagnosis`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MiseFailureDiagnosis {
    pub summary: String,
    pub detail: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Port of `extracts resolved executable path from noisy shell output`.
    #[test]
    fn extracts_resolved_executable_path_from_noisy_shell_output() {
        let resolved = MiseResolvedExecutableRef {
            subject: "node".to_string(),
            command: "command -v node".to_string(),
            exit_code: 0,
            stdout: "Last login: Thu May  7 09:00:00 on ttys000\n\
                     /Users/demo/.local/share/mise/shims/node\n"
                .to_string(),
            stderr: String::new(),
        };

        assert_eq!(
            resolved.resolved_path(),
            Some("/Users/demo/.local/share/mise/shims/node".to_string())
        );
    }
}

// ---------------------------------------------------------------------------
// Config workspace (P3 — port of the config classes in app_models.dart)
// ---------------------------------------------------------------------------

/// Port of `enum ConfigRuntimeSettingType`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum ConfigRuntimeSettingType {
    #[default]
    String,
    Integer,
    Boolean,
}

/// Port of `class ConfigItem`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfigItem {
    pub label: String,
    pub value: String,
    pub detail: String,
    pub level: HealthLevel,
    pub is_editable: bool,
}

impl ConfigItem {
    pub fn new(
        label: impl Into<String>,
        value: impl Into<String>,
        detail: impl Into<String>,
        level: HealthLevel,
        is_editable: bool,
    ) -> Self {
        Self {
            label: label.into(),
            value: value.into(),
            detail: detail.into(),
            level,
            is_editable,
        }
    }
}

/// Port of `class ConfigSectionData`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfigSectionData {
    pub title: String,
    pub description: String,
    pub raw_snippet: String,
    pub items: Vec<ConfigItem>,
}

/// Port of `class ConfigDocumentData`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfigDocumentData {
    pub id: String,
    pub title: String,
    pub path: String,
    pub content: String,
    pub description: String,
    pub command_preview: String,
    pub exists: bool,
}

impl ConfigDocumentData {
    /// Port of the `fileName` getter.
    #[allow(dead_code)] // getter kept for Dart parity; consumed by P5
    pub fn file_name(&self) -> String {
        file_name_for_path(&self.path)
    }
}

/// Port of `class ConfigRuntimeSetting`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfigRuntimeSetting {
    pub key: String,
    pub label: String,
    pub value: String,
    pub default_value: String,
    pub detail: String,
    // `type` is a Rust keyword; the JSON key stays `type` for Dart parity.
    #[serde(rename = "type")]
    pub setting_type: ConfigRuntimeSettingType,
    pub is_set: bool,
}

/// Port of `class ConfigRuntimeSettingsData`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfigRuntimeSettingsData {
    pub document: ConfigDocumentData,
    pub settings: Vec<ConfigRuntimeSetting>,
}

/// Port of `class ConfigRuntimeSettingsUpdate`.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfigRuntimeSettingsUpdate {
    pub document: ConfigDocumentData,
    pub values: HashMap<String, Option<String>>,
}

/// Port of `class ConfigProxySetting`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfigProxySetting {
    pub key: String,
    pub label: String,
    pub value: String,
    pub placeholder: String,
    pub detail: String,
    pub is_set: bool,
    #[serde(default = "default_true")]
    pub requires_uri: bool,
}

impl ConfigProxySetting {
    pub fn new(
        key: impl Into<String>,
        label: impl Into<String>,
        value: impl Into<String>,
        placeholder: impl Into<String>,
        detail: impl Into<String>,
        requires_uri: bool,
        is_set: bool,
    ) -> Self {
        Self {
            key: key.into(),
            label: label.into(),
            value: value.into(),
            placeholder: placeholder.into(),
            detail: detail.into(),
            requires_uri,
            is_set,
        }
    }
}

/// Port of `class ConfigProxySettingsData`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfigProxySettingsData {
    pub document: ConfigDocumentData,
    pub settings: Vec<ConfigProxySetting>,
}

impl ConfigProxySettingsData {
    /// Port of the `hasProxy` getter.
    #[allow(dead_code)] // getter kept for Dart parity; consumed by P5 UI.
    pub fn has_proxy(&self) -> bool {
        self.settings
            .iter()
            .any(|setting| setting.is_set && !setting.value.trim().is_empty())
    }
}

/// Port of `class ConfigProxySettingsUpdate`.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfigProxySettingsUpdate {
    pub document: ConfigDocumentData,
    pub values: HashMap<String, Option<String>>,
}

/// Port of `class ConfigSavePreview`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfigSavePreview {
    pub document: ConfigDocumentData,
    pub next_content: String,
    pub diff_preview: String,
    pub command_preview: String,
    pub has_changes: bool,
    pub creates_file: bool,
}

/// Port of `class ConfigWorkspaceData`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfigWorkspaceData {
    pub sections: Vec<ConfigSectionData>,
    pub documents: Vec<ConfigDocumentData>,
    pub runtime_settings: Option<ConfigRuntimeSettingsData>,
    pub proxy_settings: Option<ConfigProxySettingsData>,
}

fn default_true() -> bool {
    true
}

/// Port of `ConfigDocumentData.fileName`'s helper: last path segment with
/// backslashes normalized to forward slashes (Dart `split('/').last`).
pub(crate) fn file_name_for_path(path: &str) -> String {
    path.replace('\\', "/")
        .rsplit('/')
        .next()
        .unwrap_or(path)
        .to_string()
}

// ---------------------------------------------------------------------------
// Project scan (P4 — port of the project classes in app_models.dart)
// ---------------------------------------------------------------------------

/// Port of `class ProjectToolBinding`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectToolBinding {
    pub name: String,
    pub project_version: String,
    pub global_version: String,
    pub source: String,
    #[serde(default)]
    pub declared_in_project: bool,
    #[serde(default)]
    pub declared_in_global: bool,
}

impl ProjectToolBinding {
    /// Port of `overridesGlobal`.
    pub fn overrides_global(&self) -> bool {
        self.declared_in_project
            && self.declared_in_global
            && self.project_version != self.global_version
    }
}

/// Port of `class ProjectRecord`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectRecord {
    pub name: String,
    pub path: String,
    pub scan_root_path: String,
    pub config_path: String,
    #[serde(default)]
    pub config_paths: Vec<String>,
    pub environment: String,
    pub last_scan: String,
    pub command_preview: String,
    pub bindings: Vec<ProjectToolBinding>,
    pub level: HealthLevel,
    pub notes: String,
}

impl ProjectRecord {
    /// Port of `declaredToolCount`.
    #[allow(dead_code)] // getter kept for Dart parity; consumed by P5
    pub fn declared_tool_count(&self) -> usize {
        self.bindings
            .iter()
            .filter(|binding| binding.declared_in_project)
            .count()
    }

    /// Port of `overrideCount`.
    pub fn override_count(&self) -> usize {
        self.bindings
            .iter()
            .filter(|binding| binding.overrides_global())
            .count()
    }

    /// Port of `projectOnlyToolCount`.
    #[allow(dead_code)] // getter kept for Dart parity; consumed by P5
    pub fn project_only_tool_count(&self) -> usize {
        self.bindings
            .iter()
            .filter(|binding| binding.declared_in_project && !binding.declared_in_global)
            .count()
    }

    /// Port of `hasOverrideRisk`.
    #[allow(dead_code)] // getter kept for Dart parity; consumed by P5
    pub fn has_override_risk(&self) -> bool {
        self.bindings
            .iter()
            .any(|binding| binding.overrides_global())
    }
}
