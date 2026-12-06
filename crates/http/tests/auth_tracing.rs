//! Phase 1 milestone 9: no token, password or key reaches the `tracing`
//! output of a run, nor the errors and `Debug` output a caller may log.
//!
//! One test in its own binary: it installs a process-wide subscriber that
//! records every event and span of every crate (the engine thread's
//! included) at every level.

#[path = "common/auth.rs"]
mod common;

use std::fmt::{self, Write as _};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use common::{BASIC, KEY, LITERAL, PASSWORD, PATHS, TOKEN, block_on, collection, prepared};
use kerux_core::HttpClient;
use kerux_http::{Flavor, HttpEngine};
use tracing::field::{Field, Visit};
use tracing::span::{Attributes, Id, Record};
use tracing::{Event, Metadata, Subscriber};
use xtask::server;

/// Writes every event and span, with their fields, to one string.
struct Capture {
    out: Arc<Mutex<String>>,
    next_id: AtomicU64,
}

struct Fields<'a>(&'a mut String);

impl Visit for Fields<'_> {
    fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
        let _ = write!(self.0, " {}={value:?}", field.name());
    }
}

impl Subscriber for Capture {
    fn enabled(&self, _: &Metadata<'_>) -> bool {
        true
    }

    fn max_level_hint(&self) -> Option<tracing::level_filters::LevelFilter> {
        Some(tracing::level_filters::LevelFilter::TRACE)
    }

    fn new_span(&self, span: &Attributes<'_>) -> Id {
        let mut out = self.out.lock().unwrap();
        let _ = write!(out, "span {}:", span.metadata().name());
        span.record(&mut Fields(&mut out));
        out.push('\n');
        Id::from_u64(self.next_id.fetch_add(1, Ordering::Relaxed))
    }

    fn record(&self, _: &Id, values: &Record<'_>) {
        let mut out = self.out.lock().unwrap();
        out.push_str("record:");
        values.record(&mut Fields(&mut out));
        out.push('\n');
    }

    fn record_follows_from(&self, _: &Id, _: &Id) {}

    fn event(&self, event: &Event<'_>) {
        let mut out = self.out.lock().unwrap();
        let meta = event.metadata();
        let _ = write!(out, "{} {}:", meta.level(), meta.target());
        event.record(&mut Fields(&mut out));
        out.push('\n');
    }

    fn enter(&self, _: &Id) {}

    fn exit(&self, _: &Id) {}
}

#[test]
fn no_credential_reaches_the_logs() {
    let out = Arc::new(Mutex::new(String::new()));
    tracing::subscriber::set_global_default(Capture {
        out: Arc::clone(&out),
        next_id: AtomicU64::new(1),
    })
    .unwrap();

    let addr = server::spawn(0).unwrap();
    let engine = HttpEngine::start(Flavor::default()).unwrap();
    let mut collection = collection(addr);
    // What a caller may print besides the tracing output.
    let mut shown = String::new();
    for path in PATHS {
        let request = prepared(&collection, path);
        let _ = writeln!(shown, "{request:?} {request:#?}");
        let response = block_on(engine.send(request)).unwrap();
        assert_eq!(response.status, 200, "{path}");
    }

    // Failures: a refused connection with the key in the query, a bad URL
    // with the key in it, a token that is no header value.
    let refused = {
        let mut request = prepared(&collection, "admin/keys/query.toml");
        request.url = request.url.replace(&addr.to_string(), "127.0.0.1:1");
        request
    };
    let bad_url = {
        let mut request = prepared(&collection, "admin/keys/query.toml");
        request.url = request.url.replace("http://", "http://[");
        request.redaction.url = request
            .redaction
            .url
            .map(|url| url.replace("http://", "http://["));
        request
    };
    common::request_mut(&mut collection, "admin/keys/literal.toml").auth =
        kerux_core::model::Auth::Bearer {
            token: kerux_core::model::Sensitive::new(format!("{LITERAL}\n")),
        };
    let bad_header = prepared(&collection, "admin/keys/literal.toml");
    // Errors start with the shown URL.
    let expected = [
        ("http://", "/echo?api_key=***: cannot connect: "),
        (
            "http://[127.0.0.1:",
            "/echo?api_key=***: invalid request: bad URL: ",
        ),
        (
            "http://",
            ": invalid request: bad value for header `authorization`",
        ),
    ];
    for (request, (start, contains)) in [refused, bad_url, bad_header].into_iter().zip(expected) {
        let _ = writeln!(shown, "{request:?}");
        let error = block_on(engine.send(request)).unwrap_err().to_string();
        assert!(
            error.starts_with(start) && error.contains(contains),
            "{error}"
        );
        let _ = writeln!(shown, "{error}");
    }
    assert!(shown.contains("/echo?api_key=***: "), "{shown}");
    drop(engine);

    let logged = out.lock().unwrap().clone();
    // The capture works: the engine's events are there, with the shown
    // forms.
    for expected in [
        "sending request",
        "Bearer ***",
        "Basic ***",
        "(\"X-Api-Key\", \"***\")",
        "api_key=***",
        "request failed",
    ] {
        assert!(
            logged.contains(expected),
            "`{expected}` missing from:\n{logged}"
        );
    }
    for haystack in [&logged, &shown] {
        for secret in [TOKEN, PASSWORD, KEY, LITERAL, BASIC] {
            assert!(
                !haystack.contains(secret),
                "`{secret}` appears in:\n{haystack}"
            );
        }
    }
}
