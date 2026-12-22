//! The rules of the commands, against an in-memory storage that logs every
//! file operation. The files themselves (bytes, comments, atomic writes)
//! are tested in `kerux-storage` against `examples/basic`.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use super::*;
use crate::model::{Auth, BrokenEntry, CollectionId, FileError, Method, SPEC_VERSION, Warning};
use crate::storage::OpenError;

/// Files and directories by path, and a log of what was done to them.
#[derive(Default)]
pub(super) struct Fake {
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    files: BTreeMap<String, Revision>,
    dirs: BTreeSet<String>,
    log: Vec<String>,
}

impl Fake {
    pub(super) fn log(&self) -> Vec<String> {
        std::mem::take(&mut self.state.lock().unwrap().log)
    }

    pub(super) fn file(&self, path: &str, revision: Revision) {
        self.state
            .lock()
            .unwrap()
            .files
            .insert(path.to_owned(), revision);
    }

    fn matches(state: &State, path: &str, expect: Expect) -> bool {
        match expect {
            Expect::New => !state.files.contains_key(path),
            Expect::Unchanged(revision) => state.files.get(path) == Some(&revision),
        }
    }
}

impl Storage for Fake {
    fn open(&self, path: &Path) -> Result<Collection, OpenError> {
        Err(OpenError::NotFound {
            path: path.to_owned(),
        })
    }

    fn write(
        &self,
        _root: &Path,
        path: &str,
        file: FileRef<'_>,
        expect: Expect,
    ) -> Result<Revision, WriteError> {
        let mut state = self.state.lock().unwrap();
        if !Fake::matches(&state, path, expect) {
            return Err(match expect {
                Expect::New => WriteError::Exists {
                    path: path.to_owned(),
                },
                Expect::Unchanged(_) => WriteError::Conflict {
                    path: path.to_owned(),
                },
            });
        }
        let revision = Revision::of(format!("{file:?}").as_bytes());
        state.files.insert(path.to_owned(), revision);
        let what = match file {
            FileRef::Collection(file) => format!("order {:?}", file.order),
            FileRef::Folder(file) => format!("name {:?} order {:?}", file.name, file.order),
            FileRef::Request(request) => format!("name {:?}", request.name),
            FileRef::Environment(environment) => format!("name {:?}", environment.name),
        };
        state.log.push(format!("write {path}: {what}"));
        Ok(revision)
    }

    fn check(&self, _root: &Path, path: &str, expect: Expect) -> Result<(), WriteError> {
        let mut state = self.state.lock().unwrap();
        state.log.push(format!("check {path}"));
        if Fake::matches(&state, path, expect) {
            Ok(())
        } else {
            Err(WriteError::Conflict {
                path: path.to_owned(),
            })
        }
    }

    fn rename(&self, _root: &Path, from: &str, to: &str) -> Result<(), WriteError> {
        let mut state = self.state.lock().unwrap();
        if state.files.contains_key(to) || state.dirs.contains(to) {
            return Err(WriteError::Exists {
                path: to.to_owned(),
            });
        }
        let moved: Vec<String> = state
            .files
            .keys()
            .filter(|path| is_under(path, from))
            .cloned()
            .collect();
        for path in moved {
            let revision = state.files.remove(&path).unwrap();
            state
                .files
                .insert(format!("{to}{}", &path[from.len()..]), revision);
        }
        if state.dirs.remove(from) {
            state.dirs.insert(to.to_owned());
        }
        state.log.push(format!("rename {from} -> {to}"));
        Ok(())
    }

    fn create_dir(&self, _root: &Path, path: &str) -> Result<(), WriteError> {
        let mut state = self.state.lock().unwrap();
        if state.dirs.contains(path) || state.files.contains_key(path) {
            return Err(WriteError::Exists {
                path: path.to_owned(),
            });
        }
        state.dirs.insert(path.to_owned());
        state.log.push(format!("mkdir {path}"));
        Ok(())
    }

    fn create_root(&self, root: &Path) -> Result<(), WriteError> {
        if self.state.lock().unwrap().files.is_empty() {
            Ok(())
        } else {
            Err(WriteError::Exists {
                path: root.display().to_string(),
            })
        }
    }
}

impl Trash for Fake {
    fn remove(&self, path: &Path) -> std::io::Result<()> {
        let path = path
            .strip_prefix("root")
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        let mut state = self.state.lock().unwrap();
        state.files.retain(|file, _| !is_under(file, &path));
        state.dirs.retain(|dir| !is_under(dir, &path));
        state.log.push(format!("remove {path}"));
        Ok(())
    }
}

