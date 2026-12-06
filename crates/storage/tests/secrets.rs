//! Secrets on a copy of `examples/basic` (Phase 1, milestone 11): values
//! set through the commands go to the keychain (`keyring-core`'s mock
//! store), the files get declarations only, and requests resolve them
//! through the chain keychain → environment variable → error.

use std::collections::{BTreeMap, HashMap};
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use kerux_core::model::{Collection, Environment, SecretRef, Sensitive, Variable, Variables};
use kerux_core::vars::{
    Keychain, OnUnresolved, ResolveError, ResolvedAuth, Scope, SecretChain, SecretKey,
    resolve_request,
};
use kerux_core::{Commands, Storage};
use kerux_storage::{FolderStorage, KEYCHAIN_SERVICE, OsKeychain, Permanent, entry_user};
use keyring_core::api::CredentialStore;
use keyring_core::{Entry, mock};

/// Every value the tests keep in the keychain: none may reach a file.
const SECRETS: [&str; 4] = [
    "s3cr3t-api-key",
    "s3cr3t-local-token",
    "s3cr3t-ci-password",
    "s3cr3t-legacy-token",
];

fn basic() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/basic")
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

/// A fresh copy of `examples/basic` for one test.
fn copy_of_basic(test: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("secrets")
        .join(test);
    if dir.exists() {
        fs::remove_dir_all(&dir).unwrap();
    }
    copy_dir(&basic(), &dir);
    dir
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
    walk(dir, "", &mut out);
    out
}

fn contains(haystack: &[u8], needle: &str) -> bool {
    haystack
        .windows(needle.len())
        .any(|window| window == needle.as_bytes())
}

/// A chain over `keychain` that reads environment variables from `env`.
fn chain<'k>(keychain: &'k OsKeychain, env: &[(&str, &str)]) -> SecretChain<&'k OsKeychain> {
    let env: HashMap<String, OsString> = env
        .iter()
        .map(|(name, value)| ((*name).to_owned(), OsString::from(value)))
        .collect();
    SecretChain::with_env(keychain, move |name| env.get(name).cloned())
}

/// The auth `path` sends in `environment`, with the credential exposed.
fn sent_auth(
    collection: &Collection,
    environment: &str,
    path: &str,
    secrets: &SecretChain<&OsKeychain>,
) -> Result<(String, String), ResolveError> {
    let cli = Variables::default();
    let scope = Scope::new(collection, Some(environment), &cli).unwrap();
    let (scope, request) = scope.for_request(path).unwrap();
    let resolved = resolve_request(&scope, request, secrets, OnUnresolved::Error)?;
    Ok(match resolved.auth {
        ResolvedAuth::Bearer { token } => ("bearer".into(), token.as_str().to_owned()),
        ResolvedAuth::Basic { username, password } => {
            (username.as_str().to_owned(), password.as_str().to_owned())
        }
        ResolvedAuth::ApiKey { name, value, .. } => {
            (name.as_str().to_owned(), value.as_str().to_owned())
        }
        ResolvedAuth::None => ("none".into(), String::new()),
    })
}

