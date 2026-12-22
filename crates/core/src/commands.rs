//! Commands that change a collection: save, create, rename, move, reorder
//! and delete requests and folders (Phase 1, milestone 6), save
//! environments, set secrets (milestone 11), and create a whole collection
//! from an import (milestone 18). What an editor saves goes through the
//! commands that keep its credentials out of the files (Phase 2, milestone
//! 8), and so do variables; environments are created, duplicated and deleted
//! (milestone 9). Each one writes
//! through a [`Storage`] and keeps the in-memory [`Collection`] in step with
//! the disk, so the GUI and the CLI share one implementation of the spec's
//! rules: file names from the slug rule, `order` lists
//! ([Q12](../../../docs/open-questions.md#q12)), and no write over a file
//! that changed on disk.
//!
//! Paths are relative to the collection folder with `/` separators, as in
//! [`Collection::request`]: `users/create-user.toml` for a request,
//! `users/` (or `users`) for a folder, and `""` for the top level.
//!
//! The rules for `order`:
//! - A new or moved entry goes at `index` of its folder's display order
//!   when one is given; the folder's `order` then lists every entry.
//!   Without an index it is appended to the `order` list, or, in a folder
//!   with no list, takes its place by file name and no file is written.
//! - A reorder writes the folder's whole display order to its `order`: one
//!   changed list in one file.
//! - Rename, move and delete replace or drop the entry's name in the lists
//!   that hold it. Whenever a list is written, names with no entry are
//!   dropped from it.
//!
//! A command does its file operations in turn (the request file, then the
//! rename, then the `order` list). When one fails, the ones before it have
//! happened: the error says which file, and the GUI reloads the collection
//! (Phase 2, milestone 5).

mod create;
mod credentials;
mod variables;

use std::fmt;
use std::path::Path;

use crate::model::{
    COLLECTION_FILE, Collection, CollectionFile, ENVIRONMENTS_DIR, EntryKind, Environment,
    FOLDER_FILE, Folder, FolderFile, Item, Request, RequestEntry, Revision, SecretRef, Sensitive,
    Variable, VariableDecls, Warning, is_valid_name,
};
use crate::slug::{candidates, same_name, slug};
use crate::storage::{
    Expect, FileRef, Storage, Trash, WriteError, arrange, auth_warning, request_warnings, resolve,
};
use crate::vars::{Keychain, SecretKey};

pub use create::{Created, SecretValue};
pub use variables::{EditedVariables, VariablesFile, VariablesPlace};

/// The extension of request files.
const REQUEST_EXT: &str = ".toml";

/// How many taken names a create, rename or move tries before giving up.
const MAX_TRIES: usize = 100;

/// Runs commands against one storage and trash. Cheap to build: it holds
/// two references.
#[derive(Clone, Copy)]
pub struct Commands<'a> {
    storage: &'a dyn Storage,
    trash: &'a dyn Trash,
}

/// Why a command did not complete.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CommandError {
    /// No request or folder at `path`.
    NotFound { path: String },
    /// `path` names a request, not a folder.
    NotAFolder { path: String },
    /// The file at `path` did not load; fix it on disk first.
    Broken { path: String },
    /// Names cannot be empty or only spaces.
    EmptyName,
    /// A folder cannot move into itself or one of its folders.
    IntoItself { path: String },
    /// `key` of the collection file is written once and never changes.
    Immutable { key: &'static str },
    /// The file changed on disk since it was loaded; nothing was
    /// overwritten.
    Conflict { path: String },
    /// No free name was found for a new or renamed entry.
    Exists { path: String },
    /// The file system refused.
    Io { path: String, message: String },
    /// `name` is not a variable name.
    InvalidName { name: String },
    /// `name` is a secret in a folder's variables, which cannot have any.
    SecretInFolder { name: String },
    /// The keychain refused; nothing was written.
    Keychain { message: String },
    /// The folder for a new collection holds something.
    NotEmpty { path: String },
}

