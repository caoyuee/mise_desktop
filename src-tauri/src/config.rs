//! (`LiveConfigService`).
//!
//! Reads the global `~/.config/mise/config.toml` plus the per-project
//! `mise.toml`, extracts section summaries, and builds the runtime-settings /
//! proxy-settings cards. Saves go through a preview that renders a diff of
//! the normalized TOML content before the GUI writes the file back.

use crate::models::{
    ConfigDocumentData, ConfigItem, ConfigProxySetting, ConfigProxySettingsData,
    ConfigProxySettingsUpdate, ConfigRuntimeSetting, ConfigRuntimeSettingType,
    ConfigRuntimeSettingsData, ConfigRuntimeSettingsUpdate, ConfigSavePreview, ConfigSectionData,
    ConfigWorkspaceData, HealthLevel,
};
use std::collections::HashMap;
use std::path::Path;

#[derive(Debug, Clone, Copy)]
struct RuntimeSettingDefinition {
    key: &'static str,
    label: &'static str,
    default_value: &'static str,
    detail: &'static str,
    setting_type: ConfigRuntimeSettingType,
}

const RUNTIME_SETTING_DEFINITIONS: &[RuntimeSettingDefinition] = &[
    RuntimeSettingDefinition {
        key: "http_timeout",
        label: "HTTP 超时",
        default_value: "30s",
        detail: "所有 HTTP 请求的超时时间。",
        setting_type: ConfigRuntimeSettingType::String,
    },
    RuntimeSettingDefinition {
        key: "fetch_remote_versions_timeout",
        label: "远端版本超时",
        default_value: "20s",
        detail: "获取远端工具版本列表时的超时时间。",
        setting_type: ConfigRuntimeSettingType::String,
    },
    RuntimeSettingDefinition {
        key: "http_retries",
        label: "HTTP 重试",
        default_value: "3",
        detail: "网络临时失败时的重试次数，0 表示不重试。",
        setting_type: ConfigRuntimeSettingType::Integer,
    },
    RuntimeSettingDefinition {
        key: "offline",
        label: "离线模式",
        default_value: "false",
        detail: "开启后 mise 不会主动发起 HTTP 请求。",
        setting_type: ConfigRuntimeSettingType::Boolean,
    },
    RuntimeSettingDefinition {
        key: "terminal_progress",
        label: "终端进度",
        default_value: "true",
        detail: "控制 mise 是否输出终端进度指示。",
        setting_type: ConfigRuntimeSettingType::Boolean,
    },
];

#[derive(Debug, Clone)]
struct ProxySettingDefinition {
    key: &'static str,
    aliases: &'static [&'static str],
    label: &'static str,
    placeholder: &'static str,
    detail: &'static str,
    requires_uri: bool,
}

const PROXY_SETTING_DEFINITIONS: &[ProxySettingDefinition] = &[
    ProxySettingDefinition {
        key: "http_proxy",
        aliases: &["http_proxy", "HTTP_PROXY"],
        label: "HTTP 代理",
        placeholder: "http://127.0.0.1:7890",
        detail: "用于 HTTP 下载请求，会同步写入 http_proxy 和 HTTP_PROXY。",
        requires_uri: true,
    },
    ProxySettingDefinition {
        key: "https_proxy",
        aliases: &["https_proxy", "HTTPS_PROXY"],
        label: "HTTPS 代理",
        placeholder: "http://127.0.0.1:7890",
        detail: "用于 HTTPS 下载请求，会同步写入 https_proxy 和 HTTPS_PROXY。",
        requires_uri: true,
    },
    ProxySettingDefinition {
        key: "all_proxy",
        aliases: &["all_proxy", "ALL_PROXY"],
        label: "通用代理",
        placeholder: "socks5://127.0.0.1:7890",
        detail: "用于支持 ALL_PROXY 的下载器或工具链。",
        requires_uri: true,
    },
    ProxySettingDefinition {
        key: "no_proxy",
        aliases: &["no_proxy", "NO_PROXY"],
        label: "不代理清单",
        placeholder: "localhost,127.0.0.1,*.local",
        detail: "逗号分隔的直连主机或域名，会同步写入 no_proxy 和 NO_PROXY。",
        requires_uri: false,
    },
];

const GLOBAL_CONFIG_DESCRIPTION_PREFIX: &str = "查看或编辑全局 mise 配置文件";

pub struct MiseConfigService {
    global_config_path_override: Option<String>,
}

impl Default for MiseConfigService {
    fn default() -> Self {
        Self::new()
    }
}

impl MiseConfigService {
    pub fn new() -> Self {
        Self {
            global_config_path_override: None,
        }
    }

    /// Test/dependency-injection seam
    /// constructor argument.
    #[allow(dead_code)] // DI seam: used by tests and future settings override
    pub fn with_global_config_path(mut self, path: impl Into<String>) -> Self {
        self.global_config_path_override = Some(path.into());
        self
    }

    pub fn global_config_path(&self) -> String {
        if let Some(path) = &self.global_config_path_override {
            return path.clone();
        }
        resolve_global_config_path(
            std::env::var("MISE_CONFIG_DIR").ok().as_deref(),
            std::env::var("XDG_CONFIG_HOME").ok().as_deref(),
            std::env::var("HOME").ok().as_deref(),
        )
    }

    /// Copy that names the resolved global file so XDG users see their own
    /// path instead of a hardcoded `~/.config/...`.
    pub fn global_config_description(&self) -> String {
        format!(
            "{GLOBAL_CONFIG_DESCRIPTION_PREFIX}（{}），这里通常决定全局默认工具链和基础设置。",
            self.global_config_path()
        )
    }

