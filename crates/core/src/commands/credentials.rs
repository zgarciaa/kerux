//! Saving what was typed in an editor: a credential typed as text in an auth
//! goes to the keychain, and the file gets the `{{name}}` of a secret of the
//! collection ([Q36](../../../../docs/open-questions.md#q36)).

use std::collections::HashSet;

use super::{CommandError, Commands, Parent, check_name, join, parent, request_mut, split};
use crate::model::{Auth, COLLECTION_FILE, Collection, CollectionFile, FolderFile, Request};
use crate::new_collection::{move_credential, names_in_use};
use crate::storage::Expect;
use crate::vars::{Keychain, SecretKey, env_var_name};

impl Commands<'_> {
    /// [`Commands::save_request`] for a request that was edited: when its
    /// auth changed, a credential typed in it is kept as a new secret of the
    /// collection. An auth that did not change is left as its file has it,
    /// a credential written there by hand included.
    ///
    /// The files are checked before the keychain is written, so a conflict
    /// leaves no secret behind.
    pub fn save_edited_request(
        &self,
        collection: &mut Collection,
        path: &str,
        mut request: Request,
        keychain: &dyn Keychain,
    ) -> Result<(), CommandError> {
        let (dir, file_name) = split(path);
        let entry = request_mut(collection, dir, file_name)?;
        if entry.request.auth != request.auth && has_typed_credential(&request.auth) {
            let expect = Expect::Unchanged(entry.revision);
            self.storage
                .check(&collection.root, &join(dir, file_name), expect)?;
            request.auth = self.keep_credential(collection, request.auth, keychain)?;
        }
        self.save_request(collection, path, request)
    }

    /// [`Commands::create_request`] at the end of `dir` for a request typed
    /// in an unsaved tab: a credential in its auth is kept as a new secret.
    pub fn create_edited_request(
        &self,
        collection: &mut Collection,
        dir: &str,
        mut request: Request,
        keychain: &dyn Keychain,
    ) -> Result<String, CommandError> {
        check_name(&request.name)?;
        parent(collection, dir.trim_end_matches('/'))?;
        request.auth = self.keep_credential(collection, request.auth, keychain)?;
        self.create_request(collection, dir, request, None)
    }

    /// Sets the auth of the folder at `dir`, or of the collection (`""`),
    /// for which [`Auth::Inherit`] is [`Auth::None`]. A credential typed in
    /// it is kept as a new secret. `was` is the auth the editor started
    /// from: if the file has another one by now, it is a conflict.
    pub fn save_auth(
        &self,
        collection: &mut Collection,
        dir: &str,
        was: &Auth,
        auth: Auth,
        keychain: &dyn Keychain,
    ) -> Result<(), CommandError> {
        let dir = dir.trim_end_matches('/');
        let root = collection.root.clone();
        let (now, path, expect) = match parent(collection, dir)? {
            Parent::Top { file, revision, .. } => (
                file.auth.clone(),
                COLLECTION_FILE.to_owned(),
                Expect::Unchanged(*revision),
            ),
            Parent::Folder(folder) => (
                folder.file.auth.clone(),
                join(dir, super::FOLDER_FILE),
                folder.revision.into(),
            ),
        };
        if now != *was {
            return Err(CommandError::Conflict { path });
        }
        let auth = match auth {
            Auth::Inherit if dir.is_empty() => Auth::None,
            auth => auth,
        };
        if auth == now {
            return Ok(());
        }
        if has_typed_credential(&auth) {
            self.storage
                .check(&root, &path, expect)
                .map_err(super::appeared)?;
        }
        let auth = self.keep_credential(collection, auth, keychain)?;
        match parent(collection, dir)? {
            Parent::Top { file, .. } => {
                let file = CollectionFile {
                    auth,
                    ..file.clone()
                };
                self.save_collection(collection, file)
            }
            Parent::Folder(folder) => {
                let file = FolderFile {
                    auth,
                    ..folder.file.clone()
                };
                self.save_folder(collection, dir, file)
            }
        }
    }

    /// `auth` with the credential typed in it kept as a secret of the
    /// collection, under a name that nothing uses: neither the collection
    /// nor the keychain, which may have the value of a secret declared in
    /// another branch of the same repo.
    fn keep_credential(
        &self,
        collection: &mut Collection,
        auth: Auth,
        keychain: &dyn Keychain,
    ) -> Result<Auth, CommandError> {
        if !has_typed_credential(&auth) {
            return Ok(auth);
        }
        self.storage.check(
            &collection.root,
            COLLECTION_FILE,
            Expect::Unchanged(collection.revision),
        )?;
        let mut taken = names_in_use(collection);
        let (moved, values) = 'names: loop {
            let mut moved = auth.clone();
            let values = move_credential(&mut moved, &taken);
            for (name, value) in &values {
                let key = SecretKey {
                    collection: &collection.file.id,
                    environment: None,
                    name,
                };
                let kept = keychain.get(&key).map_err(|err| CommandError::Keychain {
                    message: err.to_string(),
                })?;
                if kept.is_some_and(|kept| kept != *value) {
                    taken.insert(env_var_name(name));
                    continue 'names;
                }
            }
            break (moved, values);
        };
        for (name, value) in &values {
            self.set_secret(collection, None, name, value, keychain)?;
        }
        Ok(moved)
    }
}

/// Whether `auth` has text that [`Commands::save_auth`] and the others would
/// keep as a secret.
fn has_typed_credential(auth: &Auth) -> bool {
    !move_credential(&mut auth.clone(), &HashSet::new()).is_empty()
}
