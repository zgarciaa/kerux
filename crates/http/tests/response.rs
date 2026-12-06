//! The response model (Phase 1, milestone 10): status and reason, headers,
//! cookies and the session's cookie jar, decoded bodies with their sizes,
//! the body cap, timings, and typed errors that name the URL. Every
//! response comes from `bench-server`'s `/respond`, which answers with the
//! status and headers its query asks for and the request's body as its
//! body.

use std::future::Future;
use std::io::{Read as _, Write as _};
use std::net::{SocketAddr, TcpStream};
use std::pin::pin;
use std::sync::{Arc, OnceLock};
use std::task::{Context, Poll, Wake, Waker};
use std::thread::{self, Thread};
use std::time::{Duration, SystemTime};

use flate2::Compression;
use flate2::write::{DeflateEncoder, GzEncoder, ZlibEncoder};
use kerux_core::cookie::SameSite;
use kerux_core::{
    CookieJar, HttpClient, HttpError, HttpErrorKind, MAX_BODY_BYTES, PreparedRequest, Response,
    SendOptions,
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

/// One bench-server for the whole test binary.
fn server() -> SocketAddr {
    static ADDR: OnceLock<SocketAddr> = OnceLock::new();
    *ADDR.get_or_init(|| server::spawn(0).unwrap())
}

fn engine() -> HttpEngine {
    HttpEngine::start(Flavor::default()).unwrap()
}

/// `/respond` with `query`, sending `body` (which comes back as the
/// response's body).
fn respond(query: &str, body: Vec<u8>) -> PreparedRequest {
    let mut request = PreparedRequest::new("POST", format!("http://{}/respond?{query}", server()));
    request.body = body.into();
    request
}

fn send(engine: &HttpEngine, request: PreparedRequest) -> Result<Response, HttpError> {
    block_on(engine.send(request))
}

/// `/echo`'s headers, as `(name, value)`.
fn echoed_headers(response: &Response) -> Vec<(String, String)> {
    let echo: Value = serde_json::from_slice(&response.body).unwrap();
    echo["headers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|pair| {
            (
                pair[0].as_str().unwrap().to_owned(),
                pair[1].as_str().unwrap().to_owned(),
            )
        })
        .collect()
}

fn echoed(response: &Response, name: &str) -> Option<String> {
    echoed_headers(response)
        .into_iter()
        .find(|(n, _)| n == name)
        .map(|(_, v)| v)
}

fn gzip(data: &[u8]) -> Vec<u8> {
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(data).unwrap();
    encoder.finish().unwrap()
}

fn zlib(data: &[u8]) -> Vec<u8> {
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(data).unwrap();
    encoder.finish().unwrap()
}

fn raw_deflate(data: &[u8]) -> Vec<u8> {
    let mut encoder = DeflateEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(data).unwrap();
    encoder.finish().unwrap()
}

/// `/json/65536`, and the same compressed by `brotli -q 11`.
fn json() -> Vec<u8> {
    server::json_body(65536)
}

const JSON_BR: &[u8] = include_bytes!("fixtures/json-65536.br");

