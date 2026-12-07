//! Export to `curl` commands (Phase 1, milestone 17). `against_curl.rs` runs
//! them.

use std::path::Path;

use kerux_core::Storage;
use kerux_core::model::{
    ApiKeyLocation, Auth, Body, Collection, Method, Param, Part, PartContent, Request, SecretRef,
    Sensitive, Variables,
};
use kerux_core::vars::{NoSecrets, Scope, SecretError, SecretKey, SecretStore};
use kerux_import::curl::{ExportError, Names, Secrets, export, parse};
use kerux_storage::FolderStorage;

fn basic() -> Collection {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/basic");
    FolderStorage.open(&dir).unwrap()
}

/// `s3cr3t-<name>` for every secret.
struct Store;

impl SecretStore for Store {
    fn get(&self, key: &SecretKey<'_>, _: &SecretRef) -> Result<Sensitive, SecretError> {
        Ok(Sensitive::new(format!("s3cr3t-{}", key.name)))
    }
}

/// The command of a request of `examples/basic`, its folder written `ROOT`.
fn example(path: &str, names: Names, secrets: Secrets<'_>) -> String {
    let collection = basic();
    let cli = Variables::default();
    let run = Scope::new(&collection, Some("local"), &cli).unwrap();
    let (scope, request) = run.for_request(path).unwrap();
    let root = collection.root.to_str().unwrap().replace('\\', "/");
    export(&scope, request, names, secrets)
        .unwrap()
        .replace(&root, "ROOT")
}

/// The command of a `GET http://h/` after `change`.
fn command(
    names: Names,
    secrets: Secrets<'_>,
    change: impl FnOnce(&mut Request),
) -> Result<String, ExportError> {
    let collection = basic();
    let cli = Variables::default();
    let scope = Scope::new(&collection, Some("local"), &cli).unwrap();
    let mut request = Request {
        name: "r".into(),
        description: None,
        method: Method::try_from("GET".to_owned()).unwrap(),
        url: "http://h/".into(),
        query: Vec::new(),
        headers: Vec::new(),
        variables: Variables::default(),
        auth: Auth::None,
        body: None,
        scripts: Default::default(),
        asserts: Vec::new(),
    };
    change(&mut request);
    export(&scope, &request, names, secrets)
}

/// What a command can say of `request`: what it sends. The importer names
/// it, and reads an API key as the header or the param it is.
fn sent(scope: &Scope<'_>, request: &Request, name: &str) -> Request {
    let mut sent = Request {
        name: name.to_owned(),
        description: None,
        variables: Variables::default(),
        scripts: Default::default(),
        asserts: Vec::new(),
        ..request.clone()
    };
    sent.query.retain(|param| param.enabled);
    sent.headers.retain(|header| header.enabled);
    match &mut sent.body {
        Some(Body::Form { fields }) => fields.retain(|field| field.enabled),
        Some(Body::Multipart { parts }) => parts.retain(|part| part.enabled),
        _ => {}
    }
    if sent.auth == Auth::Inherit {
        sent.auth = scope.inherited_auth().1.clone();
    }
    if let Auth::ApiKey {
        name,
        value,
        location,
    } = sent.auth.clone()
    {
        let param = Param::new(name, value.expose());
        match location {
            ApiKeyLocation::Header => sent.headers.push(param),
            ApiKeyLocation::Query => sent.query.push(param),
        }
        sent.auth = Auth::None;
    }
    sent
}

#[test]
fn every_example_comes_back_the_same() {
    let collection = basic();
    assert!(collection.errors().is_empty());
    let cli = Variables::default();
    let run = Scope::new(&collection, Some("local"), &cli).unwrap();
    let requests = collection.requests();
    assert_eq!(requests.len(), 9);
    for (path, _) in requests {
        let (scope, request) = run.for_request(&path).unwrap();
        for secrets in [Secrets::Hide, Secrets::Include(&NoSecrets)] {
            let command = export(&scope, request, Names::Keep, secrets).unwrap();
            let got = parse(&command).unwrap().request;
            assert_eq!(got, sent(&scope, request, &got.name), "{command}");
        }
    }
}

#[test]
fn names_stay_or_are_resolved() {
    assert_eq!(
        example("get-items.toml", Names::Keep, Secrets::Hide),
        r"curl '{{base_url}}/json/{{size}}?page=2&per_page=50' \
  -H 'Accept: application/json' \
  -H 'X-Api-Version: {{api_version}}' \
  -H 'Authorization: Bearer {{api_token}}'"
    );
    assert_eq!(
        example("get-items.toml", Names::Resolve, Secrets::Hide),
        r"curl 'http://127.0.0.1:8787/json/4096?page=2&per_page=50' \
  -H 'Accept: application/json' \
  -H 'X-Api-Version: v1' \
  -H 'Authorization: Bearer ***'"
    );
    assert_eq!(
        example("admin/update-settings.toml", Names::Keep, Secrets::Hide),
        r"curl -X PUT '{{base_url}}/echo' \
  -H 'X-Api-Key: {{api_key}}' \
  --data-raw 'theme=dark&area={{area}}'"
    );
    // A file is found from any folder.
    assert_eq!(
        example("users/upload-report.toml", Names::Resolve, Secrets::Hide),
        r"curl 'http://127.0.0.1:8787/echo' \
  -H 'Authorization: Bearer ***' \
  --form-string 'title=Weekly report' \
  -F 'report=@ROOT/files/report.csv;type=text/csv'"
    );
    // `\{{area}}` is text.
    let note = example("admin/send-note.toml", Names::Resolve, Secrets::Hide);
    assert!(note.contains("from admin by the admin team"), "{note}");
    assert!(note.contains("Write {{area}} to"), "{note}");
}

