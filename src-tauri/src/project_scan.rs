//! Port of `lib/services/project_scan_service.dart` (`LiveProjectScanService`).
//!
//! BFS-scans every enabled scan root for mise workspace configs
//! (`mise.toml`, local variants, `.tool-versions`, single-tool version
//! files), then builds a `ProjectRecord` per workspace with tool bindings
//! resolved against `mise ls --json` executed *inside* the workspace.

use crate::models::{
    HealthLevel, MiseInstalledToolVersionRef, ProjectRecord, ProjectToolBinding,
    ScanDirectoryRecord,
};
use crate::process::MiseProcessError;
use crate::query::MiseQueryApi;
use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;

const WORKSPACE_CONFIG_NAMES: &[&str] = &["mise.toml", ".mise.local.toml", "mise.local.toml"];
const TOOL_VERSIONS_FILE_NAME: &str = ".tool-versions";
const SINGLE_TOOL_VERSION_FILES: &[(&str, &str)] = &[
    (".node-version", "node"),
    (".nvmrc", "node"),
    (".python-version", "python"),
    (".ruby-version", "ruby"),
    (".java-version", "java"),
    (".go-version", "go"),
    (".terraform-version", "terraform"),
];
const IGNORED_DIRECTORIES: &[&str] = &[
    ".git",
    ".dart_tool",
    ".idea",
    ".vscode",
    "build",
    "dist",
    "node_modules",
];

/// One discovered workspace: its directory, the first config path, and every
/// config path found (`_DiscoveredProjectConfig`).
#[derive(Debug, Clone)]
struct DiscoveredProjectConfig {
    directory_path: String,
    primary_path: String,
    paths: Vec<String>,
}

pub struct LocalProjectScan {
    query: Arc<dyn MiseQueryApi>,
    max_depth: usize,
    max_directories_per_root: usize,
    max_projects_per_root: usize,
    global_config_path_override: Option<String>,
}

impl LocalProjectScan {
    pub fn new(query: Arc<dyn MiseQueryApi>) -> Self {
        Self {
            query,
            max_depth: 3,
            max_directories_per_root: 240,
            max_projects_per_root: 80,
            global_config_path_override: None,
        }
    }

    /// Test seam for the global config path (Dart injects nothing but tests
    /// need hermetic reads).
    #[allow(dead_code)] // DI seam: used by tests
    pub fn with_global_config_path(mut self, path: impl Into<String>) -> Self {
        self.global_config_path_override = Some(path.into());
        self
    }

    /// Port of `fetchProjects`. All failures degrade to empty output or
    /// per-project skips, mirroring the Dart try/catch layers.
    pub async fn fetch_projects(&self, directories: &[ScanDirectoryRecord]) -> Vec<ProjectRecord> {
        let active_directories: Vec<&ScanDirectoryRecord> = directories
            .iter()
            .filter(|directory| directory.enabled)
            .collect();
        let collapsed = collapse_overlapping_roots(&active_directories);
        if collapsed.is_empty() {
            return Vec::new();
        }

        let global_config = read_file_if_exists(&self.global_config_path()).unwrap_or_default();
        let mut projects_by_path: HashMap<String, ProjectRecord> = HashMap::new();

        for directory in &collapsed {
            let configs = self.discover_workspace_configs(&directory.path);
            for config in configs {
                let project = self
                    .build_project_record(&config, &directory.path, &global_config)
                    .await;
                if let Some(project) = project {
                    projects_by_path
                        .entry(project.path.clone())
                        .or_insert(project);
                }
            }
        }

        let mut projects: Vec<ProjectRecord> = projects_by_path.into_values().collect();
        projects.sort_by(|a, b| {
            b.override_count()
                .cmp(&a.override_count())
                .then_with(|| a.path.to_lowercase().cmp(&b.path.to_lowercase()))
        });
        projects
    }

