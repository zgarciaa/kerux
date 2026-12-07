//! Replacing `{{name}}` with values: [`Resolver`] and the resolved request.

use std::collections::{BTreeMap, HashMap};
use std::error::Error;
use std::fmt;

use super::template::{Piece, parse};
use super::{Binding, Scope, SecretError, SecretKey, SecretStore, Source};
use crate::model::{
    ApiKeyLocation, Assert, AssertValue, Auth, Body, HeaderCheck, JsonCheck, Method, Param,
    PartContent, Request, Sensitive,
};

/// How deep variables may use other variables: `a = "{{b}}"` is one level.
/// Deeper nesting is an error rather than a stack overflow.
pub const MAX_DEPTH: usize = 64;

/// What to do with a name no scope defines.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum OnUnresolved {
    /// An error listing every missing name: the request is not sent.
    #[default]
    Error,
    /// Leave `{{name}}` in the text (`--allow-unresolved`).
    Keep,
}

/// A resolved string. If any part of it came from a secret, `Debug` and
/// `Display` print `***`, and [`Text::shown`] is the text with each secret
/// part as `***`: what logs and the history may show.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Text {
    value: String,
    /// `Some` exactly when the text holds a secret.
    shown: Option<String>,
    /// The secrets in the text: the value of each secret variable, and the
    /// whole text of a credential field. No repeats, none empty.
    secrets: Vec<Sensitive>,
}

/// What a secret, or a whole credential field, is shown as.
pub const HIDDEN: &str = "***";

impl Text {
    pub fn plain(value: impl Into<String>) -> Self {
        Text {
            value: value.into(),
            shown: None,
            secrets: Vec::new(),
        }
    }

    /// Text that is all secret: a secret's value, or a credential field.
    pub fn secret(value: impl Into<String>) -> Self {
        let mut text = Text::plain(value);
        text.hide();
        text
    }

    /// The text, for building the request; never for logs or history.
    pub fn as_str(&self) -> &str {
        &self.value
    }

    pub fn into_string(self) -> String {
        self.value
    }

    /// Whether the text holds a secret value or is a credential field.
    pub fn is_secret(&self) -> bool {
        self.shown.is_some()
    }

    /// The text with each secret part as `***`: `Key ***` for `Key
    /// {{api_key}}`, `***` for a credential field. The text itself when it
    /// holds no secret.
    pub fn shown(&self) -> &str {
        self.shown.as_deref().unwrap_or(&self.value)
    }

    /// The secret values in the text, for finding them where a server
    /// repeats them.
    pub fn secrets(&self) -> &[Sensitive] {
        &self.secrets
    }

    /// Appends text that is not secret.
    pub fn push_str(&mut self, text: &str) {
        self.value.push_str(text);
        if let Some(shown) = &mut self.shown {
            shown.push_str(text);
        }
    }

    /// Appends `other`, whose secret parts stay hidden in the shown text.
    pub fn push_text(&mut self, other: &Text) {
        if other.is_secret() && self.shown.is_none() {
            self.shown = Some(self.value.clone());
        }
        if let Some(shown) = &mut self.shown {
            shown.push_str(other.shown());
        }
        self.value.push_str(&other.value);
        for secret in &other.secrets {
            self.add_secret(secret.clone());
        }
    }

    /// Makes the whole text secret: a credential field.
    fn hide(&mut self) {
        self.shown = Some(HIDDEN.to_owned());
        self.add_secret(Sensitive::new(self.value.clone()));
    }

    fn add_secret(&mut self, secret: Sensitive) {
        if !secret.expose().is_empty() && !self.secrets.contains(&secret) {
            self.secrets.push(secret);
        }
    }
}

impl fmt::Debug for Text {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.is_secret() {
            f.write_str(HIDDEN)
        } else {
            fmt::Debug::fmt(&self.value, f)
        }
    }
}

impl fmt::Display for Text {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.is_secret() {
            f.write_str(HIDDEN)
        } else {
            f.write_str(&self.value)
        }
    }
}

