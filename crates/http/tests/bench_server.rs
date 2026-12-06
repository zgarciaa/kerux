//! `HttpEngine` against `bench-server` (local only): a GET returns its
//! status and body, and a request to `/hang` is cancelled within 50 ms and
//! leaves no task behind (Phase 0, milestone 5).

use std::future::Future;
use std::net::SocketAddr;
use std::pin::pin;
use std::sync::Arc;
use std::sync::mpsc;
use std::task::{Context, Poll, Wake, Waker};
use std::thread::{self, Thread};
use std::time::{Duration, Instant};

use kerux_core::{HttpClient, HttpError, HttpErrorKind, PreparedRequest, RequestHandle, Response};
use kerux_http::{Flavor, HttpEngine};
use xtask::server;

/// The flavors the engine may run with; every test runs on both.
const FLAVORS: [Flavor; 2] = [Flavor::CurrentThread, Flavor::MultiThread { workers: 2 }];

/// The cancel criterion of the milestone.
const CANCEL_WITHIN: Duration = Duration::from_millis(50);

struct Unpark(Thread);

impl Wake for Unpark {
    fn wake(self: Arc<Self>) {
        self.0.unpark();
    }
}

/// Polls a future on this thread, parking between wakes: a plain executor
/// that is not tokio, like GPUI's in the app.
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

/// Awaits `handle` on its own thread; the result arrives on the receiver.
fn await_on_thread(handle: RequestHandle) -> mpsc::Receiver<Result<Response, HttpError>> {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let _ = tx.send(block_on(handle));
    });
    rx
}

/// Waits until `cond` holds, up to `timeout`. Returns whether it did.
fn eventually(timeout: Duration, mut cond: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        if cond() {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        thread::sleep(Duration::from_millis(5));
    }
}

fn server() -> SocketAddr {
    server::spawn(0).expect("bench-server starts")
}

#[test]
fn get_returns_status_and_body() {
    let addr = server();
    for flavor in FLAVORS {
        let engine = HttpEngine::start(flavor).unwrap();
        let url = format!("http://{addr}/json/4096");
        let response = block_on(engine.send(PreparedRequest::new("GET", url)))
            .unwrap_or_else(|err| panic!("{flavor:?}: {err}"));
        assert_eq!(response.status, 200, "{flavor:?}");
        assert_eq!(response.body, server::json_body(4096), "{flavor:?}");
        assert!(
            response
                .headers
                .contains(&("content-type".into(), "application/json".into())),
            "{flavor:?}: {:?}",
            response.headers
        );

        let missing =
            block_on(engine.send(PreparedRequest::new("GET", format!("http://{addr}/nope"))))
                .unwrap();
        assert_eq!(missing.status, 404, "{flavor:?}");
    }
}

#[test]
fn a_body_over_the_cap_is_cut_and_flagged() {
    let addr = server();
    let engine = HttpEngine::start(Flavor::default())
        .unwrap()
        .with_body_cap(1000);
    let get = |len: usize| {
        block_on(engine.send(PreparedRequest::new(
            "GET",
            format!("http://{addr}/json/{len}"),
        )))
        .unwrap()
    };

    let at_cap = get(1000);
    assert_eq!(at_cap.body, server::json_body(1000));
    assert!(!at_cap.truncated);

    let over = get(300_000);
    assert_eq!(over.status, 200);
    assert_eq!(over.body, server::json_body(300_000)[..1000]);
    assert!(over.truncated);

    // The engine still works after dropping a connection mid-body.
    assert!(!get(10).truncated);
}

