//! The collection model: the types of spec v1
//! ([docs/collection-format.md](../../../../docs/collection-format.md)).
//!
//! Each file kind has a type that deserializes from it with serde:
//! [`CollectionFile`], [`FolderFile`], [`Request`] and [`Environment`].
//! Unknown keys are errors (`deny_unknown_fields`), so a file written by a
//! newer Kerux fails loudly instead of losing data on the next save, and
//! the spec's rules that serde cannot express (one subject per assert, no
//! secrets in folder variables, no `inherit` in the collection) are checked
//! while deserializing. The format itself (TOML) is read in `kerux-storage`:
//! this module does no I/O.
//!
//! [`Collection`] is the loaded tree. A request or folder is identified by
//! its path inside the collection (`users/create-user.toml`, `users/`), not
//! by its display name: renaming or moving one changes its path. A file
//! that does not load stays in the tree as an [`Item::Broken`] with its
//! [`FileError`], so the rest of the collection is usable. Every file in the
//! tree carries the [`Revision`] it was loaded at, so that saving can refuse
//! to overwrite a file that changed on disk.

mod assert;
mod auth;
mod problem;
mod request;
mod revision;
mod variables;

use std::collections::BTreeMap;
use std::fmt;
use std::path::PathBuf;

use serde::{Deserialize, Deserializer};

pub use assert::{Assert, AssertValue, HeaderCheck, JsonCheck, JsonType, Number, StatusMatch};
pub use auth::{ApiKeyLocation, Auth, Sensitive};
pub use problem::{FileError, Position, Warning};
pub use request::{Body, Method, Param, Part, PartContent, Request};
pub use revision::Revision;
pub use variables::{SecretRef, Variable, VariableDecls, Variables, is_valid_name};

/// The spec version this build implements: the highest `version` it reads.
pub const SPEC_VERSION: u32 = 1;

/// The collection file, at the top of the collection folder.
pub const COLLECTION_FILE: &str = "collection.toml";
/// A folder's file, in its directory.
pub const FOLDER_FILE: &str = "folder.toml";
/// The directory of environment files, at the top of the collection folder.
pub const ENVIRONMENTS_DIR: &str = "environments";

/// `collection.toml`.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CollectionFile {
    /// The spec version of the whole collection.
    pub version: u32,
    pub id: CollectionId,
    pub name: String,
    pub description: Option<String>,
    /// Order of the top level: file names and `dir/` names.
    #[serde(default)]
    pub order: Vec<String>,
    #[serde(default)]
    pub variables: VariableDecls,
    /// Inherited by every folder and request; never [`Auth::Inherit`].
    #[serde(default = "no_auth", deserialize_with = "collection_auth")]
    pub auth: Auth,
    #[serde(default)]
    pub scripts: Scripts,
}

fn no_auth() -> Auth {
    Auth::None
}

fn collection_auth<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Auth, D::Error> {
    match Auth::deserialize(deserializer)? {
        Auth::Inherit => Err(serde::de::Error::custom(
            "the collection has nothing to inherit from: use `type = \"none\"` or an auth type",
        )),
        auth => Ok(auth),
    }
}

/// `folder.toml`. Every key is optional, and a folder without the file
/// behaves as `FolderFile::default()`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FolderFile {
    /// Display name; `None`: the directory name.
    pub name: Option<String>,
    pub description: Option<String>,
    /// Order inside the folder: file names and `dir/` names.
    #[serde(default)]
    pub order: Vec<String>,
    #[serde(default)]
    pub variables: Variables,
    #[serde(default)]
    pub auth: Auth,
    #[serde(default)]
    pub scripts: Scripts,
}

/// `[scripts]` ([spec](../../../../docs/collection-format.md#scripts)):
/// JavaScript that is kept and, until Phase 3, not run. Text, not templates.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Scripts {
    pub pre_request: Option<String>,
    pub tests: Option<String>,
}

impl Scripts {
    pub fn is_empty(&self) -> bool {
        self.pre_request.is_none() && self.tests.is_none()
    }
}

/// `environments/<slug>.toml`. Which one is active is local app state,
/// never part of the collection.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Environment {
    pub name: String,
    #[serde(default)]
    pub variables: VariableDecls,
}

/// An environment file and its parsed contents.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EnvironmentEntry {
    pub file: Environment,
    /// The file as it was loaded or last written.
    pub revision: Revision,
}

