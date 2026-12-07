//! Methods, params and headers (Phase 1, milestone 7): requests go from the
//! model through `kerux_core::prepare_request` and `HttpEngine` to
//! `bench-server`, whose `/echo` returns what it received.

use std::collections::BTreeMap;
use std::future::Future;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::pin::pin;
use std::sync::Arc;
use std::task::{Context, Poll, Wake, Waker};
use std::thread::{self, Thread};
use std::time::{Duration, Instant};

use kerux_core::model::{
    Auth, Body, Collection, CollectionFile, CollectionId, Item, Method, Param, Request,
    RequestEntry, Revision, SPEC_VERSION, Variable, Variables,
};
use kerux_core::vars::{NoSecrets, OnUnresolved, Scope};
use kerux_core::{
    HttpClient, HttpError, HttpErrorKind, PreparedRequest, Redirects, Response, SendOptions,
    prepare_request,
};
use kerux_http::{Flavor, HttpEngine};
use serde_json::{Value, json};
use xtask::server;

struct Unpark(Thread);

impl Wake for Unpark {
    fn wake(self: Arc<Self>) {
        self.0.unpark();
    }
}

/// Polls a future on this thread: an executor that is not tokio.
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

fn request(method: &str, url: &str) -> Request {
    Request {
        name: "Request".into(),
        description: None,
        method: Method::try_from(method.to_owned()).unwrap(),
        url: url.into(),
        query: Vec::new(),
        headers: Vec::new(),
        variables: Variables::default(),
        auth: Auth::None,
        body: None,
        scripts: Default::default(),
        asserts: Vec::new(),
    }
}

fn off(name: &str, value: &str) -> Param {
    Param {
        enabled: false,
        ..Param::new(name, value)
    }
}

/// `request` prepared as a run would: in a collection whose `base_url` is
/// the server at `base`.
fn prepare(request: Request, base: SocketAddr, options: SendOptions) -> PreparedRequest {
    let collection = Collection {
        root: PathBuf::from("test"),
        file: CollectionFile {
            version: SPEC_VERSION,
            id: CollectionId::try_from("0b6f6a3e-5d2c-4f1e-9a7b-3c8d2e1f4a50".to_owned()).unwrap(),
            name: "Test".into(),
            description: None,
            order: Vec::new(),
            variables: [("base_url", Variable::Value(format!("http://{base}")))]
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
    prepare_request(&scope, request, &NoSecrets, OnUnresolved::Error, options).unwrap()
}

fn send(engine: &HttpEngine, request: PreparedRequest) -> Result<Response, HttpError> {
    block_on(engine.send(request))
}

/// `/echo`'s document for `request`.
fn echo(engine: &HttpEngine, request: PreparedRequest) -> Value {
    let response = send(engine, request).unwrap();
    assert_eq!(response.status, 200);
    serde_json::from_slice(&response.body).unwrap()
}

/// The echoed headers whose names start with `x-`, as `[name, value]`.
fn x_headers(echo: &Value) -> Vec<Value> {
    echo["headers"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|pair| pair[0].as_str().unwrap().starts_with("x-"))
        .cloned()
        .collect()
}

fn header<'r>(response: &'r Response, name: &str) -> Option<&'r str> {
    response
        .headers
        .iter()
        .find(|(n, _)| n == name)
        .map(|(_, v)| v.as_str())
}

#[test]
fn every_method_reaches_the_server() {
    let addr = server::spawn(0).unwrap();
    let engine = HttpEngine::start(Flavor::default()).unwrap();
    let options = SendOptions::default();
    for method in [
        "GET", "POST", "PUT", "PATCH", "DELETE", "OPTIONS", "PROPFIND", "PURGE",
    ] {
        let echo = echo(
            &engine,
            prepare(request(method, "{{base_url}}/echo"), addr, options.clone()),
        );
        assert_eq!(echo["method"], method);
    }
    // HEAD: the status and headers of a GET, no body.
    let head = send(
        &engine,
        prepare(request("HEAD", "{{base_url}}/echo"), addr, options),
    )
    .unwrap();
    assert_eq!(head.status, 200);
    assert_eq!(header(&head, "content-type"), Some("application/json"));
    assert!(head.body.is_empty());
}

