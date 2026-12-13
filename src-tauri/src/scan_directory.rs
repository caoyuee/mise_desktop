//! Port of `lib/services/scan_directory_service.dart`.
//!
//! Persists the user's project scan directories as
//! `mise_gui/project_scan_directories.json` (same file the Flutter app
//! writes), normalizing/deduplicating/covering entries on every read.

use crate::models::ScanDirectoryRecord;
use serde_json::Value;
use std::path::{Path, PathBuf};

/// Port of `LocalScanDirectoryService`. `override_dir` replaces the platform
/// default directory (tests).
pub struct ScanDirectoryStore {
    #[allow(dead_code)] // P2 tests inject a temp directory here.
    override_dir: Option<PathBuf>,
}

impl Default for ScanDirectoryStore {
    fn default() -> Self {
        Self::new()
    }
}

impl ScanDirectoryStore {
    pub fn new() -> Self {
        Self { override_dir: None }
    }

    #[allow(dead_code)] // test-only directory override (P5 may expose a data-dir setting)
    pub fn with_dir(dir: PathBuf) -> Self {
        Self {
            override_dir: Some(dir),
        }
    }

    /// Port of `fetchDirectories`.
    pub fn fetch_directories(&self) -> Vec<ScanDirectoryRecord> {
        match self.read_directories() {
            Some(directories) => {
                let normalized = normalize_directories(directories.clone());
                if !same_directories(&directories, &normalized) {
                    self.write_directories(&normalized);
                }
                normalized
            }
            None => {
                // Missing file: seed the default directory and persist it.
                let fallback = normalize_directories(default_directories());
                self.write_directories(&fallback);
                fallback
            }
        }
    }

    /// Port of `addDirectory` — existing entries are re-enabled.
    pub fn add_directory(&self, path: &str) -> Vec<ScanDirectoryRecord> {
        let normalized = normalize_path(path);
        if normalized.is_empty() {
            return self.fetch_directories();
        }

        let mut directories = self.fetch_directories();
        if let Some(existing) = directories
            .iter_mut()
            .find(|entry| entry.path() == normalized)
        {
            *existing = existing.with_enabled(true);
            let next = normalize_directories(directories);
            self.write_directories(&next);
            return next;
        }

        directories.push(ScanDirectoryRecord::new(normalized));
        let next = normalize_directories(directories);
        self.write_directories(&next);
        next
    }

    /// Port of `removeDirectory`.
    pub fn remove_directory(&self, path: &str) -> Vec<ScanDirectoryRecord> {
        let normalized = normalize_path(path);
        let directories = self.fetch_directories();
        let next = normalize_directories(
            directories
                .into_iter()
                .filter(|entry| entry.path() != normalized)
                .collect(),
        );
        self.write_directories(&next);
        next
    }

    /// Port of `setDirectoryEnabled`.
    pub fn set_directory_enabled(&self, path: &str, enabled: bool) -> Vec<ScanDirectoryRecord> {
        let normalized = normalize_path(path);
        let directories = self.fetch_directories();
        let next = normalize_directories(
            directories
                .into_iter()
                .map(|entry| {
                    if entry.path() == normalized {
                        entry.with_enabled(enabled)
                    } else {
                        entry
                    }
                })
                .collect(),
        );
        self.write_directories(&next);
        next
    }

    fn storage_file(&self) -> PathBuf {
        if let Some(dir) = &self.override_dir {
            return dir.join("project_scan_directories.json");
        }

        let home = std::env::var("HOME").ok().filter(|v| !v.is_empty());
        let app_data = std::env::var("APPDATA").ok().filter(|v| !v.is_empty());

        if cfg!(target_os = "macos") {
            if let Some(home) = &home {
                return PathBuf::from(format!(
                    "{home}/Library/Application Support/mise_gui/project_scan_directories.json"
                ));
            }
        }
        if cfg!(target_os = "windows") {
            if let Some(app_data) = &app_data {
                return PathBuf::from(format!(
                    "{app_data}\\mise_gui\\project_scan_directories.json"
                ));
            }
        }
        if let Some(home) = &home {
            return PathBuf::from(format!(
                "{home}/.local/state/mise_gui/project_scan_directories.json"
            ));
        }
        PathBuf::from(".mise_gui_project_scan_directories.json")
    }

