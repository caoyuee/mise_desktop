//! JSON query layer ported from `lib/services/mise_query_service.dart`.
//!
//! Parse helpers are free functions so they can be tested without spawning
//! processes; `MiseQueryApi` is the injectable seam used by the domain layer.

use crate::models::{
    MiseCurrentToolRef, MiseInstalledToolVersionRef, MiseRemoteToolVersionRef,
    MiseResolvedExecutableRef,
};
use crate::process::{MiseCommandRequest, MiseProcessApi, MiseProcessError};
use crate::shellenv::{
    extract_delimited_shell_payload, shell_escape, SHELL_COMMAND_END_MARKER,
    SHELL_COMMAND_START_MARKER,
};
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

/// Timeout for `mise ls-remote --json` (network bound), mirroring Dart.
const REMOTE_VERSIONS_TIMEOUT_MS: u64 = 90_000;

/// Object-safe seam mirroring the Dart `MiseQueryService` surface.
#[async_trait::async_trait]
pub trait MiseQueryApi: Send + Sync {
    async fn fetch_installed_tools(
        &self,
    ) -> Result<BTreeMap<String, Vec<MiseInstalledToolVersionRef>>, MiseProcessError>;
    /// Port of the Dart overload with `workingDirectory:` (project scans run
    /// mise inside the workspace so its config resolution kicks in).
    async fn fetch_installed_tools_in(
        &self,
        working_directory: &str,
    ) -> Result<BTreeMap<String, Vec<MiseInstalledToolVersionRef>>, MiseProcessError>;
    async fn fetch_current_tools(&self) -> Result<Vec<MiseCurrentToolRef>, MiseProcessError>;
    async fn fetch_remote_versions(
        &self,
        tool: &str,
    ) -> Result<Vec<MiseRemoteToolVersionRef>, MiseProcessError>;
    async fn fetch_outdated(&self)
        -> Result<BTreeMap<String, serde_json::Value>, MiseProcessError>;
    async fn fetch_settings(&self) -> Result<serde_json::Value, MiseProcessError>;
    async fn fetch_environment(&self) -> Result<HashMap<String, String>, MiseProcessError>;
    async fn fetch_executable(
        &self,
        subject: &str,
    ) -> Result<MiseResolvedExecutableRef, MiseProcessError>;
    async fn fetch_shell_executable(
        &self,
        subject: &str,
    ) -> Result<MiseResolvedExecutableRef, MiseProcessError>;
}

/// Production implementation backed by `MiseProcessApi`.
pub struct LocalMiseQuery {
    process: Arc<dyn MiseProcessApi>,
}

impl LocalMiseQuery {
    pub fn new(process: Arc<dyn MiseProcessApi>) -> Self {
        Self { process }
    }

    fn parse_error(command: &str, result: &crate::process::MiseProcessResult) -> MiseProcessError {
        MiseProcessError::new(
            format!("Failed to parse mise JSON output for `{command}`."),
            result.stdout.clone(),
            result.exit_code,
        )
    }
}

#[async_trait::async_trait]
impl MiseQueryApi for LocalMiseQuery {
    /// Port of `fetchInstalledTools` (`mise ls --json`).
    async fn fetch_installed_tools(
        &self,
    ) -> Result<BTreeMap<String, Vec<MiseInstalledToolVersionRef>>, MiseProcessError> {
        let result = self
            .process
            .run(&MiseCommandRequest::new(["ls", "--json"]))
            .await?;
        let tools = parse_installed_tools(&result.stdout)
            .ok_or_else(|| Self::parse_error("ls --json", &result))?;
        Ok(tools)
    }

    async fn fetch_installed_tools_in(
        &self,
        working_directory: &str,
    ) -> Result<BTreeMap<String, Vec<MiseInstalledToolVersionRef>>, MiseProcessError> {
        let result = self
            .process
            .run(
                &MiseCommandRequest::new(["ls", "--json"])
                    .with_working_directory(working_directory),
            )
            .await?;
        let tools = parse_installed_tools(&result.stdout)
            .ok_or_else(|| Self::parse_error("ls --json", &result))?;
        Ok(tools)
    }

    /// Port of `fetchCurrentTools` (`mise current`).
    async fn fetch_current_tools(&self) -> Result<Vec<MiseCurrentToolRef>, MiseProcessError> {
        let result = self
            .process
            .run(&MiseCommandRequest::new(["current"]))
            .await?;
        Ok(parse_current_tools(&result.stdout))
    }

    /// Port of `fetchRemoteVersions` (`mise ls-remote --json {tool}`).
    async fn fetch_remote_versions(
        &self,
        tool: &str,
    ) -> Result<Vec<MiseRemoteToolVersionRef>, MiseProcessError> {
        let mut request = MiseCommandRequest::new(["ls-remote", "--json", tool]);
        request.timeout = std::time::Duration::from_millis(REMOTE_VERSIONS_TIMEOUT_MS);
        let result = self.process.run(&request).await?;
        parse_remote_versions(&result.stdout, tool)
            .ok_or_else(|| Self::parse_error("ls-remote --json", &result))
    }

