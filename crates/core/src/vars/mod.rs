//! Variables: `{{name}}` interpolation with inheritance
//! ([spec](../../../../docs/collection-format.md#variables-and-secrets)).
//!
//! A [`Scope`] is the chain of `[variables]` tables a request sees, highest
//! precedence first ([Q10](../../../../docs/open-questions.md#q10)): CLI
//! `--var` > request > folder (innermost first) > environment > collection.
//! It is built once per run with [`Scope::new`] and narrowed to each
//! request with [`Scope::for_request`]. [`Resolver`] replaces the variables
//! of a request's strings; it is pure (secret values come through a
//! [`SecretStore`]), so the GUI's highlighting of unresolved variables
//! reuses it.

mod resolve;
mod secrets;
mod template;

use std::collections::BTreeSet;
use std::error::Error;
use std::fmt;
use std::path::Path;

use crate::model::{
    Auth, Collection, CollectionId, Folder, Item, Request, SecretRef, Variable, VariableDecls,
    Variables,
};

pub use resolve::{
    Field, HIDDEN, MAX_DEPTH, Missing, OnUnresolved, ResolveError, ResolvedAssert, ResolvedAuth,
    ResolvedBody, ResolvedPart, ResolvedPartContent, ResolvedRequest, Resolver, Text,
    resolve_request,
};
#[cfg(test)]
pub(crate) use secrets::MemoryKeychain;
pub use secrets::{
    Keychain, KeychainError, NoSecrets, SecretChain, SecretError, SecretKey, SecretStore,
    env_var_name,
};
pub use template::{Piece, parse};

/// Where a variable is defined.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    /// `--var name=value` on the command line.
    Cli,
    Request,
    /// The folder's path inside the collection: `users/`, `users/admin/`.
    Folder(String),
    /// The environment's file stem.
    Environment(String),
    Collection,
}

impl fmt::Display for Source {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Source::Cli => f.write_str("--var"),
            Source::Request => f.write_str("the request"),
            Source::Folder(path) => write!(f, "folder `{path}`"),
            Source::Environment(stem) => write!(f, "environment `{stem}`"),
            Source::Collection => f.write_str("the collection"),
        }
    }
}

/// What a name is bound to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Binding<'a> {
    /// A template: it may use other variables.
    Value(&'a str),
    /// A secret: its value comes from the [`SecretStore`] and is used as is.
    Secret(&'a SecretRef),
}

#[derive(Clone, Copy, Debug)]
enum Table<'a> {
    Plain(&'a Variables),
    Decls(&'a VariableDecls),
}

impl<'a> Table<'a> {
    fn get(self, name: &str) -> Option<Binding<'a>> {
        match self {
            Table::Plain(vars) => vars.get(name).map(Binding::Value),
            Table::Decls(decls) => decls.get(name).map(|var| match var {
                Variable::Value(value) => Binding::Value(value),
                Variable::Secret(secret) => Binding::Secret(secret),
            }),
        }
    }
}

#[derive(Clone, Debug)]
struct Layer<'a> {
    source: Source,
    table: Table<'a>,
}

/// What an auth that the collection file sets to `inherit` (only possible
/// in memory: loading rejects it) stands for.
static NO_AUTH: Auth = Auth::None;

/// The variables a request sees, highest precedence first, and the auth it
/// inherits.
#[derive(Clone, Debug)]
pub struct Scope<'a> {
    collection: &'a Collection,
    /// The active environment's file stem.
    environment: Option<&'a str>,
    cli: &'a Variables,
    layers: Vec<Layer<'a>>,
    /// What `inherit` means here, and where it is set: never `inherit`.
    inherited_auth: (Source, &'a Auth),
}

impl<'a> Scope<'a> {
    /// The scope of a run: `cli` (`--var` values, empty for the GUI), the
    /// active environment (by file stem) and the collection's variables.
    pub fn new(
        collection: &'a Collection,
        environment: Option<&str>,
        cli: &'a Variables,
    ) -> Result<Self, UnknownEnvironment> {
        let environment = match environment {
            None => None,
            Some(name) => Some(
                collection
                    .environments
                    .get_key_value(name)
                    .map(|(stem, _)| stem.as_str())
                    .ok_or_else(|| UnknownEnvironment {
                        name: name.to_owned(),
                        available: collection.environments.keys().cloned().collect(),
                    })?,
            ),
        };
        let mut scope = Scope {
            collection,
            environment,
            cli,
            layers: Vec::new(),
            inherited_auth: collection_auth(collection),
        };
        scope.layers = scope.chain(&[], None);
        Ok(scope)
    }

    /// This run's scope narrowed to the request at `path` (as in
    /// [`Collection::request`]), with the request it found: the request's
    /// and its folders' variables are added between `--var` and the
    /// environment, and the auth it inherits is its innermost folder's that
    /// does not inherit, or the collection's.
    pub fn for_request(&self, path: &str) -> Option<(Scope<'a>, &'a Request)> {
        let (folders, request) = self.collection.request_with_folders(path)?;
        Some((self.inside(&folders, Some(&request.variables)), request))
    }

