//! Mise CLI self-update service, ported from
//! `lib/services/mise_self_update_service.dart` of the Flutter mise GUI.
//! The release version comparison helpers mirror
//! `lib/services/app_update_service.dart` (`normalizeReleaseVersion` /
//! `compareReleaseVersions`).
//!
//! Differences from Dart (documented, intentional):
//! - bare-name executable lookup scans `PATH` (+ the Homebrew/system
//!   directories the Dart runner injects) instead of spawning a login shell
//!   per candidate;
//! - detection additionally covers npm (`@jdx/mise`) and cargo installs,
//!   which the Dart service did not handle (it fell back to self-update);
//! - a failed `mise --version` launch fails the whole check, exactly like
//!   the Dart `checkForUpdate`.

use std::cmp::Ordering;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use serde::Serialize;

use crate::process::{
    collect_pipe_output, terminate_child, MiseCommandOutputSource, MiseCommandRequest,
    MiseOutputCallback, MiseProcessApi,
};
use crate::shellenv::read_configured_mise_proxy_environment;

pub const MISE_GITHUB_API_BASE: &str = "https://api.github.com/repos/jdx/mise";

// ===========================================================================
// Release version helpers (port of `app_update_service.dart`)
// ===========================================================================

/// Port of `normalizeReleaseVersion`.
pub fn normalize_release_version(raw: &str) -> String {
    let mut value = raw.trim().to_string();
    if let Some(stripped) = value.strip_prefix("refs/tags/") {
        value = stripped.to_string();
    }
    if let Some(stripped) = value.strip_prefix(['v', 'V']) {
        value = stripped.to_string();
    }
    if let Some(plus) = value.find('+') {
        value.truncate(plus);
    }
    value.trim().to_string()
}

/// Dart `int.tryParse`: optional sign followed by ASCII digits only (Rust's
/// `str::parse` would additionally accept surrounding whitespace).
fn dart_int_parse(item: &str) -> Option<i64> {
    let mut chars = item.chars();
    match chars.next() {
        Some(first) if first.is_ascii_digit() || first == '+' || first == '-' => {}
        _ => return None,
    }
    if !chars.all(|character| character.is_ascii_digit()) {
        return None;
    }
    item.parse::<i64>().ok()
}

/// Port of `_ParsedVersion`.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ParsedVersion {
    core: Vec<i64>,
    pre_release: Vec<String>,
}

impl ParsedVersion {
    /// Port of `_ParsedVersion.parse`: split at the first `-`, numeric core
    /// (missing core entries become `0` in comparisons), raw pre-release
    /// tokens.
    fn parse(raw: &str) -> ParsedVersion {
        let normalized = normalize_release_version(raw);
        let (core_part, pre_release_part) = match normalized.find('-') {
            Some(index) => (&normalized[..index], &normalized[index + 1..]),
            None => (normalized.as_str(), ""),
        };
        let core = core_part
            .split('.')
            .filter(|item| !item.trim().is_empty())
            .map(|item| dart_int_parse(item).unwrap_or(0))
            .collect();
        let pre_release = pre_release_part
            .split('.')
            .filter(|item| !item.trim().is_empty())
            .map(|item| item.to_string())
            .collect();
        ParsedVersion { core, pre_release }
    }

    /// Port of `_ParsedVersion.compareTo`.
    fn compare_to(&self, other: &ParsedVersion) -> Ordering {
        let core_length = self.core.len().max(other.core.len());
        for index in 0..core_length {
            let left = self.core.get(index).copied().unwrap_or(0);
            let right = other.core.get(index).copied().unwrap_or(0);
            if left != right {
                return left.cmp(&right);
            }
        }

        let has_left_pre = !self.pre_release.is_empty();
        let has_right_pre = !other.pre_release.is_empty();
        if has_left_pre != has_right_pre {
            // A pre-release sorts before the matching stable release.
            return if has_left_pre {
                Ordering::Less
            } else {
                Ordering::Greater
            };
        }

        let pre_length = self.pre_release.len().max(other.pre_release.len());
        for index in 0..pre_length {
            if index >= self.pre_release.len() {
                return Ordering::Less;
            }
            if index >= other.pre_release.len() {
                return Ordering::Greater;
            }
            let left = &self.pre_release[index];
            let right = &other.pre_release[index];
            let left_number = dart_int_parse(left);
            let right_number = dart_int_parse(right);
            match (left_number, right_number) {
                (Some(a), Some(b)) => {
                    if a != b {
                        return a.cmp(&b);
                    }
                }
                (Some(_), None) => return Ordering::Less,
                (None, Some(_)) => return Ordering::Greater,
                (None, None) => {
                    let ordering = left.as_str().cmp(right.as_str());
                    if ordering != Ordering::Equal {
                        return ordering;
                    }
                }
            }
        }

        Ordering::Equal
    }
}

/// Port of `compareReleaseVersions`.
pub fn compare_release_versions(left: &str, right: &str) -> Ordering {
    ParsedVersion::parse(left).compare_to(&ParsedVersion::parse(right))
}

// ===========================================================================
// Upgrade command (port of `MiseUpgradeCommand`)
// ===========================================================================

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MiseUpgradeCommand {
    pub executable: String,
    pub arguments: Vec<String>,
    pub display_command: String,
    pub install_source_label: &'static str,
    pub uses_package_manager: bool,
    pub use_mise_process_service: bool,
    /// Working directory to execute the upgrade in; the Dart runner leaves
    /// it unset, so this stays `None` for every source.
    pub working_directory: Option<String>,
}

impl MiseUpgradeCommand {
    /// Port of `MiseUpgradeCommand.selfUpdate`.
    pub fn self_update() -> MiseUpgradeCommand {
        MiseUpgradeCommand {
            executable: "mise".to_string(),
            arguments: vec!["self-update".to_string(), "--yes".to_string()],
            display_command: "mise self-update --yes".to_string(),
            install_source_label: "直接安装",
            uses_package_manager: false,
            use_mise_process_service: true,
            working_directory: None,
        }
    }

    /// Port of `MiseUpgradeCommand.packageManager`.
    pub fn package_manager(
        executable: impl Into<String>,
        arguments: &[&str],
        display_command: &str,
        install_source_label: &'static str,
    ) -> MiseUpgradeCommand {
        MiseUpgradeCommand {
            executable: executable.into(),
            arguments: arguments.iter().map(|item| item.to_string()).collect(),
            display_command: display_command.to_string(),
            install_source_label,
            uses_package_manager: true,
            use_mise_process_service: false,
            working_directory: None,
        }
    }
}

// ===========================================================================
// System command runner (port of `MiseSystemCommandRunner`)
// ===========================================================================

/// Port of `MiseSystemCommandResult`.
#[derive(Debug, Clone)]
pub struct MiseSystemCommandResult {
    pub stdout: String,
    pub stderr: String,
    pub exit_code: i32,
    pub duration: Duration,
}

impl MiseSystemCommandResult {
    pub fn is_success(&self) -> bool {
        self.exit_code == 0
    }
}

/// Port of `MiseSystemCommandRunner`.
#[async_trait]
pub trait SystemCommandRunner: Send + Sync {
    async fn find_executable(&self, candidates: &[&str]) -> Option<String>;
    async fn resolve_path(&self, path: &str) -> Option<String>;
    async fn run(
        &self,
        executable: &str,
        arguments: &[&str],
        timeout: Duration,
        on_output: Option<Arc<MiseOutputCallback>>,
    ) -> MiseSystemCommandResult;
}

/// Dart `Platform.pathSeparator`.
fn path_separator() -> char {
    if cfg!(windows) {
        ';'
    } else {
        ':'
    }
}

fn path_separator_string() -> &'static str {
    if cfg!(windows) {
        ";"
    } else {
        ":"
    }
}

/// Extra directories the Dart runner appends to `PATH` on non-Windows hosts
/// so Homebrew-style installs stay discoverable from GUI processes.
pub fn system_path_directories() -> Vec<String> {
    if cfg!(windows) {
        return Vec::new();
    }
    [
        "/opt/homebrew/bin",
        "/opt/homebrew/sbin",
        "/usr/local/bin",
        "/usr/local/sbin",
        "/home/linuxbrew/.linuxbrew/bin",
        "/usr/bin",
        "/bin",
        "/usr/sbin",
        "/sbin",
    ]
    .iter()
    .map(|item| item.to_string())
    .collect()
}

fn is_path_like(candidate: &str) -> bool {
    candidate.contains('/')
        || candidate.contains('\\')
        || candidate.starts_with('.')
        || candidate.starts_with('~')
}

