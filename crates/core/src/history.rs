//! The history: every request sent, with its response, kept on this machine
//! only. [`Entry::new`] decides what is kept, so whatever stores it
//! (`kerux-storage`'s SQLite database) never sees a secret; [`History`] is
//! the store.
//!
//! What an entry hides, as `***`:
//!
//! - the request's secrets, through its shown URL, headers and body
//!   ([`Redaction`](crate::Redaction));
//! - credentials written by hand: an `Authorization` or
//!   `Proxy-Authorization` header, the cookies of a `Cookie` header, the
//!   password of `http://user:password@host/`;
//! - the cookie values of the response's `Set-Cookie` headers;
//! - all of those but the cookies wherever else they appear, the response's
//!   headers and body included, since a server may repeat what it was sent:
//!   as they are, percent-encoded or JSON-escaped. Other encodings (hex,
//!   UTF-16, an HTML escape) are not recognized.
//!
//! A credential the server creates (the token in a login's response body)
//! is not known to be one, and is kept.

use std::fmt;
use std::time::{Duration, SystemTime};

use crate::cookie::Cookie;
use crate::http::{BodyChunk, HttpError, PreparedRequest, RequestBody, Response};
use crate::prepare::{base64, encode_component};
use crate::vars::HIDDEN;

/// The most body bytes an entry keeps, request and response together
/// ([Q22](../../../docs/open-questions.md#q22)): 1 MiB. The request takes up
/// to half, the response the rest.
pub const MAX_ENTRY_BODY_BYTES: usize = 1024 * 1024;

/// How many entries a history keeps unless told otherwise.
pub const DEFAULT_MAX_ENTRIES: u32 = 1000;

/// A request that was sent and what came back, safe to store.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub sent_at: SystemTime,
    pub request: SentRequest,
    /// The response, or why there was none. The response's `size` is the
    /// one received; `truncated` also says that the history cut `body`.
    pub result: Result<Response, String>,
}

/// The request of an [`Entry`]: what a [`PreparedRequest`] shows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SentRequest {
    pub method: String,
    pub url: String,
    pub headers: Vec<(String, String)>,
    /// Files are kept as paths, not their contents.
    pub body: RequestBody,
    /// `body` is only the start of what was sent.
    pub truncated: bool,
}

impl Entry {
    /// The entry of `request`, sent at `sent_at`. It searches the response
    /// for secrets (up to 1 MiB of it): not for the UI thread.
    pub fn new(
        request: &PreparedRequest,
        result: &Result<Response, HttpError>,
        sent_at: SystemTime,
    ) -> Self {
        let secrets = Secrets::of(request);
        let (body, request_bytes, truncated) =
            secrets.hide_in_body(request.shown_body(), MAX_ENTRY_BODY_BYTES / 2);
        let sent = SentRequest {
            method: secrets.hide(&request.method),
            url: secrets.hide(request.shown_url()),
            headers: request
                .shown_headers()
                .map(|(name, value)| {
                    let value = if name.eq_ignore_ascii_case("cookie") {
                        hide_cookies(value)
                    } else {
                        secrets.hide(value)
                    };
                    (secrets.hide(name), value)
                })
                .collect(),
            body,
            truncated,
        };
        let result = match result {
            Ok(response) => Ok(secrets.hide_in_response(
                response,
                MAX_ENTRY_BODY_BYTES - request_bytes,
                sent_at,
            )),
            Err(error) => Err(secrets.hide(&error.kind.to_string())),
        };
        Entry {
            sent_at,
            request: sent,
            result,
        }
    }
}

/// The cookies that `headers`, received at `now`, set:
/// [`Response::cookies`] is not stored, but read from the headers.
pub fn cookies(headers: &[(String, String)], now: SystemTime) -> Vec<Cookie> {
    headers
        .iter()
        .filter(|(name, _)| name.eq_ignore_ascii_case("set-cookie"))
        .filter_map(|(_, value)| Cookie::parse(value, now))
        .collect()
}

