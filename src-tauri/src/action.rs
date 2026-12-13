//! Port of `lib/services/mise_action_service.dart`.
//!
//! Runs GUI actions as sequences of `mise` CLI commands with streaming
//! progress events, and cleans up stale mise lockfiles after failed
//! installs (`waiting for lock on ...` paths).

use crate::process::{
    MiseCommandOutputChunk, MiseCommandOutputSource, MiseCommandRequest, MiseOutputCallback,
    MiseProcessApi, MiseProcessError,
};
use regex::Regex;
use serde::Serialize;
use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

// ---------------------------------------------------------------------------
// Lockfile cleanup (MiseLockfileSnapshot / Report / Cleaner)
// ---------------------------------------------------------------------------

/// Port of `class MiseLockfileSnapshot`.
#[derive(Debug, Clone, Default)]
pub struct MiseLockfileSnapshot {
    modified_at_by_path: HashMap<String, SystemTime>,
}

/// Port of `class MiseLockfileCleanupReport`.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MiseLockfileCleanupReport {
    removed_paths: Vec<String>,
    failed_paths: Vec<String>,
    detected_paths: Vec<String>,
}

impl MiseLockfileCleanupReport {
    pub fn new(
        removed_paths: Vec<String>,
        failed_paths: Vec<String>,
        detected_paths: Vec<String>,
    ) -> Self {
        Self {
            removed_paths,
            failed_paths,
            detected_paths,
        }
    }

    /// Port of `hasFindings`.
    pub fn has_findings(&self) -> bool {
        !self.removed_paths.is_empty()
            || !self.failed_paths.is_empty()
            || !self.detected_paths.is_empty()
    }

    /// Port of `detail`.
    #[allow(dead_code)] // P5: rendered by the action result sheet (Dart parity).
    pub fn detail(&self) -> Option<String> {
        if !self.has_findings() {
            return None;
        }

        let mut parts: Vec<String> = Vec::new();
        if !self.removed_paths.is_empty() {
            parts.push(format!(
                "已自动清理 {} 个可能残留的 mise 锁文件。",
                self.removed_paths.len()
            ));
            parts.extend(
                self.removed_paths
                    .iter()
                    .map(|path| format!("已清理: {path}")),
            );
        }
        if !self.failed_paths.is_empty() {
            parts.push(format!(
                "有 {} 个锁文件未能自动删除，可以确认没有其他 mise 进程后手动删除。",
                self.failed_paths.len()
            ));
            parts.extend(
                self.failed_paths
                    .iter()
                    .map(|path| format!("需手动处理: rm -f {}", shell_escape(path))),
            );
        }
        parts.extend(
            self.detected_paths
                .iter()
                .map(|path| format!("检测到锁路径: {path}")),
        );
        Some(parts.join("\n"))
    }
}

/// Port of `_shellEscape` (single-quote POSIX escaping).
fn shell_escape(value: &str) -> String {
    if value.is_empty() {
        return "''".to_string();
    }
    format!("'{}'", value.replace('\'', "'\"'\"'"))
}

/// Port of `class MiseLockfileCleaner`. `lockfile_directories` overrides the
/// platform-default directories (used by tests and future settings).
#[derive(Debug, Clone, Default)]
pub struct MiseLockfileCleaner {
    lockfile_directories: Option<Vec<String>>,
}

impl MiseLockfileCleaner {
    #[allow(dead_code)] // constructor kept for parity; used by tests and future settings injection
    pub fn new(lockfile_directories: Option<Vec<String>>) -> Self {
        Self {
            lockfile_directories,
        }
    }

    /// Port of `capture()`.
    pub fn capture(&self) -> MiseLockfileSnapshot {
        let mut modified_at_by_path: HashMap<String, SystemTime> = HashMap::new();
        for directory_path in self.resolved_lockfile_directories() {
            let directory = Path::new(&directory_path);
            let Ok(entries) = std::fs::read_dir(directory) else {
                continue;
            };

            for entry in entries.flatten() {
                // Dart lists with followLinks: false and keeps only files.
                let Ok(metadata) = std::fs::metadata(entry.path()) else {
                    continue;
                };
                if !metadata.is_file() {
                    continue;
                }
                if let Ok(modified) = metadata.modified() {
                    modified_at_by_path
                        .insert(entry.path().to_string_lossy().to_string(), modified);
                }
            }
        }
        MiseLockfileSnapshot {
            modified_at_by_path,
        }
    }