/// Port of `LocalMiseSystemCommandRunner` bare-name lookup, with PATH
/// scanning instead of `/bin/sh -lc 'command -v …'` / `where`.
pub fn find_executable_on_path(
    name: &str,
    path_value: &str,
    extra_directories: &[String],
) -> Option<String> {
    let separator = path_separator();
    let mut directories: Vec<String> = Vec::new();
    let push_directory = |entry: &str, directories: &mut Vec<String>| {
        let entry = entry.trim();
        if entry.is_empty() {
            return;
        }
        if !directories.iter().any(|existing| existing == entry) {
            directories.push(entry.to_string());
        }
    };
    for entry in path_value.split(separator) {
        push_directory(entry, &mut directories);
    }
    for entry in extra_directories {
        push_directory(entry, &mut directories);
    }

    let suffixes: &[&str] = if cfg!(windows) {
        &["", ".cmd", ".exe", ".bat"]
    } else {
        &[""]
    };
    for directory in &directories {
        for suffix in suffixes {
            let candidate = PathBuf::from(directory).join(format!("{name}{suffix}"));
            if candidate.exists() {
                return Some(candidate.to_string_lossy().into_owned());
            }
        }
    }
    None
}

/// Port of `_systemEnvironment`: parent environment + curated `PATH` +
/// configured mise proxy variables, with the final `PATH` assignment last.
pub fn build_system_environment(
    parent_path: Option<&str>,
    proxy_environment: &HashMap<String, String>,
) -> HashMap<String, String> {
    let mut environment: HashMap<String, String> = HashMap::new();
    for (key, value) in std::env::vars() {
        if !value.is_empty() {
            environment.insert(key, value);
        }
    }

    let separator = path_separator();
    let mut path_entries: Vec<String> = Vec::new();
    let push_entry = |entry: &str, path_entries: &mut Vec<String>| {
        let entry = entry.trim();
        if entry.is_empty() {
            return;
        }
        if !path_entries.iter().any(|existing| existing == entry) {
            path_entries.push(entry.to_string());
        }
    };
    if let Some(value) = parent_path {
        for entry in value.split(separator) {
            push_entry(entry, &mut path_entries);
        }
    }
    if !cfg!(windows) {
        for chunk in [
            "/opt/homebrew/bin:/opt/homebrew/sbin",
            "/usr/local/bin:/usr/local/sbin",
            "/home/linuxbrew/.linuxbrew/bin",
            "/usr/bin:/bin:/usr/sbin:/sbin",
        ] {
            for entry in chunk.split(':') {
                push_entry(entry, &mut path_entries);
            }
        }
    }
    for (key, value) in proxy_environment {
        environment.insert(key.clone(), value.clone());
    }
    environment.insert(
        "PATH".to_string(),
        path_entries.join(path_separator_string()),
    );
    environment
}

fn canonicalize_existing(path: &Path) -> Option<String> {
    match path.canonicalize() {
        Ok(resolved) => Some(resolved.to_string_lossy().into_owned()),
        // `exists()` already passed; keep the raw path on a race.
        Err(_) => Some(path.to_string_lossy().into_owned()),
    }
}

/// Default runner backed by the real filesystem and `tokio::process`.
#[derive(Debug, Default)]
pub struct LocalSystemCommandRunner;

impl LocalSystemCommandRunner {
    pub fn new() -> LocalSystemCommandRunner {
        LocalSystemCommandRunner
    }

    fn find_on_path(&self, name: &str) -> Option<String> {
        let path_value = std::env::var("PATH").unwrap_or_default();
        let found = find_executable_on_path(name, &path_value, &system_path_directories())?;
        // Mirror Dart's `resolvePath(path) ?? path`.
        match Path::new(&found).canonicalize() {
            Ok(resolved) => Some(resolved.to_string_lossy().into_owned()),
            Err(_) => Some(found),
        }
    }
}

#[async_trait]
impl SystemCommandRunner for LocalSystemCommandRunner {
    /// Port of `findExecutable`: path-like candidates must exist on disk;
    /// bare names fall back to a `PATH` scan.
    async fn find_executable(&self, candidates: &[&str]) -> Option<String> {
        for candidate in candidates {
            let trimmed = candidate.trim();
            if trimmed.is_empty() {
                continue;
            }
            if is_path_like(trimmed) {
                let path = Path::new(trimmed);
                if path.exists() {
                    return canonicalize_existing(path);
                }
                continue;
            }
            if let Some(resolved) = self.find_on_path(trimmed) {
                return Some(resolved);
            }
        }
        None
    }

    /// Port of `resolvePath`: canonicalize files or directories that exist.
    async fn resolve_path(&self, path: &str) -> Option<String> {
        let trimmed = path.trim();
        if trimmed.is_empty() {
            return None;
        }
        let target = Path::new(trimmed);
        if target.exists() {
            canonicalize_existing(target)
        } else {
            None
        }
    }

    /// Port of `run` (Dart `Process.start` + collectors + timeout kill).
    async fn run(
        &self,
        executable: &str,
        arguments: &[&str],
        timeout: Duration,
        on_output: Option<Arc<MiseOutputCallback>>,
    ) -> MiseSystemCommandResult {
        let started = Instant::now();
        let proxy_environment = read_configured_mise_proxy_environment();
        let parent_path = std::env::var("PATH").ok();
        let environment = build_system_environment(parent_path.as_deref(), &proxy_environment);

        let mut command = tokio::process::Command::new(executable);
        command.args(arguments);
        command.env_clear();
        command.envs(&environment);
        command.stdin(std::process::Stdio::null());
        command.stdout(std::process::Stdio::piped());
        command.stderr(std::process::Stdio::piped());

        let mut child = match command.spawn() {
            Ok(child) => child,
            // Port of the `ProcessException` branch.
            Err(error) => {
                return MiseSystemCommandResult {
                    stdout: String::new(),
                    stderr: error.to_string(),
                    exit_code: -1,
                    duration: started.elapsed(),
                };
            }
        };

        let stdout_pipe = child.stdout.take();
        let stderr_pipe = child.stderr.take();
        let stdout_task = stdout_pipe.map(|pipe| {
            tokio::spawn(collect_pipe_output(
                pipe,
                MiseCommandOutputSource::Stdout,
                on_output.clone(),
            ))
        });
        let stderr_task = stderr_pipe.map(|pipe| {
            tokio::spawn(collect_pipe_output(
                pipe,
                MiseCommandOutputSource::Stderr,
                on_output,
            ))
        });

        let mut timed_out = false;
        let exit_code = match tokio::time::timeout(timeout, child.wait()).await {
            Ok(Ok(status)) => status.code().unwrap_or(-1),
            Ok(Err(error)) => {
                return MiseSystemCommandResult {
                    stdout: String::new(),
                    stderr: error.to_string(),
                    exit_code: -1,
                    duration: started.elapsed(),
                };
            }
            // Port of the `TimeoutException` branch; the Rust ladder also
            // reaps the child so no zombie remains.
            Err(_) => {
                timed_out = true;
                terminate_child(&mut child).await;
                let _ = child.wait().await;
                -1
            }
        };

        let mut stdout = String::new();
        let mut stderr = String::new();
        if let Some(task) = stdout_task {
            if let Ok(bytes) = task.await {
                stdout = String::from_utf8_lossy(&bytes).into_owned();
            }
        }
        if let Some(task) = stderr_task {
            if let Ok(bytes) = task.await {
                stderr = String::from_utf8_lossy(&bytes).into_owned();
            }
        }
        if timed_out {
            let notice = format!(
                "command timed out after {}s and was terminated.",
                timeout.as_secs()
            );
            stderr = if stderr.trim().is_empty() {
                notice
            } else {
                format!("{}\n{}", stderr.trim(), notice)
            };
        }

        MiseSystemCommandResult {
            stdout,
            stderr,
            exit_code,
            duration: started.elapsed(),
        }
    }
}

/// Port of Dart's `…firstWhere((line) => line.isNotEmpty, orElse: () => '')`.
pub fn first_non_empty_line(output: &str) -> String {
    output
        .lines()
        .map(|line| line.trim())
        .find(|line| !line.is_empty())
        .unwrap_or("")
        .to_string()
}

// ===========================================================================
// Path helpers (port of `_normalizePath` / `_pathIsInside` / `_samePath`)
// ===========================================================================

/// Port of `_normalizePath`: trim, `\` → `/`, strip trailing `/`, lowercase.
pub fn normalize_path(path: &str) -> String {
    path.trim()
        .replace('\\', "/")
        .trim_end_matches('/')
        .to_lowercase()
}

/// Port of `_pathIsInside`.
pub fn path_is_inside(path: &str, parent: &str) -> bool {
    let normalized_path = normalize_path(path);
    let normalized_parent = normalize_path(parent);
    normalized_path == normalized_parent
        || normalized_path.starts_with(&format!("{normalized_parent}/"))
}

/// Port of `_samePath`.
pub fn same_path(left: &str, right: &str) -> bool {
    normalize_path(left) == normalize_path(right)
}