/// Where a variable is used.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Field {
    Url,
    /// A query param, by its name as written.
    Query(String),
    /// A header, by its name as written.
    Header(String),
    /// The body's content, path or content type.
    Body,
    /// A field of a form body, by its name as written.
    FormField(String),
    /// A part of a multipart body, by its name as written.
    Part(String),
    /// An auth field: `token`, `username`, `password`, `name`, `value`.
    Auth(&'static str),
    /// An assert, by its place in the file, from 1.
    Assert(usize),
    /// The value of another variable.
    Variable(String),
}

impl fmt::Display for Field {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Field::Url => f.write_str("the URL"),
            Field::Query(name) => write!(f, "query param `{name}`"),
            Field::Header(name) => write!(f, "header `{name}`"),
            Field::Body => f.write_str("the body"),
            Field::FormField(name) => write!(f, "form field `{name}`"),
            Field::Part(name) => write!(f, "part `{name}`"),
            Field::Auth(field) => write!(f, "auth `{field}`"),
            Field::Assert(n) => write!(f, "assert {n}"),
            Field::Variable(name) => write!(f, "variable `{name}`"),
        }
    }
}

/// A name no scope defines, and everywhere it is used.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Missing {
    pub name: String,
    /// In the order they were found, without repeats.
    pub used_in: Vec<Field>,
}

/// Why a request's variables could not be resolved. Messages name
/// variables and fields, never a value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ResolveError {
    /// Every missing name, by name.
    Unresolved(Vec<Missing>),
    /// Variables whose values use each other: `[a, b, a]` for `a → b → a`.
    Cycle(Vec<String>),
    /// Variables nested more than [`MAX_DEPTH`] levels, by the outermost.
    TooDeep(String),
    Secret(SecretError),
}

impl fmt::Display for ResolveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ResolveError::Unresolved(missing) => {
                let plural = if missing.len() == 1 { "" } else { "s" };
                write!(f, "unresolved variable{plural}: ")?;
                for (i, m) in missing.iter().enumerate() {
                    if i > 0 {
                        f.write_str("; ")?;
                    }
                    write!(f, "`{}` in ", m.name)?;
                    for (j, field) in m.used_in.iter().enumerate() {
                        if j > 0 {
                            f.write_str(", ")?;
                        }
                        write!(f, "{field}")?;
                    }
                }
                Ok(())
            }
            ResolveError::Cycle(names) => {
                write!(
                    f,
                    "variables use each other in a cycle: {}",
                    names.join(" → ")
                )
            }
            ResolveError::TooDeep(name) => write!(
                f,
                "variable `{name}` uses variables nested more than {MAX_DEPTH} levels deep"
            ),
            ResolveError::Secret(error) => write!(f, "{error}"),
        }
    }
}

impl Error for ResolveError {}

/// A request with every variable resolved: what `core` turns into a
/// [`crate::PreparedRequest`]. Disabled params, fields and parts are left
/// out (their variables are not resolved).
#[derive(Clone, Debug, PartialEq)]
pub struct ResolvedRequest {
    pub method: Method,
    /// Without the query params.
    pub url: Text,
    /// Name and value, in file order.
    pub query: Vec<(Text, Text)>,
    pub headers: Vec<(Text, Text)>,
    pub body: Option<ResolvedBody>,
    /// The auth that is sent: the request's own, or the one it inherits
    /// ([`Scope::inherited_auth`]).
    pub auth: ResolvedAuth,
    /// In file order.
    pub asserts: Vec<ResolvedAssert>,
}

/// An [`Assert`] with its variables resolved. If any of them held a secret,
/// `Debug` prints `***`.
#[derive(Clone, PartialEq)]
pub struct ResolvedAssert {
    assert: Assert,
    /// The secrets in it.
    secrets: Vec<Sensitive>,
}

impl ResolvedAssert {
    /// The assert, for checking it; never for logs or history.
    pub fn assert(&self) -> &Assert {
        &self.assert
    }

    /// The secret values in it.
    pub fn secrets(&self) -> &[Sensitive] {
        &self.secrets
    }
}

/// An assert with no variables.
impl From<Assert> for ResolvedAssert {
    fn from(assert: Assert) -> Self {
        ResolvedAssert {
            assert,
            secrets: Vec::new(),
        }
    }
}