fn request(name: &str) -> Request {
    Request {
        name: name.into(),
        description: None,
        method: Method::try_from("GET".to_owned()).unwrap(),
        url: "http://127.0.0.1:8787/echo".into(),
        query: Vec::new(),
        headers: Vec::new(),
        variables: Default::default(),
        auth: Auth::Inherit,
        body: None,
        scripts: Default::default(),
        asserts: Vec::new(),
    }
}

pub(super) fn rev(path: &str) -> Revision {
    Revision::of(path.as_bytes())
}

fn entry(dir: &str, file_name: &str, name: &str) -> Item {
    Item::Request(RequestEntry {
        file_name: file_name.into(),
        request: request(name),
        revision: rev(&join(dir, file_name)),
    })
}

/// The tree, with the same files in the fake:
///
/// ```text
/// collection.toml   order = ["b.toml", "users/", "a.toml"]
/// a.toml, b.toml
/// users/            folder.toml with order ["log-in.toml", "create-user.toml"]
///   create-user.toml, log-in.toml
///   admin/          no folder.toml, no order
///     purge.toml
/// ```
fn setup() -> (Fake, Collection) {
    let fake = Fake::default();
    let admin = Folder {
        dir_name: "admin".into(),
        file: FolderFile::default(),
        revision: None,
        items: vec![entry("users/admin", "purge.toml", "Purge")],
    };
    let users = Folder {
        dir_name: "users".into(),
        file: FolderFile {
            name: Some("Users".into()),
            order: vec!["log-in.toml".into(), "create-user.toml".into()],
            ..FolderFile::default()
        },
        revision: Some(rev("users/folder.toml")),
        items: vec![
            entry("users", "log-in.toml", "Log in"),
            entry("users", "create-user.toml", "Create user"),
            Item::Folder(admin),
        ],
    };
    let collection = Collection {
        root: PathBuf::from("root"),
        file: CollectionFile {
            version: SPEC_VERSION,
            id: CollectionId::try_from("0b6f6a3e-5d2c-4f1e-9a7b-3c8d2e1f4a50".to_owned()).unwrap(),
            name: "Test".into(),
            description: None,
            order: vec!["b.toml".into(), "users/".into(), "a.toml".into()],
            variables: Default::default(),
            auth: Auth::None,
            scripts: Default::default(),
        },
        revision: rev(COLLECTION_FILE),
        items: vec![
            entry("", "b.toml", "B"),
            Item::Folder(users),
            entry("", "a.toml", "A"),
        ],
        environments: BTreeMap::new(),
        broken_environments: BTreeMap::new(),
        warnings: Vec::new(),
    };
    for path in [
        COLLECTION_FILE,
        "a.toml",
        "b.toml",
        "users/folder.toml",
        "users/create-user.toml",
        "users/log-in.toml",
        "users/admin/purge.toml",
    ] {
        fake.file(path, rev(path));
    }
    fake.state.lock().unwrap().dirs = ["users", "users/admin"].map(String::from).into();
    (fake, collection)
}

fn names(items: &[Item]) -> Vec<String> {
    items.iter().map(Item::order_name).collect()
}

pub(super) fn folder<'c>(collection: &'c Collection, dir: &str) -> &'c Folder {
    let mut items = &collection.items;
    let mut found = None;
    for segment in dir.split('/') {
        found = items.iter().find_map(|item| match item {
            Item::Folder(folder) if folder.dir_name == segment => Some(folder),
            _ => None,
        });
        items = &found.unwrap().items;
    }
    found.unwrap()
}

#[test]
fn a_new_request_is_appended_to_the_order_list() {
    let (fake, mut c) = setup();
    let commands = Commands::new(&fake, &fake);
    let path = commands
        .create_request(&mut c, "users/", request("Find user (by email)"), None)
        .unwrap();
    assert_eq!(path, "users/find-user-by-email.toml");
    assert_eq!(
        fake.log(),
        [
            "write users/find-user-by-email.toml: name \"Find user (by email)\"",
            "write users/folder.toml: name Some(\"Users\") order [\"log-in.toml\", \
             \"create-user.toml\", \"find-user-by-email.toml\"]",
        ]
    );
    let users = folder(&c, "users");
    assert_eq!(
        names(&users.items),
        [
            "log-in.toml",
            "create-user.toml",
            "find-user-by-email.toml",
            "admin/"
        ]
    );
    assert_eq!(
        c.request("users/find-user-by-email.toml").unwrap().name,
        "Find user (by email)"
    );
}

