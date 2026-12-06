//! `HttpClient` for `kerux-core`, built on reqwest + rustls on tokio
//! (Phase 0, milestone 5).
//!
//! [`HttpEngine`] owns the engine thread and its tokio runtime. `send`
//! spawns the request on that runtime and returns at once; the returned
//! [`RequestHandle`] can be awaited on any executor (GPUI's, in the app), and
//! cancelling it aborts the tokio task.
//!
//! Each request follows its own [`SendOptions`](kerux_core::SendOptions):
//! the timeout covers the whole exchange, and redirects are followed here
//! rather than by reqwest, so that requests with different redirect
//! settings share one client and its connection pool. Proxies come from
//! `HTTP_PROXY`, `HTTPS_PROXY`, `ALL_PROXY` and `NO_PROXY`, then from the
//! Windows or macOS system settings.
//!
//! Bodies arrive encoded by `core` as bytes and files; the files are
//! checked before the request goes out and streamed while it is sent
//! (`body`), so a large upload is never held in memory.
//!
//! Responses are read into [`Response`]: bodies decoded from their
//! `Content-Encoding` while they arrive (`decode`), so the wire size is
//! kept and the body cap applies to the decoded bytes; cookies parsed, and
//! kept in the request's [`CookieJar`](kerux_core::CookieJar) when it has one; sizes and the
//! time to the headers and to the last byte. Errors are typed (DNS,
//! connect, TLS, timeout, ...): host names are resolved here (`dns`) so
//! that a failed lookup is told apart from a refused connection.
//!
//! Each request and its outcome is a `tracing` `debug` event. They, and
//! the errors, show the request's URL and headers as
//! [`PreparedRequest::shown_url`] and [`PreparedRequest::shown_headers`]
//! give them: secrets as `***`. Headers that hold a secret, and the
//! cookies the jar adds, are marked sensitive; those headers are not sent
//! to another origin on a redirect.

mod body;
mod decode;
mod dns;

use std::io;
use std::sync::{Arc, OnceLock};
use std::thread::JoinHandle;
use std::time::{Instant, SystemTime};

use kerux_core::{
    Cookie, CookieUrl, HttpClient, HttpError, HttpErrorKind, MAX_BODY_BYTES, PreparedRequest,
    Redirects, RequestHandle, Response, ResponseSize, Timings,
};
use reqwest::header::{
    ACCEPT_ENCODING, AUTHORIZATION, CONTENT_ENCODING, CONTENT_LENGTH, CONTENT_TYPE, COOKIE,
    HeaderMap, HeaderName, HeaderValue, LOCATION, PROXY_AUTHORIZATION, SET_COOKIE,
    TRANSFER_ENCODING, WWW_AUTHENTICATE,
};
use reqwest::{Method, StatusCode, Url};
use tokio::runtime::{Builder, Handle};
use tokio::sync::oneshot;

/// How the engine's tokio runtime runs its tasks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flavor {
    /// Every task on the engine thread itself.
    CurrentThread,
    /// `workers` worker threads; the engine thread only owns the runtime.
    MultiThread { workers: usize },
}

impl Default for Flavor {
    /// Chosen by measurement in Phase 0 milestone 5
    /// (`docs/phase-0/m05-async-bridge.md`): with 2 workers, idle RSS and
    /// cancel latency were the same within noise, so one thread fewer wins.
    fn default() -> Self {
        Flavor::CurrentThread
    }
}

/// The engine thread with its tokio runtime, and the reqwest client that
/// runs on it. Dropping it stops the runtime, which drops every request
/// still in flight (their handles resolve to an engine error).
pub struct HttpEngine {
    runtime: Handle,
    /// Built on the first request, on the engine, so that an app that sends
    /// nothing pays neither the time nor the memory of the TLS setup.
    client: Arc<OnceLock<Result<reqwest::Client, String>>>,
    /// Bytes of body kept per response; the rest is not read.
    body_cap: usize,
    shutdown: Option<oneshot::Sender<()>>,
    thread: Option<JoinHandle<()>>,
}