impl fmt::Debug for ResolvedAssert {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.secrets.is_empty() {
            fmt::Debug::fmt(&self.assert, f)
        } else {
            f.write_str(HIDDEN)
        }
    }
}

/// [`Body`], resolved.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ResolvedBody {
    Json(Text),
    Xml(Text),
    Text {
        content: Text,
        content_type: Option<Text>,
    },
    Form(Vec<(Text, Text)>),
    Multipart(Vec<ResolvedPart>),
    File {
        path: Text,
        content_type: Option<Text>,
    },
}

/// An enabled [`crate::model::Part`], resolved.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedPart {
    pub name: Text,
    pub content: ResolvedPartContent,
    pub content_type: Option<Text>,
}

/// [`PartContent`], resolved.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ResolvedPartContent {
    Text(Text),
    File(Text),
}

/// [`Auth`], resolved, with inheritance applied: `inherit` has become the
/// auth it inherits. Credentials (token, password, key value) are always
/// [`Text::secret`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ResolvedAuth {
    None,
    Bearer {
        token: Text,
    },
    Basic {
        username: Text,
        password: Text,
    },
    ApiKey {
        name: Text,
        value: Text,
        location: ApiKeyLocation,
    },
}

/// Resolves the strings of one request. Each variable is resolved once and
/// each secret read once, however often they are used; missing names are
/// collected until [`Resolver::finish`].
pub struct Resolver<'s, 'a> {
    scope: &'s Scope<'a>,
    secrets: &'s dyn SecretStore,
    on_unresolved: OnUnresolved,
    resolved: HashMap<String, Text>,
    missing: BTreeMap<String, Vec<Field>>,
    /// The variables being resolved, outermost first: for cycles.
    stack: Vec<String>,
}

impl<'s, 'a> Resolver<'s, 'a> {
    pub fn new(
        scope: &'s Scope<'a>,
        secrets: &'s dyn SecretStore,
        on_unresolved: OnUnresolved,
    ) -> Self {
        Resolver {
            scope,
            secrets,
            on_unresolved,
            resolved: HashMap::new(),
            missing: BTreeMap::new(),
            stack: Vec::new(),
        }
    }

    /// `template` with its variables replaced; `field` is where it is used,
    /// for errors. A missing name is written back as `{{name}}` and noted
    /// for [`Resolver::finish`]. A cycle or a secret that cannot be read
    /// fails at once.
    pub fn text(&mut self, template: &str, field: Field) -> Result<Text, ResolveError> {
        let mut out = Text::plain(String::with_capacity(template.len()));
        for (_, piece) in parse(template) {
            match piece {
                Piece::Text(text) => out.push_str(text),
                Piece::Variable(name) => match self.variable(name)? {
                    Some(value) => out.push_text(&value),
                    None => {
                        let used_in = self.missing.entry(name.to_owned()).or_default();
                        if !used_in.contains(&field) {
                            used_in.push(field.clone());
                        }
                        out.push_str("{{");
                        out.push_str(name);
                        out.push_str("}}");
                    }
                },
            }
        }
        Ok(out)
    }

    /// The value of `name`, or `None` if no scope defines it.
    fn variable(&mut self, name: &str) -> Result<Option<Text>, ResolveError> {
        if let Some(value) = self.resolved.get(name) {
            return Ok(Some(value.clone()));
        }
        if let Some(at) = self.stack.iter().position(|n| n == name) {
            let mut cycle = self.stack[at..].to_vec();
            cycle.push(name.to_owned());
            return Err(ResolveError::Cycle(cycle));
        }
        let scope = self.scope;
        let Some((source, binding)) = scope.get(name) else {
            return Ok(None);
        };
        let value = match binding {
            Binding::Value(template) => {
                if self.stack.len() == MAX_DEPTH {
                    return Err(ResolveError::TooDeep(self.stack[0].clone()));
                }
                self.stack.push(name.to_owned());
                let value = self.text(template, Field::Variable(name.to_owned()));
                self.stack.pop();
                let mut value = value?;
                // A secret given as `--var` is still a secret.
                if *source == Source::Cli && scope.declares_secret(name) {
                    value.hide();
                }
                value
            }
            Binding::Secret(reference) => {
                let key = SecretKey {
                    collection: scope.collection_id(),
                    environment: match source {
                        Source::Environment(stem) => Some(stem.as_str()),
                        _ => None,
                    },
                    name,
                };
                let value = self
                    .secrets
                    .get(&key, reference)
                    .map_err(ResolveError::Secret)?;
                Text::secret(value.expose())
            }
        };
        self.resolved.insert(name.to_owned(), value.clone());
        Ok(Some(value))
    }

