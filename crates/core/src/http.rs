//! The `HttpClient` trait and its types: a prepared request goes in, a
//! [`RequestHandle`] comes out, and the handle resolves to the response or
//! an [`HttpError`]. Implementations live in `kerux-http`; this module uses
//! `std` only (no runtime, no `futures` crate), so `core` stays free of
//! them.

use std::fmt;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};
use std::time::Duration;

/// A request ready to go on the wire: variables resolved, the query string
/// encoded into `url`, the body encoded with its `Content-Type`, auth
/// applied. [`crate::prepare`] builds it from a
/// request file; the CLI and the GUI never build one by hand.
///
/// `Debug` prints the [shown](PreparedRequest::shown_url) URL and headers,
/// and `***` for a body that holds a secret, so it is safe to log.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct PreparedRequest {
    /// Any HTTP method token (`GET`, `POST`, or a custom one).
    pub method: String,
    /// With its query string, percent-encoded.
    pub url: String,
    /// In order; a name may repeat.
    pub headers: Vec<(String, String)>,
    pub body: RequestBody,
    pub options: SendOptions,
    /// What logs, errors and the history show in place of the values that
    /// hold a secret. Empty when none does.
    pub redaction: Redaction,
}

/// The parts of a [`PreparedRequest`] that hold a secret (a credential, or
/// a secret variable), as they may be shown.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Redaction {
    /// `url` with each secret as `***` (an API key in the query:
    /// `?api_key=***`); `None` when the URL holds none.
    pub url: Option<String>,
    /// The headers that hold a secret, by index into `headers`, each with the
    /// value shown: `Bearer ***`, `Basic ***`, `***`, or the value with each
    /// secret as `***`. In index order. They are not sent to another origin
    /// on a redirect.
    pub headers: Vec<(usize, String)>,
    /// The body holds a secret. A body is not shown redacted: whoever shows
    /// one (the history) leaves it out.
    pub body: bool,
}

impl PreparedRequest {
    /// The URL as logs and the history show it: each secret as `***`.
    pub fn shown_url(&self) -> &str {
        self.redaction.url.as_deref().unwrap_or(&self.url)
    }

    /// The headers as logs and the history show them, in order.
    pub fn shown_headers(&self) -> impl Iterator<Item = (&str, &str)> {
        let mut hidden = self.redaction.headers.iter().peekable();
        self.headers
            .iter()
            .enumerate()
            .map(
                move |(i, (name, value))| match hidden.next_if(|(at, _)| *at == i) {
                    Some((_, shown)) => (name.as_str(), shown.as_str()),
                    None => (name.as_str(), value.as_str()),
                },
            )
    }

    /// Whether the header at `index` holds a secret.
    pub fn is_secret_header(&self, index: usize) -> bool {
        self.redaction.headers.iter().any(|(at, _)| *at == index)
    }
}

impl fmt::Debug for PreparedRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        struct Hidden;
        impl fmt::Debug for Hidden {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(crate::vars::HIDDEN)
            }
        }
        let headers: Vec<_> = self.shown_headers().collect();
        let mut out = f.debug_struct("PreparedRequest");
        out.field("method", &self.method)
            .field("url", &self.shown_url())
            .field("headers", &headers);
        if self.redaction.body {
            out.field("body", &Hidden);
        } else {
            out.field("body", &self.body);
        }
        out.field("options", &self.options).finish()
    }
}

/// The bytes of a request body, in order: bytes encoded by
/// [`crate::prepare`] and files the client reads while it sends them, so a
/// large file is streamed rather than held. A body with no chunks is no
/// body.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RequestBody {
    /// No two [`BodyChunk::Bytes`] in a row.
    chunks: Vec<BodyChunk>,
}

/// A piece of a [`RequestBody`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BodyChunk {
    Bytes(Vec<u8>),
    /// The whole file, read when the request is sent. A file that cannot be
    /// opened fails the request with [`HttpError::BodyFile`].
    File(PathBuf),
}

impl RequestBody {
    /// A body of `bytes` (an empty body, not no body, when `bytes` is
    /// empty).
    pub fn bytes(bytes: impl Into<Vec<u8>>) -> Self {
        RequestBody {
            chunks: vec![BodyChunk::Bytes(bytes.into())],
        }
    }

    /// A body that is the file at `path`.
    pub fn file(path: impl Into<PathBuf>) -> Self {
        RequestBody {
            chunks: vec![BodyChunk::File(path.into())],
        }
    }

    /// `chunks` in order; adjacent bytes are joined.
    pub fn from_chunks(chunks: impl IntoIterator<Item = BodyChunk>) -> Self {
        let mut body = RequestBody::default();
        for chunk in chunks {
            body.push(chunk);
        }
        body
    }