/// The raw status line and headers bench-server sends for `target`, up to
/// and including the blank line.
fn raw_head(target: &str) -> Vec<u8> {
    let mut stream = TcpStream::connect(server()).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    write!(stream, "GET {target} HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
    let mut raw = Vec::new();
    let mut byte = [0u8];
    while !raw.ends_with(b"\r\n\r\n") {
        stream.read_exact(&mut byte).unwrap();
        raw.push(byte[0]);
    }
    raw
}

#[test]
fn status_reason_and_headers_with_repeats() {
    let engine = engine();
    let response = send(
        &engine,
        respond(
            "status=201&header=X-Repeat:a&header=X-Repeat:b%2C%20c&header=X-Other:1",
            b"made".to_vec(),
        ),
    )
    .unwrap();
    assert_eq!(
        (response.status, response.reason.as_str()),
        (201, "Created")
    );
    let ours: Vec<(&str, &str)> = response
        .headers
        .iter()
        .filter(|(name, _)| name.starts_with("x-"))
        .map(|(n, v)| (n.as_str(), v.as_str()))
        .collect();
    assert_eq!(
        ours,
        [("x-repeat", "a"), ("x-repeat", "b, c"), ("x-other", "1")]
    );
    assert_eq!(response.body, b"made");

    // A code with no standard reason.
    let odd = send(&engine, respond("status=299", Vec::new())).unwrap();
    assert_eq!((odd.status, odd.reason.as_str()), (299, ""));
}

#[test]
fn header_size_is_what_the_server_sent() {
    let target = "/respond?status=404&header=X-Long:abcdefghijklmnopqrstuvwxyz&header=X-B:2";
    let raw = raw_head(target);
    let response = send(
        &engine(),
        PreparedRequest::new("GET", format!("http://{}{target}", server())),
    )
    .unwrap();
    assert_eq!(response.status, 404);
    // Both answers have a `date` of the same length.
    assert_eq!(
        response.size.headers,
        raw.len() as u64,
        "{}",
        String::from_utf8_lossy(&raw)
    );
}

#[test]
fn set_cookie_headers_are_parsed() {
    let before = SystemTime::now();
    let response = send(
        &engine(),
        respond(
            "header=Set-Cookie:sid%3Dabc123%3B%20Path%3D%2Fapi%3B%20HttpOnly\
             &header=Set-Cookie:theme%3Ddark%3B%20Domain%3D.example.test%3B%20Max-Age%3D60%3B%20Secure%3B%20SameSite%3DLax\
             &header=Set-Cookie:old%3D1%3B%20Expires%3DWed%2C%2021%20Oct%202015%2007%3A28%3A00%20GMT\
             &header=Set-Cookie:%3B%20Path%3D%2F",
            Vec::new(),
        ),
    )
    .unwrap();
    // The last header sets no cookie and is left out.
    assert_eq!(response.cookies.len(), 3, "{:?}", response.cookies);
    let [sid, theme, old] = &response.cookies[..] else {
        unreachable!()
    };
    assert_eq!((sid.name.as_str(), sid.value.as_str()), ("sid", "abc123"));
    assert_eq!(sid.path.as_deref(), Some("/api"));
    assert!(sid.http_only && !sid.secure);
    assert_eq!(sid.expires, None);
    assert_eq!(theme.domain.as_deref(), Some("example.test"));
    assert!(theme.secure);
    assert_eq!(theme.same_site, Some(SameSite::Lax));
    let expires = theme.expires.unwrap();
    assert!(expires >= before + Duration::from_secs(60));
    assert!(expires <= SystemTime::now() + Duration::from_secs(60));
    assert_eq!(
        old.expires,
        Some(SystemTime::UNIX_EPOCH + Duration::from_secs(1_445_412_480))
    );
    // The headers stay as received.
    let set_cookie = response
        .headers
        .iter()
        .filter(|(name, _)| name == "set-cookie")
        .count();
    assert_eq!(set_cookie, 4);
}

#[test]
fn a_cookie_set_by_one_response_is_sent_with_the_next_request() {
    let engine = engine();
    let jar = CookieJar::new();
    let with_jar = |mut request: PreparedRequest| {
        request.options.cookies = Some(jar.clone());
        request
    };
    let echo = || PreparedRequest::new("GET", format!("http://{}/echo", server()));

    send(
        &engine,
        with_jar(respond(
            "header=Set-Cookie:sid%3Dabc%3B%20Path%3D%2F&header=Set-Cookie:scoped%3D1%3B%20Path%3D%2Fapi",
            Vec::new(),
        )),
    )
    .unwrap();
    let next = send(&engine, with_jar(echo())).unwrap();
    assert_eq!(echoed(&next, "cookie").as_deref(), Some("sid=abc"));

    // A cookie set on a redirect is sent to where it leads.
    let hop = send(
        &engine,
        with_jar(respond(
            "status=302&header=Location:/echo&header=Set-Cookie:hop%3D1%3B%20Path%3D%2F",
            Vec::new(),
        )),
    )
    .unwrap();
    assert_eq!(echoed(&hop, "cookie").as_deref(), Some("sid=abc; hop=1"));

    // Deleted by the server: no longer sent.
    send(
        &engine,
        with_jar(respond(
            "header=Set-Cookie:sid%3D%3B%20Path%3D%2F%3B%20Max-Age%3D0",
            Vec::new(),
        )),
    )
    .unwrap();
    let next = send(&engine, with_jar(echo())).unwrap();
    assert_eq!(echoed(&next, "cookie").as_deref(), Some("hop=1"));

    // A Cookie header written by hand is sent instead.
    let mut by_hand = with_jar(echo());
    by_hand.headers.push(("Cookie".into(), "mine=1".into()));
    let sent = send(&engine, by_hand).unwrap();
    let cookies: Vec<_> = echoed_headers(&sent)
        .into_iter()
        .filter(|(name, _)| name == "cookie")
        .collect();
    assert_eq!(cookies, [("cookie".to_owned(), "mine=1".to_owned())]);

    // Without a jar, nothing is kept or sent.
    let plain = send(&engine, echo()).unwrap();
    assert_eq!(echoed(&plain, "cookie"), None);
    let kept: Vec<String> = jar
        .cookies(SystemTime::now())
        .into_iter()
        .map(|stored| stored.cookie.name)
        .collect();
    assert_eq!(kept, ["scoped", "hop"]);
}

#[test]
fn bodies_are_decoded_with_both_sizes_kept() {
    let engine = engine();
    let text = json();
    for (encoding, wire) in [
        ("gzip", gzip(&text)),
        ("x-gzip", gzip(&text)),
        ("deflate", zlib(&text)),
        ("deflate", raw_deflate(&text)),
        ("br", JSON_BR.to_vec()),
        // Stacked: br first, then gzip over it.
        ("br, gzip", gzip(JSON_BR)),
    ] {
        let query = format!("header=Content-Encoding:{}", encoding.replace(' ', "%20"));
        let response = send(&engine, respond(&query, wire.clone())).unwrap();
        assert!(response.body == text, "{encoding}");
        assert_eq!(response.encoding, None, "{encoding}");
        assert_eq!(response.size.wire, wire.len() as u64, "{encoding}");
        assert_eq!(response.size.decoded, text.len() as u64, "{encoding}");
        assert!(!response.truncated);
        // The headers are as received.
        assert!(
            response
                .headers
                .contains(&("content-encoding".into(), encoding.into())),
            "{encoding}"
        );
    }

    // Not encoded: both sizes are the body's.
    let plain = send(&engine, respond("", text.clone())).unwrap();
    assert_eq!(plain.size.wire, text.len() as u64);
    assert_eq!(plain.size.decoded, text.len() as u64);

    // A HEAD of an encoded resource has no body to decode.
    let mut head = respond("header=Content-Encoding:gzip", Vec::new());
    head.method = "HEAD".into();
    let head = send(&engine, head).unwrap();
    assert!(head.body.is_empty() && head.size.wire == 0);
}

#[test]
fn an_encoding_the_client_does_not_decode_is_kept_as_received() {
    let body = b"\x28\xb5\x2f\xfd zstd frame, say".to_vec();
    let response = send(
        &engine(),
        respond("header=Content-Encoding:gzip%2C%20zstd", body.clone()),
    )
    .unwrap();
    assert_eq!(response.body, body);
    assert_eq!(response.encoding.as_deref(), Some("gzip, zstd"));
    assert_eq!(response.size.wire, response.size.decoded);
}

#[test]
fn accept_encoding_is_sent_unless_the_request_sets_one() {
    let engine = engine();
    let echo = || PreparedRequest::new("GET", format!("http://{}/echo", server()));
    let sent = send(&engine, echo()).unwrap();
    assert_eq!(
        echoed(&sent, "accept-encoding").as_deref(),
        Some("gzip, deflate, br")
    );
    let mut own = echo();
    own.headers
        .push(("Accept-Encoding".into(), "identity".into()));
    let sent = send(&engine, own).unwrap();
    let values: Vec<_> = echoed_headers(&sent)
        .into_iter()
        .filter(|(name, _)| name == "accept-encoding")
        .collect();
    assert_eq!(
        values,
        [("accept-encoding".to_owned(), "identity".to_owned())]
    );
}

#[test]
fn a_corrupt_body_is_a_decode_error_with_the_url() {
    let request = respond("header=Content-Encoding:gzip", b"not gzip at all".to_vec());
    let url = request.url.clone();
    let err = send(&engine(), request).unwrap_err();
    assert!(
        matches!(&err.kind, HttpErrorKind::Decode { encoding, .. } if encoding == "gzip"),
        "{err:?}"
    );
    assert_eq!(err.url, url);
    assert!(
        err.to_string()
            .starts_with(&format!("{url}: cannot decode")),
        "{err}"
    );
}

#[test]
fn the_cap_applies_to_the_decoded_body() {
    // 300 KB of JSON is about 30 KB of gzip; the cap is 1,000 bytes.
    let text = server::json_body(300_000);
    let wire = gzip(&text);
    let engine = engine().with_body_cap(1000);
    let response = send(
        &engine,
        respond("header=Content-Encoding:gzip", wire.clone()),
    )
    .unwrap();
    assert!(response.truncated);
    assert_eq!(response.body, text[..1000]);
    assert_eq!(response.size.decoded, 1000);
    assert!(response.size.wire <= wire.len() as u64);

    // The engine still works after dropping a connection mid-body.
    let small = send(&engine, respond("", b"ok".to_vec())).unwrap();
    assert_eq!(
        (small.body.as_slice(), small.truncated),
        (&b"ok"[..], false)
    );
}

#[test]
fn a_body_over_100_mib_is_truncated_and_flagged() {
    // 101 MiB of zeros is about 100 KiB of gzip: the default cap is reached
    // without sending 100 MiB over the loopback.
    let wire = gzip(&vec![0u8; 101 << 20]);
    let response = send(&engine(), respond("header=Content-Encoding:gzip", wire)).unwrap();
    assert!(response.truncated);
    assert_eq!(response.body.len(), MAX_BODY_BYTES);
    assert_eq!(response.size.decoded, MAX_BODY_BYTES as u64);
    assert!(response.body.iter().all(|&b| b == 0));
}

#[test]
fn timings_measure_the_first_byte_and_the_last() {
    let response = send(
        &engine(),
        respond("delay_ms=150&body_delay_ms=150", b"late".to_vec()),
    )
    .unwrap();
    assert_eq!(response.body, b"late");
    let Response { timings, .. } = response;
    assert!(
        timings.first_byte >= Duration::from_millis(150),
        "{timings:?}"
    );
    assert!(
        timings.first_byte < Duration::from_millis(290),
        "{timings:?}"
    );
    assert!(timings.total >= Duration::from_millis(300), "{timings:?}");
}

#[test]
fn a_host_that_does_not_resolve_is_a_dns_error() {
    // `.invalid` never resolves (RFC 6761).
    let url = "http://kerux-test.invalid/path";
    let mut request = PreparedRequest::new("GET", url);
    request.options = SendOptions {
        timeout: Some(Duration::from_secs(20)),
        ..SendOptions::default()
    };
    let err = send(&engine(), request).unwrap_err();
    assert!(
        matches!(&err.kind, HttpErrorKind::Dns { host, .. } if host == "kerux-test.invalid"),
        "{err:?}"
    );
    assert!(
        err.to_string().starts_with(
            "http://kerux-test.invalid/path: cannot resolve host `kerux-test.invalid`"
        ),
        "{err}"
    );
}

#[test]
fn a_server_that_does_not_speak_tls_is_a_tls_error() {
    let url = format!("https://{}/echo?key=s3cr3t", server());
    let mut request = PreparedRequest::new("GET", &url);
    request.redaction.url = Some(format!("https://{}/echo?key=***", server()));
    let err = send(&engine(), request).unwrap_err();
    assert!(matches!(err.kind, HttpErrorKind::Tls(_)), "{err:?}");
    assert_eq!(err.url, format!("https://{}/echo?key=***", server()));
    assert!(!err.to_string().contains("s3cr3t"), "{err}");
}

#[test]
fn timeouts_and_redirect_loops_name_the_url() {
    let engine = engine();
    let mut hang = PreparedRequest::new("GET", format!("http://{}/hang", server()));
    hang.options.timeout = Some(Duration::from_millis(100));
    let err = send(&engine, hang).unwrap_err();
    assert_eq!(
        err.to_string(),
        format!("http://{}/hang: timed out after 100ms", server())
    );

    let mut chain = PreparedRequest::new("GET", format!("http://{}/redirect/3", server()));
    chain.options.redirects = kerux_core::Redirects::Follow { max: 1 };
    let err = send(&engine, chain).unwrap_err();
    assert_eq!(
        err.to_string(),
        format!(
            "http://{}/redirect/3: too many redirects (more than 1)",
            server()
        )
    );
}
