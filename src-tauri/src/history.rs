//! Port of `lib/services/history_service.dart`.
//!
//! Best-effort JSON persistence of operation history. Storage paths mirror
//! the Flutter app exactly (`mise_gui/gui_history.json` under the platform
//! app-data location) so both apps share the same history file.

use crate::models::HistoryEntry;
use serde_json::Value;
use std::path::PathBuf;

/// Port of `LocalHistoryService`. `override_dir` replaces the platform
/// default directory (tests); keep it `pub` for future dependency injection.
pub struct HistoryStore {
    max_entries: usize,
    #[allow(dead_code)] // P2 tests inject a temp directory here.
    override_dir: Option<PathBuf>,
}

impl Default for HistoryStore {
    fn default() -> Self {
        Self::new()
    }
}

impl HistoryStore {
    pub fn new() -> Self {
        Self {
            max_entries: 40,
            override_dir: None,
        }
    }

    #[allow(dead_code)] // test-only directory override (P5 may expose a data-dir setting)
    pub fn with_dir(dir: PathBuf) -> Self {
        Self {
            max_entries: 40,
            override_dir: Some(dir),
        }
    }

    fn history_file(&self) -> PathBuf {
        if let Some(dir) = &self.override_dir {
            return dir.join("gui_history.json");
        }

        let home = std::env::var("HOME").ok().filter(|v| !v.is_empty());
        let app_data = std::env::var("APPDATA").ok().filter(|v| !v.is_empty());

        if cfg!(target_os = "macos") {
            if let Some(home) = &home {
                return PathBuf::from(format!(
                    "{home}/Library/Application Support/mise_gui/gui_history.json"
                ));
            }
        }
        if cfg!(target_os = "windows") {
            if let Some(app_data) = &app_data {
                return PathBuf::from(format!("{app_data}\\mise_gui\\gui_history.json"));
            }
        }
        if let Some(home) = &home {
            return PathBuf::from(format!("{home}/.local/state/mise_gui/gui_history.json"));
        }
        // Dart falls back to the process working directory.
        PathBuf::from(".mise_gui_history.json")
    }

    /// Port of `appendEntry` — best-effort: persistence failures never block
    /// UI actions (Dart swallows every error).
    pub fn append_entry(&self, entry: &HistoryEntry) {
        let history_file = self.history_file();
        if let Some(parent) = history_file.parent() {
            if let Err(_) = std::fs::create_dir_all(parent) {
                return;
            }
        }

        let mut entries = self.read_entries(&history_file);
        entries.insert(0, entry.clone());
        entries.truncate(self.max_entries);

        let encoded = entries
            .iter()
            .map(|entry| serde_json::to_value(entry).unwrap_or(Value::Null))
            .collect::<Vec<_>>();
        if let Ok(payload) = serde_json::to_string_pretty(&encoded) {
            // Dart writes with a trailing newline? `writeAsString` does not
            // append one; mirror that exactly.
            let _ = std::fs::write(history_file, payload);
        }
    }

    /// Port of `fetchHistory` — any failure yields an empty history.
    pub fn fetch_history(&self) -> Vec<HistoryEntry> {
        self.read_entries(&self.history_file())
    }

    /// Port of `_readEntries`: missing/empty/invalid files decode to `[]`,
    /// and non-object items are skipped (Dart `whereType<Map>`).
    fn read_entries(&self, file: &PathBuf) -> Vec<HistoryEntry> {
        let Ok(raw) = std::fs::read_to_string(file) else {
            return Vec::new();
        };
        if raw.trim().is_empty() {
            return Vec::new();
        }

        let Ok(decoded) = serde_json::from_str::<Value>(&raw) else {
            return Vec::new();
        };
        let Some(items) = decoded.as_array() else {
            return Vec::new();
        };

        items
            .iter()
            .filter_map(|item| serde_json::from_value::<HistoryEntry>(item.clone()).ok())
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{HealthLevel, HistoryEntry, HistoryStatus};
    use tempfile::tempdir;

    fn entry(command: &str) -> HistoryEntry {
        HistoryEntry::new(
            command.to_string(),
            "1700000000000",
            "install node".to_string(),
            HealthLevel::Info,
        )
    }

    #[test]
    fn missing_file_returns_empty_history() {
        let dir = tempdir().unwrap();
        let store = HistoryStore::with_dir(dir.path().to_path_buf());
        assert!(store.fetch_history().is_empty());
    }

    #[test]
    fn append_then_fetch_roundtrips() {
        let dir = tempdir().unwrap();
        let store = HistoryStore::with_dir(dir.path().to_path_buf());

        store.append_entry(&entry("mise use --install node@22"));
        store.append_entry(&entry("mise install"));

        let history = store.fetch_history();
        assert_eq!(history.len(), 2);
        // Newest entry first.
        assert_eq!(history[0].command(), "mise install");
        assert_eq!(history[1].command(), "mise use --install node@22");

        // A fresh store reading the same directory sees the same history.
        let reopened = HistoryStore::with_dir(dir.path().to_path_buf());
        assert_eq!(reopened.fetch_history().len(), 2);
    }

    #[test]
    fn history_is_capped_at_40_entries() {
        let dir = tempdir().unwrap();
        let store = HistoryStore::with_dir(dir.path().to_path_buf());

        for index in 0..45 {
            store.append_entry(&entry(&format!("mise cmd-{index}")));
        }

        let history = store.fetch_history();
        assert_eq!(history.len(), 40);
        assert_eq!(history[0].command(), "mise cmd-44");
        assert_eq!(history[39].command(), "mise cmd-5");
    }

    #[test]
    fn malformed_and_non_object_entries_are_ignored() {
        let dir = tempdir().unwrap();
        let store = HistoryStore::with_dir(dir.path().to_path_buf());
        let file = dir.path().join("gui_history.json");
        std::fs::write(
            &file,
            r#"["not-an-object", {"command": "mise install", "timestamp": 1, "detail": "d"}]"#,
        )
        .unwrap();

        let history = store.fetch_history();

        assert_eq!(history.len(), 1);
        assert_eq!(history[0].command(), "mise install");
    }

    #[test]
    fn failure_entry_roundtrips_status_and_exit_code() {
        let dir = tempdir().unwrap();
        let store = HistoryStore::with_dir(dir.path().to_path_buf());

        let failed = entry("mise install")
            .with_status(HistoryStatus::Failure)
            .with_exit_code(Some(1));
        store.append_entry(&failed);

        let history = store.fetch_history();
        assert_eq!(history[0].status(), HistoryStatus::Failure);
        assert_eq!(history[0].exit_code(), Some(1));
        assert!(history[0].is_failure());
    }
}
