//! The run loop against a client in memory.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::pin::pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::task::{Context, Poll, Waker};

use super::*;
use crate::http::{HttpErrorKind, RequestHandle};
use crate::model::{
    Assert, Auth, BrokenEntry, CollectionFile, CollectionId, EntryKind, Environment,
    EnvironmentEntry, Folder, FolderFile, Method, RequestEntry, Revision, SPEC_VERSION,
    StatusMatch, Variable, VariableDecls,
};
use crate::vars::NoSecrets;

/// Answers with the status that ends the URL, or fails if it is none.
#[derive(Default)]
struct Client {
    sent: Mutex<Vec<String>>,
}

impl HttpClient for Client {
    fn send(&self, request: PreparedRequest) -> RequestHandle {
        self.sent.lock().unwrap().push(request.url.clone());
        let status = request.url.rsplit('/').next().unwrap().parse();
        let result = match status {
            Ok(status) => Ok(Response {
                status,
                ..Response::default()
            }),
            // Repeats the URL, secrets included.
            Err(_) => Err(HttpError::new(
                &request,
                HttpErrorKind::Connect(format!("refused: {}", request.url)),
            )),
        };
        RequestHandle::new(request.shown_url(), std::future::ready(result), || {})
    }
}

/// Counts how often it is asked.
#[derive(Default)]
struct Counting(AtomicUsize);

impl SecretStore for Counting {
    fn get(&self, key: &SecretKey<'_>, _: &SecretRef) -> Result<Sensitive, SecretError> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Ok(Sensitive::new(format!("s3cr3t-{}", key.name)))
    }
}

/// The client answers at once, so one poll ends the run.
fn now<F: Future>(future: F) -> F::Output {
    match pin!(future).poll(&mut Context::from_waker(Waker::noop())) {
        Poll::Ready(out) => out,
        Poll::Pending => panic!("the client answers at once"),
    }
}

/// A request to `url` that expects a 200.
fn request(file_name: &str, url: &str) -> Item {
    Item::Request(RequestEntry {
        file_name: file_name.into(),
        request: Request {
            name: file_name.trim_end_matches(".toml").to_uppercase(),
            description: None,
            method: Method::try_from("GET".to_owned()).unwrap(),
            url: url.into(),
            query: Vec::new(),
            headers: Vec::new(),
            variables: Variables::default(),
            auth: Auth::Inherit,
            body: None,
            scripts: Default::default(),
            asserts: vec![Assert::Status(StatusMatch::Code(200))],
        },
        revision: Revision::of(b""),
    })
}

fn folder(dir_name: &str, items: Vec<Item>) -> Item {
    Item::Folder(Folder {
        dir_name: dir_name.into(),
        file: FolderFile::default(),
        revision: None,
        items,
    })
}

fn broken(kind: EntryKind, name: &str, path: &str) -> Item {
    Item::Broken(BrokenEntry {
        kind,
        name: name.into(),
        error: FileError::new(path, "bad"),
        revision: None,
    })
}

fn collection(items: Vec<Item>) -> Collection {
    Collection {
        root: PathBuf::from("test"),
        file: CollectionFile {
            version: SPEC_VERSION,
            id: CollectionId::try_from("0b6f6a3e-5d2c-4f1e-9a7b-3c8d2e1f4a50".to_owned()).unwrap(),
            name: "Test".into(),
            description: None,
            order: Vec::new(),
            variables: VariableDecls::from_iter([
                ("host", Variable::Value("http://c".into())),
                ("key", Variable::Secret(SecretRef::default())),
            ]),
            auth: Auth::None,
            scripts: Default::default(),
        },
        revision: Revision::of(b""),
        items,
        environments: BTreeMap::from([(
            "ci".to_owned(),
            EnvironmentEntry {
                file: Environment {
                    name: "CI".into(),
                    variables: VariableDecls::from_iter([(
                        "host",
                        Variable::Value("http://ci".into()),
                    )]),
                },
                revision: Revision::of(b""),
            },
        )]),
        broken_environments: BTreeMap::from([(
            "old".to_owned(),
            FileError::new("environments/old.toml", "bad"),
        )]),
        warnings: Vec::new(),
    }
}

