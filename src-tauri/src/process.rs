//! Process execution layer ported from `lib/services/mise_process_service.dart`.
//!
//! `MiseCommandRequest` / `MiseProcessResult` / `MiseProcessError` mirror the
//! Dart value types; `MiseProcessApi` is the injectable seam used by the
//! query and domain layers (the Dart `MiseProcessService` interface).

use crate::models::{ShellEnvironmentLoadResult, WindowsShimPathStatus};
use crate::shellenv::{
    is_mise_command_unavailable, parse_shell_environment_output,
    read_configured_mise_proxy_environment, recommended_mise_install_command, shell_escape,
    shell_fallback, shell_path, ShellFallbackKind, SHELL_ENVIRONMENT_END_MARKER,
    SHELL_ENVIRONMENT_START_MARKER,
};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::AsyncBufReadExt;

/// Default request timeout, mirroring `MiseCommandRequest` (30s).
const DEFAULT_TIMEOUT_MS: u64 = 30_000;
/// Grace period between SIGTERM and SIGKILL when a command times out.
const TERMINATION_GRACE: Duration = Duration::from_secs(3);
/// Grace period between SIGKILL and giving up on the wait handle.
const KILL_GRACE: Duration = Duration::from_secs(1);
/// Guard for login-shell captures (the Dart implementation has none; this
/// keeps a hung shell from wedging startup forever).
pub const SHELL_CAPTURE_TIMEOUT: Duration = Duration::from_secs(15);

/// Port of `MiseCommandRequest`. The Dart `onOutput` callback is intentionally
/// omitted here; streaming output arrives in P2 via Tauri events.
pub struct MiseCommandRequest {
    pub arguments: Vec<String>,
    pub working_directory: Option<String>,
    pub timeout: Duration,
    pub allow_non_zero_exit: bool,
    pub prefer_shell_execution: bool,
    pub on_output: Option<Arc<MiseOutputCallback>>,
}

impl MiseCommandRequest {
    pub fn new<I, S>(arguments: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        Self {
            arguments: arguments.into_iter().map(Into::into).collect(),
            working_directory: None,
            timeout: Duration::from_millis(DEFAULT_TIMEOUT_MS),
            allow_non_zero_exit: false,
            prefer_shell_execution: false,
            on_output: None,
        }
    }

    #[allow(dead_code)] // P2: project-scoped exec commands pass a working directory.
    pub fn with_working_directory(mut self, value: impl Into<String>) -> Self {
        self.working_directory = Some(value.into());
        self
    }

    pub fn with_allow_non_zero_exit(mut self) -> Self {
        self.allow_non_zero_exit = true;
        self
    }

    #[allow(dead_code)] // P2: shell-wrapped exec for tools needing interactive env.
    pub fn with_prefer_shell_execution(mut self) -> Self {
        self.prefer_shell_execution = true;
        self
    }

    /// Overrides the default command timeout (actions use 6 minutes).
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    #[allow(dead_code)] // P2: consumed by the action layer streaming callbacks.
    pub fn with_on_output(
        mut self,
        callback: Arc<dyn Fn(MiseCommandOutputChunk) + Send + Sync>,
    ) -> Self {
        self.on_output = Some(callback);
        self
    }

    /// Port of `displayCommand`.
    pub fn display_command(&self) -> String {
        format!("mise {}", self.arguments.join(" "))
    }
}

impl std::fmt::Debug for MiseCommandRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MiseCommandRequest")
            .field("arguments", &self.arguments)
            .field("working_directory", &self.working_directory)
            .field("timeout", &self.timeout)
            .field("allow_non_zero_exit", &self.allow_non_zero_exit)
            .field("prefer_shell_execution", &self.prefer_shell_execution)
            .field("has_on_output", &self.on_output.is_some())
            .finish()
    }
}

/// Port of `MiseCommandOutputSource`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MiseCommandOutputSource {
    Stdout,
    Stderr,
}

/// Port of `MiseCommandOutputChunk`: one streamed output piece.
#[derive(Debug, Clone, Serialize)]
pub struct MiseCommandOutputChunk {
    pub source: MiseCommandOutputSource,
    pub text: String,
}

