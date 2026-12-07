//! Imports a `curl` command: [`parse`] gives the [`Request`] it sends.
//! [`export`] is the way back.
//!
//! The command's text is read as Kerux templates, so `{{name}}` in it is a
//! variable. Text that was percent-encoded is literal: `%7B%7Bname%7D%7D`
//! becomes `\{{name}}`.
//!
//! The request is what the command says, credentials included: see
//! [Q32](../../../../docs/open-questions.md#q32) before saving one. Warnings
//! name options and files, never the value of a header or a credential.

mod export;
mod form;
mod options;
mod words;

use std::fmt;

use kerux_core::model::{
    Auth, Body, Method, Param, Part, PartContent, Request, Scripts, Sensitive, Variables,
};
use kerux_core::prepare::base64;
use kerux_core::vars::{Piece, parse as pieces};

use crate::template::{Template, decode, encode, form_fields, literal, query_params};
use options::Arg;

pub use export::{ExportError, Names, Secrets, export};

const JSON: &str = "application/json";
const XML: &str = "application/xml";
const FORM: &str = "application/x-www-form-urlencoded";
const MULTIPART: &str = "multipart/form-data";
const TEXT: &str = "text/plain; charset=utf-8";
const BINARY: &str = "application/octet-stream";

/// An imported command.
#[derive(Clone, Debug, PartialEq)]
pub struct Import {
    /// Named after its method and path (`GET /items`). Its auth is never
    /// [`Auth::Inherit`]: the collection's credentials are not for whatever
    /// host a pasted command names.
    pub request: Request,
    /// What the command says that the request does not, for the user.
    pub warnings: Vec<String>,
}

/// Why a text is not a command that can be imported.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CurlError {
    /// It does not start with `curl`.
    NotCurl,
    /// A quote, or a `$(` (as `)`), that is never closed.
    UnclosedQuote(char),
    /// An option at the end of the command, without its value.
    MissingValue(String),
    NoUrl,
    /// `-X` with something that is not a method.
    Method(String),
}

impl fmt::Display for CurlError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CurlError::NotCurl => f.write_str("not a curl command: it has to start with `curl`"),
            CurlError::UnclosedQuote(quote) => {
                write!(f, "the command is cut short: a closing {quote} is missing")
            }
            CurlError::MissingValue(option) => {
                write!(f, "the command is cut short: `{option}` needs a value")
            }
            CurlError::NoUrl => f.write_str("the command has no URL"),
            CurlError::Method(error) => f.write_str(error),
        }
    }
}

impl std::error::Error for CurlError {}

/// The request that `command` sends. It is read as bash or as Windows'
/// `cmd`, whichever it was written for. An option that Kerux does not know
/// or cannot follow is a warning.
pub fn parse(command: &str) -> Result<Import, CurlError> {
    let words = words::split(command)?;
    let mut args = words.words.into_iter();
    let program = args.next().unwrap_or_default().to_ascii_lowercase();
    let program = program.rsplit(['/', '\\']).next().unwrap_or_default();
    if program.strip_suffix(".exe").unwrap_or(program) != "curl" {
        return Err(CurlError::NotCurl);
    }
    let mut command = Command {
        cmd: words.cmd,
        warnings: words.warnings,
        ..Command::default()
    };
    for arg in options::parse(args.collect())? {
        match arg {
            Arg::Url(url) => command.url(url),
            Arg::Unknown(short) => command.ignored(&format!("-{short}")),
            Arg::Option(name, _) if name == "next" => {
                command.warn("only the first request is imported: what follows `--next` is not");
                break;
            }
            Arg::Option(name, value) => command.option(&name, value),
        }
    }
    command.finish()
}

/// What the options add up to.
#[derive(Default)]
struct Command {
    /// Written for `cmd`.
    cmd: bool,
    warnings: Vec<String>,
    url: Option<String>,
    method: Option<String>,
    head: bool,
    get: bool,
    globoff: bool,
    compressed: bool,
    json: bool,
    /// An auth scheme Kerux does not have (`--digest`).
    other_auth: bool,
    headers: Vec<Param>,
    /// The headers that `-H 'Name:'` takes out.
    removed: Vec<String>,
    user_agent: Option<String>,
    referer: Option<String>,
    cookies: Vec<String>,
    user: Option<String>,
    bearer: Option<String>,
    /// The `-d` options joined, if there are any.
    data: Option<String>,
    /// The files of `-d @file`.
    data_files: Vec<String>,
    /// The `-F` options, if there are any.
    parts: Option<Vec<Part>>,
}