    /// Appends `chunk`, joining it to the last one if both are bytes.
    pub fn push(&mut self, chunk: BodyChunk) {
        match (self.chunks.last_mut(), chunk) {
            (Some(BodyChunk::Bytes(last)), BodyChunk::Bytes(more)) => last.extend(more),
            (_, chunk) => self.chunks.push(chunk),
        }
    }

    /// Appends `bytes`.
    pub fn push_bytes(&mut self, bytes: &[u8]) {
        match self.chunks.last_mut() {
            Some(BodyChunk::Bytes(last)) => last.extend_from_slice(bytes),
            _ => self.chunks.push(BodyChunk::Bytes(bytes.to_vec())),
        }
    }

    /// No chunks: the request has no body.
    pub fn is_none(&self) -> bool {
        self.chunks.is_empty()
    }

    pub fn chunks(&self) -> &[BodyChunk] {
        &self.chunks
    }

    pub fn into_chunks(self) -> Vec<BodyChunk> {
        self.chunks
    }

    /// The files the body reads, in order.
    pub fn files(&self) -> impl Iterator<Item = &Path> {
        self.chunks.iter().filter_map(|chunk| match chunk {
            BodyChunk::File(path) => Some(path.as_path()),
            BodyChunk::Bytes(_) => None,
        })
    }

    /// The whole body when it holds no file; `None` if it reads one.
    pub fn as_bytes(&self) -> Option<&[u8]> {
        match self.chunks.as_slice() {
            [] => Some(&[]),
            [BodyChunk::Bytes(bytes)] => Some(bytes),
            _ => None,
        }
    }
}

impl From<Vec<u8>> for RequestBody {
    fn from(bytes: Vec<u8>) -> Self {
        RequestBody::bytes(bytes)
    }
}

/// How a request is sent: not part of the request file
/// ([Q28](../../../docs/open-questions.md#q28)); the caller sets them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SendOptions {
    /// The most the whole exchange may take, from sending the request to
    /// the last byte of the response body, redirects included. `None`: no
    /// limit.
    pub timeout: Option<Duration>,
    pub redirects: Redirects,
}

/// [Q28](../../../docs/open-questions.md#q28): 30 seconds.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(30);

/// [Q28](../../../docs/open-questions.md#q28): 10, reqwest's and
/// Postman's default.
pub const DEFAULT_MAX_REDIRECTS: u32 = 10;

impl Default for SendOptions {
    fn default() -> Self {
        SendOptions {
            timeout: Some(DEFAULT_TIMEOUT),
            redirects: Redirects::default(),
        }
    }
}

/// What a `3xx` response with a `Location` does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Redirects {
    /// Sends the next request, up to `max` times; one more redirect fails
    /// with [`HttpError::TooManyRedirects`].
    Follow { max: u32 },
    /// The `3xx` response is the response.
    Manual,
}

impl Default for Redirects {
    fn default() -> Self {
        Redirects::Follow {
            max: DEFAULT_MAX_REDIRECTS,
        }
    }
}

impl PreparedRequest {
    /// A request with no headers and no body.
    pub fn new(method: impl Into<String>, url: impl Into<String>) -> Self {
        PreparedRequest {
            method: method.into(),
            url: url.into(),
            ..Self::default()
        }
    }
}

/// The most body a response keeps ([Q22](../../../docs/open-questions.md#q22)):
/// 100 MiB. The rest is not read.
pub const MAX_BODY_BYTES: usize = 100 * 1024 * 1024;

/// A complete response: status, headers and the body, up to the client's
/// body cap ([`MAX_BODY_BYTES`] by default).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Response {
    pub status: u16,
    /// In order, as received. Values that are not UTF-8 are decoded lossily.
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    /// The body was longer than the cap: `body` holds its first bytes only.
    pub truncated: bool,
    /// From sending the request to the last byte of the body.
    pub elapsed: Duration,
}

/// Why a request produced no response.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HttpError {
    /// Cancelled through [`RequestHandle::cancel`], a [`Canceller`], or by
    /// dropping the handle.
    Cancelled,
    /// The request could not be built: a bad method, URL or header.
    InvalidRequest(String),
    /// [`SendOptions::timeout`] ran out before the last byte of the body.
    Timeout(Duration),
    /// A redirect came after following [`Redirects::Follow`]'s `max`.
    TooManyRedirects { max: u32 },
    /// A file of the body could not be opened or read: `path` as the
    /// request names it (resolved against the collection folder).
    BodyFile { path: PathBuf, reason: String },
    /// Connecting, TLS, writing the request or reading the response failed.
    Network(String),
    /// The client failed: its engine stopped or a request task panicked.
    Engine(String),
}