pub type MiseOutputCallback = dyn Fn(MiseCommandOutputChunk) + Send + Sync;

/// Port of `MiseProcessError`.
#[derive(Debug, Clone)]
pub struct MiseProcessError {
    pub message: String,
    pub stderr: String,
    #[allow(dead_code)] // read by callers/tests and surfaced in P2 diagnostics.
    pub exit_code: i32,
}

impl std::fmt::Display for MiseProcessError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.message)?;
        let stderr = self.stderr.trim();
        if !stderr.is_empty() {
            write!(f, "\n{}", stderr)?;
        }
        Ok(())
    }
}

impl MiseProcessError {
    pub fn new(message: impl Into<String>, stderr: impl Into<String>, exit_code: i32) -> Self {
        Self {
            message: message.into(),
            stderr: stderr.into(),
            exit_code,
        }
    }

    /// True when this error means the mise binary could not be launched.
    pub fn is_unavailable(&self) -> bool {
        is_mise_command_unavailable(&self.message, &self.stderr)
    }
}

/// Port of `MiseProcessResult`.
#[derive(Debug, Clone)]
pub struct MiseProcessResult {
    #[allow(dead_code)] // read by callers/tests and surfaced in P2 diagnostics.
    pub command: String,
    pub stdout: String,
    pub stderr: String,
    pub exit_code: i32,
    pub used_shell: bool,
    /// Wall-clock spawn-to-exit duration (Dart `duration`).
    pub duration: Duration,
}

/// Streams one pipe line-by-line into the optional callback while
/// accumulating the full raw bytes for the final result.
pub(crate) async fn collect_pipe_output<R: tokio::io::AsyncRead + Unpin>(
    pipe: R,
    source: MiseCommandOutputSource,
    on_output: Option<Arc<MiseOutputCallback>>,
) -> Vec<u8> {
    let mut reader = tokio::io::BufReader::new(pipe);
    let mut buffer = Vec::new();
    let mut line = Vec::new();
    loop {
        match reader.read_until(b'\n', &mut line).await {
            Ok(0) | Err(_) => break,
            Ok(_) => {
                if let Some(callback) = &on_output {
                    let text = String::from_utf8_lossy(&line);
                    callback(MiseCommandOutputChunk {
                        source,
                        text: text.to_string(),
                    });
                }
                buffer.extend_from_slice(&line);
                line.clear();
            }
        }
    }
    buffer
}

/// Object-safe seam mirroring the Dart `MiseProcessService` API surface used
/// by the query and domain layers.
#[async_trait::async_trait]
pub trait MiseProcessApi: Send + Sync {
    async fn run(
        &self,
        request: &MiseCommandRequest,
    ) -> Result<MiseProcessResult, MiseProcessError>;
    /// Runs a raw login-shell capture script (used by `fetchShellExecutable`
    /// and the shell environment probe; not a mise invocation).
    async fn run_shell_capture(&self, script: &str) -> Result<MiseProcessResult, MiseProcessError>;
    async fn resolve_executable_path(&self) -> String;
    async fn inspect_shell_environment(&self) -> ShellEnvironmentLoadResult;
    async fn inspect_windows_shim_path(&self) -> WindowsShimPathStatus;
    fn configured_executable_path(&self) -> Option<String>;
    fn recommended_install_command(&self) -> &'static str {
        recommended_mise_install_command()
    }
}

/// Production implementation, port of `MiseProcessService`.
pub struct LocalMiseProcess {
    configured_executable_path: Option<String>,
    /// Lazily captured login-shell environment used to seed child processes.
    shell_environment: tokio::sync::OnceCell<HashMap<String, String>>,
}

impl LocalMiseProcess {
    pub fn new(configured_executable_path: Option<String>) -> Self {
        Self {
            configured_executable_path,
            shell_environment: tokio::sync::OnceCell::new(),
        }
    }

    /// Lazily captured login shell environment (shared by `run` and shell
    /// captures).
    async fn shell_environment(&self) -> HashMap<String, String> {
        self.shell_environment
            .get_or_init(|| async { self.read_shell_environment().await.environment() })
            .await
            .clone()
    }