/// The collection's `id`: a lowercase, hyphenated UUID, written once when
/// the collection is created. It keys the collection's secrets in the
/// keychain. Only the form is checked, not the UUID version.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Deserialize)]
#[serde(try_from = "String")]
pub struct CollectionId(String);

impl CollectionId {
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// A new one: a random UUID (v4).
    ///
    /// # Panics
    ///
    /// When the OS gives no random bytes.
    pub fn random() -> Self {
        let mut bytes = [0; 16];
        getrandom::fill(&mut bytes).expect("the OS gives random bytes");
        // The version and the variant.
        bytes[6] = (bytes[6] & 0x0f) | 0x40;
        bytes[8] = (bytes[8] & 0x3f) | 0x80;
        let hex: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
        CollectionId(format!(
            "{}-{}-{}-{}-{}",
            &hex[..8],
            &hex[8..12],
            &hex[12..16],
            &hex[16..20],
            &hex[20..]
        ))
    }
}

impl TryFrom<String> for CollectionId {
    type Error = String;

    fn try_from(id: String) -> Result<Self, String> {
        let valid = id.len() == 36
            && id.bytes().enumerate().all(|(i, b)| match i {
                8 | 13 | 18 | 23 => b == b'-',
                _ => b.is_ascii_digit() || (b'a'..=b'f').contains(&b),
            });
        if !valid {
            return Err(format!(
                "`{id}` is not a collection id: a lowercase, hyphenated UUID \
                 such as \"0b6f6a3e-5d2c-4f1e-9a7b-3c8d2e1f4a50\""
            ));
        }
        Ok(CollectionId(id))
    }
}

impl fmt::Display for CollectionId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// A loaded collection: its file, its tree and its environments, with what
/// did not load. Built by a [`Storage`](crate::storage::Storage), and
/// changed on disk and in memory by [`crate::commands`].
#[derive(Clone, Debug, PartialEq)]
pub struct Collection {
    /// The collection folder: the one that holds `collection.toml`.
    pub root: PathBuf,
    pub file: CollectionFile,
    /// `collection.toml` as it was loaded or last written.
    pub revision: Revision,
    /// The top level, in display order.
    pub items: Vec<Item>,
    /// By file stem (`ci` for `environments/ci.toml`).
    pub environments: BTreeMap<String, EnvironmentEntry>,
    /// Environment files that did not load, by file stem. They are not in
    /// `environments`, so they cannot be selected.
    pub broken_environments: BTreeMap<String, FileError>,
    /// Files that load but should be fixed, in the order they were found.
    pub warnings: Vec<Warning>,
}

/// An entry of a folder or of the top level.
#[derive(Clone, Debug, PartialEq)]
pub enum Item {
    Request(RequestEntry),
    Folder(Folder),
    /// A request file, or a folder's `folder.toml`, that did not load.
    Broken(BrokenEntry),
}

/// A request or folder whose file did not load. It keeps its place in the
/// tree so that it can be shown and fixed. A broken folder's entries are
/// not loaded: without its variables and auth they would resolve to the
/// wrong values, so none of them can be sent until `folder.toml` is fixed.
#[derive(Clone, Debug, PartialEq)]
pub struct BrokenEntry {
    pub kind: EntryKind,
    /// The name on disk: `create-user.toml`, or `users` for a folder.
    pub name: String,
    pub error: FileError,
    /// The request file, or the folder's `folder.toml`, as it was read;
    /// `None` when it could not be read at all.
    pub revision: Option<Revision>,
}

/// Whether an entry is a request file or a folder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EntryKind {
    Request,
    Folder,
}

/// A request file and its parsed contents.
#[derive(Clone, Debug, PartialEq)]
pub struct RequestEntry {
    /// `create-user.toml`.
    pub file_name: String,
    pub request: Request,
    /// The file as it was loaded or last written.
    pub revision: Revision,
}

/// A folder: its directory, its optional `folder.toml` and its entries.
#[derive(Clone, Debug, PartialEq)]
pub struct Folder {
    /// `users`.
    pub dir_name: String,
    pub file: FolderFile,
    /// `folder.toml` as it was loaded or last written; `None` while the
    /// folder has none.
    pub revision: Option<Revision>,
    /// In display order.
    pub items: Vec<Item>,
}

impl Folder {
    /// The display name: `name` from `folder.toml`, else the directory name.
    pub fn name(&self) -> &str {
        self.file.name.as_deref().unwrap_or(&self.dir_name)
    }
}

