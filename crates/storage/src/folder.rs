//! Reading a collection folder ([layout](../../../docs/collection-format.md#layout)).
//!
//! Parsing is sequential: each file is independent, so a later version can
//! parse them in parallel if the measurement asks for it (Phase 1,
//! milestone 5).

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use kerux_core::model::{
    BrokenEntry, COLLECTION_FILE, Collection, CollectionFile, ENVIRONMENTS_DIR as ENVIRONMENTS,
    EntryKind, Environment, EnvironmentEntry, FOLDER_FILE, FileError, Folder, FolderFile, Item,
    Request, RequestEntry, Revision, SPEC_VERSION, Warning,
};
use kerux_core::storage::{
    Expect, FileRef, OpenError, Storage, WriteError, arrange, auth_warning, request_warnings,
};
use serde::Deserialize;
use serde::de::DeserializeOwned;

use crate::write;

/// [`Storage`] for collection folders on the local file system.
#[derive(Clone, Copy, Debug, Default)]
pub struct FolderStorage;

impl Storage for FolderStorage {
    fn open(&self, path: &Path) -> Result<Collection, OpenError> {
        let root = collection_root(path)?;
        let (file, revision) = read_collection_file(&root)?;
        let mut loader = Loader::default();
        let entries = loader
            .entries(&root, "", true)
            .map_err(|err| OpenError::Io {
                path: root.clone(),
                message: err.to_string(),
            })?;
        let items = arrange(&file.order, entries);
        let (environments, broken_environments) = loader.environments(&root.join(ENVIRONMENTS));
        loader
            .warnings
            .extend(auth_warning(COLLECTION_FILE, &file.auth));
        // `read_dir` order differs between platforms; a file's own warnings
        // stay in the order they were found.
        loader.warnings.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(Collection {
            root,
            file,
            revision,
            items,
            environments,
            broken_environments,
            warnings: loader.warnings,
        })
    }

    fn write(
        &self,
        root: &Path,
        path: &str,
        file: FileRef<'_>,
        expect: Expect,
    ) -> Result<Revision, WriteError> {
        write::write(root, path, file, expect)
    }

    fn check(&self, root: &Path, path: &str, expect: Expect) -> Result<(), WriteError> {
        write::check(root, path, expect)
    }

    fn rename(&self, root: &Path, from: &str, to: &str) -> Result<(), WriteError> {
        write::rename(root, from, to)
    }

    fn create_dir(&self, root: &Path, path: &str) -> Result<(), WriteError> {
        write::create_dir(root, path)
    }

    fn create_root(&self, root: &Path) -> Result<(), WriteError> {
        write::create_root(root)
    }
}

/// The collection folder: `path` itself, or the folder of `path` when it
/// names a `collection.toml`.
fn collection_root(path: &Path) -> Result<PathBuf, OpenError> {
    let meta = fs::metadata(path).map_err(|err| match err.kind() {
        io::ErrorKind::NotFound => OpenError::NotFound {
            path: path.to_owned(),
        },
        _ => OpenError::Io {
            path: path.to_owned(),
            message: err.to_string(),
        },
    })?;
    if meta.is_dir() {
        return Ok(path.to_owned());
    }
    match path.parent() {
        Some(parent) if path.file_name().is_some_and(|name| name == COLLECTION_FILE) => {
            // `collection.toml` alone has an empty parent.
            Ok(if parent.as_os_str().is_empty() {
                PathBuf::from(".")
            } else {
                parent.to_owned()
            })
        }
        _ => Err(OpenError::NotACollection {
            path: path.to_owned(),
        }),
    }
}

/// Only `version`, read before the rest so that a newer collection is
/// refused with a message to update instead of an unknown-key error.
#[derive(Deserialize)]
struct VersionProbe {
    version: Option<toml::Spanned<toml::Value>>,
}