#[test]
fn secrets_are_hidden_unless_included() {
    for (path, _) in basic().requests() {
        let hidden = example(&path, Names::Resolve, Secrets::Hide);
        assert!(!hidden.contains("s3cr3t"), "{hidden}");
        assert_eq!(
            hidden.contains("***"),
            path != "users/delete-user.toml",
            "{hidden}"
        );
        let included = example(&path, Names::Resolve, Secrets::Include(&Store));
        let shown = ["api_token", "api_key", "admin_password"]
            .iter()
            .fold(included, |text, name| {
                text.replace(&format!("s3cr3t-{name}"), "***")
            });
        assert_eq!(shown, hidden);
    }
    assert_eq!(
        example(
            "users/log-in.toml",
            Names::Resolve,
            Secrets::Include(&Store)
        ),
        "curl -X POST 'http://127.0.0.1:8787/echo' \\\n  -u 'ada:s3cr3t-admin_password'"
    );
    let upload = example("admin/upload-archive.toml", Names::Resolve, Secrets::Hide);
    assert!(upload.contains("/echo?api_key=***'"), "{upload}");
}

#[test]
fn credentials_written_as_text_are_secrets_too() {
    let auths = |text: &str| {
        let secret = Sensitive::new(text);
        [
            Auth::Bearer {
                token: secret.clone(),
            },
            Auth::Basic {
                username: "ada".into(),
                password: secret.clone(),
            },
            Auth::ApiKey {
                name: "k".into(),
                value: secret,
                location: ApiKeyLocation::Query,
            },
        ]
    };
    for auth in auths(r"s3cr3t\{{x}}{{api_key}}") {
        for names in [Names::Keep, Names::Resolve] {
            let hidden = command(names, Secrets::Hide, |r| r.auth = auth.clone()).unwrap();
            assert!(!hidden.contains("s3cr3t"), "{hidden}");
            assert_eq!(
                hidden.contains("***{{api_key}}"),
                names == Names::Keep,
                "{hidden}"
            );
            let secrets = Secrets::Include(&Store);
            let included = command(names, secrets, |r| r.auth = auth.clone()).unwrap();
            assert!(included.contains("s3cr3t"), "{included}");
        }
    }
}

#[test]
fn curl_options_follow_the_request() {
    let keep = |change: fn(&mut Request)| command(Names::Keep, Secrets::Hide, change).unwrap();
    let method = |method: &str| Method::try_from(method.to_owned()).unwrap();
    assert_eq!(keep(|_| {}), "curl 'http://h/'");
    let head = command(Names::Keep, Secrets::Hide, |r| r.method = method("HEAD"));
    assert_eq!(head.unwrap(), "curl -I 'http://h/'");
    assert_eq!(
        keep(|r| r.url = "http://h/é {{a}}/{x}?b=[1]&#top".into()),
        "curl -g 'http://h/%C3%A9%20{{a}}/%7Bx%7D?b=[1]&'"
    );
    // Never an option of curl.
    assert_eq!(keep(|r| r.url = "-ofile".into()), "curl --url -ofile");
    // The header set by hand is the one that is sent.
    assert_eq!(
        keep(|r| {
            r.headers = vec![
                Param::new("authorization", "x"),
                Param::new("content-type", "application/ld+json"),
            ];
            r.auth = Auth::Bearer {
                token: Sensitive::new("{{t}}"),
            };
            r.body = Some(Body::Json {
                content: "{}".into(),
            });
        }),
        "curl -X GET 'http://h/' \\\n  -H 'authorization: x' \\\n  \
         -H 'content-type: application/ld+json' \\\n  --data-raw '{}'"
    );
}

#[test]
fn what_curl_cannot_send_is_an_error() {
    let part = |name: &str, enabled| Part {
        name: name.into(),
        content: PartContent::Text("x".into()),
        content_type: None,
        enabled,
    };
    let multipart = |part| Some(Body::Multipart { parts: vec![part] });
    let header = |name: &str, value: &str| vec![Param::new(name, value)];
    let text = |content: &str| {
        Some(Body::Json {
            content: content.into(),
        })
    };
    let changes: [&dyn Fn(&mut Request); 7] = [
        &|r| r.body = multipart(part("a=b", true)),
        &|r| r.body = multipart(part("a", false)),
        &|r| r.body = text("a\0"),
        &|r| r.headers = header("@file", "x"),
        &|r| r.headers = header("", "x"),
        &|r| r.headers = header("a", "x\r\nb: y"),
        &|r| r.url = "http://h\0".into(),
    ];
    for (i, change) in changes.iter().enumerate() {
        for names in [Names::Keep, Names::Resolve] {
            let got = command(names, Secrets::Hide, change);
            assert!(
                matches!(got, Err(ExportError::Unsupported(_))),
                "{i}: {got:?}"
            );
        }
    }
    let unresolved = command(Names::Resolve, Secrets::Hide, |r| r.url = "{{nope}}".into());
    assert_eq!(
        unresolved.unwrap_err().to_string(),
        "unresolved variable: `nope` in the URL"
    );
}