impl fmt::Display for CommandError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CommandError::NotFound { path } => write!(f, "{path}: no such request or folder"),
            CommandError::NotAFolder { path } => write!(f, "{path}: not a folder"),
            CommandError::Broken { path } => {
                write!(f, "{path}: the file does not load; fix it first")
            }
            CommandError::EmptyName => f.write_str("a name cannot be empty"),
            CommandError::IntoItself { path } => {
                write!(f, "{path}: a folder cannot move into itself")
            }
            CommandError::Immutable { key } => write!(
                f,
                "{COLLECTION_FILE}: `{key}` is written once and does not change"
            ),
            CommandError::Conflict { path } => WriteError::Conflict { path: path.clone() }.fmt(f),
            CommandError::Exists { path } => write!(f, "{path}: no free name found"),
            CommandError::Io { path, message } => write!(f, "{path}: {message}"),
            CommandError::InvalidName { name } => write!(
                f,
                "`{name}` is not a variable name: names match [A-Za-z_][A-Za-z0-9_.-]*"
            ),
            CommandError::SecretInFolder { name } => write!(
                f,
                "`{name}` cannot be a secret: secrets are declared in the collection or an \
                 environment"
            ),
            CommandError::Keychain { message } => write!(f, "keychain: {message}"),
            CommandError::NotEmpty { path } => write!(
                f,
                "{path}: not empty; a new collection needs a folder of its own"
            ),
        }
    }
}

impl std::error::Error for CommandError {}

impl From<WriteError> for CommandError {
    fn from(err: WriteError) -> Self {
        match err {
            WriteError::Conflict { path } => CommandError::Conflict { path },
            WriteError::Exists { path } => CommandError::Exists { path },
            WriteError::Io { path, message } => CommandError::Io { path, message },
        }
    }
}

impl<'a> Commands<'a> {
    pub fn new(storage: &'a dyn Storage, trash: &'a dyn Trash) -> Self {
        Commands { storage, trash }
    }

    /// Saves `request` to the file at `path`. Nothing is written when it
    /// equals the loaded request. The file name does not follow a new
    /// `name`: [`Commands::rename`] does that.
    pub fn save_request(
        &self,
        collection: &mut Collection,
        path: &str,
        request: Request,
    ) -> Result<(), CommandError> {
        let (dir, file_name) = split(path);
        let path = join(dir, file_name);
        let root = collection.root.clone();
        let entry = request_mut(collection, dir, file_name)?;
        if entry.request == request {
            return Ok(());
        }
        entry.revision = self.storage.write(
            &root,
            &path,
            FileRef::Request(&request),
            Expect::Unchanged(entry.revision),
        )?;
        entry.request = request;
        refresh_warnings(collection, &path);
        Ok(())
    }

    /// Saves the `folder.toml` of the folder at `path`, creating it if the
    /// folder has none. Its `order` puts the folder's entries in order.
    pub fn save_folder(
        &self,
        collection: &mut Collection,
        path: &str,
        file: FolderFile,
    ) -> Result<(), CommandError> {
        let dir = path.trim_end_matches('/');
        let root = collection.root.clone();
        let mut parent = parent(collection, dir)?;
        let Parent::Folder(folder) = &mut parent else {
            return Err(CommandError::NotAFolder {
                path: dir.to_owned(),
            });
        };
        if folder.file == file {
            return Ok(());
        }
        folder.file = file;
        let path = join(dir, FOLDER_FILE);
        let warning = auth_warning(&path, &folder.file.auth);
        parent.rearrange();
        self.write_meta(&root, dir, &mut parent)?;
        set_warnings(collection, &path, warning);
        Ok(())
    }

    /// Saves `collection.toml`. Its `id` and `version` cannot change.
    pub fn save_collection(
        &self,
        collection: &mut Collection,
        file: CollectionFile,
    ) -> Result<(), CommandError> {
        if file.id != collection.file.id {
            return Err(CommandError::Immutable { key: "id" });
        }
        if file.version != collection.file.version {
            return Err(CommandError::Immutable { key: "version" });
        }
        if file == collection.file {
            return Ok(());
        }
        let root = collection.root.clone();
        collection.file = file;
        let mut parent = parent(collection, "")?;
        parent.rearrange();
        self.write_meta(&root, "", &mut parent)?;
        let warning = auth_warning(COLLECTION_FILE, &collection.file.auth);
        set_warnings(collection, COLLECTION_FILE, warning);
        Ok(())
    }

