//! `cargo xtask bench-server`: the local HTTP server of perf-bench and of the
//! tests that need one (local only: tests never reach an external host).
//!
//! Routes:
//!
//! - `/hang`: accepts the request and never answers.
//! - `/json/<bytes>`: a deterministic JSON document of exactly `<bytes>`
//!   bytes: one compact line, an array of records with nested objects,
//!   arrays, numbers, booleans and escaped strings.
//! - `/echo`: the request as JSON: method, URI, headers (in order, as
//!   `[name, value]` pairs), the body (UTF-8, lossy) and its exact bytes
//!   as lowercase hex (`body_hex`). Any method.
//! - `/sink`: reads the body as it arrives without keeping it, and answers
//!   JSON with method, headers, its length (`bytes`) and its FNV-1a 64
//!   hash ([`fnv1a64`], `fnv1a64`, 16 hex digits): for bodies too large to
//!   echo. Any method.
//! - `/redirect/<n>[?status=<code>]`: `<n>` > 0 answers `<code>` (default
//!   `302`) with `Location: /redirect/<n-1>` and the same query; `/redirect/0`
//!   is `/echo`.
//! - `/redirect-to?url=<url>[&status=<code>]`: `<code>` (default `302`) with
//!   `Location: <url>` (percent-decoded).
//! - `/respond?[status=<code>][&header=<name>:<value>]...[&delay_ms=<n>]
//!   [&body_delay_ms=<n>]`: answers `<code>` (default `200`) with each
//!   `header` (percent-decoded, in order, repeats kept) and the request's
//!   body as its body, byte for byte (so a test sends the gzip it wants
//!   back with `Content-Encoding: gzip`). `delay_ms` waits before the
//!   headers; `body_delay_ms` sends the headers, then waits before the
//!   body. Any method.
//!
//! Anything else is `404`. The server binds `127.0.0.1` only.
//!
//! [`spawn_proxy`] starts a forward proxy for the tests of proxy settings.

use std::convert::Infallible;
use std::io;
use std::io::Write as _;
use std::net::{SocketAddr, TcpListener};
use std::process::ExitCode;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use std::pin::Pin;
use std::task::{Context, Poll};
use std::time::Duration;

use http_body_util::{BodyExt as _, Full};
use hyper::body::{Bytes, Frame, Incoming, SizeHint};
use hyper::header::{CONTENT_TYPE, LOCATION};
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{Method, Request, Response, StatusCode, Uri};
use hyper_util::rt::TokioIo;
use serde_json::{Value, json};

/// The largest `/json/<bytes>` body served.
pub const JSON_MAX_BYTES: usize = 512 * 1024 * 1024;

const USAGE: &str = "usage: cargo xtask bench-server [--port <port>]

Serves /hang, /json/<bytes>, /echo, /sink, /redirect/<n>, /redirect-to and
/respond on 127.0.0.1 until stopped (Ctrl-C).
Port 0 (the default) picks a free one.";