    /// File read failures degrade to the
    /// "读取失败" fallback workspace, mirroring the Dart try/catch.
    pub fn fetch_workspace(
        &self,
        project_path: Option<String>,
        project_config_path: Option<String>,
        project_name: Option<String>,
        include_project_config: bool,
    ) -> ConfigWorkspaceData {
        let paths = WorkspacePaths::resolve(
            &self.global_config_path(),
            project_path,
            project_config_path,
            include_project_config,
        );

        let global_read = read_file_if_exists(&paths.global_path);
        let project_read = paths
            .project_config_path
            .as_deref()
            .map(read_file_if_exists);

        // A failing read (permissions, disk, …) degrades like the Dart catch.
        if global_read.is_err() || project_read.as_ref().is_some_and(|read| read.is_err()) {
            return self.fallback_workspace(&paths, project_name.as_deref());
        }

        let global_config = global_read.unwrap_or(None);
        let project_config = project_read.and_then(|read| read.unwrap_or(None));

        self.workspace_from_content(
            &paths,
            project_name.as_deref(),
            global_config,
            project_config,
        )
    }

    fn workspace_from_content(
        &self,
        paths: &WorkspacePaths,
        project_name: Option<&str>,
        global_config: Option<String>,
        project_config: Option<String>,
    ) -> ConfigWorkspaceData {
        let global_document = build_document(
            "global",
            "全局 TOML",
            &paths.global_path,
            global_config.as_deref(),
            &self.global_config_description(),
        );

        let mut documents = vec![global_document.clone()];
        if let (Some(project_path), Some(file_name)) = (
            paths.project_config_path.as_deref(),
            paths.project_file_name.as_deref(),
        ) {
            let target = project_name
                .filter(|name| !name.is_empty())
                .unwrap_or("当前配置项目");
            documents.push(build_document(
                "workspace",
                "项目配置",
                project_path,
                project_config.as_deref(),
                &format!("查看或编辑{target}下的 {file_name}，这里的版本声明会覆盖全局默认值。"),
            ));
        }

        let mut sections = vec![
            build_tools_section(
                "全局工具",
                "这里展示全局 [tools] 段里声明的版本策略，是大多数项目默认继承的起点。",
                &paths.global_path,
                global_config.as_deref(),
                "tools",
            ),
            build_settings_section(
                "运行时设置",
                "把 settings、settings.java 和 env 里的常用参数整理成更易读的卡片。",
                &paths.global_path,
                global_config.as_deref(),
            ),
            build_alias_section(&paths.global_path, global_config.as_deref()),
        ];
        if let Some(project_path) = paths.project_config_path.as_deref() {
            sections.push(build_tools_section(
                "项目工具",
                "只展示当前配置项目里的 [tools] 声明，帮助你一眼看出哪些版本是项目级锁定。",
                project_path,
                project_config.as_deref(),
                "tools",
            ));
        }

        let runtime_settings = build_runtime_settings(&global_document, global_config.as_deref());
        let proxy_settings = build_proxy_settings(&global_document, global_config.as_deref());

        ConfigWorkspaceData {
            sections,
            documents,
            runtime_settings: Some(runtime_settings),
            proxy_settings: Some(proxy_settings),
        }
    }

    /// Fallback branch inside the Dart catch block.
    fn fallback_workspace(
        &self,
        paths: &WorkspacePaths,
        project_name: Option<&str>,
    ) -> ConfigWorkspaceData {
        let mut documents = vec![build_document(
            "global",
            "全局 TOML",
            &paths.global_path,
            None,
            &self.global_config_description(),
        )];
        if let (Some(project_path), Some(file_name)) = (
            paths.project_config_path.as_deref(),
            paths.project_file_name.as_deref(),
        ) {
            let target = project_name
                .filter(|name| !name.is_empty())
                .unwrap_or("当前配置项目");
            documents.push(build_document(
                "workspace",
                "项目配置",
                project_path,
                None,
                &format!("查看或编辑{target}下的 {file_name}，这里的版本声明会覆盖全局默认值。"),
            ));
        }

        let sections = vec![ConfigSectionData {
            title: "读取失败".to_string(),
            description: "这次没有成功读取配置文件，先保留路径信息，方便继续排查。".to_string(),
            raw_snippet: "配置文件读取失败".to_string(),
            items: vec![ConfigItem::new(
                "当前状态",
                "暂不可读",
                "请确认配置文件权限、路径和磁盘状态后再刷新。",
                HealthLevel::Warning,
                false,
            )],
        }];

        ConfigWorkspaceData {
            sections,
            documents,
            runtime_settings: None,
            proxy_settings: None,
        }
    }

    pub fn preview_document_save(
        &self,
        document: &ConfigDocumentData,
        next_content: &str,
    ) -> ConfigSavePreview {
        let normalized_current = normalize_content(&document.content);
        let normalized_next = normalize_content(next_content);
        let has_changes = normalized_current != normalized_next;

        ConfigSavePreview {
            document: document.clone(),
            next_content: normalized_next.clone(),
            diff_preview: build_diff_preview(&normalized_current, &normalized_next, &document.path),
            command_preview: [
                format!("cat {}", document.path),
                "# 图形界面文件写回预览".to_string(),
                format!("# 将直接写入 {}", document.path),
            ]
            .join("\n"),
            has_changes,
            creates_file: !document.exists,
        }
    }

    pub fn preview_runtime_settings_save(
        &self,
        update: &ConfigRuntimeSettingsUpdate,
    ) -> ConfigSavePreview {
        let next_content = build_runtime_settings_content(&update.document.content, &update.values);
        self.preview_document_save(&update.document, &next_content)
    }