fn home_directory() -> Option<String> {
    ["HOME", "USERPROFILE"]
        .iter()
        .find_map(|key| std::env::var(key).ok().filter(|value| !value.is_empty()))
}

// ===========================================================================
// Install-source detection (port of `_detectUpgradeCommand`, extended with
// npm and cargo)
// ===========================================================================

fn cargo_prefix_directory(cargo_home: Option<String>, home: Option<String>) -> Option<String> {
    let cargo_home = cargo_home
        .filter(|value| !value.trim().is_empty())
        .map(|value| value.trim().to_string())
        .or_else(|| home.map(|home| format!("{home}/.cargo")))?;
    Some(format!("{cargo_home}/bin"))
}

/// Port of `_detectHomebrewCommand`.
async fn detect_homebrew_command(
    executable_path: Option<&str>,
    runner: &dyn SystemCommandRunner,
) -> Option<MiseUpgradeCommand> {
    if !cfg!(target_os = "macos") && !cfg!(target_os = "linux") {
        return None;
    }

    let brew = runner
        .find_executable(&[
            "/opt/homebrew/bin/brew",
            "/usr/local/bin/brew",
            "/home/linuxbrew/.linuxbrew/bin/brew",
            "brew",
        ])
        .await?;
    let prefix_result = runner
        .run(&brew, &["--prefix", "mise"], Duration::from_secs(5), None)
        .await;
    if !prefix_result.is_success() {
        return None;
    }
    let prefix = first_non_empty_line(&prefix_result.stdout);
    if prefix.is_empty() {
        return None;
    }

    let resolved_prefix = runner.resolve_path(&prefix).await.unwrap_or(prefix);
    let active_path = executable_path.unwrap_or("");
    let active_looks_homebrew =
        active_path.contains("/Cellar/mise/") || active_path.contains("/homebrew/");
    if !active_path.is_empty()
        && !path_is_inside(active_path, &resolved_prefix)
        && !active_looks_homebrew
    {
        return None;
    }

    Some(MiseUpgradeCommand::package_manager(
        brew,
        &["upgrade", "mise"],
        "brew upgrade mise",
        "Homebrew",
    ))
}

/// Port of `_detectScoopCommand`.
async fn detect_scoop_command(
    executable_path: Option<&str>,
    runner: &dyn SystemCommandRunner,
) -> Option<MiseUpgradeCommand> {
    let scoop = runner.find_executable(&["scoop", "scoop.cmd"]).await?;

    let active_path = executable_path.unwrap_or("");
    let which_result = runner
        .run(&scoop, &["which", "mise"], Duration::from_secs(5), None)
        .await;
    let scoop_path = first_non_empty_line(&which_result.stdout);
    let resolved_scoop_path = if scoop_path.is_empty() {
        None
    } else {
        runner.resolve_path(&scoop_path).await.or(Some(scoop_path))
    };
    let active_looks_scoop = normalize_path(active_path).contains("/scoop/apps/mise/");
    if resolved_scoop_path.is_some()
        && !active_path.is_empty()
        && !same_path(active_path, resolved_scoop_path.as_deref().unwrap_or(""))
        && !active_looks_scoop
    {
        return None;
    }

    if resolved_scoop_path.is_none() && !active_looks_scoop {
        let list_result = runner
            .run(&scoop, &["list", "mise"], Duration::from_secs(5), None)
            .await;
        if !list_result.is_success() {
            return None;
        }
    }

    Some(MiseUpgradeCommand::package_manager(
        scoop,
        &["update", "mise"],
        "scoop update mise",
        "Scoop",
    ))
}

/// Port of `_detectWingetCommand`.
async fn detect_winget_command(
    executable_path: Option<&str>,
    runner: &dyn SystemCommandRunner,
) -> Option<MiseUpgradeCommand> {
    let winget = runner.find_executable(&["winget"]).await?;

    let list_result = runner
        .run(
            &winget,
            &["list", "--id", "jdx.mise", "--exact"],
            Duration::from_secs(10),
            None,
        )
        .await;
    if !list_result.is_success() {
        return None;
    }

    let active_path = executable_path.unwrap_or("");
    let normalized_active_path = normalize_path(active_path);
    let active_is_concrete_path =
        normalized_active_path.contains('/') || normalized_active_path.contains(':');
    let active_looks_winget = normalized_active_path.contains("/winget/")
        || normalized_active_path.contains("/microsoft/winget/")
        || normalized_active_path.contains("jdx.mise");
    if active_is_concrete_path && !active_looks_winget {
        return None;
    }

    Some(MiseUpgradeCommand::package_manager(
        winget,
        &[
            "upgrade",
            "--id",
            "jdx.mise",
            "--exact",
            "--accept-package-agreements",
            "--accept-source-agreements",
        ],
        "winget upgrade jdx.mise",
        "winget",
    ))
}

/// mise installed through the npm global package `@jdx/mise` (Rust-side
/// extension; Dart fell back to self-update here).
async fn detect_npm_command(
    executable_path: Option<&str>,
    runner: &dyn SystemCommandRunner,
) -> Option<MiseUpgradeCommand> {
    let npm = runner.find_executable(&["npm", "npm.cmd"]).await?;

    // `npm ls -g <pkg>` exits non-zero when the package is absent.
    let listing = runner
        .run(
            &npm,
            &["ls", "-g", "@jdx/mise", "--depth=0"],
            Duration::from_secs(10),
            None,
        )
        .await;
    if !listing.is_success() {
        return None;
    }

    let active_path = executable_path.unwrap_or("");
    let active_looks_npm = normalize_path(active_path).contains("/node_modules/@jdx/mise/");
    if !active_path.is_empty() && !active_looks_npm {
        return None;
    }

    Some(MiseUpgradeCommand::package_manager(
        npm,
        &["install", "-g", "@jdx/mise@latest"],
        "npm install -g @jdx/mise@latest",
        "npm",
    ))
}

/// mise installed through `cargo install mise` (Rust-side extension).
async fn detect_cargo_command_with_home(
    executable_path: Option<&str>,
    runner: &dyn SystemCommandRunner,
    cargo_home: Option<String>,
) -> Option<MiseUpgradeCommand> {
    let cargo = runner.find_executable(&["cargo", "cargo.exe"]).await?;

    let listing = runner
        .run(
            &cargo,
            &["install", "--list"],
            Duration::from_secs(10),
            None,
        )
        .await;
    if !listing.is_success() {
        return None;
    }
    // `cargo install --list` prints one `mise v<version>:` header per crate.
    if !listing
        .stdout
        .lines()
        .any(|line| line.trim().starts_with("mise v"))
    {
        return None;
    }

    let prefix = cargo_prefix_directory(cargo_home, home_directory()).unwrap_or_default();
    let resolved_prefix = runner.resolve_path(&prefix).await.unwrap_or(prefix);
    let active_path = executable_path.unwrap_or("");
    let active_looks_cargo = normalize_path(active_path).contains("/.cargo/bin/");
    if !active_path.is_empty()
        && !path_is_inside(active_path, &resolved_prefix)
        && !active_looks_cargo
    {
        return None;
    }

    Some(MiseUpgradeCommand::package_manager(
        cargo,
        &["install", "mise"],
        "cargo install mise",
        "Cargo",
    ))
}

async fn detect_cargo_command(
    executable_path: Option<&str>,
    runner: &dyn SystemCommandRunner,
) -> Option<MiseUpgradeCommand> {
    let cargo_home = std::env::var("CARGO_HOME").ok();
    detect_cargo_command_with_home(executable_path, runner, cargo_home).await
}

/// Port of `_detectUpgradeCommand`, with the platform flags injected so the
/// Scoop/winget branches stay testable on non-Windows hosts.
pub async fn detect_upgrade_command(
    executable_path: Option<&str>,
    runner: &dyn SystemCommandRunner,
) -> MiseUpgradeCommand {
    detect_upgrade_command_for_platform(
        executable_path,
        runner,
        cfg!(windows),
        cfg!(target_os = "macos") || cfg!(target_os = "linux"),
    )
    .await
}

pub(crate) async fn detect_upgrade_command_for_platform(
    executable_path: Option<&str>,
    runner: &dyn SystemCommandRunner,
    windows: bool,
    unix_like: bool,
) -> MiseUpgradeCommand {
    if unix_like {
        if let Some(command) = detect_homebrew_command(executable_path, runner).await {
            return command;
        }
    }

    if windows {
        if let Some(command) = detect_scoop_command(executable_path, runner).await {
            return command;
        }
        if let Some(command) = detect_winget_command(executable_path, runner).await {
            return command;
        }
    }

    if let Some(command) = detect_npm_command(executable_path, runner).await {
        return command;
    }
    if let Some(command) = detect_cargo_command(executable_path, runner).await {
        return command;
    }
    MiseUpgradeCommand::self_update()
}

