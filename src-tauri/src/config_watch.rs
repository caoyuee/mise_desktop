//! Port of `lib/services/config_watch_service.dart` (`LocalConfigWatchService`).
//!
//! Dart exposes a `Stream<void>` per caller; in Tauri the replacement surface
//! is the `mise_watch_config_paths` command plus a `mise-config-changed`
//! window event. Watching a file path resolves to watching its (existing)
//! parent directory and filtering events by file name — identical to the
//! Dart `_watchFile` approach — with the same 320 ms trailing debounce.

use notify::{RecommendedWatcher, RecursiveMode, Watcher};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::Mutex;
use std::time::Duration;

/// Event name emitted on the Tauri window after the debounce settles.
pub const CONFIG_WATCH_EVENT: &str = "mise-config-changed";

/// Port of `_debounceDelay = const Duration(milliseconds: 320)`.
pub const CONFIG_WATCH_DEBOUNCE: Duration = Duration::from_millis(320);

/// Managed watch state; at most one active session (Dart replaces the
/// subscription on every `watchPaths` call, mirroring that here).
pub struct MiseConfigWatchState {
    session: Mutex<Option<ConfigWatchSession>>,
}

impl MiseConfigWatchState {
    pub fn new() -> Self {
        Self {
            session: Mutex::new(None),
        }
    }

    /// Port of `watchPaths`: replaces the active watcher set. An empty list
    /// stops watching. The emit closure runs on the debounce thread once the
    /// event stream has been quiet for [`CONFIG_WATCH_DEBOUNCE`].
    pub fn replace(
        &self,
        paths: Vec<String>,
        emit: std::sync::Arc<dyn Fn() + Send + Sync>,
    ) -> Result<(), String> {
        let mut guard = self.session.lock().map_err(|error| error.to_string())?;
        // Dropping the previous session stops its watcher and thread first.
        *guard = None;

        if paths.is_empty() {
            return Ok(());
        }
        let unique_paths: Vec<String> = {
            let mut seen = HashSet::new();
            paths
                .into_iter()
                .filter(|path| !path.is_empty() && seen.insert(path.clone()))
                .collect()
        };
        let session = ConfigWatchSession::spawn(unique_paths, emit)?;
        *guard = Some(session);
        Ok(())
    }
}

enum Signal {
    Event,
    Stop,
}

/// One active watch: an OS watcher plus the debounce thread that turns a
/// quiet event stream into a single emit.
pub struct ConfigWatchSession {
    _watcher: RecommendedWatcher,
    stop_sender: Sender<Signal>,
}

impl Drop for ConfigWatchSession {
    fn drop(&mut self) {
        // Dropping `_watcher` closes the notify channel; the stop signal
        // covers the debounce wait so the thread exits promptly.
        let _ = self.stop_sender.send(Signal::Stop);
    }
}

impl ConfigWatchSession {
    /// Port of `_watchFile` per path plus the Dart debounce timer semantics.
    pub fn spawn(
        paths: Vec<String>,
        emit: std::sync::Arc<dyn Fn() + Send + Sync>,
    ) -> Result<Self, String> {
        let (signal_sender, signal_receiver) = channel::<Signal>();
        let (stop_sender, stop_receiver) = channel::<Signal>();
        let watcher_targets = paths.clone();
        let thread_emit = emit.clone();

        let watcher =
            notify::recommended_watcher(move |result: Result<notify::Event, notify::Error>| {
                if let Ok(event) = result {
                    for path in event.paths {
                        if event_paths_target(&path, &watcher_targets) {
                            let _ = signal_sender.send(Signal::Event);
                        }
                    }
                }
            })
            .map_err(|error| error.to_string())?;

        let mut watcher = watcher;
        for target in &paths {
            // Dart resolves the parent directory (walking up to the nearest
            // existing ancestor) and watches it non-recursively.
            let Some(path) = PathBuf::from(target).parent().map(Path::to_path_buf) else {
                continue;
            };
            let Some(directory) = resolve_watch_directory(&path) else {
                continue;
            };
            watcher
                .watch(&directory, RecursiveMode::NonRecursive)
                .map_err(|error| format!("{}: {error}", directory.display()))?;
        }

        std::thread::Builder::new()
            .name("mise-config-watch".to_string())
            .spawn(move || debounce_loop(signal_receiver, stop_receiver, thread_emit))
            .map_err(|error| error.to_string())?;

        Ok(Self {
            _watcher: watcher,
            stop_sender,
        })
    }
}

