//! [`OsTrash`], with the `os-trash` feature: the desktop app's delete moves
//! requests and folders to the OS trash, where the user can restore them
//! ([Q21](../../../docs/open-questions.md#q21)). The CLI and the tests use
//! [`crate::Permanent`].
//!
//! Our own code instead of the `trash` crate, unmaintained since its last
//! release; one function per platform:
//! - Windows: the Recycle Bin, through `SHFileOperationW`.
//! - macOS: `NSFileManager`'s `trashItemAtURL`.
//! - Other Unix: the freedesktop.org Trash specification 1.0. The home
//!   trash when the file is on its file system; otherwise the trash of the
//!   file's mount point, `$topdir/.Trash/$uid` or `$topdir/.Trash-$uid`
//!   (a collection under `/mnt/c` in WSL).

use std::io;
use std::path::Path;

use kerux_core::storage::Trash;

/// [`Trash`] that moves to the OS trash.
#[derive(Clone, Copy, Debug, Default)]
pub struct OsTrash;

impl Trash for OsTrash {
    fn remove(&self, path: &Path) -> io::Result<()> {
        platform::trash(&std::path::absolute(path)?)
    }
}

#[cfg(windows)]
mod platform {
    use std::io;
    use std::os::windows::ffi::OsStrExt as _;
    use std::path::Path;

    use windows_sys::Win32::UI::Shell::{
        FO_DELETE, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT,
        FOF_WANTNUKEWARNING, SHFILEOPSTRUCTW, SHFileOperationW,
    };

