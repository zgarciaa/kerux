//! Saving the variables of an environment, a folder or the collection as
//! they were edited in a table, and creating, duplicating and deleting
//! environments. What each does to the files and the keychain is
//! [Q37](../../../../docs/open-questions.md#q37).

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use super::{
    CommandError, Commands, MAX_TRIES, Parent, REQUEST_EXT, appeared, check_name, environment_path,
    join, parent,
};
use crate::model::{
    COLLECTION_FILE, Collection, CollectionFile, ENVIRONMENTS_DIR, Environment, EnvironmentEntry,
    FOLDER_FILE, FolderFile, Item, Sensitive, Variable, VariableDecls, Variables, is_valid_name,
};
use crate::slug::{candidates, environment_slug, same_name};
use crate::storage::{Expect, FileRef, WriteError, resolve};
use crate::vars::{Keychain, SecretKey};

/// The files with a `[variables]` table that is edited on its own.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum VariablesPlace {
    /// By file stem.
    Environment(String),
    Collection,
    /// The folder's path, `users/admin`. It has no secrets.
    Folder(String),
}

/// The name and the variables a file has.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct VariablesFile {
    pub name: String,
    pub variables: VariableDecls,
}

/// What a table of variables became.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct EditedVariables {
    /// The environment's new name. The name of a folder or the collection is
    /// not changed here.
    pub name: String,
    pub variables: VariableDecls,
    /// The values given to secrets of `variables`, for the keychain.
    pub values: BTreeMap<String, Sensitive>,
    /// Secrets of `variables` that had another name, with that name: their
    /// value goes with them, unless `values` has a new one.
    pub renamed: BTreeMap<String, String>,
}

/// Without the plain values: a credential can be typed there before the row
/// is made a secret.
impl fmt::Debug for EditedVariables {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let names: Vec<&str> = self.variables.iter().map(|(name, _)| name).collect();
        f.debug_struct("EditedVariables")
            .field("name", &self.name)
            .field("variables", &names)
            .field("values", &self.values)
            .field("renamed", &self.renamed)
            .finish()
    }
}

impl VariablesPlace {
    /// The path of the file in the collection.
    pub fn path(&self) -> String {
        match self {
            VariablesPlace::Environment(stem) => environment_path(stem),
            VariablesPlace::Collection => COLLECTION_FILE.to_owned(),
            VariablesPlace::Folder(dir) => join(dir.trim_end_matches('/'), FOLDER_FILE),
        }
    }

    /// Whether its variables can be secrets.
    pub fn has_secrets(&self) -> bool {
        !matches!(self, VariablesPlace::Folder(_))
    }

    /// What `collection` has there; `None` when it is not in it, or its file
    /// does not load.
    pub fn read(&self, collection: &Collection) -> Option<VariablesFile> {
        Some(match self {
            VariablesPlace::Environment(stem) => {
                let file = &collection.environments.get(stem)?.file;
                VariablesFile {
                    name: file.name.clone(),
                    variables: file.variables.clone(),
                }
            }
            VariablesPlace::Collection => VariablesFile {
                name: collection.file.name.clone(),
                variables: collection.file.variables.clone(),
            },
            VariablesPlace::Folder(dir) => {
                let Some(Item::Folder(folder)) = collection.item(dir.trim_end_matches('/')) else {
                    return None;
                };
                let name = folder.file.name.as_ref().unwrap_or(&folder.dir_name);
                let values = folder.file.variables.iter();
                VariablesFile {
                    name: name.clone(),
                    variables: values
                        .map(|(name, value)| (name, Variable::Value(value.to_owned())))
                        .collect(),
                }
            }
        })
    }

    fn environment(&self) -> Option<&str> {
        match self {
            VariablesPlace::Environment(stem) => Some(stem),
            _ => None,
        }
    }
}