    /// Port of `cleanupAfterFailedAction`.
    pub fn cleanup_after_failed_action(
        &self,
        snapshot: &MiseLockfileSnapshot,
        output: &str,
    ) -> MiseLockfileCleanupReport {
        let mut candidates: Vec<String> = Vec::new();
        candidates.extend(self.extract_lockfile_paths(output));
        candidates.extend(self.find_new_or_changed_lockfiles(snapshot));

        // Dart collects into a Set<String> — dedupe while keeping first-seen
        // order so reports are deterministic.
        let mut seen: Vec<String> = Vec::new();
        for candidate in candidates {
            if !seen.contains(&candidate) {
                seen.push(candidate);
            }
        }
        if seen.is_empty() {
            return MiseLockfileCleanupReport::default();
        }

        let mut removed_paths = Vec::new();
        let mut failed_paths = Vec::new();
        let mut detected_paths = Vec::new();

        for path in seen {
            if !is_safe_lockfile_path(&path) {
                detected_paths.push(path);
                continue;
            }

            let file = Path::new(&path);
            if !file.exists() {
                detected_paths.push(path);
                continue;
            }

            match std::fs::remove_file(file) {
                Ok(()) => removed_paths.push(path),
                Err(_) => failed_paths.push(path),
            }
        }

        MiseLockfileCleanupReport::new(removed_paths, failed_paths, detected_paths)
    }

    /// Port of `_findNewOrChangedLockfiles`.
    fn find_new_or_changed_lockfiles(&self, snapshot: &MiseLockfileSnapshot) -> Vec<String> {
        let mut paths = Vec::new();
        for directory_path in self.resolved_lockfile_directories() {
            let directory = Path::new(&directory_path);
            let Ok(entries) = std::fs::read_dir(directory) else {
                continue;
            };

            for entry in entries.flatten() {
                let Ok(metadata) = std::fs::metadata(entry.path()) else {
                    continue;
                };
                if !metadata.is_file() {
                    continue;
                }
                let Ok(modified) = metadata.modified() else {
                    continue;
                };
                let path = entry.path().to_string_lossy().to_string();
                let changed = match snapshot.modified_at_by_path.get(&path) {
                    Some(previous) => modified > *previous,
                    None => true,
                };
                if changed {
                    paths.push(path);
                }
            }
        }
        paths
    }

