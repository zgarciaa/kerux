//! Request bodies (Phase 1, milestone 8): JSON, form-urlencoded,
//! multipart, raw and file bodies go from the model through
//! `kerux_core::prepare_request` and `HttpEngine` to `bench-server`, whose
//! `/echo` returns the exact bytes and headers it received.

use std::collections::BTreeMap;
use std::fs;
use std::future::Future;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::pin::pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::task::{Context, Poll, Wake, Waker};
use std::thread::{self, Thread};

use kerux_core::model::{
    Auth, Body, Collection, CollectionFile, CollectionId, Item, Method, Param, Part, PartContent,
    Request, RequestEntry, Revision, SPEC_VERSION, Variable, Variables,
};
use kerux_core::vars::{NoSecrets, OnUnresolved, Scope};
use kerux_core::{
    HttpClient, HttpError, HttpErrorKind, PreparedRequest, SendOptions, prepare_request,
};
use kerux_http::{Flavor, HttpEngine};
use serde_json::Value;
use xtask::server;

struct Unpark(Thread);

impl Wake for Unpark {
    fn wake(self: Arc<Self>) {
        self.0.unpark();
    }
}

fn block_on<F: Future>(future: F) -> F::Output {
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

/// A fresh, empty collection folder under Cargo's test scratch directory.
fn collection_dir() -> PathBuf {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!(
        "bodies-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("files")).unwrap();
    dir
}

fn request(method: &str, path: &str, body: Body) -> Request {
    Request {
        name: "Request".into(),
        description: None,
        method: Method::try_from(method.to_owned()).unwrap(),
        url: format!("{{{{base_url}}}}{path}"),
        query: Vec::new(),
        headers: Vec::new(),
        variables: Variables::default(),
        auth: Auth::None,
        body: Some(body),
        scripts: Default::default(),
        asserts: Vec::new(),
    }
}

/// `request` prepared as a run would, in a collection at `root` whose
/// `base_url` is the server at `base` and whose `user` is `Ada "A" Lovelace`.
fn prepare(request: Request, root: &Path, base: SocketAddr) -> PreparedRequest {
    let collection = Collection {
        root: root.to_owned(),
        file: CollectionFile {
            version: SPEC_VERSION,
            id: CollectionId::try_from("0b6f6a3e-5d2c-4f1e-9a7b-3c8d2e1f4a50".to_owned()).unwrap(),
            name: "Test".into(),
            description: None,
            order: Vec::new(),
            variables: [
                ("base_url", Variable::Value(format!("http://{base}"))),
                ("user", Variable::Value("Ada \"A\" Lovelace".into())),
            ]
            .into_iter()
            .collect(),
            auth: Auth::None,
            scripts: Default::default(),
        },
        revision: Revision::of(b""),
        items: vec![Item::Request(RequestEntry {
            file_name: "r.toml".into(),
            request,
            revision: Revision::of(b""),
        })],
        environments: BTreeMap::new(),
        broken_environments: BTreeMap::new(),
        warnings: Vec::new(),
    };
    let cli = Variables::default();
    let run = Scope::new(&collection, None, &cli).unwrap();
    let (scope, request) = run.for_request("r.toml").unwrap();
    prepare_request(
        &scope,
        request,
        &NoSecrets,
        OnUnresolved::Error,
        SendOptions::default(),
    )
    .unwrap()
}

/// What `/echo` received.
struct Received {
    method: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl Received {
    /// The values of header `name` (lowercase), in order.
    fn header(&self, name: &str) -> Vec<&str> {
        self.headers
            .iter()
            .filter(|(n, _)| n == name)
            .map(|(_, v)| v.as_str())
            .collect()
    }

    fn content_type(&self) -> &str {
        match self.header("content-type").as_slice() {
            [one] => one,
            other => panic!("one Content-Type expected, got {other:?}"),
        }
    }

    /// The body was sent with a `Content-Length` that matches it.
    fn assert_sized(&self) {
        assert_eq!(
            self.header("content-length"),
            [self.body.len().to_string()],
            "Content-Length"
        );
        assert!(self.header("transfer-encoding").is_empty());
    }
}

fn send(engine: &HttpEngine, request: PreparedRequest) -> Result<Received, HttpError> {
    let response = block_on(engine.send(request))?;
    assert_eq!(response.status, 200);
    let echo: Value = serde_json::from_slice(&response.body).unwrap();
    Ok(Received {
        method: echo["method"].as_str().unwrap().to_owned(),
        headers: echo["headers"]
            .as_array()
            .unwrap()
            .iter()
            .map(|pair| {
                (
                    pair[0].as_str().unwrap().to_owned(),
                    pair[1].as_str().unwrap().to_owned(),
                )
            })
            .collect(),
        body: unhex(echo["body_hex"].as_str().unwrap()),
    })
}

fn unhex(hex: &str) -> Vec<u8> {
    (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
        .collect()
}

/// Every byte value, `times` times: no encoding can pass it unchanged by
/// accident.
fn binary(times: usize) -> Vec<u8> {
    (0..=255u8).cycle().take(256 * times).collect()
}

#[test]
fn json_is_sent_as_written() {
    let addr = server::spawn(0).unwrap();
    let engine = HttpEngine::start(Flavor::default()).unwrap();
    let root = collection_dir();
    let content = "{\n  \"name\": \"{{user}}\",\n  \"emoji\": \"😀\"\n}\n";
    let got = send(
        &engine,
        prepare(
            request(
                "POST",
                "/echo",
                Body::Json {
                    content: content.into(),
                },
            ),
            &root,
            addr,
        ),
    )
    .unwrap();
    assert_eq!(got.method, "POST");
    // Variables are replaced as they are: JSON is not escaped or
    // reformatted, and the trailing newline stays.
    assert_eq!(
        String::from_utf8(got.body.clone()).unwrap(),
        "{\n  \"name\": \"Ada \"A\" Lovelace\",\n  \"emoji\": \"😀\"\n}\n"
    );
    assert_eq!(got.content_type(), "application/json");
    got.assert_sized();

    // A Content-Type header overrides the default.
    let mut req = request(
        "PUT",
        "/echo",
        Body::Json {
            content: "{}".into(),
        },
    );
    req.headers = vec![Param::new("content-type", "application/vnd.api+json")];
    let got = send(&engine, prepare(req, &root, addr)).unwrap();
    assert_eq!(got.body, b"{}");
    assert_eq!(got.content_type(), "application/vnd.api+json");
}

#[test]
fn form_fields_are_urlencoded() {
    let addr = server::spawn(0).unwrap();
    let engine = HttpEngine::start(Flavor::default()).unwrap();
    let root = collection_dir();
    let off = Param {
        enabled: false,
        ..Param::new("off", "{{undefined}}")
    };
    let body = Body::Form {
        fields: vec![
            Param::new("q", "a b"),
            Param::new("expr", "1+1=2"),
            Param::new("and", "x&y"),
            off,
            Param::new("city", "São Paulo/東京"),
            Param::new("user", "{{user}}"),
            Param::new("empty", ""),
            Param::new("tag", "x"),
            Param::new("tag", "y"),
        ],
    };
    let got = send(
        &engine,
        prepare(request("POST", "/echo", body), &root, addr),
    )
    .unwrap();
    assert_eq!(
        String::from_utf8(got.body.clone()).unwrap(),
        "q=a%20b&expr=1%2B1%3D2&and=x%26y&city=S%C3%A3o%20Paulo%2F%E6%9D%B1%E4%BA%AC\
         &user=Ada%20%22A%22%20Lovelace&empty=&tag=x&tag=y"
    );
    assert_eq!(got.content_type(), "application/x-www-form-urlencoded");
    got.assert_sized();
}

fn text_part(name: &str, value: &str) -> Part {
    Part {
        name: name.into(),
        content: PartContent::Text(value.into()),
        content_type: None,
        enabled: true,
    }
}

fn file_part(name: &str, path: &str, content_type: Option<&str>) -> Part {
    Part {
        name: name.into(),
        content: PartContent::File(path.into()),
        content_type: content_type.map(Into::into),
        enabled: true,
    }
}

#[test]
fn multipart_sends_fields_and_files() {
    let addr = server::spawn(0).unwrap();
    let engine = HttpEngine::start(Flavor::default()).unwrap();
    let root = collection_dir();
    let csv = b"id,name\r\n1,Ada\r\n2,Grace\r\n";
    fs::write(root.join("files/report.csv"), csv).unwrap();
    fs::create_dir_all(root.join("files/raw")).unwrap();
    let blob = binary(300);
    fs::write(root.join("files/raw/blob.bin"), &blob).unwrap();

    let body = Body::Multipart {
        parts: vec![
            text_part("title", "Weekly report"),
            Part {
                enabled: false,
                ..text_part("off", "{{undefined}}")
            },
            Part {
                content_type: Some("application/json".into()),
                ..text_part("meta", "{\"by\":\"{{user}}\"}")
            },
            file_part("report", "files/report.csv", Some("text/csv")),
            file_part("blob", "files/raw/blob.bin", None),
            text_part("ñandú", "ü"),
        ],
    };
    let got = send(
        &engine,
        prepare(request("POST", "/echo", body), &root, addr),
    )
    .unwrap();

    let content_type = got.content_type();
    let boundary = content_type
        .strip_prefix("multipart/form-data; boundary=")
        .unwrap_or_else(|| panic!("{content_type}"));
    assert_eq!(boundary.len(), "kerux-".len() + 32, "{boundary}");
    let mut want = Vec::new();
    let mut push = |bytes: &[u8]| want.extend_from_slice(bytes);
    let b = boundary.as_bytes();
    push(b"--");
    push(b);
    push(b"\r\nContent-Disposition: form-data; name=\"title\"\r\n\r\nWeekly report\r\n--");
    push(b);
    push(
        b"\r\nContent-Disposition: form-data; name=\"meta\"\r\n\
          Content-Type: application/json\r\n\r\n{\"by\":\"Ada \"A\" Lovelace\"}\r\n--",
    );
    push(b);
    push(
        b"\r\nContent-Disposition: form-data; name=\"report\"; filename=\"report.csv\"\r\n\
          Content-Type: text/csv\r\n\r\n",
    );
    push(csv);
    push(b"\r\n--");
    push(b);
    push(
        b"\r\nContent-Disposition: form-data; name=\"blob\"; filename=\"blob.bin\"\r\n\
          Content-Type: application/octet-stream\r\n\r\n",
    );
    push(&blob);
    push(b"\r\n--");
    push(b);
    push("\r\nContent-Disposition: form-data; name=\"ñandú\"\r\n\r\nü\r\n--".as_bytes());
    push(b);
    push(b"--\r\n");
    assert!(got.body == want, "the multipart body differs");
    got.assert_sized();
}

#[test]
fn raw_text_takes_the_chosen_content_type() {
    let addr = server::spawn(0).unwrap();
    let engine = HttpEngine::start(Flavor::default()).unwrap();
    let root = collection_dir();
    let raw = |content: &str, content_type: Option<&str>| Body::Text {
        content: content.into(),
        content_type: content_type.map(Into::into),
    };
    let lines = "{\"a\":1}\n{\"user\":\"{{user}}\"}\n";
    let got = send(
        &engine,
        prepare(
            request("POST", "/echo", raw(lines, Some("application/x-ndjson"))),
            &root,
            addr,
        ),
    )
    .unwrap();
    assert_eq!(got.body, b"{\"a\":1}\n{\"user\":\"Ada \"A\" Lovelace\"}\n");
    assert_eq!(got.content_type(), "application/x-ndjson");
    got.assert_sized();

    let got = send(
        &engine,
        prepare(request("POST", "/echo", raw("plain", None)), &root, addr),
    )
    .unwrap();
    assert_eq!(got.body, b"plain");
    assert_eq!(got.content_type(), "text/plain; charset=utf-8");

    let xml = Body::Xml {
        content: "<user>{{user}}</user>".into(),
    };
    let got = send(&engine, prepare(request("POST", "/echo", xml), &root, addr)).unwrap();
    assert_eq!(got.body, b"<user>Ada \"A\" Lovelace</user>");
    assert_eq!(got.content_type(), "application/xml");
}

#[test]
fn a_file_body_is_sent_as_its_bytes() {
    let addr = server::spawn(0).unwrap();
    let engine = HttpEngine::start(Flavor::default()).unwrap();
    let root = collection_dir();
    // Larger than one read block, and not a multiple of it.
    let bytes = binary(1100);
    fs::write(root.join("files/blob.bin"), &bytes).unwrap();
    fs::write(root.join("files/empty.bin"), b"").unwrap();
    let file = |path: &str, content_type: Option<&str>| Body::File {
        path: path.into(),
        content_type: content_type.map(Into::into),
    };

    let got = send(
        &engine,
        prepare(
            request("PUT", "/echo", file("files/blob.bin", None)),
            &root,
            addr,
        ),
    )
    .unwrap();
    assert!(got.body == bytes, "the file body differs");
    assert_eq!(got.content_type(), "application/octet-stream");
    got.assert_sized();

    let got = send(
        &engine,
        prepare(
            request("PUT", "/echo", file("./files/blob.bin", Some("image/png"))),
            &root,
            addr,
        ),
    )
    .unwrap();
    assert!(got.body == bytes, "the file body differs");
    assert_eq!(got.content_type(), "image/png");

    let got = send(
        &engine,
        prepare(
            request("PUT", "/echo", file("files/empty.bin", None)),
            &root,
            addr,
        ),
    )
    .unwrap();
    assert!(got.body.is_empty());
    assert_eq!(got.header("content-length"), ["0"]);
}

#[test]
fn a_missing_file_is_an_error_naming_it() {
    let addr = server::spawn(0).unwrap();
    let engine = HttpEngine::start(Flavor::default()).unwrap();
    let root = collection_dir();
    let body = Body::File {
        path: "files/missing.bin".into(),
        content_type: None,
    };
    let err = send(&engine, prepare(request("PUT", "/echo", body), &root, addr))
        .err()
        .expect("a missing file fails the request");
    let path = root.join("files/missing.bin");
    assert_eq!(
        err.kind,
        HttpErrorKind::BodyFile {
            path: path.clone(),
            reason: "the file does not exist".into(),
        }
    );
    assert_eq!(
        err.to_string(),
        format!(
            "http://{addr}/echo: cannot read body file `{}`: the file does not exist",
            path.display()
        )
    );

    // The same for a file part, and for a folder.
    let body = Body::Multipart {
        parts: vec![text_part("a", "1"), file_part("f", "files/gone.csv", None)],
    };
    let err = send(
        &engine,
        prepare(request("POST", "/echo", body), &root, addr),
    )
    .err();
    assert!(
        matches!(&err, Some(HttpError { kind: HttpErrorKind::BodyFile { path, .. }, .. }) if path == &root.join("files/gone.csv")),
        "{err:?}"
    );
    let body = Body::File {
        path: "files".into(),
        content_type: None,
    };
    let err = send(&engine, prepare(request("PUT", "/echo", body), &root, addr)).err();
    assert_eq!(
        err.map(|err| err.kind),
        Some(HttpErrorKind::BodyFile {
            path: root.join("files"),
            reason: "it is not a file".into(),
        })
    );
}

#[test]
fn a_307_sends_the_file_again() {
    let addr = server::spawn(0).unwrap();
    let engine = HttpEngine::start(Flavor::default()).unwrap();
    let root = collection_dir();
    let bytes = binary(2000);
    fs::write(root.join("files/blob.bin"), &bytes).unwrap();
    let file = || Body::File {
        path: "files/blob.bin".into(),
        content_type: None,
    };
    for status in [307, 308] {
        let mut req = request("PUT", "/redirect/2", file());
        req.query = vec![Param::new("status", status.to_string())];
        let got = send(&engine, prepare(req, &root, addr)).unwrap();
        assert_eq!(got.method, "PUT", "{status}");
        assert!(got.body == bytes, "{status}: the file body differs");
        got.assert_sized();
    }
    // A 303 drops it.
    let mut req = request("PUT", "/redirect/1", file());
    req.query = vec![Param::new("status", "303")];
    let got = send(&engine, prepare(req, &root, addr)).unwrap();
    assert_eq!(got.method, "GET");
    assert!(got.body.is_empty());
    assert!(got.header("content-type").is_empty());
}