impl Command {
    fn warn(&mut self, warning: impl Into<String>) {
        self.warnings.push(warning.into());
    }

    fn ignored(&mut self, option: &str) {
        self.warn(format!("`{option}` is not supported and is left out"));
    }

    fn url(&mut self, url: String) {
        if self.url.is_some() {
            self.warn("only the first URL is imported");
        } else {
            self.url = Some(url);
        }
    }

    fn option(&mut self, name: &str, value: String) {
        match name {
            "url" => self.url(value),
            "request" => self.method = Some(value),
            "head" => self.head = true,
            "get" => self.get = true,
            "globoff" => self.globoff = true,
            "compressed" => self.compressed = true,
            "header" => self.header(&value),
            "user-agent" => self.user_agent = Some(value),
            "referer" => {
                let referer = value.strip_suffix(";auto").unwrap_or(&value);
                self.referer = Some(referer.to_owned());
            }
            "cookie" if value.starts_with('@') || !value.contains('=') => {
                self.ignored("--cookie <file>");
            }
            "cookie" => self.cookies.push(value),
            "user" => self.user = Some(value),
            "oauth2-bearer" => self.bearer = Some(value),
            "anyauth" | "aws-sigv4" | "digest" | "negotiate" | "ntlm" => {
                self.other_auth = true;
                self.warn(format!(
                    "`--{name}` is not supported: its credentials are left out"
                ));
            }
            "insecure" => self.warn("`--insecure` is left out: Kerux checks certificates"),
            "data" | "data-ascii" | "data-binary" | "json" => {
                self.json |= name == "json";
                match value.strip_prefix('@') {
                    Some(file) => self.data_file(file, matches!(name, "data" | "data-ascii")),
                    None => self.data(&value, if name == "json" { "" } else { "&" }),
                }
            }
            "data-raw" => self.data(&value, "&"),
            "data-urlencode" => self.data_urlencode(&value),
            "form" | "form-string" => {
                let mut part = if name == "form" {
                    form::part(&value, &mut self.warnings)
                } else {
                    form::text_part(&value, &mut self.warnings)
                };
                if let Some(Part {
                    content: PartContent::File(path),
                    ..
                }) = &mut part
                {
                    *path = self.file(path);
                }
                self.parts.get_or_insert_default().extend(part);
            }
            name if options::is_silent(name) => {}
            name => self.ignored(&format!("--{name}")),
        }
    }

    fn header(&mut self, header: &str) {
        if header.starts_with('@') {
            self.ignored("--header @<file>");
        } else if let Some((name, value)) = header.split_once(':') {
            let (name, value) = (name.trim(), value.trim());
            if value.is_empty() {
                self.removed.push(name.to_owned());
            } else {
                self.headers.push(Param::new(name, value));
            }
        } else if let Some(name) = header.trim_end().strip_suffix(';') {
            // curl's way to send an empty one.
            self.headers.push(Param::new(name.trim(), ""));
        } else {
            self.warn("a `--header` without `:` is left out, as curl does");
        }
    }

    fn data(&mut self, text: &str, separator: &str) {
        match &mut self.data {
            Some(data) => {
                data.push_str(separator);
                data.push_str(text);
            }
            None => self.data = Some(text.to_owned()),
        }
    }

    /// `content`, `=content`, `name=content`, `@file` or `name@file`: only
    /// the content is encoded.
    fn data_urlencode(&mut self, value: &str) {
        let (name, content) = match value.find(['=', '@']) {
            Some(at) if value[at..].starts_with('@') => {
                return self.ignored("--data-urlencode @<file>");
            }
            Some(0) => ("", &value[1..]),
            Some(at) => value.split_at(at + 1),
            None => ("", value),
        };
        self.data(&format!("{name}{}", encode(content)), "&");
    }