impl Item {
    /// The entry's name in an `order` list: `create-user.toml` or `users/`.
    pub fn order_name(&self) -> String {
        match self.kind() {
            EntryKind::Request => self.disk_name().to_owned(),
            EntryKind::Folder => format!("{}/", self.disk_name()),
        }
    }

    /// The entry's name on disk: `create-user.toml` or `users`.
    pub fn disk_name(&self) -> &str {
        match self {
            Item::Request(entry) => &entry.file_name,
            Item::Folder(folder) => &folder.dir_name,
            Item::Broken(entry) => &entry.name,
        }
    }

    pub fn kind(&self) -> EntryKind {
        match self {
            Item::Request(_) => EntryKind::Request,
            Item::Folder(_) => EntryKind::Folder,
            Item::Broken(entry) => entry.kind,
        }
    }
}

impl Collection {
    /// The request at `path`, relative to the collection folder with `/`
    /// separators: `get-items.toml`, `users/create-user.toml`.
    pub fn request(&self, path: &str) -> Option<&Request> {
        self.request_with_folders(path).map(|(_, request)| request)
    }

    /// The request at `path` and the folders that contain it, outermost
    /// first: what its variables and inherited auth come from.
    pub fn request_with_folders(&self, path: &str) -> Option<(Vec<&Folder>, &Request)> {
        let mut items = &self.items;
        let mut folders = Vec::new();
        let mut parts = path.split('/').peekable();
        while let Some(part) = parts.next() {
            if parts.peek().is_none() {
                let request = items.iter().find_map(|item| match item {
                    Item::Request(entry) if entry.file_name == part => Some(&entry.request),
                    _ => None,
                })?;
                return Some((folders, request));
            }
            let folder = items.iter().find_map(|item| match item {
                Item::Folder(folder) if folder.dir_name == part => Some(folder),
                _ => None,
            })?;
            folders.push(folder);
            items = &folder.items;
        }
        None
    }

    /// The entry at `path`, relative to the collection folder with `/`
    /// separators: a request file (`users/create-user.toml`), a folder
    /// (`users`) or a broken one of either.
    pub fn item(&self, path: &str) -> Option<&Item> {
        let mut items = &self.items;
        let mut parts = path.split('/').peekable();
        while let Some(part) = parts.next() {
            let item = items.iter().find(|item| item.disk_name() == part)?;
            if parts.peek().is_none() {
                return Some(item);
            }
            match item {
                Item::Folder(folder) => items = &folder.items,
                _ => return None,
            }
        }
        None
    }

    /// Every request that loaded, with its path, depth first in display
    /// order. Broken entries are left out: see [`Collection::errors`].
    pub fn requests(&self) -> Vec<(String, &Request)> {
        fn walk<'a>(items: &'a [Item], prefix: &str, out: &mut Vec<(String, &'a Request)>) {
            for item in items {
                match item {
                    Item::Request(entry) => {
                        out.push((format!("{prefix}{}", entry.file_name), &entry.request));
                    }
                    Item::Folder(folder) => {
                        walk(&folder.items, &format!("{prefix}{}/", folder.dir_name), out);
                    }
                    Item::Broken(_) => {}
                }
            }
        }
        let mut out = Vec::new();
        walk(&self.items, "", &mut out);
        out
    }

    /// Every file that did not load: the broken entries of the tree, depth
    /// first in display order, then the broken environments.
    pub fn errors(&self) -> Vec<&FileError> {
        fn walk<'a>(items: &'a [Item], out: &mut Vec<&'a FileError>) {
            for item in items {
                match item {
                    Item::Request(_) => {}
                    Item::Folder(folder) => walk(&folder.items, out),
                    Item::Broken(entry) => out.push(&entry.error),
                }
            }
        }
        let mut out = Vec::new();
        walk(&self.items, &mut out);
        out.extend(self.broken_environments.values());
        out
    }
}