impl Commands<'_> {
    /// Saves the variables at `place` as `edited`: the values of secrets go
    /// to `keychain`, the declarations and the plain values to the file.
    /// `was` is what the editor started from: if the file has something else
    /// by now, it is a conflict.
    ///
    /// The file is checked before the keychain is written, so a conflict
    /// changes no secret; when the keychain refuses, the file is not written.
    pub fn save_variables(
        &self,
        collection: &mut Collection,
        place: &VariablesPlace,
        was: &VariablesFile,
        edited: &EditedVariables,
        keychain: &dyn Keychain,
    ) -> Result<(), CommandError> {
        let path = place.path();
        let now = place
            .read(collection)
            .ok_or_else(|| CommandError::NotFound { path: path.clone() })?;
        if now != *was {
            return Err(CommandError::Conflict { path });
        }
        for (name, variable) in edited.variables.iter() {
            if !is_valid_name(name) {
                return Err(CommandError::InvalidName {
                    name: name.to_owned(),
                });
            }
            if !place.has_secrets() && matches!(variable, Variable::Secret(_)) {
                return Err(CommandError::SecretInFolder {
                    name: name.to_owned(),
                });
            }
        }
        if place.environment().is_some() {
            check_name(&edited.name)?;
        }
        self.keep_values(collection, place, &path, edited, keychain)?;

        let variables = edited.variables.clone();
        match place {
            VariablesPlace::Environment(stem) => {
                let name = edited.name.clone();
                self.save_environment(collection, stem, Environment { name, variables })
            }
            VariablesPlace::Collection => {
                let file = CollectionFile {
                    variables,
                    ..collection.file.clone()
                };
                self.save_collection(collection, file)
            }
            VariablesPlace::Folder(dir) => {
                let Parent::Folder(folder) = parent(collection, dir.trim_end_matches('/'))? else {
                    return Err(CommandError::NotAFolder { path: dir.clone() });
                };
                let file = FolderFile {
                    variables: plain(&variables),
                    ..folder.file.clone()
                };
                self.save_folder(collection, dir, file)
            }
        }
    }

    /// Puts the new values of the secrets in the keychain, and those of the
    /// renamed ones under their new names. All are read before any is
    /// written: two secrets can swap names.
    fn keep_values(
        &self,
        collection: &Collection,
        place: &VariablesPlace,
        path: &str,
        edited: &EditedVariables,
        keychain: &dyn Keychain,
    ) -> Result<(), CommandError> {
        let is_secret =
            |name: &str| matches!(edited.variables.get(name), Some(Variable::Secret(_)));
        let key = |name| SecretKey {
            collection: &collection.file.id,
            environment: place.environment(),
            name,
        };
        let failed = |err: crate::vars::KeychainError| CommandError::Keychain {
            message: err.to_string(),
        };
        let mut values: BTreeMap<&str, Sensitive> = edited
            .values
            .iter()
            .filter(|(name, _)| is_secret(name))
            .map(|(name, value)| (name.as_str(), value.clone()))
            .collect();
        for (new, old) in &edited.renamed {
            if is_secret(new)
                && !values.contains_key(new.as_str())
                && let Some(value) = keychain.get(&key(old)).map_err(failed)?
            {
                values.insert(new, value);
            }
        }
        if values.is_empty() {
            return Ok(());
        }
        // Only the collection and environments get here: their files exist.
        let revision = match place.environment() {
            Some(stem) => collection.environments[stem].revision,
            None => collection.revision,
        };
        self.storage
            .check(&collection.root, path, Expect::Unchanged(revision))?;
        for (name, value) in &values {
            keychain.set(&key(name), value).map_err(failed)?;
        }
        Ok(())
    }

    /// Creates an environment named `name` with the variables of the
    /// environment `from`, or with none, and returns its file stem. A secret
    /// of `from` is declared in the new one too, without its value.
    pub fn create_environment(
        &self,
        collection: &mut Collection,
        name: &str,
        from: Option<&str>,
    ) -> Result<String, CommandError> {
        check_name(name)?;
        let variables = match from {
            None => VariableDecls::default(),
            Some(stem) => {
                let from = collection.environments.get(stem);
                let from = from.ok_or_else(|| CommandError::NotFound {
                    path: environment_path(stem),
                })?;
                from.file.variables.clone()
            }
        };
        let file = Environment {
            name: name.to_owned(),
            variables,
        };
        match self.storage.create_dir(&collection.root, ENVIRONMENTS_DIR) {
            Ok(()) | Err(WriteError::Exists { .. }) => {}
            Err(err) => return Err(err.into()),
        }
        let taken: BTreeSet<&String> = collection
            .environments
            .keys()
            .chain(collection.broken_environments.keys())
            .collect();
        let base = environment_slug(name);
        let free = candidates(&base, "")
            .filter(|stem| !taken.iter().any(|taken| same_name(taken, stem)))
            .take(MAX_TRIES);
        for stem in free {
            let written = self.storage.write(
                &collection.root,
                &environment_path(&stem),
                FileRef::Environment(&file),
                Expect::New,
            );
            match written {
                Ok(revision) => {
                    let entry = EnvironmentEntry { file, revision };
                    collection.environments.insert(stem.clone(), entry);
                    return Ok(stem);
                }
                Err(WriteError::Exists { .. }) => {}
                Err(err) => return Err(err.into()),
            }
        }
        Err(CommandError::Exists {
            path: format!("{ENVIRONMENTS_DIR}/{base}{REQUEST_EXT}"),
        })
    }

    /// Deletes the environment `stem` through the trash, unless its file
    /// changed on disk. The values of its secrets stay in the keychain.
    pub fn delete_environment(
        &self,
        collection: &mut Collection,
        stem: &str,
    ) -> Result<(), CommandError> {
        let path = environment_path(stem);
        let Some(entry) = collection.environments.get(stem) else {
            return Err(CommandError::NotFound { path });
        };
        let expect = Expect::Unchanged(entry.revision);
        self.storage
            .check(&collection.root, &path, expect)
            .map_err(appeared)?;
        self.trash
            .remove(&resolve(&collection.root, &path))
            .map_err(|err| CommandError::Io {
                path,
                message: err.to_string(),
            })?;
        collection.environments.remove(stem);
        Ok(())
    }
}

