//! Request files ([spec](../../../../docs/collection-format.md#request-file))
//! and their bodies ([spec](../../../../docs/collection-format.md#body)).

use std::fmt;

use serde::Deserialize;

use super::{Assert, Auth, Scripts, Variables, check_fields};

/// One request file.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    /// Display name. The file name is the identity (see [`super::Collection`]).
    pub name: String,
    pub description: Option<String>,
    pub method: Method,
    /// Without the `query` params; may hold a `?` written by hand.
    pub url: String,
    #[serde(default)]
    pub query: Vec<Param>,
    #[serde(default)]
    pub headers: Vec<Param>,
    #[serde(default)]
    pub variables: Variables,
    #[serde(default)]
    pub auth: Auth,
    /// `None`: no body.
    pub body: Option<Body>,
    #[serde(default)]
    pub scripts: Scripts,
    /// Checked against the response, in order.
    #[serde(default)]
    pub asserts: Vec<Assert>,
}

impl Request {
    /// A new request named `name`: `GET`, no URL yet, the auth of its
    /// folder.
    pub fn new(name: impl Into<String>) -> Self {
        Request {
            name: name.into(),
            description: None,
            method: Method("GET".to_owned()),
            url: String::new(),
            query: Vec::new(),
            headers: Vec::new(),
            variables: Variables::default(),
            auth: Auth::Inherit,
            body: None,
            scripts: Scripts::default(),
            asserts: Vec::new(),
        }
    }
}

/// An HTTP method token (RFC 9110 `token`): `GET`, `POST` or a custom one,
/// kept as written (methods are case-sensitive).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(try_from = "String")]
pub struct Method(String);

impl Method {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for Method {
    type Error = String;

    fn try_from(method: String) -> Result<Self, String> {
        let tchar = |c: char| c.is_ascii_alphanumeric() || "!#$%&'*+-.^_`|~".contains(c);
        if method.is_empty() || !method.chars().all(tchar) {
            return Err(format!("`{method}` is not an HTTP method token"));
        }
        Ok(Method(method))
    }
}

impl fmt::Display for Method {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// A query parameter, header or form field: `{ name = "…", value = "…" }`,
/// with `enabled = false` to keep it in the file without sending it.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Param {
    pub name: String,
    pub value: String,
    #[serde(default = "yes")]
    pub enabled: bool,
}

impl Param {
    /// An enabled param.
    pub fn new(name: impl Into<String>, value: impl Into<String>) -> Self {
        Param {
            name: name.into(),
            value: value.into(),
            enabled: true,
        }
    }
}

fn yes() -> bool {
    true
}

/// A request body, by its `type`.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(try_from = "RawBody")]
pub enum Body {
    Json {
        content: String,
    },
    Xml {
        content: String,
    },
    Text {
        content: String,
        content_type: Option<String>,
    },
    /// URL-encoded fields.
    Form {
        fields: Vec<Param>,
    },
    Multipart {
        parts: Vec<Part>,
    },
    /// A file sent as the whole body. `path` is relative to the collection
    /// folder, with `/` separators.
    File {
        path: String,
        content_type: Option<String>,
    },
}

/// One part of a multipart body.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(try_from = "RawPart")]
pub struct Part {
    pub name: String,
    pub content: PartContent,
    pub content_type: Option<String>,
    pub enabled: bool,
}

/// What a part sends: `value` or `file`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PartContent {
    Text(String),
    /// A path relative to the collection folder, with `/` separators; sent
    /// with its file name.
    File(String),
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
enum BodyType {
    Json,
    Xml,
    Text,
    Form,
    Multipart,
    File,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawBody {
    #[serde(rename = "type")]
    kind: BodyType,
    content: Option<String>,
    content_type: Option<String>,
    fields: Option<Vec<Param>>,
    parts: Option<Vec<Part>>,
    path: Option<String>,
}

impl TryFrom<RawBody> for Body {
    type Error = String;

    fn try_from(raw: RawBody) -> Result<Self, String> {
        let present = [
            ("content", raw.content.is_some()),
            ("content_type", raw.content_type.is_some()),
            ("fields", raw.fields.is_some()),
            ("parts", raw.parts.is_some()),
            ("path", raw.path.is_some()),
        ];
        // `fields` and `parts` may be left out: an empty array is not written.
        let (what, allowed, required): (&str, &[&str], &[&str]) = match raw.kind {
            BodyType::Json => ("body type `json`", &["content"], &["content"]),
            BodyType::Xml => ("body type `xml`", &["content"], &["content"]),
            BodyType::Text => (
                "body type `text`",
                &["content", "content_type"],
                &["content"],
            ),
            BodyType::Form => ("body type `form`", &["fields"], &[]),
            BodyType::Multipart => ("body type `multipart`", &["parts"], &[]),
            BodyType::File => ("body type `file`", &["path", "content_type"], &["path"]),
        };
        check_fields(what, &present, allowed, required)?;
        let content = raw.content.unwrap_or_default();
        Ok(match raw.kind {
            BodyType::Json => Body::Json { content },
            BodyType::Xml => Body::Xml { content },
            BodyType::Text => Body::Text {
                content,
                content_type: raw.content_type,
            },
            BodyType::Form => Body::Form {
                fields: raw.fields.unwrap_or_default(),
            },
            BodyType::Multipart => Body::Multipart {
                parts: raw.parts.unwrap_or_default(),
            },
            BodyType::File => Body::File {
                path: raw.path.unwrap_or_default(),
                content_type: raw.content_type,
            },
        })
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawPart {
    name: String,
    value: Option<String>,
    file: Option<String>,
    content_type: Option<String>,
    #[serde(default = "yes")]
    enabled: bool,
}

impl TryFrom<RawPart> for Part {
    type Error = String;

    fn try_from(raw: RawPart) -> Result<Self, String> {
        let content = match (raw.value, raw.file) {
            (Some(value), None) => PartContent::Text(value),
            (None, Some(file)) => PartContent::File(file),
            (Some(_), Some(_)) => {
                return Err(format!(
                    "part `{}` has both `value` and `file`: a part sends one",
                    raw.name
                ));
            }
            (None, None) => {
                return Err(format!(
                    "part `{}` needs `value` (text) or `file` (a file)",
                    raw.name
                ));
            }
        };
        Ok(Part {
            name: raw.name,
            content,
            content_type: raw.content_type,
            enabled: raw.enabled,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn methods_are_tokens() {
        for method in ["GET", "POST", "PROPFIND", "get", "M-SEARCH", "X_1"] {
            assert_eq!(
                Method::try_from(method.to_owned()).unwrap().as_str(),
                method
            );
        }
        for method in ["", "GET ", "PO ST", "GET\n", "(GET)", "GÉT"] {
            assert!(Method::try_from(method.to_owned()).is_err(), "{method:?}");
        }
    }
}
