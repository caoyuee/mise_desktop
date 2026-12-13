//! Shell environment parsing, proxy helpers and failure diagnosis ported
//! from `lib/services/mise_process_service.dart`.

use crate::models::{MiseFailureDiagnosis, ShellEnvironmentLoadResult};
use std::collections::{BTreeSet, HashMap};

pub const SHELL_ENVIRONMENT_START_MARKER: &str = "__MISE_GUI_SHELL_ENVIRONMENT_START__";
pub const SHELL_ENVIRONMENT_END_MARKER: &str = "__MISE_GUI_SHELL_ENVIRONMENT_END__";
pub const SHELL_COMMAND_START_MARKER: &str = "__MISE_GUI_SHELL_COMMAND_OUTPUT_START__";
pub const SHELL_COMMAND_END_MARKER: &str = "__MISE_GUI_SHELL_COMMAND_OUTPUT_END__";

/// Port of the mise proxy environment alias table.
const MISE_PROXY_ENVIRONMENT_ALIASES: [(&str, [&str; 2]); 4] = [
    ("http_proxy", ["http_proxy", "HTTP_PROXY"]),
    ("https_proxy", ["https_proxy", "HTTPS_PROXY"]),
    ("all_proxy", ["all_proxy", "ALL_PROXY"]),
    ("no_proxy", ["no_proxy", "NO_PROXY"]),
];

// ---------------------------------------------------------------------------
// Shell output parsing
// ---------------------------------------------------------------------------

/// Port of `parseShellEnvironmentOutput`.
pub fn parse_shell_environment_output(raw_output: &str) -> HashMap<String, String> {
    let payload = extract_delimited_shell_payload(
        raw_output,
        SHELL_ENVIRONMENT_START_MARKER,
        SHELL_ENVIRONMENT_END_MARKER,
    );
    if payload.is_empty() {
        return HashMap::new();
    }

    let mut environment = HashMap::new();
    for entry in payload.split('\0') {
        let Some(separator_index) = entry.find('=') else {
            continue;
        };
        if separator_index == 0 {
            continue;
        }
        let key = &entry[..separator_index];
        let value = &entry[separator_index + 1..];
        if !is_valid_environment_key(key) || value.is_empty() {
            continue;
        }
        environment.insert(key.to_string(), value.to_string());
    }

    environment
}

/// Port of `_extractDelimitedShellPayload`: content between the two markers
/// (whole input when the start marker is absent), NUL padding stripped.
pub fn extract_delimited_shell_payload(
    raw_output: &str,
    start_marker: &str,
    end_marker: &str,
) -> String {
    let Some(start_index) = raw_output.find(start_marker) else {
        return raw_output.to_string();
    };

    let mut payload_start = start_index + start_marker.len();
    let bytes = raw_output.as_bytes();
    while payload_start < bytes.len() && bytes[payload_start] == 0 {
        payload_start += 1;
    }

    let tail = &raw_output[payload_start..];
    let payload = match tail.find(end_marker) {
        Some(relative_end) => &tail[..relative_end],
        None => tail,
    };

    payload.trim_end_matches('\0').to_string()
}

/// Port of `RegExp(r'^[A-Za-z_][A-Za-z0-9_]*$')`.
fn is_valid_environment_key(key: &str) -> bool {
    let mut chars = key.chars();
    match chars.next() {
        Some(first) if first.is_ascii_alphabetic() || first == '_' => {}
        _ => return false,
    }
    chars.all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
}

// ---------------------------------------------------------------------------
// Proxy environment from the global mise config
// ---------------------------------------------------------------------------

/// Port of `readConfiguredMiseProxyEnvironmentSync`: read the proxy
/// environment from `$HOME/.config/mise/config.toml`'s `[env]` section.
pub fn read_configured_mise_proxy_environment() -> HashMap<String, String> {
    let Some(home) = home_directory() else {
        return HashMap::new();
    };
    let config_path = format!("{home}/.config/mise/config.toml");
    match std::fs::read_to_string(&config_path) {
        Ok(content) => parse_mise_proxy_environment_from_config(&content),
        Err(_) => HashMap::new(),
    }
}