    pub fn preview_proxy_settings_save(
        &self,
        update: &ConfigProxySettingsUpdate,
    ) -> ConfigSavePreview {
        let next_content = build_proxy_settings_content(&update.document.content, &update.values);
        self.preview_document_save(&update.document, &next_content)
    }

    /// (direct GUI file write-back).
    pub fn save_document(
        &self,
        document: &ConfigDocumentData,
        next_content: &str,
    ) -> std::io::Result<()> {
        let path = Path::new(&document.path);
        if let Some(parent) = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
        {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(path, normalize_content(next_content))
    }
}

/// Mirrors mise's global-config resolution
/// (`MISE_CONFIG_DIR`, then `XDG_CONFIG_HOME/mise`, else `~/.config/mise`),
/// so users who relocate their config via XDG variables — the request in
/// upstream issue #22 — get the same file the CLI edits.
pub fn resolve_global_config_path(
    mise_config_dir: Option<&str>,
    xdg_config_home: Option<&str>,
    home: Option<&str>,
) -> String {
    let trim_non_empty = |value: Option<&str>| -> Option<String> {
        value
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
    };
    if let Some(dir) = trim_non_empty(mise_config_dir) {
        return format!("{dir}/config.toml");
    }
    if let Some(dir) = trim_non_empty(xdg_config_home) {
        return format!("{dir}/mise/config.toml");
    }
    match trim_non_empty(home) {
        Some(home) => format!("{home}/.config/mise/config.toml"),
        None => ".config/mise/config.toml".to_string(),
    }
}

/// Resolved workspace inputs, shared by the success and fallback paths.
struct WorkspacePaths {
    global_path: String,
    project_config_path: Option<String>,
    project_file_name: Option<String>,
}

impl WorkspacePaths {
    /// Path resolution prologue shared by both Dart branches.
    fn resolve(
        global_path: &str,
        project_path: Option<String>,
        project_config_path: Option<String>,
        include_project_config: bool,
    ) -> Self {
        let directory_of_config = project_config_path
            .as_deref()
            .filter(|value| !value.is_empty())
            .and_then(directory_path_for);
        let resolved_project_path = if include_project_config {
            match project_path {
                Some(ref path) if !path.is_empty() => Some(path.clone()),
                Some(_) => directory_of_config, // Dart keeps "" only via ?? on null; empty string skips to the config dir
                None => directory_of_config,
            }
        } else {
            None
        };

        let resolved_project_config_path = if include_project_config
            && (project_config_path.is_some()
                || resolved_project_path
                    .as_deref()
                    .map(|value| !value.is_empty())
                    .unwrap_or(false))
        {
            project_config_path.or_else(|| {
                resolved_project_path
                    .as_deref()
                    .filter(|value| !value.is_empty())
                    .map(|value| format!("{value}/mise.toml"))
            })
        } else {
            None
        };

        let project_file_name = resolved_project_config_path
            .as_deref()
            .map(crate::models::file_name_for_path);

        Self {
            global_path: global_path.to_string(),
            project_config_path: resolved_project_config_path,
            project_file_name,
        }
    }
}

/// Parent directory of a file path, null for
/// null/empty input. Best effort on non-existing files.
fn directory_path_for(file_path: &str) -> Option<String> {
    Path::new(file_path)
        .parent()
        .map(|parent| parent.to_string_lossy().to_string())
}

/// `Ok(None)` for missing files, `Err` for
/// real read failures (both degrade to the fallback workspace).
fn read_file_if_exists(path: &str) -> Result<Option<String>, std::io::Error> {
    match std::fs::read_to_string(path) {
        Ok(content) => Ok(Some(content)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn build_document(
    id: &str,
    title: &str,
    path: &str,
    content: Option<&str>,
    description: &str,
) -> ConfigDocumentData {
    ConfigDocumentData {
        id: id.to_string(),
        title: title.to_string(),
        path: path.to_string(),
        content: content.unwrap_or("").to_string(),
        description: description.to_string(),
        command_preview: [
            format!("cat {path}"),
            "# 通过图形界面直接编辑文件".to_string(),
        ]
        .join("\n"),
        exists: content.is_some(),
    }
}

fn build_tools_section(
    title: &str,
    description: &str,
    path: &str,
    content: Option<&str>,
    section_name: &str,
) -> ConfigSectionData {
    let section = extract_section(content, section_name);
    let entries = parse_assignments(section.as_deref());
    let summary = if entries.is_empty() {
        format!("该文件里暂时没有 [{section_name}] 段。")
    } else {
        entries
            .iter()
            .map(|(key, value)| format!("{key} = {value}"))
            .collect::<Vec<_>>()
            .join("\n")
    };

    ConfigSectionData {
        title: title.to_string(),
        description: description.to_string(),
        raw_snippet: section.clone().unwrap_or_else(|| {
            format!(
                "# 未找到 [{section_name}] 段\n{}",
                content.map(str::trim).unwrap_or(path)
            )
        }),
        items: vec![ConfigItem::new(
            "已声明工具",
            entries.len().to_string(),
            summary,
            if entries.is_empty() {
                HealthLevel::Info
            } else {
                HealthLevel::Healthy
            },
            content.is_some(),
        )],
    }
}

fn build_settings_section(
    title: &str,
    description: &str,
    path: &str,
    content: Option<&str>,
) -> ConfigSectionData {
    let settings = parse_assignments(extract_section(content, "settings").as_deref());
    let java_settings = parse_assignments(extract_section(content, "settings.java").as_deref());
    let env = parse_assignments(extract_section(content, "env").as_deref());

    let mut snippet_parts = Vec::new();
    for section_name in ["settings", "settings.java", "env"] {
        if let Some(section) = extract_section(content, section_name) {
            snippet_parts.push(section.trim().to_string());
        }
    }

    let env_value = if env.is_empty() {
        "未配置".to_string()
    } else {
        format!("{} 项", env.len())
    };
    let env_detail = if env.is_empty() {
        "当前配置文件没有 env 代理项。".to_string()
    } else {
        env.iter()
            .map(|(key, value)| format!("{key}={value}"))
            .collect::<Vec<_>>()
            .join(", ")
    };

    ConfigSectionData {
        title: title.to_string(),
        description: description.to_string(),
        raw_snippet: if snippet_parts.is_empty() {
            format!(
                "# 未找到 [settings] 相关配置\n{}",
                content.map(str::trim).unwrap_or(path)
            )
        } else {
            snippet_parts.join("\n\n")
        },
        items: vec![
            ConfigItem::new(
                "HTTP 超时",
                settings
                    .get("http_timeout")
                    .cloned()
                    .unwrap_or_else(|| "未设置".to_string()),
                "控制下载类请求的超时时间，后续保存前会提供差异预览。",
                if settings.contains_key("http_timeout") {
                    HealthLevel::Healthy
                } else {
                    HealthLevel::Info
                },
                content.is_some(),
            ),
            ConfigItem::new(
                "HTTP 重试",
                settings
                    .get("http_retries")
                    .cloned()
                    .unwrap_or_else(|| "未设置".to_string()),
                "决定网络失败时的自动重试次数。",
                if settings.contains_key("http_retries") {
                    HealthLevel::Healthy
                } else {
                    HealthLevel::Info
                },
                content.is_some(),
            ),
            ConfigItem::new(
                "Java 发行版",
                java_settings
                    .get("shorthand_vendor")
                    .cloned()
                    .unwrap_or_else(|| "未设置".to_string()),
                if java_settings.contains_key("shorthand_vendor") {
                    "当前默认 JDK 发行版已从文件直接读出。"
                } else {
                    "当前没有在 settings.java 中声明 shorthand_vendor。"
                },
                if java_settings.contains_key("shorthand_vendor") {
                    HealthLevel::Healthy
                } else {
                    HealthLevel::Info
                },
                content.is_some(),
            ),
            ConfigItem::new(
                "代理环境变量",
                env_value,
                env_detail,
                if env.is_empty() {
                    HealthLevel::Info
                } else {
                    HealthLevel::Warning
                },
                content.is_some(),
            ),
        ],
    }
}

fn build_alias_section(path: &str, content: Option<&str>) -> ConfigSectionData {
    let aliases =
        parse_assignments(extract_section(content, "tool_alias.java.versions").as_deref());
    let preview = aliases
        .iter()
        .take(5)
        .map(|(key, value)| format!("{key} -> {value}"))
        .collect::<Vec<_>>()
        .join(", ");

    ConfigSectionData {
        title: "Java 别名".to_string(),
        description:
            "别名决定了像 java@17 这样的写法最终会落到哪个发行版，是很适合做可视化说明的一层配置。"
                .to_string(),
        raw_snippet: extract_section(content, "tool_alias.java.versions").unwrap_or_else(|| {
            format!(
                "# 未找到 [tool_alias.java.versions] 段\n{}",
                content.map(str::trim).unwrap_or(path)
            )
        }),
        items: vec![ConfigItem::new(
            "别名数量",
            aliases.len().to_string(),
            if aliases.is_empty() {
                "当前没有配置 Java 版本别名。"
            } else {
                &preview
            },
            if aliases.is_empty() {
                HealthLevel::Info
            } else {
                HealthLevel::Healthy
            },
            content.is_some(),
        )],
    }
}

fn build_runtime_settings(
    document: &ConfigDocumentData,
    content: Option<&str>,
) -> ConfigRuntimeSettingsData {
    let settings = parse_assignments(extract_section(content, "settings").as_deref());
    ConfigRuntimeSettingsData {
        document: document.clone(),
        settings: RUNTIME_SETTING_DEFINITIONS
            .iter()
            .map(|definition| ConfigRuntimeSetting {
                key: definition.key.to_string(),
                label: definition.label.to_string(),
                value: settings.get(definition.key).cloned().unwrap_or_default(),
                default_value: definition.default_value.to_string(),
                detail: definition.detail.to_string(),
                setting_type: definition.setting_type,
                is_set: settings.contains_key(definition.key),
            })
            .collect(),
    }
}

fn build_proxy_settings(
    document: &ConfigDocumentData,
    content: Option<&str>,
) -> ConfigProxySettingsData {
    let env = parse_assignments(extract_section(content, "env").as_deref());
    ConfigProxySettingsData {
        document: document.clone(),
        settings: PROXY_SETTING_DEFINITIONS
            .iter()
            .map(|definition| {
                let value = first_env_value(&env, definition.aliases);
                let is_set = !value.is_empty();
                ConfigProxySetting::new(
                    definition.key,
                    definition.label,
                    value,
                    definition.placeholder,
                    definition.detail,
                    definition.requires_uri,
                    is_set,
                )
            })
            .collect(),
    }
}

fn first_env_value(env: &HashMap<String, String>, aliases: &[&str]) -> String {
    for alias in aliases {
        if let Some(value) = env.get(*alias) {
            let value = value.trim();
            if !value.is_empty() {
                return value.to_string();
            }
        }
    }
    String::new()
}

/// The raw text of `[sectionName]` up to the next
/// section header. Nested headers with the same name break collection (Dart
/// behavior), and only an exact `[name]` trimmed match starts a section.
fn extract_section(content: Option<&str>, section_name: &str) -> Option<String> {
    let content = content?;
    if content.trim().is_empty() {
        return None;
    }

    let header = format!("[{section_name}]");
    let mut buffer = Vec::new();
    let mut collecting = false;

    for line in content.split('\n') {
        let trimmed = line.trim();
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            if collecting {
                break;
            }
            if trimmed == header {
                collecting = true;
                buffer.push(line.to_string());
                continue;
            }
        }
        if collecting {
            buffer.push(line.to_string());
        }
    }

    if buffer.is_empty() {
        return None;
    }
    Some(buffer.join("\n").trim_end().to_string())
}

/// Top-level `key = value` lines inside a
/// section, keeping first assignment per key (Dart map insertion order note:
/// the Rust HashMap loses ordering, which only affects summary text).
fn parse_assignments(section: Option<&str>) -> HashMap<String, String> {
    let Some(section) = section else {
        return HashMap::new();
    };
    if section.trim().is_empty() {
        return HashMap::new();
    }

    let mut result = HashMap::new();
    for line in section.split('\n') {
        let trimmed = line.trim();
        if trimmed.is_empty()
            || trimmed.starts_with('#')
            || trimmed.starts_with('[')
            || !trimmed.contains('=')
        {
            continue;
        }

        let separator_index = trimmed.find('=').unwrap();
        let key = trimmed[..separator_index].trim().replace('"', "");
        let value = strip_toml_quotes(trimmed[separator_index + 1..].trim());
        result.insert(key, value);
    }
    result
}

/// Paired single/double quotes plus the escaped
/// variants Dart strips.
fn strip_toml_quotes(value: &str) -> String {
    let trimmed = value.trim();
    if trimmed.chars().count() < 2 {
        return trimmed.to_string();
    }
    let first = trimmed.chars().next().unwrap();
    let last = trimmed.chars().last().unwrap();
    if (first != '"' && first != '\'') || last != first {
        return trimmed.to_string();
    }
    trimmed[1..trimmed.len() - 1]
        .replace("\\\"", "\"")
        .replace("\\'", "'")
}

/// Rewrites the `[settings]` section
/// with the submitted values, drops emptied keys, and appends missing keys.
pub(crate) fn build_runtime_settings_content(
    current_content: &str,
    values: &HashMap<String, Option<String>>,
) -> String {
    let normalized = normalize_content(current_content);
    let lines: Vec<&str> = if normalized.is_empty() {
        Vec::new()
    } else {
        normalized.trim_end_matches('\n').split('\n').collect()
    };
    let settings_start = find_section_start(&lines, "settings");

    if settings_start == -1 {
        let mut next_lines: Vec<String> = lines.iter().map(|line| line.to_string()).collect();
        if let Some(last) = next_lines.last() {
            if !last.trim().is_empty() {
                next_lines.push(String::new());
            }
        }
        next_lines.push("[settings]".to_string());
        for definition in RUNTIME_SETTING_DEFINITIONS {
            let value = values
                .get(definition.key)
                .and_then(Option::as_deref)
                .map(str::trim);
            let Some(value) = value.filter(|value| !value.is_empty()) else {
                continue;
            };
            next_lines.push(format!(
                "{} = {}",
                definition.key,
                format_setting_value(definition.setting_type, value)
            ));
        }
        return normalize_content(&next_lines.join("\n"));
    }

    let settings_start = settings_start as usize;
    let settings_end = find_section_end(&lines, settings_start);
    let key_pattern = regex::Regex::new(r"^([A-Za-z0-9_.-]+)\s*=").expect("settings key pattern");
    let mut handled_keys = std::collections::HashSet::new();
    let mut next_lines: Vec<String> = lines[..=settings_start]
        .iter()
        .map(|line| line.to_string())
        .collect();

    for line in &lines[settings_start + 1..settings_end] {
        let key = key_pattern
            .captures(line.trim_start())
            .and_then(|captures| captures.get(1))
            .map(|matched| matched.as_str().to_string());
        if let Some(key) = key {
            if values.contains_key(&key) {
                handled_keys.insert(key.clone());
                let definition = definition_for_key(&key);
                let value = values.get(&key).and_then(Option::as_deref).map(str::trim);
                let Some(value) = value.filter(|value| !value.is_empty()) else {
                    continue;
                };
                if let Some(definition) = definition {
                    next_lines.push(format!(
                        "{key} = {}",
                        format_setting_value(definition.setting_type, value)
                    ));
                    continue;
                }
            }
        }
        next_lines.push(line.to_string());
    }

    for definition in RUNTIME_SETTING_DEFINITIONS {
        if handled_keys.contains(definition.key) {
            continue;
        }
        let value = values
            .get(definition.key)
            .and_then(Option::as_deref)
            .map(str::trim);
        let Some(value) = value.filter(|value| !value.is_empty()) else {
            continue;
        };
        next_lines.push(format!(
            "{} = {}",
            definition.key,
            format_setting_value(definition.setting_type, value)
        ));
    }

    next_lines.extend(lines[settings_end..].iter().map(|line| line.to_string()));
    normalize_content(&next_lines.join("\n"))
}

/// Rewrites the `[env]` section,
/// removing all proxy aliases and appending the submitted values.
pub(crate) fn build_proxy_settings_content(
    current_content: &str,
    values: &HashMap<String, Option<String>>,
) -> String {
    let normalized = normalize_content(current_content);
    let lines: Vec<&str> = if normalized.is_empty() {
        Vec::new()
    } else {
        normalized.trim_end_matches('\n').split('\n').collect()
    };
    let env_start = find_section_start(&lines, "env");

    let has_any_proxy_value = values.values().any(|value| {
        value
            .as_deref()
            .map(|value| !value.trim().is_empty())
            .unwrap_or(false)
    });

    if env_start == -1 {
        if !has_any_proxy_value {
            return normalized;
        }
        let mut next_lines: Vec<String> = lines.iter().map(|line| line.to_string()).collect();
        if let Some(last) = next_lines.last() {
            if !last.trim().is_empty() {
                next_lines.push(String::new());
            }
        }
        next_lines.push("[env]".to_string());
        append_proxy_setting_lines(&mut next_lines, values);
        return normalize_content(&next_lines.join("\n"));
    }

    let env_start = env_start as usize;
    let env_end = find_section_end(&lines, env_start);
    let proxy_aliases: std::collections::HashSet<&str> = PROXY_SETTING_DEFINITIONS
        .iter()
        .flat_map(|definition| definition.aliases.iter().copied())
        .collect();
    let key_pattern = regex::Regex::new(r"^([A-Za-z0-9_.-]+)\s*=").expect("env key pattern");
    let mut next_lines: Vec<String> = lines[..=env_start]
        .iter()
        .map(|line| line.to_string())
        .collect();

    for line in &lines[env_start + 1..env_end] {
        let key = key_pattern
            .captures(line.trim_start())
            .and_then(|captures| captures.get(1))
            .map(|matched| matched.as_str().to_string());
        if let Some(key) = key {
            if proxy_aliases.contains(key.as_str()) {
                continue;
            }
        }
        next_lines.push(line.to_string());
    }

    append_proxy_setting_lines(&mut next_lines, values);
    next_lines.extend(lines[env_end..].iter().map(|line| line.to_string()));
    normalize_content(&next_lines.join("\n"))
}

fn append_proxy_setting_lines(lines: &mut Vec<String>, values: &HashMap<String, Option<String>>) {
    for definition in PROXY_SETTING_DEFINITIONS {
        let value = values
            .get(definition.key)
            .and_then(Option::as_deref)
            .map(str::trim);
        let Some(value) = value.filter(|value| !value.is_empty()) else {
            continue;
        };
        for alias in definition.aliases {
            lines.push(format!("{alias} = \"{}\"", escape_toml_string(value)));
        }
    }
}

/// (exact trimmed `[name]` header match).
fn find_section_start(lines: &[&str], section_name: &str) -> i32 {
    let header = format!("[{section_name}]");
    for (index, line) in lines.iter().enumerate() {
        if line.trim() == header {
            return index as i32;
        }
    }
    -1
}

/// The next `[...]` header, or end of file.
fn find_section_end(lines: &[&str], section_start: usize) -> usize {
    for (offset, line) in lines[section_start + 1..].iter().enumerate() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            return section_start + 1 + offset;
        }
    }
    lines.len()
}

fn definition_for_key(key: &str) -> Option<&'static RuntimeSettingDefinition> {
    RUNTIME_SETTING_DEFINITIONS
        .iter()
        .find(|definition| definition.key == key)
}