    /// This run's scope narrowed to the folder at `path` (`users/admin`,
    /// with or without a `/` at the end), for editing its auth: its
    /// variables and those of the folders it is in, and the auth that
    /// `inherit` in its file means.
    pub fn for_folder(&self, path: &str) -> Option<Scope<'a>> {
        let mut items = &self.collection.items;
        let mut folders = Vec::new();
        for part in path.trim_end_matches('/').split('/') {
            let folder = items.iter().find_map(|item| match item {
                Item::Folder(folder) if folder.dir_name == part => Some(folder),
                _ => None,
            })?;
            folders.push(folder);
            items = &folder.items;
        }
        let above = self.inside(&folders[..folders.len() - 1], None);
        Some(Scope {
            inherited_auth: above.inherited_auth,
            ..self.inside(&folders, None)
        })
    }

    /// The scope inside `folders`, outermost first, and of a request there.
    fn inside(&self, folders: &[&'a Folder], request: Option<&'a Variables>) -> Scope<'a> {
        let mut prefix = String::new();
        let mut tables = Vec::with_capacity(folders.len());
        let mut inherited_auth = collection_auth(self.collection);
        for folder in folders {
            prefix.push_str(&folder.dir_name);
            prefix.push('/');
            tables.push((prefix.clone(), &folder.file.variables));
            if folder.file.auth != Auth::Inherit {
                inherited_auth = (Source::Folder(prefix.clone()), &folder.file.auth);
            }
        }
        Scope {
            layers: self.chain(&tables, request),
            inherited_auth,
            ..self.clone()
        }
    }

    /// The auth a request set to `inherit` sends, and where it is set: a
    /// folder ([`Source::Folder`]) or the collection. Never
    /// [`Auth::Inherit`]. Its variables are resolved in the request's scope.
    pub fn inherited_auth(&self) -> (&Source, &'a Auth) {
        (&self.inherited_auth.0, self.inherited_auth.1)
    }

    /// The layers, highest first. `folders` is outermost first.
    fn chain(
        &self,
        folders: &[(String, &'a Variables)],
        request: Option<&'a Variables>,
    ) -> Vec<Layer<'a>> {
        let mut layers = vec![Layer {
            source: Source::Cli,
            table: Table::Plain(self.cli),
        }];
        if let Some(request) = request {
            layers.push(Layer {
                source: Source::Request,
                table: Table::Plain(request),
            });
        }
        for (path, vars) in folders.iter().rev() {
            layers.push(Layer {
                source: Source::Folder(path.clone()),
                table: Table::Plain(vars),
            });
        }
        if let Some(stem) = self.environment {
            layers.push(Layer {
                source: Source::Environment(stem.to_owned()),
                table: Table::Decls(&self.collection.environments[stem].file.variables),
            });
        }
        layers.push(Layer {
            source: Source::Collection,
            table: Table::Decls(&self.collection.file.variables),
        });
        layers
    }

    /// The binding of `name` with the highest precedence, and where it is
    /// defined.
    pub fn get(&self, name: &str) -> Option<(&Source, Binding<'a>)> {
        self.layers
            .iter()
            .find_map(|layer| Some((&layer.source, layer.table.get(name)?)))
    }

    /// Whether the environment or the collection declares `name` as a
    /// secret, whatever else defines it.
    pub(crate) fn declares_secret(&self, name: &str) -> bool {
        self.layers
            .iter()
            .any(|layer| matches!(layer.table.get(name), Some(Binding::Secret(_))))
    }

    /// Every name some layer defines, once each.
    pub fn names(&self) -> BTreeSet<&'a str> {
        let mut names = BTreeSet::new();
        for layer in &self.layers {
            match layer.table {
                Table::Plain(vars) => names.extend(vars.iter().map(|(name, _)| name)),
                Table::Decls(decls) => names.extend(decls.iter().map(|(name, _)| name)),
            }
        }
        names
    }

    /// Where variables come from, highest precedence first.
    pub fn sources(&self) -> impl Iterator<Item = &Source> {
        self.layers.iter().map(|layer| &layer.source)
    }

    pub fn collection_id(&self) -> &'a CollectionId {
        &self.collection.file.id
    }

    /// The collection folder: body file paths are relative to it.
    pub fn root(&self) -> &'a Path {
        &self.collection.root
    }

    /// The active environment's file stem.
    pub fn environment(&self) -> Option<&'a str> {
        self.environment
    }
}

/// The collection's auth, where `inherit` (only possible in memory) is none.
fn collection_auth(collection: &Collection) -> (Source, &Auth) {
    let auth = match &collection.file.auth {
        Auth::Inherit => &NO_AUTH,
        auth => auth,
    };
    (Source::Collection, auth)
}

/// The environment asked for is not in the collection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnknownEnvironment {
    pub name: String,
    /// The collection's environments, by file stem.
    pub available: Vec<String>,
}

impl fmt::Display for UnknownEnvironment {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "the collection has no environment `{}`", self.name)?;
        if self.available.is_empty() {
            f.write_str(" (it has none)")
        } else {
            write!(f, " (it has: {})", self.available.join(", "))
        }
    }
}

impl Error for UnknownEnvironment {}

#[cfg(test)]
mod tests;