    /// `path` is absolute. An item the Recycle Bin cannot take (on a drive
    /// without one, or too large) would be deleted for good: the shell asks
    /// first (`FOF_WANTNUKEWARNING`), and a no is an error.
    pub(super) fn trash(path: &Path) -> io::Result<()> {
        // A list of paths, each ended by a NUL, and the list by another.
        // The shell takes `\` only.
        let mut from: Vec<u16> = path
            .as_os_str()
            .encode_wide()
            .map(|unit| {
                if unit == u16::from(b'/') {
                    u16::from(b'\\')
                } else {
                    unit
                }
            })
            .collect();
        from.extend([0, 0]);
        let flags =
            FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_WANTNUKEWARNING | FOF_NOERRORUI | FOF_SILENT;
        let mut operation = SHFILEOPSTRUCTW {
            wFunc: FO_DELETE,
            pFrom: from.as_ptr(),
            fFlags: u16::try_from(flags).expect("the flags fit the field"),
            ..SHFILEOPSTRUCTW::default()
        };
        // SAFETY: `operation` is valid for the call and `from` outlives it.
        let code = unsafe { SHFileOperationW(&mut operation) };
        if code != 0 {
            return Err(io::Error::other(format!(
                "the Recycle Bin refused it (error {code:#x})"
            )));
        }
        if operation.fAnyOperationsAborted != 0 {
            return Err(io::Error::other(
                "moving it to the Recycle Bin was cancelled",
            ));
        }
        Ok(())
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use std::io;
    use std::path::Path;

    use objc2_foundation::{NSFileManager, NSString, NSURL};

    pub(super) fn trash(path: &Path) -> io::Result<()> {
        let path = path
            .to_str()
            .ok_or_else(|| io::Error::other("the path is not valid Unicode"))?;
        let url = NSURL::fileURLWithPath(&NSString::from_str(path));
        NSFileManager::defaultManager()
            .trashItemAtURL_resultingItemURL_error(&url, None)
            .map_err(|err| io::Error::other(err.localizedDescription().to_string()))
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
mod platform {
    use std::ffi::{OsStr, OsString};
    use std::fmt::Write as _;
    use std::fs::{self, DirBuilder, OpenOptions};
    use std::io::{self, Write as _};
    use std::os::unix::ffi::OsStrExt as _;
    use std::os::unix::fs::{DirBuilderExt as _, MetadataExt as _};
    use std::path::{Path, PathBuf};

    /// How many taken names in `files/` are tried before giving up.
    const MAX_NAMES: usize = 1000;

    pub(super) fn trash(path: &Path) -> io::Result<()> {
        let home = home_trash().ok_or_else(|| {
            io::Error::other("no trash folder: neither XDG_DATA_HOME nor HOME is set")
        })?;
        trash_with(&home, path)
    }

    /// `$XDG_DATA_HOME/Trash`, by default `~/.local/share/Trash`.
    fn home_trash() -> Option<PathBuf> {
        let data = std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .filter(|dir| dir.is_absolute())
            .or_else(|| {
                let home = PathBuf::from(std::env::var_os("HOME")?);
                home.is_absolute().then(|| home.join(".local/share"))
            })?;
        Some(data.join("Trash"))
    }

    /// Moves `path`, absolute, to the trash `home` if it is on the same
    /// file system, else to the trash of its mount point.
    pub(super) fn trash_with(home: &Path, path: &Path) -> io::Result<()> {
        let device = fs::symlink_metadata(path)?.dev();
        if device_of(home)? == device {
            return move_into(home, path, path.as_os_str());
        }
        let top = mount_point(path, device);
        // Paths in the trash of a mount point are relative to it.
        let relative = path
            .strip_prefix(&top)
            .map_err(|_| io::Error::other("cannot find the mount point"))?
            .as_os_str();
        // SAFETY: getuid has no preconditions and cannot fail.
        let uid = unsafe { libc::getuid() };
        let shared = top.join(".Trash");
        if is_shared_trash(&shared) {
            let own = shared.join(uid.to_string());
            if make_dirs(&own).is_ok() {
                return move_into(&own, path, relative);
            }
        }
        move_into(&top.join(format!(".Trash-{uid}")), path, relative)
    }

    /// The device of `path`, or of its nearest folder that exists.
    fn device_of(path: &Path) -> io::Result<u64> {
        let mut path = path;
        loop {
            match fs::metadata(path) {
                Ok(metadata) => return Ok(metadata.dev()),
                Err(err) if err.kind() == io::ErrorKind::NotFound => {
                    path = path.parent().ok_or(err)?;
                }
                Err(err) => return Err(err),
            }
        }
    }

    /// The topmost folder above `path` on `device`.
    fn mount_point(path: &Path, device: u64) -> PathBuf {
        let mut top = path;
        while let Some(parent) = top.parent() {
            match fs::metadata(parent) {
                Ok(metadata) if metadata.dev() == device => top = parent,
                _ => break,
            }
        }
        top.to_path_buf()
    }

    /// `$topdir/.Trash` counts only as a folder, not a link, with the
    /// sticky bit.
    fn is_shared_trash(path: &Path) -> bool {
        fs::symlink_metadata(path)
            .is_ok_and(|metadata| metadata.file_type().is_dir() && metadata.mode() & 0o1000 != 0)
    }

    fn make_dirs(trash: &Path) -> io::Result<()> {
        let mut builder = DirBuilder::new();
        builder.recursive(true).mode(0o700);
        builder.create(trash.join("files"))?;
        builder.create(trash.join("info"))
    }

    /// Writes the `.trashinfo` file, claiming its name, then moves `path`
    /// into `files/`. `original`: the `Path` key's value.
    fn move_into(trash: &Path, path: &Path, original: &OsStr) -> io::Result<()> {
        make_dirs(trash)?;
        let name = path
            .file_name()
            .ok_or_else(|| io::Error::other("nothing to move to the trash"))?;
        let info = info_text(original);
        for n in 1..=MAX_NAMES {
            let name = numbered(name, n);
            let mut info_name = name.clone();
            info_name.push(".trashinfo");
            let info_path = trash.join("info").join(info_name);
            let mut file = match OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&info_path)
            {
                Ok(file) => file,
                Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(err) => return Err(err),
            };
            let target = trash.join("files").join(&name);
            if fs::symlink_metadata(&target).is_ok() {
                let _ = fs::remove_file(&info_path);
                continue;
            }
            let moved = file
                .write_all(info.as_bytes())
                .and_then(|()| fs::rename(path, &target));
            if moved.is_err() {
                let _ = fs::remove_file(&info_path);
            }
            return moved;
        }
        Err(io::Error::other("the trash has no free name for it"))
    }

    /// `name`, then `name.2`, `name.3`, …
    fn numbered(name: &OsStr, n: usize) -> OsString {
        let mut name = name.to_owned();
        if n > 1 {
            name.push(format!(".{n}"));
        }
        name
    }

    fn info_text(original: &OsStr) -> String {
        format!(
            "[Trash Info]\nPath={}\nDeletionDate={}\n",
            encode(original.as_bytes()),
            local_time()
        )
    }

    /// Percent-encodes every byte but the unreserved ones and `/`, as the
    /// spec's `Path` key wants.
    pub(super) fn encode(bytes: &[u8]) -> String {
        let mut text = String::with_capacity(bytes.len());
        for &byte in bytes {
            if byte.is_ascii_alphanumeric() || b"-._~/".contains(&byte) {
                text.push(char::from(byte));
            } else {
                let _ = write!(text, "%{byte:02X}");
            }
        }
        text
    }

    /// Now, in local time: `2026-12-15T09:30:00`.
    fn local_time() -> String {
        // SAFETY: a null pointer asks only for the return value.
        let now = unsafe { libc::time(std::ptr::null_mut()) };
        // SAFETY: `tm` is plain data; all zeros is a valid value.
        let mut tm: libc::tm = unsafe { std::mem::zeroed() };
        // SAFETY: both pointers are valid for the call; localtime_r is the
        // thread-safe form.
        if unsafe { libc::localtime_r(&now, &mut tm) }.is_null() {
            return "1970-01-01T00:00:00".to_owned();
        }
        format!(
            "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}",
            i64::from(tm.tm_year) + 1900,
            tm.tm_mon + 1,
            tm.tm_mday,
            tm.tm_hour,
            tm.tm_min,
            tm.tm_sec
        )
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        fn scratch(test: &str) -> PathBuf {
            let dir = std::env::temp_dir()
                .join("kerux-os-trash")
                .join(format!("{test}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            dir
        }

        fn info(home: &Path, name: &str) -> String {
            fs::read_to_string(home.join("info").join(format!("{name}.trashinfo"))).unwrap()
        }

        #[test]
        fn files_and_folders_go_to_the_home_trash_with_their_origin() {
            let dir = scratch("home");
            let home = dir.join("data/Trash");
            let file = dir.join("api/get items.toml");
            fs::create_dir_all(dir.join("api/users")).unwrap();
            fs::write(&file, "one").unwrap();
            fs::write(dir.join("api/users/log-in.toml"), "two").unwrap();

            trash_with(&home, &file).unwrap();
            assert!(!file.exists());
            assert_eq!(
                fs::read_to_string(home.join("files/get items.toml")).unwrap(),
                "one"
            );
            let text = info(&home, "get items.toml");
            let lines: Vec<&str> = text.lines().collect();
            assert_eq!(lines[0], "[Trash Info]");
            let path = format!("Path={}", encode(file.as_os_str().as_bytes()));
            assert_eq!(lines[1], path);
            assert!(path.ends_with("/api/get%20items.toml"), "{path}");
            let date = lines[2].strip_prefix("DeletionDate=").unwrap();
            assert_eq!(date.len(), 19, "{date}");
            assert_eq!(&date[10..11], "T");

            // A second file of that name takes the next free one.
            fs::write(&file, "three").unwrap();
            trash_with(&home, &file).unwrap();
            assert_eq!(
                fs::read_to_string(home.join("files/get items.toml.2")).unwrap(),
                "three"
            );
            assert!(info(&home, "get items.toml.2").contains("Path="));

            let folder = dir.join("api/users");
            trash_with(&home, &folder).unwrap();
            assert!(!folder.exists());
            assert_eq!(
                fs::read_to_string(home.join("files/users/log-in.toml")).unwrap(),
                "two"
            );
        }

        #[test]
        fn a_file_that_is_not_there_is_an_error_and_claims_no_name() {
            let dir = scratch("missing");
            let home = dir.join("Trash");
            assert!(trash_with(&home, &dir.join("gone.toml")).is_err());
            assert!(!home.join("info/gone.toml.trashinfo").exists());
        }

        /// `/dev/shm` is a tmpfs: another file system than the temp folder,
        /// as `/mnt/c` is in WSL.
        #[test]
        fn a_file_on_another_file_system_goes_to_its_mount_points_trash() {
            let shm = Path::new("/dev/shm");
            let home = scratch("mount").join("Trash");
            if !shm.is_dir() || device_of(shm).unwrap() == device_of(&home).unwrap() {
                return;
            }
            let dir = shm.join(format!("kerux-trash-{}", std::process::id()));
            fs::create_dir_all(&dir).unwrap();
            let file = dir.join("get.toml");
            fs::write(&file, "one").unwrap();
            trash_with(&home, &file).unwrap();
            assert!(!file.exists());
            assert!(!home.exists(), "the home trash is not used");

            // SAFETY: as in `trash_with`.
            let uid = unsafe { libc::getuid() };
            let trash = [
                shm.join(".Trash").join(uid.to_string()),
                shm.join(format!(".Trash-{uid}")),
            ]
            .into_iter()
            .find(|trash| trash.join("info").is_dir())
            .unwrap();
            let name = (1..=MAX_NAMES)
                .map(|n| numbered(OsStr::new("get.toml"), n))
                .find(|name| {
                    let mut info = name.clone();
                    info.push(".trashinfo");
                    fs::read_to_string(trash.join("info").join(info)).is_ok_and(|text| {
                        text.contains(&format!(
                            "\nPath=kerux-trash-{}/get.toml\n",
                            std::process::id()
                        ))
                    })
                })
                .unwrap();
            assert_eq!(
                fs::read_to_string(trash.join("files").join(&name)).unwrap(),
                "one"
            );
            let mut info = name.clone();
            info.push(".trashinfo");
            let _ = fs::remove_file(trash.join("files").join(name));
            let _ = fs::remove_file(trash.join("info").join(info));
            let _ = fs::remove_dir_all(dir);
        }

        #[test]
        fn paths_are_percent_encoded() {
            assert_eq!(encode("/a b/ñ%-_.~x".as_bytes()), "/a%20b/%C3%B1%25-_.~x");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Moves a file to the real OS trash: run by hand on each platform,
    /// `cargo test -p kerux-storage --features os-trash -- --ignored`.
    #[test]
    #[ignore = "puts a file in the user's trash"]
    fn a_file_goes_to_the_os_trash() {
        let dir = std::env::temp_dir().join(format!("kerux-os-trash-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("kerux-trash-test.toml");
        std::fs::write(&file, "name = \"x\"\n").unwrap();
        OsTrash.remove(&file).unwrap();
        assert!(!file.exists());
        assert!(OsTrash.remove(&file).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