#[test]
fn a_folder_without_order_keeps_sorting_by_name() {
    let (fake, mut c) = setup();
    let commands = Commands::new(&fake, &fake);
    let path = commands
        .create_request(&mut c, "users/admin", request("Archive"), None)
        .unwrap();
    assert_eq!(path, "users/admin/archive.toml");
    // No folder.toml is written: the folder has no `order` to keep.
    assert_eq!(
        fake.log(),
        ["write users/admin/archive.toml: name \"Archive\""]
    );
    assert_eq!(
        names(&folder(&c, "users/admin").items),
        ["archive.toml", "purge.toml"]
    );

    // With an index, the folder gets an `order` and a folder.toml.
    commands
        .create_request(&mut c, "users/admin", request("Zap"), Some(0))
        .unwrap();
    assert_eq!(
        fake.log(),
        [
            "write users/admin/zap.toml: name \"Zap\"",
            "write users/admin/folder.toml: name None order [\"zap.toml\", \"archive.toml\", \
             \"purge.toml\"]",
        ]
    );
    assert_eq!(
        names(&folder(&c, "users/admin").items),
        ["zap.toml", "archive.toml", "purge.toml"]
    );
    assert!(folder(&c, "users/admin").revision.is_some());
}

#[test]
fn colliding_names_get_the_first_free_suffix() {
    let (fake, mut c) = setup();
    // On disk but not in the tree (written after the collection loaded).
    fake.file("users/create-user-2.toml", rev("x"));
    let commands = Commands::new(&fake, &fake);
    let path = commands
        .create_request(&mut c, "users", request("CREATE user"), None)
        .unwrap();
    assert_eq!(path, "users/create-user-3.toml");
    let log = fake.log();
    assert_eq!(
        log[0],
        "write users/create-user-3.toml: name \"CREATE user\""
    );

    let path = commands
        .create_folder(&mut c, "", "Users", Some(1))
        .unwrap();
    assert_eq!(path, "users-2/");
    assert_eq!(
        fake.log(),
        [
            "mkdir users-2",
            "write users-2/folder.toml: name Some(\"Users\") order []",
            "write collection.toml: order [\"b.toml\", \"users-2/\", \"users/\", \"a.toml\"]",
        ]
    );
}

#[test]
fn reorder_writes_the_whole_display_order_once() {
    let (fake, mut c) = setup();
    let commands = Commands::new(&fake, &fake);
    commands.reorder(&mut c, "a.toml", 0).unwrap();
    assert_eq!(
        fake.log(),
        ["write collection.toml: order [\"a.toml\", \"b.toml\", \"users/\"]"]
    );
    assert_eq!(names(&c.items), ["a.toml", "b.toml", "users/"]);
    // Already there, or past the end of a folder whose last entry it is.
    commands.reorder(&mut c, "a.toml", 0).unwrap();
    commands.reorder(&mut c, "users/", 99).unwrap();
    assert!(fake.log().is_empty());

    // A folder with no `order` gets one.
    commands
        .create_request(&mut c, "users/admin", request("Archive"), None)
        .unwrap();
    fake.log();
    commands
        .reorder(&mut c, "users/admin/archive.toml", 5)
        .unwrap();
    assert_eq!(
        fake.log(),
        ["write users/admin/folder.toml: name None order [\"purge.toml\", \"archive.toml\"]"]
    );
}

#[test]
fn rename_writes_the_name_then_renames_the_file_then_the_order() {
    let (fake, mut c) = setup();
    let commands = Commands::new(&fake, &fake);
    let path = commands
        .rename(&mut c, "users/log-in.toml", "Sign in")
        .unwrap();
    assert_eq!(path, "users/sign-in.toml");
    assert_eq!(
        fake.log(),
        [
            "write users/log-in.toml: name \"Sign in\"",
            "rename users/log-in.toml -> users/sign-in.toml",
            "write users/folder.toml: name Some(\"Users\") order [\"sign-in.toml\", \
             \"create-user.toml\"]",
        ]
    );
    assert_eq!(c.request("users/sign-in.toml").unwrap().name, "Sign in");
    assert!(c.request("users/log-in.toml").is_none());

    // Same slug: the file keeps its name. Same name: nothing at all.
    let path = commands
        .rename(&mut c, "users/sign-in.toml", "Sign-in")
        .unwrap();
    assert_eq!(path, "users/sign-in.toml");
    assert_eq!(fake.log(), ["write users/sign-in.toml: name \"Sign-in\""]);
    commands
        .rename(&mut c, "users/sign-in.toml", "Sign-in")
        .unwrap();
    assert!(fake.log().is_empty());

    // A folder: its folder.toml, its directory, the collection's order.
    let path = commands.rename(&mut c, "users/", "People").unwrap();
    assert_eq!(path, "people/");
    assert_eq!(
        fake.log(),
        [
            "write users/folder.toml: name Some(\"People\") order [\"sign-in.toml\", \
             \"create-user.toml\"]",
            "rename users -> people",
            "write collection.toml: order [\"b.toml\", \"people/\", \"a.toml\"]",
        ]
    );
    assert_eq!(c.request("people/admin/purge.toml").unwrap().name, "Purge");
    // A request renamed to a sibling's slug takes a suffix.
    let path = commands
        .rename(&mut c, "people/sign-in.toml", "Create user")
        .unwrap();
    assert_eq!(path, "people/create-user-2.toml");
}