/// The plain values of `variables`, for a folder.
fn plain(variables: &VariableDecls) -> Variables {
    variables
        .iter()
        .filter_map(|(name, variable)| match variable {
            Variable::Value(value) => Some((name, value.as_str())),
            Variable::Secret(_) => None,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::super::tests::secrets::{all_keys, with_variables};
    use super::super::tests::{Fake, folder, rev};
    use super::*;
    use crate::model::SecretRef;
    use crate::vars::MemoryKeychain;

    fn value(text: &str) -> Variable {
        Variable::Value(text.into())
    }

    fn secret(env: Option<&str>) -> Variable {
        Variable::Secret(SecretRef {
            env: env.map(str::to_owned),
        })
    }

    fn edited<const N: usize>(name: &str, variables: [(&str, Variable); N]) -> EditedVariables {
        EditedVariables {
            name: name.into(),
            variables: variables.into_iter().collect(),
            ..EditedVariables::default()
        }
    }

    fn ci() -> VariablesPlace {
        VariablesPlace::Environment("ci".into())
    }

    fn save(
        fake: &Fake,
        c: &mut Collection,
        place: &VariablesPlace,
        edited: &EditedVariables,
        keychain: &MemoryKeychain,
    ) -> Result<(), CommandError> {
        let was = place.read(c).unwrap_or_default();
        Commands::new(fake, fake).save_variables(c, place, &was, edited, keychain)
    }

    #[test]
    fn an_environment_gets_its_values_and_the_keychain_its_secrets() {
        let (fake, mut c) = with_variables();
        let keychain = MemoryKeychain::default();
        let mut new = edited(
            "Continuous",
            [
                ("base", value("https://ci.test")),
                ("token", secret(Some("CI_TOKEN"))),
                ("password", secret(None)),
            ],
        );
        new.values = [
            ("password".to_owned(), Sensitive::new("s3cr3t")),
            // Not a secret: it goes nowhere but the file.
            ("base".to_owned(), Sensitive::new("x")),
        ]
        .into();
        save(&fake, &mut c, &ci(), &new, &keychain).unwrap();
        assert_eq!(all_keys(&keychain), ["ci/password = s3cr3t"]);
        // Renamed in place: the file keeps its name.
        let file = &c.environments["ci"].file;
        assert_eq!((&file.name, &file.variables), (&new.name, &new.variables));
        assert_eq!(
            fake.log(),
            [
                "check environments/ci.toml",
                "write environments/ci.toml: name \"Continuous\""
            ]
        );
        assert!(!format!("{new:?}").contains("s3cr3t"));
        assert!(!format!("{new:?}").contains("ci.test"));
    }

    #[test]
    fn a_renamed_secret_takes_its_value_along() {
        let (fake, mut c) = with_variables();
        let keychain = MemoryKeychain::default();
        let set = |name, value| {
            let key = SecretKey {
                collection: &c.file.id,
                environment: Some("ci"),
                name,
            };
            keychain.set(&key, &Sensitive::new(value)).unwrap();
        };
        set("a", "one");
        set("b", "two");
        // They swap names; `c` had no value, and `d` has a new one.
        let mut new = edited(
            "CI",
            [
                ("a", secret(None)),
                ("b", secret(None)),
                ("c2", secret(None)),
                ("d2", secret(None)),
            ],
        );
        new.renamed = [("a", "b"), ("b", "a"), ("c2", "c"), ("d2", "a")]
            .map(|(new, old)| (new.to_owned(), old.to_owned()))
            .into();
        new.values = [("d2".to_owned(), Sensitive::new("typed"))].into();
        save(&fake, &mut c, &ci(), &new, &keychain).unwrap();
        assert_eq!(
            all_keys(&keychain),
            ["ci/a = two", "ci/b = one", "ci/d2 = typed"]
        );
    }

    #[test]
    fn the_collection_and_folders_get_variables() {
        let (fake, mut c) = with_variables();
        let keychain = MemoryKeychain::default();
        let mut new = edited("ignored", [("key", secret(None)), ("v", value("1"))]);
        new.values = [("key".to_owned(), Sensitive::new("k3y"))].into();
        save(&fake, &mut c, &VariablesPlace::Collection, &new, &keychain).unwrap();
        assert_eq!(c.file.variables, new.variables);
        assert_eq!(c.file.name, "Test");
        assert_eq!(all_keys(&keychain), ["/key = k3y"]);

        // A folder with no `folder.toml` gets one, and has no secrets.
        let admin = VariablesPlace::Folder("users/admin".into());
        let err = save(&fake, &mut c, &admin, &new, &keychain).unwrap_err();
        assert_eq!(err, CommandError::SecretInFolder { name: "key".into() });
        let new = edited("", [("user", value("ada"))]);
        save(&fake, &mut c, &admin, &new, &keychain).unwrap();
        assert_eq!(
            folder(&c, "users/admin").file.variables.get("user"),
            Some("ada")
        );
        assert_eq!(
            admin.read(&c),
            Some(VariablesFile {
                name: "admin".into(),
                variables: new.variables,
            })
        );
    }

    #[test]
    fn nothing_changes_when_variables_cannot_be_saved() {
        let (fake, mut c) = with_variables();
        let before = c.clone();
        let keychain = MemoryKeychain::default();
        let mut new = edited("CI", [("password", secret(None))]);
        new.values = [("password".to_owned(), Sensitive::new("s3cr3t"))].into();
        let conflict = CommandError::Conflict {
            path: "environments/ci.toml".into(),
        };

        // The collection loaded again since the editor opened.
        let stale = VariablesFile::default();
        let commands = Commands::new(&fake, &fake);
        assert_eq!(
            commands.save_variables(&mut c, &ci(), &stale, &new, &keychain),
            Err(conflict.clone())
        );
        // The file changed and Kerux has not seen it.
        fake.file("environments/ci.toml", rev("by hand"));
        assert_eq!(
            save(&fake, &mut c, &ci(), &new, &keychain),
            Err(conflict.clone())
        );
        assert_eq!(commands.delete_environment(&mut c, "ci"), Err(conflict));
        assert!(all_keys(&keychain).is_empty());

        let (fake, _) = with_variables();
        let locked = MemoryKeychain {
            fail: Some("locked".into()),
            ..MemoryKeychain::default()
        };
        assert!(matches!(
            save(&fake, &mut c, &ci(), &new, &locked),
            Err(CommandError::Keychain { .. })
        ));
        let invalid = edited("CI", [("a b", value("1"))]);
        assert!(matches!(
            save(&fake, &mut c, &ci(), &invalid, &keychain),
            Err(CommandError::InvalidName { .. })
        ));
        assert_eq!(
            save(&fake, &mut c, &ci(), &edited(" ", []), &keychain),
            Err(CommandError::EmptyName)
        );
        let gone = VariablesPlace::Environment("prod".into());
        assert!(matches!(
            save(&fake, &mut c, &gone, &new, &keychain),
            Err(CommandError::NotFound { .. })
        ));
        assert!(!fake.log().iter().any(|line| line.starts_with("write")));
        assert_eq!(c, before);
    }

    #[test]
    fn environments_are_created_duplicated_and_deleted() {
        let (fake, mut c) = with_variables();
        c.broken_environments.insert(
            "prod".into(),
            crate::model::FileError::new("environments/prod.toml", "bad"),
        );
        let commands = Commands::new(&fake, &fake);
        assert_eq!(
            commands.create_environment(&mut c, "Local", None).unwrap(),
            "local"
        );
        // The name of a broken one is taken, and so is any other case.
        assert_eq!(
            commands.create_environment(&mut c, "Prod", None).unwrap(),
            "prod-2"
        );
        assert_eq!(
            commands
                .create_environment(&mut c, "CI", Some("ci"))
                .unwrap(),
            "ci-2"
        );
        assert_eq!(
            c.environments["ci-2"].file.variables,
            c.environments["ci"].file.variables
        );
        assert_eq!(
            fake.log(),
            [
                "mkdir environments",
                "write environments/local.toml: name \"Local\"",
                "write environments/prod-2.toml: name \"Prod\"",
                "write environments/ci-2.toml: name \"CI\"",
            ]
        );
        assert_eq!(
            commands.create_environment(&mut c, "", None),
            Err(CommandError::EmptyName)
        );
        assert!(matches!(
            commands.create_environment(&mut c, "X", Some("nope")),
            Err(CommandError::NotFound { .. })
        ));

        commands.delete_environment(&mut c, "ci").unwrap();
        assert!(!c.environments.contains_key("ci"));
        assert_eq!(
            fake.log(),
            ["check environments/ci.toml", "remove environments/ci.toml"]
        );
        assert!(matches!(
            commands.delete_environment(&mut c, "ci"),
            Err(CommandError::NotFound { .. })
        ));
    }
}