    /// Saves the environment file `environments/<stem>.toml`, which must be
    /// loaded.
    pub fn save_environment(
        &self,
        collection: &mut Collection,
        stem: &str,
        file: Environment,
    ) -> Result<(), CommandError> {
        let path = environment_path(stem);
        let entry = collection
            .environments
            .get_mut(stem)
            .ok_or_else(|| CommandError::NotFound { path: path.clone() })?;
        if entry.file == file {
            return Ok(());
        }
        entry.revision = self.storage.write(
            &collection.root,
            &path,
            FileRef::Environment(&file),
            Expect::Unchanged(entry.revision),
        )?;
        entry.file = file;
        Ok(())
    }

    /// Keeps `value` as the secret `name` of `environment` (`None`: of the
    /// collection file, shared by every environment): the value goes to
    /// `keychain` and the file gets the declaration `name = { secret = true
    /// }` in place of a plain value, if it had one. A secret already
    /// declared keeps its declaration (and its `env`), and its file is not
    /// written.
    ///
    /// The keychain comes first: when it refuses, no file is written. A
    /// plain value that this replaces is gone from the file, but not from
    /// the Git history: the secret should be changed.
    pub fn set_secret(
        &self,
        collection: &mut Collection,
        environment: Option<&str>,
        name: &str,
        value: &Sensitive,
        keychain: &dyn Keychain,
    ) -> Result<(), CommandError> {
        let declared = self.declarations(collection, environment, name)?;
        let key = SecretKey {
            collection: &collection.file.id,
            environment,
            name,
        };
        keychain
            .set(&key, value)
            .map_err(|err| CommandError::Keychain {
                message: err.to_string(),
            })?;
        if matches!(declared.get(name), Some(Variable::Secret(_))) {
            return Ok(());
        }
        let mut variables = declared.clone();
        variables.insert(name, Variable::Secret(SecretRef::default()));
        match environment {
            None => {
                let file = CollectionFile {
                    variables,
                    ..collection.file.clone()
                };
                self.save_collection(collection, file)
            }
            Some(stem) => {
                let file = Environment {
                    variables,
                    ..collection.environments[stem].file.clone()
                };
                self.save_environment(collection, stem, file)
            }
        }
    }

    /// Removes the value of the secret `name` of `environment` (`None`: of
    /// the collection) from `keychain`. The declaration stays in the file,
    /// so the value can still come from an environment variable. Returns
    /// whether the keychain had a value.
    pub fn forget_secret(
        &self,
        collection: &Collection,
        environment: Option<&str>,
        name: &str,
        keychain: &dyn Keychain,
    ) -> Result<bool, CommandError> {
        self.declarations(collection, environment, name)?;
        let key = SecretKey {
            collection: &collection.file.id,
            environment,
            name,
        };
        keychain.delete(&key).map_err(|err| CommandError::Keychain {
            message: err.to_string(),
        })
    }