    /// Port of `_discoverWorkspaceConfigs`: bounded BFS over the root.
    fn discover_workspace_configs(&self, root_path: &str) -> Vec<DiscoveredProjectConfig> {
        let root_directory = PathBuf::from(root_path);
        if !root_directory.is_dir() {
            return Vec::new();
        }

        let mut queue: VecDeque<(PathBuf, usize)> = VecDeque::new();
        queue.push_back((root_directory, 0));
        let mut visited: BTreeSet<PathBuf> = BTreeSet::new();
        let mut discovered: HashMap<String, DiscoveredProjectConfig> = HashMap::new();

        while !queue.is_empty() && visited.len() < self.max_directories_per_root {
            let Some((directory, depth)) = queue.pop_front() else {
                break;
            };
            if !visited.insert(directory.clone()) {
                continue;
            }

            if let Some(config) = discover_project_config(&directory) {
                discovered.insert(config.directory_path.clone(), config);
                if discovered.len() >= self.max_projects_per_root {
                    break;
                }
            }

            if depth >= self.max_depth {
                continue;
            }

            // Dart lists children with followLinks:false — std::fs
            // `file_type()` on a DirEntry does not follow symlinks either.
            let mut children: Vec<PathBuf> = std::fs::read_dir(&directory)
                .map(|entries| {
                    entries
                        .flatten()
                        .filter(|entry| {
                            entry
                                .file_type()
                                .map(|file_type| file_type.is_dir())
                                .unwrap_or(false)
                        })
                        .filter(|entry| {
                            let basename = entry.file_name().to_string_lossy().to_string();
                            !basename.starts_with('.')
                                && !IGNORED_DIRECTORIES.contains(&basename.as_str())
                        })
                        .map(|entry| entry.path())
                        .collect()
                })
                .unwrap_or_default();

            children.sort_by_key(|path| path.to_string_lossy().to_lowercase());
            for child in children {
                queue.push_back((child, depth + 1));
            }
        }

        let mut ordered: Vec<DiscoveredProjectConfig> = discovered.into_values().collect();
        ordered.sort_by(|a, b| {
            a.directory_path
                .to_lowercase()
                .cmp(&b.directory_path.to_lowercase())
        });
        ordered
    }

    /// Port of `_buildProjectRecord`. `None` mirrors the Dart catch/skip.
    async fn build_project_record(
        &self,
        config: &DiscoveredProjectConfig,
        scan_root_path: &str,
        global_config: &str,
    ) -> Option<ProjectRecord> {
        let workspace_path = &config.directory_path;
        let mut project_contents: BTreeMap<String, String> = BTreeMap::new();
        for path in &config.paths {
            if let Some(content) = read_file_if_exists(path) {
                project_contents.insert(path.clone(), content);
            }
        }
        if project_contents.is_empty() {
            return None;
        }

        let project_assignments = parse_project_assignments(&project_contents);
        let project_sources = parse_project_assignment_sources(&project_contents);
        let global_assignments = parse_assignments(
            extract_section(
                Some(global_config).filter(|content| !content.trim().is_empty()),
                "tools",
            )
            .as_deref(),
        );
        let mut preview_lines = vec!["mise current".to_string(), "mise ls --json".to_string()];
        preview_lines.extend(config.paths.iter().map(|path| format!("cat {path}")));
        let command_preview = preview_lines.join("\n");

        let mut installed_tools: BTreeMap<String, Vec<MiseInstalledToolVersionRef>> =
            BTreeMap::new();
        let mut scan_issue: Option<String> = None;
        match self.query.fetch_installed_tools_in(workspace_path).await {
            Ok(tools) => installed_tools = tools,
            Err(error) => scan_issue = Some(describe_scan_issue(&error)),
        }

        let mut active_versions: BTreeMap<String, MiseInstalledToolVersionRef> = BTreeMap::new();
        for (tool, versions) in &installed_tools {
            if let Some(active) = versions.iter().find(|version| version.active) {
                active_versions.insert(tool.clone(), active.clone());
            }
        }

        let mut bindings = Vec::new();
        let tool_names: BTreeSet<&String> = project_assignments
            .keys()
            .chain(active_versions.keys())
            .collect();

        for tool_name in tool_names {
            let active = active_versions.get(tool_name);
            let declared_in_project = project_assignments.contains_key(tool_name);
            let declared_in_global = global_assignments.contains_key(tool_name);
            let project_version = project_assignments
                .get(tool_name)
                .cloned()
                .or_else(|| {
                    active
                        .and_then(|active| active.requested_version.clone())
                        .or_else(|| active.map(|active| active.version.clone()))
                })
                .unwrap_or_else(|| "未设置".to_string());
            let global_version = global_assignments
                .get(tool_name)
                .cloned()
                .unwrap_or_else(|| "未设置".to_string());
            let source = if declared_in_project {
                format_project_source(project_sources.get(tool_name).cloned())
            } else {
                format_source(
                    active
                        .and_then(|active| active.source.as_ref())
                        .and_then(|source| source.path.clone()),
                    &config.primary_path,
                )
            };

            bindings.push(ProjectToolBinding {
                name: tool_name.clone(),
                project_version,
                global_version,
                source,
                declared_in_project,
                declared_in_global,
            });
        }

        bindings.sort_by(|a, b| a.name.cmp(&b.name));

        let environment = resolve_environment(project_assignments.keys());
        let declared_tools = bindings
            .iter()
            .filter(|binding| binding.declared_in_project)
            .count();
        let overrides = bindings
            .iter()
            .filter(|binding| binding.overrides_global())
            .count();
        let project_only_tools = bindings
            .iter()
            .filter(|binding| binding.declared_in_project && !binding.declared_in_global)
            .count();

        Some(ProjectRecord {
            name: basename(workspace_path),
            path: workspace_path.clone(),
            scan_root_path: scan_root_path.to_string(),
            config_path: config.primary_path.clone(),
            config_paths: config.paths.clone(),
            environment,
            last_scan: format_last_scan(&config.paths),
            command_preview,
            bindings,
            level: if scan_issue.is_some() || overrides > 0 {
                HealthLevel::Warning
            } else {
                HealthLevel::Healthy
            },
            notes: build_notes(declared_tools, overrides, project_only_tools, scan_issue),
        })
    }

