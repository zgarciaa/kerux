//! The collection of the auth tests (`auth.rs`, `auth_tracing.rs`): every
//! auth type, set on the collection, on folders and on requests, with
//! variables and secrets.
//!
//! ```text
//! collection        bearer {{api_token}}
//! ├── me.toml       inherit → the collection's bearer
//! ├── public.toml   none
//! └── admin/        basic {{user}}-{{role}} / {{admin_password}}
//!     ├── purge.toml        inherit → admin's basic
//!     └── keys/             api_key X-Api-Key: {{api_key}} (header)
//!         ├── list.toml     inherit → the header key
//!         ├── query.toml    api_key in the query
//!         └── literal.toml  bearer with a literal token
//! ```

#![allow(dead_code)]

use std::collections::BTreeMap;
use std::future::Future;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::pin::pin;
use std::sync::Arc;
use std::task::{Context, Poll, Wake, Waker};
use std::thread::{self, Thread};

use kerux_core::model::{
    ApiKeyLocation, Auth, Collection, CollectionFile, CollectionId, Folder, FolderFile, Item,
    Method, Request, RequestEntry, Revision, SPEC_VERSION, SecretRef, Sensitive, Variable,
    Variables,
};
use kerux_core::vars::{OnUnresolved, Scope, SecretError, SecretKey, SecretStore};
use kerux_core::{PreparedRequest, SendOptions, prepare_request};

pub const TOKEN: &str = "s3cr3t-token";
pub const PASSWORD: &str = "s3cr3t-password";
pub const KEY: &str = "s3cr3t-key";
pub const LITERAL: &str = "l1teral-token";
/// `base64("ada-root:s3cr3t-password")`: a credential as much as the
/// password.
pub const BASIC: &str = "YWRhLXJvb3Q6czNjcjN0LXBhc3N3b3Jk";

/// Every request path, with the auth it sends.
pub const PATHS: [&str; 6] = [
    "me.toml",
    "public.toml",
    "admin/purge.toml",
    "admin/keys/list.toml",
    "admin/keys/query.toml",
    "admin/keys/literal.toml",
];

struct Unpark(Thread);

impl Wake for Unpark {
    fn wake(self: Arc<Self>) {
        self.0.unpark();
    }
}

/// Polls a future on this thread: an executor that is not tokio.
pub fn block_on<F: Future>(future: F) -> F::Output {
    let mut future = pin!(future);
    let waker = Waker::from(Arc::new(Unpark(thread::current())));
    let mut cx = Context::from_waker(&waker);
    loop {
        if let Poll::Ready(out) = future.as_mut().poll(&mut cx) {
            return out;
        }
        thread::park();
    }
}

/// The secrets by variable name, as the keychain would give them.
pub struct Secrets;

impl SecretStore for Secrets {
    fn get(&self, key: &SecretKey<'_>, reference: &SecretRef) -> Result<Sensitive, SecretError> {
        match key.name {
            "api_token" => Ok(Sensitive::new(TOKEN)),
            "admin_password" => Ok(Sensitive::new(PASSWORD)),
            "api_key" => Ok(Sensitive::new(KEY)),
            _ => Err(SecretError::missing(key, reference)),
        }
    }
}

fn request(name: &str, auth: Auth) -> Request {
    Request {
        name: name.into(),
        description: None,
        method: Method::try_from("GET".to_owned()).unwrap(),
        url: "{{base_url}}/echo".into(),
        query: Vec::new(),
        headers: Vec::new(),
        variables: Variables::default(),
        auth,
        body: None,
        scripts: Default::default(),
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

fn folder(dir_name: &str, variables: Variables, auth: Auth, items: Vec<Item>) -> Item {
    Item::Folder(Folder {
        dir_name: dir_name.into(),
        file: FolderFile {
            variables,
            auth,
            ..FolderFile::default()
        },
        revision: None,
        items,
    })
}

/// The collection, its `base_url` the server at `base`.
pub fn collection(base: SocketAddr) -> Collection {
    let secret = || Variable::Secret(SecretRef::default());
    let api_key = |location| Auth::ApiKey {
        name: if location == ApiKeyLocation::Header {
            "X-Api-Key".into()
        } else {
            "api_key".into()
        },
        value: Sensitive::new("{{api_key}}"),
        location,
    };
    Collection {
        root: PathBuf::from("test"),
        file: CollectionFile {
            version: SPEC_VERSION,
            id: CollectionId::try_from("0b6f6a3e-5d2c-4f1e-9a7b-3c8d2e1f4a50".to_owned()).unwrap(),
            name: "Auth".into(),
            description: None,
            order: Vec::new(),
            variables: [
                ("base_url", Variable::Value(format!("http://{base}"))),
                ("user", Variable::Value("ada".into())),
                ("api_token", secret()),
                ("admin_password", secret()),
                ("api_key", secret()),
            ]
            .into_iter()
            .collect(),
            auth: Auth::Bearer {
                token: Sensitive::new("{{api_token}}"),
            },
            scripts: Default::default(),
        },
        revision: Revision::of(b""),
        items: vec![
            entry("me.toml", request("Me", Auth::Inherit)),
            entry("public.toml", request("Public", Auth::None)),
            folder(
                "admin",
                [("role", "root")].into_iter().collect(),
                Auth::Basic {
                    username: "{{user}}-{{role}}".into(),
                    password: Sensitive::new("{{admin_password}}"),
                },
                vec![
                    entry("purge.toml", request("Purge", Auth::Inherit)),
                    folder(
                        "keys",
                        Variables::default(),
                        api_key(ApiKeyLocation::Header),
                        vec![
                            entry("list.toml", request("List", Auth::Inherit)),
                            entry(
                                "query.toml",
                                request("Query", api_key(ApiKeyLocation::Query)),
                            ),
                            entry(
                                "literal.toml",
                                request(
                                    "Literal",
                                    Auth::Bearer {
                                        token: Sensitive::new(LITERAL),
                                    },
                                ),
                            ),
                        ],
                    ),
                ],
            ),
        ],
        environments: BTreeMap::new(),
        broken_environments: BTreeMap::new(),
        warnings: Vec::new(),
    }
}

/// The request at `path`, to change it before it is prepared.
pub fn request_mut<'c>(collection: &'c mut Collection, path: &str) -> &'c mut Request {
    let mut items = &mut collection.items;
    let mut parts = path.split('/').peekable();
    while let Some(part) = parts.next() {
        let last = parts.peek().is_none();
        let at = items
            .iter()
            .position(|item| match item {
                Item::Request(entry) => last && entry.file_name == part,
                Item::Folder(folder) => !last && folder.dir_name == part,
                Item::Broken(_) => false,
            })
            .unwrap_or_else(|| panic!("no {path}"));
        match &mut items[at] {
            Item::Request(entry) => return &mut entry.request,
            Item::Folder(folder) => items = &mut folder.items,
            Item::Broken(_) => unreachable!(),
        }
    }
    panic!("no {path}")
}

/// The request at `path` prepared as a run does.
pub fn prepared(collection: &Collection, path: &str) -> PreparedRequest {
    let cli = Variables::default();
    let run = Scope::new(collection, None, &cli).unwrap();
    let (scope, request) = run.for_request(path).unwrap();
    prepare_request(
        &scope,
        request,
        &Secrets,
        OnUnresolved::Error,
        SendOptions::default(),
    )
    .unwrap()
}