/// Four requests, the second and the third fail.
fn tree() -> Collection {
    collection(vec![
        request("a.toml", "{{host}}/a/200"),
        folder(
            "users",
            vec![
                request("b.toml", "{{host}}/b/500"),
                folder("admin", vec![request("c.toml", "{{host}}/c")]),
            ],
        ),
        request("d.toml", "{{host}}/d/200"),
    ])
}

fn run(collection: &Collection, options: RunOptions) -> (Vec<Report>, Summary) {
    let variables = Variables::default();
    let run = Run::new(collection, &variables, options).unwrap();
    let mut reports = Vec::new();
    let summary = now(run.execute(&Client::default(), &NoSecrets, |event| {
        if let Event::Finished(report) = event {
            reports.push(report.clone());
        }
    }));
    (reports, summary)
}

fn paths(reports: &[Report]) -> Vec<&str> {
    reports.iter().map(|report| report.path.as_str()).collect()
}

fn error(collection: &Collection, environment: Option<&str>, folder: Option<&str>) -> RunError {
    let options = RunOptions {
        environment: environment.map(str::to_owned),
        folder: folder.map(str::to_owned),
        ..RunOptions::default()
    };
    Run::new(collection, &Variables::default(), options).unwrap_err()
}

#[test]
fn requests_run_in_display_order_and_are_counted() {
    let (reports, summary) = run(&tree(), RunOptions::default());
    assert_eq!(
        paths(&reports),
        ["a.toml", "users/b.toml", "users/admin/c.toml", "d.toml"]
    );
    let passed: Vec<bool> = reports.iter().map(Report::passed).collect();
    assert_eq!(passed, [true, false, false, true]);
    assert_eq!(
        (reports[0].name.as_str(), reports[0].url.as_str()),
        ("A", "http://c/a/200")
    );
    assert_eq!(
        reports[2].outcome,
        Outcome::Error("cannot connect: refused: http://c/c".into())
    );
    assert!(!summary.success());
    assert_eq!(
        Summary {
            elapsed: Duration::ZERO,
            ..summary
        },
        Summary {
            passed: 2,
            failed: 2,
            asserts_passed: 2,
            asserts_failed: 1,
            ..Summary::default()
        }
    );
}

#[test]
fn bail_stops_after_the_first_failure() {
    let options = RunOptions {
        bail: true,
        ..RunOptions::default()
    };
    let (reports, summary) = run(&tree(), options);
    assert_eq!(paths(&reports), ["a.toml", "users/b.toml"]);
    assert_eq!((summary.failed, summary.not_run), (1, 2));
}

#[test]
fn a_folder_runs_alone_in_its_environment() {
    for (folder, expected) in [
        ("users", &["users/b.toml", "users/admin/c.toml"][..]),
        ("users/", &["users/b.toml", "users/admin/c.toml"]),
        ("users/admin", &["users/admin/c.toml"]),
    ] {
        let options = RunOptions {
            environment: Some("ci".into()),
            folder: Some(folder.into()),
            ..RunOptions::default()
        };
        let (reports, _) = run(&tree(), options);
        assert_eq!(paths(&reports), expected, "{folder}");
        assert!(reports[0].url.starts_with("http://ci/"));
    }
}