    fn global_config_path(&self) -> String {
        if let Some(path) = &self.global_config_path_override {
            return path.clone();
        }
        match std::env::var("HOME") {
            Ok(home) if !home.is_empty() => format!("{home}/.config/mise/config.toml"),
            _ => ".config/mise/config.toml".to_string(),
        }
    }
}

/// Port of `_collapseOverlappingRoots`: shallowest roots first; a root
/// already covered by a kept root is dropped.
fn collapse_overlapping_roots<'a>(
    directories: &[&'a ScanDirectoryRecord],
) -> Vec<&'a ScanDirectoryRecord> {
    let mut sorted: Vec<&ScanDirectoryRecord> = directories.to_vec();
    sorted.sort_by(|a, b| {
        path_depth(&a.path)
            .cmp(&path_depth(&b.path))
            .then_with(|| a.path.to_lowercase().cmp(&b.path.to_lowercase()))
    });

    let mut kept: Vec<&ScanDirectoryRecord> = Vec::new();
    for directory in sorted {
        let covered = kept
            .iter()
            .any(|existing| contains_path(&existing.path, &directory.path));
        if !covered {
            kept.push(directory);
        }
    }
    kept
}

/// Port of `_discoverProjectConfig` — first-match workspace config files.
fn discover_project_config(directory: &Path) -> Option<DiscoveredProjectConfig> {
    let mut paths: Vec<String> = Vec::new();

    for file_name in WORKSPACE_CONFIG_NAMES {
        let candidate = directory.join(file_name);
        if candidate.is_file() {
            paths.push(candidate.to_string_lossy().to_string());
        }
    }

    let tool_versions = directory.join(TOOL_VERSIONS_FILE_NAME);
    if tool_versions.is_file() {
        paths.push(tool_versions.to_string_lossy().to_string());
    }

    for (file_name, _) in SINGLE_TOOL_VERSION_FILES {
        let candidate = directory.join(file_name);
        if candidate.is_file() {
            paths.push(candidate.to_string_lossy().to_string());
        }
    }

    if paths.is_empty() {
        return None;
    }

    Some(DiscoveredProjectConfig {
        directory_path: directory.to_string_lossy().to_string(),
        primary_path: paths[0].clone(),
        paths,
    })
}

/// Port of `_describeScanIssue`.
fn describe_scan_issue(error: &MiseProcessError) -> String {
    if error.stderr.to_lowercase().contains("not trusted") {
        return "这个项目的配置文件还没有被 mise trust，当前按文件声明展示版本。".to_string();
    }
    "暂时无法解析 mise 的生效版本，已按项目文件里的声明继续展示。".to_string()
}

