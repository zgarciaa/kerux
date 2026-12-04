//! From a request file to the wire: [`prepare`] turns a
//! [`ResolvedRequest`] (every variable replaced) into the
//! [`PreparedRequest`] an [`HttpClient`](crate::HttpClient) sends. The CLI
//! and the GUI go through here; neither builds a request itself.
//!
//! The query params are percent-encoded here, once
//! ([spec](../../../docs/collection-format.md#request-file)): their values
//! are written as the user sees them, and a query string written by hand in
//! `url` is kept as written. Bodies are encoded here too
//! ([spec](../../../docs/collection-format.md#body)), with their default
//! `Content-Type`; files are named by path, resolved against the collection
//! folder, and read by the client while it sends them. Auth is Phase 1
//! milestone 9: until then a prepared request has none.

use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::http::{BodyChunk, PreparedRequest, RequestBody, SendOptions};
use crate::model::Request;
use crate::vars::{
    OnUnresolved, ResolveError, ResolvedBody, ResolvedPart, ResolvedPartContent, ResolvedRequest,
    Scope, SecretStore, resolve_request,
};

/// The request to send: method, URL with the enabled query params appended
/// and encoded, the enabled headers in file order, and the body encoded,
/// with its default `Content-Type` appended to the headers unless they set
/// one. Disabled params, headers, fields and parts are already left out of
/// `resolved`. Body file paths are resolved against `root`, the collection
/// folder.
pub fn prepare(resolved: ResolvedRequest, root: &Path, options: SendOptions) -> PreparedRequest {
    prepare_with_boundary(resolved, root, options, &new_boundary())
}

/// [`prepare`] with a given multipart boundary, for tests that compare
/// whole bodies.
fn prepare_with_boundary(
    resolved: ResolvedRequest,
    root: &Path,
    options: SendOptions,
    boundary: &str,
) -> PreparedRequest {
    let url = url_with_query(
        resolved.url.as_str(),
        resolved
            .query
            .iter()
            .map(|(name, value)| (name.as_str(), value.as_str())),
    );
    let mut headers: Vec<(String, String)> = resolved
        .headers
        .into_iter()
        .map(|(name, value)| (name.into_string(), value.into_string()))
        .collect();
    let body = match resolved.body {
        None => RequestBody::default(),
        Some(body) => {
            let (body, content_type) = encode_body(body, root, boundary);
            set_content_type(&mut headers, content_type, boundary);
            body
        }
    };
    PreparedRequest {
        method: resolved.method.as_str().to_owned(),
        url,
        headers,
        body,
        options,
    }
}

/// Resolves `request` in `scope` and prepares it: what a run does for each
/// request.
pub fn prepare_request(
    scope: &Scope<'_>,
    request: &Request,
    secrets: &dyn SecretStore,
    on_unresolved: OnUnresolved,
    options: SendOptions,
) -> Result<PreparedRequest, ResolveError> {
    Ok(prepare(
        resolve_request(scope, request, secrets, on_unresolved)?,
        scope.root(),
        options,
    ))
}

/// What a body's `Content-Type` is when the headers do not set one.
#[derive(Debug, PartialEq, Eq)]
enum ContentType {
    Value(String),
    /// `multipart/form-data` with the boundary.
    Multipart,
}

/// The body's bytes and its default `Content-Type`
/// ([spec](../../../docs/collection-format.md#body)).
fn encode_body(body: ResolvedBody, root: &Path, boundary: &str) -> (RequestBody, ContentType) {
    let given_or = |given: Option<crate::vars::Text>, default: &str| {
        ContentType::Value(given.map_or_else(|| default.to_owned(), |t| t.into_string()))
    };
    match body {
        ResolvedBody::Json(content) => (
            RequestBody::bytes(content.into_string()),
            given_or(None, "application/json"),
        ),
        ResolvedBody::Xml(content) => (
            RequestBody::bytes(content.into_string()),
            given_or(None, "application/xml"),
        ),
        ResolvedBody::Text {
            content,
            content_type,
        } => (
            RequestBody::bytes(content.into_string()),
            given_or(content_type, "text/plain; charset=utf-8"),
        ),
        ResolvedBody::Form(fields) => (
            RequestBody::bytes(form_urlencoded(
                fields.iter().map(|(n, v)| (n.as_str(), v.as_str())),
            )),
            given_or(None, "application/x-www-form-urlencoded"),
        ),
        ResolvedBody::Multipart(parts) => {
            (multipart(parts, root, boundary), ContentType::Multipart)
        }
        ResolvedBody::File { path, content_type } => (
            RequestBody::file(root.join(path.as_str())),
            given_or(content_type, "application/octet-stream"),
        ),
    }
}

