//! Domain services
//! (`MiseCliService`): tool records, remote-state hydration and environment
//! signals. Every user-facing string matches the Dart implementation.

use crate::models::{
    DashboardToolSummary, EnvironmentSignal, HealthLevel, InlineNotice,
    MiseInstalledToolVersionRef, MiseRemoteToolVersionRef, MiseResolvedExecutableRef,
    MiseSourceRef, ToolCommandAction, ToolProjectImpact, ToolRecord, ToolRemoteState,
    ToolVersionRecord, WindowsShimPathStatus,
};
use crate::process::{MiseProcessApi, MiseProcessError};
use crate::query::MiseQueryApi;
use crate::shellenv::collect_setting_sources;
use crate::version::compare_tool_versions;
use std::cmp::Ordering as CmpOrdering;
use std::sync::Arc;

/// Concrete domain service.
pub struct MiseCliService {
    process: Arc<dyn MiseProcessApi>,
    query: Arc<dyn MiseQueryApi>,
}

impl MiseCliService {
    pub fn new(process: Arc<dyn MiseProcessApi>, query: Arc<dyn MiseQueryApi>) -> Self {
        Self { process, query }
    }

    /// Builds the base tool records from
    /// `mise ls --json`, sorted by display name.
    pub async fn fetch_tools(&self) -> Result<Vec<ToolRecord>, MiseProcessError> {
        let installed = self.query.fetch_installed_tools().await?;
        let mut records: Vec<ToolRecord> = Vec::new();

        for (tool, versions) in installed {
            if versions.is_empty() {
                continue;
            }
            let active = versions
                .iter()
                .find(|version| version.active)
                .cloned()
                .unwrap_or_else(|| versions[0].clone());
            let name = tool_name(&tool);
            let source_label = format_source(active.source.as_ref());

            records.push(ToolRecord {
                id: tool.clone(),
                category: format!("{name} 版本管理"),
                name: name.clone(),
                description: tool_description(&tool),
                active_version: active.version.clone(),
                requested_version: active
                    .requested_version
                    .clone()
                    .unwrap_or_else(|| active.version.clone()),
                source: source_label.clone(),
                strategy: strategy_description(active.source.as_ref()),
                latest_stable_version: "待同步".to_string(),
                latest_preview_version: active.version.clone(),
                installed_versions: versions
                    .iter()
                    .map(|version| ToolVersionRecord {
                        version: version.version.clone(),
                        channel: if version.active {
                            "当前生效"
                        } else {
                            "已安装"
                        }
                        .to_string(),
                        note: installed_note(version),
                        command_preview: use_command_for_source(
                            &tool,
                            &version.version,
                            active.source.as_ref(),
                        ),
                        level: if version.active {
                            HealthLevel::Healthy
                        } else {
                            HealthLevel::Info
                        },
                        is_installed: version.installed,
                        is_active: version.active,
                        is_recommended: false,
                        is_alias: false,
                    })
                    .collect(),
                remote_versions: Vec::new(),
                project_impacts: build_project_impacts(&active),
                quick_actions: build_quick_actions(&tool, &active.version, None, None),
                command_preview: build_command_preview(&tool, &active.version, None, None),
                level: HealthLevel::Info,
                notices: Vec::new(),
                update_version: None,
                remote_state: ToolRemoteState::Pending,
            });
        }

        records.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(records)
    }

    /// Attaches remote candidates, update
    /// suggestions and diagnostic notices to a base tool record.
    pub async fn hydrate_tool_remote_state(&self, tool: ToolRecord) -> ToolRecord {
        let remote_load = self
            .safe_fetch_remote_versions(&tool.id, Some(&tool.active_version))
            .await;
        let windows_shim = self.process.inspect_windows_shim_path().await;
        let mise_exec = self.safe_fetch_mise_executable(&tool.id).await;
        let shell_exec = self.safe_fetch_shell_executable(&tool.id).await;

        let selected = select_remote_candidates(&tool, remote_load.versions);
        let update_version = resolve_update_version(
            &tool.active_version,
            &selected,
            remote_load.latest_stable_version.as_deref(),
        );
        // “最新版本”从已知候选里取最大值:候选列表排除了当前激活版本,
        // 直接取 selected.first 会让已停在最新版的工具显示成次新版本
        // (issue #19 的第二张截图)。
        let resolved_latest_stable = [
            update_version.clone(),
            selected.first().map(|version| version.version.clone()),
            remote_load.latest_stable_version.clone(),
            Some(tool.active_version.clone()),
        ]
        .into_iter()
        .flatten()
        .max_by(|a, b| compare_tool_versions(a, b))
        .unwrap_or_else(|| tool.active_version.clone());
        let resolved_latest_preview = selected
            .last()
            .map(|version| version.version.clone())
            .or(remote_load.latest_stable_version.clone())
            .unwrap_or_else(|| tool.active_version.clone());

        let path_conflict_notice =
            build_path_conflict_notice(&tool.id, mise_exec.as_ref(), shell_exec.as_ref());
        let has_path_conflict = path_conflict_notice.is_some();

        let mut notices: Vec<InlineNotice> = Vec::new();
        if let Some(notice) = remote_load.notice {
            notices.push(notice);
        }
        if windows_shim.is_missing() {
            notices.push(build_windows_shim_path_notice(&tool.name, &windows_shim));
        }
        if let Some(notice) = path_conflict_notice {
            notices.push(notice);
        }

        let source_ref = resolve_source_ref_from_label(&tool.source);
        let remote_versions: Vec<ToolVersionRecord> = selected
            .iter()
            .map(|version| {
                let is_update = update_version.as_deref() == Some(version.version.as_str());
                ToolVersionRecord {
                    version: version.version.clone(),
                    channel: if version.rolling {
                        "滚动版本"
                    } else {
                        "远端版本"
                    }
                    .to_string(),
                    note: remote_note(version, &tool.requested_version),
                    command_preview: if is_update {
                        install_and_use_command_for_source(
                            &tool.id,
                            &version.version,
                            source_ref.as_ref(),
                        )
                    } else {
                        install_command(&tool.id, &version.version)
                    },
                    level: if is_update {
                        HealthLevel::Healthy
                    } else {
                        HealthLevel::Info
                    },
                    is_installed: false,
                    is_active: false,
                    is_recommended: is_update,
                    is_alias: false,
                }
            })
            .collect();

        let quick_actions = build_quick_actions(
            &tool.id,
            &tool.active_version,
            update_version.as_deref(),
            source_ref.as_ref(),
        );
        let command_preview = build_command_preview(
            &tool.id,
            &tool.active_version,
            update_version.as_deref(),
            source_ref.as_ref(),
        );
        let level = if has_path_conflict {
            HealthLevel::Warning
        } else if update_version.is_none() {
            HealthLevel::Info
        } else {
            HealthLevel::Healthy
        };
        let remote_state = if !selected.is_empty() || remote_load.latest_stable_version.is_some() {
            ToolRemoteState::Ready
        } else {
            ToolRemoteState::Unavailable
        };

        tool.with_remote_state(
            resolved_latest_stable,
            resolved_latest_preview,
            remote_versions,
            quick_actions,
            command_preview,
            level,
            notices,
            update_version,
            remote_state,
        )
    }