    /// Port of `_readDirectories`; `None` means "file missing" (callers fall
    /// back to the default directory).
    fn read_directories(&self) -> Option<Vec<ScanDirectoryRecord>> {
        let file = self.storage_file();
        if !file.exists() {
            return None;
        }

        let raw = std::fs::read_to_string(file).ok()?;
        if raw.trim().is_empty() {
            return Some(Vec::new());
        }

        let decoded: Value = serde_json::from_str(&raw).ok()?;
        let items = decoded.as_array()?;
        let records: Vec<ScanDirectoryRecord> = items
            .iter()
            .filter_map(|item| {
                let path = item.get("path")?.as_str()?.to_string();
                let enabled = item.get("enabled").and_then(Value::as_bool).unwrap_or(true);
                let normalized = normalize_path(&path);
                if normalized.is_empty() {
                    return None;
                }
                Some(ScanDirectoryRecord {
                    path: normalized,
                    enabled,
                })
            })
            .collect();

        Some(dedupe_directories(records))
    }

    /// Port of `_writeDirectories` — best-effort, matching Dart's try/catch.
    fn write_directories(&self, directories: &[ScanDirectoryRecord]) {
        let file = self.storage_file();
        if let Some(parent) = file.parent() {
            if std::fs::create_dir_all(parent).is_err() {
                return;
            }
        }
        let encoded: Vec<Value> = directories
            .iter()
            .map(|directory| {
                serde_json::json!({
                    "path": directory.path(),
                    "enabled": directory.enabled(),
                })
            })
            .collect();
        if let Ok(payload) = serde_json::to_string_pretty(&encoded) {
            let _ = std::fs::write(file, payload);
        }
    }
}

/// Port of `_defaultDirectories` (the process working directory).
fn default_directories() -> Vec<ScanDirectoryRecord> {
    let cwd = std::env::current_dir().unwrap_or_default();
    let path = normalize_path(&cwd.to_string_lossy());
    if path.is_empty() {
        return Vec::new();
    }
    vec![ScanDirectoryRecord::new(path)]
}

/// Port of `_dedupe` (last occurrence wins, first position kept).
fn dedupe_directories(directories: Vec<ScanDirectoryRecord>) -> Vec<ScanDirectoryRecord> {
    let mut deduped: Vec<ScanDirectoryRecord> = Vec::new();
    for directory in directories {
        if let Some(existing) = deduped
            .iter_mut()
            .find(|entry| entry.path() == directory.path())
        {
            *existing = directory;
        } else {
            deduped.push(directory);
        }
    }
    deduped
}

/// Port of `_normalizeDirectories`: dedupe, sort by (depth, lowercase path),
/// then drop directories covered by kept ancestors.
pub fn normalize_directories(directories: Vec<ScanDirectoryRecord>) -> Vec<ScanDirectoryRecord> {
    let mut sorted = dedupe_directories(directories);
    sorted.sort_by(|a, b| {
        path_depth(a.path())
            .cmp(&path_depth(b.path()))
            .then_with(|| a.path().to_lowercase().cmp(&b.path().to_lowercase()))
    });

    let mut kept: Vec<ScanDirectoryRecord> = Vec::new();
    for directory in sorted {
        let covered_by_enabled_ancestor = kept
            .iter()
            .any(|existing| existing.enabled() && contains_path(existing.path(), directory.path()));
        if covered_by_enabled_ancestor {
            continue;
        }

        let covered_by_disabled_ancestor = kept.iter().any(|existing| {
            !existing.enabled() && contains_path(existing.path(), directory.path())
        });
        if covered_by_disabled_ancestor && !directory.enabled() {
            continue;
        }

        kept.push(directory);
    }
    kept
}