    /// The variables of `environment` (`None`: of the collection file),
    /// after checking that `name` is a variable name.
    fn declarations<'c>(
        &self,
        collection: &'c Collection,
        environment: Option<&str>,
        name: &str,
    ) -> Result<&'c VariableDecls, CommandError> {
        if !is_valid_name(name) {
            return Err(CommandError::InvalidName {
                name: name.to_owned(),
            });
        }
        match environment {
            None => Ok(&collection.file.variables),
            Some(stem) => collection
                .environments
                .get(stem)
                .map(|entry| &entry.file.variables)
                .ok_or_else(|| CommandError::NotFound {
                    path: environment_path(stem),
                }),
        }
    }

    /// Creates a request file in the folder at `dir` (`""`: the top level),
    /// named from `request.name` with the slug rule, and returns its path.
    /// `index`: its place in the folder (see the [module](self) rules).
    pub fn create_request(
        &self,
        collection: &mut Collection,
        dir: &str,
        request: Request,
        index: Option<usize>,
    ) -> Result<String, CommandError> {
        check_name(&request.name)?;
        let dir = dir.trim_end_matches('/');
        let root = collection.root.clone();
        let mut parent = parent(collection, dir)?;
        let base = slug(&request.name, EntryKind::Request, dir.is_empty());
        let (file_name, revision) = first_free(&base, REQUEST_EXT, parent.items(), None, |name| {
            self.storage.write(
                &root,
                &join(dir, name),
                FileRef::Request(&request),
                Expect::New,
            )
        })?;
        parent.items_mut().push(Item::Request(RequestEntry {
            file_name: file_name.clone(),
            request,
            revision,
        }));
        if parent.place(&file_name, index) {
            self.write_meta(&root, dir, &mut parent)?;
        }
        let path = join(dir, &file_name);
        refresh_warnings(collection, &path);
        Ok(path)
    }

    /// Creates a folder named `name` in the folder at `dir`: its directory
    /// (slug rule) and a `folder.toml` with the name. Returns its path,
    /// `reports/`.
    pub fn create_folder(
        &self,
        collection: &mut Collection,
        dir: &str,
        name: &str,
        index: Option<usize>,
    ) -> Result<String, CommandError> {
        check_name(name)?;
        let dir = dir.trim_end_matches('/');
        let root = collection.root.clone();
        let mut parent = parent(collection, dir)?;
        let base = slug(name, EntryKind::Folder, dir.is_empty());
        let (dir_name, ()) = first_free(&base, "", parent.items(), None, |candidate| {
            self.storage.create_dir(&root, &join(dir, candidate))
        })?;
        let path = join(dir, &dir_name);
        let file = FolderFile {
            name: Some(name.to_owned()),
            ..FolderFile::default()
        };
        let revision = self.storage.write(
            &root,
            &join(&path, FOLDER_FILE),
            FileRef::Folder(&file),
            Expect::New,
        )?;
        parent.items_mut().push(Item::Folder(Folder {
            dir_name: dir_name.clone(),
            file,
            revision: Some(revision),
            items: Vec::new(),
        }));
        if parent.place(&format!("{dir_name}/"), index) {
            self.write_meta(&root, dir, &mut parent)?;
        }
        Ok(format!("{path}/"))
    }

    /// Renames the request or folder at `path` to `name`: the name in its
    /// file, then its file or directory name (slug rule; kept when it is
    /// already the slug), then its name in the folder's `order`. Returns
    /// the new path.
    pub fn rename(
        &self,
        collection: &mut Collection,
        path: &str,
        name: &str,
    ) -> Result<String, CommandError> {
        check_name(name)?;
        let (dir, disk_name) = split(path);
        let root = collection.root.clone();
        let mut parent = parent(collection, dir)?;
        let index = position(parent.items(), dir, disk_name)?;
        let old_path = join(dir, disk_name);
        let (base, ext) = match &mut parent.items_mut()[index] {
            Item::Broken(_) => return Err(CommandError::Broken { path: old_path }),
            Item::Request(entry) => {
                if entry.request.name == name {
                    return Ok(old_path);
                }
                let mut request = entry.request.clone();
                request.name = name.to_owned();
                entry.revision = self.storage.write(
                    &root,
                    &old_path,
                    FileRef::Request(&request),
                    Expect::Unchanged(entry.revision),
                )?;
                entry.request = request;
                (slug(name, EntryKind::Request, dir.is_empty()), REQUEST_EXT)
            }
            Item::Folder(folder) => {
                if folder.file.name.as_deref() == Some(name) {
                    return Ok(format!("{old_path}/"));
                }
                let mut file = folder.file.clone();
                file.name = Some(name.to_owned());
                folder.revision = Some(
                    self.storage
                        .write(
                            &root,
                            &join(&old_path, FOLDER_FILE),
                            FileRef::Folder(&file),
                            folder.revision.into(),
                        )
                        .map_err(appeared)?,
                );
                folder.file = file;
                (slug(name, EntryKind::Folder, dir.is_empty()), "")
            }
        };
        let (new_name, ()) = first_free(&base, ext, parent.items(), Some(index), |candidate| {
            if candidate == disk_name {
                Ok(())
            } else {
                self.storage.rename(&root, &old_path, &join(dir, candidate))
            }
        })?;
        let kind = parent.items()[index].kind();
        let new_path = join(dir, &new_name);
        if new_name != disk_name {
            let item = &mut parent.items_mut()[index];
            set_disk_name(item, &new_name);
            repath(item, &old_path, &new_path);
            let listed = replace_in_order(
                parent.order_mut(),
                &order_name(disk_name, kind),
                &order_name(&new_name, kind),
            );
            parent.rearrange();
            if listed {
                self.write_meta(&root, dir, &mut parent)?;
            }
            move_warnings(collection, &old_path, &new_path);
        }
        Ok(match kind {
            EntryKind::Request => new_path,
            EntryKind::Folder => format!("{new_path}/"),
        })
    }

    /// Moves the request or folder at `path` into the folder at `dir`
    /// (`""`: the top level), keeping its file or directory name unless a
    /// sibling there has it (then `-2`, `-3`, …). Returns the new path.
    /// Moving within its own folder is [`Commands::reorder`].
    pub fn move_to(
        &self,
        collection: &mut Collection,
        path: &str,
        dir: &str,
        index: Option<usize>,
    ) -> Result<String, CommandError> {
        let (from_dir, disk_name) = split(path);
        let dir = dir.trim_end_matches('/');
        let old_path = join(from_dir, disk_name);
        let kind = {
            let parent = parent(collection, from_dir)?;
            parent.items()[position(parent.items(), from_dir, disk_name)?].kind()
        };
        let shown = |path: &str| match kind {
            EntryKind::Request => path.to_owned(),
            EntryKind::Folder => format!("{path}/"),
        };
        if dir == from_dir {
            if let Some(index) = index {
                self.reorder(collection, path, index)?;
            }
            return Ok(shown(&old_path));
        }
        if kind == EntryKind::Folder
            && (dir == old_path || dir.starts_with(&format!("{old_path}/")))
        {
            return Err(CommandError::IntoItself {
                path: format!("{old_path}/"),
            });
        }
        let root = collection.root.clone();
        let (base, ext) = match kind {
            EntryKind::Request => (
                disk_name.strip_suffix(REQUEST_EXT).unwrap_or(disk_name),
                REQUEST_EXT,
            ),
            EntryKind::Folder => (disk_name, ""),
        };
        let (new_name, ()) = {
            let target = parent(collection, dir)?;
            first_free(base, ext, target.items(), None, |candidate| {
                self.storage.rename(&root, &old_path, &join(dir, candidate))
            })?
        };
        let new_path = join(dir, &new_name);

        let mut source = parent(collection, from_dir)?;
        let index_in_source = position(source.items(), from_dir, disk_name)?;
        let mut item = source.items_mut().remove(index_in_source);
        if remove_from_order(source.order_mut(), &item.order_name()) {
            self.write_meta(&root, from_dir, &mut source)?;
        }
        set_disk_name(&mut item, &new_name);
        repath(&mut item, &old_path, &new_path);
        let mut target = parent(collection, dir)?;
        target.items_mut().push(item);
        if target.place(&order_name(&new_name, kind), index) {
            self.write_meta(&root, dir, &mut target)?;
        }
        move_warnings(collection, &old_path, &new_path);
        Ok(shown(&new_path))
    }

    /// Moves the request or folder at `path` to `index` of its folder's
    /// display order (the last place if `index` is past it), and writes
    /// that order to the folder's `order` list. Nothing is written when it
    /// is already there.
    pub fn reorder(
        &self,
        collection: &mut Collection,
        path: &str,
        index: usize,
    ) -> Result<(), CommandError> {
        let (dir, disk_name) = split(path);
        let root = collection.root.clone();
        let mut parent = parent(collection, dir)?;
        let from = position(parent.items(), dir, disk_name)?;
        let mut names: Vec<String> = parent.items().iter().map(Item::order_name).collect();
        let to = index.min(names.len() - 1);
        if from == to {
            return Ok(());
        }
        let name = names.remove(from);
        names.insert(to, name);
        *parent.order_mut() = names;
        parent.rearrange();
        self.write_meta(&root, dir, &mut parent)
    }

    /// Deletes the request or folder at `path` through the [`Trash`], then
    /// drops it from its folder's `order`. Every file of it that was loaded
    /// is checked first: if one changed on disk, nothing is deleted.
    pub fn delete(&self, collection: &mut Collection, path: &str) -> Result<(), CommandError> {
        let (dir, disk_name) = split(path);
        let old_path = join(dir, disk_name);
        let root = collection.root.clone();
        let mut parent = parent(collection, dir)?;
        let index = position(parent.items(), dir, disk_name)?;
        let mut checks = Vec::new();
        loaded_files(&parent.items()[index], &old_path, &mut checks);
        for (path, expect) in &checks {
            self.storage.check(&root, path, *expect)?;
        }
        self.trash
            .remove(&resolve(&root, &old_path))
            .map_err(|err| CommandError::Io {
                path: old_path.clone(),
                message: err.to_string(),
            })?;
        let item = parent.items_mut().remove(index);
        if remove_from_order(parent.order_mut(), &item.order_name()) {
            self.write_meta(&root, dir, &mut parent)?;
        }
        collection
            .warnings
            .retain(|warning| !is_under(&warning.path, &old_path));
        Ok(())
    }

    /// Writes the file that holds the `order` of `parent` (the folder at
    /// `dir`): `collection.toml` or its `folder.toml`. Names with no entry
    /// are dropped from the list first. A folder with no `folder.toml` and
    /// nothing to put in one gets none.
    fn write_meta(
        &self,
        root: &Path,
        dir: &str,
        parent: &mut Parent<'_>,
    ) -> Result<(), CommandError> {
        match parent {
            Parent::Top {
                file,
                revision,
                items,
            } => {
                tidy(&mut file.order, items);
                **revision = self.storage.write(
                    root,
                    COLLECTION_FILE,
                    FileRef::Collection(file),
                    Expect::Unchanged(**revision),
                )?;
            }
            Parent::Folder(folder) => {
                tidy(&mut folder.file.order, &folder.items);
                if folder.revision.is_none() && folder.file == FolderFile::default() {
                    return Ok(());
                }
                folder.revision = Some(
                    self.storage
                        .write(
                            root,
                            &join(dir, FOLDER_FILE),
                            FileRef::Folder(&folder.file),
                            folder.revision.into(),
                        )
                        .map_err(appeared)?,
                );
            }
        }
        Ok(())
    }
}

