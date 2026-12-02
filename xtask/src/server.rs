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
//!   `[name, value]` pairs) and the body (UTF-8, lossy).
//!
//! Anything else is `404`. The server binds `127.0.0.1` only.

use std::convert::Infallible;
use std::io;
use std::io::Write as _;
use std::net::{SocketAddr, TcpListener};
use std::process::ExitCode;

use http_body_util::{BodyExt as _, Full};
use hyper::body::{Bytes, Incoming};
use hyper::header::CONTENT_TYPE;
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{Request, Response, StatusCode};
use hyper_util::rt::TokioIo;
use serde_json::{Value, json};

/// The largest `/json/<bytes>` body served.
pub const JSON_MAX_BYTES: usize = 512 * 1024 * 1024;

const USAGE: &str = "usage: cargo xtask bench-server [--port <port>]

Serves /hang, /json/<bytes> and /echo on 127.0.0.1 until stopped (Ctrl-C).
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
    let listener = TcpListener::bind(("127.0.0.1", port))?;
    listener.set_nonblocking(true)?;
    let addr = listener.local_addr()?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_io()
        .build()?;
    std::thread::Builder::new()
        .name("bench-server".into())
        .spawn(move || runtime.block_on(serve(listener)))?;
    Ok(addr)
}

async fn serve(listener: TcpListener) {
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
        tokio::spawn(async move {
            // A client that drops the connection (a cancelled request) ends
            // it with an error; that is expected here.
            let _ = http1::Builder::new()
                .serve_connection(TokioIo::new(stream), service_fn(handle))
                .await;
        });
    }
}

async fn handle(req: Request<Incoming>) -> Result<Response<Full<Bytes>>, Infallible> {
    let path = req.uri().path().to_owned();
    let response = if path == "/hang" {
        std::future::pending::<()>().await;
        unreachable!("a pending future never resolves")
    } else if path == "/echo" {
        echo(req).await
    } else if let Some(size) = path.strip_prefix("/json/") {
        match size.parse::<usize>() {
            Ok(len) if (2..=JSON_MAX_BYTES).contains(&len) => {
                body(StatusCode::OK, "application/json", json_body(len))
            }
            _ => body(
                StatusCode::BAD_REQUEST,
                "text/plain",
                format!("/json/<bytes> takes 2..={JSON_MAX_BYTES}\n").into_bytes(),
            ),
        }
    } else {
        body(StatusCode::NOT_FOUND, "text/plain", b"not found\n".to_vec())
    };
    Ok(response)
}

async fn echo(req: Request<Incoming>) -> Response<Full<Bytes>> {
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
    });
    body(
        StatusCode::OK,
        "application/json",
        doc.to_string().into_bytes(),
    )
}

fn body(status: StatusCode, content_type: &str, bytes: Vec<u8>) -> Response<Full<Bytes>> {
    let mut response = Response::new(Full::new(Bytes::from(bytes)));
    *response.status_mut() = status;
    if let Ok(value) = content_type.parse() {
        response.headers_mut().insert(CONTENT_TYPE, value);
    }
    response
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
    use std::io::{BufRead as _, BufReader, Read as _};
    use std::net::TcpStream;
    use std::time::Duration;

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
        let mut stream = TcpStream::connect(addr).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        stream.write_all(request.as_bytes()).unwrap();
        let mut reader = BufReader::new(stream);
        let mut status = String::new();
        reader.read_line(&mut status).unwrap();
        let mut length = 0;
        loop {
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            if line == "\r\n" {
                break;
            }
            if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                length = v.trim().parse().unwrap();
            }
        }
        let mut body = vec![0; length];
        reader.read_exact(&mut body).unwrap();
        (status.trim().to_owned(), String::from_utf8(body).unwrap())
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
        assert!(
            doc["headers"]
                .as_array()
                .unwrap()
                .contains(&json!(["x-test", "yes"]))
        );

        let (status, _) = get(addr, "GET /nope HTTP/1.1\r\nHost: x\r\n\r\n");
        assert_eq!(status, "HTTP/1.1 404 Not Found");
        let (status, _) = get(addr, "GET /json/1 HTTP/1.1\r\nHost: x\r\n\r\n");
        assert_eq!(status, "HTTP/1.1 400 Bad Request");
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