/// Appends the body's default `Content-Type` unless `headers` set one
/// (any case), which overrides it. One exception keeps a multipart body
/// readable: a `multipart/…` type set without a `boundary` parameter gets
/// the body's boundary appended.
fn set_content_type(headers: &mut Vec<(String, String)>, default: ContentType, boundary: &str) {
    let set = headers
        .iter_mut()
        .find(|(name, _)| name.eq_ignore_ascii_case("content-type"));
    match (set, default) {
        (None, ContentType::Value(value)) => headers.push(("Content-Type".into(), value)),
        (None, ContentType::Multipart) => headers.push((
            "Content-Type".into(),
            format!("multipart/form-data; boundary={boundary}"),
        )),
        (Some((_, value)), ContentType::Multipart) => {
            let lower = value.to_ascii_lowercase();
            if lower.trim_start().starts_with("multipart/") && !lower.contains("boundary=") {
                value.push_str("; boundary=");
                value.push_str(boundary);
            }
        }
        (Some(_), ContentType::Value(_)) => {}
    }
}

/// `application/x-www-form-urlencoded`: `name=value` pairs joined with `&`,
/// each name and value encoded with [`encode_component`] (a space is
/// `%20`, as curl and Postman send it; a `+` is `%2B`). An empty value
/// keeps its `=`.
pub fn form_urlencoded<'f>(fields: impl IntoIterator<Item = (&'f str, &'f str)>) -> String {
    let mut out = String::new();
    for (i, (name, value)) in fields.into_iter().enumerate() {
        if i > 0 {
            out.push('&');
        }
        encode_component(name, &mut out);
        out.push('=');
        encode_component(value, &mut out);
    }
    out
}

/// `multipart/form-data` (RFC 7578): each part opens with `--boundary`,
/// its `Content-Disposition` and, for a file part or a part with a
/// `content_type`, its `Content-Type`; the body closes with
/// `--boundary--`. A file part is sent with its file name (the last segment
/// of its path) and `application/octet-stream` unless it sets a type; its
/// bytes are the file's, read when the request is sent. A text part has no
/// `Content-Type` unless it sets one (RFC 7578: `text/plain`).
fn multipart(parts: Vec<ResolvedPart>, root: &Path, boundary: &str) -> RequestBody {
    let mut body = RequestBody::default();
    for part in parts {
        let mut head = format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"{}\"",
            disposition_value(part.name.as_str())
        );
        let content_type = part.content_type.map(|t| header_value(t.as_str()));
        match part.content {
            ResolvedPartContent::Text(value) => {
                if let Some(content_type) = content_type {
                    head.push_str("\r\nContent-Type: ");
                    head.push_str(&content_type);
                }
                head.push_str("\r\n\r\n");
                body.push_bytes(head.as_bytes());
                body.push_bytes(value.as_str().as_bytes());
            }
            ResolvedPartContent::File(path) => {
                let path = path.as_str();
                let file_name = path.rsplit(['/', '\\']).next().unwrap_or(path);
                head.push_str("; filename=\"");
                head.push_str(&disposition_value(file_name));
                head.push_str("\"\r\nContent-Type: ");
                head.push_str(
                    content_type
                        .as_deref()
                        .unwrap_or("application/octet-stream"),
                );
                head.push_str("\r\n\r\n");
                body.push_bytes(head.as_bytes());
                body.push(BodyChunk::File(root.join(path)));
            }
        }
        body.push_bytes(b"\r\n");
    }
    body.push_bytes(format!("--{boundary}--\r\n").as_bytes());
    body
}

