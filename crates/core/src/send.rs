//! Sending one request from an editor: a [`SendPlace`] is what the request
//! needs of the collection it is in (its folders, the active environment,
//! the cookie jar), small and owned, so that the request is prepared off the
//! UI thread, where its secrets are read.
//!
//! The request itself is the editor's, saved or not. It resolves as
//! [`Run`](crate::Run) would resolve it once saved.

use std::collections::BTreeMap;
use std::error::Error;
use std::fmt;
use std::path::PathBuf;

use crate::cookie::CookieJar;
use crate::http::{PreparedRequest, SendOptions};
use crate::model::{
    Auth, Collection, CollectionFile, CollectionId, EntryKind, FileError, Folder, Item, Request,
    RequestEntry, Revision, SPEC_VERSION, Scripts, VariableDecls, Variables,
};
use crate::prepare::prepare_request;
use crate::vars::{OnUnresolved, ResolveError, Scope, SecretStore, UnknownEnvironment};
use crate::view::editor::for_saving;

/// The name the request has in [`SendPlace`]'s copy of its folder. It is
/// alone there.
const FILE_NAME: &str = "request.toml";

/// Where a request is sent from.
#[derive(Clone, Debug)]
pub struct SendPlace {
    /// The collection with only what the request sees: the folders it is in,
    /// without their other entries, and the active environment.
    collection: Collection,
    /// The request's folder, `users/admin/`; empty at the top level.
    dir: String,
    environment: Option<String>,
    /// Why nothing can be sent from here.
    blocked: Option<NotSent>,
    cookies: CookieJar,
}

/// Why a request was not sent. Messages never hold a secret.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NotSent {
    /// The environment chosen is not in the collection any more.
    UnknownEnvironment(UnknownEnvironment),
    /// The environment chosen, or a folder the request is in, does not
    /// load: without it, variables and auth would have the wrong values.
    Broken(FileError),
    /// A variable or a secret has no value.
    Unresolved(ResolveError),
}

impl fmt::Display for NotSent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            NotSent::UnknownEnvironment(error) => error.fmt(f),
            NotSent::Broken(error) => error.fmt(f),
            NotSent::Unresolved(error) => error.fmt(f),
        }
    }
}

impl Error for NotSent {}

impl Default for SendPlace {
    /// Outside any collection: no variables, no auth to inherit, and a
    /// cookie jar of its own.
    fn default() -> Self {
        SendPlace {
            collection: Collection {
                root: PathBuf::new(),
                file: CollectionFile {
                    version: SPEC_VERSION,
                    id: CollectionId::random(),
                    name: String::new(),
                    description: None,
                    order: Vec::new(),
                    variables: VariableDecls::default(),
                    auth: Auth::None,
                    scripts: Scripts::default(),
                },
                revision: Revision::of(b""),
                items: Vec::new(),
                environments: BTreeMap::new(),
                broken_environments: BTreeMap::new(),
                warnings: Vec::new(),
            },
            dir: String::new(),
            environment: None,
            blocked: None,
            cookies: CookieJar::new(),
        }
    }
}

impl SendPlace {
    /// The place of the request at `path` of `collection`, or of an unsaved
    /// one (`None`: the top level). `environment` is the one chosen, by file
    /// stem. A folder of `path` that is gone counts as not there: the
    /// request is the editor's, whatever happened to its file.
    pub fn new(
        collection: &Collection,
        path: Option<&str>,
        environment: Option<&str>,
        cookies: CookieJar,
    ) -> Self {
        let mut blocked = None;
        let mut environments = BTreeMap::new();
        if let Some(stem) = environment {
            if let Some(entry) = collection.environments.get(stem) {
                environments.insert(stem.to_owned(), entry.clone());
            } else if let Some(error) = collection.broken_environments.get(stem) {
                blocked = Some(NotSent::Broken(error.clone()));
            } else {
                blocked = Some(NotSent::UnknownEnvironment(UnknownEnvironment {
                    name: stem.to_owned(),
                    available: collection.environments.keys().cloned().collect(),
                }));
            }
        }

        let mut folders = Vec::new();
        let mut items = &collection.items;
        let parents = path.and_then(|path| path.rsplit_once('/'));
        for part in parents.iter().flat_map(|(dir, _)| dir.split('/')) {
            let found = items
                .iter()
                .find(|item| item.kind() == EntryKind::Folder && item.disk_name() == part);
            match found {
                Some(Item::Folder(folder)) => {
                    folders.push(folder);
                    items = &folder.items;
                }
                Some(Item::Broken(entry)) => {
                    blocked.get_or_insert(NotSent::Broken(entry.error.clone()));
                    break;
                }
                _ => break,
            }
        }
        let dir = folders
            .iter()
            .map(|folder| format!("{}/", folder.dir_name))
            .collect();
        let items = folders.into_iter().rev().fold(Vec::new(), |items, folder| {
            vec![Item::Folder(Folder {
                dir_name: folder.dir_name.clone(),
                file: folder.file.clone(),
                revision: None,
                items,
            })]
        });
        SendPlace {
            collection: Collection {
                root: collection.root.clone(),
                file: collection.file.clone(),
                revision: collection.revision,
                items,
                environments,
                broken_environments: BTreeMap::new(),
                warnings: Vec::new(),
            },
            dir,
            environment: environment.map(str::to_owned),
            blocked,
            cookies,
        }
    }