    fn data_file(&mut self, file: &str, strips_newlines: bool) {
        if file == "-" {
            return self.ignored("@-");
        }
        if strips_newlines {
            self.warn(format!(
                "`{file}` is sent as it is: `--data` would take its line breaks out"
            ));
        }
        self.data_files.push(file.to_owned());
    }

    /// A file's path as collections write it.
    fn file(&mut self, path: &str) -> String {
        let path = if self.cmd {
            path.replace('\\', "/")
        } else {
            path.to_owned()
        };
        self.warn(format!(
            "`{path}` is looked for in the collection folder, not where curl would run"
        ));
        path
    }

    /// Whether `-H` sets or takes out a header.
    fn has_header(&self, name: &str) -> bool {
        let same = |other: &str| other.eq_ignore_ascii_case(name);
        self.headers.iter().any(|h| same(&h.name)) || self.removed.iter().any(|n| same(n))
    }

    /// The value of a header that is set once.
    fn single_header(&self, name: &str) -> Option<&str> {
        let mut values = self
            .headers
            .iter()
            .filter(|h| h.name.eq_ignore_ascii_case(name))
            .map(|h| h.value.as_str());
        values.next().filter(|_| values.next().is_none())
    }

    fn drop_header(&mut self, name: &str) {
        self.headers.retain(|h| !h.name.eq_ignore_ascii_case(name));
    }

    /// Adds a header of another option, which `-H` overrides.
    fn default_header(&mut self, name: &str, value: &str) {
        if !value.is_empty() && !self.has_header(name) {
            self.headers.push(Param::new(name, value));
        }
    }

    fn finish(mut self) -> Result<Import, CurlError> {
        let url = self.url.take().filter(|url| !url.is_empty());
        let url = url.ok_or(CurlError::NoUrl)?;
        if self.parts.is_some() && (self.data.is_some() || !self.data_files.is_empty()) {
            self.warn("`--data` is left out: a request with `--form` sends only its parts");
            self.data = None;
            self.data_files.clear();
        }
        let has_body = self.data.is_some() || !self.data_files.is_empty() || self.parts.is_some();
        let method = match self.method.take() {
            Some(method) => method,
            None if self.head => "HEAD".to_owned(),
            None if has_body && !self.get => "POST".to_owned(),
            None => "GET".to_owned(),
        };
        let method = Method::try_from(method).map_err(CurlError::Method)?;

        let (url, query, url_auth) = self.split_url(url);
        self.finish_headers();
        let auth = self.auth(url_auth);
        let body = self.body();
        Ok(Import {
            request: Request {
                name: format!("{method} {}", path_or_host(&url)),
                description: None,
                method,
                url,
                query,
                headers: self.headers,
                variables: Variables::default(),
                auth,
                body,
                scripts: Scripts::default(),
                asserts: Vec::new(),
            },
            warnings: self.warnings,
        })
    }

    /// The URL without its query, the query, and the auth of a
    /// `user:password@`. With `-G` the data goes in the query.
    fn split_url(&mut self, mut url: String) -> (String, Vec<Param>, Option<Auth>) {
        if !self.globoff {
            if is_glob(&url) {
                self.warn("the URL is kept as written: `[1-9]` and `{a,b}` are not expanded");
            }
            url = unescape_glob(&url).unwrap_or(url);
        }
        // A fragment is never sent.
        url.truncate(url.find('#').unwrap_or(url.len()));
        if self.get {
            for file in std::mem::take(&mut self.data_files) {
                self.warn(format!(
                    "`{file}` is left out: a query cannot be read from a file"
                ));
            }
            if let Some(data) = self.data.take().filter(|data| !data.is_empty()) {
                if !url.contains('?') {
                    url.push('?');
                } else if !url.ends_with(['?', '&']) {
                    url.push('&');
                }
                url.push_str(&data);
            }
        }

        let has_scheme = url
            .split_once("://")
            .is_some_and(|(scheme, _)| !scheme.contains(['/', '?']));
        // A variable may hold the scheme.
        if !has_scheme && !url.starts_with("{{") {
            url.insert_str(0, "http://");
        }
        let mut auth = None;
        if let Some((scheme, rest)) = url.split_once("://") {
            let authority = &rest[..rest.find(['/', '?']).unwrap_or(rest.len())];
            if let Some((userinfo, _)) = authority.rsplit_once('@') {
                let (name, password) = userinfo.split_once(':').unwrap_or((userinfo, ""));
                if let (Some(name), Some(password)) = (decode(name, false), decode(password, false))
                {
                    auth = Some(basic(name, password));
                    url = format!("{scheme}://{}", &rest[userinfo.len() + 1..]);
                }
            }
        }

        let mut query = Vec::new();
        if let Some((base, text)) = url.split_once('?') {
            let params = if text.is_empty() {
                Some(Vec::new())
            } else {
                query_params(text)
            };
            if let Some(params) = params {
                query = params;
                url = base.to_owned();
            }
        }
        (url, query, auth)
    }