/// A `Cookie` header with each value as `***`: `sid=***; theme=***`.
fn hide_cookies(header: &str) -> String {
    let pairs: Vec<String> = header.split(';').map(hide_cookie).collect();
    pairs.join(";")
}

/// `name=value` as `name=***`, and a nameless `value` as `***`. An empty
/// value stays empty.
fn hide_cookie(pair: &str) -> String {
    let (name, value) = match pair.find('=') {
        Some(at) => pair.split_at(at + 1),
        None => ("", pair),
    };
    if value.trim().is_empty() {
        return pair.to_owned();
    }
    format!("{name}{HIDDEN}")
}

/// What a request's entry must not hold.
struct Secrets {
    /// Each secret in each of its forms, the longest first, none empty: a
    /// secret that contains another is hidden whole.
    needles: Vec<Vec<u8>>,
    /// The first bytes of `needles`.
    starts: [bool; 256],
}

impl Secrets {
    fn of(request: &PreparedRequest) -> Self {
        let mut secrets: Vec<&str> = request
            .redaction
            .secrets
            .iter()
            .map(|secret| secret.expose())
            .collect();
        for (name, value) in &request.headers {
            if ["authorization", "proxy-authorization"]
                .iter()
                .any(|auth| name.eq_ignore_ascii_case(auth))
            {
                // Without its scheme, which is no secret: `Bearer`.
                let value = value.trim();
                let credentials = value.split_once(' ').map_or(value, |(_, rest)| rest);
                secrets.push(credentials.trim());
            } else if name.eq_ignore_ascii_case("cookie") {
                secrets.push(value.trim());
            }
        }
        let user_info = user_info(&request.url);
        let basic = user_info.map(|(all, _)| base64(all.as_bytes()));
        secrets.extend(user_info.map(|(_, password)| password));
        secrets.extend(basic.as_deref());

        let mut needles: Vec<Vec<u8>> = secrets
            .into_iter()
            .filter(|secret| !secret.is_empty())
            .flat_map(forms)
            .map(String::into_bytes)
            .collect();
        needles.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
        needles.dedup();
        let mut starts = [false; 256];
        for needle in &needles {
            starts[usize::from(needle[0])] = true;
        }
        Secrets { needles, starts }
    }

    /// The first `max` bytes of `bytes` with each secret as `***`. One that
    /// starts in them and ends after is hidden too.
    fn hide_bytes(&self, bytes: &[u8], max: usize) -> Vec<u8> {
        let end = bytes.len().min(max);
        if self.needles.is_empty() {
            return bytes[..end].to_vec();
        }
        let mut out = Vec::with_capacity(end);
        let mut at = 0;
        while at < end {
            let rest = &bytes[at..];
            let found = if self.starts[usize::from(rest[0])] {
                self.needles.iter().find(|n| rest.starts_with(n))
            } else {
                None
            };
            match found {
                Some(needle) => {
                    out.extend_from_slice(HIDDEN.as_bytes());
                    at += needle.len();
                }
                None => {
                    out.push(rest[0]);
                    at += 1;
                }
            }
        }
        // `***` can be longer than what it hides.
        out.truncate(max);
        out
    }

    fn hide(&self, text: &str) -> String {
        // Needles are whole UTF-8 strings, so what is left is UTF-8.
        String::from_utf8_lossy(&self.hide_bytes(text.as_bytes(), usize::MAX)).into_owned()
    }

