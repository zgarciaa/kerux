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
//! Each request and its outcome is a `tracing` `debug` event. They, and
//! the errors, show the request's URL and headers as
//! [`PreparedRequest::shown_url`] and [`PreparedRequest::shown_headers`]
//! give them: secrets as `***`. Headers that hold a secret are marked
//! sensitive and are not sent to another origin on a redirect.

mod body;

use std::io;
use std::sync::{Arc, OnceLock};
use std::thread::JoinHandle;
use std::time::Instant;

use kerux_core::{
    HttpClient, HttpError, MAX_BODY_BYTES, PreparedRequest, Redirects, RequestHandle, Response,
};
use reqwest::header::{
    AUTHORIZATION, CONTENT_ENCODING, CONTENT_LENGTH, CONTENT_TYPE, COOKIE, HeaderName, HeaderValue,
    LOCATION, PROXY_AUTHORIZATION, TRANSFER_ENCODING, WWW_AUTHENTICATE,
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
        // The timeout runs from now: building the client on the first
        // request counts against it.
        let deadline = request
            .options
            .timeout
            .map(|limit| (tokio::time::Instant::now() + limit, limit));
        let task = self.runtime.spawn(async move {
            let client = match client.get_or_init(build_client) {
                Ok(client) => client.clone(),
                Err(why) => return Err(HttpError::Engine(why.clone())),
            };
            execute(&client, request, body_cap, deadline).await
        });
        let abort = task.abort_handle();
        RequestHandle::new(
            async move {
                match task.await {
                    Ok(result) => result,
                    Err(err) if err.is_cancelled() => Err(HttpError::Cancelled),
                    Err(err) if err.is_panic() => {
                        Err(HttpError::Engine("the request task panicked".into()))
                    }
                    Err(err) => Err(HttpError::Engine(err.to_string())),
                }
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
/// OS store, the proxy settings of the environment and the system, and no
/// redirects (`execute` follows them).
fn build_client() -> Result<reqwest::Client, String> {
    // reqwest's `rustls-no-provider` uses the process-wide provider. An
    // error means one is installed already, which is as good.
    let _ = rustls::crypto::ring::default_provider().install_default();
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|err| format!("cannot build the HTTP client: {}", chain(&err)))
}

/// Sends `request`, failing with [`HttpError::Timeout`] at `deadline` (its
/// timeout, counted from `send`).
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
    let result = match deadline {
        Some((at, limit)) => tokio::time::timeout_at(at, exchange(client, request, body_cap))
            .await
            .unwrap_or(Err(HttpError::Timeout(limit))),
        None => exchange(client, request, body_cap).await,
    };
    match &result {
        Ok(response) => tracing::debug!(
            status = response.status,
            elapsed = ?response.elapsed,
            body_bytes = response.body.len(),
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
) -> Result<Response, HttpError> {
    let redirects = request.options.redirects;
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
        let from = current.url().clone();
        let response = client.execute(sending).await.map_err(error)?;
        let Redirects::Follow { max } = redirects else {
            break response;
        };
        let Some(location) = redirect_target(&response, &from) else {
            break response;
        };
        if followed == max {
            return Err(HttpError::TooManyRedirects { max });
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

    let status = response.status().as_u16();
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
    // Read chunk by chunk into one buffer sized from Content-Length: the
    // body exists once, and reading stops at the cap. Stopping early drops
    // the connection instead of returning it to the pool.
    let expected = response.content_length().map_or(0, |len| {
        usize::try_from(len).unwrap_or(usize::MAX).min(body_cap)
    });
    let mut body = Vec::with_capacity(expected);
    let mut truncated = false;
    while let Some(chunk) = response.chunk().await.map_err(error)? {
        let room = body_cap - body.len();
        if chunk.len() > room {
            body.extend_from_slice(&chunk[..room]);
            truncated = true;
            break;
        }
        body.extend_from_slice(&chunk);
    }
    Ok(Response {
        status,
        headers,
        body,
        truncated,
        elapsed: started.elapsed(),
    })
}

/// The request as reqwest takes it, without its body (`exchange` adds it):
/// headers appended in order (repeated names are sent as separate headers),
/// those that hold a secret marked sensitive. Errors show the URL with its
/// secrets hidden and never a header's value.
fn build(
    client: &reqwest::Client,
    request: PreparedRequest,
) -> Result<reqwest::Request, HttpError> {
    let method = Method::from_bytes(request.method.as_bytes())
        .map_err(|_| HttpError::InvalidRequest(format!("bad method `{}`", request.method)))?;
    let url = Url::parse(&request.url).map_err(|err| {
        HttpError::InvalidRequest(format!("bad URL `{}`: {err}", request.shown_url()))
    })?;
    let mut builder = client.request(method, url);
    for (i, (name, value)) in request.headers.iter().enumerate() {
        let name = HeaderName::from_bytes(name.as_bytes())
            .map_err(|_| HttpError::InvalidRequest(format!("bad header name `{name}`")))?;
        let mut value = HeaderValue::from_bytes(value.as_bytes())
            .map_err(|_| HttpError::InvalidRequest(format!("bad value for header `{name}`")))?;
        value.set_sensitive(request.is_secret_header(i));
        builder = builder.header(name, value);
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

/// reqwest's error without its URL, which may hold a secret (an API key in
/// the query): the caller knows which request failed.
fn error(err: reqwest::Error) -> HttpError {
    let err = err.without_url();
    if err.is_builder() {
        HttpError::InvalidRequest(chain(&err))
    } else {
        HttpError::Network(chain(&err))
    }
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