/// Strings are quoted, ints/bools stay raw.
fn format_setting_value(setting_type: ConfigRuntimeSettingType, value: &str) -> String {
    match setting_type {
        ConfigRuntimeSettingType::String => format!("\"{}\"", escape_toml_string(value)),
        ConfigRuntimeSettingType::Integer | ConfigRuntimeSettingType::Boolean => value.to_string(),
    }
}

fn escape_toml_string(value: &str) -> String {
    value.replace('\\', "\\\\").replace('"', "\\\"")
}

/// CRLF to LF, right-trimmed, and guaranteed to
/// end with exactly one newline unless empty.
pub(crate) fn normalize_content(value: &str) -> String {
    let normalized = value.replace("\r\n", "\n");
    let trimmed = normalized.trim_end();
    if trimmed.is_empty() {
        String::new()
    } else {
        format!("{trimmed}\n")
    }
}

/// A compact unified-style diff keeping only the
/// changed middle lines with context counters.
pub(crate) fn build_diff_preview(before: &str, after: &str, path: &str) -> String {
    if before == after {
        return [
            format!("--- {path}"),
            format!("+++ {path}"),
            "# 内容没有变化".to_string(),
        ]
        .join("\n");
    }

    let before_lines: Vec<&str> = before.trim_end_matches('\n').split('\n').collect();
    let after_lines: Vec<&str> = after.trim_end_matches('\n').split('\n').collect();

    let mut prefix = 0;
    while prefix < before_lines.len()
        && prefix < after_lines.len()
        && before_lines[prefix] == after_lines[prefix]
    {
        prefix += 1;
    }

    let mut suffix = 0;
    while suffix < before_lines.len() - prefix
        && suffix < after_lines.len() - prefix
        && before_lines[before_lines.len() - 1 - suffix]
            == after_lines[after_lines.len() - 1 - suffix]
    {
        suffix += 1;
    }

    let changed_before = &before_lines[prefix..before_lines.len() - suffix];
    let changed_after = &after_lines[prefix..after_lines.len() - suffix];

    let mut diff = vec![format!("--- {path}"), format!("+++ {path}")];
    if prefix > 0 {
        diff.push(format!("@@ ... 前面还有 {prefix} 行未变化 @@"));
    }
    diff.extend(changed_before.iter().map(|line| format!("- {line}")));
    diff.extend(changed_after.iter().map(|line| format!("+ {line}")));
    if suffix > 0 {
        diff.push(format!("@@ ... 后面还有 {suffix} 行未变化 @@"));
    }

    diff.join("\n")
}

