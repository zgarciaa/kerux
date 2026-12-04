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
//! by its display name: renaming or moving one changes its path.

mod assert;
mod auth;
mod request;
mod variables;

use std::collections::BTreeMap;
use std::fmt;

use serde::{Deserialize, Deserializer};

pub use assert::{Assert, AssertValue, HeaderCheck, JsonCheck, JsonType, Number, StatusMatch};
pub use auth::{ApiKeyLocation, Auth, Sensitive};
pub use request::{Body, Method, Param, Part, PartContent, Request};
pub use variables::{SecretRef, Variable, VariableDecls, Variables, is_valid_name};

/// The spec version this build implements: the highest `version` it reads.
pub const SPEC_VERSION: u32 = 1;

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

/// A loaded collection: its file, its tree and its environments. Built by
/// the `Storage` implementation (Phase 1, milestone 5).
#[derive(Clone, Debug, PartialEq)]
pub struct Collection {
    pub file: CollectionFile,
    /// The top level, in display order.
    pub items: Vec<Item>,
    /// By file stem (`ci` for `environments/ci.toml`).
    pub environments: BTreeMap<String, Environment>,
}

/// An entry of a folder or of the top level.
#[derive(Clone, Debug, PartialEq)]
pub enum Item {
    Request(RequestEntry),
    Folder(Folder),
}

/// A request file and its parsed contents.
#[derive(Clone, Debug, PartialEq)]
pub struct RequestEntry {
    /// `create-user.toml`.
    pub file_name: String,
    pub request: Request,
}

/// A folder: its directory, its optional `folder.toml` and its entries.
#[derive(Clone, Debug, PartialEq)]
pub struct Folder {
    /// `users`.
    pub dir_name: String,
    pub file: FolderFile,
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
        match self {
            Item::Request(entry) => entry.file_name.clone(),
            Item::Folder(folder) => format!("{}/", folder.dir_name),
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

    /// Every request with its path, depth first in display order.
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
                }
            }
        }
        let mut out = Vec::new();
        walk(&self.items, "", &mut out);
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
            asserts: Vec::new(),
        }
    }

    fn entry(file_name: &str, request: Request) -> Item {
        Item::Request(RequestEntry {
            file_name: file_name.into(),
            request,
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
            },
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
                            items: vec![entry("purge.toml", request("Purge", Auth::None))],
                        }),
                    ],
                }),
            ],
            environments: BTreeMap::from([(
                "ci".to_owned(),
                Environment {
                    name: "CI".into(),
                    variables: secret,
                },
            )]),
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
    fn debug_of_the_tree_hides_every_credential() {
        let shown = format!("{:?} {:#?}", collection(), collection());
        assert!(!shown.contains("s3cr3t"), "{shown}");
        assert!(shown.contains("***"));
        // A secret declaration holds no value, only where to look for one.
        assert!(shown.contains("CI_TOKEN"));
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