impl fmt::Display for HttpError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            HttpError::Cancelled => write!(f, "cancelled"),
            HttpError::InvalidRequest(why) => write!(f, "invalid request: {why}"),
            HttpError::Timeout(after) => write!(f, "timed out after {after:?}"),
            HttpError::TooManyRedirects { max } => {
                write!(f, "too many redirects (more than {max})")
            }
            HttpError::BodyFile { path, reason } => {
                write!(f, "cannot read body file `{}`: {reason}", path.display())
            }
            HttpError::Network(why) => write!(f, "network error: {why}"),
            HttpError::Engine(why) => write!(f, "HTTP engine error: {why}"),
        }
    }
}

impl std::error::Error for HttpError {}

/// Sends requests. The work runs wherever the implementation puts it (the
/// engine thread in `kerux-http`); `send` returns at once.
pub trait HttpClient: Send + Sync {
    fn send(&self, request: PreparedRequest) -> RequestHandle;
}

type ResultFuture = Pin<Box<dyn Future<Output = Result<Response, HttpError>> + Send>>;

/// A request in flight: a future of its result that can be cancelled.
///
/// Cancelling (through [`cancel`](Self::cancel), a [`Canceller`], or by
/// dropping the handle before it resolves) runs the implementation's abort
/// once and resolves the handle to [`HttpError::Cancelled`] at once, without
/// waiting for the abort to finish.
///
/// The handle can be awaited on any executor: it needs no runtime.
#[must_use = "dropping a RequestHandle cancels the request"]
pub struct RequestHandle {
    result: ResultFuture,
    cancel: Canceller,
    done: bool,
}

impl RequestHandle {
    /// Wraps an implementation's result future and its abort. `abort` runs
    /// at most once, on the first cancel.
    pub fn new(
        result: impl Future<Output = Result<Response, HttpError>> + Send + 'static,
        abort: impl FnOnce() + Send + 'static,
    ) -> Self {
        RequestHandle {
            result: Box::pin(result),
            cancel: Canceller {
                shared: Arc::new(Shared {
                    cancelled: AtomicBool::new(false),
                    abort: Mutex::new(Some(Box::new(abort))),
                    waker: Mutex::new(None),
                }),
            },
            done: false,
        }
    }

    /// A handle that has already failed with `error`.
    pub fn failed(error: HttpError) -> Self {
        Self::new(std::future::ready(Err(error)), || {})
    }

    /// Cancels the request.
    pub fn cancel(&self) {
        self.cancel.cancel();
    }

    /// A cloneable, thread-safe way to cancel this request while something
    /// else awaits the handle.
    pub fn canceller(&self) -> Canceller {
        self.cancel.clone()
    }
}

impl Future for RequestHandle {
    type Output = Result<Response, HttpError>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        assert!(!self.done, "RequestHandle polled after it resolved");
        if !self.cancel.is_cancelled() {
            // Register before checking again, so a cancel from another
            // thread between the two checks still wakes this task.
            *self.cancel.shared.waker.lock().unwrap() = Some(cx.waker().clone());
        }
        let outcome = if self.cancel.is_cancelled() {
            Poll::Ready(Err(HttpError::Cancelled))
        } else {
            self.result.as_mut().poll(cx)
        };
        if outcome.is_ready() {
            self.done = true;
        }
        outcome
    }
}

impl Drop for RequestHandle {
    fn drop(&mut self) {
        if !self.done {
            self.cancel.cancel();
        }
    }
}

impl fmt::Debug for RequestHandle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RequestHandle")
            .field("cancelled", &self.cancel.is_cancelled())
            .field("done", &self.done)
            .finish_non_exhaustive()
    }
}

/// Cancels the request of a [`RequestHandle`]; see
/// [`RequestHandle::canceller`].
#[derive(Clone)]
pub struct Canceller {
    shared: Arc<Shared>,
}

struct Shared {
    cancelled: AtomicBool,
    abort: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    waker: Mutex<Option<Waker>>,
}

impl Canceller {
    /// Cancels the request. Only the first call does anything.
    pub fn cancel(&self) {
        if self.shared.cancelled.swap(true, Ordering::AcqRel) {
            return;
        }
        let abort = self.shared.abort.lock().unwrap().take();
        if let Some(abort) = abort {
            abort();
        }
        let waker = self.shared.waker.lock().unwrap().take();
        if let Some(waker) = waker {
            waker.wake();
        }
    }