impl HttpEngine {
    /// Starts the engine thread with a runtime of the given flavor.
    pub fn start(flavor: Flavor) -> io::Result<Self> {
        let runtime = match flavor {
            Flavor::CurrentThread => Builder::new_current_thread().enable_all().build()?,
            Flavor::MultiThread { workers } => Builder::new_multi_thread()
                .worker_threads(workers.max(1))
                .thread_name("kerux-engine-worker")
                .enable_all()
                .build()?,
        };
        let handle = runtime.handle().clone();
        let (shutdown, stopped) = oneshot::channel::<()>();
        let thread = std::thread::Builder::new()
            .name("kerux-engine".into())
            .spawn(move || {
                // Drives the current-thread runtime's tasks; with workers it
                // only keeps the runtime alive. Returns when the engine is
                // dropped; dropping the runtime then drops the tasks left.
                let _ = runtime.block_on(stopped);
            })?;
        Ok(HttpEngine {
            runtime: handle,
            client: Arc::new(OnceLock::new()),
            body_cap: MAX_BODY_BYTES,
            shutdown: Some(shutdown),
            thread: Some(thread),
        })
    }

    /// Keeps at most `bytes` of each response body instead of
    /// [`MAX_BODY_BYTES`]; a longer body is cut and flagged `truncated`.
    pub fn with_body_cap(mut self, bytes: usize) -> Self {
        self.body_cap = bytes;
        self
    }

    /// Tasks alive on the engine's runtime: requests in flight plus the
    /// connection tasks reqwest keeps. Tests use it to check that a cancel
    /// leaves nothing running.
    pub fn alive_tasks(&self) -> usize {
        self.runtime.metrics().num_alive_tasks()
    }
}

impl HttpClient for HttpEngine {
    fn send(&self, request: PreparedRequest) -> RequestHandle {
        let client = self.client.clone();
        let body_cap = self.body_cap;
        let shown = request.shown_url().to_owned();
        // The timeout runs from now: building the client on the first
        // request counts against it.
        let deadline = request
            .options
            .timeout
            .map(|limit| (tokio::time::Instant::now() + limit, limit));
        let task = self.runtime.spawn(async move {
            let client = match client.get_or_init(build_client) {
                Ok(client) => client.clone(),
                Err(why) => {
                    return Err(HttpError::new(&request, HttpErrorKind::Engine(why.clone())));
                }
            };
            execute(&client, request, body_cap, deadline).await
        });
        let abort = task.abort_handle();
        let url = shown.clone();
        RequestHandle::new(
            shown,
            async move {
                let kind = match task.await {
                    Ok(result) => return result,
                    Err(err) if err.is_cancelled() => HttpErrorKind::Cancelled,
                    Err(err) if err.is_panic() => {
                        HttpErrorKind::Engine("the request task panicked".into())
                    }
                    Err(err) => HttpErrorKind::Engine(err.to_string()),
                };
                Err(HttpError { url, kind })
            },
            move || abort.abort(),
        )
    }
}

