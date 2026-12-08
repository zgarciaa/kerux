//! Creating a whole collection.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::Path;

use super::{CommandError, Commands, REQUEST_EXT, check_name, join};
use crate::model::{
    COLLECTION_FILE, Collection, CollectionFile, CollectionId, EntryKind, FOLDER_FILE, Folder,
    FolderFile, Item, RequestEntry, SPEC_VERSION, Warning,
};
use crate::new_collection::{NewCollection, NewFolder, NewItem, PossibleSecrets};
use crate::slug::{candidates, slug};
use crate::storage::{Expect, FileRef, WriteError, auth_warning, request_warnings};
use crate::vars::Keychain;

/// A collection that was just created.
#[derive(Clone, Debug, PartialEq)]
pub struct Created {
    pub collection: Collection,
    /// The secrets that its credentials became, by name.
    pub secrets: BTreeMap<String, SecretValue>,
    /// Where `{{name}}` took the place of a secret's value but is only text,
    /// mostly descriptions and scripts: the place and the name.
    pub as_text: Vec<String>,
    /// Variables that the collection uses and does not define.
    pub undefined: BTreeSet<String>,
}

/// Where the value of a new secret is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SecretValue {
    /// In the keychain.
    Kept,
    /// There was none to keep.
    Missing,
    /// Nowhere, although there was one: no keychain was given, or it
    /// refused (its message).
    NotKept(Option<String>),
}

impl Commands<'_> {
    /// Writes `new` in the folder `root`, which must be empty or not exist.
    /// Its credentials go to `keychain`, never to a file. A keychain that
    /// refuses one does not stop the rest.
    ///
    /// `collection.toml` is written last: what a failure leaves behind is
    /// not a collection.
    pub fn create_collection(
        &self,
        root: &Path,
        id: CollectionId,
        mut new: NewCollection,
        possible: PossibleSecrets,
        keychain: Option<&dyn Keychain>,
    ) -> Result<Created, CommandError> {
        check_name(&new.name)?;
        check_names(&new.items)?;
        self.storage.create_root(root).map_err(|err| match err {
            WriteError::Exists { path } => CommandError::NotEmpty { path },
            err => err.into(),
        })?;
        let moved = new.move_secrets(possible);
        let undefined = new.undefined();
        let mut warnings = Vec::new();
        let items = self.create_items(root, "", new.items, &mut warnings)?;
        warnings.extend(auth_warning(COLLECTION_FILE, &new.auth));
        warnings.sort_by(|a, b| a.path.cmp(&b.path));
        let file = CollectionFile {
            version: SPEC_VERSION,
            id,
            name: new.name,
            description: new.description,
            order: items.iter().map(Item::order_name).collect(),
            variables: new.variables,
            auth: new.auth,
            scripts: new.scripts,
        };
        let revision = self.storage.write(
            root,
            COLLECTION_FILE,
            FileRef::Collection(&file),
            Expect::New,
        )?;
        let mut collection = Collection {
            root: root.to_owned(),
            file,
            revision,
            items,
            environments: BTreeMap::new(),
            broken_environments: BTreeMap::new(),
            warnings,
        };

        let mut secrets = BTreeMap::new();
        for (name, value) in moved.values {
            let state = match (value, keychain) {
                (None, _) => SecretValue::Missing,
                (Some(_), None) => SecretValue::NotKept(None),
                (Some(value), Some(keychain)) => {
                    match self.set_secret(&mut collection, None, &name, &value, keychain) {
                        Ok(()) => SecretValue::Kept,
                        Err(err) => SecretValue::NotKept(Some(err.to_string())),
                    }
                }
            };
            secrets.insert(name, state);
        }
        Ok(Created {
            collection,
            secrets,
            as_text: moved.as_text,
            undefined,
        })
    }

    /// Writes the entries of the new folder at `dir`.
    fn create_items(
        &self,
        root: &Path,
        dir: &str,
        new: Vec<NewItem>,
        warnings: &mut Vec<Warning>,
    ) -> Result<Vec<Item>, CommandError> {
        let mut taken = HashSet::new();
        let mut free_name = |name: &str, kind, ext| {
            let base = slug(name, kind, dir.is_empty());
            candidates(&base, ext)
                .find(|name| taken.insert(name.to_lowercase()))
                .expect("there is always a next number")
        };
        let mut items = Vec::with_capacity(new.len());
        for item in new {
            items.push(match item {
                NewItem::Request(request) => {
                    let file_name = free_name(&request.name, EntryKind::Request, REQUEST_EXT);
                    let path = join(dir, &file_name);
                    let file = FileRef::Request(&request);
                    let revision = self.storage.write(root, &path, file, Expect::New)?;
                    warnings.extend(request_warnings(&path, &request));
                    Item::Request(RequestEntry {
                        file_name,
                        request,
                        revision,
                    })
                }
                NewItem::Folder(NewFolder { file, items }) => {
                    let name = file.name.as_deref().unwrap_or_default();
                    let dir_name = free_name(name, EntryKind::Folder, "");
                    let path = join(dir, &dir_name);
                    self.storage.create_dir(root, &path)?;
                    let items = self.create_items(root, &path, items, warnings)?;
                    let file = FolderFile {
                        order: items.iter().map(Item::order_name).collect(),
                        ..file
                    };
                    let revision = self.storage.write(
                        root,
                        &join(&path, FOLDER_FILE),
                        FileRef::Folder(&file),
                        Expect::New,
                    )?;
                    warnings.extend(auth_warning(&join(&path, FOLDER_FILE), &file.auth));
                    Item::Folder(Folder {
                        dir_name,
                        file,
                        revision: Some(revision),
                        items,
                    })
                }
            });
        }
        Ok(items)
    }
}

/// Every request and folder has a name.
fn check_names(items: &[NewItem]) -> Result<(), CommandError> {
    items.iter().try_for_each(|item| match item {
        NewItem::Request(request) => check_name(&request.name),
        NewItem::Folder(folder) => {
            check_name(folder.file.name.as_deref().unwrap_or_default())?;
            check_names(&folder.items)
        }
    })
}
