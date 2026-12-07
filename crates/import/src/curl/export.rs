//! Exports a request as a `curl` command for bash: [`export`].

use std::fmt;
use std::path::Path;

use kerux_core::model::{
    ApiKeyLocation, Auth, Body, Method, Param, Part, PartContent, Request, Scripts, SecretRef,
    Sensitive, Variables,
};
use kerux_core::prepare::encode_component;
use kerux_core::vars::{
    HIDDEN, OnUnresolved, Piece, ResolveError, ResolvedAuth, ResolvedBody, ResolvedPartContent,
    ResolvedRequest, Scope, SecretError, SecretKey, SecretStore, Text, parse, resolve_request,
};

use super::{BINARY, JSON, TEXT, XML};
use crate::template;

/// What a command says for each `{{name}}`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Names {
    /// `{{name}}`, as the request has it: [`super::parse`] reads it back.
    Keep,
    /// Its value: the command can be run.
    Resolve,
}

/// What a command says for each secret: the value of a secret variable, and
/// the text of a credential (token, password, API key).
#[derive(Clone, Copy)]
pub enum Secrets<'s> {
    /// `***`. No secret is read.
    Hide,
    /// The secret itself, read from the store if it is a variable's.
    Include(&'s dyn SecretStore),
}

/// Why a request has no command.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExportError {
    Resolve(ResolveError),
    /// curl, or the command line, cannot say it.
    Unsupported(&'static str),
}

impl fmt::Display for ExportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ExportError::Resolve(error) => write!(f, "{error}"),
            ExportError::Unsupported(what) => write!(f, "curl cannot send {what}"),
        }
    }
}

impl std::error::Error for ExportError {}

impl From<ResolveError> for ExportError {
    fn from(error: ResolveError) -> Self {
        ExportError::Resolve(error)
    }
}

/// The `curl` command that sends `request`, with the auth it inherits in
/// `scope`. What is disabled is left out, and so are the cookies of the jar.
///
/// It does not follow redirects (`-L`): curl would repeat a `-X` method and
/// send an API key to whatever host the redirect names; Kerux does neither.
///
/// With [`Names::Resolve`] files are named by their full path, and a
/// `{{name}}` that is text is written as it is sent, without its backslash.
pub fn export(
    scope: &Scope<'_>,
    request: &Request,
    names: Names,
    secrets: Secrets<'_>,
) -> Result<String, ExportError> {
    // A name that only an assert uses is not needed.
    let mut request = Request {
        scripts: Scripts::default(),
        asserts: Vec::new(),
        ..request.clone()
    };
    let hide = matches!(secrets, Secrets::Hide);
    if names == Names::Resolve {
        let store = match secrets {
            Secrets::Hide => &Hidden,
            Secrets::Include(store) => store,
        };
        let resolved = resolve_request(scope, &request, store, OnUnresolved::Error)?;
        request = literal(resolved, scope.root(), hide)?;
    } else {
        if request.auth == Auth::Inherit {
            request.auth = scope.inherited_auth().1.clone();
        }
        if hide {
            hide_credential(&mut request.auth);
        }
    }
    Writer {
        literal: names == Names::Resolve,
        hide,
        args: Vec::new(),
    }
    .command(request)
}

/// Stands for every secret when none is shown.
struct Hidden;

impl SecretStore for Hidden {
    fn get(&self, _: &SecretKey<'_>, _: &SecretRef) -> Result<Sensitive, SecretError> {
        Ok(Sensitive::new(HIDDEN))
    }
}

/// `***` for the text of the credential; its variables stay.
fn hide_credential(auth: &mut Auth) {
    let (Auth::Bearer { token: credential }
    | Auth::Basic {
        password: credential,
        ..
    }
    | Auth::ApiKey {
        value: credential, ..
    }) = auth
    else {
        return;
    };
    let mut shown = String::new();
    for (range, piece) in parse(credential.expose()) {
        match piece {
            Piece::Variable(_) => shown.push_str(&credential.expose()[range]),
            // An escape makes two pieces of one text.
            Piece::Text(_) if shown.ends_with(HIDDEN) => {}
            Piece::Text(_) => shown.push_str(HIDDEN),
        }
    }
    *credential = Sensitive::new(shown);
}