/// Port of `_sameDirectories`.
fn same_directories(left: &[ScanDirectoryRecord], right: &[ScanDirectoryRecord]) -> bool {
    left.len() == right.len()
        && left
            .iter()
            .zip(right.iter())
            .all(|(a, b)| a.path() == b.path() && a.enabled() == b.enabled())
}

/// Port of `_containsPath`.
fn contains_path(parent: &str, child: &str) -> bool {
    let parent = normalize_comparable_path(parent);
    let child = normalize_comparable_path(child);
    child == parent || child.starts_with(&format!("{parent}/"))
}

/// Port of `_normalizeComparablePath` (backslashes to slashes, no trailing).
fn normalize_comparable_path(path: &str) -> String {
    let mut normalized = path.replace('\\', "/");
    while normalized.ends_with('/') {
        normalized.pop();
    }
    normalized
}

/// Port of `_pathDepth` (non-empty `/`-separated segment count).
fn path_depth(path: &str) -> usize {
    normalize_comparable_path(path)
        .split('/')
        .filter(|segment| !segment.is_empty())
        .count()
}

/// Port of `_normalizePath` — trim, expand `~/`, make absolute, strip
/// trailing separators (keeping Windows drive roots like `C:/`).
pub fn normalize_path(path: &str) -> String {
    let home = std::env::var("HOME").ok().filter(|v| !v.is_empty());
    normalize_path_with_home(path, home.as_deref())
}

/// Same normalization with an injected `HOME` (tests inject to avoid touching
/// the process environment).
pub fn normalize_path_with_home(path: &str, home: Option<&str>) -> String {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return String::new();
    }

    let expanded = if trimmed.starts_with("~/") {
        match home {
            Some(home) => format!("{home}/{}", &trimmed[2..]),
            None => trimmed.to_string(),
        }
    } else {
        trimmed.to_string()
    };

    // Dart `Directory(expanded).absolute.path`: lexical absolutization
    // (no symlink or `..` resolution).
    let candidate = Path::new(&expanded);
    let absolute = if candidate.is_absolute() {
        candidate.to_path_buf()
    } else {
        std::env::current_dir().unwrap_or_default().join(candidate)
    };
    let mut normalized = absolute.to_string_lossy().to_string();

    let separator = if cfg!(target_os = "windows") {
        '\\'
    } else {
        '/'
    };
    while normalized.len() > 1
        && normalized.ends_with(separator)
        && !(cfg!(target_os = "windows") && is_windows_drive_root(&normalized))
    {
        normalized.pop();
    }
    normalized
}