/// Debounce thread body: wait for the first event, then keep restarting the
/// 320 ms window while events keep arriving, and emit once it stays quiet.
fn debounce_loop(
    signal_receiver: Receiver<Signal>,
    stop_receiver: Receiver<Signal>,
    emit: std::sync::Arc<dyn Fn() + Send + Sync>,
) {
    loop {
        match select_first(&signal_receiver, &stop_receiver) {
            Some(LoopSignal::Stop) | None => return,
            Some(LoopSignal::Event) => {}
        }
        // Trailing debounce: each new event restarts the window.
        loop {
            match signal_receiver.recv_timeout(CONFIG_WATCH_DEBOUNCE) {
                Ok(Signal::Event) => continue,
                Ok(Signal::Stop) => return,
                Err(RecvTimeoutError::Timeout) => break,
                Err(RecvTimeoutError::Disconnected) => return,
            }
        }
        emit();
    }
}

enum LoopSignal {
    Event,
    Stop,
}

/// `recv` on both channels; both senders dropping (watcher gone + session
/// dropped) also ends the loop.
fn select_first(
    signal_receiver: &Receiver<Signal>,
    stop_receiver: &Receiver<Signal>,
) -> Option<LoopSignal> {
    // Drain any pending stop signal first so shutdown is never starved by a
    // blocking recv on the event channel.
    if let Ok(signal) = stop_receiver.try_recv() {
        return match signal {
            Signal::Stop => Some(LoopSignal::Stop),
            Signal::Event => Some(LoopSignal::Event),
        };
    }
    match signal_receiver.recv() {
        Ok(Signal::Event) => Some(LoopSignal::Event),
        Ok(Signal::Stop) => Some(LoopSignal::Stop),
        Err(_) => None,
    }
}

/// Port of `_eventMatchesTarget`: file name equality against the watch set.
fn event_paths_target(path: &Path, targets: &[String]) -> bool {
    let Some(file_name) = path.file_name() else {
        return false;
    };
    let file_name = file_name.to_string_lossy();
    targets.iter().any(|target| {
        Path::new(target)
            .file_name()
            .map(|name| name.to_string_lossy() == file_name)
            .unwrap_or(false)
    })
}

/// Port of `_resolveWatchDirectory`: walk up from the candidate directory to
/// the nearest existing ancestor. `None` when nothing exists (Dart keeps the
/// initial path and the `exists()` check skips it).
fn resolve_watch_directory(directory: &Path) -> Option<PathBuf> {
    if directory.as_os_str().is_empty() {
        return None;
    }
    let mut candidate = directory.to_path_buf();
    loop {
        if candidate.exists() {
            return Some(candidate);
        }
        if !candidate.pop() {
            return None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc as StdArc;
    use tempfile::tempdir;

    #[test]
    fn resolve_watch_directory_walks_up_to_existing_ancestor() {
        let dir = tempdir().unwrap();
        let nested = dir.path().join("a").join("b");
        assert_eq!(
            resolve_watch_directory(&nested),
            Some(dir.path().to_path_buf())
        );
        assert_eq!(
            resolve_watch_directory(dir.path()),
            Some(dir.path().to_path_buf())
        );
        assert_eq!(resolve_watch_directory(Path::new("")), None);
    }

    #[test]
    fn event_paths_target_matches_file_name_only() {
        let targets = vec!["/etc/mise/config.toml".to_string()];
        assert!(event_paths_target(
            Path::new("/other/dir/config.toml"),
            &targets
        ));
        assert!(!event_paths_target(
            Path::new("/other/dir/other.toml"),
            &targets
        ));
        assert!(!event_paths_target(Path::new("/other/dir"), &targets));
    }

    #[cfg(unix)]
    #[test]
    fn watch_session_fires_only_for_target_file_names() {
        let dir = tempdir().unwrap();
        let watched = dir.path().join("config.toml");
        std::fs::write(&watched, "initial").unwrap();
        let other = dir.path().join("other.toml");

        let counter = StdArc::new(AtomicUsize::new(0));
        let observed = counter.clone();
        let emit = StdArc::new(move || {
            observed.fetch_add(1, Ordering::SeqCst);
        });

        let state = MiseConfigWatchState::new();
        state
            .replace(vec![watched.to_string_lossy().to_string()], emit.clone())
            .unwrap();

        // Unrelated file names must not trigger the event.
        std::fs::write(&other, "noise").unwrap();
        std::thread::sleep(Duration::from_millis(700));
        assert_eq!(counter.load(Ordering::SeqCst), 0);

        // The watched file name does, after the 320 ms debounce.
        std::fs::write(&watched, "updated").unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        while counter.load(Ordering::SeqCst) == 0 && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(
            counter.load(Ordering::SeqCst) >= 1,
            "target file change must emit after debounce"
        );

        // Replacing with an empty list stops the previous session cleanly.
        state.replace(Vec::new(), emit).unwrap();
    }

    #[allow(dead_code)]
    fn unused_pathbuf_helper() -> PathBuf {
        PathBuf::new()
    }
}