/// `resolved` as a request whose strings are literal text, not templates.
fn literal(resolved: ResolvedRequest, root: &Path, hide: bool) -> Result<Request, ExportError> {
    let text = |text: Text| {
        if hide {
            text.shown().to_owned()
        } else {
            text.into_string()
        }
    };
    let params = |params: Vec<(Text, Text)>| -> Vec<Param> {
        params
            .into_iter()
            .map(|(name, value)| Param::new(text(name), text(value)))
            .collect()
    };
    let file = |path: Text| -> Result<String, ExportError> {
        let path = root.join(text(path)).into_os_string().into_string();
        let path = path.map_err(|_| ExportError::Unsupported("a file whose path is not UTF-8"))?;
        Ok(if cfg!(windows) {
            path.replace('\\', "/")
        } else {
            path
        })
    };
    Ok(Request {
        name: String::new(),
        description: None,
        method: resolved.method,
        url: text(resolved.url),
        query: params(resolved.query),
        headers: params(resolved.headers),
        variables: Variables::default(),
        auth: match resolved.auth {
            ResolvedAuth::None => Auth::None,
            ResolvedAuth::Bearer { token } => Auth::Bearer {
                token: Sensitive::new(text(token)),
            },
            ResolvedAuth::Basic { username, password } => {
                super::basic(text(username), text(password))
            }
            ResolvedAuth::ApiKey {
                name,
                value,
                location,
            } => Auth::ApiKey {
                name: text(name),
                value: Sensitive::new(text(value)),
                location,
            },
        },
        body: match resolved.body {
            None => None,
            Some(ResolvedBody::Json(content)) => Some(Body::Json {
                content: text(content),
            }),
            Some(ResolvedBody::Xml(content)) => Some(Body::Xml {
                content: text(content),
            }),
            Some(ResolvedBody::Text {
                content,
                content_type,
            }) => Some(Body::Text {
                content: text(content),
                content_type: content_type.map(text),
            }),
            Some(ResolvedBody::Form(fields)) => Some(Body::Form {
                fields: params(fields),
            }),
            Some(ResolvedBody::Multipart(parts)) => Some(Body::Multipart {
                parts: parts
                    .into_iter()
                    .map(|part| {
                        Ok(Part {
                            name: text(part.name),
                            content: match part.content {
                                ResolvedPartContent::Text(value) => PartContent::Text(text(value)),
                                ResolvedPartContent::File(path) => PartContent::File(file(path)?),
                            },
                            content_type: part.content_type.map(text),
                            enabled: true,
                        })
                    })
                    .collect::<Result<_, ExportError>>()?,
            }),
            Some(ResolvedBody::File { path, content_type }) => Some(Body::File {
                path: file(path)?,
                content_type: content_type.map(text),
            }),
        },
        scripts: Scripts::default(),
        asserts: Vec::new(),
    })
}

struct Writer {
    /// The request's strings are literal text, not templates.
    literal: bool,
    /// They may have `***` for a secret.
    hide: bool,
    /// Each option that has a value, with it.
    args: Vec<(&'static str, String)>,
}

impl Writer {
    fn command(mut self, request: Request) -> Result<String, ExportError> {
        let enabled = |params: Vec<Param>| params.into_iter().filter(|param| param.enabled);
        let mut query: Vec<Param> = enabled(request.query).collect();
        let headers: Vec<Param> = enabled(request.headers).collect();
        let is_set = |name: &str| headers.iter().any(|h| h.name.eq_ignore_ascii_case(name));
        for header in &headers {
            self.header(&header.name, &header.value)?;
        }
        match request.auth {
            Auth::Bearer { token } if !is_set("Authorization") => {
                self.header("Authorization", &format!("Bearer {}", token.expose()))?;
            }
            Auth::Basic { username, password } if !is_set("Authorization") => {
                let user = format!("{username}:{}", password.expose());
                self.args.push(("-u", user));
            }
            Auth::ApiKey {
                name,
                value,
                location,
            } => match location {
                ApiKeyLocation::Query => query.push(Param::new(name, value.expose())),
                ApiKeyLocation::Header if is_set(&name) => {}
                ApiKeyLocation::Header => self.header(&name, value.expose())?,
            },
            _ => {}
        }
        let has_body = request.body.is_some();
        if let Some(body) = request.body {
            self.body(body, is_set("Content-Type"))?;
        }

        let (url, globoff) = self.url(&request.url, &query);
        // A command line has no way to say it.
        if url.contains('\0') || self.args.iter().any(|(_, value)| value.contains('\0')) {
            return Err(ExportError::Unsupported("a NUL character"));
        }
        let mut command = "curl".to_owned();
        command.push_str(&method_option(&request.method, has_body));
        if globoff {
            command.push_str(" -g");
        }
        // Text that curl would read as an option.
        if url.starts_with('-') {
            command.push_str(" --url");
        }
        command.push(' ');
        command.push_str(&quote(&url));
        for (option, value) in &self.args {
            command.extend([" \\\n  ", option, " ", &quote(value)]);
        }
        Ok(command)
    }