// ===========================================================================
// GitHub latest release (port of `_loadLatestRelease`)
// ===========================================================================

/// Port of `_MiseReleaseRef`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MiseReleaseRef {
    pub tag_name: String,
    pub release_url: String,
}

/// Pure JSON parsing half of `_loadLatestRelease`, so the mapping rules are
/// testable without network access.
pub fn parse_latest_release_json(payload: &serde_json::Value) -> Result<MiseReleaseRef, String> {
    let object = payload
        .as_object()
        .ok_or_else(|| "Expected GitHub API object response".to_string())?;
    let tag_name = object
        .get("tag_name")
        .and_then(|value| value.as_str())
        .map(|value| value.trim().to_string());
    let release_url = object
        .get("html_url")
        .and_then(|value| value.as_str())
        .map(|value| value.trim().to_string());

    let tag_name = match tag_name {
        Some(tag) if !tag.is_empty() => tag,
        _ => return Err("Missing mise release tag_name".to_string()),
    };
    let release_url = match release_url {
        Some(url) if !url.is_empty() => url,
        _ => format!("https://github.com/jdx/mise/releases/tag/{tag_name}"),
    };
    Ok(MiseReleaseRef {
        tag_name,
        release_url,
    })
}

const GITHUB_REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

/// Network half of `_loadLatestRelease`: a thin reqwest call with the same
/// headers and timeout as the Dart `HttpClient` request.
async fn fetch_latest_release_json() -> Result<serde_json::Value, String> {
    let url = format!("{MISE_GITHUB_API_BASE}/releases/latest");
    tokio::task::spawn_blocking(move || {
        let proxy_environment = read_configured_mise_proxy_environment();
        let mut builder = reqwest::blocking::Client::builder()
            .connect_timeout(Duration::from_secs(8))
            .timeout(GITHUB_REQUEST_TIMEOUT)
            .user_agent("mise_gui-mise-update-checker");
        // Port of `configureHttpClientProxy`: only the proxy configured in
        // the mise global config applies; otherwise go direct.
        let configured_proxy = ["https_proxy", "HTTPS_PROXY", "all_proxy", "ALL_PROXY"]
            .iter()
            .find_map(|key| {
                proxy_environment
                    .get(*key)
                    .map(|value| value.trim().to_string())
            })
            .filter(|value| !value.is_empty());
        if let Some(proxy) = configured_proxy {
            let proxy = reqwest::Proxy::all(&proxy)
                .map_err(|error| format!("Invalid mise proxy configuration: {error}"))?;
            builder = builder.proxy(proxy);
        } else {
            builder = builder.no_proxy();
        }
        let client = builder
            .build()
            .map_err(|error| format!("Failed to build HTTP client: {error}"))?;
        let response = client
            .get(&url)
            .header("Accept", "application/vnd.github+json")
            .header("X-GitHub-Api-Version", "2022-11-28")
            .send()
            .map_err(|error| format!("GitHub request failed: {error}"))?;
        let status = response.status();
        let body = response
            .text()
            .map_err(|error| format!("Failed to read GitHub response: {error}"))?;
        if status.as_u16() != 200 {
            return Err(format!("Unexpected response {} for {url}", status.as_u16()));
        }
        serde_json::from_str(&body)
            .map_err(|error| format!("Failed to decode GitHub response: {error}"))
    })
    .await
    .map_err(|error| format!("GitHub update check task failed: {error}"))?
}

pub async fn fetch_latest_release() -> Result<MiseReleaseRef, String> {
    let payload = fetch_latest_release_json().await?;
    parse_latest_release_json(&payload)
}

// ===========================================================================
// Check + run (port of `checkForUpdate` / `selfUpdate`)
// ===========================================================================

/// Frontend payload for `mise_check_self_update` (port of
/// `MiseSelfUpdateInfo` with its private `_upgradeCommand` inlined).
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MiseSelfUpdateInfo {
    pub current_version: String,
    pub latest_version: String,
    pub tag_name: String,
    pub release_url: String,
    pub has_update: bool,
    pub install_source: String,
    pub upgrade_command: String,
    pub executable: String,
    pub arguments: Vec<String>,
    pub working_directory: Option<String>,
    pub uses_package_manager: bool,
    pub use_mise_process_service: bool,
}

/// Port of `_loadCurrentVersion`.
async fn load_current_version(process: &dyn MiseProcessApi) -> Result<String, String> {
    let request = MiseCommandRequest::new(["--version"]).with_timeout(Duration::from_secs(5));
    let result = process
        .run(&request)
        .await
        .map_err(|error| error.to_string())?;
    let first_line = first_non_empty_line(&result.stdout);
    let regex = regex::Regex::new(r"(\d+(?:\.\d+){1,3})").expect("valid version regex");
    Ok(regex
        .captures(&first_line)
        .and_then(|captures| captures.get(1))
        .map(|matched| matched.as_str().to_string())
        .unwrap_or(first_line))
}

/// Port of `_resolveMiseExecutablePath` (the Rust seam cannot throw, so the
/// `catch (_) => null` branch collapses).
async fn resolve_mise_executable_path(
    process: &dyn MiseProcessApi,
    runner: &dyn SystemCommandRunner,
) -> Option<String> {
    let path = process.resolve_executable_path().await;
    runner.resolve_path(&path).await.or(Some(path))
}

fn build_info(
    current_version: String,
    latest_version: String,
    release: MiseReleaseRef,
    upgrade: MiseUpgradeCommand,
) -> MiseSelfUpdateInfo {
    let has_update =
        compare_release_versions(&latest_version, &current_version) == Ordering::Greater;
    MiseSelfUpdateInfo {
        current_version,
        latest_version,
        tag_name: release.tag_name,
        release_url: release.release_url,
        has_update,
        install_source: upgrade.install_source_label.to_string(),
        upgrade_command: upgrade.display_command.clone(),
        executable: upgrade.executable,
        arguments: upgrade.arguments,
        working_directory: upgrade.working_directory,
        uses_package_manager: upgrade.uses_package_manager,
        use_mise_process_service: upgrade.use_mise_process_service,
    }
}

/// Port of `checkForUpdate` against a release fetched up-front, with the
/// runner injected for tests.
pub(crate) async fn check_for_update_with_runner(
    process: &dyn MiseProcessApi,
    runner: &dyn SystemCommandRunner,
    release: MiseReleaseRef,
) -> Result<MiseSelfUpdateInfo, String> {
    let current_version = load_current_version(process).await?;
    let latest_version = normalize_release_version(&release.tag_name);
    let executable_path = resolve_mise_executable_path(process, runner).await;
    let upgrade = detect_upgrade_command(executable_path.as_deref(), runner).await;
    Ok(build_info(
        current_version,
        latest_version,
        release,
        upgrade,
    ))
}

/// Port of `checkForUpdate`.
pub async fn check_for_update(process: &dyn MiseProcessApi) -> Result<MiseSelfUpdateInfo, String> {
    let release = fetch_latest_release().await?;
    check_for_update_with_runner(process, &LocalSystemCommandRunner::new(), release).await
}

/// Port of `MiseSelfUpdateResult`.
#[derive(Debug, Clone)]
pub struct MiseSelfUpdateRunResult {
    pub command: String,
    pub stdout: String,
    pub stderr: String,
    pub exit_code: i32,
    pub duration: Duration,
}

impl MiseSelfUpdateRunResult {
    pub fn is_success(&self) -> bool {
        self.exit_code == 0
    }

    /// Port of `_snippet`.
    fn snippet(text: &str) -> Option<String> {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return None;
        }
        Some(trimmed.lines().take(3).collect::<Vec<_>>().join("\n"))
    }

    pub fn stdout_snippet(&self) -> Option<String> {
        Self::snippet(&self.stdout)
    }

    pub fn stderr_snippet(&self) -> Option<String> {
        Self::snippet(&self.stderr)
    }

    pub fn to_payload(&self) -> MiseSelfUpdateRunPayload {
        MiseSelfUpdateRunPayload {
            command: self.command.clone(),
            stdout: self.stdout.clone(),
            stderr: self.stderr.clone(),
            exit_code: self.exit_code,
            duration_ms: self.duration.as_millis() as u64,
            is_success: self.is_success(),
            stdout_snippet: self.stdout_snippet(),
            stderr_snippet: self.stderr_snippet(),
        }
    }
}

/// Frontend payload for `mise_run_self_update`.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MiseSelfUpdateRunPayload {
    pub command: String,
    pub stdout: String,
    pub stderr: String,
    pub exit_code: i32,
    pub duration_ms: u64,
    pub is_success: bool,
    pub stdout_snippet: Option<String>,
    pub stderr_snippet: Option<String>,
}