    /// Port of `_readShellEnvironment`: ask a login shell to dump `env -0`
    /// between markers. The child environment is the parent environment plus
    /// the configured mise proxy entries only (no recursion).
    async fn read_shell_environment(&self) -> ShellEnvironmentLoadResult {
        if cfg!(windows) {
            return ShellEnvironmentLoadResult::unsupported();
        }

        let shell = shell_path(std::env::var("SHELL").ok().as_deref());
        let start = shell_escape(SHELL_ENVIRONMENT_START_MARKER);
        let end = shell_escape(SHELL_ENVIRONMENT_END_MARKER);
        let script = format!(
            "printf '%s\\0' {start}; env -0; status=$?; printf '%s\\0' {end}; exit $status"
        );

        // Deliberately NOT the full built environment: that would recurse.
        let mut environment: HashMap<String, String> = HashMap::new();
        for (key, value) in std::env::vars() {
            if !value.is_empty() {
                environment.insert(key, value);
            }
        }
        for (key, value) in read_configured_mise_proxy_environment() {
            environment.insert(key, value);
        }

        let result = self
            .execute(
                &shell,
                &["-ilc".to_string(), script],
                &environment,
                None,
                SHELL_CAPTURE_TIMEOUT,
                true,
                "<shell environment capture>",
                None,
            )
            .await;

        let result = match result {
            Ok(result) => result,
            Err(_) => return shell_fallback(ShellFallbackKind::Exception),
        };

        if result.exit_code == -1 && result.stderr.contains("timed out after") {
            return shell_fallback(ShellFallbackKind::Timeout);
        }
        let stdout = result.stdout;
        if !stdout.trim().is_empty() && result.exit_code != 0 {
            return shell_fallback(ShellFallbackKind::NonZeroExit);
        }
        if result.exit_code != 0 {
            return shell_fallback(ShellFallbackKind::NonZeroExit);
        }
        if stdout.trim().is_empty() {
            return shell_fallback(ShellFallbackKind::EmptyOutput);
        }

        let environment = parse_shell_environment_output(&stdout);
        if environment.is_empty() {
            return shell_fallback(ShellFallbackKind::Unparsable);
        }

        ShellEnvironmentLoadResult::from_login_shell(environment)
    }