#[test]
fn query_params_are_encoded_once_and_disabled_ones_skipped() {
    let addr = server::spawn(0).unwrap();
    let engine = HttpEngine::start(Flavor::default()).unwrap();
    let mut get = request("GET", "{{base_url}}/echo");
    get.query = vec![
        Param::new("q", "a b"),
        off("debug", "true"),
        Param::new("city", "São Paulo/東京"),
        Param::new("reserved", "&=?#+%/"),
        Param::new("tag", "x"),
        Param::new("tag", "y"),
        Param::new("flag", ""),
    ];
    let first = echo(&engine, prepare(get.clone(), addr, SendOptions::default()));
    let encoded = "q=a%20b&city=S%C3%A3o%20Paulo%2F%E6%9D%B1%E4%BA%AC\
                   &reserved=%26%3D%3F%23%2B%25%2F&tag=x&tag=y&flag";
    assert_eq!(first["uri"], format!("/echo?{encoded}"));

    // A query written by hand in the URL is sent as written (made valid,
    // never encoded twice), then the params.
    get.url = "{{base_url}}/echo?raw=a%20b&sp=c d&x".into();
    let by_hand = echo(&engine, prepare(get, addr, SendOptions::default()));
    assert_eq!(
        by_hand["uri"],
        format!("/echo?raw=a%20b&sp=c%20d&x&{encoded}")
    );
}

#[test]
fn headers_keep_their_order_and_repeats() {
    let addr = server::spawn(0).unwrap();
    let engine = HttpEngine::start(Flavor::default()).unwrap();
    let mut get = request("GET", "{{base_url}}/echo");
    get.headers = vec![
        Param::new("X-First", "1"),
        Param::new("X-Repeat", "a"),
        off("X-Off", "no"),
        Param::new("X-Second", "2"),
        Param::new("X-Repeat", "b, c"),
    ];
    let echo = echo(&engine, prepare(get, addr, SendOptions::default()));
    // Each value is its own header line. hyper writes a repeated name's
    // lines together, at the place of its first one.
    assert_eq!(
        x_headers(&echo),
        [
            json!(["x-first", "1"]),
            json!(["x-repeat", "a"]),
            json!(["x-repeat", "b, c"]),
            json!(["x-second", "2"]),
        ]
    );
}

#[test]
fn a_request_past_its_timeout_fails_with_timeout() {
    let addr = server::spawn(0).unwrap();
    let limit = Duration::from_millis(200);
    let options = SendOptions {
        timeout: Some(limit),
        ..SendOptions::default()
    };
    for flavor in [Flavor::CurrentThread, Flavor::MultiThread { workers: 2 }] {
        let engine = HttpEngine::start(flavor).unwrap();
        let hang = prepare(request("GET", "{{base_url}}/hang"), addr, options.clone());
        let started = Instant::now();
        let result = send(&engine, hang);
        let took = started.elapsed();
        assert_eq!(
            result.map_err(|err| err.kind),
            Err(HttpErrorKind::Timeout(limit)),
            "{flavor:?}"
        );
        assert!(
            took >= limit && took < Duration::from_millis(250),
            "{flavor:?}: {took:?}"
        );

        // A fast request is not affected.
        let fast = prepare(request("GET", "{{base_url}}/echo"), addr, options.clone());
        assert_eq!(send(&engine, fast).unwrap().status, 200, "{flavor:?}");
    }
}

