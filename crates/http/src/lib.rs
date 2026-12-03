//! `HttpClient` for `kerux-core`, built on reqwest + rustls on tokio
//! (Phase 0, milestone 5).
//!
//! [`HttpEngine`] owns the engine thread and its tokio runtime. `send`
//! spawns the request on that runtime and returns at once; the returned
//! [`RequestHandle`] can be awaited on any executor (GPUI's, in the app), and
//! cancelling it aborts the tokio task.

use std::io;
use std::sync::{Arc, OnceLock};
use std::thread::JoinHandle;
use std::time::Instant;

use kerux_core::{HttpClient, HttpError, MAX_BODY_BYTES, PreparedRequest, RequestHandle, Response};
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
        let task = self.runtime.spawn(async move {
            let client = match client.get_or_init(build_client) {
                Ok(client) => client.clone(),
                Err(why) => return Err(HttpError::Engine(why.clone())),
            };
            execute(&client, request, body_cap).await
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
/// OS store.
fn build_client() -> Result<reqwest::Client, String> {
    // reqwest's `rustls-no-provider` uses the process-wide provider. An
    // error means one is installed already, which is as good.
    let _ = rustls::crypto::ring::default_provider().install_default();
    reqwest::Client::builder()
        .build()
        .map_err(|err| format!("cannot build the HTTP client: {}", chain(&err)))
}

async fn execute(
    client: &reqwest::Client,
    request: PreparedRequest,
    body_cap: usize,
) -> Result<Response, HttpError> {
    let method = reqwest::Method::from_bytes(request.method.as_bytes())
        .map_err(|_| HttpError::InvalidRequest(format!("bad method `{}`", request.method)))?;
    let url = reqwest::Url::parse(&request.url)
        .map_err(|err| HttpError::InvalidRequest(format!("bad URL `{}`: {err}", request.url)))?;
    let mut builder = client.request(method, url);
    for (name, value) in &request.headers {
        builder = builder.header(name, value);
    }
    if !request.body.is_empty() {
        builder = builder.body(request.body);
    }

    let started = Instant::now();
    let mut response = builder.send().await.map_err(error)?;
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

fn error(err: reqwest::Error) -> HttpError {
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