    /// Prepares the editor's `request` to be sent with `options` and this
    /// place's cookies. Rows never filled are left out, and so are the
    /// spaces around the URL. It reads secrets, which can take long or ask
    /// the user: not for the UI thread.
    pub fn prepare(
        &self,
        request: Request,
        secrets: &dyn SecretStore,
        options: SendOptions,
    ) -> Result<PreparedRequest, NotSent> {
        if let Some(why) = &self.blocked {
            return Err(why.clone());
        }
        let mut request = for_saving(request);
        request.url = request.url.trim().to_owned();
        let mut collection = self.collection.clone();
        innermost(&mut collection.items).push(Item::Request(RequestEntry {
            file_name: FILE_NAME.to_owned(),
            request,
            revision: Revision::of(b""),
        }));
        let variables = Variables::default();
        let (scope, request) = Scope::new(&collection, self.environment.as_deref(), &variables)
            .map_err(NotSent::UnknownEnvironment)?
            .for_request(&format!("{}{FILE_NAME}", self.dir))
            .expect("the request was just put there");
        let options = SendOptions {
            cookies: Some(self.cookies.clone()),
            ..options
        };
        prepare_request(&scope, request, secrets, OnUnresolved::Error, options)
            .map_err(NotSent::Unresolved)
    }
}

