//! Golden files for the `core` commands (Phase 1, milestone 6): each one,
//! run on a copy of `examples/basic`, produces exactly the expected tree
//! and bytes. `tests/golden/<case>/` holds the files the command creates or
//! changes; every other file must be byte-identical to `examples/basic`,
//! and the files a case removes are listed in it.
//!
//! After a deliberate change, regenerate the golden files with
//! `KERUX_BLESS=1 cargo test -p kerux-storage --test commands` and review
//! the diff.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use kerux_core::model::{
    Assert, Auth, Body, Collection, Item, Param, Request, SecretRef, Sensitive, StatusMatch,
    Variable,
};
use kerux_core::vars::{Keychain, KeychainError, SecretKey};
use kerux_core::{Commands, EditedVariables, Storage, VariablesPlace};
use kerux_storage::{FolderStorage, Permanent};

fn basic() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/basic")
}

fn golden(case: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/golden")
        .join(case)
}

fn copy_dir(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_dir(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), target).unwrap();
        }
    }
}

/// Every file under `dir`, by path with `/`, with its bytes.
fn snapshot(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    fn walk(dir: &Path, prefix: &str, out: &mut BTreeMap<String, Vec<u8>>) {
        for entry in fs::read_dir(dir).unwrap() {
            let entry = entry.unwrap();
            let name = entry.file_name().to_string_lossy().into_owned();
            let path = format!("{prefix}{name}");
            if entry.file_type().unwrap().is_dir() {
                walk(&entry.path(), &format!("{path}/"), out);
            } else {
                out.insert(path, fs::read(entry.path()).unwrap());
            }
        }
    }
    let mut out = BTreeMap::new();
    if dir.exists() {
        walk(dir, "", &mut out);
    }
    out
}

/// Runs `command` on a fresh copy of `examples/basic` and checks the tree
/// against the golden files of `case`; `removed` are the files it deletes.
/// Returns the collection reloaded from disk, which must equal the one the
/// command left in memory.
fn check(
    case: &str,
    removed: &[&str],
    command: impl FnOnce(&Commands<'_>, &mut Collection),
) -> Collection {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("commands")
        .join(case);
    if dir.exists() {
        fs::remove_dir_all(&dir).unwrap();
    }
    copy_dir(&basic(), &dir);
    let mut collection = FolderStorage.open(&dir).unwrap();
    let commands = Commands::new(&FolderStorage, &Permanent);
    command(&commands, &mut collection);

    let before = snapshot(&basic());
    let after = snapshot(&dir);
    let golden_dir = golden(case);
    if std::env::var_os("KERUX_BLESS").is_some() {
        if golden_dir.exists() {
            fs::remove_dir_all(&golden_dir).unwrap();
        }
        for (path, bytes) in &after {
            if before.get(path) != Some(bytes) {
                let target = golden_dir.join(path);
                fs::create_dir_all(target.parent().unwrap()).unwrap();
                fs::write(target, bytes).unwrap();
            }
        }
    }
    let changed = snapshot(&golden_dir);
    assert!(!changed.is_empty(), "{case}: no golden files");
    let mut expected = before.clone();
    for path in removed {
        assert!(
            expected.remove(*path).is_some(),
            "{case}: {path} is not in examples/basic"
        );
    }
    for (path, bytes) in &changed {
        assert_ne!(
            before.get(path),
            Some(bytes),
            "{case}: golden {path} equals examples/basic"
        );
        expected.insert(path.clone(), bytes.clone());
    }
    let expected_paths: Vec<&String> = expected.keys().collect();
    let after_paths: Vec<&String> = after.keys().collect();
    assert_eq!(after_paths, expected_paths, "{case}: files");
    for (path, bytes) in &expected {
        assert!(
            &after[path] == bytes,
            "{case}: {path} differs from its golden file:\n{}",
            String::from_utf8_lossy(&after[path])
        );
    }

    let reloaded = FolderStorage.open(&dir).unwrap();
    assert!(
        reloaded.errors().is_empty(),
        "{case}: {:?}",
        reloaded.errors()
    );
    assert!(
        reloaded.warnings.is_empty(),
        "{case}: {:?}",
        reloaded.warnings
    );
    assert_eq!(reloaded, collection, "{case}: memory and disk differ");
    reloaded
}

fn order(items: &[Item]) -> Vec<String> {
    items.iter().map(Item::order_name).collect()
}

fn folder<'c>(collection: &'c Collection, dir: &str) -> &'c [Item] {
    collection
        .items
        .iter()
        .find_map(|item| match item {
            Item::Folder(folder) if folder.dir_name == dir => Some(folder.items.as_slice()),
            _ => None,
        })
        .unwrap()
}

fn new_request(name: &str) -> Request {
    let mut request: Request =
        toml::from_str("name = \"x\"\nmethod = \"GET\"\nurl = \"{{base_url}}/echo\"\n").unwrap();
    request.name = name.into();
    request
}