/// Port of `_buildNotes`.
fn build_notes(
    declared_tools: usize,
    overrides: usize,
    project_only_tools: usize,
    scan_issue: Option<String>,
) -> String {
    let base = if overrides > 0 {
        format!("当前项目有 {overrides} 个工具版本不同于全局配置。")
    } else if project_only_tools > 0 {
        format!("当前项目有 {project_only_tools} 个工具只在项目中声明。")
    } else if declared_tools == 0 {
        "当前项目没有项目级工具声明。".to_string()
    } else {
        format!("当前项目有 {declared_tools} 个工具声明，与全局默认值保持一致。")
    };

    match scan_issue.filter(|issue| !issue.is_empty()) {
        Some(issue) => format!("{base} {issue}"),
        None => base,
    }
}

/// Port of `_formatLastScan`: newest config mtime, humanized elapsed time,
/// `'最近'` when any stat fails.
fn format_last_scan(paths: &[String]) -> String {
    let mut modified_times: Vec<std::time::SystemTime> = Vec::new();
    for path in paths {
        match std::fs::metadata(path).and_then(|metadata| metadata.modified()) {
            Ok(modified) => modified_times.push(modified),
            Err(_) => return "最近".to_string(),
        }
    }
    modified_times.sort();
    let Some(modified_at) = modified_times.pop() else {
        return "最近".to_string();
    };
    let elapsed = std::time::SystemTime::now()
        .duration_since(modified_at)
        .unwrap_or_default();
    let minutes = elapsed.as_secs() / 60;
    let hours = elapsed.as_secs() / 3600;
    if minutes < 1 {
        "刚刚".to_string()
    } else if hours < 1 {
        format!("{minutes} 分钟前")
    } else {
        format!("{hours} 小时前")
    }
}

/// Port of `_extractSection` (same as the config service variant).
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

/// Port of the project-scan `_parseAssignments`: strips ALL double quotes
/// from keys and values (unlike the config service's paired-quote stripper).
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

        let index = trimmed.find('=').unwrap();
        let key = trimmed[..index].trim().replace('"', "");
        let value = trimmed[index + 1..].trim().replace('"', "");
        result.insert(key, value);
    }
    result
}

/// Port of `_parseProjectAssignments`: first path wins per key
/// (`putIfAbsent` over `config.paths` order).
fn parse_project_assignments(contents: &BTreeMap<String, String>) -> HashMap<String, String> {
    let mut assignments = HashMap::new();
    for (path, content) in contents {
        for (key, value) in parse_assignments_for_path(path, content) {
            assignments.entry(key).or_insert(value);
        }
    }
    assignments
}

/// Port of `_parseProjectAssignmentSources`.
fn parse_project_assignment_sources(
    contents: &BTreeMap<String, String>,
) -> HashMap<String, String> {
    let mut sources = HashMap::new();
    for (path, content) in contents {
        for (key, _) in parse_assignments_for_path(path, content) {
            sources.entry(key).or_insert(path.clone());
        }
    }
    sources
}

/// Port of `_parseAssignmentsForPath`: dispatches on the file type.
fn parse_assignments_for_path(path: &str, content: &str) -> HashMap<String, String> {
    let file_name = basename(path);
    if WORKSPACE_CONFIG_NAMES.contains(&file_name.as_str()) {
        return parse_assignments(extract_section(Some(content), "tools").as_deref());
    }
    if file_name == TOOL_VERSIONS_FILE_NAME {
        return parse_tool_versions(content);
    }
    if let Some((_, tool)) = SINGLE_TOOL_VERSION_FILES
        .iter()
        .find(|(name, _)| *name == file_name)
    {
        if let Some(version) = parse_single_version_file(content, tool) {
            let mut result = HashMap::new();
            result.insert(tool.to_string(), version);
            return result;
        }
    }
    HashMap::new()
}

/// Port of `_parseToolVersions`: `tool version [ref]` lines, inline comments
/// stripped, first occurrence wins per tool.
fn parse_tool_versions(content: &str) -> HashMap<String, String> {
    let mut result = HashMap::new();
    for line in content.split('\n') {
        let trimmed = strip_inline_comment(line).trim().to_string();
        if trimmed.is_empty() {
            continue;
        }
        let parts: Vec<&str> = trimmed.split_whitespace().collect();
        if parts.len() < 2 {
            continue;
        }
        let tool = normalize_tool_name(parts[0]);
        let version = normalize_version_for_tool(&tool, parts[1]);
        if tool.is_empty() || version.is_empty() {
            continue;
        }
        result.entry(tool).or_insert(version);
    }
    result
}