#[cfg(test)]
mod tests {

    /// 上游 issue #22:XDG 用户把全局配置搬出了 `~/.config/mise`,GUI 必须跟随。
    #[test]
    fn resolves_global_config_path_like_mise() {
        use super::resolve_global_config_path as resolve;
        // MISE_CONFIG_DIR 优先于 XDG_CONFIG_HOME,再退回 ~/.config/mise。
        assert_eq!(
            resolve(Some("/opt/mise-conf"), Some("/xdg"), Some("/home/u")),
            "/opt/mise-conf/config.toml"
        );
        assert_eq!(
            resolve(None, Some("/xdg/conf"), Some("/home/u")),
            "/xdg/conf/mise/config.toml"
        );
        assert_eq!(
            resolve(None, None, Some("/home/u")),
            "/home/u/.config/mise/config.toml"
        );
        // 空串与纯空白视同未设置。
        assert_eq!(
            resolve(Some("  "), Some(""), Some("/home/u")),
            "/home/u/.config/mise/config.toml"
        );
        // 无 HOME 的降级路径保持原行为。
        assert_eq!(resolve(None, None, None), ".config/mise/config.toml");
    }
    use super::*;
    use std::collections::HashMap;
    use tempfile::tempdir;

    fn map(entries: &[(&str, Option<&str>)]) -> HashMap<String, Option<String>> {
        entries
            .iter()
            .map(|(key, value)| (key.to_string(), value.map(str::to_string)))
            .collect()
    }