    pub async fn fetch_environment_signals(&self) -> Vec<EnvironmentSignal> {
        let shell_environment = self.process.inspect_shell_environment().await;

        let outcome = async {
            let current = self.query.fetch_current_tools().await?;
            let environment = self.query.fetch_environment().await?;
            let settings = self.query.fetch_settings().await?;
            Ok::<_, MiseProcessError>((current, environment, settings))
        }
        .await;

        match outcome {
            Ok((current, environment, settings)) => {
                let mut signals: Vec<EnvironmentSignal> = Vec::new();

                if !shell_environment.is_from_shell() {
                    signals.push(EnvironmentSignal {
                        title: "Shell 环境".to_string(),
                        value: "已回退".to_string(),
                        detail: shell_environment
                            .detail
                            .clone()
                            .unwrap_or_else(|| "未能可靠读取登录 shell 环境，已回退到桌面进程环境。PATH 与 JAVA_HOME 判断会更保守，但基础功能仍可继续使用。".to_string()),
                        level: HealthLevel::Info,
                    });
                }

                let active_summary = if current.is_empty() {
                    "当前目录还没有解析出活跃工具。".to_string()
                } else {
                    current
                        .iter()
                        .map(|item| format!("{} {}", item.tool, item.version))
                        .collect::<Vec<_>>()
                        .join(" / ")
                };
                signals.push(EnvironmentSignal {
                    title: "活跃工具链".to_string(),
                    value: format!("{} 个活跃项", current.len()),
                    detail: active_summary,
                    level: if current.is_empty() {
                        HealthLevel::Warning
                    } else {
                        HealthLevel::Healthy
                    },
                });

                let install_entries = environment
                    .get("PATH")
                    .map(|path| {
                        path.split(':')
                            .filter(|entry| {
                                !entry.is_empty() && entry.contains("/.local/share/mise/installs/")
                            })
                            .count()
                    })
                    .unwrap_or(0);
                signals.push(EnvironmentSignal {
                    title: "PATH 导出".to_string(),
                    value: format!("{install_entries} 段路径"),
                    detail: if install_entries == 0 {
                        "mise env -J 没有导出任何安装目录，后续命令解析很可能不稳定。".to_string()
                    } else {
                        format!(
                            "当前 PATH 已注入 {install_entries} 段 mise 安装目录，界面可以据此解释命令来源。"
                        )
                    },
                    level: if install_entries == 0 {
                        HealthLevel::Warning
                    } else {
                        HealthLevel::Healthy
                    },
                });

                let java_home = environment
                    .get("JAVA_HOME")
                    .map(String::as_str)
                    .unwrap_or("");
                signals.push(EnvironmentSignal {
                    title: "JAVA_HOME".to_string(),
                    value: if java_home.is_empty() {
                        "未导出".to_string()
                    } else {
                        "已导出".to_string()
                    },
                    detail: if java_home.is_empty() {
                        "当前环境没有导出 JAVA_HOME，Java 相关构建可能依赖额外 shell 配置。"
                            .to_string()
                    } else {
                        java_home.to_string()
                    },
                    level: if java_home.is_empty() {
                        HealthLevel::Warning
                    } else {
                        HealthLevel::Healthy
                    },
                });

                let sources = collect_setting_sources(&settings);
                signals.push(EnvironmentSignal {
                    title: "配置来源".to_string(),
                    value: if sources.is_empty() {
                        "未发现".to_string()
                    } else {
                        "已读取".to_string()
                    },
                    detail: if sources.is_empty() {
                        "暂时没有从 settings 命令读到显式配置来源，后续会继续补全 config 读取。"
                            .to_string()
                    } else {
                        format!("当前设置来源: {}", sources.join(" / "))
                    },
                    level: HealthLevel::Info,
                });

                signals
            }
            Err(error) => {
                let install_command = self.process.recommended_install_command();
                if error.is_unavailable() {
                    vec![
                        EnvironmentSignal {
                            title: "mise CLI".to_string(),
                            value: "未检测到".to_string(),
                            detail:
                                "当前桌面应用没有找到可执行的 mise 命令，因此无法读取当前环境信息。"
                                    .to_string(),
                            level: HealthLevel::Critical,
                        },
                        EnvironmentSignal {
                            title: "首次安装状态".to_string(),
                            value: "需初始化".to_string(),
                            detail: "这更像首次启动引导场景，不应该继续展示模拟的工具链状态。"
                                .to_string(),
                            level: HealthLevel::Warning,
                        },
                        EnvironmentSignal {
                            title: "下一步".to_string(),
                            value: "先安装 mise".to_string(),
                            detail: format!(
                                "建议先执行 `{install_command}`，然后重新打开应用或点击刷新。"
                            ),
                            level: HealthLevel::Info,
                        },
                        EnvironmentSignal {
                            title: "验证命令".to_string(),
                            value: "mise --version".to_string(),
                            detail:
                                "安装完成后先确认 CLI 能运行，再继续检查 PATH、shim 和项目配置。"
                                    .to_string(),
                            level: HealthLevel::Info,
                        },
                    ]
                } else {
                    vec![
                        EnvironmentSignal {
                            title: "环境信号读取失败".to_string(),
                            value: "暂不可用".to_string(),
                            detail: "这次没有成功从 mise CLI 读取环境信息，请稍后重试。"
                                .to_string(),
                            level: HealthLevel::Warning,
                        },
                        EnvironmentSignal {
                            title: "建议动作".to_string(),
                            value: "重新刷新".to_string(),
                            detail:
                                "可以先点击刷新环境数据；如果仍然失败，再查看错误输出定位问题。"
                                    .to_string(),
                            level: HealthLevel::Info,
                        },
                    ]
                }
            }
        }
    }

    pub async fn fetch_dashboard_tool_summary(&self) -> DashboardToolSummary {
        match self.query.fetch_installed_tools().await {
            Ok(installed) => {
                let active_tool_count = installed
                    .values()
                    .filter(|versions| versions.iter().any(|version| version.active))
                    .count() as u32;
                DashboardToolSummary {
                    active_tool_count,
                    installed_tool_count: installed.len() as u32,
                    command_preview: "mise ls --json\nmise current".to_string(),
                }
            }
            Err(_) => DashboardToolSummary {
                active_tool_count: 0,
                installed_tool_count: 0,
                command_preview: "mise --version".to_string(),
            },
        }
    }