/// Port of `_parseSingleVersionFile`: first non-comment line.
fn parse_single_version_file(content: &str, tool: &str) -> Option<String> {
    for line in content.split('\n') {
        let version = strip_inline_comment(line).trim();
        if version.is_empty() {
            continue;
        }
        return Some(normalize_version_for_tool(tool, version));
    }
    None
}

/// Port of `_stripInlineComment`.
fn strip_inline_comment(line: &str) -> &str {
    match line.find('#') {
        Some(index) => &line[..index],
        None => line,
    }
}

/// Port of `_formatSource` for active versions reported by mise itself.
fn format_source(source_path: Option<String>, workspace_config_path: &str) -> String {
    let Some(source_path) = source_path.filter(|path| !path.is_empty()) else {
        return "继承".to_string();
    };
    if source_path == workspace_config_path {
        return "项目".to_string();
    }
    if source_path.contains("/.config/mise/") {
        return "全局".to_string();
    }
    "解析结果".to_string()
}

/// Port of `_formatProjectSource`.
fn format_project_source(source_path: Option<String>) -> String {
    let Some(source_path) = source_path.filter(|path| !path.is_empty()) else {
        return "项目".to_string();
    };
    let file_name = basename(&source_path);
    if file_name == "mise.toml" {
        return "项目".to_string();
    }
    format!("项目 {file_name}")
}

/// Port of `_normalizeToolName`.
fn normalize_tool_name(tool: &str) -> String {
    let trimmed = tool.trim().to_lowercase();
    match trimmed.as_str() {
        "nodejs" => "node".to_string(),
        "golang" => "go".to_string(),
        _ => trimmed,
    }
}

/// Port of `_normalizeVersionForTool`: node's leading `v` is dropped.
fn normalize_version_for_tool(tool: &str, version: &str) -> String {
    let trimmed = version.trim();
    if tool == "node"
        && trimmed.len() >= 2
        && trimmed.starts_with('v')
        && trimmed[1..]
            .chars()
            .next()
            .map(|c| c.is_ascii_digit())
            .unwrap_or(false)
    {
        return trimmed[1..].to_string();
    }
    trimmed.to_string()
}

/// Port of `_resolveEnvironment`.
fn resolve_environment<'a>(tools: impl IntoIterator<Item = &'a String>) -> String {
    let tool_set: BTreeSet<&String> = tools.into_iter().collect();
    let has = |tool: &str| tool_set.iter().any(|entry| entry.as_str() == tool);
    if has("flutter") {
        "Flutter 桌面环境".to_string()
    } else if has("node") {
        "Node 工作区".to_string()
    } else if has("python") && has("go") {
        "Python 与 Go".to_string()
    } else if has("python") {
        "Python".to_string()
    } else if has("java") {
        "Java".to_string()
    } else {
        "mise 工作区".to_string()
    }
}

/// Port of `_basename`.
pub(crate) fn basename(path: &str) -> String {
    let normalized = path.replace('\\', "/");
    normalized
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or(path)
        .to_string()
}

/// Port of `_containsPath`.
fn contains_path(parent: &str, child: &str) -> bool {
    let parent = normalize_comparable_path(parent);
    let child = normalize_comparable_path(child);
    child == parent || child.starts_with(&format!("{parent}/"))
}

/// Port of `_normalizeComparablePath`.
fn normalize_comparable_path(path: &str) -> String {
    path.replace('\\', "/").trim_end_matches('/').to_string()
}

/// Port of `_pathDepth`.
fn path_depth(path: &str) -> usize {
    normalize_comparable_path(path)
        .split('/')
        .filter(|segment| !segment.is_empty())
        .count()
}