/// A `folder.toml` that was not there when the collection loaded but is
/// now: someone created it, which is a conflict, not a taken name.
fn appeared(err: WriteError) -> WriteError {
    match err {
        WriteError::Exists { path } => WriteError::Conflict { path },
        err => err,
    }
}

/// The entries of the top level or of a folder, with the file that holds
/// their `order`.
enum Parent<'c> {
    Top {
        file: &'c mut CollectionFile,
        revision: &'c mut Revision,
        items: &'c mut Vec<Item>,
    },
    Folder(&'c mut Folder),
}

impl Parent<'_> {
    fn items(&self) -> &[Item] {
        match self {
            Parent::Top { items, .. } => items,
            Parent::Folder(folder) => &folder.items,
        }
    }

    fn items_mut(&mut self) -> &mut Vec<Item> {
        match self {
            Parent::Top { items, .. } => items,
            Parent::Folder(folder) => &mut folder.items,
        }
    }

    fn order_mut(&mut self) -> &mut Vec<String> {
        match self {
            Parent::Top { file, .. } => &mut file.order,
            Parent::Folder(folder) => &mut folder.file.order,
        }
    }

    /// Puts the entries back in display order after a change to them or to
    /// `order`.
    fn rearrange(&mut self) {
        let order = self.order_mut().clone();
        let items = std::mem::take(self.items_mut());
        *self.items_mut() = arrange(&order, items);
    }

    /// Places the entry `name` (an order name: `a.toml`, `users/`), already
    /// among the items, by the [module](self) rules. Returns whether
    /// `order` changed, so that its file must be written.
    fn place(&mut self, name: &str, index: Option<usize>) -> bool {
        let changed = match index {
            None => {
                let order = self.order_mut();
                if order.is_empty() {
                    false
                } else {
                    order.push(name.to_owned());
                    true
                }
            }
            Some(index) => {
                let mut names: Vec<String> = self
                    .items()
                    .iter()
                    .map(Item::order_name)
                    .filter(|n| n != name)
                    .collect();
                names.insert(index.min(names.len()), name.to_owned());
                let order = self.order_mut();
                let changed = *order != names;
                *order = names;
                changed
            }
        };
        self.rearrange();
        changed
    }
}