#[test]
fn move_keeps_the_name_and_updates_both_order_lists() {
    let (fake, mut c) = setup();
    let commands = Commands::new(&fake, &fake);
    let path = commands
        .move_to(&mut c, "users/create-user.toml", "", Some(1))
        .unwrap();
    assert_eq!(path, "create-user.toml");
    assert_eq!(
        fake.log(),
        [
            "rename users/create-user.toml -> create-user.toml",
            "write users/folder.toml: name Some(\"Users\") order [\"log-in.toml\"]",
            "write collection.toml: order [\"b.toml\", \"create-user.toml\", \"users/\", \
             \"a.toml\"]",
        ]
    );
    assert_eq!(
        names(&c.items),
        ["b.toml", "create-user.toml", "users/", "a.toml"]
    );

    // Into a folder with a sibling of the same name, and no `order`.
    fake.file("users/admin/b.toml", rev("x"));
    let path = commands
        .move_to(&mut c, "b.toml", "users/admin/", None)
        .unwrap();
    assert_eq!(path, "users/admin/b-2.toml");
    // The fake refused `users/admin/b.toml`, taken on disk, and logged
    // only the rename that happened.
    assert_eq!(
        fake.log(),
        [
            "rename b.toml -> users/admin/b-2.toml",
            "write collection.toml: order [\"create-user.toml\", \"users/\", \"a.toml\"]",
        ]
    );

    // A folder cannot go into itself.
    assert_eq!(
        commands.move_to(&mut c, "users/", "users/admin", None),
        Err(CommandError::IntoItself {
            path: "users/".into()
        })
    );
    assert_eq!(
        commands.move_to(&mut c, "users/", "a.toml", None),
        Err(CommandError::NotAFolder {
            path: "a.toml".into()
        })
    );
    // Within its folder, a move is a reorder.
    let path = commands.move_to(&mut c, "a.toml", "", Some(0)).unwrap();
    assert_eq!(path, "a.toml");
    assert_eq!(
        fake.log(),
        ["write collection.toml: order [\"a.toml\", \"create-user.toml\", \"users/\"]"]
    );
}

#[test]
fn delete_checks_every_loaded_file_first() {
    let (fake, mut c) = setup();
    let commands = Commands::new(&fake, &fake);
    commands.delete(&mut c, "users/").unwrap();
    assert_eq!(
        fake.log(),
        [
            "check users/folder.toml",
            "check users/log-in.toml",
            "check users/create-user.toml",
            "check users/admin/folder.toml",
            "check users/admin/purge.toml",
            "remove users",
            "write collection.toml: order [\"b.toml\", \"a.toml\"]",
        ]
    );
    assert_eq!(names(&c.items), ["b.toml", "a.toml"]);

    // A file edited behind the model's back stops the delete.
    fake.file("a.toml", rev("edited"));
    assert_eq!(
        commands.delete(&mut c, "a.toml"),
        Err(CommandError::Conflict {
            path: "a.toml".into()
        })
    );
    assert_eq!(fake.log(), ["check a.toml"]);
    assert_eq!(names(&c.items), ["b.toml", "a.toml"]);
}

#[test]
fn saving_writes_only_changes_and_refuses_conflicts() {
    let (fake, mut c) = setup();
    let commands = Commands::new(&fake, &fake);
    commands
        .save_request(&mut c, "a.toml", request("A"))
        .unwrap();
    assert!(fake.log().is_empty());

    let mut changed = request("A");
    changed.url = "http://127.0.0.1:8787/json/10".into();
    commands
        .save_request(&mut c, "a.toml", changed.clone())
        .unwrap();
    assert_eq!(fake.log(), ["write a.toml: name \"A\""]);
    assert_eq!(c.request("a.toml"), Some(&changed));

    fake.file("b.toml", rev("edited"));
    assert_eq!(
        commands.save_request(&mut c, "b.toml", changed),
        Err(CommandError::Conflict {
            path: "b.toml".into()
        })
    );
    assert_eq!(
        c.request("b.toml").unwrap().url,
        "http://127.0.0.1:8787/echo"
    );

    let mut file = c.file.clone();
    file.id = CollectionId::try_from("11111111-2222-4333-8444-555555555555".to_owned()).unwrap();
    assert_eq!(
        commands.save_collection(&mut c, file),
        Err(CommandError::Immutable { key: "id" })
    );
}