    /// The first `max` bytes of `body`, how many were kept, and whether
    /// anything was left out.
    fn hide_in_body(&self, body: &RequestBody, max: usize) -> (RequestBody, usize, bool) {
        let mut out = RequestBody::default();
        let mut kept = 0;
        for chunk in body.chunks() {
            match chunk {
                BodyChunk::File(path) => {
                    let path = self.hide(&path.to_string_lossy());
                    out.push(BodyChunk::File(path.into()));
                }
                BodyChunk::Bytes(bytes) => {
                    let left = max - kept;
                    let hidden = self.hide_bytes(bytes, left);
                    kept += hidden.len();
                    out.push(BodyChunk::Bytes(hidden));
                    if bytes.len() > left {
                        return (out, kept, true);
                    }
                }
            }
        }
        (out, kept, false)
    }

    /// `response` as the entry keeps it, with up to `max` bytes of its body.
    fn hide_in_response(&self, response: &Response, max: usize, sent_at: SystemTime) -> Response {
        let headers: Vec<(String, String)> = response
            .headers
            .iter()
            .map(|(name, value)| {
                let value = if name.eq_ignore_ascii_case("set-cookie") {
                    let (pair, attributes) = value.split_at(value.find(';').unwrap_or(value.len()));
                    hide_cookie(pair) + &self.hide(attributes)
                } else {
                    self.hide(value)
                };
                (self.hide(name), value)
            })
            .collect();
        // Secrets cannot be found in a body that is still encoded.
        let max = if response.encoding.is_some() && !self.needles.is_empty() {
            0
        } else {
            max
        };
        Response {
            status: response.status,
            reason: response.reason.clone(),
            cookies: cookies(&headers, sent_at + response.timings.first_byte),
            headers,
            body: self.hide_bytes(&response.body, max),
            encoding: response.encoding.clone(),
            truncated: response.truncated || response.body.len() > max,
            size: response.size,
            timings: response.timings,
        }
    }
}

/// `secret` as a server may repeat it: as it is, percent-encoded, with
/// spaces as `+`, and in a JSON string (with `/` escaped or not).
fn forms(secret: &str) -> [String; 5] {
    let mut encoded = String::new();
    encode_component(secret, &mut encoded);
    let plus = encoded.replace("%20", "+");
    let json = secret
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n")
        .replace('\r', "\\r")
        .replace('\t', "\\t");
    let json_slash = json.replace('/', "\\/");
    [secret.to_owned(), encoded, plus, json, json_slash]
}

/// `user:password` of a URL that has them, and the password.
fn user_info(url: &str) -> Option<(&str, &str)> {
    let rest = url.split_once("://")?.1;
    let authority = &rest[..rest.find(['/', '?', '#']).unwrap_or(rest.len())];
    let (user_info, _) = authority.rsplit_once('@')?;
    let (_, password) = user_info.split_once(':')?;
    Some((user_info, password))
}

/// An entry's place in the history. Later entries have higher ids; an id is
/// never used again.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct EntryId(pub i64);

/// An entry as a list shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Summary {
    pub id: EntryId,
    pub sent_at: SystemTime,
    pub method: String,
    pub url: String,
    /// `None` when there was no response.
    pub status: Option<u16>,
    /// [`Timings::total`](crate::Timings::total) of the response.
    pub total: Option<Duration>,
}

/// Which entries a page holds: those that match every field set.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Filter {
    /// Text the URL contains, ignoring ASCII case. Empty: any URL.
    pub url: String,
    /// The exact method.
    pub method: Option<String>,
    pub status: Option<StatusFilter>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StatusFilter {
    /// One status: `404`.
    Code(u16),
    /// The statuses that start with a digit: `4` for `4xx`.
    Class(u8),
    /// No response: an error, or cancelled.
    Failed,
}

/// Keeps entries, up to a number of them: the oldest go first.
///
/// [`record`](History::record) returns at once. The other calls wait for the
/// entries recorded before them and for the disk: run them on a background
/// executor, never on the UI thread.
pub trait History: Send + Sync {
    /// Adds `entry` in the background. A failure is given by the next
    /// [`flush`](History::flush): a request never fails for its history.
    fn record(&self, entry: Entry);