    #[test]
    fn runtime_settings_content_rewrites_existing_section() {
        let content = "[tools]\nnode = \"22\"\n\n[settings]\nhttp_timeout = \"60s\"\nterminal_progress = false\nexperimental = true\n\n[env]\nFOO = \"bar\"";
        let values = map(&[
            ("http_timeout", Some("45s")),
            ("http_retries", Some("5")),
            ("offline", Some("")),
            ("terminal_progress", Some("true")),
        ]);
        let next = build_runtime_settings_content(content, &values);

        assert!(next.contains("[tools]\nnode = \"22\""));
        assert!(next.contains("http_timeout = \"45s\""));
        assert!(next.contains("http_retries = 5"));
        assert!(next.contains("terminal_progress = true"));
        assert!(next.contains("experimental = true"), "非定义键必须原样保留");
        assert!(!next.contains("offline"), "空值键应被删除");
        assert!(next.starts_with("[tools]\n"));
        let env_index = next.find("[env]").unwrap();
        let settings_index = next.find("[settings]").unwrap();
        assert!(settings_index < env_index);
        assert!(next.ends_with("FOO = \"bar\"\n"));
    }

    #[test]
    fn runtime_settings_content_appends_section_when_missing() {
        let next = build_runtime_settings_content(
            "[tools]\nnode = \"22\"",
            &map(&[("http_retries", Some("2"))]),
        );
        assert!(next.contains("node = \"22\"\n\n[settings]\nhttp_retries = 2\n"));
    }