#[test]
fn redirects_are_followed_up_to_the_limit() {
    let addr = server::spawn(0).unwrap();
    let engine = HttpEngine::start(Flavor::default()).unwrap();
    let chain = |hops: u32, redirects: Redirects| {
        let get = request("GET", &format!("{{{{base_url}}}}/redirect/{hops}"));
        send(
            &engine,
            prepare(
                get,
                addr,
                SendOptions {
                    redirects,
                    ..SendOptions::default()
                },
            ),
        )
    };

    // By default: followed, up to 10.
    let response = chain(10, Redirects::default()).unwrap();
    let echo: Value = serde_json::from_slice(&response.body).unwrap();
    assert_eq!(echo["uri"], "/redirect/0");
    assert_eq!(
        chain(11, Redirects::default()).map_err(|err| err.kind),
        Err(HttpErrorKind::TooManyRedirects { max: 10 })
    );

    // Per request.
    assert_eq!(chain(3, Redirects::Follow { max: 3 }).unwrap().status, 200);
    assert_eq!(
        chain(3, Redirects::Follow { max: 2 }).map_err(|err| err.kind),
        Err(HttpErrorKind::TooManyRedirects { max: 2 })
    );
    let manual = chain(3, Redirects::Manual).unwrap();
    assert_eq!(manual.status, 302);
    assert_eq!(header(&manual, "location"), Some("/redirect/2"));
}

#[test]
fn redirects_change_the_method_as_browsers_do() {
    let addr = server::spawn(0).unwrap();
    let engine = HttpEngine::start(Flavor::default()).unwrap();
    let after = |method: &str, status: u16| {
        let mut req = request(method, "{{base_url}}/redirect/1");
        req.query = vec![Param::new("status", status.to_string())];
        req.body = Some(Body::Text {
            content: "hello".into(),
            content_type: Some("text/plain".into()),
        });
        let echo = echo(&engine, prepare(req, addr, SendOptions::default()));
        let content_type = echo["headers"]
            .as_array()
            .unwrap()
            .iter()
            .any(|pair| pair[0] == "content-type");
        (
            echo["method"].as_str().unwrap().to_owned(),
            echo["body"].as_str().unwrap().to_owned(),
            content_type,
        )
    };
    let get = ("GET".to_owned(), String::new(), false);
    let kept = |method: &str| (method.to_owned(), "hello".to_owned(), true);
    assert_eq!(after("POST", 301), get);
    assert_eq!(after("POST", 302), get);
    assert_eq!(after("PUT", 303), get);
    assert_eq!(after("PUT", 302), kept("PUT"));
    assert_eq!(after("POST", 307), kept("POST"));
    assert_eq!(after("PATCH", 308), kept("PATCH"));
}

#[test]
fn credentials_are_not_sent_to_another_origin() {
    let addr = server::spawn(0).unwrap();
    let other = server::spawn(0).unwrap();
    let engine = HttpEngine::start(Flavor::default()).unwrap();
    let to = |target: SocketAddr| {
        let mut req = request("GET", "{{base_url}}/redirect-to");
        req.query = vec![Param::new("url", format!("http://{target}/echo"))];
        req.headers = vec![
            Param::new("Authorization", "Bearer t0ken"),
            Param::new("Cookie", "session=1"),
            Param::new("X-Kept", "yes"),
        ];
        echo(&engine, prepare(req, addr, SendOptions::default()))
    };
    let names = |echo: &Value| -> Vec<String> {
        echo["headers"]
            .as_array()
            .unwrap()
            .iter()
            .map(|pair| pair[0].as_str().unwrap().to_owned())
            .collect()
    };

    let same = names(&to(addr));
    for name in ["authorization", "cookie", "x-kept"] {
        assert!(same.iter().any(|n| n == name), "{name}: {same:?}");
    }
    let cross = names(&to(other));
    assert!(cross.iter().any(|n| n == "x-kept"), "{cross:?}");
    for name in ["authorization", "cookie"] {
        assert!(!cross.iter().any(|n| n == name), "{name}: {cross:?}");
    }
}