#[test]
fn stale_order_names_are_dropped_when_the_list_is_written() {
    let (fake, mut c) = setup();
    c.file.order.insert(0, "gone.toml".into());
    c.file.order.push("b.toml".into());
    let commands = Commands::new(&fake, &fake);
    commands
        .create_request(&mut c, "", request("C"), None)
        .unwrap();
    assert_eq!(
        fake.log(),
        [
            "write c.toml: name \"C\"",
            "write collection.toml: order [\"b.toml\", \"users/\", \"a.toml\", \"c.toml\"]",
        ]
    );
}

#[test]
fn broken_entries_can_move_and_be_deleted_but_not_renamed() {
    let (fake, mut c) = setup();
    c.items.push(Item::Broken(BrokenEntry {
        kind: EntryKind::Request,
        name: "bad.toml".into(),
        error: FileError::new("bad.toml", "expected `=`"),
        revision: Some(rev("bad.toml")),
    }));
    c.warnings
        .push(Warning::new("users/log-in.toml", "absolute path"));
    fake.file("bad.toml", rev("bad.toml"));
    let commands = Commands::new(&fake, &fake);
    assert_eq!(
        commands.rename(&mut c, "bad.toml", "Good"),
        Err(CommandError::Broken {
            path: "bad.toml".into()
        })
    );
    assert_eq!(
        commands.save_request(&mut c, "bad.toml", request("X")),
        Err(CommandError::Broken {
            path: "bad.toml".into()
        })
    );
    let path = commands.move_to(&mut c, "bad.toml", "users", None).unwrap();
    assert_eq!(path, "users/bad.toml");
    let users = folder(&c, "users");
    let Some(Item::Broken(broken)) = users.items.iter().find(|i| i.disk_name() == "bad.toml")
    else {
        panic!("bad.toml moved")
    };
    assert_eq!(broken.error.path, "users/bad.toml");
    fake.log();

    // Warnings follow their files.
    commands.rename(&mut c, "users/", "People").unwrap();
    assert_eq!(c.warnings[0].path, "people/log-in.toml");
    commands.delete(&mut c, "people/bad.toml").unwrap();
    assert!(fake.log().contains(&"check people/bad.toml".to_owned()));
    commands.delete(&mut c, "people").unwrap();
    assert!(c.warnings.is_empty());
}

#[test]
fn saving_refreshes_the_plain_text_warnings() {
    let (fake, mut c) = setup();
    let commands = Commands::new(&fake, &fake);
    let bearer = |token: &str| Auth::Bearer {
        token: Sensitive::new(token),
    };
    for (token, expected) in [
        (
            "hunter2",
            &["collection.toml", "users/folder.toml", "users/log-in.toml"][..],
        ),
        ("{{token}}", &[]),
    ] {
        let mut file = c.file.clone();
        file.auth = bearer(token);
        commands.save_collection(&mut c, file).unwrap();
        let mut file = folder(&c, "users").file.clone();
        file.auth = bearer(token);
        commands.save_folder(&mut c, "users/", file).unwrap();
        let mut file = c.request("users/log-in.toml").unwrap().clone();
        file.auth = bearer(token);
        commands
            .save_request(&mut c, "users/log-in.toml", file)
            .unwrap();
        let paths: Vec<&str> = c.warnings.iter().map(|w| w.path.as_str()).collect();
        assert_eq!(paths, expected);
    }
}

#[test]
fn names_and_paths_are_checked() {
    let (fake, mut c) = setup();
    let commands = Commands::new(&fake, &fake);
    assert_eq!(
        commands.create_request(&mut c, "", request("  "), None),
        Err(CommandError::EmptyName)
    );
    assert_eq!(
        commands.create_folder(&mut c, "nope", "X", None),
        Err(CommandError::NotFound {
            path: "nope/".into()
        })
    );
    assert_eq!(
        commands.rename(&mut c, "users/nope.toml", "X"),
        Err(CommandError::NotFound {
            path: "users/nope.toml".into()
        })
    );
    assert!(fake.log().is_empty());
}

pub(super) mod secrets {
    use super::*;
    use crate::model::{Environment, EnvironmentEntry, SecretRef, Sensitive, Variable};
    use crate::vars::{Keychain, MemoryKeychain, SecretKey};