    /// Waits until every entry recorded so far is stored; the first error
    /// since the last call, if one was not.
    fn flush(&self) -> Result<(), HistoryError>;

    /// Up to `limit` entries that match `filter`, newest first: the newest
    /// ones, or those older than `before` (the last of the previous page).
    fn page(
        &self,
        filter: &Filter,
        before: Option<EntryId>,
        limit: u32,
    ) -> Result<Vec<Summary>, HistoryError>;

    /// The whole entry; `None` if it is gone.
    fn entry(&self, id: EntryId) -> Result<Option<Entry>, HistoryError>;

    /// Removes every entry, from the disk too.
    fn clear(&self) -> Result<(), HistoryError>;
}

/// Why the history could not be read or written.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HistoryError(pub String);

impl fmt::Display for HistoryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "history: {}", self.0)
    }
}

impl std::error::Error for HistoryError {}

#[cfg(test)]
mod tests {
    use std::time::UNIX_EPOCH;

    use super::*;
    use crate::http::{HttpErrorKind, ResponseSize};
    use crate::model::Sensitive;

    fn request(secrets: &[&str]) -> PreparedRequest {
        let mut request = PreparedRequest::new("POST", "http://api.test/login");
        request.redaction.secrets = secrets.iter().map(|s| Sensitive::new(*s)).collect();
        request
    }

    fn headers(list: &[(&str, &str)]) -> Vec<(String, String)> {
        list.iter()
            .map(|(n, v)| ((*n).to_owned(), (*v).to_owned()))
            .collect()
    }

    fn response(body: impl Into<Vec<u8>>) -> Response {
        Response {
            status: 200,
            body: body.into(),
            ..Response::default()
        }
    }

    fn entry(request: &PreparedRequest, response: Response) -> (SentRequest, Response) {
        let entry = Entry::new(request, &Ok(response), UNIX_EPOCH);
        (entry.request, entry.result.unwrap())
    }

    fn body_after(secrets: &[&str], body: &str) -> String {
        let (_, response) = entry(&request(secrets), response(body));
        String::from_utf8(response.body).unwrap()
    }