/// Port of `parseMiseProxyEnvironmentFromConfig`.
pub fn parse_mise_proxy_environment_from_config(content: &str) -> HashMap<String, String> {
    let env = parse_toml_assignments(&extract_toml_section(content, "env"));
    if env.is_empty() {
        return HashMap::new();
    }

    let mut result = HashMap::new();
    for (_, aliases) in MISE_PROXY_ENVIRONMENT_ALIASES {
        let mut found: Option<String> = None;
        for alias in aliases.iter().copied() {
            if let Some(candidate) = env.get(alias).map(|v| v.trim()).filter(|v| !v.is_empty()) {
                found = Some(candidate.to_string());
                break;
            }
        }
        let Some(value) = found else { continue };
        for alias in aliases.iter().copied() {
            result.insert(alias.to_string(), value.clone());
        }
    }
    result
}

fn home_directory() -> Option<String> {
    ["HOME", "USERPROFILE"]
        .iter()
        .find_map(|key| std::env::var(key).ok().filter(|v| !v.is_empty()))
}

/// Port of `_globalMiseConfigPath` (exposed for diagnostics).
#[allow(dead_code)] // P2: consumed by the config layer when reading global settings.
pub fn global_mise_config_path() -> Option<String> {
    home_directory().map(|home| format!("{home}/.config/mise/config.toml"))
}

/// Port of `_extractTomlSection`.
fn extract_toml_section<'a>(content: &'a str, section_name: &str) -> Option<String> {
    if content.trim().is_empty() {
        return None;
    }

    let header = format!("[{section_name}]");
    let mut buffer: Vec<&str> = Vec::new();
    let mut collecting = false;

    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            if collecting {
                break;
            }
            if trimmed == header {
                collecting = true;
                buffer.push(line);
                continue;
            }
        }
        if collecting {
            buffer.push(line);
        }
    }

    if buffer.is_empty() {
        None
    } else {
        Some(buffer.join("\n").trim_end().to_string())
    }
}

