//! Proxy settings (Phase 1, milestone 7): `HTTP_PROXY` and `HTTPS_PROXY`
//! are honored, against `bench-server`'s local proxy.
//!
//! The engine reads the variables from its process, so the test runs itself
//! again as a child process with them set instead of changing the
//! environment of this one, which other tests share.

use std::env;
use std::future::Future;
use std::pin::pin;
use std::process::Command;
use std::sync::Arc;
use std::task::{Context, Poll, Wake, Waker};
use std::thread::{self, Thread};

use kerux_core::{HttpClient, HttpErrorKind, PreparedRequest};
use kerux_http::{Flavor, HttpEngine};
use serde_json::Value;
use xtask::server;

/// Set in the child: the address of the server it sends to.
const TARGET: &str = "KERUX_TEST_PROXY_TARGET";

const PROXY_VARIABLES: [&str; 8] = [
    "HTTP_PROXY",
    "http_proxy",
    "HTTPS_PROXY",
    "https_proxy",
    "ALL_PROXY",
    "all_proxy",
    "NO_PROXY",
    "no_proxy",
];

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

#[test]
fn proxy_variables_are_honored() {
    if let Ok(target) = env::var(TARGET) {
        return child(&target);
    }

    let target = server::spawn(0).unwrap();
    let proxy = server::spawn_proxy(0).unwrap();
    let mut child = Command::new(env::current_exe().unwrap());
    child.args(["proxy_variables_are_honored", "--exact", "--nocapture"]);
    for name in PROXY_VARIABLES {
        child.env_remove(name);
    }
    let output = child
        .env("HTTP_PROXY", format!("http://{}", proxy.addr))
        .env("HTTPS_PROXY", format!("http://{}", proxy.addr))
        .env(TARGET, target.to_string())
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "the child failed\n--- stdout\n{}\n--- stderr\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        proxy.requests(),
        [
            format!("GET http://{target}/echo?via=proxy"),
            format!("CONNECT {target}"),
        ]
    );
}

/// Runs in the child, with the proxy variables set.
fn child(target: &str) {
    let engine = HttpEngine::start(Flavor::default()).unwrap();

    // http: through HTTP_PROXY, which forwards it to the target.
    let response = block_on(engine.send(PreparedRequest::new(
        "GET",
        format!("http://{target}/echo?via=proxy"),
    )))
    .unwrap();
    assert_eq!(response.status, 200);
    let echo: Value = serde_json::from_slice(&response.body).unwrap();
    assert_eq!(echo["uri"], "/echo?via=proxy");

    // https: a CONNECT tunnel through HTTPS_PROXY. bench-server speaks no
    // TLS, so the handshake through the tunnel fails: a TLS error.
    let result = block_on(engine.send(PreparedRequest::new(
        "GET",
        format!("https://{target}/echo"),
    )));
    let err = result.unwrap_err();
    assert!(matches!(err.kind, HttpErrorKind::Tls(_)), "{err:?}");
}