/// Checks the keys of a table with a `type`: each key that is present is
/// one the type takes, and each key the type requires is present.
fn check_fields(
    what: &str,
    present: &[(&str, bool)],
    allowed: &[&str],
    required: &[&str],
) -> Result<(), String> {
    if let Some((key, _)) = present
        .iter()
        .find(|(key, is)| *is && !allowed.contains(key))
    {
        return Err(format!("`{key}` is not a field of {what}"));
    }
    if let Some(key) = required
        .iter()
        .find(|key| !present.iter().any(|(k, is)| k == *key && *is))
    {
        return Err(format!("{what} needs `{key}`"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(name: &str, auth: Auth) -> Request {
        Request {
            name: name.into(),
            description: None,
            method: Method::try_from("GET".to_owned()).unwrap(),
            url: "{{base_url}}/".into(),
            query: vec![Param::new("page", "2")],
            headers: Vec::new(),
            variables: Variables::default(),
            auth,
            body: None,
            scripts: Scripts::default(),
            asserts: Vec::new(),
        }
    }

    fn entry(file_name: &str, request: Request) -> Item {
        Item::Request(RequestEntry {
            file_name: file_name.into(),
            request,
            revision: Revision::of(b""),
        })
    }

    fn collection() -> Collection {
        let secret = VariableDecls::from_iter([(
            "api_token",
            Variable::Secret(SecretRef {
                env: Some("CI_TOKEN".into()),
            }),
        )]);
        Collection {
            root: PathBuf::from("basic"),
            file: CollectionFile {
                version: SPEC_VERSION,
                id: CollectionId::try_from("0b6f6a3e-5d2c-4f1e-9a7b-3c8d2e1f4a50".to_owned())
                    .unwrap(),
                name: "Basic".into(),
                description: None,
                order: Vec::new(),
                variables: secret.clone(),
                auth: Auth::Bearer {
                    token: Sensitive::new("s3cr3t-collection-token"),
                },
                scripts: Default::default(),
            },
            revision: Revision::of(b""),
            items: vec![
                entry("get-items.toml", request("Get items", Auth::Inherit)),
                Item::Folder(Folder {
                    dir_name: "users".into(),
                    file: FolderFile {
                        auth: Auth::ApiKey {
                            name: "X-Api-Key".into(),
                            value: Sensitive::new("s3cr3t-folder-key"),
                            location: ApiKeyLocation::Header,
                        },
                        ..FolderFile::default()
                    },
                    revision: None,
                    items: vec![
                        entry(
                            "log-in.toml",
                            request(
                                "Log in",
                                Auth::Basic {
                                    username: "ada".into(),
                                    password: Sensitive::new("s3cr3t-password"),
                                },
                            ),
                        ),
                        Item::Folder(Folder {
                            dir_name: "admin".into(),
                            file: FolderFile {
                                name: Some("Admin".into()),
                                ..FolderFile::default()
                            },
                            revision: None,
                            items: vec![entry("purge.toml", request("Purge", Auth::None))],
                        }),
                    ],
                }),
            ],
            environments: BTreeMap::from([(
                "ci".to_owned(),
                EnvironmentEntry {
                    file: Environment {
                        name: "CI".into(),
                        variables: secret,
                    },
                    revision: Revision::of(b""),
                },
            )]),
            broken_environments: BTreeMap::new(),
            warnings: Vec::new(),
        }
    }

    #[test]
    fn requests_are_found_by_path() {
        let collection = collection();
        assert_eq!(
            collection.request("get-items.toml").unwrap().name,
            "Get items"
        );
        assert_eq!(
            collection.request("users/log-in.toml").unwrap().name,
            "Log in"
        );
        assert_eq!(
            collection.request("users/admin/purge.toml").unwrap().name,
            "Purge"
        );
        for missing in [
            "",
            "users",
            "users/",
            "log-in.toml",
            "users/admin",
            "nope/x.toml",
        ] {
            assert!(collection.request(missing).is_none(), "{missing:?}");
        }
        let kind = |path| collection.item(path).map(Item::kind);
        assert_eq!(kind("users/admin"), Some(EntryKind::Folder));
        assert_eq!(kind("users/admin/purge.toml"), Some(EntryKind::Request));
        for missing in ["", "users/", "get-items.toml/x", "users/nope"] {
            assert_eq!(kind(missing), None, "{missing:?}");
        }
        let (folders, purge) = collection
            .request_with_folders("users/admin/purge.toml")
            .unwrap();
        assert_eq!(purge.name, "Purge");
        let dirs: Vec<&str> = folders.iter().map(|f| f.dir_name.as_str()).collect();
        assert_eq!(dirs, ["users", "admin"]);
        assert!(
            collection
                .request_with_folders("get-items.toml")
                .unwrap()
                .0
                .is_empty()
        );
        let paths: Vec<String> = collection.requests().into_iter().map(|(p, _)| p).collect();
        assert_eq!(
            paths,
            [
                "get-items.toml",
                "users/log-in.toml",
                "users/admin/purge.toml"
            ]
        );
    }

    #[test]
    fn folder_names_and_order_names() {
        let collection = collection();
        let Item::Folder(users) = &collection.items[1] else {
            panic!("users is a folder");
        };
        assert_eq!(users.name(), "users");
        let Item::Folder(admin) = &users.items[1] else {
            panic!("admin is a folder");
        };
        assert_eq!(admin.name(), "Admin");
        assert_eq!(collection.items[0].order_name(), "get-items.toml");
        assert_eq!(collection.items[1].order_name(), "users/");
    }

    #[test]
    fn broken_entries_are_listed_as_errors_not_as_requests() {
        let mut collection = collection();
        let Item::Folder(users) = &mut collection.items[1] else {
            panic!("users is a folder");
        };
        users.items.insert(
            0,
            Item::Broken(BrokenEntry {
                kind: EntryKind::Request,
                name: "bad.toml".into(),
                error: FileError::new("users/bad.toml", "expected `=`"),
                revision: None,
            }),
        );
        collection.items.push(Item::Broken(BrokenEntry {
            kind: EntryKind::Folder,
            name: "admin".into(),
            error: FileError::new("admin/folder.toml", "unknown field `nmae`"),
            revision: None,
        }));
        collection.broken_environments.insert(
            "prod".into(),
            FileError::new("environments/prod.toml", "bad"),
        );

        assert_eq!(
            users_order_names(&collection),
            ["bad.toml", "log-in.toml", "admin/"]
        );
        assert_eq!(collection.items[2].order_name(), "admin/");
        assert_eq!(collection.items[2].disk_name(), "admin");
        assert_eq!(collection.items[2].kind(), EntryKind::Folder);
        assert!(collection.request("users/bad.toml").is_none());
        let paths: Vec<String> = collection.requests().into_iter().map(|(p, _)| p).collect();
        assert_eq!(
            paths,
            [
                "get-items.toml",
                "users/log-in.toml",
                "users/admin/purge.toml"
            ]
        );
        let errors: Vec<&str> = collection
            .errors()
            .into_iter()
            .map(|e| e.path.as_str())
            .collect();
        assert_eq!(
            errors,
            [
                "users/bad.toml",
                "admin/folder.toml",
                "environments/prod.toml"
            ]
        );
    }

    fn users_order_names(collection: &Collection) -> Vec<String> {
        let Item::Folder(users) = &collection.items[1] else {
            panic!("users is a folder");
        };
        users.items.iter().map(Item::order_name).collect()
    }

    #[test]
    fn debug_of_the_tree_hides_every_credential() {
        let shown = format!("{:?} {:#?}", collection(), collection());
        assert!(!shown.contains("s3cr3t"), "{shown}");
        assert!(shown.contains("***"));
        // A secret declaration holds no value, only where to look for one.
        assert!(shown.contains("CI_TOKEN"));
    }

    #[test]
    fn random_collection_ids_are_v4_uuids() {
        let id = CollectionId::random();
        assert_eq!(CollectionId::try_from(id.to_string()).unwrap(), id);
        assert_eq!(id.as_str().as_bytes()[14], b'4');
        assert!(b"89ab".contains(&id.as_str().as_bytes()[19]));
        assert_ne!(CollectionId::random(), id);
    }

    #[test]
    fn collection_ids_are_lowercase_hyphenated_uuids() {
        assert!(CollectionId::try_from("0b6f6a3e-5d2c-4f1e-9a7b-3c8d2e1f4a50".to_owned()).is_ok());
        for bad in [
            "",
            "0B6F6A3E-5D2C-4F1E-9A7B-3C8D2E1F4A50",
            "0b6f6a3e5d2c4f1e9a7b3c8d2e1f4a50",
            "{0b6f6a3e-5d2c-4f1e-9a7b-3c8d2e1f4a50}",
            "0b6f6a3e-5d2c-4f1e-9a7b-3c8d2e1f4a5g",
            "0b6f6a3e-5d2c-4f1e-9a7b_3c8d2e1f4a50",
        ] {
            assert!(CollectionId::try_from(bad.to_owned()).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn typed_tables_report_extra_and_missing_keys() {
        let present = [("token", true), ("username", false)];
        assert!(check_fields("auth type `bearer`", &present, &["token"], &["token"]).is_ok());
        assert_eq!(
            check_fields("auth type `none`", &present, &[], &[]).unwrap_err(),
            "`token` is not a field of auth type `none`"
        );
        assert_eq!(
            check_fields(
                "auth type `basic`",
                &present,
                &["token", "username"],
                &["username"]
            )
            .unwrap_err(),
            "auth type `basic` needs `username`"
        );
    }
}