    // -----------------------------------------------------------------------
    // Safe fetch wrappers
    // -----------------------------------------------------------------------

    async fn safe_fetch_remote_versions(
        &self,
        tool: &str,
        active_version: Option<&str>,
    ) -> RemoteLoad {
        if tool == "python" {
            let latest = self
                .safe_fetch_outdated_latest_version(tool, active_version.unwrap_or(""))
                .await;
            let versions = match (&latest, active_version) {
                (Some(latest), Some(active)) if latest != active => {
                    vec![MiseRemoteToolVersionRef {
                        tool: tool.to_string(),
                        version: latest.clone(),
                        rolling: false,
                        created_at: None,
                    }]
                }
                _ => Vec::new(),
            };
            return RemoteLoad {
                versions,
                latest_stable_version: latest,
                notice: None,
            };
        }

        match self.query.fetch_remote_versions(tool).await {
            Ok(versions) => RemoteLoad {
                versions,
                latest_stable_version: None,
                notice: None,
            },
            Err(error) => {
                let fallback_latest = self
                    .safe_fetch_outdated_latest_version(tool, active_version.unwrap_or(""))
                    .await;
                let versions = match (&fallback_latest, active_version) {
                    (Some(latest), Some(active)) if latest != active => {
                        vec![MiseRemoteToolVersionRef {
                            tool: tool.to_string(),
                            version: latest.clone(),
                            rolling: false,
                            created_at: None,
                        }]
                    }
                    _ => Vec::new(),
                };
                let notice = InlineNotice {
                    title: format!("{} 远端目录暂时不可用", tool_name(tool)),
                    message: if fallback_latest.is_none() {
                        "已回退到本地已安装版本视图，当前激活版本和来源信息仍然可靠。可以稍后重试同步远端版本。"
                            .to_string()
                    } else {
                        "直接远端列表暂时不可用，已改用 mise outdated 兜底当前版本线的最新稳定版。"
                            .to_string()
                    },
                    level: HealthLevel::Warning,
                    command_preview: Some(format!("mise ls-remote --json {tool}\n{error}")),
                };
                RemoteLoad {
                    versions,
                    latest_stable_version: fallback_latest,
                    notice: Some(notice),
                }
            }
        }
    }

    /// `mise outdated` fallback for
    /// the newest stable version on the active version line.
    async fn safe_fetch_outdated_latest_version(
        &self,
        tool: &str,
        active_version: &str,
    ) -> Option<String> {
        let outdated = self.query.fetch_outdated().await.ok()?;
        let entry = outdated.get(tool)?.as_object()?;
        let latest = entry
            .get("latest")
            .and_then(|value| value.as_str())
            .map(str::trim)
            .unwrap_or("");

        if !latest.is_empty()
            && compare_tool_versions(latest, active_version) == CmpOrdering::Greater
        {
            Some(latest.to_string())
        } else {
            Some(active_version.to_string())
        }
    }

    async fn safe_fetch_mise_executable(&self, tool: &str) -> Option<MiseResolvedExecutableRef> {
        self.query.fetch_executable(tool).await.ok()
    }

    async fn safe_fetch_shell_executable(&self, tool: &str) -> Option<MiseResolvedExecutableRef> {
        self.query.fetch_shell_executable(tool).await.ok()
    }
}

struct RemoteLoad {
    versions: Vec<MiseRemoteToolVersionRef>,
    latest_stable_version: Option<String>,
    notice: Option<InlineNotice>,
}

// ---------------------------------------------------------------------------
// Remote candidate selection
// ---------------------------------------------------------------------------

fn select_remote_candidates(
    tool: &ToolRecord,
    versions: Vec<MiseRemoteToolVersionRef>,
) -> Vec<MiseRemoteToolVersionRef> {
    let requested_major = leading_major(&tool.requested_version);
    let scoped = filter_remote_candidate_scope(&tool.id, versions, requested_major.as_deref());

    let mut upgrade: Vec<MiseRemoteToolVersionRef> = scoped
        .iter()
        .filter(|version| {
            compare_tool_versions(&version.version, &tool.active_version) == CmpOrdering::Greater
        })
        .cloned()
        .collect();
    if !upgrade.is_empty() {
        upgrade.sort_by(|a, b| compare_tool_versions(&a.version, &b.version));
        return latest_remote_candidates(upgrade);
    }

    let mut installable: Vec<MiseRemoteToolVersionRef> = scoped
        .into_iter()
        .filter(|version| version.version != tool.active_version)
        .collect();
    installable.sort_by(|a, b| compare_tool_versions(&a.version, &b.version));
    latest_remote_candidates(installable)
}

fn filter_remote_candidate_scope(
    tool: &str,
    versions: Vec<MiseRemoteToolVersionRef>,
    requested_major: Option<&str>,
) -> Vec<MiseRemoteToolVersionRef> {
    let non_rolling: Vec<MiseRemoteToolVersionRef> = versions
        .into_iter()
        .filter(|version| !version.rolling)
        .collect();

    if tool == "java" {
        if let Some(major) = requested_major {
            return non_rolling
                .into_iter()
                .filter(|version| {
                    leading_major(&version.version).as_deref() == Some(major)
                        && !is_java_runtime_only_version(&version.version)
                })
                .collect();
        }
    }
    if tool == "flutter" {
        let stables: Vec<MiseRemoteToolVersionRef> = non_rolling
            .iter()
            .filter(|version| version.version.contains("stable"))
            .cloned()
            .collect();
        if !stables.is_empty() {
            return stables;
        }
        return non_rolling;
    }
    if let Some(major) = requested_major {
        let prefix = format!("{major}.");
        return non_rolling
            .into_iter()
            .filter(|version| version.version.starts_with(&prefix))
            .collect();
    }
    non_rolling
}

fn is_java_runtime_only_version(version: &str) -> bool {
    let lowered = version.to_lowercase();
    lowered.contains("-jre") || lowered.contains("+jre")
}

/// The newest handful, newest first.
fn latest_remote_candidates(
    mut versions: Vec<MiseRemoteToolVersionRef>,
) -> Vec<MiseRemoteToolVersionRef> {
    if versions.is_empty() {
        return versions;
    }
    if versions.len() > 4 {
        let cut = versions.len() - 4;
        versions.drain(..cut);
    }
    versions.reverse();
    versions
}

fn resolve_update_version(
    active_version: &str,
    selected: &[MiseRemoteToolVersionRef],
    outdated_latest: Option<&str>,
) -> Option<String> {
    if let Some(latest) = outdated_latest
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        if compare_tool_versions(latest, active_version) == CmpOrdering::Greater {
            return Some(latest.to_string());
        }
    }
    if selected.is_empty() {
        return None;
    }
    let first = &selected[0].version;
    if compare_tool_versions(first, active_version) == CmpOrdering::Greater {
        Some(first.clone())
    } else {
        None
    }
}