/// Port of `selfUpdate`: self-update goes through the mise process service,
/// package-manager upgrades run through the system runner.
pub async fn run_upgrade(
    process: &dyn MiseProcessApi,
    runner: &dyn SystemCommandRunner,
    upgrade: &MiseUpgradeCommand,
    on_output: Option<Arc<MiseOutputCallback>>,
) -> MiseSelfUpdateRunResult {
    let command = upgrade.display_command.clone();
    let result = if upgrade.use_mise_process_service {
        let mut request = MiseCommandRequest::new(upgrade.arguments.iter().cloned())
            .with_allow_non_zero_exit()
            .with_prefer_shell_execution()
            .with_timeout(Duration::from_secs(5 * 60));
        if let Some(callback) = on_output {
            request = request.with_on_output(callback);
        }
        match process.run(&request).await {
            Ok(result) => MiseSelfUpdateRunResult {
                command,
                stdout: result.stdout,
                stderr: result.stderr,
                exit_code: result.exit_code,
                duration: result.duration,
            },
            // Dart rethrows launch failures; the Rust command layer reports
            // them in-band so the frontend history entry still records it.
            Err(error) => MiseSelfUpdateRunResult {
                command,
                stdout: String::new(),
                stderr: error.to_string(),
                exit_code: error.exit_code,
                duration: Duration::ZERO,
            },
        }
    } else {
        let argument_refs: Vec<&str> = upgrade.arguments.iter().map(String::as_str).collect();
        let result = runner
            .run(
                &upgrade.executable,
                &argument_refs,
                Duration::from_secs(10 * 60),
                on_output,
            )
            .await;
        MiseSelfUpdateRunResult {
            command,
            stdout: result.stdout,
            stderr: result.stderr,
            exit_code: result.exit_code,
            duration: result.duration,
        }
    };
    result
}