/// Port of `_readFileIfExists` (Ok(None) for missing files).
fn read_file_if_exists(path: &str) -> Option<String> {
    std::fs::read_to_string(path).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{
        MiseCurrentToolRef, MiseRemoteToolVersionRef, MiseResolvedExecutableRef, MiseSourceRef,
    };
    use std::sync::Mutex;
    use tempfile::tempdir;

    /// Query seam stub: serves scripted installed-tool maps per working
    /// directory, or a scripted error.
    struct FakeQuery {
        tools_in: Mutex<HashMap<String, BTreeMap<String, Vec<MiseInstalledToolVersionRef>>>>,
        error: Option<MiseProcessError>,
    }

    impl FakeQuery {
        fn with_tools(tools: BTreeMap<String, Vec<MiseInstalledToolVersionRef>>) -> Arc<Self> {
            Arc::new(Self {
                tools_in: Mutex::new(HashMap::new()),
                error: None,
            })
            .register(".*", tools)
        }

        fn register(
            self: Arc<Self>,
            _prefix: &str,
            tools: BTreeMap<String, Vec<MiseInstalledToolVersionRef>>,
        ) -> Arc<Self> {
            self.tools_in
                .lock()
                .unwrap()
                .insert("any".to_string(), tools);
            self
        }

        fn with_error(error: MiseProcessError) -> Arc<Self> {
            Arc::new(Self {
                tools_in: Mutex::new(HashMap::new()),
                error: Some(error),
            })
        }

        fn tools_for(
            &self,
            working_directory: &str,
        ) -> Option<BTreeMap<String, Vec<MiseInstalledToolVersionRef>>> {
            self.tools_in
                .lock()
                .unwrap()
                .get("any")
                .cloned()
                .map(|tools| {
                    let _ = working_directory;
                    tools
                })
        }
    }

    #[async_trait::async_trait]
    impl crate::query::MiseQueryApi for FakeQuery {
        async fn fetch_installed_tools(
            &self,
        ) -> Result<BTreeMap<String, Vec<MiseInstalledToolVersionRef>>, MiseProcessError> {
            self.tools_for("").ok_or_else(|| {
                self.error
                    .clone()
                    .unwrap_or_else(|| MiseProcessError::new("unavailable", "", 1))
            })
        }

        async fn fetch_installed_tools_in(
            &self,
            working_directory: &str,
        ) -> Result<BTreeMap<String, Vec<MiseInstalledToolVersionRef>>, MiseProcessError> {
            match self.tools_for(working_directory) {
                Some(tools) => Ok(tools),
                None => Err(self
                    .error
                    .clone()
                    .unwrap_or_else(|| MiseProcessError::new("unavailable", "", 1))),
            }
        }

        async fn fetch_current_tools(&self) -> Result<Vec<MiseCurrentToolRef>, MiseProcessError> {
            panic!("not used by project scan")
        }

        async fn fetch_remote_versions(
            &self,
            _tool: &str,
        ) -> Result<Vec<MiseRemoteToolVersionRef>, MiseProcessError> {
            panic!("not used by project scan")
        }

        async fn fetch_outdated(
            &self,
        ) -> Result<BTreeMap<String, serde_json::Value>, MiseProcessError> {
            panic!("not used by project scan")
        }

        async fn fetch_settings(&self) -> Result<serde_json::Value, MiseProcessError> {
            panic!("not used by project scan")
        }

        async fn fetch_environment(&self) -> Result<HashMap<String, String>, MiseProcessError> {
            panic!("not used by project scan")
        }

        async fn fetch_executable(
            &self,
            _subject: &str,
        ) -> Result<MiseResolvedExecutableRef, MiseProcessError> {
            panic!("not used by project scan")
        }

        async fn fetch_shell_executable(
            &self,
            _subject: &str,
        ) -> Result<MiseResolvedExecutableRef, MiseProcessError> {
            panic!("not used by project scan")
        }
    }

    fn active_tool(
        tool: &str,
        version: &str,
        requested: Option<&str>,
        source_path: Option<&str>,
    ) -> (String, Vec<MiseInstalledToolVersionRef>) {
        (
            tool.to_string(),
            vec![MiseInstalledToolVersionRef {
                tool: tool.to_string(),
                version: version.to_string(),
                installed: true,
                active: true,
                requested_version: requested.map(str::to_string),
                install_path: None,
                source: source_path.map(|path| MiseSourceRef {
                    source_type: "file".to_string(),
                    path: Some(path.to_string()),
                }),
            }],
        )
    }

    fn write_file(path: &Path, content: &str) {
        std::fs::write(path, content).unwrap();
    }

    #[tokio::test]
    async fn builds_bindings_from_project_and_global_config() {
        let workspace = tempdir().unwrap();
        let workspace_path = workspace.path().to_string_lossy().to_string();
        write_file(
            &workspace.path().join("mise.toml"),
            "[tools]\nnode = \"20\"\npython = \"3.12\"\n",
        );

        let global = tempdir().unwrap();
        let global_path = global.path().join("config.toml");
        write_file(&global_path, "[tools]\nnode = \"22\"\n");

        let mut tools = BTreeMap::new();
        let (tool, versions) = active_tool(
            "node",
            "20.16.0",
            Some("20"),
            Some(&format!("{workspace_path}/mise.toml")),
        );
        tools.insert(tool, versions);
        let (tool, versions) = active_tool(
            "python",
            "3.12.4",
            Some("3.12"),
            Some(global_path.to_string_lossy().to_string().as_str()),
        );
        tools.insert(tool, versions);
        let query = FakeQuery::with_tools(tools);

        let scan = LocalProjectScan::new(query)
            .with_global_config_path(global_path.to_string_lossy().to_string());

        let projects = scan
            .fetch_projects(&[ScanDirectoryRecord::new(workspace_path.clone())])
            .await;

        assert_eq!(projects.len(), 1);
        let project = &projects[0];
        assert_eq!(
            project.name,
            workspace.path().file_name().unwrap().to_string_lossy()
        );
        assert_eq!(project.path, workspace_path);
        assert_eq!(project.config_path, format!("{workspace_path}/mise.toml"));
        assert_eq!(project.environment, "Node 工作区");
        assert_eq!(project.level, HealthLevel::Warning);
        assert_eq!(project.notes, "当前项目有 1 个工具版本不同于全局配置。");
        assert!(project
            .command_preview
            .starts_with("mise current\nmise ls --json\ncat "));
        assert!(matches!(
            project.last_scan.as_str(),
            "刚刚" | "1 分钟前" | "2 分钟前"
        ));

        let names: Vec<&str> = project.bindings.iter().map(|b| b.name.as_str()).collect();
        assert_eq!(names, vec!["node", "python"]);
        let node = &project.bindings[0];
        assert_eq!(node.project_version, "20");
        assert_eq!(node.global_version, "22");
        assert_eq!(node.source, "项目");
        assert!(node.declared_in_project);
        assert!(node.declared_in_global);
        assert!(node.overrides_global());
        let python = &project.bindings[1];
        assert_eq!(python.project_version, "3.12");
        assert_eq!(python.global_version, "未设置");
        assert_eq!(python.source, "项目");
        assert!(python.declared_in_project);
        assert!(!python.declared_in_global);
    }

    #[tokio::test]
    async fn unrespected_query_failure_becomes_a_scan_note() {
        let workspace = tempdir().unwrap();
        let workspace_path = workspace.path().to_string_lossy().to_string();
        write_file(&workspace.path().join(".tool-versions"), "nodejs v22.4.1\n");

        let error = MiseProcessError::new(
            "mise ls failed".to_string(),
            "mise was not trusted in this directory".to_string(),
            1,
        );
        let scan = LocalProjectScan::new(FakeQuery::with_error(error))
            .with_global_config_path("/nonexistent/config.toml");

        let projects = scan
            .fetch_projects(&[ScanDirectoryRecord::new(workspace_path)])
            .await;

        assert_eq!(projects.len(), 1);
        let project = &projects[0];
        assert_eq!(project.level, HealthLevel::Warning);
        assert!(project.notes.contains("还没有被 mise trust"));
        assert!(project
            .notes
            .contains("当前项目有 1 个工具只在项目中声明。"));
        let node = &project.bindings[0];
        assert_eq!(node.name, "node");
        assert_eq!(node.project_version, "22.4.1");
        assert_eq!(node.source, "项目 .tool-versions");
    }

    #[tokio::test]
    async fn empty_or_disabled_roots_produce_no_projects() {
        let scan = LocalProjectScan::new(FakeQuery::with_tools(BTreeMap::new()));
        assert!(scan.fetch_projects(&[]).await.is_empty());
        assert!(scan
            .fetch_projects(&[ScanDirectoryRecord::new("/nonexistent")])
            .await
            .is_empty());
        let workspace = tempdir().unwrap();
        write_file(
            &workspace.path().join("mise.toml"),
            "[tools]\nnode = \"20\"\n",
        );
        assert!(scan
            .fetch_projects(&[ScanDirectoryRecord {
                path: workspace.path().to_string_lossy().to_string(),
                enabled: false,
            }])
            .await
            .is_empty());
    }

    #[test]
    fn bfs_respects_depth_and_ignored_directories() {
        let root = tempdir().unwrap();
        let root_path = root.path().to_string_lossy().to_string();
        write_file(&root.path().join("mise.toml"), "[tools]\nnode = \"20\"\n");

        let nested = root.path().join("app");
        std::fs::create_dir_all(&nested).unwrap();
        write_file(&nested.join("mise.toml"), "[tools]\nnode = \"20\"\n");

        let deep = nested.join("packages").join("core");
        std::fs::create_dir_all(&deep).unwrap();
        write_file(&deep.join(".node-version"), "20\n");

        let deeper = deep.join("very").join("deep");
        std::fs::create_dir_all(&deeper).unwrap();
        write_file(&deeper.join("mise.toml"), "[tools]\nnode = \"20\"\n");

        let ignored = root.path().join("node_modules");
        std::fs::create_dir_all(&ignored).unwrap();
        write_file(&ignored.join("mise.toml"), "[tools]\nnode = \"20\"\n");

        let scan = LocalProjectScan::new(FakeQuery::with_tools(BTreeMap::new()));
        let configs = scan.discover_workspace_configs(&root_path);

        let directories: Vec<&str> = configs
            .iter()
            .map(|config| config.directory_path.as_str())
            .collect();
        // Depth 3 keeps root, app, packages/core; the depth-4 workspace and
        // node_modules are excluded.
        assert_eq!(directories.len(), 3);
        assert!(directories.contains(&root_path.as_str()));
        assert!(directories.contains(&format!("{root_path}/app").as_str()));
        assert!(directories.contains(&format!("{root_path}/app/packages/core").as_str()));
        let core = configs
            .iter()
            .find(|config| config.directory_path.ends_with("/app/packages/core"))
            .unwrap();
        assert_eq!(
            core.primary_path,
            format!("{root_path}/app/packages/core/.node-version")
        );
        assert!(core
            .paths
            .contains(&format!("{root_path}/app/packages/core/.node-version")));
    }

    #[test]
    fn parses_workspace_tool_versions_and_single_files() {
        let mise_toml = "[tools]\nnode = \"20\"\npython = \"3.12\"\n";
        let parsed = parse_assignments_for_path("/ws/mise.toml", mise_toml);
        assert_eq!(parsed.get("node").map(String::as_str), Some("20"));
        assert_eq!(parsed.get("python").map(String::as_str), Some("3.12"));

        let tool_versions = "# runtime\nnodejs v22.4.1  default\npython 3.12 # pinned\n";
        let parsed = parse_assignments_for_path("/ws/.tool-versions", tool_versions);
        assert_eq!(parsed.get("node").map(String::as_str), Some("22.4.1"));
        assert_eq!(parsed.get("python").map(String::as_str), Some("3.12"));

        let parsed = parse_assignments_for_path("/ws/.nvmrc", "v20.16.0\n");
        assert_eq!(parsed.get("node").map(String::as_str), Some("20.16.0"));

        let parsed = parse_assignments_for_path("/ws/README.md", "node = 20");
        assert!(parsed.is_empty());
    }

    #[test]
    fn collapse_keeps_shallowest_roots_only() {
        let root = ScanDirectoryRecord::new("/workspaces");
        let child = ScanDirectoryRecord::new("/workspaces/app");
        let other = ScanDirectoryRecord::new("/other");
        let collapsed = collapse_overlapping_roots(&[&child, &root, &other]);
        let paths: Vec<&str> = collapsed
            .iter()
            .map(|record| record.path.as_str())
            .collect();
        assert_eq!(paths, vec!["/other", "/workspaces"]);
    }

    #[test]
    fn environment_and_helpers_match_dart() {
        let tools = vec!["python".to_string(), "go".to_string()];
        assert_eq!(resolve_environment(&tools), "Python 与 Go");
        assert_eq!(
            resolve_environment(&["flutter".to_string()]),
            "Flutter 桌面环境"
        );
        assert_eq!(resolve_environment(&Vec::<String>::new()), "mise 工作区");

        assert_eq!(basename("/a/b/c/"), "c");
        assert_eq!(basename("C:\\a\\b\\c"), "c");
        assert!(contains_path("/a/b", "/a/b/c"));
        assert!(!contains_path("/a/b", "/a/bc"));
        assert_eq!(path_depth("/a/b/c"), 3);
        assert_eq!(normalize_tool_name("NodeJS"), "node");
        assert_eq!(normalize_version_for_tool("node", "v22"), "22");
        assert_eq!(normalize_version_for_tool("python", "v3"), "v3");
        assert_eq!(strip_inline_comment("node 20 # pin"), "node 20 ");
    }
}