/// The first digit run in the input.
fn leading_major(input: &str) -> Option<String> {
    let mut digits: Option<String> = None;
    for ch in input.chars() {
        if ch.is_ascii_digit() {
            digits.get_or_insert_with(String::new).push(ch);
        } else if digits.is_some() {
            break;
        }
    }
    digits
}

// ---------------------------------------------------------------------------
// Copy builders
// ---------------------------------------------------------------------------

fn build_project_impacts(active: &MiseInstalledToolVersionRef) -> Vec<ToolProjectImpact> {
    let Some(source) = active.source.as_ref() else {
        return Vec::new();
    };
    let Some(path) = source.path.as_deref() else {
        return Vec::new();
    };

    let is_global = is_global_mise_config_path(path);
    let project_name = if is_global {
        "全局配置".to_string()
    } else {
        basename(path)
    };
    vec![ToolProjectImpact {
        project_name,
        path: path.to_string(),
        requested_version: active
            .requested_version
            .clone()
            .unwrap_or_else(|| active.version.clone()),
        resolved_version: active.version.clone(),
        reason: if is_global {
            "当前版本来自全局配置文件，未被项目级 mise.toml 覆盖。".to_string()
        } else {
            "当前版本由该配置文件直接声明并在当前工作目录生效。".to_string()
        },
        level: if is_global {
            HealthLevel::Info
        } else {
            HealthLevel::Healthy
        },
    }]
}

fn build_quick_actions(
    tool: &str,
    active_version: &str,
    update_version: Option<&str>,
    source_ref: Option<&MiseSourceRef>,
) -> Vec<ToolCommandAction> {
    let mut actions = Vec::new();
    if let Some(update_version) = update_version {
        actions.push(ToolCommandAction {
            label: "升级到推荐版本".to_string(),
            summary: format!("安装并切换到 {update_version}。"),
            command: install_and_use_command_for_source(tool, update_version, source_ref),
            level: HealthLevel::Healthy,
        });
    }
    actions.push(ToolCommandAction {
        label: "查看当前来源".to_string(),
        summary: "确认当前生效版本和来源文件。".to_string(),
        command: format!("mise ls --json\nmise which {tool}"),
        level: HealthLevel::Info,
    });
    actions.push(ToolCommandAction {
        label: "回看当前版本".to_string(),
        summary: format!("查看 {active_version} 在当前目录的生效状态。"),
        command: format!("mise current {tool}"),
        level: HealthLevel::Info,
    });
    actions
}

fn build_command_preview(
    tool: &str,
    _active_version: &str,
    update_version: Option<&str>,
    source_ref: Option<&MiseSourceRef>,
) -> String {
    let mut lines = vec![format!("mise current {tool}"), "mise ls --json".to_string()];
    if let Some(update_version) = update_version {
        lines.push(install_command(tool, update_version));
        lines.push(use_command_for_source(tool, update_version, source_ref));
    }
    lines.push(format!("mise which {tool}"));
    lines.join("\n")
}

fn install_command(tool: &str, version: &str) -> String {
    format!("mise install {tool}@{version}")
}

fn use_command(tool: &str, version: &str) -> String {
    format!("mise use {tool}@{version}")
}

/// Whether a config path points at the user's global mise config. Matches
/// the stock `~/.config/mise/` location plus any `MISE_CONFIG_DIR` /
/// `XDG_CONFIG_HOME` relocation (issue #22); separators are normalized so
/// Windows paths compare cleanly.
fn is_global_mise_config_path_with(
    path: &str,
    mise_config_dir: Option<&str>,
    xdg_config_home: Option<&str>,
) -> bool {
    let normalized = path.replace('\\', "/").trim_end_matches('/').to_string();
    if normalized.contains("/.config/mise/") {
        return true;
    }
    let override_dir = mise_config_dir
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .or_else(|| {
            xdg_config_home
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(|value| format!("{value}/mise"))
        });
    match override_dir {
        Some(dir) => {
            let dir = dir.replace('\\', "/");
            let dir = dir.trim_end_matches('/');
            normalized.starts_with(&format!("{dir}/"))
        }
        None => false,
    }
}

fn is_global_mise_config_path(path: &str) -> bool {
    is_global_mise_config_path_with(
        path,
        std::env::var("MISE_CONFIG_DIR").ok().as_deref(),
        std::env::var("XDG_CONFIG_HOME").ok().as_deref(),
    )
}

/// A global config source upgrades the command
/// to `mise use --global`.
fn use_command_for_source(tool: &str, version: &str, source: Option<&MiseSourceRef>) -> String {
    let is_global = source
        .and_then(|source| source.path.as_deref())
        .map(is_global_mise_config_path)
        .unwrap_or(false);
    if is_global {
        format!("mise use --global {tool}@{version}")
    } else {
        use_command(tool, version)
    }
}

fn install_and_use_command_for_source(
    tool: &str,
    version: &str,
    source_ref: Option<&MiseSourceRef>,
) -> String {
    format!(
        "{}\n{}",
        install_command(tool, version),
        use_command_for_source(tool, version, source_ref)
    )
}

fn format_source(source: Option<&MiseSourceRef>) -> String {
    let Some(source) = source else {
        return "未知".to_string();
    };
    if source.source_type == "mise.toml" {
        let is_global = source
            .path
            .as_deref()
            .map(is_global_mise_config_path)
            .unwrap_or(false);
        if is_global {
            return "全局".to_string();
        }
        return "项目".to_string();
    }
    source.source_type.clone()
}

fn resolve_source_ref_from_label(label: &str) -> Option<MiseSourceRef> {
    match label {
        "全局" => Some(MiseSourceRef {
            source_type: "mise.toml".to_string(),
            path: Some("/.config/mise/config.toml".to_string()),
        }),
        "项目" => Some(MiseSourceRef {
            source_type: "mise.toml".to_string(),
            path: Some("/workspace/mise.toml".to_string()),
        }),
        _ => None,
    }
}

fn strategy_description(source: Option<&MiseSourceRef>) -> String {
    let Some(source) = source else {
        return "当前版本来自本地已安装列表，但还没有显式来源信息。".to_string();
    };
    let is_global = source
        .path
        .as_deref()
        .map(is_global_mise_config_path)
        .unwrap_or(false);
    if is_global {
        "当前版本由全局 config.toml 或全局 mise.toml 决定，项目未覆盖时会直接继承。".to_string()
    } else {
        "当前版本由项目级 mise.toml 决定，优先级高于全局默认版本。".to_string()
    }
}

fn installed_note(version: &MiseInstalledToolVersionRef) -> String {
    if version.active {
        return "这是当前工作目录实际生效的版本。".to_string();
    }
    if let Some(path) = version
        .source
        .as_ref()
        .and_then(|source| source.path.as_deref())
    {
        return format!("已安装，可在需要时切换；最近一次来源文件来自 {path}.");
    }
    "已安装但当前未激活。".to_string()
}