    /// Port of `_extractLockfilePaths`.
    fn extract_lockfile_paths(&self, output: &str) -> Vec<String> {
        // Dart: RegExp(r'(?:^|\s)(~?[^\s`"]*[/\\]mise[/\\]lockfiles[/\\][A-Za-z0-9._-]+)', caseSensitive: false)
        let matcher =
            Regex::new(r#"(?i)(?:^|\s)(~?[^\s`"]*[/\\]mise[/\\]lockfiles[/\\][A-Za-z0-9._-]+)"#)
                .expect("lockfile path regex");
        let mut paths = Vec::new();
        for capture in matcher.captures_iter(output) {
            let Some(raw_path) = capture.get(1) else {
                continue;
            };
            let raw_path = raw_path.as_str().trim();
            if raw_path.is_empty() {
                continue;
            }
            paths.push(expand_home(raw_path));
        }
        paths
    }

    /// Port of `_resolvedLockfileDirectories`.
    fn resolved_lockfile_directories(&self) -> Vec<String> {
        if let Some(directories) = &self.lockfile_directories {
            return directories.clone();
        }

        let environment: HashMap<String, String> = std::env::vars().collect();
        let home = environment
            .get("HOME")
            .filter(|value| !value.is_empty())
            .or_else(|| environment.get("USERPROFILE").filter(|v| !v.is_empty()))
            .cloned();
        let cache_home = environment
            .get("XDG_CACHE_HOME")
            .filter(|value| !value.is_empty())
            .cloned();
        let local_app_data = environment
            .get("LOCALAPPDATA")
            .filter(|value| !value.is_empty())
            .cloned();

        let mut directories = Vec::new();
        if let Some(mise_cache_dir) = environment
            .get("MISE_CACHE_DIR")
            .filter(|value| !value.is_empty())
        {
            directories.push(join_path(mise_cache_dir, "lockfiles"));
        }
        if cfg!(target_os = "macos") {
            if let Some(home) = &home {
                directories.push(format!("{home}/Library/Caches/mise/lockfiles"));
            }
        }
        if let Some(cache_home) = &cache_home {
            directories.push(format!("{cache_home}/mise/lockfiles"));
        }
        if let Some(home) = &home {
            directories.push(format!("{home}/.cache/mise/lockfiles"));
        }
        if let Some(local_app_data) = &local_app_data {
            directories.push(join_path(local_app_data, "mise\\lockfiles"));
        }
        directories
    }
}

/// Port of `_joinPath` (keeps Dart's exact separator semantics).
fn join_path(parent: &str, child: &str) -> String {
    if parent.ends_with('/') || parent.ends_with('\\') {
        format!("{parent}{child}")
    } else if cfg!(target_os = "windows") {
        format!("{parent}\\{child}")
    } else {
        format!("{parent}/{child}")
    }
}

/// Port of `_expandHome` (only a literal `~/` prefix expands).
fn expand_home(path: &str) -> String {
    let home = std::env::var("HOME").ok().filter(|value| !value.is_empty());
    expand_home_with_home(path, home.as_deref())
}

/// Same expansion with an injected `HOME` (tests inject to avoid touching the
/// process environment).
fn expand_home_with_home(path: &str, home: Option<&str>) -> String {
    if !path.starts_with("~/") {
        return path.to_string();
    }
    let Some(home) = home.filter(|value| !value.is_empty()) else {
        return path.to_string();
    };
    format!("{home}/{}", &path[2..])
}

/// Port of `_isSafeLockfilePath`.
fn is_safe_lockfile_path(path: &str) -> bool {
    let normalized = path.replace('\\', "/").to_lowercase();
    normalized.contains("/mise/lockfiles/")
        && !normalized.ends_with("/mise/lockfiles/")
        && !normalized.contains("/../")
}

// ---------------------------------------------------------------------------
// Action execution (ExecutedMiseCommand / MiseActionResult / runner)
// ---------------------------------------------------------------------------

/// Port of `class ExecutedMiseCommand`. `duration` stays a `Duration`
/// internally; the serialized payload exposes `durationMs`.
#[derive(Debug, Clone)]
pub struct ExecutedMiseCommand {
    pub command: String,
    pub stdout: String,
    pub stderr: String,
    pub exit_code: i32,
    pub duration: Duration,
}

/// Serialized view of `MiseActionResult` — the Dart class exposes computed
/// getters (`isSuccess`, `duration`, joined stdout/stderr, snippets); the
/// command layer serializes them so the frontend gets identical fields.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MiseActionResultPayload {
    pub script: String,
    pub commands: Vec<ExecutedMiseCommandPayload>,
    pub lockfile_cleanup_report: MiseLockfileCleanupReport,
    pub is_success: bool,
    pub exit_code: i32,
    pub duration_ms: u64,
    pub stdout: String,
    pub stderr: String,
    pub stdout_snippet: Option<String>,
    pub stderr_snippet: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExecutedMiseCommandPayload {
    pub command: String,
    pub stdout: String,
    pub stderr: String,
    pub exit_code: i32,
    pub duration_ms: u64,
}

/// Internal accumulator mirroring Dart's `MiseActionResult` + its getters.
#[derive(Debug, Clone, Default)]
pub struct MiseActionResult {
    script: String,
    commands: Vec<ExecutedMiseCommand>,
    lockfile_cleanup_report: MiseLockfileCleanupReport,
}

impl MiseActionResult {
    /// Port of `isSuccess`.
    pub fn is_success(&self) -> bool {
        !self.commands.is_empty() && self.commands.iter().all(|item| item.exit_code == 0)
    }

    /// Port of `exitCode`.
    pub fn exit_code(&self) -> i32 {
        self.commands
            .last()
            .map(|item| item.exit_code)
            .unwrap_or(-1)
    }

    /// Port of `duration`.
    pub fn duration(&self) -> Duration {
        self.commands
            .iter()
            .fold(Duration::ZERO, |total, item| total + item.duration)
    }

    /// Port of `stdout` (joined `$ command\n<output>` blocks).
    pub fn stdout(&self) -> String {
        self.commands
            .iter()
            .filter(|item| !item.stdout.trim().is_empty())
            .map(|item| format!("$ {}\n{}", item.command, item.stdout.trim()))
            .collect::<Vec<_>>()
            .join("\n\n")
    }

    /// Port of `stderr`.
    pub fn stderr(&self) -> String {
        self.commands
            .iter()
            .filter(|item| !item.stderr.trim().is_empty())
            .map(|item| format!("$ {}\n{}", item.command, item.stderr.trim()))
            .collect::<Vec<_>>()
            .join("\n\n")
    }