    /// The single spawn/wait implementation used by `run`, shell captures and
    /// the environment probe.
    #[allow(clippy::too_many_arguments)]
    async fn execute(
        &self,
        program: &str,
        arguments: &[String],
        environment: &HashMap<String, String>,
        working_directory: Option<&str>,
        timeout: Duration,
        allow_non_zero_exit: bool,
        display: &str,
        on_output: Option<&Arc<MiseOutputCallback>>,
    ) -> Result<MiseProcessResult, MiseProcessError> {
        let mut command = tokio::process::Command::new(program);
        command.args(arguments);
        if let Some(directory) = working_directory
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            command.current_dir(directory);
        }
        command.env_clear();
        for (key, value) in environment {
            command.env(key, value);
        }
        command
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());

        let mut child = match command.spawn() {
            Ok(child) => child,
            Err(error) => {
                let path = environment.get("PATH").cloned().unwrap_or_default();
                let stderr = format!(
                    "Command: {program} {}\n{error}\nPATH: {path}",
                    arguments.join(" ")
                );
                return Err(MiseProcessError::new(
                    "Unable to launch mise CLI from the desktop app.",
                    stderr,
                    -1,
                ));
            }
        };

        let started_at = std::time::Instant::now();

        // Read pipes on separate tasks so large outputs never deadlock the
        // wait handle; the tasks finish as soon as the pipes close. When a
        // streaming callback is attached, each line is forwarded as it
        // arrives (Dart streams raw byte chunks; line chunks are the async
        // equivalent for the event UI).
        let stdout_task = child.stdout.take().map(|pipe| {
            let callback = on_output.cloned();
            tokio::spawn(collect_pipe_output(
                pipe,
                MiseCommandOutputSource::Stdout,
                callback,
            ))
        });
        let stderr_task = child.stderr.take().map(|pipe| {
            let callback = on_output.cloned();
            tokio::spawn(collect_pipe_output(
                pipe,
                MiseCommandOutputSource::Stderr,
                callback,
            ))
        });

        let wait_result = tokio::time::timeout(timeout, child.wait()).await;
        let mut timed_out = false;
        let status = match wait_result {
            Ok(Ok(status)) => Some(status),
            Ok(Err(_)) => None,
            Err(_elapsed) => {
                timed_out = true;
                terminate_child(&mut child).await;
                None
            }
        };

        let stdout_bytes = match stdout_task {
            Some(task) => task.await.unwrap_or_default(),
            None => Vec::new(),
        };
        let stderr_bytes = match stderr_task {
            Some(task) => task.await.unwrap_or_default(),
            None => Vec::new(),
        };

        let stdout = String::from_utf8_lossy(&stdout_bytes).to_string();
        let mut stderr = String::from_utf8_lossy(&stderr_bytes).to_string();
        let duration = started_at.elapsed();

        let exit_code = if timed_out {
            if !stderr.trim().is_empty() {
                stderr.push('\n');
            }
            stderr.push_str(&format!(
                "mise command timed out after {}s and was terminated.",
                timeout.as_secs()
            ));
            -1
        } else {
            status.and_then(|status| status.code()).unwrap_or(-1)
        };

        let result = MiseProcessResult {
            command: display.to_string(),
            stdout,
            stderr,
            exit_code,
            used_shell: false,
            duration,
        };

        if timed_out {
            // A timeout is reported as a successful (negative-exit) result,
            // mirroring the Dart service.
            return Ok(result);
        }
        if exit_code != 0 && !allow_non_zero_exit {
            return Err(MiseProcessError::new(
                format!("mise command failed with exit code {exit_code}"),
                result.stderr.clone(),
                exit_code,
            ));
        }
        Ok(result)
    }

    /// Port of `_buildEnvironment`: parent env overlaid with the login-shell
    /// environment, then a curated PATH and the configured proxy entries.
    fn build_environment(
        &self,
        shell_environment: &HashMap<String, String>,
    ) -> HashMap<String, String> {
        let mut environment: HashMap<String, String> = HashMap::new();

        for (key, value) in std::env::vars() {
            if !value.is_empty() {
                environment.insert(key, value);
            }
        }
        for (key, value) in shell_environment {
            if !value.is_empty() {
                environment.insert(key.clone(), value.clone());
            }
        }

        let parent_path = std::env::var("PATH").unwrap_or_default();
        let shell_path_value = shell_environment.get("PATH").cloned().unwrap_or_default();
        let home = shell_environment
            .get("HOME")
            .cloned()
            .or_else(|| std::env::var("HOME").ok())
            .unwrap_or_default();

        let path_separator = if cfg!(windows) { ';' } else { ':' };
        let mut path_entries: Vec<String> = Vec::new();
        for chunk in [&shell_path_value, &parent_path] {
            for entry in chunk.split(path_separator) {
                if !entry.is_empty() {
                    path_entries.push(entry.to_string());
                }
            }
        }
        for chunk in [
            "/opt/homebrew/bin:/opt/homebrew/sbin",
            "/usr/local/bin:/usr/local/sbin",
            "/usr/bin:/bin:/usr/sbin:/sbin",
        ] {
            for entry in chunk.split(':') {
                path_entries.push(entry.to_string());
            }
        }
        if !home.is_empty() {
            for entry in format!(
                "{home}/.local/bin:{home}/.cargo/bin:{home}/bin:{home}/.local/share/mise/bin"
            )
            .split(':')
            {
                path_entries.push(entry.to_string());
            }
        }

        environment.insert("HOME".to_string(), home);
        for (key, value) in read_configured_mise_proxy_environment() {
            environment.insert(key, value);
        }
        environment.insert(
            "PATH".to_string(),
            path_entries.join(&path_separator.to_string()),
        );

        environment
    }

    /// Port of `_resolvePathCandidates`: `$entry/mise` for every PATH entry,
    /// de-duplicated preserving order.
    fn resolve_path_candidates(path_value: &str) -> Vec<String> {
        let separator = if cfg!(windows) { ';' } else { ':' };
        let mut candidates = Vec::new();
        for entry in path_value.split(separator) {
            if entry.is_empty() {
                continue;
            }
            let candidate = format!("{entry}/mise");
            if !candidates.contains(&candidate) {
                candidates.push(candidate);
            }
        }
        candidates
    }

    /// Port of `_resolveExecutablePath`.
    fn resolve_executable(&self, shell_environment: &HashMap<String, String>) -> String {
        if let Some(configured) = self
            .configured_executable_path
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            return configured.to_string();
        }

        let home = shell_environment
            .get("HOME")
            .cloned()
            .or_else(|| std::env::var("HOME").ok())
            .unwrap_or_default();
        let mut candidates: Vec<String> = Vec::new();
        if !home.is_empty() {
            candidates.push(format!("{home}/.local/bin/mise"));
            candidates.push(format!("{home}/.cargo/bin/mise"));
            candidates.push(format!("{home}/bin/mise"));
            candidates.push(format!("{home}/.local/share/mise/bin/mise"));
        }
        let shell_path_value = shell_environment.get("PATH").cloned().unwrap_or_default();
        for candidate in Self::resolve_path_candidates(&shell_path_value) {
            candidates.push(candidate);
        }
        let parent_path = std::env::var("PATH").unwrap_or_default();
        for candidate in Self::resolve_path_candidates(&parent_path) {
            candidates.push(candidate);
        }
        candidates.push("/opt/homebrew/bin/mise".to_string());
        candidates.push("/usr/local/bin/mise".to_string());

        for candidate in candidates {
            let path = std::path::Path::new(&candidate);
            if path.exists() {
                if let Ok(resolved) = std::fs::canonicalize(path) {
                    return resolved.to_string_lossy().to_string();
                }
                return candidate;
            }
        }

        "mise".to_string()
    }
}

