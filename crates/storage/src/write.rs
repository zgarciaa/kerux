//! Writing a collection folder: the write side of [`Storage`] for
//! [`crate::FolderStorage`], and [`Permanent`], the trash of tests and the
//! CLI.
//!
//! Conflicts are found by comparing the file on disk with the revision it
//! was loaded at, right before writing. Between that check and the rename
//! another program could still write the file; closing that window needs
//! file locks that editors do not take, so it stays open (a save takes a
//! millisecond, an edit by hand much longer).

use std::fs;
use std::io;
use std::path::Path;

use kerux_core::model::{CollectionFile, Environment, FolderFile, Request, Revision};
use kerux_core::slug::same_name;
use kerux_core::storage::{Expect, FileRef, Trash, WriteError, resolve};
use serde::de::DeserializeOwned;

use crate::{atomic, edit, render};

pub(crate) fn write(
    root: &Path,
    path: &str,
    file: FileRef<'_>,
    expect: Expect,
) -> Result<Revision, WriteError> {
    let target = resolve(root, path);
    let current = read(&target, path)?;
    check_expect(path, current.as_deref(), expect)?;
    let new = render::render(file);
    let text = match current {
        None => new,
        Some(bytes) => {
            let existing = String::from_utf8(bytes).map_err(|_| io_error(path, "not UTF-8"))?;
            let old = canonical(file, &existing)
                .map_err(|message| io_error(path, &format!("does not load: {message}")))?;
            if old == new {
                return Ok(Revision::of(existing.as_bytes()));
            }
            let edited = edit::edit(&existing, &old, &new, render::key_order(file))
                .map_err(|err| io_error(path, &format!("does not parse: {err}")))?;
            // The edit must read back as the model being saved. If a case
            // of the merge got it wrong, the data wins over the layout:
            // write the canonical text (and fail loudly in tests).
            if canonical(file, &edited).as_deref() == Ok(new.as_str()) {
                edited
            } else {
                debug_assert!(
                    false,
                    "{path}: the edited file does not read back:
{edited}"
                );
                new
            }
        }
    };
    atomic::write(&target, text.as_bytes()).map_err(|err| io_err(path, &err))?;
    Ok(Revision::of(text.as_bytes()))
}

pub(crate) fn check(root: &Path, path: &str, expect: Expect) -> Result<(), WriteError> {
    let current = read(&resolve(root, path), path)?;
    match (expect, current) {
        (Expect::New, Some(_)) => Err(WriteError::Conflict {
            path: path.to_owned(),
        }),
        (expect, current) => check_expect(path, current.as_deref(), expect),
    }
}

pub(crate) fn rename(root: &Path, from: &str, to: &str) -> Result<(), WriteError> {
    let target = resolve(root, to);
    // `fs::rename` replaces a file, and on Unix an empty directory: refuse
    // first. A change of case names the same entry on macOS and Windows.
    if !same_name(from, to) && fs::symlink_metadata(&target).is_ok() {
        return Err(WriteError::Exists {
            path: to.to_owned(),
        });
    }
    atomic::rename(&resolve(root, from), &target).map_err(|err| match err.kind() {
        io::ErrorKind::NotFound => WriteError::Conflict {
            path: from.to_owned(),
        },
        io::ErrorKind::AlreadyExists | io::ErrorKind::DirectoryNotEmpty => WriteError::Exists {
            path: to.to_owned(),
        },
        _ => io_err(from, &err),
    })
}

pub(crate) fn create_dir(root: &Path, path: &str) -> Result<(), WriteError> {
    fs::create_dir(resolve(root, path)).map_err(|err| match err.kind() {
        io::ErrorKind::AlreadyExists => WriteError::Exists {
            path: path.to_owned(),
        },
        _ => io_err(path, &err),
    })
}

pub(crate) fn create_root(root: &Path) -> Result<(), WriteError> {
    let path = root.display().to_string();
    fs::create_dir_all(root).map_err(|err| io_err(&path, &err))?;
    for entry in fs::read_dir(root).map_err(|err| io_err(&path, &err))? {
        let name = entry.map_err(|err| io_err(&path, &err))?.file_name();
        if !name.to_string_lossy().starts_with('.') {
            return Err(WriteError::Exists { path });
        }
    }
    Ok(())
}

/// [`Trash`] that deletes for good: the core commands' delete in tests and
/// the CLI ([Q21](../../../docs/open-questions.md#q21)).
#[derive(Clone, Copy, Debug, Default)]
pub struct Permanent;

impl Trash for Permanent {
    fn remove(&self, path: &Path) -> io::Result<()> {
        // A link is removed, not followed.
        if fs::symlink_metadata(path)?.is_dir() {
            fs::remove_dir_all(path)
        } else {
            fs::remove_file(path)
        }
    }
}

/// The file's bytes; `None` if it does not exist.
fn read(file: &Path, path: &str) -> Result<Option<Vec<u8>>, WriteError> {
    match fs::read(file) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(io_err(path, &err)),
    }
}

fn check_expect(path: &str, current: Option<&[u8]>, expect: Expect) -> Result<(), WriteError> {
    let ok = match (expect, current) {
        (Expect::New, None) => true,
        (Expect::New, Some(_)) => {
            return Err(WriteError::Exists {
                path: path.to_owned(),
            });
        }
        (Expect::Unchanged(_), None) => false,
        (Expect::Unchanged(revision), Some(bytes)) => Revision::of(bytes) == revision,
    };
    if ok {
        Ok(())
    } else {
        Err(WriteError::Conflict {
            path: path.to_owned(),
        })
    }
}

/// The canonical text of the file on disk, read as the same kind as
/// `file`: the `old` side of the merge.
fn canonical(file: FileRef<'_>, text: &str) -> Result<String, String> {
    fn parse<T: DeserializeOwned>(text: &str) -> Result<T, String> {
        toml::from_str(text).map_err(|err| err.message().trim_end().to_owned())
    }
    Ok(match file {
        FileRef::Collection(_) => {
            render::render(FileRef::Collection(&parse::<CollectionFile>(text)?))
        }
        FileRef::Folder(_) => render::render(FileRef::Folder(&parse::<FolderFile>(text)?)),
        FileRef::Request(_) => render::render(FileRef::Request(&parse::<Request>(text)?)),
        FileRef::Environment(_) => {
            render::render(FileRef::Environment(&parse::<Environment>(text)?))
        }
    })
}

fn io_err(path: &str, err: &io::Error) -> WriteError {
    io_error(path, &err.to_string())
}

fn io_error(path: &str, message: &str) -> WriteError {
    WriteError::Io {
        path: path.to_owned(),
        message: message.to_owned(),
    }
}