    fn finish_headers(&mut self) {
        if self.json {
            self.default_header("Content-Type", JSON);
            self.default_header("Accept", JSON);
        }
        let user_agent = self.user_agent.take().unwrap_or_default();
        self.default_header("User-Agent", &user_agent);
        let referer = self.referer.take().unwrap_or_default();
        self.default_header("Referer", &referer);
        let cookies = self.cookies.join("; ");
        self.default_header("Cookie", &cookies);

        // Kerux counts the body itself: a fixed length breaks the request
        // as soon as the body is edited.
        self.drop_header("Content-Length");
        if self.single_header("Transfer-Encoding").is_some() {
            self.drop_header("Transfer-Encoding");
            self.warn("`Transfer-Encoding` is left out: Kerux sends a `Content-Length`");
        }
        // Browsers ask for an encoding Kerux does not decode. Without the
        // header, it asks for those it does.
        let zstd = self
            .single_header("Accept-Encoding")
            .is_some_and(|value| value.contains("zstd"));
        if self.compressed || zstd {
            self.drop_header("Accept-Encoding");
        }
    }

    /// The auth. An `Authorization` header becomes the auth that sends it,
    /// because an auth's credentials are hidden in logs and history.
    fn auth(&mut self, url_auth: Option<Auth>) -> Auth {
        if self.has_header("Authorization") {
            let auth = self.single_header("Authorization").and_then(header_auth);
            if auth.is_some() {
                self.drop_header("Authorization");
            }
            return auth.unwrap_or(Auth::None);
        }
        if self.other_auth {
            return Auth::None;
        }
        if let Some(token) = self.bearer.take() {
            return Auth::Bearer {
                token: Sensitive::new(token),
            };
        }
        let Some(user) = self.user.take() else {
            return url_auth.unwrap_or(Auth::None);
        };
        match user.split_once(':') {
            Some((name, password)) => basic(name, password),
            None => {
                self.warn("`--user` has no password: curl would ask for it");
                basic(user, "")
            }
        }
    }

    fn body(&mut self) -> Option<Body> {
        if let Some(parts) = self.parts.take() {
            self.drop_type(MULTIPART);
            return Some(Body::Multipart { parts });
        }
        let mut files = std::mem::take(&mut self.data_files);
        if self.data.is_some() || files.len() > 1 {
            let kept = usize::from(self.data.is_none());
            for file in files.drain(kept..) {
                self.warn(format!(
                    "`{file}` is left out: a body is either one file or text"
                ));
            }
        }
        let file = files.pop();
        if file.is_none() && self.data.is_none() {
            return None;
        }

        let content_type = match self.single_header("Content-Type") {
            Some(value) => Some(value.to_owned()),
            // curl's default.
            None if !self.has_header("Content-Type") => Some(FORM.to_owned()),
            // Set twice, or taken out.
            None => None,
        };
        if self
            .removed
            .iter()
            .any(|n| n.eq_ignore_ascii_case("content-type"))
        {
            self.warn("`Content-Type:` is left out: Kerux always sends one with a body");
        }
        if let Some(file) = file {
            return Some(Body::File {
                path: self.file(&file),
                content_type: self.own_type(content_type, BINARY),
            });
        }

        let content = self.data.take()?;
        let essence = content_type.as_deref().unwrap_or_default();
        let essence = essence.split(';').next().unwrap_or_default();
        let essence = essence.trim().to_ascii_lowercase();
        if essence == JSON || essence.ends_with("+json") {
            self.drop_type(JSON);
            return Some(Body::Json { content });
        }
        if essence == XML || essence == "text/xml" || essence.ends_with("+xml") {
            self.drop_type(XML);
            return Some(Body::Xml { content });
        }
        if essence == FORM
            && let Some(fields) = form_fields(&content)
        {
            self.drop_type(FORM);
            return Some(Body::Form { fields });
        }
        Some(Body::Text {
            content,
            content_type: self.own_type(content_type, TEXT),
        })
    }