#[test]
fn headers_and_body_reach_the_server() {
    let addr = server();
    let engine = HttpEngine::start(Flavor::default()).unwrap();
    let mut request = PreparedRequest::new("POST", format!("http://{addr}/echo?a=1"));
    request.headers.push(("x-kerux".into(), "yes".into()));
    request.body = b"hello".to_vec().into();
    let response = block_on(engine.send(request)).unwrap();
    let echo = String::from_utf8(response.body).unwrap();
    assert!(echo.contains(r#""method":"POST""#), "{echo}");
    assert!(echo.contains(r#""uri":"/echo?a=1""#), "{echo}");
    assert!(echo.contains(r#"["x-kerux","yes"]"#), "{echo}");
    assert!(echo.contains(r#""body":"hello""#), "{echo}");
}

#[test]
fn bad_requests_fail_without_reaching_the_network() {
    let engine = HttpEngine::start(Flavor::default()).unwrap();
    let bad_url = block_on(engine.send(PreparedRequest::new("GET", "not a url")));
    assert!(
        matches!(&bad_url, Err(HttpError { kind: HttpErrorKind::InvalidRequest(_), url }) if url == "not a url"),
        "{bad_url:?}"
    );
    let bad_method = block_on(engine.send(PreparedRequest::new("GE T", "http://127.0.0.1/")));
    assert!(
        matches!(
            bad_method,
            Err(HttpError {
                kind: HttpErrorKind::InvalidRequest(_),
                ..
            })
        ),
        "{bad_method:?}"
    );
}

#[test]
fn a_refused_connection_is_a_connect_error() {
    // Bind and drop a listener: nothing listens on that port afterwards.
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let engine = HttpEngine::start(Flavor::default()).unwrap();
    let result = block_on(engine.send(PreparedRequest::new(
        "GET",
        format!("http://127.0.0.1:{port}/"),
    )));
    let err = result.unwrap_err();
    assert!(matches!(err.kind, HttpErrorKind::Connect(_)), "{err:?}");
    assert_eq!(err.url, format!("http://127.0.0.1:{port}/"));
    // The OS's words, not reqwest's wrapping.
    assert!(!err.to_string().contains("error sending request"), "{err}");
}

#[test]
fn cancelling_a_hung_request_resolves_at_once_and_leaves_no_task() {
    let addr = server();
    for flavor in FLAVORS {
        let engine = HttpEngine::start(flavor).unwrap();
        let before = engine.alive_tasks();

        let handle = engine.send(PreparedRequest::new("GET", format!("http://{addr}/hang")));
        let canceller = handle.canceller();
        let result = await_on_thread(handle);
        // Let the request reach the server and wait there.
        thread::sleep(Duration::from_millis(200));
        assert!(
            engine.alive_tasks() > before,
            "{flavor:?}: the request is not running"
        );
        assert!(
            result.try_recv().is_err(),
            "{flavor:?}: /hang answered before the cancel"
        );

        let cancelled_at = Instant::now();
        canceller.cancel();
        let outcome = result
            .recv_timeout(Duration::from_secs(5))
            .expect("the handle resolves after a cancel");
        let latency = cancelled_at.elapsed();
        assert_eq!(
            outcome.map_err(|err| err.kind),
            Err(HttpErrorKind::Cancelled),
            "{flavor:?}"
        );
        assert!(
            latency <= CANCEL_WITHIN,
            "{flavor:?}: resolved after {latency:?}"
        );

        assert!(
            eventually(CANCEL_WITHIN, || engine.alive_tasks() == before),
            "{flavor:?}: {} tasks alive after the cancel, {before} before the request",
            engine.alive_tasks()
        );
    }
}

#[test]
fn dropping_the_handle_cancels_the_request() {
    let addr = server();
    for flavor in FLAVORS {
        let engine = HttpEngine::start(flavor).unwrap();
        let before = engine.alive_tasks();
        let handle = engine.send(PreparedRequest::new("GET", format!("http://{addr}/hang")));
        thread::sleep(Duration::from_millis(200));
        assert!(engine.alive_tasks() > before, "{flavor:?}");
        drop(handle);
        assert!(
            eventually(CANCEL_WITHIN, || engine.alive_tasks() == before),
            "{flavor:?}: {} tasks alive after the drop, {before} before the request",
            engine.alive_tasks()
        );
    }
}

#[test]
fn a_request_after_a_cancel_works() {
    let addr = server();
    let engine = HttpEngine::start(Flavor::default()).unwrap();
    let hung = engine.send(PreparedRequest::new("GET", format!("http://{addr}/hang")));
    thread::sleep(Duration::from_millis(100));
    hung.cancel();
    let err = block_on(hung).unwrap_err();
    assert!(err.is_cancelled(), "{err:?}");
    assert_eq!(err.url, format!("http://{addr}/hang"));

    let response = block_on(engine.send(PreparedRequest::new(
        "GET",
        format!("http://{addr}/json/100"),
    )))
    .unwrap();
    assert_eq!(response.status, 200);
    assert_eq!(response.body, server::json_body(100));
}