    fn header(&mut self, name: &str, value: &str) -> Result<(), ExportError> {
        // Kerux does not send these either, and curl reads `@name` as a file.
        let is_token = |text: &str| {
            text.chars()
                .all(|c| c.is_ascii_graphic() && !"()<>@,;:\\\"/[]?={}".contains(c))
        };
        let mut pieces = self.pieces(name).into_iter();
        if name.is_empty() || !pieces.all(|piece| piece.is_ok_and(is_token) || piece.is_err()) {
            return Err(ExportError::Unsupported("a header name that is not valid"));
        }
        let value = value.trim_matches([' ', '\t']);
        if value.contains(|c: char| c.is_ascii_control() && c != '\t') {
            return Err(ExportError::Unsupported(
                "a header with a line break or another control character",
            ));
        }
        self.args.push((
            "-H",
            if value.is_empty() {
                // `Name:` would take the header out.
                format!("{name};")
            } else {
                format!("{name}: {value}")
            },
        ));
        Ok(())
    }

    /// The body, and its `Content-Type` unless the headers set one.
    fn body(&mut self, body: Body, has_type: bool) -> Result<(), ExportError> {
        let content_type = match &body {
            Body::Json { .. } => Some(JSON),
            Body::Xml { .. } => Some(XML),
            Body::Text { content_type, .. } => Some(content_type.as_deref().unwrap_or(TEXT)),
            Body::File { content_type, .. } => Some(content_type.as_deref().unwrap_or(BINARY)),
            // What curl sends.
            Body::Form { .. } | Body::Multipart { .. } => None,
        };
        if let Some(content_type) = content_type.filter(|_| !has_type) {
            self.header("Content-Type", content_type)?;
        }
        match body {
            Body::Json { content } | Body::Xml { content } | Body::Text { content, .. } => {
                self.args.push(("--data-raw", content));
            }
            Body::File { path, .. } => self.args.push(("--data-binary", format!("@{path}"))),
            Body::Form { fields } => {
                let fields: Vec<String> = fields
                    .iter()
                    .filter(|field| field.enabled)
                    .map(|field| {
                        format!("{}={}", self.encode(&field.name), self.encode(&field.value))
                    })
                    .collect();
                self.args.push(("--data-raw", fields.join("&")));
            }
            Body::Multipart { parts } => {
                let before = self.args.len();
                for part in parts.into_iter().filter(|part| part.enabled) {
                    self.part(part)?;
                }
                if self.args.len() == before {
                    return Err(ExportError::Unsupported("a multipart body without parts"));
                }
            }
        }
        Ok(())
    }

    fn part(&mut self, part: Part) -> Result<(), ExportError> {
        let name = part.name;
        if name.contains('=') {
            return Err(ExportError::Unsupported("a part with `=` in its name"));
        }
        // On one line, as Kerux sends it.
        let content_type = part.content_type.map(|t| t.replace(['\r', '\n'], " "));
        self.args.push(match (part.content, content_type) {
            (PartContent::Text(value), None) => ("--form-string", format!("{name}={value}")),
            (PartContent::Text(value), Some(content_type)) => {
                let value = form_quoted(&value);
                ("-F", format!("{name}={value};type={content_type}"))
            }
            (PartContent::File(path), content_type) => {
                let plain = path.trim() == path && !path.contains(['"', '\\', ',', ';']);
                let path = if plain { path } else { form_quoted(&path) };
                // Without a type, curl guesses one from the extension.
                let content_type = content_type.as_deref().unwrap_or(BINARY);
                ("-F", format!("{name}=@{path};type={content_type}"))
            }
        });
        Ok(())
    }

