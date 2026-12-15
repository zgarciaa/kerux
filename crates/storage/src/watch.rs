//! Watching a collection folder for changes made outside the app (a `git
//! checkout`, an editor), with the `watch` feature: the GUI's, never the
//! CLI's.
//!
//! The OS reports each file as it changes; a checkout is hundreds of
//! reports. A thread of the watcher waits until none came for the debounce
//! delay, then calls back once, and the caller loads the collection again
//! through [`Storage`](kerux_core::Storage).

use std::path::{Component, Path, PathBuf};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::Duration;

use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher as _};

/// Watches a folder and everything in it until it is dropped.
pub struct Watcher {
    /// Dropping it ends the thread: its channel closes.
    _inner: RecommendedWatcher,
}

impl Watcher {
    /// Watches `root`. `changed` is called on the watcher's thread once a
    /// change was followed by `debounce` without another. Changes under a
    /// name that starts with `.` (`.git`) and reads do not count.
    pub fn new(
        root: &Path,
        debounce: Duration,
        changed: impl Fn() + Send + 'static,
    ) -> Result<Watcher, String> {
        let (tx, rx) = mpsc::channel::<notify::Result<Event>>();
        let mut inner = notify::recommended_watcher(tx).map_err(|err| err.to_string())?;
        inner
            .watch(root, RecursiveMode::Recursive)
            .map_err(|err| format!("{}: {err}", root.display()))?;
        // macOS reports the canonical path (`/private/var` for `/var`).
        let roots: Vec<PathBuf> = [Some(root.to_path_buf()), root.canonicalize().ok()]
            .into_iter()
            .flatten()
            .collect();
        std::thread::Builder::new()
            .name("kerux-watch".into())
            .spawn(move || {
                // Ends when the watcher is dropped.
                while let Ok(event) = rx.recv() {
                    if !counts(&roots, &event) {
                        continue;
                    }
                    loop {
                        match rx.recv_timeout(debounce) {
                            Ok(_) => {}
                            Err(RecvTimeoutError::Timeout) => break,
                            Err(RecvTimeoutError::Disconnected) => return,
                        }
                    }
                    changed();
                }
            })
            .map_err(|err| err.to_string())?;
        Ok(Watcher { _inner: inner })
    }
}

/// Whether `event` may change what the collection holds. An error counts:
/// the OS may have dropped reports (an overflow), so the caller reloads.
fn counts(roots: &[PathBuf], event: &notify::Result<Event>) -> bool {
    let Ok(event) = event else {
        return true;
    };
    if matches!(event.kind, EventKind::Access(_)) {
        return false;
    }
    // No paths: the OS asks for a rescan.
    event.paths.is_empty() || event.paths.iter().any(|path| !is_hidden(roots, path))
}

/// Whether `path` is under a name in the collection folder (one of `roots`)
/// that starts with `.`. A path outside it is not.
fn is_hidden(roots: &[PathBuf], path: &Path) -> bool {
    let Some(relative) = roots.iter().find_map(|root| path.strip_prefix(root).ok()) else {
        return false;
    };
    relative.components().any(|component| match component {
        Component::Normal(name) => name.as_encoded_bytes().starts_with(b"."),
        _ => false,
    })
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Instant;

    use notify::event::{AccessKind, CreateKind};

    use super::*;

    fn scratch(test: &str) -> PathBuf {
        let dir = std::env::temp_dir()
            .join("kerux-storage-watch")
            .join(format!("{test}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join(".git")).unwrap();
        fs::create_dir_all(dir.join("users")).unwrap();
        dir
    }

    /// Waits up to `limit` for `calls` to reach `n`.
    fn wait_for(calls: &AtomicUsize, n: usize, limit: Duration) -> bool {
        let start = Instant::now();
        while start.elapsed() < limit {
            if calls.load(Ordering::SeqCst) >= n {
                return true;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        false
    }

    #[test]
    fn a_burst_of_changes_is_one_call_within_a_second() {
        let dir = scratch("burst");
        let calls = Arc::new(AtomicUsize::new(0));
        let counter = calls.clone();
        // Longer than any pause between two writes of the burst, which a
        // slow disk (Windows CI) can make over 100 ms.
        let debounce = Duration::from_millis(300);
        let watcher = Watcher::new(&dir, debounce, move || {
            counter.fetch_add(1, Ordering::SeqCst);
        })
        .unwrap();
        for n in 0..50 {
            fs::write(dir.join("users").join(format!("r{n}.toml")), "name = 'r'\n").unwrap();
        }
        // The second counts from the end of the burst: how long the writes
        // take is the disk's time (slow on CI runners), not the watcher's.
        assert!(wait_for(&calls, 1, Duration::from_secs(1)), "no call");
        // The burst was one: nothing more comes.
        std::thread::sleep(2 * debounce);
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        fs::remove_file(dir.join("users").join("r0.toml")).unwrap();
        assert!(wait_for(&calls, 2, Duration::from_secs(1)), "no call");
        drop(watcher);
        fs::write(dir.join("after.toml"), "").unwrap();
        std::thread::sleep(2 * debounce);
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn hidden_folders_and_reads_do_not_count() {
        let root = &[PathBuf::from("/c")];
        let event = |kind, path: &str| Ok(Event::new(kind).add_path(PathBuf::from(path)));
        let create = EventKind::Create(CreateKind::File);
        assert!(counts(root, &event(create, "/c/users/a.toml")));
        assert!(!counts(root, &event(create, "/c/.git/index.lock")));
        assert!(!counts(root, &event(create, "/c/users/.a.toml.swp")));
        let read = EventKind::Access(AccessKind::Any);
        assert!(!counts(root, &event(read, "/c/users/a.toml")));
        // A rescan, or an error, reloads.
        assert!(counts(root, &Ok(Event::new(EventKind::Any))));
        assert!(counts(root, &Err(notify::Error::generic("overflow"))));
        // The collection's own folder may be under a hidden one.
        let hidden = &[PathBuf::from("/home/a/.apis/c")];
        assert!(counts(hidden, &event(create, "/home/a/.apis/c/a.toml")));
        assert!(counts(root, &event(create, "/elsewhere/.a")));
    }
}