    /// A credential field: always secret.
    fn credential(&mut self, template: &str, field: Field) -> Result<Text, ResolveError> {
        let mut text = self.text(template, field)?;
        text.hide();
        Ok(text)
    }

    fn params(
        &mut self,
        params: &[Param],
        field: fn(String) -> Field,
    ) -> Result<Vec<(Text, Text)>, ResolveError> {
        params
            .iter()
            .filter(|param| param.enabled)
            .map(|param| {
                let field = field(param.name.clone());
                Ok((
                    self.text(&param.name, field.clone())?,
                    self.text(&param.value, field)?,
                ))
            })
            .collect()
    }

    fn optional(&mut self, template: Option<&str>) -> Result<Option<Text>, ResolveError> {
        template.map(|t| self.text(t, Field::Body)).transpose()
    }

    /// Every string of `request` that is sent (URL, enabled params and
    /// headers, body and auth) and those of its asserts.
    pub fn request(&mut self, request: &Request) -> Result<ResolvedRequest, ResolveError> {
        Ok(ResolvedRequest {
            method: request.method.clone(),
            url: self.text(&request.url, Field::Url)?,
            query: self.params(&request.query, Field::Query)?,
            headers: self.params(&request.headers, Field::Header)?,
            body: request
                .body
                .as_ref()
                .map(|body| self.body(body))
                .transpose()?,
            auth: self.auth(&request.auth)?,
            asserts: request
                .asserts
                .iter()
                .enumerate()
                .map(|(i, assert)| self.assert(assert, Field::Assert(i + 1)))
                .collect::<Result<_, _>>()?,
        })
    }

    fn assert(&mut self, assert: &Assert, field: Field) -> Result<ResolvedAssert, ResolveError> {
        // Collects the secrets of every text of the assert.
        let mut all = Text::default();
        let mut text = |template: &str| -> Result<String, ResolveError> {
            let text = self.text(template, field.clone())?;
            all.push_text(&text);
            Ok(text.into_string())
        };
        let assert = match assert {
            Assert::Status(_) | Assert::MaxDuration { .. } => assert.clone(),
            Assert::Header { name, check } => Assert::Header {
                name: text(name)?,
                check: match check {
                    HeaderCheck::Exists(exists) => HeaderCheck::Exists(*exists),
                    HeaderCheck::Equals(value) => HeaderCheck::Equals(text(value)?),
                    HeaderCheck::Contains(value) => HeaderCheck::Contains(text(value)?),
                },
            },
            Assert::JsonPath { path, check } => Assert::JsonPath {
                path: text(path)?,
                check: match check {
                    JsonCheck::Equals(value) => JsonCheck::Equals(assert_value(value, &mut text)?),
                    JsonCheck::NotEquals(value) => {
                        JsonCheck::NotEquals(assert_value(value, &mut text)?)
                    }
                    JsonCheck::Contains(value) => {
                        JsonCheck::Contains(assert_value(value, &mut text)?)
                    }
                    JsonCheck::Exists(_)
                    | JsonCheck::Gt(_)
                    | JsonCheck::Ge(_)
                    | JsonCheck::Lt(_)
                    | JsonCheck::Le(_)
                    | JsonCheck::Type(_) => check.clone(),
                },
            },
        };
        Ok(ResolvedAssert {
            assert,
            secrets: all.secrets,
        })
    }