impl Drop for HttpEngine {
    fn drop(&mut self) {
        if let Some(shutdown) = self.shutdown.take() {
            let _ = shutdown.send(());
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// The reqwest client: rustls with ring, certificates checked against the
/// OS store, the proxy settings of the environment and the system, the
/// system resolver behind typed errors, no redirects (`execute` follows
/// them) and no decompression (`exchange` decodes).
fn build_client() -> Result<reqwest::Client, String> {
    // reqwest's `rustls-no-provider` uses the process-wide provider. An
    // error means one is installed already, which is as good.
    let _ = rustls::crypto::ring::default_provider().install_default();
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .dns_resolver(Arc::new(dns::SystemResolver))
        .build()
        .map_err(|err| format!("cannot build the HTTP client: {}", chain(&err)))
}

/// Sends `request`, failing with [`HttpErrorKind::Timeout`] at `deadline`
/// (its timeout, counted from `send`).
async fn execute(
    client: &reqwest::Client,
    request: PreparedRequest,
    body_cap: usize,
    deadline: Option<(tokio::time::Instant, std::time::Duration)>,
) -> Result<Response, HttpError> {
    tracing::debug!(
        method = %request.method,
        url = %request.shown_url(),
        headers = ?request.shown_headers().collect::<Vec<_>>(),
        "sending request"
    );
    let url = request.shown_url().to_owned();
    let result = match deadline {
        Some((at, limit)) => tokio::time::timeout_at(at, exchange(client, request, body_cap))
            .await
            .unwrap_or(Err(HttpErrorKind::Timeout(limit))),
        None => exchange(client, request, body_cap).await,
    };
    let result = result.map_err(|kind| HttpError { url, kind });
    match &result {
        Ok(response) => tracing::debug!(
            status = response.status,
            first_byte = ?response.timings.first_byte,
            total = ?response.timings.total,
            wire_bytes = response.size.wire,
            body_bytes = response.size.decoded,
            truncated = response.truncated,
            "response"
        ),
        Err(error) => tracing::debug!(%error, "request failed"),
    }
    result
}

/// Sends `request`, follows its redirects, and reads the last response.
async fn exchange(
    client: &reqwest::Client,
    mut request: PreparedRequest,
    body_cap: usize,
) -> Result<Response, HttpErrorKind> {
    let redirects = request.options.redirects;
    // A `Cookie` header written by hand is sent as it is, and the jar adds
    // none, as an `Authorization` header by hand wins over an auth (Q29).
    let jar = request.options.cookies.take().filter(|_| {
        !request
            .headers
            .iter()
            .any(|(name, _)| name.eq_ignore_ascii_case("cookie"))
    });
    // Not sent to another origin on a redirect, like `Authorization`.
    let secret_headers: Vec<HeaderName> = request
        .redaction
        .headers
        .iter()
        .filter_map(|(i, _)| HeaderName::from_bytes(request.headers.get(*i)?.0.as_bytes()).ok())
        .collect();
    // Files are checked before anything is sent: a missing one fails here.
    let mut body = body::Plan::check(std::mem::take(&mut request.body)).await?;
    // Without its body, so each hop can clone it; the body is opened anew
    // for each request that sends it.
    let mut current = build(client, request)?;

    let started = Instant::now();
    let mut followed = 0;
    let mut response = loop {
        let mut sending = current
            .try_clone()
            .expect("a request without a body clones");
        if let Some(body) = &body {
            // Set even when it is 0, as curl does for an empty body; hyper
            // would send none. A Content-Length the request sets is kept.
            sending
                .headers_mut()
                .entry(CONTENT_LENGTH)
                .or_insert_with(|| HeaderValue::from(body.len()));
            *sending.body_mut() = Some(body.open().await?);
        }
        if let Some(jar) = &jar
            && let Some(cookies) = jar.header(cookie_url(sending.url()), SystemTime::now())
            && let Ok(mut value) = HeaderValue::from_str(&cookies)
        {
            value.set_sensitive(true);
            sending.headers_mut().insert(COOKIE, value);
        }
        let from = current.url().clone();
        let response = client.execute(sending).await.map_err(error)?;
        if let Some(jar) = &jar {
            jar.store(
                cookie_url(&from),
                set_cookies(response.headers()),
                SystemTime::now(),
            );
        }
        let Redirects::Follow { max } = redirects else {
            break response;
        };
        let Some(location) = redirect_target(&response, &from) else {
            break response;
        };
        if followed == max {
            return Err(HttpErrorKind::TooManyRedirects { max });
        }
        followed += 1;
        tracing::debug!(
            status = response.status().as_u16(),
            followed,
            "following a redirect"
        );
        if !redirect(
            &mut current,
            response.status(),
            &from,
            location,
            &secret_headers,
        ) {
            body = None;
        }
    };
    let first_byte = started.elapsed();
    let received = SystemTime::now();

    let status = response.status();
    let reason = status.canonical_reason().unwrap_or_default().to_owned();
    let headers = response
        .headers()
        .iter()
        .map(|(name, value)| {
            (
                name.as_str().to_owned(),
                String::from_utf8_lossy(value.as_bytes()).into_owned(),
            )
        })
        .collect();
    let cookies = set_cookies(response.headers())
        .filter_map(|header| Cookie::parse(header, received))
        .collect();
    let header_bytes = header_size(&response, &reason);

    // Read chunk by chunk and decoded as it comes into one buffer: the body
    // exists once, and reading stops at the cap. Stopping early drops the
    // connection instead of returning it to the pool.
    let (codings, encoding) = match decode::encoding(response.headers()) {
        decode::Encoding::Decoded(codings) => (codings, None),
        decode::Encoding::Unsupported(names) => (Vec::new(), Some(names)),
    };
    let expected = match (codings.is_empty(), response.content_length()) {
        (true, Some(len)) => usize::try_from(len).unwrap_or(usize::MAX),
        _ => 0,
    };
    let mut sink = decode::Capped::new(body_cap, expected);
    let mut wire = 0u64;
    {
        let mut decoder = decode::Decoder::new(&codings, &mut sink);
        let mut full = false;
        while let Some(chunk) = response.chunk().await.map_err(error)? {
            wire += chunk.len() as u64;
            match decoder.write(&chunk) {
                Ok(()) => {}
                Err(decode::Stop::Full) => {
                    full = true;
                    break;
                }
                Err(decode::Stop::Corrupt { coding, reason }) => {
                    return Err(corrupt(coding, reason));
                }
            }
        }
        if !full {
            match decoder.finish() {
                Ok(()) | Err(decode::Stop::Full) => {}
                Err(decode::Stop::Corrupt { coding, reason }) => {
                    return Err(corrupt(coding, reason));
                }
            }
        }
    }
    let decode::Capped {
        body, truncated, ..
    } = sink;
    Ok(Response {
        status: status.as_u16(),
        reason,
        headers,
        cookies,
        size: ResponseSize {
            headers: header_bytes,
            wire,
            decoded: body.len() as u64,
        },
        body,
        encoding,
        truncated,
        timings: Timings {
            first_byte,
            total: started.elapsed(),
        },
    })
}

fn corrupt(coding: &str, reason: String) -> HttpErrorKind {
    HttpErrorKind::Decode {
        encoding: coding.to_owned(),
        reason,
    }
}

/// The values of `headers`' `Set-Cookie`, in order; one that is not UTF-8
/// is skipped.
fn set_cookies(headers: &HeaderMap) -> impl Iterator<Item = &str> {
    headers
        .get_all(SET_COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
}

/// What cookies need of `url`.
fn cookie_url(url: &Url) -> CookieUrl<'_> {
    CookieUrl {
        secure: url.scheme() == "https",
        host: url.host_str().unwrap_or_default(),
        path: url.path(),
    }
}

/// The status line and headers as HTTP/1.1 sends them: `HTTP/1.1 200 OK`,
/// each `name: value`, every line with its CRLF, and the blank line.
fn header_size(response: &reqwest::Response, reason: &str) -> u64 {
    let version = format!("{:?}", response.version());
    // `HTTP/1.1 200 OK\r\n`: the code is always three digits.
    let status_line = version.len() + 1 + 3 + 1 + reason.len() + 2;
    let headers: usize = response
        .headers()
        .iter()
        .map(|(name, value)| name.as_str().len() + 2 + value.len() + 2)
        .sum();
    (status_line + headers + 2) as u64
}

/// The request as reqwest takes it, without its body (`exchange` adds it):
/// headers appended in order (repeated names are sent as separate headers),
/// those that hold a secret marked sensitive, and `Accept-Encoding: gzip,
/// deflate, br` unless the request sets one. Errors never show a header's
/// value.
fn build(
    client: &reqwest::Client,
    request: PreparedRequest,
) -> Result<reqwest::Request, HttpErrorKind> {
    let method = Method::from_bytes(request.method.as_bytes())
        .map_err(|_| HttpErrorKind::InvalidRequest(format!("bad method `{}`", request.method)))?;
    let url = Url::parse(&request.url)
        .map_err(|err| HttpErrorKind::InvalidRequest(format!("bad URL: {err}")))?;
    let mut builder = client.request(method, url);
    let mut accept_encoding = false;
    for (i, (name, value)) in request.headers.iter().enumerate() {
        let name = HeaderName::from_bytes(name.as_bytes())
            .map_err(|_| HttpErrorKind::InvalidRequest(format!("bad header name `{name}`")))?;
        let mut value = HeaderValue::from_bytes(value.as_bytes())
            .map_err(|_| HttpErrorKind::InvalidRequest(format!("bad value for header `{name}`")))?;
        value.set_sensitive(request.is_secret_header(i));
        accept_encoding |= name == ACCEPT_ENCODING;
        builder = builder.header(name, value);
    }
    if !accept_encoding {
        builder = builder.header(
            ACCEPT_ENCODING,
            HeaderValue::from_static(decode::ACCEPT_ENCODING),
        );
    }
    builder.build().map_err(error)
}

/// Where a redirect response points: a `301`, `302`, `303`, `307` or `308`
/// with a `Location` that resolves, against the URL it came from, to an
/// `http` or `https` URL. Anything else is not followed: it is the
/// response.
fn redirect_target(response: &reqwest::Response, from: &Url) -> Option<Url> {
    if !matches!(response.status().as_u16(), 301 | 302 | 303 | 307 | 308) {
        return None;
    }
    let location = response.headers().get(LOCATION)?.to_str().ok()?;
    let target = from.join(location).ok()?;
    matches!(target.scheme(), "http" | "https").then_some(target)
}

/// Turns `next` (the request that got `status`, without its body) into the
/// request to `to`, as browsers do (Fetch standard): a `303`, or a `301` or
/// `302` to a `POST`, becomes a `GET` without its body (`HEAD` stays
/// `HEAD`); `307` and `308` keep the method and the body. Credentials,
/// cookies and `secret_headers` (an API key's, say) are not sent to another
/// origin. Returns whether the body is still sent.
fn redirect(
    next: &mut reqwest::Request,
    status: StatusCode,
    from: &Url,
    to: Url,
    secret_headers: &[HeaderName],
) -> bool {
    let method = next.method();
    let to_get = match status.as_u16() {
        301 | 302 => method == Method::POST,
        303 => method != Method::GET && method != Method::HEAD,
        _ => false,
    };
    if to_get {
        *next.method_mut() = Method::GET;
        let headers = next.headers_mut();
        for name in [
            CONTENT_TYPE,
            CONTENT_LENGTH,
            CONTENT_ENCODING,
            TRANSFER_ENCODING,
        ] {
            headers.remove(name);
        }
    }
    if to.origin() != from.origin() {
        let headers = next.headers_mut();
        for name in [AUTHORIZATION, COOKIE, PROXY_AUTHORIZATION, WWW_AUTHENTICATE] {
            headers.remove(name);
        }
        for name in secret_headers {
            headers.remove(name);
        }
    }
    *next.url_mut() = to;
    !to_get
}

/// What a reqwest error was, without its URL, which may hold a secret (an
/// API key in the query): [`HttpError`] carries the shown one. A failed
/// lookup comes from `dns`, a TLS failure from rustls; any other failure
/// to reach the host is a connect error, and one after it a network error.
fn error(err: reqwest::Error) -> HttpErrorKind {
    let err = err.without_url();
    if err.is_builder() {
        return HttpErrorKind::InvalidRequest(chain(&err));
    }
    let mut source: Option<&(dyn std::error::Error + 'static)> = Some(&err);
    let mut deepest = None;
    while let Some(inner) = source {
        if let Some(failed) = inner.downcast_ref::<dns::LookupFailed>() {
            return HttpErrorKind::Dns {
                host: failed.host.clone(),
                reason: failed.reason.clone(),
            };
        }
        if let Some(tls) = tls_error(inner) {
            return HttpErrorKind::Tls(tls.to_string());
        }
        deepest = Some(inner);
        source = inner.source();
    }
    if err.is_connect() {
        // `error sending request: client error (Connect): tcp connect error:
        // <reason>`: the reason is what tells.
        let reason = deepest.map_or_else(|| chain(&err), ToString::to_string);
        HttpErrorKind::Connect(reason)
    } else {
        HttpErrorKind::Network(chain(&err))
    }
}

/// A rustls error, as itself or inside `io::Error`s: tokio-rustls wraps it
/// in one, and the connector in another. `io::Error::source` skips the
/// error it wraps, so the chain alone never reaches it.
fn tls_error<'e>(err: &'e (dyn std::error::Error + 'static)) -> Option<&'e rustls::Error> {
    if let Some(tls) = err.downcast_ref::<rustls::Error>() {
        return Some(tls);
    }
    let inner: &(dyn std::error::Error + 'static) = err.downcast_ref::<io::Error>()?.get_ref()?;
    tls_error(inner)
}

/// An error and its sources, `outer: inner: …`.
fn chain(err: &dyn std::error::Error) -> String {
    let mut out = err.to_string();
    let mut source = err.source();
    while let Some(inner) = source {
        let text = inner.to_string();
        if !out.contains(&text) {
            out.push_str(": ");
            out.push_str(&text);
        }
        source = inner.source();
    }
    out
}