fn remote_note(version: &MiseRemoteToolVersionRef, requested_version: &str) -> String {
    let _ = version;
    format!("远端可用版本，可根据当前请求版本 {requested_version} 决定是否安装。")
}

fn tool_name(tool: &str) -> String {
    match tool {
        "go" => "Go".to_string(),
        "java" => "Java".to_string(),
        "python" => "Python".to_string(),
        "flutter" => "Flutter".to_string(),
        _ => {
            let mut chars = tool.chars();
            match chars.next() {
                Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
                None => tool.to_string(),
            }
        }
    }
}

fn tool_description(tool: &str) -> String {
    match tool {
        "go" => "用于本地后端与 CLI 工具链构建，通常由全局默认版本托底。".to_string(),
        "java" => "需要关注版本与发行版组合，尤其适合在界面中直观看来源。".to_string(),
        "python" => "常用于脚本、工具链和数据处理，项目覆盖关系很容易产生分歧。".to_string(),
        "flutter" => "当前项目的核心工具包，最需要明确显示项目级锁定与实际安装版本。".to_string(),
        _ => "通过 mise 管理的本地开发工具版本。".to_string(),
    }
}

fn basename(path: &str) -> String {
    let trimmed = path.trim_end_matches('/');
    trimmed.rsplit('/').next().unwrap_or(trimmed).to_string()
}

// ---------------------------------------------------------------------------
// Diagnostic notices
// ---------------------------------------------------------------------------

fn build_path_conflict_notice(
    tool: &str,
    mise_exec: Option<&MiseResolvedExecutableRef>,
    shell_exec: Option<&MiseResolvedExecutableRef>,
) -> Option<InlineNotice> {
    let mise_path = mise_exec.and_then(|reference| reference.resolved_path());
    let shell_path = shell_exec.and_then(|reference| reference.resolved_path());

    let (Some(mise_path), Some(shell_path)) = (mise_path, shell_path) else {
        return None;
    };
    if mise_path == shell_path {
        return None;
    }

    let owner = runtime_owner_label(&shell_path);
    let owner_sentence = owner
        .map(|owner| format!(" 这更像 `{owner}` 抢在了 mise 前面。"))
        .unwrap_or_default();
    Some(InlineNotice {
        title: format!("{} 当前 shell 仍命中其他版本管理器", tool_name(tool)),
        message: format!(
            "mise 解析到的是 `{mise_path}`，但当前 shell 实际执行的是 `{shell_path}`。{owner_sentence} 这不是安装失败，而是 PATH 优先级冲突。"
        ),
        level: HealthLevel::Warning,
        command_preview: Some(format!(
            "mise current {tool}\nmise which {tool}\nwhich {tool}\necho $PATH"
        )),
    })
}

fn runtime_owner_label(path: &str) -> Option<&'static str> {
    if path.contains("/.nvm/") {
        Some("nvm")
    } else if path.contains("/.volta/") {
        Some("Volta")
    } else if path.contains("/.asdf/") {
        Some("asdf")
    } else if path.contains("/.local/share/fnm/") {
        Some("fnm")
    } else {
        None
    }
}