    pub fn body(&mut self, body: &Body) -> Result<ResolvedBody, ResolveError> {
        Ok(match body {
            Body::Json { content } => ResolvedBody::Json(self.text(content, Field::Body)?),
            Body::Xml { content } => ResolvedBody::Xml(self.text(content, Field::Body)?),
            Body::Text {
                content,
                content_type,
            } => ResolvedBody::Text {
                content: self.text(content, Field::Body)?,
                content_type: self.optional(content_type.as_deref())?,
            },
            Body::Form { fields } => ResolvedBody::Form(self.params(fields, Field::FormField)?),
            Body::Multipart { parts } => ResolvedBody::Multipart(
                parts
                    .iter()
                    .filter(|part| part.enabled)
                    .map(|part| {
                        let field = Field::Part(part.name.clone());
                        Ok(ResolvedPart {
                            name: self.text(&part.name, field.clone())?,
                            content: match &part.content {
                                PartContent::Text(value) => {
                                    ResolvedPartContent::Text(self.text(value, field.clone())?)
                                }
                                PartContent::File(path) => {
                                    ResolvedPartContent::File(self.text(path, field.clone())?)
                                }
                            },
                            content_type: part
                                .content_type
                                .as_deref()
                                .map(|t| self.text(t, field))
                                .transpose()?,
                        })
                    })
                    .collect::<Result<_, ResolveError>>()?,
            ),
            Body::File { path, content_type } => ResolvedBody::File {
                path: self.text(path, Field::Body)?,
                content_type: self.optional(content_type.as_deref())?,
            },
        })
    }

    /// `auth` resolved; `inherit` is the scope's
    /// [inherited auth](Scope::inherited_auth), whose variables are resolved
    /// in this (the request's) scope.
    pub fn auth(&mut self, auth: &Auth) -> Result<ResolvedAuth, ResolveError> {
        let auth = match auth {
            Auth::Inherit => self.scope.inherited_auth().1,
            own => own,
        };
        Ok(match auth {
            // An inherited auth never inherits; `None` covers a collection
            // built in memory with `inherit`.
            Auth::Inherit | Auth::None => ResolvedAuth::None,
            Auth::Bearer { token } => ResolvedAuth::Bearer {
                token: self.credential(token.expose(), Field::Auth("token"))?,
            },
            Auth::Basic { username, password } => ResolvedAuth::Basic {
                username: self.text(username, Field::Auth("username"))?,
                password: self.credential(password.expose(), Field::Auth("password"))?,
            },
            Auth::ApiKey {
                name,
                value,
                location,
            } => ResolvedAuth::ApiKey {
                name: self.text(name, Field::Auth("name"))?,
                value: self.credential(value.expose(), Field::Auth("value"))?,
                location: *location,
            },
        })
    }

    /// With [`OnUnresolved::Error`], an error listing every missing name
    /// found so far; otherwise `Ok`.
    pub fn finish(self) -> Result<(), ResolveError> {
        if self.missing.is_empty() || self.on_unresolved == OnUnresolved::Keep {
            return Ok(());
        }
        Err(ResolveError::Unresolved(
            self.missing
                .into_iter()
                .map(|(name, used_in)| Missing { name, used_in })
                .collect(),
        ))
    }
}

/// `value` with `text` applied to its strings, not to the keys of tables.
fn assert_value(
    value: &AssertValue,
    text: &mut impl FnMut(&str) -> Result<String, ResolveError>,
) -> Result<AssertValue, ResolveError> {
    Ok(match value {
        AssertValue::String(string) => AssertValue::String(text(string)?),
        AssertValue::Number(_) | AssertValue::Boolean(_) => value.clone(),
        AssertValue::Array(values) => AssertValue::Array(
            values
                .iter()
                .map(|value| assert_value(value, text))
                .collect::<Result<_, _>>()?,
        ),
        AssertValue::Table(table) => AssertValue::Table(
            table
                .iter()
                .map(|(key, value)| Ok((key.clone(), assert_value(value, text)?)))
                .collect::<Result<_, ResolveError>>()?,
        ),
    })
}

/// Resolves every string of `request` that is sent in `scope`, and its
/// asserts.
pub fn resolve_request(
    scope: &Scope<'_>,
    request: &Request,
    secrets: &dyn SecretStore,
    on_unresolved: OnUnresolved,
) -> Result<ResolvedRequest, ResolveError> {
    let mut resolver = Resolver::new(scope, secrets, on_unresolved);
    let resolved = resolver.request(request)?;
    resolver.finish()?;
    Ok(resolved)
}
