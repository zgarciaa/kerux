//! A 100 MiB file body is streamed, not held (Phase 1, milestone 8): the
//! process's peak RSS while sending it to `bench-server`'s `/sink` (which
//! counts and hashes the body without keeping it) stays far below the
//! file's size. Its own test binary, so no other test moves the peak.

use std::fs;
use std::future::Future;
use std::path::Path;
use std::pin::pin;
use std::sync::Arc;
use std::task::{Context, Poll, Wake, Waker};
use std::thread::{self, Thread};
use std::time::Instant;

use kerux_core::{HttpClient, PreparedRequest, RequestBody, Response};
use kerux_http::{Flavor, HttpEngine};
use serde_json::Value;
use xtask::{own_memory, server};

const MIB: u64 = 1024 * 1024;
const FILE_BYTES: u64 = 100 * MIB;
/// The most the peak RSS may grow while the file is sent: a fraction of
/// it, so holding the file (or a copy) fails.
const MAX_GROWTH: u64 = 32 * MIB;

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

fn put(engine: &HttpEngine, url: &str, body: RequestBody) -> Response {
    let mut request = PreparedRequest::new("PUT", url);
    request.body = body;
    let response = block_on(engine.send(request)).unwrap();
    assert_eq!(response.status, 200);
    response
}

fn mib(bytes: u64) -> f64 {
    bytes as f64 / MIB as f64
}

#[test]
fn a_100_mib_file_body_is_streamed() {
    let addr = server::spawn(0).unwrap();
    let engine = HttpEngine::start(Flavor::default()).unwrap();
    let url = format!("http://{addr}/sink");
    // The client's setup (TLS, certificates) and the server's first
    // connection are not the body's: pay for them first.
    put(&engine, &url, RequestBody::bytes("warm up"));

    // Zeros, written without holding them (the OS may store it sparse).
    let path = Path::new(env!("CARGO_TARGET_TMPDIR")).join("upload-100mib.bin");
    fs::File::create(&path)
        .and_then(|file| file.set_len(FILE_BYTES))
        .unwrap();

    let before = own_memory::rss();
    let started = Instant::now();
    let response = put(&engine, &url, RequestBody::file(&path));
    let took = started.elapsed();
    let after = own_memory::rss();
    fs::remove_file(&path).unwrap();

    let sink: Value = serde_json::from_slice(&response.body).unwrap();
    assert_eq!(sink["bytes"], FILE_BYTES);
    let zeros = vec![0u8; MIB as usize];
    let want = (0..FILE_BYTES / MIB).fold(server::fnv1a64(b""), |hash, _| {
        server::fnv1a64_update(hash, &zeros)
    });
    assert_eq!(sink["fnv1a64"], format!("{want:016x}"));
    let headers = sink["headers"].as_array().unwrap();
    assert!(headers.contains(&serde_json::json!([
        "content-length",
        FILE_BYTES.to_string()
    ])));

    let (Some(before), Some(after)) = (before, after) else {
        println!("100 MiB body sent in {took:?}; RSS not read on this OS");
        return;
    };
    // The peak since the process started, against the RSS just before:
    // an earlier peak can only make the growth look larger.
    let growth = after.peak.saturating_sub(before.now);
    println!(
        "100 MiB body sent in {took:?}: RSS {:.1} MiB before, peak {:.1} MiB, growth {:.1} MiB",
        mib(before.now),
        mib(after.peak),
        mib(growth)
    );
    assert!(
        growth < MAX_GROWTH,
        "the peak RSS grew {:.1} MiB while sending a 100 MiB file",
        mib(growth)
    );
}