/// The folder at `dir` (no trailing `/`; `""`: the top level).
fn parent<'c>(collection: &'c mut Collection, dir: &str) -> Result<Parent<'c>, CommandError> {
    if dir.is_empty() {
        return Ok(Parent::Top {
            file: &mut collection.file,
            revision: &mut collection.revision,
            items: &mut collection.items,
        });
    }
    let mut items = &mut collection.items;
    let mut segments = dir.split('/').peekable();
    let mut walked = String::new();
    while let Some(segment) = segments.next() {
        if !walked.is_empty() {
            walked.push('/');
        }
        walked.push_str(segment);
        let Some(index) = items
            .iter()
            .position(|item| item.disk_name() == segment && item.kind() == EntryKind::Folder)
        else {
            let is_request = items.iter().any(|item| item.disk_name() == segment);
            return Err(if is_request {
                CommandError::NotAFolder { path: walked }
            } else {
                CommandError::NotFound {
                    path: format!("{walked}/"),
                }
            });
        };
        let folder = match &mut items[index] {
            Item::Folder(folder) => folder,
            _ => {
                return Err(CommandError::Broken {
                    path: format!("{walked}/{FOLDER_FILE}"),
                });
            }
        };
        if segments.peek().is_none() {
            return Ok(Parent::Folder(folder));
        }
        items = &mut folder.items;
    }
    unreachable!("`dir` is not empty, so it has a segment")
}