    pub fn is_cancelled(&self) -> bool {
        self.shared.cancelled.load(Ordering::Acquire)
    }
}

impl fmt::Debug for Canceller {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Canceller")
            .field("cancelled", &self.is_cancelled())
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicUsize;
    use std::task::Wake;
    use std::thread::{self, Thread};
    use std::time::Instant;

    use super::*;

    /// Wakes the thread that blocks on a future.
    struct Unpark(Thread);

    impl Wake for Unpark {
        fn wake(self: Arc<Self>) {
            self.0.unpark();
        }
    }

    fn block_on<F: Future>(future: F) -> F::Output {
        let mut future = std::pin::pin!(future);
        let waker = Waker::from(Arc::new(Unpark(thread::current())));
        let mut cx = Context::from_waker(&waker);
        loop {
            if let Poll::Ready(out) = future.as_mut().poll(&mut cx) {
                return out;
            }
            thread::park();
        }
    }

    fn response() -> Response {
        Response {
            status: 204,
            headers: vec![("x".into(), "y".into())],
            body: Vec::new(),
            truncated: false,
            elapsed: Duration::from_millis(1),
        }
    }

    /// A handle whose result never comes, and a count of its aborts.
    fn hanging() -> (RequestHandle, Arc<AtomicUsize>) {
        let aborts = Arc::new(AtomicUsize::new(0));
        let counter = aborts.clone();
        let handle = RequestHandle::new(std::future::pending(), move || {
            counter.fetch_add(1, Ordering::SeqCst);
        });
        (handle, aborts)
    }

    #[test]
    fn request_bodies_join_adjacent_bytes() {
        let body = RequestBody::from_chunks([
            BodyChunk::Bytes(b"a".to_vec()),
            BodyChunk::Bytes(b"b".to_vec()),
            BodyChunk::File("f".into()),
            BodyChunk::Bytes(b"c".to_vec()),
        ]);
        assert_eq!(
            body.chunks(),
            [
                BodyChunk::Bytes(b"ab".to_vec()),
                BodyChunk::File("f".into()),
                BodyChunk::Bytes(b"c".to_vec()),
            ]
        );
        assert_eq!(body.files().collect::<Vec<_>>(), [Path::new("f")]);
        assert_eq!(body.as_bytes(), None);
        assert_eq!(RequestBody::bytes("xy").as_bytes(), Some(&b"xy"[..]));
        assert!(RequestBody::default().is_none());
        assert_eq!(RequestBody::default().as_bytes(), Some(&b""[..]));
        assert!(!RequestBody::bytes("").is_none());
    }

    #[test]
    fn resolves_to_the_result() {
        let handle = RequestHandle::new(std::future::ready(Ok(response())), || {
            panic!("a finished request is not aborted")
        });
        assert_eq!(block_on(handle), Ok(response()));
    }

    #[test]
    fn failed_resolves_to_its_error() {
        let error = HttpError::InvalidRequest("bad URL".into());
        assert_eq!(block_on(RequestHandle::failed(error.clone())), Err(error));
    }

    #[test]
    fn cancel_aborts_once_and_resolves_to_cancelled() {
        let (handle, aborts) = hanging();
        let canceller = handle.canceller();
        handle.cancel();
        canceller.cancel();
        assert!(canceller.is_cancelled());
        assert_eq!(aborts.load(Ordering::SeqCst), 1);
        assert_eq!(block_on(handle), Err(HttpError::Cancelled));
        assert_eq!(aborts.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn a_cancel_from_another_thread_wakes_the_waiting_task() {
        let (handle, aborts) = hanging();
        let canceller = handle.canceller();
        let cancelled_at = thread::spawn(move || {
            thread::sleep(Duration::from_millis(50));
            let at = Instant::now();
            canceller.cancel();
            at
        });
        assert_eq!(block_on(handle), Err(HttpError::Cancelled));
        let latency = cancelled_at.join().unwrap().elapsed();
        assert!(latency < Duration::from_millis(50), "{latency:?}");
        assert_eq!(aborts.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn dropping_a_pending_handle_aborts() {
        let (handle, aborts) = hanging();
        drop(handle);
        assert_eq!(aborts.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn dropping_a_resolved_handle_does_not_abort() {
        let aborts = Arc::new(AtomicUsize::new(0));
        let counter = aborts.clone();
        let mut handle = RequestHandle::new(std::future::ready(Ok(response())), move || {
            counter.fetch_add(1, Ordering::SeqCst);
        });
        assert!(block_on(&mut handle).is_ok());
        drop(handle);
        assert_eq!(aborts.load(Ordering::SeqCst), 0);
    }
}