    /// Port of `stdoutSnippet` (last non-empty command, first 3 lines).
    pub fn stdout_snippet(&self) -> Option<String> {
        self.snippet(|item| &item.stdout)
    }

    /// Port of `stderrSnippet`.
    pub fn stderr_snippet(&self) -> Option<String> {
        self.snippet(|item| &item.stderr)
    }

    fn snippet(&self, pick: impl Fn(&ExecutedMiseCommand) -> &str) -> Option<String> {
        for command in self.commands.iter().rev() {
            let trimmed = pick(command).trim();
            if !trimmed.is_empty() {
                return Some(trimmed.split('\n').take(3).collect::<Vec<_>>().join("\n"));
            }
        }
        None
    }

    pub fn to_payload(&self) -> MiseActionResultPayload {
        MiseActionResultPayload {
            script: self.script.clone(),
            commands: self
                .commands
                .iter()
                .map(|command| ExecutedMiseCommandPayload {
                    command: command.command.clone(),
                    stdout: command.stdout.clone(),
                    stderr: command.stderr.clone(),
                    exit_code: command.exit_code,
                    duration_ms: command.duration.as_millis() as u64,
                })
                .collect(),
            lockfile_cleanup_report: self.lockfile_cleanup_report.clone(),
            is_success: self.is_success(),
            exit_code: self.exit_code(),
            duration_ms: self.duration().as_millis() as u64,
            stdout: self.stdout(),
            stderr: self.stderr(),
            stdout_snippet: self.stdout_snippet(),
            stderr_snippet: self.stderr_snippet(),
        }
    }
}

/// Port of `enum MiseActionProgressEventType`. Serialized to the exact Dart
/// enum names via camelCase.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum MiseActionProgressEventType {
    CommandStarted,
    Output,
    CommandFinished,
    LockfileCleanup,
}

/// Port of `class MiseActionProgressEvent` (`type` is a reserved Rust word,
/// hence the rename).
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MiseActionProgressEvent {
    #[serde(rename = "type")]
    pub event_type: MiseActionProgressEventType,
    pub command: String,
    pub command_index: usize,
    pub total_commands: usize,
    pub output: Option<String>,
    pub output_source: Option<MiseCommandOutputSource>,
    pub exit_code: Option<i32>,
    pub lockfile_cleanup_report: Option<MiseLockfileCleanupReport>,
}

/// Port of `LocalMiseActionService`.
pub struct MiseActionRunner {
    process: Arc<dyn MiseProcessApi>,
    lockfile_cleaner: MiseLockfileCleaner,
}

impl MiseActionRunner {
    pub fn new(process: Arc<dyn MiseProcessApi>) -> Self {
        Self {
            process,
            lockfile_cleaner: MiseLockfileCleaner::default(),
        }
    }

    /// Test/extension seam matching Dart's injectable `MiseLockfileCleaner`.
    #[allow(dead_code)] // P2 tests + future settings injection.
    pub fn with_lockfile_cleaner(mut self, cleaner: MiseLockfileCleaner) -> Self {
        self.lockfile_cleaner = cleaner;
        self
    }