    /// Port of `fetchOutdated` (`mise outdated --json`).
    async fn fetch_outdated(
        &self,
    ) -> Result<BTreeMap<String, serde_json::Value>, MiseProcessError> {
        let result = self
            .process
            .run(&MiseCommandRequest::new(["outdated", "--json"]))
            .await?;
        parse_string_keyed_object(&result.stdout)
            .map(BTreeMap::from_iter)
            .ok_or_else(|| Self::parse_error("outdated --json", &result))
    }

    /// Port of `fetchSettings` (`mise settings ls --json-extended`).
    async fn fetch_settings(&self) -> Result<serde_json::Value, MiseProcessError> {
        let result = self
            .process
            .run(&MiseCommandRequest::new([
                "settings",
                "ls",
                "--json-extended",
            ]))
            .await?;
        serde_json::from_str(&result.stdout)
            .map_err(|_| Self::parse_error("settings ls --json-extended", &result))
    }

    /// Port of `fetchEnvironment` (`mise env -J`).
    async fn fetch_environment(&self) -> Result<HashMap<String, String>, MiseProcessError> {
        let result = self
            .process
            .run(&MiseCommandRequest::new(["env", "-J"]))
            .await?;
        parse_environment_map(&result.stdout).ok_or_else(|| Self::parse_error("env -J", &result))
    }

    /// Port of `fetchExecutable` (`mise which {subject}`).
    async fn fetch_executable(
        &self,
        subject: &str,
    ) -> Result<MiseResolvedExecutableRef, MiseProcessError> {
        let result = self
            .process
            .run(&MiseCommandRequest::new(["which", subject]).with_allow_non_zero_exit())
            .await?;
        Ok(MiseResolvedExecutableRef {
            subject: subject.to_string(),
            command: format!("mise which {subject}"),
            exit_code: result.exit_code,
            stdout: result.stdout,
            stderr: result.stderr,
        })
    }

    /// Port of `fetchShellExecutable`: a login-shell `command -v` probe that
    /// reveals what the user's own shell actually resolves for the subject.
    async fn fetch_shell_executable(
        &self,
        subject: &str,
    ) -> Result<MiseResolvedExecutableRef, MiseProcessError> {
        let start = shell_escape(SHELL_COMMAND_START_MARKER);
        let end = shell_escape(SHELL_COMMAND_END_MARKER);
        let subject = shell_escape(subject);
        let script = format!(
            "printf '%s\\n' {start}; command -v {subject}; status=$?; printf '%s\\n' {end}; exit $status"
        );

        let result = self.process.run_shell_capture(&script).await?;
        let stdout = trim_blank_edge_lines(&extract_delimited_shell_payload(
            &result.stdout,
            SHELL_COMMAND_START_MARKER,
            SHELL_COMMAND_END_MARKER,
        ));

        Ok(MiseResolvedExecutableRef {
            subject: subject.to_string(),
            command: format!("command -v {subject}"),
            exit_code: result.exit_code,
            stdout,
            stderr: result.stderr,
        })
    }
}

// ---------------------------------------------------------------------------
// Pure parse helpers
// ---------------------------------------------------------------------------

/// Port of the `mise ls --json` parsing: an object keyed by tool, whose
/// values are arrays of installed-version refs. The tool name is injected
/// into every ref (mise does not repeat it inside items).
pub fn parse_installed_tools(
    stdout: &str,
) -> Option<BTreeMap<String, Vec<MiseInstalledToolVersionRef>>> {
    let value: serde_json::Value = serde_json::from_str(stdout).ok()?;
    let map = value.as_object()?;

    let mut tools = BTreeMap::new();
    for (tool, items) in map {
        let mut versions = Vec::new();
        if let Some(list) = items.as_array() {
            for item in list {
                let mut item = item.as_object()?.clone();
                item.entry("tool")
                    .or_insert_with(|| serde_json::Value::String(tool.clone()));
                if let Ok(reference) = serde_json::from_value::<MiseInstalledToolVersionRef>(
                    serde_json::Value::Object(item),
                ) {
                    versions.push(reference);
                }
            }
        }
        tools.insert(tool.clone(), versions);
    }
    Some(tools)
}

/// Port of the `mise current` line parsing (`^(\S+)\s+(\S+)`).
pub fn parse_current_tools(stdout: &str) -> Vec<MiseCurrentToolRef> {
    stdout
        .lines()
        .filter_map(|raw_line| {
            let line = raw_line.trim();
            if line.is_empty() {
                return None;
            }
            let mut parts = line.split_whitespace();
            let tool = parts.next()?;
            let version = parts.next()?;
            Some(MiseCurrentToolRef {
                tool: tool.to_string(),
                version: version.to_string(),
                raw_line: line.to_string(),
            })
        })
        .collect()
}