/// The request file `file_name` in the folder at `dir`.
fn request_mut<'c>(
    collection: &'c mut Collection,
    dir: &str,
    file_name: &str,
) -> Result<&'c mut RequestEntry, CommandError> {
    let items = match parent(collection, dir)? {
        Parent::Top { items, .. } => items,
        Parent::Folder(folder) => &mut folder.items,
    };
    let index = position(items, dir, file_name)?;
    match &mut items[index] {
        Item::Request(entry) => Ok(entry),
        Item::Broken(_) => Err(CommandError::Broken {
            path: join(dir, file_name),
        }),
        Item::Folder(_) => Err(CommandError::NotFound {
            path: join(dir, file_name),
        }),
    }
}

/// The index of the entry named `disk_name` among `items`.
fn position(items: &[Item], dir: &str, disk_name: &str) -> Result<usize, CommandError> {
    items
        .iter()
        .position(|item| item.disk_name() == disk_name)
        .ok_or_else(|| CommandError::NotFound {
            path: join(dir, disk_name),
        })
}

/// Tries the names for slug `base` in turn, skipping those a sibling has
/// (`items`, except the one at `own`), until `attempt` does not answer
/// [`WriteError::Exists`]. Returns the name and what `attempt` returned.
fn first_free<T>(
    base: &str,
    ext: &str,
    items: &[Item],
    own: Option<usize>,
    mut attempt: impl FnMut(&str) -> Result<T, WriteError>,
) -> Result<(String, T), CommandError> {
    let taken = |name: &str| {
        items
            .iter()
            .enumerate()
            .any(|(i, item)| Some(i) != own && same_name(item.disk_name(), name))
    };
    for name in candidates(base, ext)
        .filter(|name| !taken(name))
        .take(MAX_TRIES)
    {
        match attempt(&name) {
            Ok(value) => return Ok((name, value)),
            Err(WriteError::Exists { .. }) => {}
            Err(err) => return Err(err.into()),
        }
    }
    Err(CommandError::Exists {
        path: format!("{base}{ext}"),
    })
}

fn check_name(name: &str) -> Result<(), CommandError> {
    if name.trim().is_empty() {
        Err(CommandError::EmptyName)
    } else {
        Ok(())
    }
}

/// `users/create-user.toml` → (`users`, `create-user.toml`); `users/` →
/// (`""`, `users`).
fn split(path: &str) -> (&str, &str) {
    let path = path.trim_end_matches('/');
    match path.rfind('/') {
        Some(i) => (&path[..i], &path[i + 1..]),
        None => ("", path),
    }
}

fn join(dir: &str, name: &str) -> String {
    if dir.is_empty() {
        name.to_owned()
    } else {
        format!("{dir}/{name}")
    }
}