#[test]
fn save_request_edits_only_what_changed() {
    check("save-request", &[], |commands, c| {
        let mut request = c.request("get-items.toml").unwrap().clone();
        request.query[0].value = "3".into();
        request.query.remove(2);
        request.query.push(Param::new("sort", "name"));
        request.headers[1].enabled = false;
        request.variables = [("size", "8192")].into_iter().collect();
        request.auth = Auth::None;
        request
            .asserts
            .insert(1, Assert::Status(StatusMatch::Class(2)));
        request.asserts.pop();
        commands.save_request(c, "get-items.toml", request).unwrap();
    });
}

#[test]
fn save_request_keeps_comments() {
    check("save-request-comments", &[], |commands, c| {
        let mut request = c.request("users/create-user.toml").unwrap().clone();
        request.headers.push(Param::new(
            "Content-Type",
            "application/json; charset=utf-8",
        ));
        request.body = Some(Body::Json {
            content: "{\n  \"name\": \"{{user_name}}\",\n  \"email\": \"ada@example.com\"\n}\n"
                .into(),
        });
        request.description = Some("Creates a user.\nThe body is JSON.".into());
        commands
            .save_request(c, "users/create-user.toml", request)
            .unwrap();
    });
}

#[test]
fn save_folder_and_collection_files() {
    check("save-folder", &[], |commands, c| {
        let Some(Item::Folder(admin)) = c.items.iter().find(|i| i.disk_name() == "admin") else {
            panic!("admin");
        };
        let mut file = admin.file.clone();
        file.variables = [("area", "admin"), ("audit", "on")].into_iter().collect();
        if let Auth::ApiKey { location, .. } = &mut file.auth {
            *location = kerux_core::model::ApiKeyLocation::Query;
        }
        commands.save_folder(c, "admin/", file).unwrap();

        let mut file = c.file.clone();
        file.description = Some("Every part of spec v1 once,\nagainst bench-server.".into());
        file.variables = file
            .variables
            .iter()
            .map(|(name, v)| (name, v.clone()))
            .chain([("timeout_ms", Variable::Value("5000".into()))])
            .collect();
        commands.save_collection(c, file).unwrap();
    });
}

#[test]
fn create_request_in_a_folder_with_an_order() {
    let c = check("create-request", &[], |commands, c| {
        let path = commands
            .create_request(c, "users", new_request("Find user (by email)"), None)
            .unwrap();
        assert_eq!(path, "users/find-user-by-email.toml");
    });
    assert_eq!(
        order(folder(&c, "users")),
        [
            "create-user.toml",
            "upload-report.toml",
            "log-in.toml",
            "delete-user.toml",
            "find-user-by-email.toml"
        ]
    );
}

#[test]
fn a_blank_new_request_saves_and_loads_back() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("commands")
        .join("blank-request");
    if dir.exists() {
        fs::remove_dir_all(&dir).unwrap();
    }
    copy_dir(&basic(), &dir);
    let mut c = FolderStorage.open(&dir).unwrap();
    let commands = Commands::new(&FolderStorage, &Permanent);
    let path = commands
        .create_request(&mut c, "", Request::new("Blank"), None)
        .unwrap();
    assert_eq!(
        fs::read_to_string(dir.join(&path)).unwrap(),
        "name = \"Blank\"\nmethod = \"GET\"\nurl = \"\"\n"
    );
    let reloaded = FolderStorage.open(&dir).unwrap();
    assert!(reloaded.errors().is_empty(), "{:?}", reloaded.errors());
    assert_eq!(reloaded, c);
}

#[test]
fn create_request_at_an_index_and_with_a_taken_name() {
    let c = check("create-request-index", &[], |commands, c| {
        let path = commands
            .create_request(c, "", new_request("Health check"), Some(1))
            .unwrap();
        assert_eq!(path, "health-check.toml");
        let path = commands
            .create_request(c, "users/", new_request("Create User"), Some(1))
            .unwrap();
        assert_eq!(path, "users/create-user-2.toml");
    });
    assert_eq!(
        order(&c.items),
        ["get-items.toml", "health-check.toml", "users/", "admin/"]
    );
    assert_eq!(order(folder(&c, "users"))[1], "create-user-2.toml");
}

#[test]
fn create_folder() {
    let c = check("create-folder", &[], |commands, c| {
        let path = commands.create_folder(c, "", "Reports", None).unwrap();
        assert_eq!(path, "reports/");
        let path = commands
            .create_request(c, "reports/", new_request("Weekly"), None)
            .unwrap();
        assert_eq!(path, "reports/weekly.toml");
    });
    assert_eq!(
        order(&c.items),
        ["get-items.toml", "users/", "admin/", "reports/"]
    );
}

#[test]
fn rename_request() {
    check("rename-request", &["users/log-in.toml"], |commands, c| {
        let path = commands.rename(c, "users/log-in.toml", "Sign in").unwrap();
        assert_eq!(path, "users/sign-in.toml");
    });
}