fn read_collection_file(root: &Path) -> Result<(CollectionFile, Revision), OpenError> {
    let path = root.join(COLLECTION_FILE);
    let text = match read_text(&path, COLLECTION_FILE) {
        Ok((Some(text), _)) => text,
        Ok((None, _)) => {
            return Err(OpenError::NotACollection {
                path: root.to_owned(),
            });
        }
        Err((err, _)) => return Err(OpenError::Invalid(err)),
    };
    let revision = Revision::of(text.as_bytes());
    let probe: VersionProbe = parse(&text, COLLECTION_FILE).map_err(OpenError::Invalid)?;
    if let Some(version) = &probe.version
        && let Some(number) = version.get_ref().as_integer()
    {
        if number > i64::from(SPEC_VERSION) {
            return Err(OpenError::NewerVersion {
                version: number,
                supported: SPEC_VERSION,
            });
        }
        if number < 1 {
            return Err(OpenError::Invalid(FileError::at(
                COLLECTION_FILE,
                &text,
                version.span().start,
                format!("`version` starts at 1, found {number}"),
            )));
        }
    }
    let file = parse(&text, COLLECTION_FILE).map_err(OpenError::Invalid)?;
    Ok((file, revision))
}

/// What one `open` collects besides the tree.
#[derive(Default)]
struct Loader {
    warnings: Vec<Warning>,
}

impl Loader {
    /// The entries of the directory at `dir` (`prefix` is its path in the
    /// collection, `""` or `users/`), not yet in display order.
    fn entries(&mut self, dir: &Path, prefix: &str, top: bool) -> io::Result<Vec<Item>> {
        let mut items = Vec::new();
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let name = match entry.file_name().into_string() {
                Ok(name) => name,
                Err(name) => {
                    self.warnings.push(Warning::new(
                        format!("{prefix}{}", name.to_string_lossy()),
                        "ignored: the name is not valid UTF-8",
                    ));
                    continue;
                }
            };
            let Some(kind) = self.kind(&entry, &format!("{prefix}{name}")) else {
                continue;
            };
            match kind {
                Kind::Dir => {
                    if name.starts_with('.') || (top && name == ENVIRONMENTS) {
                        continue;
                    }
                    if let Some(item) = self.folder(&entry.path(), prefix, name) {
                        items.push(item);
                    }
                }
                Kind::File => {
                    let meta_file = if top { COLLECTION_FILE } else { FOLDER_FILE };
                    if name.ends_with(".toml") && name != meta_file {
                        items.push(self.request(&entry.path(), prefix, name));
                    }
                }
            }
        }
        Ok(items)
    }

    /// Whether an entry is a directory or a file. Links to files are
    /// followed; links to directories are not, so a link loop cannot hang
    /// the load.
    fn kind(&mut self, entry: &fs::DirEntry, path: &str) -> Option<Kind> {
        let file_type = entry.file_type().ok()?;
        if !file_type.is_symlink() {
            return file_type
                .is_dir()
                .then_some(Kind::Dir)
                .or(file_type.is_file().then_some(Kind::File));
        }
        let meta = fs::metadata(entry.path()).ok()?;
        if meta.is_dir() {
            if !entry.file_name().to_string_lossy().starts_with('.') {
                self.warnings.push(Warning::new(
                    path,
                    "ignored: links to directories are not followed",
                ));
            }
            return None;
        }
        meta.is_file().then_some(Kind::File)
    }

    /// The folder at `dir`, or `None` when the directory is not one: it
    /// holds no `folder.toml`, request or folder (`files/`).
    fn folder(&mut self, dir: &Path, prefix: &str, name: String) -> Option<Item> {
        let path = format!("{prefix}{name}/");
        let broken = |error, revision| {
            Some(Item::Broken(BrokenEntry {
                kind: EntryKind::Folder,
                name: name.clone(),
                error,
                revision,
            }))
        };
        let (file, revision) = match read_toml::<FolderFile>(
            &dir.join(FOLDER_FILE),
            &format!("{path}{FOLDER_FILE}"),
        ) {
            Ok(read) => read,
            Err((err, revision)) => return broken(err, revision),
        };
        let entries = match self.entries(dir, &path, false) {
            Ok(entries) => entries,
            Err(err) => {
                return broken(
                    FileError::new(&path, format!("cannot read: {err}")),
                    revision,
                );
            }
        };
        if file.is_none() && entries.is_empty() {
            return None;
        }
        let file = file.unwrap_or_default();
        self.warnings
            .extend(auth_warning(&format!("{path}{FOLDER_FILE}"), &file.auth));
        let items = arrange(&file.order, entries);
        Some(Item::Folder(Folder {
            dir_name: name,
            file,
            revision,
            items,
        }))
    }

    fn request(&mut self, file: &Path, prefix: &str, name: String) -> Item {
        let path = format!("{prefix}{name}");
        let (error, revision) = match read_toml::<Request>(file, &path) {
            Ok((Some(request), Some(revision))) => {
                self.warnings.extend(request_warnings(&path, &request));
                return Item::Request(RequestEntry {
                    file_name: name,
                    request,
                    revision,
                });
            }
            // Removed between listing the folder and reading the file.
            Ok(_) => (FileError::new(&path, "cannot read: the file is gone"), None),
            Err(read) => read,
        };
        Item::Broken(BrokenEntry {
            kind: EntryKind::Request,
            name,
            error,
            revision,
        })
    }

    /// The `.toml` files of `environments/`, by file stem: those that load
    /// and those that do not. Anything else in the directory is ignored.
    fn environments(
        &mut self,
        dir: &Path,
    ) -> (
        BTreeMap<String, EnvironmentEntry>,
        BTreeMap<String, FileError>,
    ) {
        let mut loaded = BTreeMap::new();
        let mut broken = BTreeMap::new();
        let Ok(entries) = fs::read_dir(dir) else {
            // No `environments/` (or not a directory): no environments.
            return (loaded, broken);
        };
        for entry in entries.flatten() {
            let Ok(name) = entry.file_name().into_string() else {
                self.warnings.push(Warning::new(
                    format!("{ENVIRONMENTS}/{}", entry.file_name().to_string_lossy()),
                    "ignored: the name is not valid UTF-8",
                ));
                continue;
            };
            let path = format!("{ENVIRONMENTS}/{name}");
            let Some(stem) = name.strip_suffix(".toml") else {
                continue;
            };
            if self.kind(&entry, &path) != Some(Kind::File) {
                continue;
            }
            match read_toml::<Environment>(&entry.path(), &path) {
                // A file that was read always has a revision.
                Ok((Some(file), Some(revision))) => {
                    loaded.insert(stem.to_owned(), EnvironmentEntry { file, revision });
                }
                Ok(_) => {}
                Err((err, _)) => {
                    broken.insert(stem.to_owned(), err);
                }
            }
        }
        (loaded, broken)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Dir,
    File,
}