/// Port of `_parseTomlAssignments` (a deliberately small parser that only
/// reads `key = value` assignments, matching the Dart implementation).
fn parse_toml_assignments(section: &Option<String>) -> HashMap<String, String> {
    let Some(section) = section else {
        return HashMap::new();
    };
    if section.trim().is_empty() {
        return HashMap::new();
    }

    let mut result = HashMap::new();
    for line in section.lines() {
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

/// Port of `_stripTomlQuotes`.
fn strip_toml_quotes(value: &str) -> String {
    let trimmed = value.trim();
    if trimmed.len() < 2 {
        return trimmed.to_string();
    }
    let first = trimmed.chars().next().unwrap();
    if first != '"' && first != '\'' {
        return trimmed.to_string();
    }
    let last = trimmed.chars().last().unwrap();
    if last != first {
        return trimmed.to_string();
    }

    trimmed[1..trimmed.len() - 1]
        .replace("\\\"", "\"")
        .replace("\\'", "'")
}

// ---------------------------------------------------------------------------
// HTTP proxy resolution (used by GitHub based update flows)
// ---------------------------------------------------------------------------

/// Port of `resolveHttpClientProxyConfiguration` for a request host+scheme.
#[allow(dead_code)] // P2: wired into the Rust HTTP client proxy config once remote fetching lands.
pub fn resolve_http_client_proxy_configuration(
    host: &str,
    scheme: &str,
    environment: &HashMap<String, String>,
) -> String {
    let no_proxy = environment
        .get("no_proxy")
        .or_else(|| environment.get("NO_PROXY"))
        .cloned();
    if matches_no_proxy(host, no_proxy.as_deref()) {
        return "DIRECT".to_string();
    }

    let lookup = |keys: [&str; 2]| -> Option<String> {
        keys.iter().find_map(|key| {
            environment
                .get(*key)
                .cloned()
                .filter(|v| !v.trim().is_empty())
        })
    };
    let raw_proxy = if scheme.eq_ignore_ascii_case("https") {
        lookup(["https_proxy", "HTTPS_PROXY"]).or_else(|| lookup(["all_proxy", "ALL_PROXY"]))
    } else {
        lookup(["http_proxy", "HTTP_PROXY"]).or_else(|| lookup(["all_proxy", "ALL_PROXY"]))
    };

    match format_http_client_proxy(raw_proxy.as_deref()) {
        Some(proxy) => format!("{proxy}; DIRECT"),
        None => "DIRECT".to_string(),
    }
}

/// Port of `_formatHttpClientProxy`: `scheme://host:port` → `PROXY host:port`
/// or `SOCKS host:port` for socks schemes.
fn format_http_client_proxy(raw_proxy: Option<&str>) -> Option<String> {
    let value = raw_proxy?.trim();
    if value.is_empty() {
        return None;
    }

    let (scheme, rest) = value.split_once("://")?;
    let authority = rest.split('/').next()?;
    let (host, port_text) = authority.rsplit_once(':')?;
    let port: u16 = port_text.parse().ok()?;
    if host.is_empty() {
        return None;
    }

    let proxy_type = if scheme.to_lowercase().starts_with("socks") {
        "SOCKS"
    } else {
        "PROXY"
    };
    Some(format!("{proxy_type} {host}:{port}"))
}

/// Port of `_matchesNoProxy`.
fn matches_no_proxy(host: &str, raw_no_proxy: Option<&str>) -> bool {
    let normalized_host = host.to_lowercase();
    let Some(value) = raw_no_proxy.map(str::trim).filter(|v| !v.is_empty()) else {
        return false;
    };

    for raw_rule in value.split(',') {
        let mut rule = raw_rule.trim().to_lowercase();
        if rule.is_empty() {
            continue;
        }
        if rule == "*" {
            return true;
        }
        if let Some(port_index) = rule.rfind(':') {
            if port_index > 0 {
                rule.truncate(port_index);
            }
        }
        if let Some(suffix) = rule.strip_prefix("*.") {
            if normalized_host.ends_with(&format!(".{suffix}")) {
                return true;
            }
        } else if rule.starts_with('.') {
            if normalized_host.ends_with(&rule) {
                return true;
            }
        } else if normalized_host == rule || normalized_host.ends_with(&format!(".{rule}")) {
            return true;
        }
    }

    false
}

// ---------------------------------------------------------------------------
// Failure helpers
// ---------------------------------------------------------------------------

/// Port of `isMiseCommandUnavailable` (message + stderr based).
pub fn is_mise_command_unavailable(message: &str, stderr: &str) -> bool {
    let stderr = stderr.to_lowercase();
    let message = message.to_lowercase();

    message.contains("unable to launch mise cli")
        || stderr.contains("no such file or directory")
        || stderr.contains("cannot find the file specified")
        || stderr.contains("failed to execvp")
        || stderr.contains("failed to start")
        || stderr.contains("not found")
}

/// Port of `recommendedMiseInstallCommand`.
pub fn recommended_mise_install_command() -> &'static str {
    if cfg!(target_os = "macos") {
        "brew install mise"
    } else if cfg!(windows) {
        "winget install jdx.mise"
    } else {
        "curl https://mise.run | sh"
    }
}

/// Port of `diagnoseMiseCommandFailure`.
#[allow(dead_code)] // P2: exposed as a command when the tool action layer lands (Dart call site: tools_page.dart).
pub fn diagnose_mise_command_failure(
    command: &str,
    stdout: Option<&str>,
    stderr: Option<&str>,
) -> Option<MiseFailureDiagnosis> {
    let combined = [stdout.unwrap_or(""), stderr.unwrap_or("")]
        .iter()
        .map(|item| item.trim())
        .filter(|item| !item.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
        .to_lowercase();

    if combined.is_empty() {
        return None;
    }

    if combined.contains("make: command not found") {
        return Some(MiseFailureDiagnosis {
            summary: "缺少 make，当前机器还不具备源码编译依赖。".to_string(),
            detail: format!(
                "{command} 执行失败。错误输出显示系统找不到 `make`，这类像 Redis 一样需要本地编译的工具通常还依赖 Xcode Command Line Tools。\
                 先执行 `xcode-select --install`，再用 `make --version` 和 `clang --version` 确认命令可用，然后重试。\
                 已保留实际 CLI 和原始错误输出。"
            ),
        });
    }

    if combined.contains("c compiler")
        || combined.contains("clang: command not found")
        || combined.contains("gcc: command not found")
        || combined.contains("no acceptable c compiler found")
    {
        return Some(MiseFailureDiagnosis {
            summary: "缺少 C 编译工具链，当前机器无法完成源码构建。".to_string(),
            detail: format!(
                "{command} 执行失败。错误输出显示系统缺少可用的 C 编译器。\
                 在 macOS 上先安装 Xcode Command Line Tools：`xcode-select --install`，然后确认 `clang --version`、`make --version` 可运行后再重试。\
                 已保留实际 CLI 和原始错误输出。"
            ),
        });
    }

    None
}

/// Port of the settings `source` collection used by environment signals.
pub fn collect_setting_sources(settings: &serde_json::Value) -> Vec<String> {
    fn visit(node: &serde_json::Value, sources: &mut BTreeSet<String>) {
        match node {
            serde_json::Value::Object(map) => {
                if let Some(source) = map
                    .get("source")
                    .and_then(|value| value.as_str())
                    .filter(|value| !value.is_empty())
                {
                    sources.insert(source.to_string());
                }
                for value in map.values() {
                    visit(value, sources);
                }
            }
            serde_json::Value::Array(items) => {
                for item in items {
                    visit(item, sources);
                }
            }
            _ => {}
        }
    }

    let mut sources = BTreeSet::new();
    visit(settings, &mut sources);
    sources.into_iter().collect()
}

/// Port of `_shellEscape` (single-quote wrapping).
pub fn shell_escape(value: &str) -> String {
    if value.is_empty() {
        return "''".to_string();
    }
    format!("'{}'", value.replace('\'', "'\"'\"'"))
}

/// Port of the `-ilc` shell selection: `$SHELL` when configured, otherwise
/// `/bin/zsh` on macOS and `/bin/bash` elsewhere.
pub fn shell_path(configured_shell: Option<&str>) -> String {
    match configured_shell.map(str::trim).filter(|v| !v.is_empty()) {
        Some(shell) => shell.to_string(),
        None => {
            if cfg!(target_os = "macos") {
                "/bin/zsh".to_string()
            } else {
                "/bin/bash".to_string()
            }
        }
    }
}

/// Port of the fallback detail text table for `ShellEnvironmentLoadResult`.
pub fn shell_environment_fallback_detail(kind: ShellFallbackKind) -> &'static str {
    match kind {
        ShellFallbackKind::NonZeroExit => "登录 shell 返回了非零退出码，已回退到桌面进程环境。",
        ShellFallbackKind::EmptyOutput => {
            "登录 shell 没有返回可解析的环境变量，已回退到桌面进程环境。"
        }
        ShellFallbackKind::Unparsable => "未能可靠解析 shell 输出，已回退到桌面进程环境。",
        ShellFallbackKind::Exception => "读取登录 shell 环境时发生异常，已回退到桌面进程环境。",
        ShellFallbackKind::Timeout => "读取登录 shell 环境超时，已回退到桌面进程环境。",
    }
}

#[derive(Debug, Clone, Copy)]
pub enum ShellFallbackKind {
    NonZeroExit,
    EmptyOutput,
    Unparsable,
    Exception,
    Timeout,
}

/// Convenience constructor mirroring the four Dart fallback results.
pub fn shell_fallback(kind: ShellFallbackKind) -> ShellEnvironmentLoadResult {
    ShellEnvironmentLoadResult::fallback(shell_environment_fallback_detail(kind))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Port of `parses shell environment output with startup banner noise`.
    #[test]
    fn parses_shell_environment_output_with_startup_banner_noise() {
        let environment = parse_shell_environment_output(
            "Welcome back to zsh!\n__MISE_GUI_SHELL_ENVIRONMENT_START__\u{0}\
             PATH=/usr/local/bin:/usr/bin\u{0}HOME=/Users/demo\u{0}\
             __MISE_GUI_SHELL_ENVIRONMENT_END__\u{0}",
        );

        assert_eq!(
            environment.get("PATH").map(String::as_str),
            Some("/usr/local/bin:/usr/bin")
        );
        assert_eq!(
            environment.get("HOME").map(String::as_str),
            Some("/Users/demo")
        );
        assert_eq!(environment.len(), 2);
    }

    /// Port of `parses proxy environment from mise config env section`.
    #[test]
    fn parses_proxy_environment_from_mise_config_env_section() {
        let environment = parse_mise_proxy_environment_from_config(
            "[tools]\nnode = \"20\"\n\n[env]\nhttps_proxy = \"http://127.0.0.1:7890\"\nno_proxy = \"localhost,127.0.0.1\"\n",
        );

        assert_eq!(
            environment.get("https_proxy").map(String::as_str),
            Some("http://127.0.0.1:7890")
        );
        assert_eq!(
            environment.get("HTTPS_PROXY").map(String::as_str),
            Some("http://127.0.0.1:7890")
        );
        assert_eq!(
            environment.get("no_proxy").map(String::as_str),
            Some("localhost,127.0.0.1")
        );
        assert_eq!(
            environment.get("NO_PROXY").map(String::as_str),
            Some("localhost,127.0.0.1")
        );
    }

    /// Port of `resolves HttpClient proxy configuration from proxy environment`.
    #[test]
    fn resolves_http_client_proxy_configuration_from_proxy_environment() {
        let mut environment = HashMap::new();
        environment.insert(
            "https_proxy".to_string(),
            "http://127.0.0.1:7890".to_string(),
        );

        let proxy =
            resolve_http_client_proxy_configuration("api.github.com", "https", &environment);
        environment.insert("no_proxy".to_string(), "localhost,127.0.0.1".to_string());
        let direct = resolve_http_client_proxy_configuration("localhost", "https", &environment);

        assert_eq!(proxy, "PROXY 127.0.0.1:7890; DIRECT");
        assert_eq!(direct, "DIRECT");
    }

    /// Port of `diagnoses missing make for source builds`.
    #[test]
    fn diagnoses_missing_make_for_source_builds() {
        let diagnosis = diagnose_mise_command_failure(
            "mise install redis@8.6.2",
            None,
            Some(
                "mise [redis] Compiling Redis from source...\n\
                 sh: make: command not found\n\
                 Failed to compile Redis. Make sure you have a C compiler (gcc/clang) and make installed.",
            ),
        );

        let diagnosis = diagnosis.expect("expected a diagnosis");
        assert!(diagnosis.summary.contains("缺少 make"));
        assert!(diagnosis.detail.contains("xcode-select --install"));
    }

    /// Port of `diagnoses missing compiler toolchain`.
    #[test]
    fn diagnoses_missing_compiler_toolchain() {
        let diagnosis = diagnose_mise_command_failure(
            "mise install erlang@27",
            None,
            Some("configure: error: no acceptable C compiler found in $PATH"),
        );

        let diagnosis = diagnosis.expect("expected a diagnosis");
        assert!(diagnosis.summary.contains("C 编译工具链"));
        assert!(diagnosis.detail.contains("clang --version"));
    }

    #[test]
    fn shell_escape_quotes_single_quotes() {
        assert_eq!(shell_escape(""), "''");
        assert_eq!(shell_escape("abc"), "'abc'");
        assert_eq!(shell_escape("it's"), "'it'\"'\"'s'");
    }
}