#[test]
fn rename_folder() {
    let removed: Vec<String> = snapshot(&basic().join("admin"))
        .into_keys()
        .map(|path| format!("admin/{path}"))
        .collect();
    let removed: Vec<&str> = removed.iter().map(String::as_str).collect();
    check("rename-folder", &removed, |commands, c| {
        let path = commands.rename(c, "admin/", "Administration").unwrap();
        assert_eq!(path, "administration/");
    });
}

#[test]
fn move_request_to_another_folder() {
    let c = check(
        "move-request",
        &["users/delete-user.toml"],
        |commands, c| {
            let path = commands
                .move_to(c, "users/delete-user.toml", "admin", Some(0))
                .unwrap();
            assert_eq!(path, "admin/delete-user.toml");
        },
    );
    assert_eq!(order(folder(&c, "admin"))[0], "delete-user.toml");
}

#[test]
fn move_folder_into_another() {
    let removed: Vec<String> = snapshot(&basic().join("admin"))
        .into_keys()
        .map(|path| format!("admin/{path}"))
        .collect();
    let removed: Vec<&str> = removed.iter().map(String::as_str).collect();
    let c = check("move-folder", &removed, |commands, c| {
        let path = commands.move_to(c, "admin/", "users/", None).unwrap();
        assert_eq!(path, "users/admin/");
    });
    assert!(c.request("users/admin/send-note.toml").is_some());
}

#[test]
fn reorder_rewrites_one_line() {
    let c = check("reorder", &[], |commands, c| {
        commands.reorder(c, "get-items.toml", 2).unwrap();
    });
    assert_eq!(order(&c.items), ["users/", "admin/", "get-items.toml"]);
}

#[test]
fn delete_request() {
    check(
        "delete-request",
        &["users/upload-report.toml"],
        |commands, c| {
            commands.delete(c, "users/upload-report.toml").unwrap();
        },
    );
}

#[test]
fn delete_folder() {
    let removed: Vec<String> = snapshot(&basic().join("admin"))
        .into_keys()
        .map(|path| format!("admin/{path}"))
        .collect();
    let removed: Vec<&str> = removed.iter().map(String::as_str).collect();
    check("delete-folder", &removed, |commands, c| {
        commands.delete(c, "admin").unwrap();
    });
}

/// A keychain that takes every value and has none.
struct Sink;

impl Keychain for Sink {
    fn get(&self, _: &SecretKey<'_>) -> Result<Option<Sensitive>, KeychainError> {
        Ok(None)
    }

    fn set(&self, _: &SecretKey<'_>, _: &Sensitive) -> Result<(), KeychainError> {
        Ok(())
    }

    fn delete(&self, _: &SecretKey<'_>) -> Result<bool, KeychainError> {
        Ok(false)
    }
}

/// Saves the variables at `place` after `change`.
fn save_variables(
    commands: &Commands<'_>,
    collection: &mut Collection,
    place: VariablesPlace,
    change: impl FnOnce(&mut EditedVariables),
) {
    let was = place.read(collection).unwrap();
    let mut edited = EditedVariables {
        name: was.name.clone(),
        variables: was.variables.clone(),
        ..EditedVariables::default()
    };
    change(&mut edited);
    commands
        .save_variables(collection, &place, &was, &edited, &Sink)
        .unwrap();
}

#[test]
fn saving_an_environment_keeps_its_comments_and_no_secret() {
    let place = VariablesPlace::Environment("ci".into());
    let after = check("save-environment", &[], |commands, collection| {
        save_variables(commands, collection, place.clone(), |edited| {
            edited.name = "Pipeline".into();
            let port = Variable::Value("http://127.0.0.1:9000".into());
            edited.variables.insert("base_url", port);
            let secret = Variable::Secret(SecretRef::default());
            edited.variables.insert("client_id", secret);
            let value = Sensitive::new("s3cr3t");
            edited.values.insert("client_id".into(), value);
        });
    });
    assert_eq!(place.read(&after).unwrap().name, "Pipeline");
}

#[test]
fn saving_variables_of_the_collection_and_a_folder() {
    check("save-variables", &[], |commands, collection| {
        save_variables(commands, collection, VariablesPlace::Collection, |edited| {
            let v2 = Variable::Value("v2".into());
            edited.variables.insert("api_version", v2);
        });
        let users = VariablesPlace::Folder("users".into());
        save_variables(commands, collection, users, |edited| {
            let role = Variable::Value("{{api_version}}-role".into());
            edited.variables.insert("role", role);
        });
    });
}

#[test]
fn creating_duplicating_and_deleting_environments() {
    let removed = ["environments/local.toml"];
    check("environments", &removed, |commands, collection| {
        let new = commands.create_environment(collection, "Pre prod", None);
        assert_eq!(new.unwrap(), "pre-prod");
        let copy = commands.create_environment(collection, "CI copy", Some("ci"));
        assert_eq!(copy.unwrap(), "ci-copy");
        commands.delete_environment(collection, "local").unwrap();
    });
}
