//! The content types that a body sends without being told to, and what body
//! a content type asks for.

pub(crate) const JSON: &str = "application/json";
pub(crate) const XML: &str = "application/xml";
pub(crate) const FORM: &str = "application/x-www-form-urlencoded";
pub(crate) const MULTIPART: &str = "multipart/form-data";
pub(crate) const TEXT: &str = "text/plain; charset=utf-8";
pub(crate) const BINARY: &str = "application/octet-stream";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Json,
    Xml,
    Form,
    Other,
}

/// What `content_type` says the body is.
pub(crate) fn kind(content_type: &str) -> Kind {
    let essence = content_type.split(';').next().unwrap_or_default();
    let essence = essence.trim().to_ascii_lowercase();
    if essence == JSON || essence.ends_with("+json") {
        Kind::Json
    } else if essence == XML || essence == "text/xml" || essence.ends_with("+xml") {
        Kind::Xml
    } else if essence == FORM {
        Kind::Form
    } else {
        Kind::Other
    }
}