#[async_trait::async_trait]
impl MiseProcessApi for LocalMiseProcess {
    /// Port of `run` + `_runProcessWithTimeout`.
    async fn run(
        &self,
        request: &MiseCommandRequest,
    ) -> Result<MiseProcessResult, MiseProcessError> {
        let shell_environment = self.shell_environment().await;
        let executable = self.resolve_executable(&shell_environment);
        let environment = self.build_environment(&shell_environment);

        let use_shell = request.prefer_shell_execution && !cfg!(windows);
        let (program, arguments) = if use_shell {
            let fallback_shell = std::env::var("SHELL").ok();
            let shell = shell_path(
                shell_environment
                    .get("SHELL")
                    .map(String::as_str)
                    .or(fallback_shell.as_deref()),
            );
            let escaped = std::iter::once(executable.as_str())
                .chain(request.arguments.iter().map(String::as_str))
                .map(shell_escape)
                .collect::<Vec<_>>()
                .join(" ");
            (shell, vec!["-ilc".to_string(), format!("exec {escaped}")])
        } else {
            (executable.clone(), request.arguments.clone())
        };

        self.execute(
            &program,
            &arguments,
            &environment,
            request.working_directory.as_deref(),
            request.timeout,
            request.allow_non_zero_exit,
            &request.display_command(),
            request.on_output.as_ref(),
        )
        .await
        .map(|mut result| {
            result.used_shell = use_shell;
            result
        })
    }

    async fn run_shell_capture(&self, script: &str) -> Result<MiseProcessResult, MiseProcessError> {
        let shell_environment = self.shell_environment().await;
        let environment = self.build_environment(&shell_environment);
        let fallback_shell = std::env::var("SHELL").ok();
        let shell = shell_path(
            shell_environment
                .get("SHELL")
                .map(String::as_str)
                .or(fallback_shell.as_deref()),
        );

        self.execute(
            &shell,
            &["-ilc".to_string(), script.to_string()],
            &environment,
            None,
            SHELL_CAPTURE_TIMEOUT,
            true,
            "<login shell capture>",
            None,
        )
        .await
        .map(|mut result| {
            result.used_shell = true;
            result
        })
    }

    async fn resolve_executable_path(&self) -> String {
        let shell_environment = self.shell_environment().await;
        self.resolve_executable(&shell_environment)
    }