    /// Takes the `Content-Type` header out when the body sends the same one
    /// by default.
    fn drop_type(&mut self, default: &str) {
        if self.single_header("Content-Type") == Some(default) {
            self.drop_header("Content-Type");
        }
    }

    /// The `content_type` of a body that has that field, instead of a
    /// header.
    fn own_type(&mut self, content_type: Option<String>, default: &str) -> Option<String> {
        let content_type = content_type?;
        self.drop_header("Content-Type");
        (content_type != default).then_some(content_type)
    }
}

fn basic(username: impl Into<String>, password: impl Into<String>) -> Auth {
    Auth::Basic {
        username: username.into(),
        password: Sensitive::new(password),
    }
}

/// The auth that sends `Authorization: <value>`, if there is one.
fn header_auth(value: &str) -> Option<Auth> {
    let (scheme, credentials) = value.split_once(' ')?;
    let credentials = credentials.trim();
    if scheme.eq_ignore_ascii_case("bearer") {
        return Some(Auth::Bearer {
            token: Sensitive::new(credentials),
        });
    }
    if !scheme.eq_ignore_ascii_case("basic") {
        return None;
    }
    let decoded = String::from_utf8(base64_decode(credentials)?).ok()?;
    let (username, password) = decoded.split_once(':')?;
    Some(basic(literal(username)?, literal(password)?))
}

/// `None` unless `text` is what [`base64`] gives for the result.
fn base64_decode(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let (mut bits, mut count) = (0u32, 0);
    for byte in text.trim_end_matches('=').bytes() {
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        };
        bits = (bits << 6) | u32::from(value);
        count += 6;
        if count >= 8 {
            count -= 8;
            out.push((bits >> count) as u8);
            bits &= (1 << count) - 1;
        }
    }
    (base64(&out) == text).then_some(out)
}

/// What names the request: the URL's path, or its host when it has none.
fn path_or_host(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    let rest = &rest[..rest.find('?').unwrap_or(rest.len())];
    match rest.find('/') {
        Some(at) if at + 1 < rest.len() => &rest[at..],
        Some(at) => &rest[..at],
        None => rest,
    }
}

/// Whether curl would make several URLs out of `url`: `[1-9]`, `{a,b}`.
fn is_glob(url: &str) -> bool {
    let has = |open: char, close: char, is_glob: fn(&str) -> bool| {
        url.match_indices(open).any(|(at, _)| {
            !url[..at].ends_with('\\')
                && url[at + 1..]
                    .split_once(close)
                    .is_some_and(|(text, _)| is_glob(text))
        })
    };
    let range = |text: &str| {
        let is_end = |t: &str| !t.is_empty() && t.bytes().all(|b| b.is_ascii_alphanumeric());
        // `[1-9:2]` has a step.
        let text = text.split(':').next().unwrap_or_default();
        text.split_once('-')
            .is_some_and(|(from, to)| is_end(from) && is_end(to))
    };
    has('{', '}', |text| text.contains(',')) || has('[', ']', range)
}

/// `\[`, `\]`, `\{` and `\}` without the backslash, which Chrome writes so
/// that curl takes them as text.
fn unescape_glob(url: &str) -> Option<String> {
    let mut out = Template::default();
    for (_, piece) in pieces(url) {
        match piece {
            Piece::Variable(name) => out.variable(name),
            Piece::Text(text) => {
                let mut plain = String::with_capacity(text.len());
                let mut chars = text.chars().peekable();
                while let Some(c) = chars.next() {
                    if c != '\\' || !matches!(chars.peek(), Some('[' | ']' | '{' | '}')) {
                        plain.push(c);
                    }
                }
                out.text(&plain);
            }
        }
    }
    out.finish()
}