    /// `setup()` with `api_key = "plain"` in the collection file and an
    /// environment `ci` that declares `token` as a secret mapped to `CI_TOKEN`.
    pub(in crate::commands) fn with_variables() -> (Fake, Collection) {
        let (fake, mut c) = setup();
        c.file
            .variables
            .insert("api_key", Variable::Value("plain".into()));
        let ci = Environment {
            name: "CI".into(),
            variables: [(
                "token",
                Variable::Secret(SecretRef {
                    env: Some("CI_TOKEN".into()),
                }),
            )]
            .into_iter()
            .collect(),
        };
        let path = "environments/ci.toml";
        fake.file(path, rev(path));
        c.environments.insert(
            "ci".into(),
            EnvironmentEntry {
                file: ci,
                revision: rev(path),
            },
        );
        (fake, c)
    }

    fn kept(keychain: &MemoryKeychain, c: &Collection, env: Option<&str>, name: &str) -> String {
        let key = SecretKey {
            collection: &c.file.id,
            environment: env,
            name,
        };
        keychain
            .get(&key)
            .unwrap()
            .map(|value| value.expose().to_owned())
            .unwrap_or_default()
    }

    #[test]
    fn a_plain_value_becomes_a_declaration_and_the_value_goes_to_the_keychain() {
        let (fake, mut c) = with_variables();
        let keychain = MemoryKeychain::default();
        let commands = Commands::new(&fake, &fake);
        commands
            .set_secret(
                &mut c,
                None,
                "api_key",
                &Sensitive::new("s3cr3t"),
                &keychain,
            )
            .unwrap();
        assert_eq!(kept(&keychain, &c, None, "api_key"), "s3cr3t");
        assert_eq!(
            c.file.variables.get("api_key"),
            Some(&Variable::Secret(SecretRef::default()))
        );
        assert_eq!(
            fake.log(),
            ["write collection.toml: order [\"b.toml\", \"users/\", \"a.toml\"]"]
        );

        // A declared secret: only the keychain changes.
        commands
            .set_secret(&mut c, None, "api_key", &Sensitive::new("n3w"), &keychain)
            .unwrap();
        assert_eq!(kept(&keychain, &c, None, "api_key"), "n3w");
        assert!(fake.log().is_empty());
    }

    #[test]
    fn an_environment_secret_keeps_its_env_mapping() {
        let (fake, mut c) = with_variables();
        let keychain = MemoryKeychain::default();
        let commands = Commands::new(&fake, &fake);
        commands
            .set_secret(
                &mut c,
                Some("ci"),
                "token",
                &Sensitive::new("t0k3n"),
                &keychain,
            )
            .unwrap();
        assert!(fake.log().is_empty());
        assert_eq!(kept(&keychain, &c, Some("ci"), "token"), "t0k3n");
        assert_eq!(kept(&keychain, &c, None, "token"), "");

        // A new secret is declared in the environment file.
        let before = c.environments["ci"].revision;
        commands
            .set_secret(
                &mut c,
                Some("ci"),
                "password",
                &Sensitive::new("pw"),
                &keychain,
            )
            .unwrap();
        assert_eq!(fake.log(), ["write environments/ci.toml: name \"CI\""]);
        let ci = &c.environments["ci"];
        assert_ne!(ci.revision, before);
        assert_eq!(
            ci.file.variables.get("password"),
            Some(&Variable::Secret(SecretRef::default()))
        );
        assert_eq!(
            ci.file.variables.get("token"),
            Some(&Variable::Secret(SecretRef {
                env: Some("CI_TOKEN".into())
            }))
        );
    }

    #[test]
    fn nothing_is_written_when_the_keychain_refuses() {
        let (fake, mut c) = with_variables();
        let keychain = MemoryKeychain {
            fail: Some("the keychain is locked".into()),
            ..MemoryKeychain::default()
        };
        let err = Commands::new(&fake, &fake)
            .set_secret(
                &mut c,
                None,
                "api_key",
                &Sensitive::new("s3cr3t"),
                &keychain,
            )
            .unwrap_err();
        assert_eq!(err.to_string(), "keychain: the keychain is locked");
        assert!(fake.log().is_empty());
        assert_eq!(
            c.file.variables.get("api_key"),
            Some(&Variable::Value("plain".into()))
        );
    }

    #[test]
    fn bad_names_and_unknown_environments_are_refused() {
        let (fake, mut c) = with_variables();
        let keychain = MemoryKeychain::default();
        let commands = Commands::new(&fake, &fake);
        let value = Sensitive::new("s3cr3t");
        assert_eq!(
            commands.set_secret(&mut c, None, "a b", &value, &keychain),
            Err(CommandError::InvalidName { name: "a b".into() })
        );
        assert_eq!(
            commands.set_secret(&mut c, Some("prod"), "token", &value, &keychain),
            Err(CommandError::NotFound {
                path: "environments/prod.toml".into()
            })
        );
        assert!(keychain.entries.lock().unwrap().is_empty());
        assert!(fake.log().is_empty());
    }