    async fn inspect_shell_environment(&self) -> ShellEnvironmentLoadResult {
        // Fresh capture on every inspection, matching the Dart "inspect"
        // semantics; the cached copy stays available for `run`.
        self.read_shell_environment().await
    }

    async fn inspect_windows_shim_path(&self) -> WindowsShimPathStatus {
        inspect_windows_shim_path(
            std::env::var("LOCALAPPDATA").ok().as_deref(),
            std::env::var("PATH").ok().as_deref(),
        )
    }

    fn configured_executable_path(&self) -> Option<String> {
        self.configured_executable_path.clone()
    }
}

/// Port of the timeout kill ladder: SIGTERM → 3s → SIGKILL → 1s.
pub(crate) async fn terminate_child(child: &mut tokio::process::Child) {
    #[cfg(unix)]
    {
        if let Some(pid) = child.id() {
            // SAFETY: `kill` only sends a signal to the child we own.
            unsafe {
                libc::kill(pid as i32, libc::SIGTERM);
            }
        }
        if tokio::time::timeout(TERMINATION_GRACE, child.wait())
            .await
            .is_err()
        {
            let _ = child.start_kill();
            let _ = tokio::time::timeout(KILL_GRACE, child.wait()).await;
        }
    }
    #[cfg(not(unix))]
    {
        let _ = child.start_kill();
        let _ = tokio::time::timeout(KILL_GRACE, child.wait()).await;
    }
}

// ---------------------------------------------------------------------------
// Windows shim PATH inspection
// ---------------------------------------------------------------------------

/// Port of `inspectWindowsShimPath`. Pure function of its inputs so it stays
/// testable on every platform.
pub fn inspect_windows_shim_path(
    local_app_data: Option<&str>,
    path_value: Option<&str>,
) -> WindowsShimPathStatus {
    let Some(local_app_data) = local_app_data
        .map(str::trim)
        .filter(|value| !value.is_empty())
    else {
        return WindowsShimPathStatus::missing(
            None,
            "当前还没法确认 Windows 终端是否已经接入 mise。可以先查看修复命令，按提示补齐后再重开终端。",
            Some(windows_shim_fix_command(None)),
        );
    };

    let shim_path = format!("{}\\mise\\shims", local_app_data.trim_end_matches('\\'));
    let normalized = normalize_windows_path_entries(path_value.unwrap_or_default());
    if normalized.contains(&shim_path.to_lowercase()) {
        WindowsShimPathStatus::present(shim_path)
    } else {
        WindowsShimPathStatus::missing(
            Some(shim_path.clone()),
            "检测到 Windows 终端还没有接入 mise shims。应用已经识别到该工具由 mise 管理，但新的 cmd / PowerShell 会话里还不能直接调用。 执行下面的命令后，重新打开终端即可生效。",
            Some(windows_shim_fix_command(Some(&shim_path))),
        )
    }
}

/// Normalize PATH entries for shim matching: trim, unify separators, drop
/// trailing separators, lowercase, de-duplicate preserving order.
fn normalize_windows_path_entries(path_value: &str) -> Vec<String> {
    let mut entries = Vec::new();
    for raw in path_value.split(';') {
        let mut entry = raw.trim().replace('/', "\\");
        while entry.ends_with('\\') && entry.len() > 1 {
            entry.pop();
        }
        if entry.is_empty() {
            continue;
        }
        let entry = entry.to_lowercase();
        if !entries.contains(&entry) {
            entries.push(entry);
        }
    }
    entries
}