/// The entries of the innermost folder: each holds only the next one.
fn innermost(items: &mut Vec<Item>) -> &mut Vec<Item> {
    if !matches!(items.first(), Some(Item::Folder(_))) {
        return items;
    }
    match items.first_mut() {
        Some(Item::Folder(folder)) => innermost(&mut folder.items),
        _ => unreachable!("checked above"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Body, EnvironmentEntry, Param, SecretRef, Sensitive, Variable};
    use crate::vars::{NoSecrets, SecretError, SecretKey};
    use crate::view::tree::tests::{broken, collection, entry, folder, request};

    /// Every secret's value is its key.
    struct Named;

    impl SecretStore for Named {
        fn get(&self, key: &SecretKey<'_>, _: &SecretRef) -> Result<Sensitive, SecretError> {
            let environment = key.environment.unwrap_or("-");
            Ok(Sensitive::new(format!("{environment}/{}", key.name)))
        }
    }

    fn variables(list: &[(&str, &str)]) -> Variables {
        list.iter().copied().collect()
    }

    /// `users/admin/purge.toml`; `users/` sets `who` and an auth with the
    /// environment's secret; the environments `ci` and `old`, which is
    /// broken.
    fn sample() -> Collection {
        let mut admin = folder(
            "admin",
            None,
            vec![entry("purge.toml", request("Purge", "GET", "/"), b"p")],
        );
        if let Item::Folder(folder) = &mut admin {
            folder.file.variables = variables(&[("who", "admin")]);
        }
        let mut users = folder("users", None, vec![admin]);
        if let Item::Folder(folder) = &mut users {
            folder.file.variables = variables(&[("who", "user"), ("base", "http://a.test")]);
            folder.file.auth = Auth::Bearer {
                token: Sensitive::new("{{token}}"),
            };
        }
        let mut collection = collection(vec![
            users,
            broken(EntryKind::Folder, "bad", "bad/folder.toml"),
        ]);
        let mut declared = VariableDecls::default();
        declared.insert("token", Variable::Secret(SecretRef { env: None }));
        collection.environments.insert(
            "ci".into(),
            EnvironmentEntry {
                file: crate::model::Environment {
                    name: "CI".into(),
                    variables: declared,
                },
                revision: Revision::of(b""),
            },
        );
        collection.broken_environments.insert(
            "old".into(),
            FileError {
                path: "environments/old.toml".into(),
                position: None,
                message: "expected `=`".into(),
            },
        );
        collection
    }

    fn place(path: Option<&str>, environment: Option<&str>) -> SendPlace {
        SendPlace::new(&sample(), path, environment, CookieJar::new())
    }

    #[test]
    fn an_edited_request_resolves_where_it_is() {
        let mut edited = request("Purge", "DELETE", " {{base}}/{{who}} ");
        edited.headers = vec![Param::new("X-Who", "{{who}}"), Param::new("", "")];
        let jar = CookieJar::new();
        let place = SendPlace::new(
            &sample(),
            Some("users/admin/purge.toml"),
            Some("ci"),
            jar.clone(),
        );
        let sent = place
            .prepare(edited, &Named, SendOptions::default())
            .unwrap();
        assert_eq!(
            (sent.method.as_str(), sent.url.as_str()),
            ("DELETE", "http://a.test/admin")
        );
        assert_eq!(
            sent.headers,
            [
                ("X-Who".to_owned(), "admin".to_owned()),
                ("Authorization".to_owned(), "Bearer ci/token".to_owned()),
            ]
        );
        assert_eq!(sent.options.cookies, Some(jar));
        assert_eq!(sent.options.timeout, SendOptions::default().timeout);
        assert!(!format!("{sent:?}").contains("ci/token"));
    }

    #[test]
    fn the_requests_own_variables_come_first() {
        let mut edited = request("Purge", "GET", "{{base}}/{{who}}");
        edited.variables = variables(&[("who", "me")]);
        let place = place(Some("users/admin/purge.toml"), Some("ci"));
        let sent = place
            .prepare(edited, &Named, SendOptions::default())
            .unwrap();
        assert_eq!(sent.url, "http://a.test/me");
    }

    #[test]
    fn an_unsaved_request_is_at_the_top_level() {
        let mut edited = request("", "GET", "http://b.test/");
        edited.body = Some(Body::File {
            path: "files/a.bin".into(),
            content_type: None,
        });
        // `users/` sets the auth: not for this one.
        let sent = place(None, Some("ci"))
            .prepare(edited.clone(), &NoSecrets, SendOptions::default())
            .unwrap();
        assert!(sent.headers.iter().all(|(name, _)| name != "Authorization"));
        let files: Vec<_> = sent.body.files().collect();
        assert_eq!(files, [std::path::Path::new("c").join("files/a.bin")]);

        // And without a collection.
        let sent = SendPlace::default()
            .prepare(edited, &NoSecrets, SendOptions::default())
            .unwrap();
        assert_eq!(sent.url, "http://b.test/");
    }

    #[test]
    fn what_has_no_value_is_named() {
        let send = |path, environment, url: &str| {
            place(path, environment)
                .prepare(request("", "GET", url), &NoSecrets, SendOptions::default())
                .unwrap_err()
                .to_string()
        };
        let path = Some("users/admin/purge.toml");
        assert_eq!(
            send(None, None, "{{nope}}/"),
            "unresolved variable: `nope` in the URL"
        );
        // The folder's auth needs the environment.
        assert!(send(path, None, "{{base}}").contains("`token`"));
        let missing = send(path, Some("ci"), "{{base}}");
        assert!(
            missing.starts_with("secret `token` of environment `ci` has no value"),
            "{missing}"
        );
    }

    #[test]
    fn nothing_is_sent_without_a_file_it_depends_on() {
        let send = |path, environment| {
            place(path, environment)
                .prepare(
                    request("", "GET", "http://b.test/"),
                    &Named,
                    SendOptions::default(),
                )
                .map(|_| ())
        };
        assert!(matches!(
            send(Some("bad/a.toml"), None),
            Err(NotSent::Broken(error)) if error.path == "bad/folder.toml"
        ));
        assert!(matches!(
            send(None, Some("old")),
            Err(NotSent::Broken(error)) if error.path == "environments/old.toml"
        ));
        assert!(matches!(
            send(None, Some("gone")),
            Err(NotSent::UnknownEnvironment(error)) if error.name == "gone"
        ));
        // The file of the request is gone, and its folder with it.
        assert_eq!(send(Some("gone/a.toml"), None), Ok(()));
    }
}