    #[test]
    fn secrets_are_hidden_where_the_response_repeats_them() {
        assert_eq!(body_after(&[], "token"), "token");
        assert_eq!(body_after(&["s3"], "a s3 b s3"), "a *** b ***");
        assert_eq!(
            body_after(&["p/w \"q\""], r#"p/w "q" p%2Fw%20%22q%22 p%2Fw+%22q%22"#),
            "*** *** ***"
        );
        assert_eq!(
            body_after(&["p/w \"q\""], r#"["p/w \"q\"","p\/w \"q\""]"#),
            r#"["***","***"]"#
        );
        // The longer one first, whatever their order.
        assert_eq!(body_after(&["key", "key-long"], "key-long key"), "*** ***");
        assert_eq!(body_after(&["ñandú"], "el ñandú ñ"), "el *** ñ");
    }

    #[test]
    fn response_headers_and_errors_hide_them_too() {
        let request = request(&["s3cr3t"]);
        let mut response = response("");
        response.headers = headers(&[
            ("Location", "/next?key=s3cr3t"),
            ("Set-Cookie", "sid=abc; Path=/; HttpOnly"),
            ("set-cookie", "nameless"),
            ("Set-Cookie", "gone=; Max-Age=0"),
        ]);
        let (_, kept) = entry(&request, response);
        assert_eq!(
            kept.headers,
            headers(&[
                ("Location", "/next?key=***"),
                ("Set-Cookie", "sid=***; Path=/; HttpOnly"),
                ("set-cookie", "***"),
                ("Set-Cookie", "gone=; Max-Age=0"),
            ])
        );
        let cookies: Vec<_> = kept
            .cookies
            .iter()
            .map(|c| (c.name.as_str(), c.value.as_str(), c.http_only))
            .collect();
        assert_eq!(
            cookies,
            [
                ("sid", "***", true),
                ("", "***", false),
                ("gone", "", false)
            ]
        );

        let error = HttpError::new(
            &request,
            HttpErrorKind::BodyFile {
                path: "s3cr3t.bin".into(),
                reason: "not found".into(),
            },
        );
        let entry = Entry::new(&request, &Err(error), UNIX_EPOCH);
        assert_eq!(
            entry.result,
            Err("cannot read body file `***.bin`: not found".into())
        );
    }

    #[test]
    fn credentials_written_by_hand_are_hidden() {
        let mut request = PreparedRequest::new("GET", "http://ada:hunter2@api.test/a@b?x=1");
        request.headers = headers(&[
            ("authorization", "Bearer by-hand"),
            ("Proxy-Authorization", "no-scheme"),
            ("Cookie", "sid=abc; theme=dark"),
            ("Accept", "*/*"),
        ]);
        let (sent, kept) = entry(
            &request,
            response("by-hand no-scheme hunter2 YWRhOmh1bnRlcjI= sid=abc; theme=dark dark"),
        );
        assert_eq!(sent.url, "http://ada:***@api.test/a@b?x=1");
        assert_eq!(
            sent.headers,
            headers(&[
                ("authorization", "Bearer ***"),
                ("Proxy-Authorization", "***"),
                ("Cookie", "sid=***; theme=***"),
                ("Accept", "*/*"),
            ])
        );
        assert_eq!(
            String::from_utf8(kept.body).unwrap(),
            "*** *** *** *** *** dark"
        );
        assert_eq!(user_info("http://api.test/a:b@c"), None);
        assert_eq!(user_info("http://ada@api.test"), None);
    }

    #[test]
    fn bodies_share_the_cap() {
        const MAX: usize = MAX_ENTRY_BODY_BYTES;
        let big = || {
            let mut big = response(vec![b'r'; MAX + 1]);
            big.size = ResponseSize {
                decoded: MAX as u64 + 1,
                ..ResponseSize::default()
            };
            big
        };
        let mut request = request(&[]);
        let (sent, kept) = entry(&request, big());
        assert!(!sent.truncated && sent.body.is_none());
        assert!(kept.truncated);
        assert_eq!(kept.body.len(), MAX);
        assert_eq!(kept.size.decoded, MAX as u64 + 1);
        let (_, kept) = entry(&request, response(vec![b'r'; MAX]));
        assert!(!kept.truncated);

        request.body = RequestBody::from_chunks([
            BodyChunk::File("a.bin".into()),
            BodyChunk::Bytes(vec![b'q'; MAX]),
            BodyChunk::File("b.bin".into()),
        ]);
        let (sent, kept) = entry(&request, big());
        assert!(sent.truncated);
        assert_eq!(
            sent.body.chunks(),
            [
                BodyChunk::File("a.bin".into()),
                BodyChunk::Bytes(vec![b'q'; MAX / 2]),
            ]
        );
        assert_eq!(kept.body.len(), MAX / 2);
    }

    #[test]
    fn a_secret_across_the_cut_is_hidden_whole() {
        let mut body = vec![b'x'; MAX_ENTRY_BODY_BYTES - 5];
        body.extend_from_slice(b"s3cr3t-token and more");
        let (_, kept) = entry(&request(&["s3cr3t-token"]), response(body));
        assert!(kept.truncated);
        assert!(kept.body.ends_with(b"x***"));
    }

    #[test]
    fn an_encoded_body_is_left_out_when_there_are_secrets() {
        let mut encoded = response("zstd bytes");
        encoded.encoding = Some("zstd".into());
        let (_, kept) = entry(&request(&[]), encoded.clone());
        assert_eq!(kept.body, b"zstd bytes");
        let (_, kept) = entry(&request(&["s3cr3t"]), encoded);
        assert!(kept.body.is_empty() && kept.truncated);
    }
}