/// Port of the PowerShell fix script from `_buildWindowsShimPathNotice`.
fn windows_shim_fix_command(shim_dir: Option<&str>) -> String {
    let shim = shim_dir.unwrap_or("$env:LOCALAPPDATA\\mise\\shims");
    format!(
        "$shimDir = \"{shim}\"\n\
         $userPath = [Environment]::GetEnvironmentVariable('Path', 'User')\n\
         if ($userPath -notlike \"*$shimDir*\") {{\n  \
         [Environment]::SetEnvironmentVariable('Path', \"$userPath;$shimDir\", 'User')\n  \
         Write-Host '已写入用户 PATH，重开终端后生效。'\n\
         }}\n\
         mise reshim"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Port of `uses configured executable path before discovery`.
    #[tokio::test]
    async fn uses_configured_executable_path_before_discovery() {
        let process = LocalMiseProcess::new(Some("/usr/local/bin/mise".to_string()));
        assert_eq!(
            process.resolve_executable(&HashMap::new()),
            "/usr/local/bin/mise"
        );
    }

    #[test]
    fn display_command_joins_arguments() {
        let request = MiseCommandRequest::new(["ls", "--json"]);
        assert_eq!(request.display_command(), "mise ls --json");
    }

    /// Port of the shim membership check (pure, platform independent).
    #[test]
    fn detects_windows_shim_path_membership() {
        let present = inspect_windows_shim_path(
            Some("C:\\Users\\demo\\AppData\\Local"),
            Some("C:\\Windows;C:\\Users\\demo\\AppData\\Local\\mise\\shims"),
        );
        assert!(!present.is_missing());

        let missing = inspect_windows_shim_path(
            Some("C:\\Users\\demo\\AppData\\Local"),
            Some("C:\\Windows;C:\\tools"),
        );
        assert!(missing.is_missing());
        assert_eq!(
            missing.shim_path.as_deref(),
            Some("C:\\Users\\demo\\AppData\\Local\\mise\\shims")
        );
        let preview = missing.command_preview.expect("expected fix command");
        assert!(preview.contains("mise\\shims"));
        assert!(preview.contains("mise reshim"));
    }

    #[test]
    fn normalizes_windows_path_entries_for_matching() {
        let entries = normalize_windows_path_entries(
            "C:\\Windows; c:/tools ;C:\\tools\\;C:\\TOOLS;c:\\tools",
        );
        assert_eq!(entries, vec!["c:\\windows", "c:\\tools"]);
    }

    #[test]
    fn missing_local_app_data_reports_unconfirmed_state() {
        let status = inspect_windows_shim_path(None, Some("C:\\Windows"));
        assert!(status.is_missing());
        assert!(status.shim_path.is_none());
        assert!(status
            .detail
            .as_deref()
            .unwrap()
            .contains("当前还没法确认 Windows 终端是否已经接入 mise"));
    }

    /// Runs `echo` through the raw executor to smoke-test spawn/timeout/exit
    /// handling end to end. (`run()` is the mise-specific wrapper that
    /// prepends the resolved mise binary, so these tests target `execute()`.)
    #[tokio::test]
    async fn executes_simple_command_and_collects_output() {
        let process = LocalMiseProcess::new(None);
        let result = process
            .execute(
                "echo",
                &["mise-gui".to_string()],
                &HashMap::new(),
                None,
                Duration::from_secs(5),
                false,
                "echo mise-gui",
                None,
            )
            .await
            .expect("echo must succeed");
        assert_eq!(result.stdout.trim(), "mise-gui");
        assert_eq!(result.exit_code, 0);
    }

    /// Non-zero exit without the flag must surface as a process error.
    #[tokio::test]
    async fn non_zero_exit_becomes_error_without_flag() {
        let process = LocalMiseProcess::new(None);
        let error = process
            .execute(
                "false",
                &[],
                &HashMap::new(),
                None,
                Duration::from_secs(5),
                false,
                "false",
                None,
            )
            .await
            .expect_err("false must fail");
        assert!(error.message.contains("exit code 1"));

        let result = process
            .execute(
                "false",
                &[],
                &HashMap::new(),
                None,
                Duration::from_secs(5),
                true,
                "false",
                None,
            )
            .await
            .expect("flagged run succeeds");
        assert_eq!(result.exit_code, 1);
    }

    /// Commands exceeding the timeout are killed and reported with exit -1.
    #[tokio::test]
    async fn times_out_long_running_commands() {
        let process = LocalMiseProcess::new(None);
        let result = process
            .execute(
                "sleep",
                &["30".to_string()],
                &HashMap::new(),
                None,
                Duration::from_millis(200),
                false,
                "sleep 30",
                None,
            )
            .await
            .expect("timeout returns result");
        assert_eq!(result.exit_code, -1);
        assert!(result.stderr.contains("timed out after 0s"));
    }
}