/// What reading a file gave, and the revision of the bytes read (`None`:
/// there was no file, or it could not be read).
type Read<T> = Result<(Option<T>, Option<Revision>), (FileError, Option<Revision>)>;

/// Reads and parses the file at `file` (`path` is its path in the
/// collection); `None` if it does not exist.
fn read_toml<T: DeserializeOwned>(file: &Path, path: &str) -> Read<T> {
    match read_text(file, path)? {
        (Some(text), revision) => match parse(&text, path) {
            Ok(value) => Ok((Some(value), revision)),
            Err(err) => Err((err, revision)),
        },
        (None, revision) => Ok((None, revision)),
    }
}

/// The file's text; `None` if it does not exist.
fn read_text(file: &Path, path: &str) -> Read<String> {
    let bytes = match fs::read(file) {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok((None, None)),
        Err(err) => return Err((FileError::new(path, format!("cannot read: {err}")), None)),
    };
    let revision = Some(Revision::of(&bytes));
    match String::from_utf8(bytes) {
        Ok(text) => Ok((Some(text), revision)),
        Err(err) => {
            let valid = err.utf8_error().valid_up_to();
            let text = String::from_utf8_lossy(&err.as_bytes()[..valid]);
            Err((
                FileError::at(
                    path,
                    &text,
                    valid,
                    "not UTF-8: collection files are UTF-8 text",
                ),
                revision,
            ))
        }
    }
}

fn parse<T: DeserializeOwned>(text: &str, path: &str) -> Result<T, FileError> {
    toml::from_str(text).map_err(|err| {
        let message = err.message().trim_end();
        match err.span() {
            Some(span) => FileError::at(path, text, span.start, message),
            None => FileError::new(path, message),
        }
    })
}