fn build_windows_shim_path_notice(tool_name: &str, status: &WindowsShimPathStatus) -> InlineNotice {
    InlineNotice {
        title: "检测到 Windows 终端尚未接入 mise shims".to_string(),
        message: status.detail.clone().unwrap_or_else(|| {
            format!(
                "{tool_name} 已由 mise 管理，但新的 cmd / PowerShell 会话里还不能直接调用。执行下面的命令后，重新打开终端即可生效。"
            )
        }),
        level: HealthLevel::Warning,
        command_preview: status.command_preview.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{
        MiseCurrentToolRef, ShellEnvironmentLoadResult, ShellEnvironmentSource,
        WindowsShimPathSource,
    };
    use crate::process::MiseCommandRequest;
    use crate::process::MiseProcessResult;
    use std::collections::{BTreeMap, HashMap};

    // -------------------------------------------------------------------
    // Fakes
    // -------------------------------------------------------------------

    #[derive(Clone)]
    struct FakeProcess {
        shell_environment: ShellEnvironmentLoadResult,
        windows_shim: WindowsShimPathStatus,
    }

    impl Default for FakeProcess {
        fn default() -> Self {
            Self {
                shell_environment: ShellEnvironmentLoadResult::fallback(
                    "未能可靠读取登录 shell 环境，已回退到桌面进程环境。",
                ),
                windows_shim: WindowsShimPathStatus::unsupported(),
            }
        }
    }

    #[async_trait::async_trait]
    impl MiseProcessApi for FakeProcess {
        async fn run(
            &self,
            _request: &MiseCommandRequest,
        ) -> Result<MiseProcessResult, MiseProcessError> {
            Err(MiseProcessError::new(
                "Unable to launch mise CLI from the desktop app.",
                String::new(),
                -1,
            ))
        }

        async fn run_shell_capture(
            &self,
            _script: &str,
        ) -> Result<MiseProcessResult, MiseProcessError> {
            Err(MiseProcessError::new(
                "shell capture unavailable",
                String::new(),
                -1,
            ))
        }

        async fn resolve_executable_path(&self) -> String {
            "mise".to_string()
        }

        async fn inspect_shell_environment(&self) -> ShellEnvironmentLoadResult {
            self.shell_environment.clone()
        }

        async fn inspect_windows_shim_path(&self) -> WindowsShimPathStatus {
            self.windows_shim.clone()
        }

        fn configured_executable_path(&self) -> Option<String> {
            None
        }
    }

    struct FakeQuery {
        installed: BTreeMap<String, Vec<MiseInstalledToolVersionRef>>,
        current: Vec<MiseCurrentToolRef>,
        environment: HashMap<String, String>,
        settings: serde_json::Value,
        remote: Option<Vec<MiseRemoteToolVersionRef>>,
        outdated: Option<BTreeMap<String, serde_json::Value>>,
    }

    impl FakeQuery {
        fn installed(entries: Vec<MiseInstalledToolVersionRef>) -> Self {
            let mut installed = BTreeMap::new();
            for entry in entries {
                installed
                    .entry(entry.tool.clone())
                    .or_insert_with(Vec::new)
                    .push(entry);
            }
            Self {
                installed,
                current: Vec::new(),
                environment: HashMap::new(),
                settings: serde_json::json!({}),
                remote: None,
                outdated: None,
            }
        }
    }

    fn installed_ref(
        tool: &str,
        version: &str,
        active: bool,
        requested: Option<&str>,
        source: Option<MiseSourceRef>,
    ) -> MiseInstalledToolVersionRef {
        MiseInstalledToolVersionRef {
            tool: tool.to_string(),
            version: version.to_string(),
            installed: true,
            active,
            requested_version: requested.map(str::to_string),
            install_path: None,
            source,
        }
    }

    fn remote_ref(tool: &str, version: &str) -> MiseRemoteToolVersionRef {
        MiseRemoteToolVersionRef {
            tool: tool.to_string(),
            version: version.to_string(),
            rolling: false,
            created_at: None,
        }
    }

    #[async_trait::async_trait]
    impl MiseQueryApi for FakeQuery {
        async fn fetch_installed_tools(
            &self,
        ) -> Result<BTreeMap<String, Vec<MiseInstalledToolVersionRef>>, MiseProcessError> {
            Ok(self.installed.clone())
        }

        async fn fetch_installed_tools_in(
            &self,
            _working_directory: &str,
        ) -> Result<BTreeMap<String, Vec<MiseInstalledToolVersionRef>>, MiseProcessError> {
            Ok(self.installed.clone())
        }

        async fn fetch_current_tools(&self) -> Result<Vec<MiseCurrentToolRef>, MiseProcessError> {
            Ok(self.current.clone())
        }

        async fn fetch_remote_versions(
            &self,
            tool: &str,
        ) -> Result<Vec<MiseRemoteToolVersionRef>, MiseProcessError> {
            match &self.remote {
                Some(versions) => Ok(versions
                    .iter()
                    .filter(|version| version.tool == tool)
                    .cloned()
                    .collect()),
                None => Err(MiseProcessError::new(
                    "mise command failed with exit code 1",
                    "no such tool".to_string(),
                    1,
                )),
            }
        }

        async fn fetch_outdated(
            &self,
        ) -> Result<BTreeMap<String, serde_json::Value>, MiseProcessError> {
            match &self.outdated {
                Some(outdated) => Ok(outdated.clone()),
                None => Err(MiseProcessError::new(
                    "mise command failed with exit code 1",
                    String::new(),
                    1,
                )),
            }
        }

        async fn fetch_settings(&self) -> Result<serde_json::Value, MiseProcessError> {
            Ok(self.settings.clone())
        }

        async fn fetch_environment(&self) -> Result<HashMap<String, String>, MiseProcessError> {
            Ok(self.environment.clone())
        }

        async fn fetch_executable(
            &self,
            subject: &str,
        ) -> Result<MiseResolvedExecutableRef, MiseProcessError> {
            Err(MiseProcessError::new(
                format!("mise command failed with exit code 1 ({subject})"),
                String::new(),
                1,
            ))
        }

        async fn fetch_shell_executable(
            &self,
            subject: &str,
        ) -> Result<MiseResolvedExecutableRef, MiseProcessError> {
            Err(MiseProcessError::new(
                format!("shell capture unavailable ({subject})"),
                String::new(),
                1,
            ))
        }
    }

    fn service(process: FakeProcess, query: FakeQuery) -> MiseCliService {
        MiseCliService::new(Arc::new(process), Arc::new(query))
    }

    fn global_source() -> MiseSourceRef {
        MiseSourceRef {
            source_type: "mise.toml".to_string(),
            path: Some("/Users/demo/.config/mise/config.toml".to_string()),
        }
    }

    // -------------------------------------------------------------------
    // Ported Dart tests
    // -------------------------------------------------------------------

    #[tokio::test]
    async fn adds_a_gentle_fallback_signal_when_shell_environment_falls_back() {
        let mut query = FakeQuery::installed(vec![installed_ref(
            "node",
            "20.16.0",
            true,
            Some("node@20"),
            Some(global_source()),
        )]);
        query.current = vec![MiseCurrentToolRef {
            tool: "node".to_string(),
            version: "20.16.0".to_string(),
            raw_line: "node 20.16.0".to_string(),
        }];
        query.environment.insert(
            "PATH".to_string(),
            "/Users/demo/.local/share/mise/installs/node/20.16.0/bin:/usr/bin".to_string(),
        );
        query.environment.insert(
            "JAVA_HOME".to_string(),
            "/Users/demo/.local/share/mise/installs/java/temurin-21".to_string(),
        );
        query.settings = serde_json::json!({
            "settings": {
                "idiomatic_version_file_enable": {
                    "source": "~/.config/mise/config.toml"
                }
            }
        });

        let signals = service(FakeProcess::default(), query)
            .fetch_environment_signals()
            .await;

        assert_eq!(signals[0].title, "Shell 环境");
        assert_eq!(signals[0].value, "已回退");
        assert_eq!(signals[0].level, HealthLevel::Info);
        assert!(signals[0].detail.contains("已回退到桌面进程环境"));
        assert!(signals
            .iter()
            .any(|signal| signal.title == "活跃工具链" && signal.value == "1 个活跃项"));
        assert!(signals
            .iter()
            .any(|signal| signal.title == "PATH 导出" && signal.value == "1 段路径"));
        assert!(signals
            .iter()
            .any(|signal| signal.title == "JAVA_HOME" && signal.value == "已导出"));
        assert!(signals
            .iter()
            .any(|signal| signal.title == "配置来源" && signal.value == "已读取"));
    }

    #[tokio::test]
    async fn reports_the_mise_cli_as_unavailable_with_install_guidance() {
        let mut query = FakeQuery::installed(vec![]);
        query.installed.clear();
        // Simulate a totally unavailable CLI: current/env/settings all fail
        // with the launch failure message.
        struct FailingQuery;
        #[async_trait::async_trait]
        impl MiseQueryApi for FailingQuery {
            async fn fetch_installed_tools(
                &self,
            ) -> Result<BTreeMap<String, Vec<MiseInstalledToolVersionRef>>, MiseProcessError>
            {
                Err(MiseProcessError::new(
                    "Unable to launch mise CLI from the desktop app.",
                    "no such file or directory".to_string(),
                    -1,
                ))
            }
            async fn fetch_installed_tools_in(
                &self,
                _working_directory: &str,
            ) -> Result<BTreeMap<String, Vec<MiseInstalledToolVersionRef>>, MiseProcessError>
            {
                Err(MiseProcessError::new(
                    "Unable to launch mise CLI from the desktop app.",
                    "no such file or directory".to_string(),
                    -1,
                ))
            }
            async fn fetch_current_tools(
                &self,
            ) -> Result<Vec<MiseCurrentToolRef>, MiseProcessError> {
                Err(MiseProcessError::new(
                    "Unable to launch mise CLI from the desktop app.",
                    String::new(),
                    -1,
                ))
            }
            async fn fetch_remote_versions(
                &self,
                _tool: &str,
            ) -> Result<Vec<MiseRemoteToolVersionRef>, MiseProcessError> {
                Err(MiseProcessError::new("unavailable", String::new(), -1))
            }
            async fn fetch_outdated(
                &self,
            ) -> Result<BTreeMap<String, serde_json::Value>, MiseProcessError> {
                Err(MiseProcessError::new("unavailable", String::new(), -1))
            }
            async fn fetch_settings(&self) -> Result<serde_json::Value, MiseProcessError> {
                Err(MiseProcessError::new("unavailable", String::new(), -1))
            }
            async fn fetch_environment(&self) -> Result<HashMap<String, String>, MiseProcessError> {
                Err(MiseProcessError::new("unavailable", String::new(), -1))
            }
            async fn fetch_executable(
                &self,
                _subject: &str,
            ) -> Result<MiseResolvedExecutableRef, MiseProcessError> {
                Err(MiseProcessError::new("unavailable", String::new(), -1))
            }
            async fn fetch_shell_executable(
                &self,
                _subject: &str,
            ) -> Result<MiseResolvedExecutableRef, MiseProcessError> {
                Err(MiseProcessError::new("unavailable", String::new(), -1))
            }
        }

        let signals = MiseCliService::new(Arc::new(FakeProcess::default()), Arc::new(FailingQuery))
            .fetch_environment_signals()
            .await;

        assert_eq!(signals[0].title, "mise CLI");
        assert_eq!(signals[0].value, "未检测到");
        assert_eq!(signals[0].level, HealthLevel::Critical);
        assert!(signals.iter().any(|signal| signal.title == "下一步"
            && signal
                .detail
                .contains(crate::shellenv::recommended_mise_install_command())));
        assert!(signals
            .iter()
            .any(|signal| signal.title == "验证命令" && signal.value == "mise --version"));
    }

    #[tokio::test]
    async fn prefers_newer_java_vendor_versions_over_older_plain_versions() {
        let query = FakeQuery::installed(vec![installed_ref(
            "java",
            "temurin-21.0.10+7.0.LTS",
            true,
            Some("java@21"),
            Some(global_source()),
        )]);
        let process = FakeProcess {
            windows_shim: WindowsShimPathStatus::unsupported(),
            ..FakeProcess::default()
        };

        let base = service(process.clone(), query)
            .fetch_tools()
            .await
            .expect("fetch tools");
        assert_eq!(base.len(), 1);
        let tool = base.into_iter().next().unwrap();

        // Provide the java remote listing for hydration.
        let query = FakeQuery {
            remote: Some(vec![
                remote_ref("java", "21.0.2"),
                remote_ref("java", "temurin-21.0.11+9.0.LTS-jre"),
                remote_ref("java", "zulu-21.44.17-jre"),
                remote_ref("java", "temurin-21.0.11+9.0.LTS"),
                remote_ref("java", "temurin-22.0.1+8"),
            ]),
            ..FakeQuery::installed(vec![])
        };
        let hydrated = service(process, query)
            .hydrate_tool_remote_state(tool)
            .await;

        assert_eq!(
            hydrated.update_version.as_deref(),
            Some("temurin-21.0.11+9.0.LTS")
        );
        assert_eq!(hydrated.latest_stable_version, "temurin-21.0.11+9.0.LTS");
        assert_eq!(
            hydrated.remote_versions.first().map(|v| v.version.as_str()),
            Some("temurin-21.0.11+9.0.LTS")
        );
    }

    /// issue #19:候选列表排除了激活版本,已停在最新版时“最新版本”不能再
    /// 显示成次新版本。flutter 远端还混着 v 前缀旧 tag(#21)。
    #[tokio::test]
    async fn latest_stable_stays_on_active_version_when_already_latest() {
        let query = FakeQuery::installed(vec![installed_ref(
            "flutter",
            "3.50.3",
            true,
            Some("flutter@3.50.3"),
            Some(global_source()),
        )]);
        let base = service(FakeProcess::default(), query)
            .fetch_tools()
            .await
            .expect("fetch tools");
        let tool = base.into_iter().next().unwrap();

        let query = FakeQuery {
            remote: Some(vec![
                remote_ref("flutter", "v1.12.13+hotfix.9"),
                remote_ref("flutter", "3.44.8"),
                remote_ref("flutter", "3.50.2"),
                remote_ref("flutter", "3.50.3"),
            ]),
            ..FakeQuery::installed(vec![])
        };
        let hydrated = service(FakeProcess::default(), query)
            .hydrate_tool_remote_state(tool)
            .await;

        assert_eq!(hydrated.latest_stable_version, "3.50.3");
        assert_eq!(hydrated.update_version, None);
        assert_eq!(
            hydrated.remote_versions.first().map(|v| v.version.as_str()),
            Some("3.50.2")
        );
        assert!(!hydrated
            .remote_versions
            .iter()
            .any(|version| version.version.to_lowercase().contains("jre")));
    }

    #[tokio::test]
    async fn adds_a_windows_shim_path_notice_when_shims_are_missing_from_path() {
        let query = FakeQuery::installed(vec![installed_ref(
            "go",
            "1.26.3",
            true,
            Some("go@1.26"),
            None,
        )]);
        let process = FakeProcess {
            windows_shim: WindowsShimPathStatus::missing(
                Some("C:\\Users\\demo\\AppData\\Local\\mise\\shims".to_string()),
                "当前系统 PATH 里还没有 mise shims 目录。".to_string(),
                Some("$shimDir = \"C:\\Users\\demo\\AppData\\Local\\mise\\shims\"".to_string()),
            ),
            ..FakeProcess::default()
        };

        let base = service(process.clone(), query)
            .fetch_tools()
            .await
            .expect("fetch tools");
        let tool = base.into_iter().next().unwrap();

        let hydrated = service(
            process,
            FakeQuery {
                remote: Some(vec![remote_ref("go", "1.26.3")]),
                ..FakeQuery::installed(vec![])
            },
        )
        .hydrate_tool_remote_state(tool)
        .await;

        let shim_notice = hydrated
            .notices
            .iter()
            .find(|notice| notice.title.contains("Windows 终端尚未接入 mise shims"))
            .expect("expected the shim notice");
        assert!(shim_notice
            .command_preview
            .as_deref()
            .unwrap_or_default()
            .contains("mise\\shims"));
        assert_eq!(shim_notice.level, HealthLevel::Warning);
    }

    #[tokio::test]
    async fn keeps_maven_quiet_when_the_active_version_is_already_newest() {
        let query = FakeQuery::installed(vec![installed_ref(
            "maven",
            "3.9.11",
            true,
            Some("maven@3.9"),
            None,
        )]);
        let process = FakeProcess::default();
        let base = service(process.clone(), query)
            .fetch_tools()
            .await
            .expect("fetch tools");
        let tool = base.into_iter().next().unwrap();

        let hydrated = service(
            process,
            FakeQuery {
                remote: Some(vec![
                    remote_ref("maven", "3.9.9"),
                    remote_ref("maven", "3.9.10"),
                    remote_ref("maven", "3.9.11"),
                ]),
                ..FakeQuery::installed(vec![])
            },
        )
        .hydrate_tool_remote_state(tool)
        .await;

        assert_eq!(hydrated.update_version, None);
        assert_eq!(hydrated.remote_state, ToolRemoteState::Ready);
        let versions: Vec<&str> = hydrated
            .remote_versions
            .iter()
            .map(|version| version.version.as_str())
            .collect();
        assert!(versions.contains(&"3.9.10"));
        assert!(versions.contains(&"3.9.9"));
        assert!(!versions.contains(&"3.9.11"));
    }

    /// Falls back to non-stable flutter candidates when no stable suffix
    /// exists.
    #[tokio::test]
    async fn falls_back_to_non_stable_flutter_candidates_when_no_stable_suffix_exists() {
        let query = FakeQuery::installed(vec![installed_ref(
            "flutter",
            "3.35.6",
            true,
            Some("flutter@3.35"),
            None,
        )]);
        let process = FakeProcess::default();
        let base = service(process.clone(), query)
            .fetch_tools()
            .await
            .expect("fetch tools");
        let tool = base.into_iter().next().unwrap();

        let hydrated = service(
            process,
            FakeQuery {
                remote: Some(vec![
                    remote_ref("flutter", "3.32.8"),
                    remote_ref("flutter", "3.35.5"),
                    remote_ref("flutter", "3.35.6"),
                ]),
                ..FakeQuery::installed(vec![])
            },
        )
        .hydrate_tool_remote_state(tool)
        .await;

        assert_eq!(hydrated.update_version, None);
        assert_eq!(hydrated.remote_state, ToolRemoteState::Ready);
        let versions: Vec<&str> = hydrated
            .remote_versions
            .iter()
            .map(|version| version.version.as_str())
            .collect();
        assert!(versions.contains(&"3.35.5"));
        assert!(versions.contains(&"3.32.8"));
    }

    // -------------------------------------------------------------------
    // Pure helper coverage
    // -------------------------------------------------------------------

    #[test]
    fn leading_major_extracts_first_digit_run() {
        assert_eq!(leading_major("java@21").as_deref(), Some("21"));
        assert_eq!(
            leading_major("temurin-21.0.10+7.0.LTS").as_deref(),
            Some("21")
        );
        assert_eq!(leading_major("none"), None);
    }

    #[test]
    fn format_source_maps_global_and_project_labels() {
        assert_eq!(format_source(Some(&global_source())), "全局");
        let project = MiseSourceRef {
            source_type: "mise.toml".to_string(),
            path: Some("/workspace/mise.toml".to_string()),
        };
        assert_eq!(format_source(Some(&project)), "项目");
        let other = MiseSourceRef {
            source_type: " idiomatic".to_string(),
            path: None,
        };
        assert_eq!(format_source(Some(&other)), " idiomatic");
        assert_eq!(format_source(None), "未知");
    }

    /// issue #22:全局来源判定要跟随 MISE_CONFIG_DIR / XDG_CONFIG_HOME 搬迁。
    #[test]
    fn global_config_path_detection_follows_xdg_relocations() {
        use super::is_global_mise_config_path_with as is_global;
        // 默认位置(含 Windows 反斜杠形态)。
        assert!(is_global(
            "/Users/demo/.config/mise/config.toml",
            None,
            None
        ));
        assert!(is_global(
            "C:\\Users\\demo\\.config\\mise\\config.toml",
            None,
            None
        ));
        assert!(!is_global("/workspaces/app/mise.toml", None, None));
        // 搬迁后的目录:目录内任意文件都算全局(含 config.*.toml 环境变体)。
        assert!(is_global("/xdg/mise/config.toml", None, Some("/xdg")));
        assert!(is_global(
            "/xdg/mise/config.staging.toml",
            None,
            Some("/xdg")
        ));
        assert!(is_global(
            "D:\\mise-conf\\config.toml",
            Some("D:\\mise-conf"),
            None
        ));
        // 未设置 override 时不误伤同形目录。
        assert!(!is_global("/xdg/mise/config.toml", None, None));
        // 空串视同未设置。
        assert!(!is_global("/opt/mise/config.toml", Some("  "), Some("")));
    }

    #[test]
    fn windows_shim_notice_uses_status_detail_when_present() {
        let status = WindowsShimPathStatus::missing(
            None,
            "当前还没法确认 Windows 终端是否已经接入 mise。",
            Some("mise reshim".to_string()),
        );
        let notice = build_windows_shim_path_notice("Go", &status);
        assert_eq!(notice.title, "检测到 Windows 终端尚未接入 mise shims");
        assert_eq!(
            notice.message,
            "当前还没法确认 Windows 终端是否已经接入 mise。"
        );
        assert_eq!(notice.command_preview.as_deref(), Some("mise reshim"));
    }

    #[test]
    fn path_conflict_notice_requires_both_paths() {
        let mise_ref = MiseResolvedExecutableRef {
            subject: "node".to_string(),
            command: "mise which node".to_string(),
            exit_code: 0,
            stdout: "/Users/demo/.local/share/mise/shims/node".to_string(),
            stderr: String::new(),
        };
        let shell_ref = MiseResolvedExecutableRef {
            subject: "node".to_string(),
            command: "command -v node".to_string(),
            exit_code: 0,
            stdout: "/Users/demo/.nvm/versions/node/v20/bin/node".to_string(),
            stderr: String::new(),
        };

        let notice = build_path_conflict_notice("node", Some(&mise_ref), Some(&shell_ref))
            .expect("conflict expected");
        assert!(notice.title.contains("当前 shell 仍命中其他版本管理器"));
        assert!(notice.message.contains("nvm"));
        assert!(notice.message.contains("PATH 优先级冲突"));

        assert!(build_path_conflict_notice("node", Some(&mise_ref), None).is_none());
        assert!(build_path_conflict_notice("node", Some(&mise_ref), Some(&mise_ref)).is_none());
    }

    #[test]
    fn unsupported_shell_source_is_not_from_shell() {
        let unsupported = ShellEnvironmentLoadResult {
            source: ShellEnvironmentSource::Unsupported,
            environment: None,
            detail: None,
        };
        assert!(!unsupported.is_from_shell());
    }

    #[test]
    fn windows_shim_source_enum_covers_missing_check() {
        let status = WindowsShimPathStatus::missing(None, "missing", None);
        assert!(status.is_missing());
        assert_eq!(status.source, WindowsShimPathSource::Missing);
    }

    #[test]
    fn tool_name_capitalizes_unknown_tools() {
        assert_eq!(tool_name("maven"), "Maven");
        assert_eq!(tool_name("go"), "Go");
        assert_eq!(tool_name(""), "");
    }
}