    /// Port of `runScript`.
    pub async fn run_script(
        &self,
        script: &str,
        working_directory: Option<&str>,
        on_progress: Option<Arc<dyn Fn(&MiseActionProgressEvent) + Send + Sync>>,
    ) -> Result<MiseActionResult, MiseProcessError> {
        let commands: Vec<ExecutedMiseCommand> = Vec::new();
        let mut result = MiseActionResult {
            script: script.to_string(),
            commands,
            lockfile_cleanup_report: MiseLockfileCleanupReport::default(),
        };
        let lockfile_snapshot = self.lockfile_cleaner.capture();
        let script_commands = parse_script_commands(script);
        let total_commands = script_commands.len();

        for (index, line) in script_commands.iter().enumerate() {
            if !line.starts_with("mise ") {
                return Err(MiseProcessError::new(
                    "Only mise CLI commands can be executed from GUI actions.",
                    "",
                    -1,
                ));
            }

            let arguments = parse_arguments(&line[5..]);
            let command_index = index + 1;
            let command_text = line.clone();
            if let Some(on_progress) = &on_progress {
                on_progress(&MiseActionProgressEvent {
                    event_type: MiseActionProgressEventType::CommandStarted,
                    command: command_text.clone(),
                    command_index,
                    total_commands,
                    output: None,
                    output_source: None,
                    exit_code: None,
                    lockfile_cleanup_report: None,
                });
            }

            let on_output: Option<Arc<MiseOutputCallback>> = on_progress.clone().map(|callback| {
                let command_text = command_text.clone();
                Arc::new(move |chunk: MiseCommandOutputChunk| {
                    callback(&MiseActionProgressEvent {
                        event_type: MiseActionProgressEventType::Output,
                        command: command_text.clone(),
                        command_index,
                        total_commands,
                        output: Some(chunk.text.clone()),
                        output_source: Some(chunk.source),
                        exit_code: None,
                        lockfile_cleanup_report: None,
                    });
                }) as Arc<MiseOutputCallback>
            });

            let mut request = MiseCommandRequest::new(arguments)
                .with_allow_non_zero_exit()
                .with_prefer_shell_execution()
                .with_timeout(Duration::from_secs(6 * 60));
            if let Some(working_directory) = working_directory {
                request = request.with_working_directory(working_directory);
            }
            if let Some(on_output) = on_output {
                request = request.with_on_output(on_output);
            }

            let executed = self.process.run(&request).await?;

            result.commands.push(ExecutedMiseCommand {
                command: line.clone(),
                stdout: executed.stdout.clone(),
                stderr: executed.stderr.clone(),
                exit_code: executed.exit_code,
                duration: executed.duration,
            });
            if let Some(on_progress) = &on_progress {
                on_progress(&MiseActionProgressEvent {
                    event_type: MiseActionProgressEventType::CommandFinished,
                    command: line.clone(),
                    command_index,
                    total_commands: script_commands.len(),
                    output: None,
                    output_source: None,
                    exit_code: Some(executed.exit_code),
                    lockfile_cleanup_report: None,
                });
            }

            if executed.exit_code != 0 {
                let report = self.lockfile_cleaner.cleanup_after_failed_action(
                    &lockfile_snapshot,
                    &format!("{}\n{}", executed.stdout, executed.stderr),
                );
                if report.has_findings() {
                    if let Some(on_progress) = &on_progress {
                        on_progress(&MiseActionProgressEvent {
                            event_type: MiseActionProgressEventType::LockfileCleanup,
                            command: line.clone(),
                            command_index,
                            total_commands: script_commands.len(),
                            output: None,
                            output_source: None,
                            exit_code: None,
                            lockfile_cleanup_report: Some(report.clone()),
                        });
                    }
                }
                result.lockfile_cleanup_report = report;
                break;
            }
        }

        Ok(result)
    }
}

/// Port of `_parseScriptCommands` (trim, drop blanks and `#` comments).
pub fn parse_script_commands(script: &str) -> Vec<String> {
    script
        .lines()
        .map(|line| line.trim())
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(|line| line.to_string())
        .collect()
}