/// A `name` or `filename` inside quotes, as browsers send it (HTML's
/// multipart/form-data encoding): `"` as `%22`, CR as `%0D`, LF as `%0A`;
/// everything else, non-ASCII included, as UTF-8.
fn disposition_value(text: &str) -> String {
    text.replace('"', "%22")
        .replace('\r', "%0D")
        .replace('\n', "%0A")
}

/// A part's `Content-Type` on one line: CR and LF become spaces, so a
/// value cannot add header lines.
fn header_value(text: &str) -> String {
    text.replace(['\r', '\n'], " ")
}

/// A multipart boundary: `kerux-` and 32 random hex digits. It is not
/// checked against the parts (a file is not read before it is sent); 128
/// random bits make a clash practically impossible.
fn new_boundary() -> String {
    static COUNT: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_nanos());
    let count = COUNT.fetch_add(1, Ordering::Relaxed);
    // Each `RandomState` carries its own random keys.
    let half = |salt: u64| {
        let mut hasher = RandomState::new().build_hasher();
        hasher.write_u128(nanos);
        hasher.write_u64(count);
        hasher.write_u64(salt);
        hasher.finish()
    };
    format!("kerux-{:016x}{:016x}", half(1), half(2))
}

/// `url` with `query` appended: after a query string already in `url`
/// (joined with `&`), before a `#fragment`. Names and values are
/// percent-encoded with [`encode_component`]; a param with an empty value is
/// sent as its name alone (`?flag`), as Postman does. `url` itself is not
/// touched: a query written by hand in it is sent as written.
pub fn url_with_query<'q>(
    url: &str,
    query: impl IntoIterator<Item = (&'q str, &'q str)>,
) -> String {
    let (base, fragment) = match url.find('#') {
        Some(at) => url.split_at(at),
        None => (url, ""),
    };
    let mut out = String::with_capacity(url.len() + 32);
    out.push_str(base);
    let mut separator = match base.find('?') {
        None => Some('?'),
        Some(_) if base.ends_with(['?', '&']) => None,
        Some(_) => Some('&'),
    };
    for (name, value) in query {
        if let Some(separator) = separator {
            out.push(separator);
        }
        separator = Some('&');
        encode_component(name, &mut out);
        if !value.is_empty() {
            out.push('=');
            encode_component(value, &mut out);
        }
    }
    out.push_str(fragment);
    out
}