    #[test]
    fn proxy_settings_content_rewrites_env_section() {
        let content = "[env]\nhttp_proxy = \"http://old:1\"\nHTTP_PROXY = \"http://old:1\"\nMY_VAR = \"keep\"\nhttps_proxy = \"\"\n\n[tools]\nnode = \"22\"";
        let values = map(&[
            ("http_proxy", Some("http://127.0.0.1:7890")),
            ("https_proxy", Some("http://127.0.0.1:7891")),
            ("no_proxy", Some("localhost,127.0.0.1")),
        ]);
        let next = build_proxy_settings_content(content, &values);

        assert!(next.contains("http_proxy = \"http://127.0.0.1:7890\""));
        assert!(next.contains("HTTP_PROXY = \"http://127.0.0.1:7890\""));
        assert!(next.contains("https_proxy = \"http://127.0.0.1:7891\""));
        assert!(next.contains("HTTPS_PROXY = \"http://127.0.0.1:7891\""));
        assert!(next.contains("no_proxy = \"localhost,127.0.0.1\""));
        assert!(next.contains("NO_PROXY = \"localhost,127.0.0.1\""));
        assert!(next.contains("MY_VAR = \"keep\""), "非代理 env 必须保留");
        assert!(next.contains("[tools]\nnode = \"22\""));
        assert!(!next.contains("http://old:1"));
    }

    #[test]
    fn proxy_settings_content_noop_when_no_values_and_no_env() {
        assert_eq!(
            build_proxy_settings_content("[tools]\nnode = \"22\"\n", &map(&[("http_proxy", None)])),
            "[tools]\nnode = \"22\"\n"
        );
    }

    #[test]
    fn proxy_settings_content_appends_env_when_missing() {
        let next = build_proxy_settings_content(
            "[tools]\nnode = \"22\"",
            &map(&[("all_proxy", Some("socks5://127.0.0.1:7890"))]),
        );
        assert!(next.contains("node = \"22\"\n\n[env]\n"));
        assert!(next.contains("all_proxy = \"socks5://127.0.0.1:7890\""));
        assert!(next.contains("ALL_PROXY = \"socks5://127.0.0.1:7890\""));
    }

    #[test]
    fn extract_section_and_parse_assignments_match_dart() {
        let content = "[tools]\nnode = \"22\"\njava = '17'\n# comment\n\n[settings]\nhttp_timeout = \"30s\"\nstatus_url = 1\n";
        let tools = extract_section(Some(content), "tools").unwrap();
        assert!(tools.starts_with("[tools]"));
        assert!(tools.contains("java = '17'"));
        assert!(!tools.contains("http_timeout"));

        assert!(extract_section(Some(""), "tools").is_none());
        assert!(extract_section(None, "tools").is_none());

        let parsed = parse_assignments(extract_section(Some(content), "tools").as_deref());
        assert_eq!(parsed.get("node").map(String::as_str), Some("22"));
        assert_eq!(parsed.get("java").map(String::as_str), Some("17"));

        let escaped = "[tools]\nname = \"a\\\"b\"";
        let parsed = parse_assignments(extract_section(Some(escaped), "tools").as_deref());
        assert_eq!(parsed.get("name").map(String::as_str), Some("a\"b"));
    }