/// Port of the `mise ls-remote --json` parsing: an array of remote version
/// refs (tool injected when absent; a top-level object with a `versions`
/// array is accepted too).
pub fn parse_remote_versions(stdout: &str, tool: &str) -> Option<Vec<MiseRemoteToolVersionRef>> {
    let value: serde_json::Value = serde_json::from_str(stdout).ok()?;
    let list = match &value {
        serde_json::Value::Array(list) => list.clone(),
        serde_json::Value::Object(map) => map.get("versions")?.as_array()?.clone(),
        _ => return None,
    };

    let mut versions = Vec::new();
    for item in list {
        let mut item = item.as_object()?.clone();
        item.entry("tool")
            .or_insert_with(|| serde_json::Value::String(tool.to_string()));
        if let Ok(reference) =
            serde_json::from_value::<MiseRemoteToolVersionRef>(serde_json::Value::Object(item))
        {
            versions.push(reference);
        }
    }
    Some(versions)
}

/// Parses a JSON object into string-keyed entries (outdated payloads).
pub fn parse_string_keyed_object(stdout: &str) -> Option<Vec<(String, serde_json::Value)>> {
    let value: serde_json::Value = serde_json::from_str(stdout).ok()?;
    let map = value.as_object()?;
    Some(
        map.iter()
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect(),
    )
}

/// Port of the `mise env -J` parsing: keep string values only.
pub fn parse_environment_map(stdout: &str) -> Option<HashMap<String, String>> {
    let value: serde_json::Value = serde_json::from_str(stdout).ok()?;
    let map = value.as_object()?;

    let mut environment = HashMap::new();
    for (key, value) in map {
        if let Some(text) = value.as_str() {
            environment.insert(key.clone(), text.to_string());
        }
    }
    Some(environment)
}

/// Drops leading/trailing blank lines and trims the right side of each line.
fn trim_blank_edge_lines(payload: &str) -> String {
    let lines: Vec<&str> = payload
        .lines()
        .map(|line| line.trim_end())
        .skip_while(|line| line.is_empty())
        .collect();
    let lines: Vec<&str> = lines
        .into_iter()
        .rev()
        .skip_while(|line| line.is_empty())
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Port of `parses installed tools with active flags and sources`.
    #[test]
    fn parses_installed_tools_with_active_flags_and_sources() {
        let stdout = r#"{
          "node": [
            {
              "version": "20.16.0",
              "requested_version": "20",
              "install_path": "/Users/demo/.local/share/mise/installs/node/20.16.0",
              "installed": true,
              "active": true,
              "source": { "type": "mise.toml", "path": "/workspace/mise.toml" }
            },
            { "version": "18.20.4", "installed": true }
          ],
          "go": []
        }"#;

        let tools = parse_installed_tools(stdout).expect("valid payload");
        let node = tools.get("node").expect("node entry");
        assert_eq!(node.len(), 2);
        assert_eq!(node[0].tool, "node");
        assert!(node[0].active);
        assert_eq!(
            node[0].source.as_ref().map(|s| s.source_type.as_str()),
            Some("mise.toml")
        );
        assert!(!node[1].active);
        assert_eq!(tools.get("go").map(Vec::len), Some(0));
    }

    #[test]
    fn parses_current_tool_lines() {
        let tools = parse_current_tools("node 20.16.0\npython 3.11.10\n\nnoise-line");
        assert_eq!(tools.len(), 2);
        assert_eq!(tools[0].tool, "node");
        assert_eq!(tools[0].version, "20.16.0");
        assert_eq!(tools[0].raw_line, "node 20.16.0");
        assert_eq!(tools[1].version, "3.11.10");
    }

    #[test]
    fn parses_remote_versions_and_defaults_rolling_flag() {
        let stdout = r#"[
          { "version": "21.0.2" },
          { "version": "3.35.6", "rolling": true, "created_at": "2025-09-01" }
        ]"#;
        let versions = parse_remote_versions(stdout, "flutter").expect("valid payload");
        assert_eq!(versions.len(), 2);
        assert_eq!(versions[0].tool, "flutter");
        assert!(!versions[0].rolling);
        assert!(versions[1].rolling);
    }

    #[test]
    fn keeps_only_string_values_in_environment_map() {
        let stdout = r#"{ "PATH": "/usr/bin", "JAVA_HOME": "/opt/jdk", "NESTED": {"a": 1} }"#;
        let environment = parse_environment_map(stdout).expect("valid payload");
        assert_eq!(
            environment.get("PATH").map(String::as_str),
            Some("/usr/bin")
        );
        assert!(!environment.contains_key("NESTED"));
    }

    #[test]
    fn trims_shell_command_payload_noise() {
        assert_eq!(
            trim_blank_edge_lines("\n\n/usr/bin/node\n\n"),
            "/usr/bin/node"
        );
        assert_eq!(trim_blank_edge_lines("a  \n\nb"), "a\n\nb");
    }
}