fn order_name(disk_name: &str, kind: EntryKind) -> String {
    match kind {
        EntryKind::Request => disk_name.to_owned(),
        EntryKind::Folder => format!("{disk_name}/"),
    }
}

/// Whether `path` is `dir` or inside it.
fn is_under(path: &str, dir: &str) -> bool {
    path.strip_prefix(dir)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

fn set_disk_name(item: &mut Item, name: &str) {
    match item {
        Item::Request(entry) => entry.file_name = name.to_owned(),
        Item::Folder(folder) => folder.dir_name = name.to_owned(),
        Item::Broken(entry) => entry.name = name.to_owned(),
    }
}

/// Points the errors of broken entries in `item` at its new path.
fn repath(item: &mut Item, old: &str, new: &str) {
    match item {
        Item::Request(_) => {}
        Item::Folder(folder) => {
            for item in &mut folder.items {
                repath(item, old, new);
            }
        }
        Item::Broken(entry) => {
            if is_under(&entry.error.path, old) {
                entry.error.path = format!("{new}{}", &entry.error.path[old.len()..]);
            }
        }
    }
}

/// Replaces `old` by `new` in `order`; whether it was there.
fn replace_in_order(order: &mut [String], old: &str, new: &str) -> bool {
    let mut found = false;
    for name in order.iter_mut().filter(|name| *name == old) {
        *name = new.to_owned();
        found = true;
    }
    found
}

/// Drops `name` from `order`; whether it was there.
fn remove_from_order(order: &mut Vec<String>, name: &str) -> bool {
    let before = order.len();
    order.retain(|n| n != name);
    order.len() != before
}

/// Drops the names in `order` that name no entry, and repeated names
/// ([Q12](../../../docs/open-questions.md#q12)).
fn tidy(order: &mut Vec<String>, items: &[Item]) {
    let names: Vec<String> = items.iter().map(Item::order_name).collect();
    let mut seen = Vec::with_capacity(order.len());
    order.retain(|name| {
        let keep = names.contains(name) && !seen.contains(name);
        if keep {
            seen.push(name.clone());
        }
        keep
    });
}

/// The files of `item` (at `path`) that were loaded, with what each must
/// still be on disk.
fn loaded_files(item: &Item, path: &str, out: &mut Vec<(String, Expect)>) {
    match item {
        Item::Request(entry) => out.push((path.to_owned(), Expect::Unchanged(entry.revision))),
        Item::Broken(entry) => {
            if let Some(revision) = entry.revision {
                let file = match entry.kind {
                    EntryKind::Request => path.to_owned(),
                    EntryKind::Folder => join(path, FOLDER_FILE),
                };
                out.push((file, Expect::Unchanged(revision)));
            }
        }
        Item::Folder(folder) => {
            out.push((join(path, FOLDER_FILE), folder.revision.into()));
            for item in &folder.items {
                loaded_files(item, &join(path, item.disk_name()), out);
            }
        }
    }
}

/// `environments/<stem>.toml`.
fn environment_path(stem: &str) -> String {
    format!("{ENVIRONMENTS_DIR}/{stem}.toml")
}

/// Recomputes the warnings of the request at `path` after it was written.
fn refresh_warnings(collection: &mut Collection, path: &str) {
    if let Some(request) = collection.request(path) {
        let warnings = request_warnings(path, request);
        set_warnings(collection, path, warnings);
    }
}

/// Replaces the warnings of the file at `path`.
fn set_warnings(
    collection: &mut Collection,
    path: &str,
    warnings: impl IntoIterator<Item = Warning>,
) {
    collection.warnings.retain(|warning| warning.path != path);
    collection.warnings.extend(warnings);
    collection.warnings.sort_by(|a, b| a.path.cmp(&b.path));
}

/// Points the warnings about `old` and the files in it at `new`.
fn move_warnings(collection: &mut Collection, old: &str, new: &str) {
    for warning in &mut collection.warnings {
        if is_under(&warning.path, old) {
            warning.path = format!("{new}{}", &warning.path[old.len()..]);
        }
    }
    collection.warnings.sort_by(|a, b| a.path.cmp(&b.path));
}

#[cfg(test)]
mod tests;