/// Resolves the current mise path and detects the upgrade command, shared by
/// the check and run commands.
pub async fn detect_upgrade_command_for_current_install(
    process: &dyn MiseProcessApi,
    runner: &dyn SystemCommandRunner,
) -> MiseUpgradeCommand {
    let executable_path = resolve_mise_executable_path(process, runner).await;
    detect_upgrade_command(executable_path.as_deref(), runner).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::process::MiseProcessResult;
    use std::sync::Mutex;

    // ------------------------------------------------------------------
    // Fakes
    // ------------------------------------------------------------------

    #[derive(Debug, Clone)]
    struct FakeResponse {
        stdout: String,
        stderr: String,
        exit_code: i32,
    }

    impl FakeResponse {
        fn success(stdout: &str) -> FakeResponse {
            FakeResponse {
                stdout: stdout.to_string(),
                stderr: String::new(),
                exit_code: 0,
            }
        }

        fn failure(stderr: &str, exit_code: i32) -> FakeResponse {
            FakeResponse {
                stdout: String::new(),
                stderr: stderr.to_string(),
                exit_code,
            }
        }
    }

    #[derive(Debug, Default)]
    struct FakeSystemRunner {
        executables: Mutex<HashMap<String, String>>,
        resolves: Mutex<HashMap<String, String>>,
        responses: Mutex<HashMap<String, FakeResponse>>,
        invoked: Mutex<Vec<String>>,
    }

    impl FakeSystemRunner {
        fn new() -> FakeSystemRunner {
            FakeSystemRunner::default()
        }

        fn with_executable(self, candidate: &str, resolved: &str) -> Self {
            self.executables
                .lock()
                .unwrap()
                .insert(candidate.to_string(), resolved.to_string());
            self
        }

        fn with_resolve(self, path: &str, resolved: &str) -> Self {
            self.resolves
                .lock()
                .unwrap()
                .insert(path.to_string(), resolved.to_string());
            self
        }

        fn with_response(self, command: &str, response: FakeResponse) -> Self {
            self.responses
                .lock()
                .unwrap()
                .insert(command.to_string(), response);
            self
        }

        fn invoked_commands(&self) -> Vec<String> {
            self.invoked.lock().unwrap().clone()
        }
    }

    #[async_trait::async_trait]
    impl SystemCommandRunner for FakeSystemRunner {
        async fn find_executable(&self, candidates: &[&str]) -> Option<String> {
            let executables = self.executables.lock().unwrap();
            for candidate in candidates {
                let trimmed = candidate.trim();
                if trimmed.is_empty() {
                    continue;
                }
                if let Some(resolved) = executables.get(trimmed) {
                    return Some(resolved.clone());
                }
            }
            None
        }

        async fn resolve_path(&self, path: &str) -> Option<String> {
            self.resolves.lock().unwrap().get(path.trim()).cloned()
        }

        async fn run(
            &self,
            executable: &str,
            arguments: &[&str],
            _timeout: Duration,
            _on_output: Option<Arc<MiseOutputCallback>>,
        ) -> MiseSystemCommandResult {
            let key = format!("{executable} {}", arguments.join(" "));
            self.invoked.lock().unwrap().push(key.clone());
            let responses = self.responses.lock().unwrap();
            let response = responses.get(&key).cloned().unwrap_or(FakeResponse {
                stdout: String::new(),
                stderr: format!("unexpected command: {key}"),
                exit_code: 127,
            });
            MiseSystemCommandResult {
                stdout: response.stdout,
                stderr: response.stderr,
                exit_code: response.exit_code,
                duration: Duration::from_millis(1),
            }
        }
    }

    #[derive(Debug, Default)]
    struct FakeUpdateProcess {
        version_stdout: String,
        fail_version: bool,
        recorded: Mutex<Vec<String>>,
    }

    impl FakeUpdateProcess {
        fn describe(&self, request: &MiseCommandRequest) -> String {
            format!(
                "allow_non_zero={} prefer_shell={} timeout_ms={} args={}",
                request.allow_non_zero_exit,
                request.prefer_shell_execution,
                request.timeout.as_millis(),
                request.arguments.join(" ")
            )
        }
    }

    #[async_trait::async_trait]
    impl MiseProcessApi for FakeUpdateProcess {
        async fn run(
            &self,
            request: &MiseCommandRequest,
        ) -> Result<MiseProcessResult, crate::process::MiseProcessError> {
            self.recorded.lock().unwrap().push(self.describe(request));
            if self.fail_version {
                return Err(crate::process::MiseProcessError::new(
                    "mise command failed",
                    "no mise",
                    -1,
                ));
            }
            Ok(MiseProcessResult {
                command: "mise --version".to_string(),
                stdout: self.version_stdout.clone(),
                stderr: String::new(),
                exit_code: 0,
                used_shell: false,
                duration: Duration::from_millis(2),
            })
        }

        async fn run_shell_capture(
            &self,
            _script: &str,
        ) -> Result<MiseProcessResult, crate::process::MiseProcessError> {
            panic!("run_shell_capture is not used by the self-update flow")
        }

        async fn resolve_executable_path(&self) -> String {
            "/opt/homebrew/bin/mise".to_string()
        }

        async fn inspect_shell_environment(&self) -> crate::models::ShellEnvironmentLoadResult {
            crate::models::ShellEnvironmentLoadResult::fallback("test fake")
        }

        async fn inspect_windows_shim_path(&self) -> crate::models::WindowsShimPathStatus {
            crate::models::WindowsShimPathStatus::unsupported()
        }

        fn configured_executable_path(&self) -> Option<String> {
            None
        }
    }

    fn release(tag: &str) -> MiseReleaseRef {
        MiseReleaseRef {
            tag_name: tag.to_string(),
            release_url: format!("https://github.com/jdx/mise/releases/tag/{tag}"),
        }
    }

    // ------------------------------------------------------------------
    // Version helpers — port of the `normalizeReleaseVersion` /
    // `compareReleaseVersions` tests in the Dart app-update service.
    // ------------------------------------------------------------------

    #[test]
    fn normalizes_release_versions() {
        assert_eq!(
            normalize_release_version("refs/tags/v2025.1.2+build.1"),
            "2025.1.2"
        );
        assert_eq!(normalize_release_version("V1.2.3"), "1.2.3");
        assert_eq!(normalize_release_version("  v1.2.3  "), "1.2.3");
        assert_eq!(normalize_release_version("1.2.3+meta"), "1.2.3");
        assert_eq!(normalize_release_version(""), "");
        assert_eq!(normalize_release_version("v"), "");
    }

    #[test]
    fn compares_release_versions_like_dart() {
        use Ordering::{Equal, Greater, Less};
        assert_eq!(compare_release_versions("1.2.3", "1.2.3"), Equal);
        assert_eq!(compare_release_versions("1.2", "1.2.0"), Equal);
        assert_eq!(compare_release_versions("1.2.0+build", "1.2.0"), Equal);
        assert_eq!(compare_release_versions("2.0.0", "1.9.9"), Greater);
        assert_eq!(compare_release_versions("1.10.0", "1.9.0"), Greater);
        assert_eq!(compare_release_versions("1.2.3", "1.2.4"), Less);
        assert_eq!(compare_release_versions("1.0.0-rc.1", "1.0.0"), Less);
        assert_eq!(compare_release_versions("1.0.0", "1.0.0-rc.1"), Greater);
        assert_eq!(
            compare_release_versions("1.0.0-alpha", "1.0.0-alpha.1"),
            Less
        );
        assert_eq!(compare_release_versions("1.0.0-1", "1.0.0-alpha"), Less);
        assert_eq!(compare_release_versions("1.0.0-alpha", "1.0.0-beta"), Less);
        // Numeric pre-release tokens beat text tokens, like Dart.
        assert_eq!(compare_release_versions("1.0.0-2", "1.0.0-10"), Less);
    }

    #[test]
    fn dart_int_parse_matches_dart_try_parse() {
        assert_eq!(dart_int_parse("12"), Some(12));
        assert_eq!(dart_int_parse("+3"), Some(3));
        assert_eq!(dart_int_parse("-4"), Some(-4));
        assert_eq!(dart_int_parse(" 5"), None);
        assert_eq!(dart_int_parse("5 "), None);
        assert_eq!(dart_int_parse("a"), None);
        assert_eq!(dart_int_parse(""), None);
    }

    // ------------------------------------------------------------------
    // GitHub release parsing
    // ------------------------------------------------------------------

    #[test]
    fn parses_latest_release_payload() {
        let payload = serde_json::json!({
            "tag_name": " v2025.12.0 ",
            "html_url": "https://github.com/jdx/mise/releases/tag/v2025.12.0",
            "name": "mise v2025.12.0",
        });
        let parsed = parse_latest_release_json(&payload).expect("parses");
        assert_eq!(parsed.tag_name, "v2025.12.0");
        assert_eq!(
            parsed.release_url,
            "https://github.com/jdx/mise/releases/tag/v2025.12.0"
        );
    }

    #[test]
    fn falls_back_when_html_url_missing() {
        let payload = serde_json::json!({ "tag_name": "v2025.12.0" });
        let parsed = parse_latest_release_json(&payload).expect("parses");
        assert_eq!(
            parsed.release_url,
            "https://github.com/jdx/mise/releases/tag/v2025.12.0"
        );
    }

    #[test]
    fn rejects_payload_without_tag_name() {
        let payload = serde_json::json!({ "html_url": "https://example.com" });
        let error = parse_latest_release_json(&payload).expect_err("missing tag");
        assert_eq!(error, "Missing mise release tag_name");

        let payload = serde_json::json!({ "tag_name": "   " });
        let error = parse_latest_release_json(&payload).expect_err("blank tag");
        assert_eq!(error, "Missing mise release tag_name");
    }

    #[test]
    fn rejects_non_object_payload() {
        let payload = serde_json::json!([1, 2, 3]);
        let error = parse_latest_release_json(&payload).expect_err("not an object");
        assert_eq!(error, "Expected GitHub API object response");
    }

    // ------------------------------------------------------------------
    // Upgrade command constructors
    // ------------------------------------------------------------------

    #[test]
    fn self_update_command_matches_dart_defaults() {
        let command = MiseUpgradeCommand::self_update();
        assert_eq!(command.executable, "mise");
        assert_eq!(command.arguments, vec!["self-update", "--yes"]);
        assert_eq!(command.display_command, "mise self-update --yes");
        assert_eq!(command.install_source_label, "直接安装");
        assert!(!command.uses_package_manager);
        assert!(command.use_mise_process_service);
        assert_eq!(command.working_directory, None);
    }

    #[test]
    fn package_manager_command_marks_package_manager_fields() {
        let command = MiseUpgradeCommand::package_manager(
            "brew",
            &["upgrade", "mise"],
            "brew upgrade mise",
            "Homebrew",
        );
        assert_eq!(command.executable, "brew");
        assert_eq!(command.arguments, vec!["upgrade", "mise"]);
        assert_eq!(command.install_source_label, "Homebrew");
        assert!(command.uses_package_manager);
        assert!(!command.use_mise_process_service);
    }

    // ------------------------------------------------------------------
    // Path helpers
    // ------------------------------------------------------------------

    #[test]
    fn normalizes_paths_for_comparison() {
        assert_eq!(
            normalize_path(" /Users/u/.cargo/bin/mise.exe "),
            "/users/u/.cargo/bin/mise.exe"
        );
        assert_eq!(normalize_path("C:\\Users\\u\\mise\\"), "c:/users/u/mise");
        assert!(same_path("/Users/U/Mise/", "/users/u/mise"));
        assert!(!same_path("/a/b", "/a/c"));
        assert!(path_is_inside("/a/b/c", "/a/b"));
        assert!(path_is_inside("/a/b", "/a/b"));
        assert!(!path_is_inside("/a/bc", "/a/b"));
        assert!(!path_is_inside("/x/y", "/a/b"));
    }

    #[test]
    fn first_non_empty_line_skips_blank_lines() {
        assert_eq!(
            first_non_empty_line("\n  \n/opt/homebrew\nnext"),
            "/opt/homebrew"
        );
        assert_eq!(first_non_empty_line("   \n\t\n"), "");
    }

    #[test]
    fn is_path_like_detection() {
        assert!(is_path_like("/opt/homebrew/bin/brew"));
        assert!(is_path_like("C:\\tools\\brew"));
        assert!(is_path_like("./brew"));
        assert!(is_path_like("~/bin/brew"));
        assert!(!is_path_like("brew"));
    }

    #[test]
    fn finds_executable_on_path_entries_and_extras() {
        let dir = tempfile::tempdir().expect("tempdir");
        let brew = dir.path().join("brew");
        std::fs::write(&brew, "#!/bin/sh").expect("write brew");

        let found = find_executable_on_path("brew", &dir.path().to_string_lossy(), &[]);
        assert_eq!(found.as_deref(), Some(brew.to_string_lossy().as_ref()));

        let missing = find_executable_on_path("scoop", &dir.path().to_string_lossy(), &[]);
        assert_eq!(missing, None);

        let extra = vec!["/nonexistent-mise-gui-test".to_string()];
        let missing = find_executable_on_path("brew", "", &extra);
        assert_eq!(missing, None);
    }

    #[test]
    fn builds_system_environment_with_curated_path() {
        let mut proxy = HashMap::new();
        proxy.insert(
            "HTTPS_PROXY".to_string(),
            "http://127.0.0.1:8080".to_string(),
        );
        let environment = build_system_environment(Some("/usr/local/bin:/usr/local/bin"), &proxy);

        assert_eq!(
            environment.get("HTTPS_PROXY").map(String::as_str),
            Some("http://127.0.0.1:8080")
        );
        if cfg!(windows) {
            let path = environment.get("PATH").cloned().unwrap_or_default();
            assert!(path.contains("/usr/local/bin"));
        } else {
            // Parent entries first, deduplicated, then the curated dirs.
            let path = environment.get("PATH").cloned().unwrap_or_default();
            let entries: Vec<&str> = path.split(':').collect();
            assert_eq!(entries.first(), Some(&"/usr/local/bin"));
            assert!(entries.contains(&"/opt/homebrew/bin"));
            assert!(entries.contains(&"/usr/bin"));
        }
    }

    // ------------------------------------------------------------------
    // LocalSystemCommandRunner against real processes (Unix only)
    // ------------------------------------------------------------------

    #[cfg(unix)]
    #[tokio::test]
    async fn local_runner_runs_real_command_and_streams_output() {
        let chunks: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let sink = chunks.clone();
        let on_output: Arc<MiseOutputCallback> = Arc::new(move |chunk| {
            sink.lock().unwrap().push(chunk.text);
        });

        let runner = LocalSystemCommandRunner::new();
        let result = runner
            .run(
                "/bin/echo",
                &["hello"],
                Duration::from_secs(10),
                Some(on_output),
            )
            .await;

        assert!(result.is_success(), "stderr: {}", result.stderr);
        assert!(result.stdout.contains("hello"));
        let streamed = chunks.lock().unwrap().join("");
        assert!(streamed.contains("hello"));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn local_runner_reports_timeouts_like_dart() {
        let runner = LocalSystemCommandRunner::new();
        let result = runner
            .run("/bin/sleep", &["5"], Duration::from_millis(200), None)
            .await;

        assert!(!result.is_success());
        assert_eq!(result.exit_code, -1);
        assert!(result
            .stderr
            .contains("command timed out after 0s and was terminated."));
    }

    // ------------------------------------------------------------------
    // Install-source detection (fake runner)
    // ------------------------------------------------------------------

    fn fake_runner_for_brew() -> FakeSystemRunner {
        FakeSystemRunner::new()
            .with_executable("/opt/homebrew/bin/brew", "brew")
            .with_resolve("/opt/homebrew", "/opt/homebrew")
            .with_response(
                "brew --prefix mise",
                FakeResponse::success("/opt/homebrew\n"),
            )
    }

    #[tokio::test]
    async fn detects_homebrew_when_active_path_inside_prefix() {
        let runner = fake_runner_for_brew();
        let command = detect_upgrade_command_for_platform(
            Some("/opt/homebrew/Cellar/mise/2025.12.0/bin/mise"),
            &runner,
            false,
            true,
        )
        .await;
        assert_eq!(
            command,
            MiseUpgradeCommand::package_manager(
                "brew",
                &["upgrade", "mise"],
                "brew upgrade mise",
                "Homebrew",
            )
        );
    }

    #[tokio::test]
    async fn detects_homebrew_for_cellar_paths_outside_prefix() {
        let runner = fake_runner_for_brew();
        // Dart's raw-string heuristic: any path containing `/homebrew/`.
        let command = detect_upgrade_command_for_platform(
            Some("/custom/homebrew/bin/mise"),
            &runner,
            false,
            true,
        )
        .await;
        assert_eq!(command.install_source_label, "Homebrew");
    }

    #[tokio::test]
    async fn homebrew_skipped_when_active_path_elsewhere() {
        let runner = fake_runner_for_brew();
        let command =
            detect_upgrade_command_for_platform(Some("/usr/local/bin/mise"), &runner, false, true)
                .await;
        assert_eq!(command, MiseUpgradeCommand::self_update());
        assert!(runner
            .invoked_commands()
            .contains(&"brew --prefix mise".to_string()));
    }

    #[tokio::test]
    async fn homebrew_detected_without_active_path() {
        let runner = fake_runner_for_brew();
        let command = detect_upgrade_command_for_platform(None, &runner, false, true).await;
        assert_eq!(command.install_source_label, "Homebrew");
    }

    #[tokio::test]
    async fn homebrew_skipped_when_brew_missing() {
        let runner = FakeSystemRunner::new();
        let command = detect_upgrade_command_for_platform(
            Some("/opt/homebrew/bin/mise"),
            &runner,
            false,
            true,
        )
        .await;
        assert_eq!(command, MiseUpgradeCommand::self_update());
        assert!(runner.invoked_commands().is_empty());
    }

    #[tokio::test]
    async fn homebrew_skipped_when_prefix_query_fails() {
        let runner = FakeSystemRunner::new()
            .with_executable("/opt/homebrew/bin/brew", "brew")
            .with_response(
                "brew --prefix mise",
                FakeResponse::failure("brew: command not found", 1),
            );
        let command = detect_upgrade_command_for_platform(
            Some("/opt/homebrew/bin/mise"),
            &runner,
            false,
            true,
        )
        .await;
        assert_eq!(command, MiseUpgradeCommand::self_update());
    }

    #[tokio::test]
    async fn detects_npm_install_source() {
        let runner = FakeSystemRunner::new()
            .with_executable("npm", "npm")
            .with_response("npm ls -g @jdx/mise --depth=0", FakeResponse::success(""));
        let command = detect_upgrade_command_for_platform(
            Some("/usr/lib/node_modules/@jdx/mise/bin/mise"),
            &runner,
            false,
            true,
        )
        .await;
        assert_eq!(
            command,
            MiseUpgradeCommand::package_manager(
                "npm",
                &["install", "-g", "@jdx/mise@latest"],
                "npm install -g @jdx/mise@latest",
                "npm",
            )
        );
    }

    #[tokio::test]
    async fn npm_skipped_when_active_path_not_node_modules() {
        let runner = FakeSystemRunner::new()
            .with_executable("npm", "npm")
            .with_response("npm ls -g @jdx/mise --depth=0", FakeResponse::success(""));
        let command =
            detect_upgrade_command_for_platform(Some("/usr/local/bin/mise"), &runner, false, true)
                .await;
        assert_eq!(command, MiseUpgradeCommand::self_update());
    }

    #[tokio::test]
    async fn npm_skipped_when_package_not_installed() {
        let runner = FakeSystemRunner::new()
            .with_executable("npm", "npm")
            .with_response(
                "npm ls -g @jdx/mise --depth=0",
                FakeResponse::failure("empty", 1),
            );
        let command = detect_upgrade_command_for_platform(
            Some("/usr/lib/node_modules/@jdx/mise/bin/mise"),
            &runner,
            false,
            true,
        )
        .await;
        assert_eq!(command, MiseUpgradeCommand::self_update());
    }

    #[tokio::test]
    async fn detects_cargo_install_source() {
        let runner = FakeSystemRunner::new()
            .with_executable("cargo", "cargo")
            .with_resolve("/home/u/.cargo/bin", "/home/u/.cargo/bin")
            .with_response(
                "cargo install --list",
                FakeResponse::success("mise v2025.12.0:\n  mise\n"),
            );
        let command = detect_cargo_command_with_home(
            Some("/home/u/.cargo/bin/mise"),
            &runner,
            Some("/home/u/.cargo".to_string()),
        )
        .await
        .expect("cargo install detected");
        assert_eq!(
            command,
            MiseUpgradeCommand::package_manager(
                "cargo",
                &["install", "mise"],
                "cargo install mise",
                "Cargo",
            )
        );
    }

    #[tokio::test]
    async fn cargo_skipped_when_active_path_outside_cargo_home() {
        let runner = FakeSystemRunner::new()
            .with_executable("cargo", "cargo")
            .with_resolve("/home/u/.cargo/bin", "/home/u/.cargo/bin")
            .with_response(
                "cargo install --list",
                FakeResponse::success("mise v2025.12.0:\n  mise\n"),
            );
        let command = detect_cargo_command_with_home(
            Some("/opt/homebrew/bin/mise"),
            &runner,
            Some("/home/u/.cargo".to_string()),
        )
        .await;
        assert_eq!(command, None);
    }

    #[tokio::test]
    async fn cargo_skipped_when_crate_not_installed() {
        let runner = FakeSystemRunner::new()
            .with_executable("cargo", "cargo")
            .with_response(
                "cargo install --list",
                FakeResponse::success("ripgrep v1.0:\n"),
            );
        let command = detect_cargo_command_with_home(None, &runner, None).await;
        assert_eq!(command, None);
    }

    #[tokio::test]
    async fn homebrew_takes_priority_over_npm_and_cargo() {
        let runner = fake_runner_for_brew()
            .with_executable("npm", "npm")
            .with_response("npm ls -g @jdx/mise --depth=0", FakeResponse::success(""))
            .with_executable("cargo", "cargo")
            .with_response("cargo install --list", FakeResponse::success("mise v1:\n"));
        let command = detect_upgrade_command_for_platform(
            Some("/opt/homebrew/bin/mise"),
            &runner,
            false,
            true,
        )
        .await;
        assert_eq!(command.install_source_label, "Homebrew");
    }

    #[tokio::test]
    async fn fallback_is_mise_self_update_when_nothing_detected() {
        let runner = FakeSystemRunner::new();
        let command = detect_upgrade_command_for_platform(None, &runner, false, true).await;
        assert_eq!(command, MiseUpgradeCommand::self_update());
    }

    // ------------------------------------------------------------------
    // Scoop / winget (windows flag injected; logic compiles everywhere)
    // ------------------------------------------------------------------

    #[tokio::test]
    async fn detects_scoop_when_active_path_matches() {
        let runner = FakeSystemRunner::new()
            .with_executable("scoop", "scoop")
            .with_resolve(
                "C:\\Users\\u\\scoop\\apps\\mise\\current\\mise.exe",
                "C:\\Users\\u\\scoop\\apps\\mise\\current\\mise.exe",
            )
            .with_response(
                "scoop which mise",
                FakeResponse::success("C:\\Users\\u\\scoop\\apps\\mise\\current\\mise.exe\n"),
            );
        let command = detect_upgrade_command_for_platform(
            Some("C:\\Users\\u\\scoop\\apps\\mise\\current\\mise.exe"),
            &runner,
            true,
            false,
        )
        .await;
        assert_eq!(
            command,
            MiseUpgradeCommand::package_manager(
                "scoop",
                &["update", "mise"],
                "scoop update mise",
                "Scoop",
            )
        );
    }

    #[tokio::test]
    async fn scoop_falls_back_to_list_check() {
        let runner = FakeSystemRunner::new()
            .with_executable("scoop", "scoop")
            .with_response("scoop which mise", FakeResponse::success(""))
            .with_response("scoop list mise", FakeResponse::success("mise 2025.12.0"));
        let command = detect_upgrade_command_for_platform(None, &runner, true, false).await;
        assert_eq!(command.install_source_label, "Scoop");

        let failing = FakeSystemRunner::new()
            .with_executable("scoop", "scoop")
            .with_response("scoop which mise", FakeResponse::success(""))
            .with_response("scoop list mise", FakeResponse::failure("not installed", 1));
        let command = detect_upgrade_command_for_platform(None, &failing, true, false).await;
        assert_eq!(command, MiseUpgradeCommand::self_update());
    }

    #[tokio::test]
    async fn scoop_skipped_when_active_path_elsewhere() {
        let runner = FakeSystemRunner::new()
            .with_executable("scoop", "scoop")
            .with_resolve(
                "C:\\Users\\u\\scoop\\apps\\mise\\current\\mise.exe",
                "C:\\Users\\u\\scoop\\apps\\mise\\current\\mise.exe",
            )
            .with_response(
                "scoop which mise",
                FakeResponse::success("C:\\Users\\u\\scoop\\apps\\mise\\current\\mise.exe\n"),
            );
        let command = detect_upgrade_command_for_platform(
            Some("C:\\Program Files\\mise\\bin\\mise.exe"),
            &runner,
            true,
            false,
        )
        .await;
        assert_eq!(command, MiseUpgradeCommand::self_update());
    }

    #[tokio::test]
    async fn detects_winget_when_list_succeeds_without_active_path() {
        let runner = FakeSystemRunner::new()
            .with_executable("winget", "winget")
            .with_response(
                "winget list --id jdx.mise --exact",
                FakeResponse::success(""),
            );
        let command = detect_upgrade_command_for_platform(None, &runner, true, false).await;
        assert_eq!(command.install_source_label, "winget");
        assert_eq!(command.display_command, "winget upgrade jdx.mise");
    }

    #[tokio::test]
    async fn winget_skipped_for_concrete_foreign_paths() {
        let runner = FakeSystemRunner::new()
            .with_executable("winget", "winget")
            .with_response(
                "winget list --id jdx.mise --exact",
                FakeResponse::success(""),
            );
        let command = detect_upgrade_command_for_platform(
            Some("C:\\Program Files\\mise\\bin\\mise.exe"),
            &runner,
            true,
            false,
        )
        .await;
        assert_eq!(command, MiseUpgradeCommand::self_update());

        let command = detect_upgrade_command_for_platform(
            Some("C:\\Users\\u\\AppData\\Local\\Microsoft\\WinGet\\Packages\\jdx.mise\\mise.exe"),
            &runner,
            true,
            false,
        )
        .await;
        assert_eq!(command.install_source_label, "winget");
    }

    // ------------------------------------------------------------------
    // checkForUpdate / selfUpdate flows
    // ------------------------------------------------------------------

    #[tokio::test]
    async fn check_for_update_reports_update_and_fallback_command() {
        let process = FakeUpdateProcess {
            version_stdout: "mise 2025.1.1 (f8a2c31 2025-12-01)\n".to_string(),
            ..Default::default()
        };
        let runner = FakeSystemRunner::new();
        let info = check_for_update_with_runner(&process, &runner, release("v2025.12.0"))
            .await
            .expect("check ok");

        assert_eq!(info.current_version, "2025.1.1");
        assert_eq!(info.latest_version, "2025.12.0");
        assert_eq!(info.tag_name, "v2025.12.0");
        assert!(info.has_update);
        assert_eq!(info.install_source, "直接安装");
        assert_eq!(info.upgrade_command, "mise self-update --yes");
        assert_eq!(info.executable, "mise");
        assert_eq!(info.arguments, vec!["self-update", "--yes"]);
        assert_eq!(info.working_directory, None);
        assert!(!info.uses_package_manager);
        assert!(info.use_mise_process_service);
    }

    #[tokio::test]
    async fn check_for_update_reports_no_update_for_older_release() {
        let process = FakeUpdateProcess {
            version_stdout: "2026.1.0\n".to_string(),
            ..Default::default()
        };
        let runner = FakeSystemRunner::new();
        let info = check_for_update_with_runner(&process, &runner, release("v2025.12.0"))
            .await
            .expect("check ok");
        assert!(!info.has_update);
    }

    #[tokio::test]
    async fn check_for_update_fails_when_version_load_fails() {
        let process = FakeUpdateProcess {
            fail_version: true,
            ..Default::default()
        };
        let runner = FakeSystemRunner::new();
        let error = check_for_update_with_runner(&process, &runner, release("v2025.12.0"))
            .await
            .expect_err("version failure propagates");
        assert!(error.contains("mise command failed"));
    }

    #[tokio::test]
    async fn run_upgrade_uses_process_service_for_self_update() {
        let process = FakeUpdateProcess::default();
        let runner = FakeSystemRunner::new();
        let upgrade = MiseUpgradeCommand::self_update();
        let result = run_upgrade(&process, &runner, &upgrade, None).await;

        assert_eq!(result.command, "mise self-update --yes");
        assert!(result.is_success());
        let recorded = process.recorded.lock().unwrap();
        assert_eq!(recorded.len(), 1);
        assert_eq!(
            recorded[0],
            "allow_non_zero=true prefer_shell=true timeout_ms=300000 args=self-update --yes"
        );
        // The system runner is never touched for the self-update path.
        assert!(runner.invoked_commands().is_empty());
    }

    #[tokio::test]
    async fn run_upgrade_uses_system_runner_for_package_managers() {
        let process = FakeUpdateProcess::default();
        let runner = FakeSystemRunner::new()
            .with_response("brew upgrade mise", FakeResponse::success("upgraded\n"));
        let upgrade = MiseUpgradeCommand::package_manager(
            "brew",
            &["upgrade", "mise"],
            "brew upgrade mise",
            "Homebrew",
        );
        let result = run_upgrade(&process, &runner, &upgrade, None).await;

        assert_eq!(result.command, "brew upgrade mise");
        assert!(result.is_success());
        assert!(result.stdout.contains("upgraded"));
        assert!(process.recorded.lock().unwrap().is_empty());
        assert_eq!(
            runner.invoked_commands(),
            vec!["brew upgrade mise".to_string()]
        );
    }

    #[tokio::test]
    async fn run_upgrade_reports_launch_failures_in_band() {
        let process = FakeUpdateProcess {
            fail_version: true,
            ..Default::default()
        };
        let runner = FakeSystemRunner::new();
        let upgrade = MiseUpgradeCommand::self_update();
        let result = run_upgrade(&process, &runner, &upgrade, None).await;
        assert!(!result.is_success());
        assert!(result.stderr.contains("mise command failed"));
    }

    #[test]
    fn snippet_keeps_first_three_lines() {
        let result = MiseSelfUpdateRunResult {
            command: "cmd".to_string(),
            stdout: "  a\nb\nc\nd\n".to_string(),
            stderr: "   ".to_string(),
            exit_code: 0,
            duration: Duration::from_millis(5),
        };
        assert_eq!(result.stdout_snippet().as_deref(), Some("a\nb\nc"));
        assert_eq!(result.stderr_snippet(), None);
    }

    #[test]
    fn payload_serializes_camel_case_for_frontend() {
        let info = MiseSelfUpdateInfo {
            current_version: "2025.1.1".to_string(),
            latest_version: "2025.12.0".to_string(),
            tag_name: "v2025.12.0".to_string(),
            release_url: "https://example.com".to_string(),
            has_update: true,
            install_source: "Homebrew".to_string(),
            upgrade_command: "brew upgrade mise".to_string(),
            executable: "brew".to_string(),
            arguments: vec!["upgrade".to_string(), "mise".to_string()],
            working_directory: None,
            uses_package_manager: true,
            use_mise_process_service: false,
        };
        let payload = serde_json::to_value(&info).expect("serializes");
        assert_eq!(payload["currentVersion"], "2025.1.1");
        assert_eq!(payload["latestVersion"], "2025.12.0");
        assert_eq!(payload["tagName"], "v2025.12.0");
        assert_eq!(payload["releaseUrl"], "https://example.com");
        assert_eq!(payload["hasUpdate"], true);
        assert_eq!(payload["installSource"], "Homebrew");
        assert_eq!(payload["upgradeCommand"], "brew upgrade mise");
        assert_eq!(payload["workingDirectory"], serde_json::Value::Null);
        assert_eq!(payload["usesPackageManager"], true);
        assert_eq!(payload["useMiseProcessService"], false);

        let run = MiseSelfUpdateRunPayload {
            command: "cmd".to_string(),
            stdout: String::new(),
            stderr: String::new(),
            exit_code: 0,
            duration_ms: 12,
            is_success: true,
            stdout_snippet: None,
            stderr_snippet: None,
        };
        let payload = serde_json::to_value(&run).expect("serializes");
        assert_eq!(payload["durationMs"], 12);
        assert_eq!(payload["isSuccess"], true);
        assert_eq!(payload["stdoutSnippet"], serde_json::Value::Null);
    }
}