#[test]
fn each_request_gives_its_events_in_order() {
    let mut tree = tree();
    tree.items.push(request("e.toml", "{{nope}}/200"));
    let variables = Variables::default();
    let run = Run::new(&tree, &variables, RunOptions::default()).unwrap();
    let listed: Vec<(&str, &str)> = run
        .requests()
        .map(|(path, request)| (path, request.name.as_str()))
        .collect();
    assert_eq!(listed.len(), run.len());
    assert_eq!(listed[1], ("users/b.toml", "B"));
    let mut events = Vec::new();
    now(run.execute(&Client::default(), &NoSecrets, |event| {
        events.push(match event {
            Event::Started { path, .. } => format!("started {path}"),
            Event::Received { path, result, .. } => format!("received {path} {}", result.is_ok()),
            Event::Finished(report) => format!("finished {}", report.path),
        });
    }));
    assert_eq!(
        events[..3],
        ["started a.toml", "received a.toml true", "finished a.toml"]
    );
    assert!(events.contains(&"received users/admin/c.toml false".to_owned()));
    // Not sent.
    assert_eq!(
        events[events.len() - 2..],
        ["started e.toml", "finished e.toml"]
    );
}

#[test]
fn an_unresolved_variable_fails_its_request_only() {
    let c = collection(vec![
        request("a.toml", "{{nope}}/200"),
        request("b.toml", "{{host}}/200"),
    ]);
    let (reports, summary) = run(&c, RunOptions::default());
    assert_eq!(
        reports[0].outcome,
        Outcome::Error("unresolved variable: `nope` in the URL".into())
    );
    assert_eq!(reports[0].url, "{{nope}}/200");
    assert_eq!((summary.passed, summary.failed), (1, 1));

    let options = RunOptions {
        on_unresolved: OnUnresolved::Keep,
        ..RunOptions::default()
    };
    assert!(run(&c, options).1.success());
}

#[test]
fn reports_hide_secrets_and_each_is_read_once() {
    let c = collection(vec![
        request("a.toml", "{{host}}/{{key}}/200"),
        request("b.toml", "{{host}}/{{key}}/fails"),
    ]);
    let variables = Variables::default();
    let run = Run::new(&c, &variables, RunOptions::default()).unwrap();
    let client = Client::default();
    let secrets = Counting::default();
    let mut reports = Vec::new();
    now(run.execute(&client, &secrets, |event| {
        if let Event::Finished(report) = event {
            reports.push(report.clone());
        }
    }));
    assert_eq!(client.sent.lock().unwrap()[0], "http://c/s3cr3t-key/200");
    assert_eq!(secrets.0.load(Ordering::SeqCst), 1);
    assert_eq!(reports[0].url, "http://c/***/200");
    assert!(!format!("{reports:?}").contains("s3cr3t"), "{reports:?}");
}

#[test]
fn unknown_names_do_not_start() {
    let tree = tree();
    for folder in ["nope", "", "/", "a.toml", "users/b.toml", "users//admin"] {
        assert_eq!(
            error(&tree, None, Some(folder)),
            RunError::UnknownFolder(folder.into())
        );
    }
    assert_eq!(
        error(&tree, Some("nope"), None).to_string(),
        "the collection has no environment `nope` (it has: ci)"
    );
}

#[test]
fn only_the_files_a_run_needs_have_to_load() {
    let mut c = tree();
    c.items.push(folder(
        "new",
        vec![
            broken(EntryKind::Request, "x.toml", "new/x.toml"),
            broken(EntryKind::Folder, "y", "new/y/folder.toml"),
        ],
    ));
    assert_eq!(
        error(&c, Some("old"), None).to_string(),
        "environments/old.toml: bad\nnew/x.toml: bad\nnew/y/folder.toml: bad"
    );
    assert_eq!(
        error(&c, None, Some("new/y/deeper")).to_string(),
        "new/y/folder.toml: bad"
    );
    let options = RunOptions {
        folder: Some("users".into()),
        ..RunOptions::default()
    };
    assert_eq!(run(&c, options).0.len(), 2);
}

#[test]
fn a_run_can_move_to_a_background_thread() {
    fn is_send(_: &impl Send) {}
    let tree = tree();
    let variables = Variables::default();
    let run = Run::new(&tree, &variables, RunOptions::default()).unwrap();
    let client = Client::default();
    is_send(&run.execute(&client, &NoSecrets, |_| {}));
}
