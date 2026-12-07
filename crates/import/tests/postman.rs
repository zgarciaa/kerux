//! Postman collections, written with `create_collection` and read back.
//!
//! `fixtures/postman/shop.json` was written for these tests. What it becomes
//! is in `fixtures/postman/shop/`, with the report in `shop.report.txt`:
//! after a change that is meant, `KERUX_BLESS=1 cargo test -p kerux-import
//! --test postman` rewrites them.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use kerux_core::commands::{Created, SecretValue};
use kerux_core::model::{
    ApiKeyLocation, Auth, Body, CollectionId, Param, PartContent, Request, Sensitive, Variable,
};
use kerux_core::vars::{Keychain, KeychainError, SecretKey};
use kerux_core::{CommandError, Commands, Expect, FileRef, NewItem, PossibleSecrets, Storage};
use kerux_import::postman::{Import, PostmanError, parse};
use kerux_storage::{FolderStorage, Permanent};
use serde_json::{Value, json};

const SCHEMA: &str = "https://schema.getpostman.com/json/collection/v2.1.0/collection.json";

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/postman")
}

fn shop() -> Import {
    parse(&fs::read_to_string(fixtures().join("shop.json")).unwrap()).unwrap()
}

/// An empty folder for one test.
fn scratch(test: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("postman")
        .join(test);
    if dir.exists() {
        fs::remove_dir_all(&dir).unwrap();
    }
    dir
}

fn create(
    dir: &Path,
    import: Import,
    keychain: Option<&dyn Keychain>,
) -> Result<Created, CommandError> {
    let id = CollectionId::try_from("7c1b5a52-8f0e-4b57-9c53-1f6f0a7be214".to_owned()).unwrap();
    Commands::new(&FolderStorage, &Permanent).create_collection(
        dir,
        id,
        import.collection,
        PossibleSecrets::Move,
        keychain,
    )
}

/// Every file under `dir`, by path with `/`.
fn files(dir: &Path) -> BTreeMap<String, String> {
    fn walk(dir: &Path, prefix: &str, out: &mut BTreeMap<String, String>) {
        for entry in fs::read_dir(dir).unwrap() {
            let entry = entry.unwrap();
            let path = format!("{prefix}{}", entry.file_name().to_string_lossy());
            if entry.file_type().unwrap().is_dir() {
                walk(&entry.path(), &format!("{path}/"), out);
            } else {
                out.insert(path, fs::read_to_string(entry.path()).unwrap());
            }
        }
    }
    let mut out = BTreeMap::new();
    if dir.exists() {
        walk(dir, "", &mut out);
    }
    out
}