/// `cargo xtask bench-server [--port <port>]`: serves in the foreground.
pub fn main(args: &[String]) -> ExitCode {
    let port = match args {
        [] => 0,
        [flag, port] if flag == "--port" => match port.parse() {
            Ok(port) => port,
            Err(_) => {
                eprintln!("{USAGE}");
                return ExitCode::from(2);
            }
        },
        _ => {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    match spawn(port) {
        Ok(addr) => {
            println!("bench-server listening on http://{addr}");
            let _ = io::stdout().flush();
            // The server runs on its own thread until the process ends.
            loop {
                std::thread::park();
            }
        }
        Err(err) => {
            eprintln!("bench-server: cannot listen on 127.0.0.1:{port}: {err}");
            ExitCode::FAILURE
        }
    }
}

/// Starts the server on its own thread (a current-thread tokio runtime) and
/// returns its address. It serves until the process exits.
pub fn spawn(port: u16) -> io::Result<SocketAddr> {
    spawn_counting(port).map(|(addr, _)| addr)
}

/// [`spawn`], with the count of connections accepted so far.
pub fn spawn_counting(port: u16) -> io::Result<(SocketAddr, Arc<AtomicUsize>)> {
    let (listener, addr) = bind(port)?;
    let connections = Arc::new(AtomicUsize::new(0));
    let count = connections.clone();
    run("bench-server", move || async move {
        serve(listener, &count, |req| async move { Ok(handle(req).await) }).await;
    })?;
    Ok((addr, connections))
}

/// A forward proxy on `127.0.0.1` for tests: it forwards absolute-form
/// requests (`GET http://host/path`) and tunnels `CONNECT host:port`, and
/// keeps each request line it receives. It serves until the process exits.
pub struct Proxy {
    pub addr: SocketAddr,
    seen: Arc<Mutex<Vec<String>>>,
}

impl Proxy {
    /// The request lines received so far, in order: `GET
    /// http://127.0.0.1:1234/echo`, `CONNECT example.test:443`.
    pub fn requests(&self) -> Vec<String> {
        self.seen.lock().unwrap().clone()
    }
}

/// Starts a [`Proxy`] on its own thread; port 0 picks a free one.
pub fn spawn_proxy(port: u16) -> io::Result<Proxy> {
    let (listener, addr) = bind(port)?;
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    run("bench-proxy", move || async move {
        serve(listener, &AtomicUsize::new(0), move |req| {
            let log = log.clone();
            async move { Ok(proxy(req, log).await) }
        })
        .await;
    })?;
    Ok(Proxy { addr, seen })
}

fn bind(port: u16) -> io::Result<(TcpListener, SocketAddr)> {
    let listener = TcpListener::bind(("127.0.0.1", port))?;
    listener.set_nonblocking(true)?;
    let addr = listener.local_addr()?;
    Ok((listener, addr))
}

/// Runs `serve` on a new thread with a current-thread tokio runtime.
fn run<F, Fut>(name: &str, serve: F) -> io::Result<()>
where
    F: FnOnce() -> Fut + Send + 'static,
    Fut: std::future::Future<Output = ()>,
{
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_io()
        .enable_time()
        .build()?;
    std::thread::Builder::new()
        .name(name.into())
        .spawn(move || runtime.block_on(serve()))?;
    Ok(())
}

async fn serve<S, Fut>(listener: TcpListener, connections: &AtomicUsize, service: S)
where
    S: Fn(Request<Incoming>) -> Fut + Clone + Send + 'static,
    Fut: std::future::Future<Output = Result<Response<Body>, Infallible>> + Send + 'static,
{
    let listener = match tokio::net::TcpListener::from_std(listener) {
        Ok(listener) => listener,
        Err(err) => {
            eprintln!("bench-server: {err}");
            return;
        }
    };
    loop {
        let Ok((stream, _)) = listener.accept().await else {
            continue;
        };
        connections.fetch_add(1, Ordering::SeqCst);
        let service = service.clone();
        tokio::spawn(async move {
            // A client that drops the connection (a cancelled request) ends
            // it with an error; that is expected here.
            let _ = http1::Builder::new()
                .serve_connection(TokioIo::new(stream), service_fn(service))
                .with_upgrades()
                .await;
        });
    }
}

async fn handle(req: Request<Incoming>) -> Response<Body> {
    let path = req.uri().path().to_owned();
    if path == "/hang" {
        std::future::pending::<()>().await;
        unreachable!("a pending future never resolves")
    } else if path == "/echo" {
        echo(req).await
    } else if path == "/sink" {
        sink(req).await
    } else if let Some(hops) = path.strip_prefix("/redirect/") {
        match hops.parse::<u32>() {
            Ok(0) => echo(req).await,
            Ok(hops) => {
                let uri = drain(req).await;
                let mut location = format!("/redirect/{}", hops - 1);
                if let Some(query) = uri.query() {
                    location.push('?');
                    location.push_str(query);
                }
                redirect(&uri, &location)
            }
            Err(_) => bad_request("/redirect/<n> takes a number\n"),
        }
    } else if path == "/respond" {
        respond(req).await
    } else if path == "/redirect-to" {
        let uri = drain(req).await;
        match query_param(&uri, "url") {
            Some(url) => redirect(&uri, &url),
            None => bad_request("/redirect-to takes ?url=<url>\n"),
        }
    } else if let Some(size) = path.strip_prefix("/json/") {
        match size.parse::<usize>() {
            Ok(len) if (2..=JSON_MAX_BYTES).contains(&len) => {
                body(StatusCode::OK, "application/json", json_body(len))
            }
            _ => bad_request(&format!("/json/<bytes> takes 2..={JSON_MAX_BYTES}\n")),
        }
    } else {
        body(StatusCode::NOT_FOUND, "text/plain", b"not found\n".to_vec())
    }
}

/// Reads the request body to its end, discarding it, and returns the URI:
/// a redirect answered before the client has sent its body would reset the
/// connection under it.
async fn drain(req: Request<Incoming>) -> Uri {
    let (parts, mut incoming) = req.into_parts();
    while let Some(Ok(_)) = incoming.frame().await {}
    parts.uri
}

/// A redirect to `location` with the `status` of `uri`'s query (`302` by
/// default).
fn redirect(uri: &Uri, location: &str) -> Response<Body> {
    let status = query_param(uri, "status")
        .and_then(|code| code.parse::<u16>().ok())
        .and_then(|code| StatusCode::from_u16(code).ok())
        .unwrap_or(StatusCode::FOUND);
    let mut response = body(status, "text/plain", Vec::new());
    match location.parse() {
        Ok(value) => {
            response.headers_mut().insert(LOCATION, value);
            response
        }
        Err(_) => bad_request("the Location is not a valid header value\n"),
    }
}

/// `/respond`: the status and headers of the query, the request's body as
/// the body.
async fn respond(req: Request<Incoming>) -> Response<Body> {
    let (parts, incoming) = req.into_parts();
    let bytes = match incoming.collect().await {
        Ok(collected) => collected.to_bytes(),
        Err(_) => return bad_request("the request body failed\n"),
    };
    let uri = parts.uri;
    let millis = |name| {
        query_param(&uri, name)
            .and_then(|ms| ms.parse().ok())
            .map(Duration::from_millis)
    };
    if let Some(delay) = millis("delay_ms") {
        tokio::time::sleep(delay).await;
    }
    let status = match query_param(&uri, "status").map(|code| code.parse::<u16>()) {
        None => StatusCode::OK,
        Some(code) => match code.ok().and_then(|code| StatusCode::from_u16(code).ok()) {
            Some(status) => status,
            None => return bad_request("/respond takes status=<code>\n"),
        },
    };
    let body = match millis("body_delay_ms") {
        Some(delay) => Body::delayed(bytes, delay),
        None => Body::full(bytes),
    };
    let mut response = Response::new(body);
    *response.status_mut() = status;
    for header in query_params(&uri, "header") {
        let parsed = header.split_once(':').and_then(|(name, value)| {
            Some((
                hyper::header::HeaderName::from_bytes(name.trim().as_bytes()).ok()?,
                hyper::header::HeaderValue::from_str(value.trim()).ok()?,
            ))
        });
        let Some((name, value)) = parsed else {
            return bad_request(&format!("bad header `{header}`\n"));
        };
        response.headers_mut().append(name, value);
    }
    response
}

/// Every value of `name` in `uri`'s query, percent-decoded, in order.
fn query_params<'u>(uri: &'u Uri, name: &'u str) -> impl Iterator<Item = String> + 'u {
    uri.query()
        .unwrap_or_default()
        .split('&')
        .filter_map(move |pair| {
            let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
            (key == name).then(|| percent_decode(value))
        })
}

/// The first value of `name` in `uri`'s query, percent-decoded.
fn query_param(uri: &Uri, name: &str) -> Option<String> {
    uri.query()?.split('&').find_map(|pair| {
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        (key == name).then(|| percent_decode(value))
    })
}

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = bytes
            .get(i + 1..i + 3)
            .and_then(|hex| std::str::from_utf8(hex).ok())
            .and_then(|hex| u8::from_str_radix(hex, 16).ok());
        match (bytes[i], hex) {
            (b'%', Some(byte)) => {
                out.push(byte);
                i += 3;
            }
            (byte, _) => {
                out.push(byte);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn bad_request(message: &str) -> Response<Body> {
    body(
        StatusCode::BAD_REQUEST,
        "text/plain",
        message.as_bytes().to_vec(),
    )
}

/// One request to the [`Proxy`]: logged, then forwarded or tunnelled.
/// Upstream failures answer `502`.
async fn proxy(req: Request<Incoming>, seen: Arc<Mutex<Vec<String>>>) -> Response<Body> {
    seen.lock()
        .unwrap()
        .push(format!("{} {}", req.method(), req.uri()));
    let Some(authority) = req.uri().authority().map(|a| a.to_string()) else {
        return bad_request("a proxy takes absolute-form requests and CONNECT\n");
    };
    let upstream = match tokio::net::TcpStream::connect(&authority).await {
        Ok(stream) => stream,
        Err(err) => return bad_gateway(&format!("cannot reach {authority}: {err}\n")),
    };

    if req.method() == Method::CONNECT {
        tokio::spawn(async move {
            if let Ok(upgraded) = hyper::upgrade::on(req).await {
                let mut client = TokioIo::new(upgraded);
                let mut upstream = upstream;
                let _ = tokio::io::copy_bidirectional(&mut client, &mut upstream).await;
            }
        });
        return body(StatusCode::OK, "text/plain", Vec::new());
    }

    let (mut parts, incoming) = req.into_parts();
    let origin_form = parts
        .uri
        .path_and_query()
        .map_or("/", |pq| pq.as_str())
        .to_owned();
    let Ok(uri) = origin_form.parse() else {
        return bad_request("bad request target\n");
    };
    parts.uri = uri;
    let request_body = match incoming.collect().await {
        Ok(collected) => collected.to_bytes(),
        Err(err) => return bad_gateway(&format!("cannot read the request body: {err}\n")),
    };
    let (mut sender, connection) =
        match hyper::client::conn::http1::handshake(TokioIo::new(upstream)).await {
            Ok(pair) => pair,
            Err(err) => return bad_gateway(&format!("{authority}: {err}\n")),
        };
    tokio::spawn(connection);
    let response = match sender
        .send_request(Request::from_parts(parts, Full::new(request_body)))
        .await
    {
        Ok(response) => response,
        Err(err) => return bad_gateway(&format!("{authority}: {err}\n")),
    };
    let (parts, incoming) = response.into_parts();
    match incoming.collect().await {
        Ok(collected) => Response::from_parts(parts, Body::full(collected.to_bytes())),
        Err(err) => bad_gateway(&format!("{authority}: {err}\n")),
    }
}

fn bad_gateway(message: &str) -> Response<Body> {
    body(
        StatusCode::BAD_GATEWAY,
        "text/plain",
        message.as_bytes().to_vec(),
    )
}

async fn echo(req: Request<Incoming>) -> Response<Body> {
    let (parts, incoming) = req.into_parts();
    let bytes = match incoming.collect().await {
        Ok(collected) => collected.to_bytes(),
        Err(_) => Bytes::new(),
    };
    let headers: Vec<Value> = parts
        .headers
        .iter()
        .map(|(name, value)| json!([name.as_str(), String::from_utf8_lossy(value.as_bytes())]))
        .collect();
    let doc = json!({
        "method": parts.method.as_str(),
        "uri": parts.uri.to_string(),
        "headers": headers,
        "body": String::from_utf8_lossy(&bytes),
        "body_hex": hex(&bytes),
    });
    body(
        StatusCode::OK,
        "application/json",
        doc.to_string().into_bytes(),
    )
}

/// `/sink`: the body counted and hashed frame by frame, never held whole.
async fn sink(req: Request<Incoming>) -> Response<Body> {
    let (parts, mut incoming) = req.into_parts();
    let mut len = 0u64;
    let mut hash = FNV_OFFSET;
    while let Some(frame) = incoming.frame().await {
        let Ok(frame) = frame else {
            return bad_request("the request body failed\n");
        };
        if let Ok(data) = frame.into_data() {
            len += data.len() as u64;
            hash = fnv1a64_update(hash, &data);
        }
    }
    let headers: Vec<Value> = parts
        .headers
        .iter()
        .map(|(name, value)| json!([name.as_str(), String::from_utf8_lossy(value.as_bytes())]))
        .collect();
    let doc = json!({
        "method": parts.method.as_str(),
        "headers": headers,
        "bytes": len,
        "fnv1a64": format!("{hash:016x}"),
    });
    body(
        StatusCode::OK,
        "application/json",
        doc.to_string().into_bytes(),
    )
}

const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
const FNV_PRIME: u64 = 0x0100_0000_01b3;

/// FNV-1a 64 of `bytes`, as `/sink` reports it.
pub fn fnv1a64(bytes: &[u8]) -> u64 {
    fnv1a64_update(FNV_OFFSET, bytes)
}

/// Continues an FNV-1a 64 `hash` (start from [`fnv1a64`] of `b""`) with
/// `bytes`.
pub fn fnv1a64_update(hash: u64, bytes: &[u8]) -> u64 {
    bytes.iter().fold(hash, |hash, &byte| {
        (hash ^ u64::from(byte)).wrapping_mul(FNV_PRIME)
    })
}

/// Lowercase hex, two digits a byte.
pub fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        out.push(char::from(DIGITS[usize::from(byte >> 4)]));
        out.push(char::from(DIGITS[usize::from(byte & 0xF)]));
    }
    out
}

fn body(status: StatusCode, content_type: &str, bytes: Vec<u8>) -> Response<Body> {
    let mut response = Response::new(Body::full(Bytes::from(bytes)));
    *response.status_mut() = status;
    if let Ok(value) = content_type.parse() {
        response.headers_mut().insert(CONTENT_TYPE, value);
    }
    response
}

/// The server's response bodies: bytes sent at once, or after a wait (the
/// headers go first). Its length is known either way, so it is sent with a
/// `Content-Length`.
struct Body {
    wait: Option<Pin<Box<tokio::time::Sleep>>>,
    bytes: Option<Bytes>,
    len: u64,
}

impl Body {
    fn full(bytes: Bytes) -> Self {
        Body {
            wait: None,
            len: bytes.len() as u64,
            bytes: Some(bytes),
        }
    }

    fn delayed(bytes: Bytes, delay: Duration) -> Self {
        Body {
            wait: Some(Box::pin(tokio::time::sleep(delay))),
            ..Body::full(bytes)
        }
    }
}

impl hyper::body::Body for Body {
    type Data = Bytes;
    type Error = Infallible;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, Infallible>>> {
        if let Some(wait) = &mut self.wait {
            if wait.as_mut().poll(cx).is_pending() {
                return Poll::Pending;
            }
            self.wait = None;
        }
        Poll::Ready(
            self.bytes
                .take()
                .filter(|bytes| !bytes.is_empty())
                .map(|bytes| Ok(Frame::data(bytes))),
        )
    }

    fn is_end_stream(&self) -> bool {
        self.wait.is_none() && self.bytes.as_ref().is_none_or(Bytes::is_empty)
    }

    fn size_hint(&self) -> SizeHint {
        SizeHint::with_exact(self.len)
    }
}

/// A JSON document of exactly `len` bytes (`len >= 2`): `[`, compact records
/// separated by `,`, spaces to fill the last few bytes, `]`. The same `len`
/// always gives the same bytes.
pub fn json_body(len: usize) -> Vec<u8> {
    assert!(len >= 2, "the smallest JSON array is `[]`");
    let mut out = Vec::with_capacity(len);
    out.push(b'[');
    let mut item = Vec::with_capacity(256);
    for i in 0u64.. {
        item.clear();
        if i > 0 {
            item.push(b',');
        }
        record(i, &mut item);
        if out.len() + item.len() + 1 > len {
            break;
        }
        out.extend_from_slice(&item);
    }
    out.resize(len - 1, b' ');
    out.push(b']');
    out
}

/// One record. Values come from a hash of `i`, so they vary but are
/// reproducible; `note` holds an escaped quote and an escaped newline.
fn record(i: u64, out: &mut Vec<u8>) {
    let x = i
        .wrapping_mul(6_364_136_223_846_793_005)
        .wrapping_add(1_442_695_040_888_963_407);
    let owner = (x >> 40) % 10_000;
    write!(
        out,
        r#"{{"id":{i},"name":"item-{i}","active":{},"score":{}.{:02},"tags":["t{}","t{}"],"owner":{{"id":{owner},"email":"user{owner}@example.com"}},"note":"said \"hi\"\nthen left"}}"#,
        x >> 63 == 1,
        (x >> 8) % 1000,
        (x >> 20) % 100,
        (x >> 30) % 10,
        (x >> 34) % 10,
    )
    .expect("writing to a Vec cannot fail");
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead, BufReader, Read as _};
    use std::net::TcpStream;
    use std::time::{Duration, Instant};

    use super::*;

    #[test]
    fn json_body_has_the_exact_length_and_parses() {
        for len in [2, 3, 50, 300, 4096, 100_000] {
            let bytes = json_body(len);
            assert_eq!(bytes.len(), len, "len {len}");
            let doc: Value = serde_json::from_slice(&bytes).expect("valid JSON");
            assert!(doc.is_array());
        }
        let doc: Value = serde_json::from_slice(&json_body(4096)).unwrap();
        assert_eq!(doc[0]["note"], "said \"hi\"\nthen left");
        assert_eq!(doc[1]["id"], 1);
    }

    #[test]
    fn json_body_is_deterministic() {
        assert_eq!(json_body(10_000), json_body(10_000));
    }

    /// Sends a raw HTTP/1.1 request and returns the status line and body.
    fn get(addr: SocketAddr, request: &str) -> (String, String) {
        let (status, _, body) = exchange(addr, request);
        (status, body)
    }

    /// Sends a raw HTTP/1.1 request and returns the status line, the header
    /// lines (lowercase) and the body.
    fn exchange(addr: SocketAddr, request: &str) -> (String, Vec<String>, String) {
        let mut stream = TcpStream::connect(addr).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        stream.write_all(request.as_bytes()).unwrap();
        read_response(&mut BufReader::new(stream))
    }

    fn read_response(reader: &mut impl BufRead) -> (String, Vec<String>, String) {
        let mut status = String::new();
        reader.read_line(&mut status).unwrap();
        let mut length = 0;
        let mut headers = Vec::new();
        loop {
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            if line == "\r\n" {
                break;
            }
            let line = line.trim().to_ascii_lowercase();
            if let Some(v) = line.strip_prefix("content-length:") {
                length = v.trim().parse().unwrap();
            }
            headers.push(line);
        }
        let mut body = vec![0; length];
        reader.read_exact(&mut body).unwrap();
        (
            status.trim().to_owned(),
            headers,
            String::from_utf8(body).unwrap(),
        )
    }

    #[test]
    fn redirects_point_to_the_next_hop() {
        let addr = spawn(0).unwrap();
        let (status, headers, _) = exchange(addr, "GET /redirect/2 HTTP/1.1\r\nHost: x\r\n\r\n");
        assert_eq!(status, "HTTP/1.1 302 Found");
        assert!(
            headers.contains(&"location: /redirect/1".to_owned()),
            "{headers:?}"
        );

        let (status, headers, _) = exchange(
            addr,
            "GET /redirect/1?status=307&a=b HTTP/1.1\r\nHost: x\r\n\r\n",
        );
        assert_eq!(status, "HTTP/1.1 307 Temporary Redirect");
        assert!(
            headers.contains(&"location: /redirect/0?status=307&a=b".to_owned()),
            "{headers:?}"
        );

        let (status, body) = get(addr, "POST /redirect/0 HTTP/1.1\r\nHost: x\r\n\r\n");
        assert_eq!(status, "HTTP/1.1 200 OK");
        let doc: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(doc["method"], "POST");

        let (status, headers, _) = exchange(
            addr,
            "GET /redirect-to?url=http%3A%2F%2Fexample.test%2Fa%3Fb%3Dc&status=308 HTTP/1.1\r\n\
             Host: x\r\n\r\n",
        );
        assert_eq!(status, "HTTP/1.1 308 Permanent Redirect");
        assert!(
            headers.contains(&"location: http://example.test/a?b=c".to_owned()),
            "{headers:?}"
        );

        let (status, _) = get(addr, "GET /redirect-to HTTP/1.1\r\nHost: x\r\n\r\n");
        assert_eq!(status, "HTTP/1.1 400 Bad Request");
        let (status, _) = get(addr, "GET /redirect/x HTTP/1.1\r\nHost: x\r\n\r\n");
        assert_eq!(status, "HTTP/1.1 400 Bad Request");
    }

    #[test]
    fn the_proxy_forwards_and_tunnels() {
        let target = spawn(0).unwrap();
        let proxy = spawn_proxy(0).unwrap();

        let (status, body) = get(
            proxy.addr,
            &format!("GET http://{target}/echo?a=1 HTTP/1.1\r\nHost: {target}\r\n\r\n"),
        );
        assert_eq!(status, "HTTP/1.1 200 OK");
        let doc: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(doc["uri"], "/echo?a=1");

        // A tunnel: after the 200, the stream reaches the target.
        let mut stream = TcpStream::connect(proxy.addr).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        write!(
            stream,
            "CONNECT {target} HTTP/1.1\r\nHost: {target}\r\n\r\n"
        )
        .unwrap();
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let (status, _, _) = read_response(&mut reader);
        assert_eq!(status, "HTTP/1.1 200 OK");
        stream
            .write_all(b"GET /echo HTTP/1.1\r\nHost: x\r\n\r\n")
            .unwrap();
        let (status, _, body) = read_response(&mut reader);
        assert_eq!(status, "HTTP/1.1 200 OK");
        let doc: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(doc["uri"], "/echo");

        let (status, _) = get(proxy.addr, "GET /echo HTTP/1.1\r\nHost: x\r\n\r\n");
        assert_eq!(status, "HTTP/1.1 400 Bad Request");

        assert_eq!(
            proxy.requests(),
            [
                format!("GET http://{target}/echo?a=1"),
                format!("CONNECT {target}"),
                "GET /echo".to_owned(),
            ]
        );
    }

    #[test]
    fn respond_sends_the_status_headers_and_body_asked_for() {
        let addr = spawn(0).unwrap();
        let started = Instant::now();
        let (status, headers, body) = exchange(
            addr,
            "POST /respond?status=201&header=Set-Cookie:a%3D1%3B%20Path%3D%2F\
             &header=X-Many:1&header=set-cookie:b%3D2&delay_ms=100&body_delay_ms=100 HTTP/1.1\r\n\
             Host: x\r\nContent-Length: 3\r\n\r\n\x1f\x00z",
        );
        assert!(started.elapsed() >= Duration::from_millis(200));
        assert_eq!(status, "HTTP/1.1 201 Created");
        let ours: Vec<&str> = headers
            .iter()
            .map(String::as_str)
            .filter(|line| line.starts_with("set-cookie") || line.starts_with("x-"))
            .collect();
        assert_eq!(
            ours,
            ["set-cookie: a=1; path=/", "set-cookie: b=2", "x-many: 1"]
        );
        assert!(
            headers.contains(&"content-length: 3".to_owned()),
            "{headers:?}"
        );
        assert_eq!(body, "\x1f\x00z");

        let (status, _, body) = exchange(addr, "GET /respond HTTP/1.1\r\nHost: x\r\n\r\n");
        assert_eq!(status, "HTTP/1.1 200 OK");
        assert_eq!(body, "");
    }

    #[test]
    fn serves_json_echo_and_404() {
        let addr = spawn(0).unwrap();

        let (status, body) = get(addr, "GET /json/1000 HTTP/1.1\r\nHost: x\r\n\r\n");
        assert_eq!(status, "HTTP/1.1 200 OK");
        assert_eq!(body.as_bytes(), json_body(1000));

        let (status, body) = get(
            addr,
            "POST /echo?a=1 HTTP/1.1\r\nHost: x\r\nX-Test: yes\r\nContent-Length: 5\r\n\r\nhello",
        );
        assert_eq!(status, "HTTP/1.1 200 OK");
        let doc: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(doc["method"], "POST");
        assert_eq!(doc["uri"], "/echo?a=1");
        assert_eq!(doc["body"], "hello");
        assert_eq!(doc["body_hex"], "68656c6c6f");
        assert!(
            doc["headers"]
                .as_array()
                .unwrap()
                .contains(&json!(["x-test", "yes"]))
        );

        let (status, _) = get(addr, "GET /nope HTTP/1.1\r\nHost: x\r\n\r\n");
        assert_eq!(status, "HTTP/1.1 404 Not Found");
        let (status, _) = get(addr, "GET /respond?status=abc HTTP/1.1\r\nHost: x\r\n\r\n");
        assert_eq!(status, "HTTP/1.1 400 Bad Request");
        let (status, _) = get(
            addr,
            "GET /respond?header=nocolon HTTP/1.1\r\nHost: x\r\n\r\n",
        );
        assert_eq!(status, "HTTP/1.1 400 Bad Request");
        let (status, _) = get(addr, "GET /json/1 HTTP/1.1\r\nHost: x\r\n\r\n");
        assert_eq!(status, "HTTP/1.1 400 Bad Request");
    }

    #[test]
    fn sink_counts_and_hashes_the_body() {
        let addr = spawn(0).unwrap();
        let (status, body) = get(
            addr,
            "PUT /sink HTTP/1.1\r\nHost: x\r\nTransfer-Encoding: chunked\r\n\r\n\
             3\r\nhel\r\n2\r\nlo\r\n0\r\n\r\n",
        );
        assert_eq!(status, "HTTP/1.1 200 OK");
        let doc: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(doc["method"], "PUT");
        assert_eq!(doc["bytes"], 5);
        assert_eq!(doc["fnv1a64"], format!("{:016x}", fnv1a64(b"hello")));
    }

    #[test]
    fn fnv1a64_matches_the_reference() {
        // Test vectors of the FNV reference (isthe.com/chongo/tech/comp/fnv).
        assert_eq!(fnv1a64(b""), 0xcbf2_9ce4_8422_2325);
        assert_eq!(fnv1a64(b"a"), 0xaf63_dc4c_8601_ec8c);
        assert_eq!(fnv1a64(b"foobar"), 0x8594_4171_f739_67e8);
        assert_eq!(fnv1a64_update(fnv1a64(b"foo"), b"bar"), fnv1a64(b"foobar"));
        assert_eq!(hex(&[0x00, 0x7f, 0xff]), "007fff");
    }

    #[test]
    fn hang_never_answers() {
        let addr = spawn(0).unwrap();
        let mut stream = TcpStream::connect(addr).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_millis(300)))
            .unwrap();
        stream
            .write_all(b"GET /hang HTTP/1.1\r\nHost: x\r\n\r\n")
            .unwrap();
        let mut buf = [0; 1];
        let err = stream.read(&mut buf).unwrap_err();
        assert!(
            matches!(
                err.kind(),
                io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
            ),
            "{err:?}"
        );
    }
}
