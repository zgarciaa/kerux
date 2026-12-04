//! Atomic file writes: the bytes go to a temporary file in the same folder,
//! which then replaces the target with one rename. A reader, or a process
//! that dies halfway, sees the old file or the new one, never a mix.

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

/// Writes `bytes` to `path` atomically.
pub fn write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    write_with(path, bytes, || {})
}

/// [`write`], calling `between` after the temporary file is complete and
/// before the rename: tests stop the write there.
pub(crate) fn write_with(path: &Path, bytes: &[u8], between: impl FnOnce()) -> io::Result<()> {
    let temp = temp_path(path)?;
    let result = (|| {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        // The new file keeps the old one's permissions (a read-only bit,
        // Unix modes); a missing old file leaves the defaults.
        if let Ok(meta) = fs::metadata(path) {
            let _ = fs::set_permissions(&temp, meta.permissions());
        }
        between();
        rename(&temp, path)?;
        sync_dir(path);
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}

/// `.<name>.<pid>-<n>.tmp` next to `path`: hidden on Unix, unique in the
/// process, and not a `.toml` file, so a leftover is never loaded.
fn temp_path(path: &Path) -> io::Result<PathBuf> {
    static COUNTER: AtomicU32 = AtomicU32::new(0);
    let name = path
        .file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "the path has no file name"))?;
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    Ok(path.with_file_name(format!(
        ".{}.{}-{n}.tmp",
        name.to_string_lossy(),
        std::process::id()
    )))
}

/// `fs::rename`, retried for a moment on Windows when another process (an
/// antivirus scanner, the search indexer, an editor) holds the target open
/// without sharing deletion: the usual cause of a spurious "access denied".
pub fn rename(from: &Path, to: &Path) -> io::Result<()> {
    const TRIES: u32 = if cfg!(windows) { 10 } else { 1 };
    let mut tries = 0;
    loop {
        match fs::rename(from, to) {
            Err(err) if err.kind() == io::ErrorKind::PermissionDenied && tries + 1 < TRIES => {
                tries += 1;
                std::thread::sleep(std::time::Duration::from_millis(20 * u64::from(tries)));
            }
            result => return result,
        }
    }
}

/// Makes the rename durable on Unix, where a directory entry is only
/// written when the directory is synced. Best effort: the file is already
/// in place.
fn sync_dir(path: &Path) {
    #[cfg(unix)]
    if let Some(dir) = path.parent()
        && let Ok(dir) = fs::File::open(dir)
    {
        let _ = dir.sync_all();
    }
    #[cfg(not(unix))]
    let _ = path;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(test: &str) -> PathBuf {
        let dir = std::env::temp_dir()
            .join("kerux-storage-atomic")
            .join(format!("{test}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn entries(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn a_write_replaces_the_file_and_leaves_nothing_behind() {
        let dir = scratch("replace");
        let path = dir.join("a.toml");
        write(&path, b"name = \"new\"\n").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"name = \"new\"\n");
        write(&path, b"name = \"newer\"\n").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"name = \"newer\"\n");
        assert_eq!(entries(&dir), ["a.toml"]);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_write_killed_before_the_rename_leaves_the_old_file() {
        let dir = scratch("killed");
        let path = dir.join("a.toml");
        fs::write(&path, "name = \"old\"\n").unwrap();
        // The process dies between the two steps: no cleanup runs, as with
        // a kill.
        let killed = std::panic::catch_unwind(|| {
            write_with(&path, b"name = \"new\"\n", || panic!("killed")).unwrap();
        });
        assert!(killed.is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), "name = \"old\"\n");
        // The complete temporary file is left, under a name no load reads.
        let names = entries(&dir);
        assert_eq!(names.len(), 2, "{names:?}");
        assert!(names[0].starts_with(".a.toml.") && names[0].ends_with(".tmp"));
        assert_eq!(names[1], "a.toml");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_failed_write_cleans_up() {
        let dir = scratch("failed");
        // The target is a directory: the rename fails, the old one stays.
        let path = dir.join("a.toml");
        fs::create_dir(&path).unwrap();
        fs::write(path.join("inner"), "x").unwrap();
        assert!(write(&path, b"x").is_err());
        assert_eq!(entries(&dir), ["a.toml"]);
        assert!(path.join("inner").is_file());
        fs::remove_dir_all(&dir).unwrap();
    }
}