#[test]
fn secret_values_go_to_the_keychain_and_never_to_a_file() {
    let dir = copy_of_basic("no-values-in-files");
    let before = snapshot(&dir);
    let mut collection = FolderStorage.open(&dir).unwrap();
    let store: Arc<CredentialStore> = mock::Store::new().unwrap();
    let keychain = OsKeychain::with_store(store.clone());
    let commands = Commands::new(&FolderStorage, &Permanent);

    // A token committed by mistake, then made a secret.
    let mut local: Environment = collection.environments["local"].file.clone();
    local.variables.insert(
        "legacy_token",
        Variable::Value("s3cr3t-legacy-token".into()),
    );
    commands
        .save_environment(&mut collection, "local", local)
        .unwrap();
    assert!(contains(
        &fs::read(dir.join("environments/local.toml")).unwrap(),
        "s3cr3t-legacy-token"
    ));

    let set = |collection: &mut Collection, environment, name, value| {
        commands
            .set_secret(
                collection,
                environment,
                name,
                &Sensitive::new(value),
                &keychain,
            )
            .unwrap();
    };
    set(&mut collection, None, "api_key", "s3cr3t-api-key");
    set(
        &mut collection,
        Some("local"),
        "api_token",
        "s3cr3t-local-token",
    );
    set(
        &mut collection,
        Some("ci"),
        "admin_password",
        "s3cr3t-ci-password",
    );
    set(
        &mut collection,
        Some("local"),
        "legacy_token",
        "s3cr3t-legacy-token",
    );

    let after = snapshot(&dir);
    for (path, bytes) in &after {
        for secret in SECRETS {
            assert!(!contains(bytes, secret), "{path} holds {secret}");
        }
    }
    // Only the environment that got a new declaration changed.
    let changed: Vec<&str> = after
        .iter()
        .filter(|(path, bytes)| before.get(*path) != Some(bytes))
        .map(|(path, _)| path.as_str())
        .collect();
    assert_eq!(changed, ["environments/local.toml"]);
    let local = String::from_utf8(after["environments/local.toml"].clone()).unwrap();
    assert!(
        local.ends_with("legacy_token = { secret = true }\n"),
        "{local}"
    );
    assert!(
        local.contains("# Values live in the OS keychain."),
        "{local}"
    );

    // The values are in the keychain, one entry per collection, environment
    // and name.
    let id = collection.file.id.clone();
    let kept = |environment, name| {
        Entry::new_in_store(
            &store,
            KEYCHAIN_SERVICE,
            &entry_user(&SecretKey {
                collection: &id,
                environment,
                name,
            }),
        )
        .unwrap()
        .get_password()
        .unwrap()
    };
    assert_eq!(kept(None, "api_key"), "s3cr3t-api-key");
    assert_eq!(kept(Some("local"), "api_token"), "s3cr3t-local-token");
    assert_eq!(kept(Some("ci"), "admin_password"), "s3cr3t-ci-password");

    // Reloaded from disk, the requests send them.
    let collection = FolderStorage.open(&dir).unwrap();
    assert_eq!(
        collection.environments["local"]
            .file
            .variables
            .get("legacy_token"),
        Some(&Variable::Secret(SecretRef::default()))
    );
    let secrets = chain(&keychain, &[]);
    assert_eq!(
        sent_auth(&collection, "local", "get-items.toml", &secrets).unwrap(),
        ("bearer".into(), "s3cr3t-local-token".into())
    );
    assert_eq!(
        sent_auth(&collection, "local", "admin/upload-archive.toml", &secrets).unwrap(),
        ("api_key".into(), "s3cr3t-api-key".into())
    );
}

#[test]
fn a_runner_without_a_keychain_reads_environment_variables() {
    let dir = copy_of_basic("runner");
    let collection = FolderStorage.open(&dir).unwrap();
    // No keychain at all: every call fails, as on a CI runner with no
    // Secret Service.
    let store: Arc<CredentialStore> = mock::Store::new().unwrap();
    let keychain = OsKeychain::with_store(store.clone());
    let id = collection.file.id.clone();
    let fail = |environment, name| {
        let entry = Entry::new_in_store(
            &store,
            KEYCHAIN_SERVICE,
            &entry_user(&SecretKey {
                collection: &id,
                environment,
                name,
            }),
        )
        .unwrap();
        let cred: &mock::Cred = entry.as_any().downcast_ref().unwrap();
        cred.set_error(keyring_core::Error::NoStorageAccess(
            "no Secret Service".into(),
        ));
    };

    let secrets = chain(
        &keychain,
        &[
            ("KERUX_SECRET_API_TOKEN", "from-env-token"),
            ("CI_ADMIN_PASSWORD", "from-env-password"),
        ],
    );
    fail(Some("ci"), "api_token");
    assert_eq!(
        sent_auth(&collection, "ci", "get-items.toml", &secrets).unwrap(),
        ("bearer".into(), "from-env-token".into())
    );
    // `env = "CI_ADMIN_PASSWORD"` names the variable.
    fail(Some("ci"), "admin_password");
    assert_eq!(
        sent_auth(&collection, "ci", "users/log-in.toml", &secrets)
            .unwrap()
            .1,
        "from-env-password"
    );

    // Neither: an error that names the reference and why the keychain had
    // no value, never another secret.
    fail(None, "api_key");
    let err = sent_auth(&collection, "ci", "admin/upload-archive.toml", &secrets).unwrap_err();
    let message = err.to_string();
    assert_eq!(
        message,
        "secret `api_key` of the collection has no value: the keychain could not be \
         read (secret `api_key` of the collection: Couldn't access platform storage: \
         no Secret Service) and the environment variable KERUX_SECRET_API_KEY is not set"
    );
    assert!(!message.contains("from-env"), "{message}");
}

#[test]
fn a_missing_secret_is_an_error_naming_its_reference() {
    let dir = copy_of_basic("missing");
    let collection = FolderStorage.open(&dir).unwrap();
    let keychain = OsKeychain::with_store(mock::Store::new().unwrap());
    let id = collection.file.id.clone();
    let other = SecretKey {
        collection: &id,
        environment: Some("ci"),
        name: "admin_password",
    };
    keychain
        .set(&other, &Sensitive::new("s3cr3t-ci-password"))
        .unwrap();
    let secrets = chain(&keychain, &[]);
    let message = sent_auth(&collection, "local", "get-items.toml", &secrets)
        .unwrap_err()
        .to_string();
    assert_eq!(
        message,
        "secret `api_token` of environment `local` has no value: it is not in the \
         keychain and the environment variable KERUX_SECRET_API_TOKEN is not set"
    );
}