/// Appends `text` percent-encoded: RFC 3986's unreserved characters
/// (`A-Z a-z 0-9 - . _ ~`) as they are, every other byte of its UTF-8 as
/// `%XX` (uppercase). A space is `%20`, never `+`; a `%` is `%25`, so text
/// that looks encoded is encoded again (values are literal).
pub fn encode_component(text: &str, out: &mut String) {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(byte));
        } else {
            out.push('%');
            out.push(char::from(HEX[usize::from(byte >> 4)]));
            out.push(char::from(HEX[usize::from(byte & 0xF)]));
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::path::PathBuf;
    use std::time::Duration;

    use super::*;
    use crate::http::Redirects;
    use crate::model::{
        Auth, Collection, CollectionFile, CollectionId, Item, Method, Param, RequestEntry,
        Revision, SPEC_VERSION, VariableDecls, Variables,
    };
    use crate::vars::{NoSecrets, ResolvedAuth, Text};

    fn encoded(text: &str) -> String {
        let mut out = String::new();
        encode_component(text, &mut out);
        out
    }

    #[test]
    fn components_encode_everything_but_unreserved() {
        let cases = [
            ("abcXYZ019-._~", "abcXYZ019-._~"),
            ("a b", "a%20b"),
            ("José", "Jos%C3%A9"),
            ("日本", "%E6%97%A5%E6%9C%AC"),
            ("😀", "%F0%9F%98%80"),
            ("&=?#+/", "%26%3D%3F%23%2B%2F"),
            (":@!$'()*,;", "%3A%40%21%24%27%28%29%2A%2C%3B"),
            ("[]{}|\\^`\"<>", "%5B%5D%7B%7D%7C%5C%5E%60%22%3C%3E"),
            ("100%", "100%25"),
            ("a%20b", "a%2520b"),
            ("\n\t", "%0A%09"),
            ("", ""),
        ];
        for (text, want) in cases {
            assert_eq!(encoded(text), want, "{text:?}");
        }
    }

    #[test]
    fn query_params_are_appended_once() {
        let q = |url: &str, query: &[(&str, &str)]| url_with_query(url, query.iter().copied());
        let pairs = [("q", "a b"), ("tag", "x"), ("tag", "y")];
        assert_eq!(q("http://h/p", &pairs), "http://h/p?q=a%20b&tag=x&tag=y");
        // A query written by hand is kept as written, then `&`.
        assert_eq!(
            q("http://h/p?x=a%20b", &pairs),
            "http://h/p?x=a%20b&q=a%20b&tag=x&tag=y"
        );
        assert_eq!(q("http://h/p?", &[("a", "1")]), "http://h/p?a=1");
        assert_eq!(q("http://h/p?x=1&", &[("a", "1")]), "http://h/p?x=1&a=1");
        // The fragment stays last.
        assert_eq!(q("http://h/p#top", &[("a", "1")]), "http://h/p?a=1#top");
        assert_eq!(q("http://h/p?x#t?y", &[("a", "1")]), "http://h/p?x&a=1#t?y");
        // No params: the URL as is.
        assert_eq!(q("http://h/p?x=1#t", &[]), "http://h/p?x=1#t");
        // An empty value: the name alone.
        assert_eq!(
            q("http://h/", &[("flag", ""), ("a", "1")]),
            "http://h/?flag&a=1"
        );
        // Names are encoded too.
        assert_eq!(q("http://h/", &[("a b[]", "c")]), "http://h/?a%20b%5B%5D=c");
    }

    fn collection(request: Request, variables: VariableDecls) -> Collection {
        Collection {
            root: PathBuf::from("test"),
            file: CollectionFile {
                version: SPEC_VERSION,
                id: CollectionId::try_from("0b6f6a3e-5d2c-4f1e-9a7b-3c8d2e1f4a50".to_owned())
                    .unwrap(),
                name: "Test".into(),
                description: None,
                order: Vec::new(),
                variables,
                auth: Auth::None,
            },
            revision: Revision::of(b""),
            items: vec![Item::Request(RequestEntry {
                file_name: "r.toml".into(),
                request,
                revision: Revision::of(b""),
            })],
            environments: BTreeMap::new(),
            broken_environments: BTreeMap::new(),
            warnings: Vec::new(),
        }
    }

    fn disabled(name: &str, value: &str) -> Param {
        Param {
            enabled: false,
            ..Param::new(name, value)
        }
    }

    #[test]
    fn a_request_file_becomes_the_request_to_send() {
        let request = Request {
            name: "Search".into(),
            description: None,
            method: Method::try_from("PROPFIND".to_owned()).unwrap(),
            url: "{{base}}/search?raw=1".into(),
            query: vec![
                Param::new("q", "{{term}}"),
                disabled("debug", "{{undefined}}"),
                Param::new("lang", "es"),
            ],
            headers: vec![
                Param::new("Accept", "application/json"),
                disabled("X-Off", "{{undefined}}"),
                Param::new("X-Term", "{{term}}"),
                Param::new("Accept", "text/plain"),
            ],
            variables: Variables::default(),
            auth: Auth::None,
            body: None,
            asserts: Vec::new(),
        };
        let variables = [("base", "http://127.0.0.1:1"), ("term", "café & té")]
            .into_iter()
            .map(|(name, value)| (name, crate::model::Variable::Value(value.to_owned())))
            .collect();
        let collection = collection(request, variables);
        let cli = Variables::default();
        let run = Scope::new(&collection, None, &cli).unwrap();
        let (scope, request) = run.for_request("r.toml").unwrap();
        let options = SendOptions {
            timeout: Some(Duration::from_millis(200)),
            redirects: Redirects::Manual,
        };

        let prepared =
            prepare_request(&scope, request, &NoSecrets, OnUnresolved::Error, options).unwrap();
        assert_eq!(
            prepared,
            PreparedRequest {
                method: "PROPFIND".into(),
                url: "http://127.0.0.1:1/search?raw=1&q=caf%C3%A9%20%26%20t%C3%A9&lang=es".into(),
                headers: vec![
                    ("Accept".into(), "application/json".into()),
                    ("X-Term".into(), "café & té".into()),
                    ("Accept".into(), "text/plain".into()),
                ],
                body: RequestBody::default(),
                options,
            }
        );
    }

    #[test]
    fn default_options_follow_q28() {
        let options = SendOptions::default();
        assert_eq!(options.timeout, Some(Duration::from_secs(30)));
        assert_eq!(options.redirects, Redirects::Follow { max: 10 });
        assert_eq!(PreparedRequest::new("GET", "http://h/").options, options);
    }

    fn text(value: &str) -> Text {
        Text::plain(value)
    }

    const BOUNDARY: &str = "kerux-test";

    /// `body` prepared with `headers` in the collection folder `root`.
    fn with_body(body: ResolvedBody, headers: &[(&str, &str)]) -> PreparedRequest {
        let resolved = ResolvedRequest {
            method: Method::try_from("POST".to_owned()).unwrap(),
            url: text("http://h/"),
            query: Vec::new(),
            headers: headers.iter().map(|(n, v)| (text(n), text(v))).collect(),
            body: Some(body),
            auth: ResolvedAuth::Inherit,
        };
        prepare_with_boundary(
            resolved,
            Path::new("root"),
            SendOptions::default(),
            BOUNDARY,
        )
    }

    fn content_types(prepared: &PreparedRequest) -> Vec<(&str, &str)> {
        prepared
            .headers
            .iter()
            .filter(|(name, _)| name.eq_ignore_ascii_case("content-type"))
            .map(|(name, value)| (name.as_str(), value.as_str()))
            .collect()
    }

    #[test]
    fn bodies_get_their_default_content_type() {
        let cases = [
            (
                ResolvedBody::Json(text("{\"a\": 1}\n")),
                "application/json",
                RequestBody::bytes("{\"a\": 1}\n"),
            ),
            (
                ResolvedBody::Xml(text("<a/>")),
                "application/xml",
                RequestBody::bytes("<a/>"),
            ),
            (
                ResolvedBody::Text {
                    content: text("hi"),
                    content_type: None,
                },
                "text/plain; charset=utf-8",
                RequestBody::bytes("hi"),
            ),
            (
                ResolvedBody::Text {
                    content: text("a,b"),
                    content_type: Some(text("text/csv")),
                },
                "text/csv",
                RequestBody::bytes("a,b"),
            ),
            (
                ResolvedBody::Form(vec![(text("a"), text("1"))]),
                "application/x-www-form-urlencoded",
                RequestBody::bytes("a=1"),
            ),
            (
                ResolvedBody::File {
                    path: text("files/blob.bin"),
                    content_type: None,
                },
                "application/octet-stream",
                RequestBody::file(Path::new("root").join("files/blob.bin")),
            ),
            (
                ResolvedBody::File {
                    path: text("files/a.png"),
                    content_type: Some(text("image/png")),
                },
                "image/png",
                RequestBody::file(Path::new("root").join("files/a.png")),
            ),
        ];
        for (body, content_type, bytes) in cases {
            let prepared = with_body(body, &[("Accept", "*/*")]);
            assert_eq!(
                prepared.headers,
                [
                    ("Accept".to_owned(), "*/*".to_owned()),
                    ("Content-Type".to_owned(), content_type.to_owned())
                ]
            );
            assert_eq!(prepared.body, bytes, "{content_type}");
        }
        // An empty body is a body.
        let empty = with_body(ResolvedBody::Json(text("")), &[]);
        assert_eq!(empty.body, RequestBody::bytes(""));
        assert!(!empty.body.is_none());
    }

    #[test]
    fn a_content_type_header_overrides_the_default() {
        let prepared = with_body(
            ResolvedBody::Json(text("{}")),
            &[("content-TYPE", "application/vnd.api+json")],
        );
        assert_eq!(
            content_types(&prepared),
            [("content-TYPE", "application/vnd.api+json")]
        );
        let prepared = with_body(
            ResolvedBody::Text {
                content: text("x"),
                content_type: Some(text("text/csv")),
            },
            &[("Content-Type", "text/tab-separated-values")],
        );
        assert_eq!(
            content_types(&prepared),
            [("Content-Type", "text/tab-separated-values")]
        );
        // No body: no Content-Type added.
        let none = prepare_with_boundary(
            ResolvedRequest {
                method: Method::try_from("GET".to_owned()).unwrap(),
                url: text("http://h/"),
                query: Vec::new(),
                headers: Vec::new(),
                body: None,
                auth: ResolvedAuth::Inherit,
            },
            Path::new("root"),
            SendOptions::default(),
            BOUNDARY,
        );
        assert!(none.headers.is_empty());
        assert!(none.body.is_none());
    }

    #[test]
    fn a_multipart_content_type_header_keeps_the_boundary() {
        let parts = || ResolvedBody::Multipart(Vec::new());
        let ct = |headers: &[(&str, &str)]| {
            let prepared = with_body(parts(), headers);
            content_types(&prepared)[0].1.to_owned()
        };
        assert_eq!(ct(&[]), "multipart/form-data; boundary=kerux-test");
        assert_eq!(
            ct(&[("Content-Type", "multipart/form-data")]),
            "multipart/form-data; boundary=kerux-test"
        );
        assert_eq!(
            ct(&[("Content-Type", "Multipart/Mixed; charset=utf-8")]),
            "Multipart/Mixed; charset=utf-8; boundary=kerux-test"
        );
        // A boundary written by hand, or another type, is the user's.
        assert_eq!(
            ct(&[("Content-Type", "multipart/form-data; boundary=mine")]),
            "multipart/form-data; boundary=mine"
        );
        assert_eq!(
            ct(&[("Content-Type", "application/octet-stream")]),
            "application/octet-stream"
        );
    }

    #[test]
    fn form_fields_are_urlencoded() {
        let form = |fields: &[(&str, &str)]| form_urlencoded(fields.iter().copied());
        assert_eq!(
            form(&[("q", "a b"), ("op", "1+1=2"), ("and", "x&y")]),
            "q=a%20b&op=1%2B1%3D2&and=x%26y"
        );
        assert_eq!(
            form(&[("ciudad", "São Paulo"), ("名前", "東京")]),
            "ciudad=S%C3%A3o%20Paulo&%E5%90%8D%E5%89%8D=%E6%9D%B1%E4%BA%AC"
        );
        assert_eq!(form(&[("empty", ""), ("a", "1")]), "empty=&a=1");
        assert_eq!(form(&[("tag", "x"), ("tag", "y")]), "tag=x&tag=y");
        assert_eq!(form(&[]), "");
    }

    fn part(name: &str, content: ResolvedPartContent, content_type: Option<&str>) -> ResolvedPart {
        ResolvedPart {
            name: text(name),
            content,
            content_type: content_type.map(text),
        }
    }

    #[test]
    fn multipart_parts_are_framed() {
        let body = ResolvedBody::Multipart(vec![
            part(
                "title",
                ResolvedPartContent::Text(text("Weekly report")),
                None,
            ),
            part(
                "meta",
                ResolvedPartContent::Text(text("{\"v\":1}")),
                Some("application/json"),
            ),
            part(
                "report",
                ResolvedPartContent::File(text("files/report.csv")),
                Some("text/csv"),
            ),
            part(
                "blob",
                ResolvedPartContent::File(text("data/raw.bin")),
                None,
            ),
            part("después", ResolvedPartContent::Text(text("ü")), None),
        ]);
        let prepared = with_body(body, &[]);
        let root = Path::new("root");
        assert_eq!(
            prepared.body.chunks(),
            [
                BodyChunk::Bytes(
                    "--kerux-test\r\n\
                     Content-Disposition: form-data; name=\"title\"\r\n\r\n\
                     Weekly report\r\n\
                     --kerux-test\r\n\
                     Content-Disposition: form-data; name=\"meta\"\r\n\
                     Content-Type: application/json\r\n\r\n\
                     {\"v\":1}\r\n\
                     --kerux-test\r\n\
                     Content-Disposition: form-data; name=\"report\"; filename=\"report.csv\"\r\n\
                     Content-Type: text/csv\r\n\r\n"
                        .into()
                ),
                BodyChunk::File(root.join("files/report.csv")),
                BodyChunk::Bytes(
                    "\r\n--kerux-test\r\n\
                     Content-Disposition: form-data; name=\"blob\"; filename=\"raw.bin\"\r\n\
                     Content-Type: application/octet-stream\r\n\r\n"
                        .into()
                ),
                BodyChunk::File(root.join("data/raw.bin")),
                BodyChunk::Bytes(
                    "\r\n--kerux-test\r\n\
                     Content-Disposition: form-data; name=\"después\"\r\n\r\n\
                     ü\r\n\
                     --kerux-test--\r\n"
                        .into()
                ),
            ]
        );
        assert_eq!(
            prepared.body.files().collect::<Vec<_>>(),
            [root.join("files/report.csv"), root.join("data/raw.bin")]
        );
    }

    #[test]
    fn multipart_names_cannot_break_the_framing() {
        let body = ResolvedBody::Multipart(vec![
            part(
                "a\"b\r\nX: y",
                ResolvedPartContent::Text(text("v")),
                Some("text/plain\r\nX-Injected: 1"),
            ),
            part(
                "f",
                ResolvedPartContent::File(text("dir/we\"ird\nname.txt")),
                None,
            ),
        ]);
        let prepared = with_body(body, &[]);
        let BodyChunk::Bytes(head) = &prepared.body.chunks()[0] else {
            panic!("the body opens with bytes");
        };
        let head = String::from_utf8(head.clone()).unwrap();
        assert!(
            head.contains(
                "name=\"a%22b%0D%0AX: y\"\r\nContent-Type: text/plain  X-Injected: 1\r\n"
            ),
            "{head:?}"
        );
        assert!(
            head.contains("name=\"f\"; filename=\"we%22ird%0Aname.txt\"\r\n"),
            "{head:?}"
        );
    }

    #[test]
    fn an_empty_multipart_body_is_its_closing_line() {
        let prepared = with_body(ResolvedBody::Multipart(Vec::new()), &[]);
        assert_eq!(prepared.body, RequestBody::bytes("--kerux-test--\r\n"));
    }

    #[test]
    fn boundaries_differ_and_are_valid() {
        let a = new_boundary();
        let b = new_boundary();
        assert_ne!(a, b);
        for boundary in [a, b] {
            assert_eq!(boundary.len(), "kerux-".len() + 32, "{boundary}");
            assert!(boundary.starts_with("kerux-"));
            assert!(
                boundary["kerux-".len()..]
                    .bytes()
                    .all(|c| c.is_ascii_hexdigit())
            );
        }
    }

    #[test]
    fn body_files_resolve_against_the_collection_folder() {
        let request = Request {
            name: "Upload".into(),
            description: None,
            method: Method::try_from("PUT".to_owned()).unwrap(),
            url: "http://h/".into(),
            query: Vec::new(),
            headers: Vec::new(),
            variables: Variables::default(),
            auth: Auth::None,
            body: Some(crate::model::Body::File {
                path: "files/{{name}}".into(),
                content_type: None,
            }),
            asserts: Vec::new(),
        };
        let variables = [("name", crate::model::Variable::Value("a.bin".into()))]
            .into_iter()
            .collect();
        let collection = collection(request, variables);
        let cli = Variables::default();
        let run = Scope::new(&collection, None, &cli).unwrap();
        let (scope, request) = run.for_request("r.toml").unwrap();
        let prepared = prepare_request(
            &scope,
            request,
            &NoSecrets,
            OnUnresolved::Error,
            SendOptions::default(),
        )
        .unwrap();
        assert_eq!(
            prepared.body,
            RequestBody::file(Path::new("test").join("files/a.bin"))
        );
    }
}
