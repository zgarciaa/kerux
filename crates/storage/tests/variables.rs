//! Variables of `examples/basic` (Phase 1, milestone 4): every request
//! resolves in each environment with its secrets, and folder variables,
//! nested variables and escapes read as the spec says.
//!
//! The reader lands in milestone 5; until then the tree is built here.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use kerux_core::model::{
    Collection, CollectionFile, Environment, Folder, FolderFile, Item, RequestEntry, SecretRef,
    Sensitive, Variables,
};
use kerux_core::vars::{
    NoSecrets, OnUnresolved, ResolveError, ResolvedAuth, ResolvedBody, ResolvedRequest, Resolver,
    Scope, SecretError, SecretKey, SecretStore, resolve_request,
};
use serde::de::DeserializeOwned;

fn basic() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/basic")
}

fn parse<T: DeserializeOwned>(path: &Path) -> T {
    let text = fs::read_to_string(path).unwrap_or_else(|err| panic!("{}: {err}", path.display()));
    toml::from_str(&text).unwrap_or_else(|err| panic!("{}: {err}", path.display()))
}

/// The entries of `dir`, by name (display order does not matter here).
fn items(dir: &Path, top: bool) -> Vec<Item> {
    let mut paths: Vec<PathBuf> = fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    paths.sort();
    let mut out = Vec::new();
    for path in paths {
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        if path.is_dir() {
            if top && name == "environments" {
                continue;
            }
            let file = path.join("folder.toml");
            if !file.is_file()
                && !path
                    .read_dir()
                    .unwrap()
                    .any(|e| e.unwrap().path().extension().is_some_and(|x| x == "toml"))
            {
                continue; // files/: no requests
            }
            out.push(Item::Folder(Folder {
                dir_name: name,
                file: if file.is_file() {
                    parse(&file)
                } else {
                    FolderFile::default()
                },
                items: items(&path, false),
            }));
        } else if name.ends_with(".toml") && name != "folder.toml" && name != "collection.toml" {
            out.push(Item::Request(RequestEntry {
                request: parse(&path),
                file_name: name,
            }));
        }
    }
    out
}

fn load() -> Collection {
    let dir = basic();
    let file: CollectionFile = parse(&dir.join("collection.toml"));
    let mut environments = BTreeMap::new();
    for entry in fs::read_dir(dir.join("environments")).unwrap() {
        let path = entry.unwrap().path();
        let stem = path.file_stem().unwrap().to_string_lossy().into_owned();
        environments.insert(stem, parse::<Environment>(&path));
    }
    Collection {
        file,
        items: items(&dir, true),
        environments,
        broken_environments: BTreeMap::new(),
        warnings: Vec::new(),
    }
}

/// Every secret of `examples/basic`, in every environment.
struct Secrets;

impl SecretStore for Secrets {
    fn get(&self, key: &SecretKey<'_>, reference: &SecretRef) -> Result<Sensitive, SecretError> {
        let value = match (key.environment, key.name) {
            (None, "api_key") => "s3cr3t-api-key",
            (Some(_), "api_token") => "s3cr3t-api-token",
            (Some(_), "admin_password") => "s3cr3t-admin-password",
            _ => return Err(SecretError::missing(key, reference)),
        };
        Ok(Sensitive::new(value))
    }
}

fn resolve_all(
    collection: &Collection,
    environment: &str,
    cli: &Variables,
    secrets: &dyn SecretStore,
) -> BTreeMap<String, Result<ResolvedRequest, ResolveError>> {
    let run = Scope::new(collection, Some(environment), cli).unwrap();
    collection
        .requests()
        .into_iter()
        .map(|(path, _)| {
            let (scope, request) = run.for_request(&path).unwrap();
            let resolved = resolve_request(&scope, request, secrets, OnUnresolved::Error);
            (path, resolved)
        })
        .collect()
}

#[test]
fn every_request_of_examples_basic_resolves_in_every_environment() {
    let collection = load();
    assert_eq!(collection.requests().len(), 9);
    for environment in ["ci", "local"] {
        let resolved = resolve_all(&collection, environment, &Variables::default(), &Secrets);
        for (path, result) in &resolved {
            let request = result
                .as_ref()
                .unwrap_or_else(|err| panic!("{environment} {path}: {err}"));
            assert!(
                request.url.as_str().starts_with("http://127.0.0.1:8787/"),
                "{path}: {:?}",
                request.url
            );
            let shown = format!("{request:?}");
            assert!(!shown.contains("s3cr3t"), "{path}: {shown}");
        }
    }
}

#[test]
fn examples_basic_resolves_as_the_spec_describes_it() {
    let collection = load();
    let resolved = resolve_all(&collection, "ci", &Variables::default(), &Secrets);
    let get = |path: &str| resolved[path].as_ref().unwrap();

    // A request variable and a collection variable, in the URL and headers.
    let items = get("get-items.toml");
    assert_eq!(items.url.as_str(), "http://127.0.0.1:8787/json/4096");
    assert!(
        items
            .headers
            .iter()
            .any(|(n, v)| n.as_str() == "X-Api-Version" && v.as_str() == "v1")
    );

    // A folder variable, a nested variable and an escape.
    let ResolvedBody::Text { content, .. } = get("admin/send-note.toml").body.as_ref().unwrap()
    else {
        panic!("send-note has a text body");
    };
    assert_eq!(
        content.as_str(),
        "# Note\n\nSent from admin by the admin team.\nWrite {{area}} to send the braces as text.\n"
    );

    // Secrets: an environment's in auth, the collection's in a folder's auth.
    let ResolvedAuth::Basic { password, .. } = &get("users/log-in.toml").auth else {
        panic!("log-in uses basic auth");
    };
    assert_eq!(password.as_str(), "s3cr3t-admin-password");
    let no_vars = Variables::default();
    let run = Scope::new(&collection, Some("ci"), &no_vars).unwrap();
    let (scope, _) = run.for_request("admin/send-note.toml").unwrap();
    let mut resolver = Resolver::new(&scope, &Secrets, OnUnresolved::Error);
    let folder_auth = collection
        .items
        .iter()
        .find_map(|item| match item {
            Item::Folder(f) if f.dir_name == "admin" => Some(&f.file.auth),
            _ => None,
        })
        .unwrap();
    let ResolvedAuth::ApiKey { value, .. } = resolver.auth(folder_auth).unwrap() else {
        panic!("admin/ uses an API key");
    };
    assert_eq!(value.as_str(), "s3cr3t-api-key");
    assert_eq!(format!("{value:?}"), "***");

    // --var wins over everything.
    let cli: Variables = [("base_url", "http://localhost:9999")]
        .into_iter()
        .collect();
    let resolved = resolve_all(&collection, "ci", &cli, &Secrets);
    for result in resolved.values() {
        assert!(
            result
                .as_ref()
                .unwrap()
                .url
                .as_str()
                .starts_with("http://localhost:9999/")
        );
    }
}

#[test]
fn without_secrets_the_error_names_the_reference() {
    let collection = load();
    let resolved = resolve_all(&collection, "ci", &Variables::default(), &NoSecrets);
    let err = resolved["users/log-in.toml"].as_ref().unwrap_err();
    assert_eq!(
        err.to_string(),
        "secret `admin_password` of environment `ci` has no value: it is not in the \
         keychain and the environment variable CI_ADMIN_PASSWORD is not set"
    );
}