    #[test]
    fn normalize_content_and_diff_preview_match_dart() {
        assert_eq!(normalize_content("a\r\nb"), "a\nb\n");
        assert_eq!(normalize_content("a\n\n\n"), "a\n");
        assert_eq!(normalize_content("   \n"), "");

        let diff = build_diff_preview("a\nb\nc\n", "a\nb\nd\nc\n", "/tmp/x.toml");
        assert!(diff.starts_with("--- /tmp/x.toml\n+++ /tmp/x.toml\n"));
        assert!(diff.contains("@@ ... 前面还有 2 行未变化 @@"));
        assert!(diff.contains("+ d"));
        assert!(diff.contains("@@ ... 后面还有 1 行未变化 @@"));

        let unchanged = build_diff_preview("same\n", "same\n", "/tmp/x.toml");
        assert!(unchanged.contains("# 内容没有变化"));
    }

    #[test]
    fn fetch_workspace_reads_injected_config_files() {
        let dir = tempdir().unwrap();
        let global_path = dir.path().join("config.toml");
        std::fs::write(
            &global_path,
            "[tools]\nnode = \"22\"\n\n[settings]\nhttp_timeout = \"60s\"\n\n[env]\nhttp_proxy = \"http://127.0.0.1:7890\"\n\n[tool_alias.java.versions]\n17 = \"zulu-17\"",
        )
        .unwrap();

        let project_dir = dir.path().join("project");
        std::fs::create_dir_all(&project_dir).unwrap();
        let project_config = project_dir.join("mise.toml");
        std::fs::write(&project_config, "[tools]\nruby = \"3.4\"\n").unwrap();

        let service = MiseConfigService::new()
            .with_global_config_path(global_path.to_string_lossy().to_string());
        let workspace = service.fetch_workspace(
            Some(project_dir.to_string_lossy().to_string()),
            None,
            Some("demo".to_string()),
            true,
        );

        assert_eq!(workspace.documents.len(), 2);
        assert_eq!(workspace.documents[0].path, global_path.to_string_lossy());
        assert!(workspace.documents[0].exists);
        assert_eq!(
            workspace.documents[1].path,
            project_config.to_string_lossy()
        );
        assert!(workspace.documents[1]
            .description
            .contains("demo下的 mise.toml"));

        assert_eq!(workspace.sections.len(), 4);
        let global_tools = &workspace.sections[0];
        assert_eq!(global_tools.title, "全局工具");
        assert_eq!(global_tools.items[0].value, "1");

        let settings_section = &workspace.sections[1];
        assert_eq!(settings_section.items[0].value, "60s");
        assert_eq!(settings_section.items[3].value, "1 项");

        let runtime = workspace.runtime_settings.as_ref().unwrap();
        let http_timeout = runtime
            .settings
            .iter()
            .find(|setting| setting.key == "http_timeout")
            .unwrap();
        assert!(http_timeout.is_set);
        assert_eq!(http_timeout.value, "60s");
        let offline = runtime
            .settings
            .iter()
            .find(|setting| setting.key == "offline")
            .unwrap();
        assert!(!offline.is_set);
        assert_eq!(offline.value, "");

        let proxy = workspace.proxy_settings.as_ref().unwrap();
        assert!(proxy.has_proxy());
        let http_proxy = proxy
            .settings
            .iter()
            .find(|setting| setting.key == "http_proxy")
            .unwrap();
        assert_eq!(http_proxy.value, "http://127.0.0.1:7890");
        assert!(http_proxy.is_set);
    }

    #[test]
    fn fetch_workspace_falls_back_when_read_fails() {
        let dir = tempdir().unwrap();
        // A missing file degrades to the empty success path; a real read
        // failure (directory as file) hits the Dart catch branch.
        let global_path = dir.path().join("broken.toml");
        std::fs::create_dir(&global_path).unwrap();
        let service = MiseConfigService::new()
            .with_global_config_path(global_path.to_string_lossy().to_string());
        let workspace = service.fetch_workspace(None, None, None, false);

        assert_eq!(workspace.documents.len(), 1);
        assert!(!workspace.documents[0].exists);
        assert_eq!(workspace.sections.len(), 1);
        assert_eq!(workspace.sections[0].title, "读取失败");
        assert!(workspace.runtime_settings.is_none());
        assert!(workspace.proxy_settings.is_none());
    }

    #[test]
    fn fetch_workspace_skips_project_without_flag() {
        let dir = tempdir().unwrap();
        let global_path = dir.path().join("config.toml");
        std::fs::write(&global_path, "[tools]\nnode = \"22\"\n").unwrap();

        let service = MiseConfigService::new()
            .with_global_config_path(global_path.to_string_lossy().to_string());
        let workspace = service.fetch_workspace(
            Some(dir.path().to_string_lossy().to_string()),
            None,
            None,
            false,
        );

        assert_eq!(workspace.documents.len(), 1);
        assert_eq!(workspace.sections.len(), 3);
    }

    #[test]
    fn save_document_creates_parent_directories() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("nested").join("mise").join("config.toml");
        let document = ConfigDocumentData {
            id: "global".to_string(),
            title: "全局 TOML".to_string(),
            path: path.to_string_lossy().to_string(),
            content: String::new(),
            description: String::new(),
            command_preview: String::new(),
            exists: false,
        };

        let service = MiseConfigService::new();
        service
            .save_document(&document, "[tools]\nnode = \"22\"\r\n\r\n")
            .unwrap();

        let saved = std::fs::read_to_string(&path).unwrap();
        assert_eq!(saved, "[tools]\nnode = \"22\"\n");
    }
}