    /// The URL with `query` in it, and whether it has braces or brackets
    /// that curl would expand. The fragment, which is never sent, is left
    /// out.
    fn url(&self, url: &str, query: &[Param]) -> (String, bool) {
        let url = url.trim();
        let url = &url[..url.find('#').unwrap_or(url.len())];
        let host = url
            .find("://")
            .filter(|&at| !url[..at].contains(['/', '?']))
            .map_or(0, |at| at + 3);
        let path = url[host..]
            .find(['/', '?'])
            .map_or(url.len(), |at| host + at);
        let (host, path) = url.split_at(path);

        // curl sends the path as it is given: what Kerux's URL parser
        // encodes is encoded here.
        let mut out = host.to_owned();
        let mut in_query = false;
        let mut globoff = false;
        for piece in self.pieces(path) {
            let text = match piece {
                Ok(text) => text,
                Err(variable) => {
                    out.push_str(variable);
                    continue;
                }
            };
            for c in text.chars() {
                in_query |= c == '?';
                match c {
                    '\t' | '\n' | '\r' => {}
                    ' ' | '"' | '<' | '>' => encode_component(c.encode_utf8(&mut [0; 4]), &mut out),
                    '`' | '{' | '}' | '^' if !in_query => {
                        encode_component(c.encode_utf8(&mut [0; 4]), &mut out);
                    }
                    '\'' if in_query => out.push_str("%27"),
                    c if c.is_control() || !c.is_ascii() => {
                        encode_component(c.encode_utf8(&mut [0; 4]), &mut out);
                    }
                    c => {
                        globoff |= matches!(c, '[' | ']' | '{' | '}');
                        out.push(c);
                    }
                }
            }
        }

        // As `kerux_core::prepare::url_with_query` adds them.
        for (i, param) in query.iter().enumerate() {
            if i == 0 && !in_query {
                out.push('?');
            } else if i > 0 || !out.ends_with(['?', '&']) {
                out.push('&');
            }
            out.push_str(&self.encode(&param.name));
            if !param.value.is_empty() {
                out.push('=');
                out.push_str(&self.encode(&param.value));
            }
        }
        (out, globoff)
    }

    /// The text of `text`, and each variable as `Err("{{name}}")`.
    fn pieces<'t>(&self, text: &'t str) -> Vec<Result<&'t str, &'t str>> {
        if self.literal {
            return vec![Ok(text)];
        }
        parse(text)
            .into_iter()
            .map(|(range, piece)| match piece {
                Piece::Text(text) => Ok(text),
                Piece::Variable(_) => Err(&text[range]),
            })
            .collect()
    }

    /// `text` percent-encoded, its variables as they are.
    fn encode(&self, text: &str) -> String {
        let mut out = String::new();
        if self.literal {
            encode_component(text, &mut out);
        } else {
            out = template::encode(text);
        }
        if self.hide {
            // `***` stays readable, as in the history.
            out = out.replace("%2A%2A%2A", HIDDEN);
        }
        out
    }
}

/// The option that gives `method`, if curl would not choose it.
fn method_option(method: &Method, has_body: bool) -> String {
    match (method.as_str(), has_body) {
        ("GET", false) | ("POST", true) => String::new(),
        // With `-X HEAD` curl waits for a body.
        ("HEAD", false) => " -I".to_owned(),
        (method, _) => format!(" -X {}", quote(method)),
    }
}

/// A value of `-F` in its own quotes.
fn form_quoted(value: &str) -> String {
    format!("\"{}\"", value.replace('\\', r"\\").replace('"', "\\\""))
}

/// `word` quoted for bash and zsh. Control characters, which do not survive
/// being pasted in a terminal, are escaped (`$'…'`); line breaks stay.
fn quote(word: &str) -> String {
    let is_plain = |c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.');
    if !word.is_empty() && word.chars().all(is_plain) {
        return word.to_owned();
    }
    // Older versions of bash read each line on its own for `!`, and do not
    // see that a quote is open.
    let escaped = word.contains(|c: char| c.is_control() && c != '\n')
        || (word.contains('!') && word.contains('\n'));
    if !escaped {
        return format!("'{}'", word.replace('\'', r"'\''"));
    }
    let mut out = "$'".to_owned();
    for c in word.chars() {
        match c {
            '\\' => out.push_str(r"\\"),
            '\'' => out.push_str(r"\'"),
            '\t' => out.push_str(r"\t"),
            '\r' => out.push_str(r"\r"),
            c if c == '!' || (c.is_control() && c != '\n') => {
                for byte in c.encode_utf8(&mut [0; 4]).bytes() {
                    out.push_str(&format!("\\x{byte:02x}"));
                }
            }
            c => out.push(c),
        }
    }
    out.push('\'');
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::curl::words::split;

    #[test]
    fn words_are_quoted_for_bash() {
        for (word, quoted) in [
            ("PUT", "PUT"),
            ("", "''"),
            ("a b", "'a b'"),
            ("$x `y` \\ \"z\" !", "'$x `y` \\ \"z\" !'"),
            ("it's", r"'it'\''s'"),
            ("'", r"''\'''"),
            ("a\nb", "'a\nb'"),
            ("a\r\n\tit's \\n", "$'a\\r\n\\tit\\'s \\\\n'"),
            ("hi!\nb", "$'hi\\x21\nb'"),
            ("\u{1b}1\u{85}é", r"$'\x1b1\xc2\x85é'"),
        ] {
            assert_eq!(quote(word), quoted);
            assert_eq!(split(&format!("curl {quoted}")).unwrap().words[1], word);
        }
    }
}