/// Port of `_parseArguments`: regex `[^\s"']+|"([^"]*)"|'([^']*)' ` applied
/// over `input + ' '` (note the trailing space inside the Dart pattern).
pub fn parse_arguments(input: &str) -> Vec<String> {
    let pattern = Regex::new(r#"[^\s"']+|"([^"]*)"|'([^']*)' "#).expect("argument regex");
    let padded = format!("{input} ");
    let mut arguments = Vec::new();
    for capture in pattern.captures_iter(&padded) {
        let full = capture.get(0).expect("always matches").as_str();
        let full = full.trim_end();
        if full.is_empty() {
            continue;
        }
        if full.starts_with('"') && full.ends_with('"') && full.len() >= 2 {
            arguments.push(full[1..full.len() - 1].to_string());
            continue;
        }
        if full.starts_with('\'') && full.ends_with('\'') && full.len() >= 2 {
            arguments.push(full[1..full.len() - 1].to_string());
            continue;
        }
        arguments.push(full.to_string());
    }
    arguments
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::process::{MiseCommandOutputChunk, MiseCommandRequest, MiseProcessResult};
    use std::collections::VecDeque;
    use std::path::PathBuf;
    use std::sync::Mutex;
    use tempfile::tempdir;

    /// One scripted `run` step: emits chunks, exits with a code, and can
    /// create/touch lockfiles to simulate a failing mise command.
    #[derive(Default)]
    struct FakeStep {
        outputs: Vec<(MiseCommandOutputSource, String)>,
        exit_code: i32,
        create_files: Vec<PathBuf>,
        touch_files: Vec<PathBuf>,
    }

    struct FakeProcess {
        steps: Mutex<VecDeque<FakeStep>>,
        invoked: Mutex<Vec<Vec<String>>>,
    }

    impl FakeProcess {
        fn new(steps: Vec<FakeStep>) -> Self {
            Self {
                steps: Mutex::new(steps.into()),
                invoked: Mutex::new(Vec::new()),
            }
        }

        fn invoked(&self) -> Vec<Vec<String>> {
            self.invoked.lock().unwrap().clone()
        }
    }

    #[async_trait::async_trait]
    impl crate::process::MiseProcessApi for FakeProcess {
        async fn run(
            &self,
            request: &MiseCommandRequest,
        ) -> Result<MiseProcessResult, crate::process::MiseProcessError> {
            self.invoked.lock().unwrap().push(request.arguments.clone());

            let step = self.steps.lock().unwrap().pop_front().unwrap_or_default();

            if let Some(on_output) = &request.on_output {
                for (source, text) in &step.outputs {
                    on_output(MiseCommandOutputChunk {
                        source: *source,
                        text: text.clone(),
                    });
                }
            }
            for file in &step.create_files {
                if let Some(parent) = file.parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                let _ = std::fs::write(file, "lock");
            }
            for file in &step.touch_files {
                if file.exists() {
                    let _ = std::fs::write(file, "lock-updated");
                }
            }

            let stdout = step
                .outputs
                .iter()
                .filter(|(source, _)| *source == MiseCommandOutputSource::Stdout)
                .map(|(_, text)| text.clone())
                .collect::<Vec<_>>()
                .join("\n");
            let stderr = step
                .outputs
                .iter()
                .filter(|(source, _)| *source == MiseCommandOutputSource::Stderr)
                .map(|(_, text)| text.clone())
                .collect::<Vec<_>>()
                .join("\n");

            Ok(MiseProcessResult {
                command: "mise".to_string(),
                stdout,
                stderr,
                exit_code: step.exit_code,
                used_shell: request.prefer_shell_execution,
                duration: Duration::from_millis(1),
            })
        }

        async fn run_shell_capture(
            &self,
            _script: &str,
        ) -> Result<MiseProcessResult, crate::process::MiseProcessError> {
            panic!("run_shell_capture is not used by the action runner");
        }

        async fn resolve_executable_path(&self) -> String {
            "mise".to_string()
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

    fn stdout_step(text: &str) -> FakeStep {
        FakeStep {
            outputs: vec![(MiseCommandOutputSource::Stdout, text.to_string())],
            exit_code: 0,
            ..Default::default()
        }
    }

    fn stderr_step(text: &str, exit_code: i32) -> FakeStep {
        FakeStep {
            outputs: vec![(MiseCommandOutputSource::Stderr, text.to_string())],
            exit_code,
            ..Default::default()
        }
    }

    fn event_types(events: &[MiseActionProgressEvent]) -> Vec<MiseActionProgressEventType> {
        events.iter().map(|event| event.event_type).collect()
    }

    #[tokio::test]
    async fn emits_progress_events_and_reports_errors() {
        let base = tempdir().unwrap();
        let lock_dir = base.path().join("mise").join("lockfiles");
        let lockfile = lock_dir.join("node-22.lock");

        let fake = Arc::new(FakeProcess::new(vec![
            stdout_step("installing node"),
            FakeStep {
                outputs: vec![(MiseCommandOutputSource::Stderr, "boom".to_string())],
                exit_code: 7,
                create_files: vec![lockfile.clone()],
                ..Default::default()
            },
        ]));

        let cleaner = MiseLockfileCleaner::new(Some(vec![lock_dir.to_string_lossy().to_string()]));
        let runner = MiseActionRunner::new(fake.clone()).with_lockfile_cleaner(cleaner);

        let events: Arc<Mutex<Vec<MiseActionProgressEvent>>> = Arc::new(Mutex::new(Vec::new()));
        let sink = events.clone();

        let result = runner
            .run_script(
                "mise use --install node@22\nmise install python@3.12",
                None,
                Some(Arc::new(move |event: &MiseActionProgressEvent| {
                    sink.lock().unwrap().push(event.clone());
                })),
            )
            .await
            .unwrap();

        // Event stream: started → streamed output → finished per command,
        // then the lockfile cleanup for the failed command.
        let types = event_types(&events.lock().unwrap());
        assert_eq!(
            types,
            vec![
                MiseActionProgressEventType::CommandStarted,
                MiseActionProgressEventType::Output,
                MiseActionProgressEventType::CommandFinished,
                MiseActionProgressEventType::CommandStarted,
                MiseActionProgressEventType::Output,
                MiseActionProgressEventType::CommandFinished,
                MiseActionProgressEventType::LockfileCleanup,
            ]
        );
        let logged = events.lock().unwrap();
        assert_eq!(logged[0].command, "mise use --install node@22");
        assert_eq!(logged[0].command_index, 1);
        assert_eq!(logged[0].total_commands, 2);
        assert_eq!(logged[1].output.as_deref(), Some("installing node"));
        assert_eq!(
            logged[1].output_source,
            Some(MiseCommandOutputSource::Stdout)
        );
        assert_eq!(logged[2].exit_code, Some(0));
        assert_eq!(logged[4].output.as_deref(), Some("boom"));
        assert_eq!(
            logged[4].output_source,
            Some(MiseCommandOutputSource::Stderr)
        );
        assert_eq!(logged[5].exit_code, Some(7));

        // Result payload mirrors the Dart getters.
        assert!(!result.is_success());
        assert_eq!(result.exit_code(), 7);
        assert_eq!(result.stderr_snippet().as_deref(), Some("boom"));
        let report = &result.lockfile_cleanup_report;
        assert!(report.has_findings());
        assert_eq!(
            report.removed_paths,
            vec![lockfile.to_string_lossy().to_string()]
        );
        assert!(!lockfile.exists());

        // Each line spawned one shell-level mise invocation.
        let invoked = fake.invoked();
        assert_eq!(invoked.len(), 2);
        assert_eq!(
            invoked[0],
            vec![
                "use".to_string(),
                "--install".to_string(),
                "node@22".to_string()
            ]
        );
    }

    #[tokio::test]
    async fn unsafe_lockfile_paths_are_detected_but_not_deleted() {
        let base = tempdir().unwrap();
        // The regex stops capturing at "/"; a "/../" before the lockfiles
        // segment keeps the captured path unsafe. A real file behind that
        // path must survive cleanup untouched.
        let evil_dir = base.path().join("evil");
        std::fs::create_dir_all(&evil_dir).unwrap();
        let evil_lock = evil_dir.join("node.lock");
        std::fs::write(&evil_lock, "lock").unwrap();

        let fake = Arc::new(FakeProcess::new(vec![
            stdout_step("ok"),
            FakeStep {
                outputs: vec![(
                    MiseCommandOutputSource::Stderr,
                    format!(
                        "stuck: {}/evil/../mise/lockfiles/node.lock",
                        base.path().to_string_lossy().to_string()
                    ),
                )],
                exit_code: 3,
                ..Default::default()
            },
        ]));

        let runner = MiseActionRunner::new(fake).with_lockfile_cleaner(MiseLockfileCleaner::new(
            Some(vec![base
                .path()
                .join("mise")
                .join("lockfiles")
                .to_string_lossy()
                .to_string()]),
        ));

        let result = runner
            .run_script("mise install\nmise use --install node@22", None, None)
            .await
            .unwrap();

        let report = &result.lockfile_cleanup_report;
        assert_eq!(report.removed_paths.len(), 0);
        assert_eq!(report.failed_paths.len(), 0);
        assert_eq!(report.detected_paths.len(), 1);
        assert!(report.detected_paths[0].contains("mise/lockfiles/node.lock"));
        let detail = report.detail().unwrap();
        assert!(detail.contains("检测到锁路径"));
        assert!(evil_lock.exists());
    }

    #[tokio::test]
    async fn cleans_new_or_changed_lockfiles_only() {
        let base = tempdir().unwrap();
        let lock_dir = base.path().join("mise").join("lockfiles");
        let changed = lock_dir.join("changed.lock");
        let untouched = lock_dir.join("untouched.lock");

        std::fs::create_dir_all(&lock_dir).unwrap();
        std::fs::write(&changed, "lock").unwrap();
        std::fs::write(&untouched, "lock").unwrap();
        std::thread::sleep(Duration::from_millis(30));

        let fake = Arc::new(FakeProcess::new(vec![
            stdout_step("working"),
            FakeStep {
                exit_code: 1,
                touch_files: vec![changed.clone()],
                ..Default::default()
            },
        ]));

        let runner = MiseActionRunner::new(fake).with_lockfile_cleaner(MiseLockfileCleaner::new(
            Some(vec![lock_dir.to_string_lossy().to_string()]),
        ));

        let result = runner
            .run_script(
                "mise install ruby@3.4\nmise use --install ruby@3.4",
                None,
                None,
            )
            .await
            .unwrap();

        let report = &result.lockfile_cleanup_report;
        assert_eq!(
            report.removed_paths,
            vec![changed.to_string_lossy().to_string()]
        );
        assert!(!changed.exists());
        assert!(untouched.exists());
        assert!(!report
            .detected_paths
            .contains(&untouched.to_string_lossy().to_string()));
    }

    #[tokio::test]
    async fn rejects_non_mise_commands() {
        let fake = Arc::new(FakeProcess::new(vec![]));
        let runner = MiseActionRunner::new(fake.clone());

        let error = runner.run_script("ls -la", None, None).await.unwrap_err();

        assert_eq!(
            error.to_string(),
            "Only mise CLI commands can be executed from GUI actions."
        );
        assert!(fake.invoked().is_empty());
    }

    #[test]
    fn parse_script_commands_skips_comments_and_blanks() {
        let script = "# comment\n\n  mise use --install node@22  \nmise install\t\n# tail";
        assert_eq!(
            parse_script_commands(script),
            vec![
                "mise use --install node@22".to_string(),
                "mise install".to_string(),
            ]
        );
        assert!(parse_script_commands("").is_empty());
    }

    #[test]
    fn parse_arguments_honors_quotes() {
        assert_eq!(
            parse_arguments("use --install node@22"),
            vec!["use", "--install", "node@22"]
        );
        assert_eq!(
            parse_arguments("run --yes 'my tool'"),
            vec!["run", "--yes", "my tool"]
        );
        assert_eq!(parse_arguments("run \"a b\" c"), vec!["run", "a b", "c"]);
    }

    #[test]
    fn shell_and_path_helpers_match_dart() {
        assert_eq!(shell_escape("a b"), "'a b'");
        assert_eq!(shell_escape("plain"), "'plain'");
        assert_eq!(shell_escape("it's"), "'it'\"'\"'s'");

        assert_eq!(expand_home_with_home("~/project", Some("/h")), "/h/project");
        assert_eq!(expand_home_with_home("plain", Some("/h")), "plain");
        assert_eq!(expand_home_with_home("~/project", None), "~/project");

        assert!(is_safe_lockfile_path(
            "/Users/dev/.cache/mise/lockfiles/node.lock"
        ));
        assert!(is_safe_lockfile_path(
            "C:\\Users\\dev\\AppData\\Local\\mise\\lockfiles\\node.lock"
        ));
        assert!(!is_safe_lockfile_path("/tmp/mise/lockfiles"));
        assert!(!is_safe_lockfile_path("/tmp/mise/lockfiles/"));
        assert!(!is_safe_lockfile_path("/tmp/mise/lockfiles/../evil.lock"));
        assert!(!is_safe_lockfile_path("/tmp/other/node.lock"));
    }

    #[test]
    fn result_aggregation_mirrors_dart_getters() {
        let mut result = MiseActionResult::default();
        result.script = "mise a\nmise b".to_string();
        result.commands.push(ExecutedMiseCommand {
            command: "mise a".to_string(),
            stdout: "alpha".to_string(),
            stderr: String::new(),
            exit_code: 0,
            duration: Duration::from_millis(10),
        });
        result.commands.push(ExecutedMiseCommand {
            command: "mise b".to_string(),
            stdout: "beta".to_string(),
            stderr: "gamma".to_string(),
            exit_code: 2,
            duration: Duration::from_millis(15),
        });

        assert!(!result.is_success());
        assert_eq!(result.exit_code(), 2);
        assert_eq!(result.duration(), Duration::from_millis(25));
        assert_eq!(result.stdout(), "$ mise a\nalpha\n\n$ mise b\nbeta");
        assert!(result.stderr().contains("gamma"));
        assert_eq!(result.stdout_snippet().as_deref(), Some("beta"));
        assert_eq!(result.stderr_snippet().as_deref(), Some("gamma"));

        let payload = result.to_payload();
        assert_eq!(payload.commands.len(), 2);
        assert_eq!(payload.commands[1].duration_ms, 15);
        assert!(!payload.is_success);
        assert_eq!(payload.exit_code, 2);
    }
}