#[test]
fn the_shop_becomes_a_collection_folder() {
    let dir = scratch("shop");
    let import = shop();
    let report: String = import
        .report
        .iter()
        .map(|note| format!("{note}\n"))
        .collect();
    let created = create(&dir, import, None).unwrap();

    let written = files(&dir);
    let golden = fixtures().join("shop");
    let golden_report = fixtures().join("shop.report.txt");
    if std::env::var_os("KERUX_BLESS").is_some() {
        if golden.exists() {
            fs::remove_dir_all(&golden).unwrap();
        }
        for (path, text) in &written {
            let path = golden.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
        fs::write(&golden_report, &report).unwrap();
    }
    let expected = files(&golden);
    assert_eq!(
        written.keys().collect::<Vec<_>>(),
        expected.keys().collect::<Vec<_>>()
    );
    for (path, text) in &written {
        assert_eq!(text, &expected[path], "{path}");
    }
    assert_eq!(report, fs::read_to_string(golden_report).unwrap());

    for (path, text) in &written {
        for credential in ["bearer-token-1", "oauth-token-99", "shop-key-1234"] {
            assert!(!text.contains(credential), "{path}: {credential}");
        }
    }
    assert_eq!(
        created.as_text,
        ["Auth / OAuth 2.0: the pre-request script, `x_shop_key`"]
    );
    assert!(created.undefined.is_empty());

    // It loads as what was created, and saves back byte for byte.
    let collection = FolderStorage.open(&dir).unwrap();
    assert!(collection.errors().is_empty(), "{:?}", collection.errors());
    assert_eq!(collection, created.collection);
    for (path, request) in collection.requests() {
        let before = &written[&path];
        let expect = Expect::Unchanged(kerux_core::model::Revision::of(before.as_bytes()));
        FolderStorage
            .write(&dir, &path, FileRef::Request(request), expect)
            .unwrap();
        assert_eq!(&fs::read_to_string(dir.join(&path)).unwrap(), before);
    }
}

/// Refuses one name.
#[derive(Default)]
struct Picky(std::sync::Mutex<BTreeMap<String, String>>);

impl Keychain for Picky {
    fn get(&self, _: &SecretKey<'_>) -> Result<Option<Sensitive>, KeychainError> {
        Ok(None)
    }

    fn set(&self, key: &SecretKey<'_>, value: &Sensitive) -> Result<(), KeychainError> {
        if key.name == "token" {
            return Err(KeychainError::new("locked"));
        }
        let value = value.expose().to_owned();
        self.0.lock().unwrap().insert(key.name.to_owned(), value);
        Ok(())
    }

    fn delete(&self, _: &SecretKey<'_>) -> Result<bool, KeychainError> {
        Ok(false)
    }
}

#[test]
fn values_go_to_the_keychain_and_a_refusal_is_told() {
    let keychain = Picky::default();
    let created = create(&scratch("keychain"), shop(), Some(&keychain)).unwrap();
    let refused = SecretValue::NotKept(Some("keychain: locked".into()));
    assert_eq!(
        created.secrets.into_iter().collect::<Vec<_>>(),
        [
            ("password".to_owned(), SecretValue::Missing),
            ("token".to_owned(), refused),
            ("x_shop_key".to_owned(), SecretValue::Kept),
        ]
    );
    assert_eq!(keychain.0.lock().unwrap()["x_shop_key"], "shop-key-1234");
}

#[test]
fn only_an_empty_folder_takes_a_collection() {
    let dir = scratch("not-empty");
    fs::create_dir_all(dir.join(".git")).unwrap();
    create(&dir, shop(), None).unwrap();
    let before = files(&dir);
    let error = create(&dir, shop(), None).unwrap_err();
    assert!(matches!(error, CommandError::NotEmpty { .. }), "{error:?}");
    assert_eq!(files(&dir), before);
}

#[test]
fn other_files_are_refused() {
    let version = |schema: &str| json!({"info": {"schema": schema}, "item": []}).to_string();
    assert!(matches!(parse("{"), Err(PostmanError::Json(_))));
    for other in [
        "[]",
        "{}",
        "null",
        r#"{"name": "env", "values": []}"#,
        r#"{"id": "1", "name": "v1", "requests": [], "folders": []}"#,
    ] {
        assert_eq!(parse(other), Err(PostmanError::NotACollection), "{other}");
    }
    let v2 = SCHEMA.replace("v2.1.0", "v2.0.0");
    assert_eq!(parse(&version(&v2)), Err(PostmanError::Version(v2)));
    // With a byte order mark, and as Postman's API gives it.
    let wrapped = format!("\u{feff}{{\"collection\": {}}}", version(SCHEMA));
    let import = parse(&wrapped).unwrap();
    assert_eq!(import.collection.name, "Imported collection");
    // Nested past what serde_json reads, not a stack overflow.
    let deep = format!("{}{}", "[".repeat(100_000), "]".repeat(100_000));
    assert!(matches!(parse(&deep), Err(PostmanError::Json(_))));
}

fn import(items: Value, variables: Value) -> Import {
    let collection = json!({
        "info": {"name": "C", "schema": SCHEMA},
        "item": items,
        "variable": variables,
    });
    parse(&collection.to_string()).unwrap()
}

/// The request made of the `request` object, and its notes.
fn request(request: Value) -> (Request, Vec<String>) {
    let import = import(
        json!([{"name": "R", "request": request}]),
        json!([{"key": "host", "value": "example.com"}, {"key": "id", "value": "9"}]),
    );
    let report = import.report.iter().map(|note| note.message.clone());
    match import.collection.items.into_iter().next() {
        Some(NewItem::Request(request)) => (request, report.collect()),
        other => panic!("{other:?}"),
    }
}

#[test]
fn urls() {
    let url = |url: Value| request(json!({ "url": url })).0;
    for (raw, base) in [
        ("example.com/a", "http://example.com/a"),
        ("localhost:3000", "http://localhost:3000"),
        ("https://example.com/a#b", "https://example.com/a"),
        // The value of `host` has no scheme; `base` is not known.
        ("{{host}}/a", "http://{{host}}/a"),
        ("{{base}}/a", "{{base}}/a"),
        ("http://a/:x/%20?{{query}}", "http://a/:x/%20?{{query}}"),
    ] {
        assert_eq!(url(json!(raw)).url, base);
        assert_eq!(url(json!({ "raw": raw })).url, base);
    }
    assert_eq!(url(json!("a?x=1+2&y")).query.len(), 2);

    // `id` is also a variable of the collection.
    let paths = url(json!({
        "raw": "{{base}}/:id/:name/:",
        "variable": [{"key": "id", "value": 5}, {"key": "name", "value": "{{name}}"}],
    }));
    assert_eq!(paths.url, "{{base}}/{{path_id}}/{{name}}/:");
    assert_eq!(paths.variables.get("path_id"), Some("5"));
    assert_eq!(paths.variables.len(), 1);

    let user = url(json!("http://ada:p%40ss@example.com/"));
    assert_eq!(user.url, "http://example.com/");
    let basic = Auth::Basic {
        username: "ada".into(),
        password: Sensitive::new("p@ss"),
    };
    assert_eq!(user.auth, basic);
    let (both, notes) = request(json!({
        "url": "http://ada:pw@example.com/",
        "auth": {"type": "bearer", "bearer": {"token": "t"}},
    }));
    let token = Sensitive::new("t");
    assert_eq!(both.auth, Auth::Bearer { token });
    assert_eq!(notes, ["the URL's user and password are left out"]);

    assert_eq!(request(json!({})).1, ["it has no URL"]);
}

#[test]
fn bodies_follow_their_content_type() {
    let raw = |content_type: &str, raw: &str| {
        let (request, _) = request(json!({
            "method": "POST",
            "url": "http://a/",
            "header": [{"key": "content-type", "value": content_type}],
            "body": {"mode": "raw", "raw": raw, "options": {"raw": {"language": "json"}}},
        }));
        (request.body.unwrap(), request.headers.len())
    };
    let json = Body::Json {
        content: "{}".into(),
    };
    assert_eq!(raw("application/json", "{}"), (json.clone(), 0));
    assert_eq!(raw("application/vnd.api+json", "{}"), (json, 1));
    let text = Body::Text {
        content: "a\r\nb".into(),
        content_type: Some("text/csv".into()),
    };
    assert_eq!(raw("text/csv", "a\r\nb"), (text, 0));
    let form = Body::Form {
        fields: vec![Param::new("a", "1 2")],
    };
    assert_eq!(raw("application/x-www-form-urlencoded", "a=1+2"), (form, 0));

    let body = |body: Value| {
        let (request, notes) = request(json!({"method": "POST", "url": "http://a/", "body": body}));
        (request.body, notes)
    };
    for empty in [
        json!(null),
        json!({}),
        json!({"mode": "raw", "raw": ""}),
        json!({"mode": "urlencoded", "urlencoded": []}),
        json!({"mode": "formdata", "formdata": []}),
        json!({"mode": "graphql", "graphql": {"query": ""}}),
    ] {
        assert_eq!(body(empty), (None, Vec::new()));
    }
    let not_a_form = Body::Text {
        content: "a".into(),
        content_type: Some("application/x-www-form-urlencoded".into()),
    };
    let text = json!({"mode": "urlencoded", "urlencoded": "a"});
    assert_eq!(body(text).0, Some(not_a_form));
    let (_, notes) = body(json!({"mode": "file", "file": {}}));
    assert_eq!(notes, ["the body is left out: no file was chosen"]);
    let comments = json!({
        "mode": "raw",
        "raw": "{\n  // one\n}",
        "options": {"raw": {"language": "json"}},
    });
    assert_eq!(body(comments).1.len(), 1);
    let file = json!({
        "mode": "formdata",
        "formdata": [{"key": "f", "type": "file", "src": "/C:\\Users\\a.txt"}],
    });
    let Some(Body::Multipart { parts }) = body(file).0 else {
        panic!("not multipart");
    };
    assert_eq!(parts[0].content, PartContent::File("C:/Users/a.txt".into()));
}

#[test]
fn auths() {
    let auth = |auth: Value| {
        let (request, notes) = request(json!({"url": "http://a/", "auth": auth}));
        (request.auth, notes)
    };
    assert_eq!(auth(json!(null)), (Auth::Inherit, vec![]));
    assert_eq!(auth(json!({"type": "noauth"})), (Auth::None, vec![]));
    let key = json!({"type": "apikey", "apikey": [
        {"key": "key", "value": "k"}, {"key": "value", "value": "v"}, {"key": "in", "value": "query"},
    ]});
    let api_key = Auth::ApiKey {
        name: "k".into(),
        value: Sensitive::new("v"),
        location: ApiKeyLocation::Query,
    };
    assert_eq!(auth(key), (api_key, vec![]));
    for unsupported in [
        "apikey", "awsv4", "digest", "hawk", "ntlm", "oauth1", "oauth2",
    ] {
        let (auth, notes) = auth(json!({ "type": unsupported }));
        assert_eq!((auth, notes.len()), (Auth::None, 1), "{unsupported}");
    }
}

#[test]
fn odd_items_do_not_cost_the_rest() {
    let import = import(
        json!([
            {"name": "Nothing"},
            {"name": "Bad method", "request": {"method": "{{method}}", "url": "http://a/"}},
            {"name": " \n", "request": "http://a/"},
            {"item": [], "event": null, "variable": null, "auth": null},
            null,
        ]),
        json!([{"key": "n", "value": 5}, {"key": "", "value": "x"}, {"id": "i", "value": true}]),
    );
    let names: Vec<&str> = import
        .collection
        .items
        .iter()
        .map(|item| match item {
            NewItem::Request(request) => request.name.as_str(),
            NewItem::Folder(folder) => folder.file.name.as_deref().unwrap(),
        })
        .collect();
    assert_eq!(names, ["Request", "Folder"]);
    let report: Vec<String> = import.report.iter().map(ToString::to_string).collect();
    assert_eq!(
        report,
        [
            "Nothing: left out: it has no request",
            "Bad method: left out: `{{method}}` is not an HTTP method token",
            "Request: left out: it has no request",
        ]
    );
    let variables: Vec<_> = import.collection.variables.iter().collect();
    let value = |value: &str| Variable::Value(value.into());
    assert_eq!(variables, [("i", &value("true")), ("n", &value("5"))]);
}