/// Port of the Windows `^[A-Za-z]:/$` guard.
fn is_windows_drive_root(path: &str) -> bool {
    let bytes = path.as_bytes();
    bytes.len() == 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'/' || bytes[2] == b'\\')
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn fetch_seeds_default_directory_when_file_missing() {
        let dir = tempdir().unwrap();
        let store = ScanDirectoryStore::with_dir(dir.path().to_path_buf());

        let directories = store.fetch_directories();

        let cwd = std::env::current_dir().unwrap();
        assert_eq!(directories.len(), 1);
        assert_eq!(directories[0].path(), cwd.to_string_lossy().to_string());
        assert!(directories[0].enabled());
        // The default directory was persisted so the next fetch reads it back.
        let file = dir.path().join("project_scan_directories.json");
        let raw = std::fs::read_to_string(file).unwrap();
        assert!(raw.contains(&directories[0].path()));
    }

    #[test]
    fn add_remove_and_toggle_roundtrip() {
        let dir = tempdir().unwrap();
        let store = ScanDirectoryStore::with_dir(dir.path().to_path_buf());
        let path = normalize_path_with_home("/tmp/mise-gui-project", None);

        let after_add = store.add_directory(&path);
        assert!(after_add.iter().any(|d| d.path() == path && d.enabled()));

        // Adding the same path again keeps a single entry for it.
        let again = store.add_directory(&path);
        assert_eq!(again.iter().filter(|d| d.path() == path).count(), 1);

        let disabled = store.set_directory_enabled(&path, false);
        let entry = disabled.iter().find(|d| d.path() == path).unwrap();
        assert!(!entry.enabled());

        let after_remove = store.remove_directory(&path);
        assert!(!after_remove.iter().any(|d| d.path() == path));
    }

    #[test]
    fn entries_are_deduplicated_with_last_value_winning() {
        let first = ScanDirectoryRecord::new("/a".to_string());
        let second = ScanDirectoryRecord {
            path: "/a".into(),
            enabled: false,
        };

        let normalized = normalize_directories(vec![first, second]);

        assert_eq!(normalized.len(), 1);
        assert!(!normalized[0].enabled());
    }

    #[test]
    fn enabled_ancestors_cover_descendants() {
        let parent = ScanDirectoryRecord::new("/work".to_string());
        let child = ScanDirectoryRecord::new("/work/project".to_string());

        let normalized = normalize_directories(vec![child, parent]);

        assert_eq!(normalized.len(), 1);
        assert_eq!(normalized[0].path(), "/work");
    }

    #[test]
    fn disabled_ancestors_cover_only_disabled_descendants() {
        let disabled_parent = ScanDirectoryRecord {
            path: "/work".into(),
            enabled: false,
        };
        let disabled_child = ScanDirectoryRecord {
            path: "/work/project".into(),
            enabled: false,
        };
        let enabled_child = ScanDirectoryRecord::new("/work/enabled-project".to_string());

        let normalized =
            normalize_directories(vec![disabled_child, enabled_child, disabled_parent]);

        // The disabled subtree collapses, the enabled leaf survives.
        assert_eq!(normalized.len(), 2);
        assert!(normalized.iter().any(|d| d.path() == "/work"));
        assert!(normalized
            .iter()
            .any(|d| d.path() == "/work/enabled-project"));
    }

    #[test]
    fn normalization_sorts_by_depth_then_name() {
        let deep = ScanDirectoryRecord::new("/a/b/c".to_string());
        let shallow = ScanDirectoryRecord::new("/z".to_string());

        let normalized = normalize_directories(vec![deep, shallow]);

        assert_eq!(normalized[0].path(), "/z");
    }

    #[test]
    fn normalization_survives_missing_file_and_garbage_entries() {
        let dir = tempdir().unwrap();
        let store = ScanDirectoryStore::with_dir(dir.path().to_path_buf());
        let good = normalize_path_with_home("/tmp/good", None);
        std::fs::write(
            dir.path().join("project_scan_directories.json"),
            r#"[{"path": "   "}, {"path": "/tmp/good", "enabled": true}, "not-an-object"]"#,
        )
        .unwrap();

        let directories = store.fetch_directories();

        assert_eq!(directories.len(), 1);
        assert_eq!(directories[0].path(), good);
    }

    #[test]
    fn normalize_path_expands_home_and_trailing_slashes() {
        let normalized = normalize_path_with_home("/tmp/mise/", None);
        assert_eq!(normalized, "/tmp/mise");

        let home = "/Users/dev";
        assert_eq!(
            normalize_path_with_home("~/project/", Some(home)),
            "/Users/dev/project"
        );

        let root = normalize_path_with_home("/", None);
        assert_eq!(root, "/");

        let relative = normalize_path_with_home("sub/dir", Some(home));
        let cwd = std::env::current_dir().unwrap();
        assert_eq!(
            relative,
            format!("{}/sub/dir", cwd.to_string_lossy().to_string())
        );

        assert_eq!(normalize_path_with_home("   ", None), "");
    }

    #[test]
    fn contains_path_matches_exact_and_children_only() {
        assert!(contains_path("/work", "/work"));
        assert!(contains_path("/work", "/work/project"));
        assert!(!contains_path("/work", "/worker"));
        assert!(contains_path("C:\\work", "C:/work/project"));
    }
}