    #[test]
    fn forgetting_a_secret_keeps_its_declaration() {
        let (fake, mut c) = with_variables();
        let keychain = MemoryKeychain::default();
        let commands = Commands::new(&fake, &fake);
        commands
            .set_secret(
                &mut c,
                Some("ci"),
                "token",
                &Sensitive::new("t0k3n"),
                &keychain,
            )
            .unwrap();
        assert!(
            commands
                .forget_secret(&c, Some("ci"), "token", &keychain)
                .unwrap()
        );
        assert!(
            !commands
                .forget_secret(&c, Some("ci"), "token", &keychain)
                .unwrap()
        );
        assert_eq!(kept(&keychain, &c, Some("ci"), "token"), "");
        assert!(matches!(
            c.environments["ci"].file.variables.get("token"),
            Some(Variable::Secret(_))
        ));
        assert!(fake.log().is_empty());
    }

    #[test]
    fn a_saved_environment_refuses_a_changed_file() {
        let (fake, mut c) = with_variables();
        fake.file("environments/ci.toml", rev("edited by hand"));
        let mut file = c.environments["ci"].file.clone();
        file.name = "Continuous".into();
        assert_eq!(
            Commands::new(&fake, &fake).save_environment(&mut c, "ci", file),
            Err(CommandError::Conflict {
                path: "environments/ci.toml".into()
            })
        );
        assert_eq!(c.environments["ci"].file.name, "CI");
    }

    fn bearer(token: &str) -> Auth {
        Auth::Bearer {
            token: Sensitive::new(token),
        }
    }

    fn with_auth(name: &str, auth: Auth) -> Request {
        Request {
            auth,
            ..request(name)
        }
    }

    /// Every secret the keychain has, as `environment/name = value`.
    pub(in crate::commands) fn all_keys(keychain: &MemoryKeychain) -> Vec<String> {
        let entries = keychain.entries.lock().unwrap();
        entries
            .iter()
            .map(|((_, environment, name), value)| {
                format!("{environment}/{name} = {}", value.expose())
            })
            .collect()
    }

    /// Every secret the keychain has, as `name = value`.
    fn all(keychain: &MemoryKeychain) -> Vec<String> {
        keychain
            .entries
            .lock()
            .unwrap()
            .iter()
            .map(|((_, _, name), value)| format!("{name} = {}", value.expose()))
            .collect()
    }

    #[test]
    fn a_typed_credential_becomes_a_secret_of_the_collection() {
        let (fake, mut c) = with_variables();
        let keychain = MemoryKeychain::default();
        let commands = Commands::new(&fake, &fake);
        commands
            .save_edited_request(
                &mut c,
                "a.toml",
                with_auth("A", bearer("s3cr3t")),
                &keychain,
            )
            .unwrap();
        // `token` is the environment's, which would hide the collection's.
        assert_eq!(all(&keychain), ["token_2 = s3cr3t"]);
        assert_eq!(c.request("a.toml").unwrap().auth, bearer("{{token_2}}"));
        assert_eq!(
            c.file.variables.get("token_2"),
            Some(&Variable::Secret(SecretRef::default()))
        );
        let collection = "write collection.toml: order [\"b.toml\", \"users/\", \"a.toml\"]";
        assert_eq!(
            fake.log(),
            [
                "check a.toml",
                "check collection.toml",
                collection,
                "write a.toml: name \"A\"",
            ]
        );
        assert!(c.warnings.is_empty());

        // A reference is written as it is; so is an auth that did not
        // change, whatever its file has.
        commands
            .save_edited_request(
                &mut c,
                "b.toml",
                with_auth("B", bearer("{{api_key}}")),
                &keychain,
            )
            .unwrap();
        commands
            .save_request(&mut c, "a.toml", with_auth("A", bearer("by-hand")))
            .unwrap();
        fake.log();
        let mut edited = with_auth("A", bearer("by-hand"));
        edited.url = "https://a.test".into();
        commands
            .save_edited_request(&mut c, "a.toml", edited, &keychain)
            .unwrap();
        assert_eq!(c.request("a.toml").unwrap().auth, bearer("by-hand"));
        assert_eq!(all(&keychain), ["token_2 = s3cr3t"]);
        assert_eq!(fake.log(), ["write a.toml: name \"A\""]);
    }

    #[test]
    fn credentials_are_named_after_their_field_and_kept_as_they_are_sent() {
        let (fake, mut c) = setup();
        let keychain = MemoryKeychain::default();
        let commands = Commands::new(&fake, &fake);
        let mut create = |name: &str, auth: Auth| {
            let path = commands
                .create_edited_request(&mut c, "users/", with_auth(name, auth), &keychain)
                .unwrap();
            c.request(&path).unwrap().auth.clone()
        };
        let basic = |password: &str| Auth::Basic {
            username: "ada".into(),
            password: Sensitive::new(password),
        };
        let key = |value: &str| Auth::ApiKey {
            name: "X-Api-Key".into(),
            value: Sensitive::new(value),
            location: crate::model::ApiKeyLocation::Header,
        };
        assert_eq!(create("P", basic("!!!")), basic("{{password}}"));
        assert_eq!(create("Q", basic(r"a\{{b}}")), basic("{{password_2}}"));
        assert_eq!(create("K", key("k3y")), key("{{x_api_key}}"));
        assert_eq!(
            create("M", key("k3y-{{password}}")),
            key("{{x_api_key_2}}{{password}}")
        );
        assert_eq!(create("N", bearer("")), bearer(""));
        assert_eq!(create("I", Auth::Inherit), Auth::Inherit);
        assert_eq!(
            all(&keychain),
            [
                "password = !!!",
                "password_2 = a{{b}}",
                "x_api_key = k3y",
                "x_api_key_2 = k3y-",
            ]
        );
    }

    #[test]
    fn a_value_the_keychain_has_is_not_replaced() {
        let (fake, mut c) = setup();
        let keychain = MemoryKeychain::default();
        // Declared in another branch of the same repo.
        let key = SecretKey {
            collection: &c.file.id.clone(),
            environment: None,
            name: "token",
        };
        keychain.set(&key, &Sensitive::new("theirs")).unwrap();
        let commands = Commands::new(&fake, &fake);
        for (path, token, name) in [
            ("a.toml", "mine", "{{token_2}}"),
            ("b.toml", "theirs", "{{token}}"),
        ] {
            commands
                .save_edited_request(&mut c, path, with_auth("A", bearer(token)), &keychain)
                .unwrap();
            assert_eq!(c.request(path).unwrap().auth, bearer(name));
        }
        assert_eq!(all(&keychain), ["token = theirs", "token_2 = mine"]);
    }

    #[test]
    fn a_folder_and_the_collection_get_an_auth() {
        let (fake, mut c) = setup();
        let keychain = MemoryKeychain::default();
        let commands = Commands::new(&fake, &fake);
        let none = Auth::Inherit;
        commands
            .save_auth(&mut c, "users/admin/", &none, bearer("one"), &keychain)
            .unwrap();
        assert_eq!(folder(&c, "users/admin").file.auth, bearer("{{token}}"));
        commands
            .save_auth(&mut c, "", &Auth::None, bearer("two"), &keychain)
            .unwrap();
        assert_eq!(c.file.auth, bearer("{{token_2}}"));
        assert_eq!(all(&keychain), ["token = one", "token_2 = two"]);
        // The collection has nothing to inherit from.
        let was = c.file.auth.clone();
        commands
            .save_auth(&mut c, "", &was, Auth::Inherit, &keychain)
            .unwrap();
        assert_eq!(c.file.auth, Auth::None);
        // Someone else set another auth since the editor opened.
        fake.log();
        assert!(matches!(
            commands.save_auth(&mut c, "users/admin", &none, Auth::None, &keychain),
            Err(CommandError::Conflict { path }) if path == "users/admin/folder.toml"
        ));
        assert!(fake.log().is_empty());
    }

    #[test]
    fn a_credential_is_kept_only_if_its_files_can_be_written() {
        for changed in ["a.toml", COLLECTION_FILE] {
            let (fake, mut c) = setup();
            fake.file(changed, Revision::of(b"theirs"));
            let keychain = MemoryKeychain::default();
            let result = Commands::new(&fake, &fake).save_edited_request(
                &mut c,
                "a.toml",
                with_auth("A", bearer("s3cr3t")),
                &keychain,
            );
            assert!(matches!(result, Err(CommandError::Conflict { path }) if path == changed));
            assert!(all(&keychain).is_empty());
        }
        let (fake, mut c) = setup();
        let keychain = MemoryKeychain {
            fail: Some("locked".into()),
            ..MemoryKeychain::default()
        };
        let result = Commands::new(&fake, &fake).save_edited_request(
            &mut c,
            "a.toml",
            with_auth("A", bearer("s3cr3t")),
            &keychain,
        );
        let message = result.unwrap_err().to_string();
        assert!(message.contains("locked") && !message.contains("s3cr3t"));
        assert!(!fake.log().iter().any(|line| line.starts_with("write")));
    }
}
