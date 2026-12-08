//! The canonical text of each file kind: the layout of spec v1's "How
//! Kerux writes files" ([spec](../../../docs/collection-format.md#how-kerux-writes-files)).
//! A new file is written as this; an existing file is edited towards it
//! ([`crate::edit`]), so the layout only shows in the lines that change.
//!
//! - Keys in the spec's order; tables after the plain keys.
//! - Arrays of params, parts and `order`: one element per line, two spaces
//!   of indent, a trailing comma; empty arrays left out.
//! - Defaults left out: `enabled = true`, `type = "inherit"` in folders and
//!   requests, `type = "none"` in the collection, empty tables.
//! - Basic strings on one line; `content`, scripts and a multi-line
//!   `description` as a multi-line literal string, or a multi-line basic
//!   string when the text cannot be one.

use std::fmt::Write as _;

use kerux_core::model::{
    ApiKeyLocation, Assert, AssertValue, Auth, Body, CollectionFile, Environment, FolderFile,
    HeaderCheck, JsonCheck, JsonType, Number, Param, Part, PartContent, Request, Scripts,
    StatusMatch, Variable, VariableDecls, Variables,
};
use kerux_core::storage::FileRef;

/// The canonical text of `file`.
pub fn render(file: FileRef<'_>) -> String {
    let mut out = Out::default();
    match file {
        FileRef::Collection(file) => collection(&mut out, file),
        FileRef::Folder(file) => folder(&mut out, file),
        FileRef::Request(request) => self::request(&mut out, request),
        FileRef::Environment(environment) => self::environment(&mut out, environment),
    }
    out.0
}

/// The spec's key order of a file kind, tables included: where a key that
/// is added to an existing file goes.
pub fn key_order(file: FileRef<'_>) -> &'static [&'static str] {
    match file {
        FileRef::Collection(_) => &[
            "version",
            "id",
            "name",
            "description",
            "order",
            "variables",
            "auth",
            "scripts",
        ],
        FileRef::Folder(_) => &[
            "name",
            "description",
            "order",
            "variables",
            "auth",
            "scripts",
        ],
        FileRef::Request(_) => &[
            "name",
            "description",
            "method",
            "url",
            "query",
            "headers",
            "variables",
            "auth",
            "body",
            "scripts",
            "asserts",
        ],
        FileRef::Environment(_) => &["name", "variables"],
    }
}

#[derive(Default)]
struct Out(String);

impl Out {
    /// `key = value`, `value` already TOML.
    fn key(&mut self, key: &str, value: &str) {
        let _ = writeln!(self.0, "{} = {value}", bare_or_quoted(key));
    }

    fn string(&mut self, key: &str, value: &str) {
        self.key(key, &basic(value));
    }

    /// A free-text field: one line, or a multi-line string.
    fn text(&mut self, key: &str, value: &str) {
        if value.contains('\n') {
            self.key(key, &multiline(value));
        } else {
            self.string(key, value);
        }
    }

    /// `[name]` (or `[[name]]`), after a blank line unless it starts the
    /// file.
    fn header(&mut self, name: &str, array: bool) {
        if !self.0.is_empty() {
            self.0.push('\n');
        }
        if array {
            let _ = writeln!(self.0, "[[{name}]]");
        } else {
            let _ = writeln!(self.0, "[{name}]");
        }
    }

    /// An array with one element per line; nothing when it is empty.
    fn lines(&mut self, key: &str, elements: &[String]) {
        if elements.is_empty() {
            return;
        }
        let mut value = String::from("[\n");
        for element in elements {
            let _ = writeln!(value, "  {element},");
        }
        value.push(']');
        self.key(key, &value);
    }
}

fn collection(out: &mut Out, file: &CollectionFile) {
    out.key("version", &file.version.to_string());
    out.string("id", file.id.as_str());
    out.string("name", &file.name);
    if let Some(description) = &file.description {
        out.text("description", description);
    }
    order(out, &file.order);
    decls(out, &file.variables);
    if file.auth != Auth::None {
        auth(out, &file.auth);
    }
    scripts(out, &file.scripts);
}

fn folder(out: &mut Out, file: &FolderFile) {
    if let Some(name) = &file.name {
        out.string("name", name);
    }
    if let Some(description) = &file.description {
        out.text("description", description);
    }
    order(out, &file.order);
    variables(out, &file.variables);
    if file.auth != Auth::Inherit {
        auth(out, &file.auth);
    }
    scripts(out, &file.scripts);
}

fn request(out: &mut Out, request: &Request) {
    out.string("name", &request.name);
    if let Some(description) = &request.description {
        out.text("description", description);
    }
    out.string("method", request.method.as_str());
    out.string("url", &request.url);
    out.lines("query", &params(&request.query));
    out.lines("headers", &params(&request.headers));
    variables(out, &request.variables);
    if request.auth != Auth::Inherit {
        auth(out, &request.auth);
    }
    if let Some(body) = &request.body {
        self::body(out, body);
    }
    scripts(out, &request.scripts);
    for assert in &request.asserts {
        self::assert(out, assert);
    }
}

fn environment(out: &mut Out, environment: &Environment) {
    out.string("name", &environment.name);
    decls(out, &environment.variables);
}

fn order(out: &mut Out, order: &[String]) {
    let names: Vec<String> = order.iter().map(|name| basic(name)).collect();
    out.lines("order", &names);
}

fn variables(out: &mut Out, variables: &Variables) {
    if variables.is_empty() {
        return;
    }
    out.header("variables", false);
    for (name, value) in variables.iter() {
        out.string(name, value);
    }
}

fn decls(out: &mut Out, variables: &VariableDecls) {
    if variables.is_empty() {
        return;
    }
    out.header("variables", false);
    for (name, variable) in variables.iter() {
        match variable {
            Variable::Value(value) => out.string(name, value),
            Variable::Secret(secret) => match &secret.env {
                Some(env) => out.key(name, &format!("{{ secret = true, env = {} }}", basic(env))),
                None => out.key(name, "{ secret = true }"),
            },
        }
    }
}

fn auth(out: &mut Out, auth: &Auth) {
    out.header("auth", false);
    match auth {
        Auth::Inherit => out.string("type", "inherit"),
        Auth::None => out.string("type", "none"),
        Auth::Bearer { token } => {
            out.string("type", "bearer");
            out.string("token", token.expose());
        }
        Auth::Basic { username, password } => {
            out.string("type", "basic");
            out.string("username", username);
            out.string("password", password.expose());
        }
        Auth::ApiKey {
            name,
            value,
            location,
        } => {
            out.string("type", "api_key");
            out.string("name", name);
            out.string("value", value.expose());
            out.string(
                "in",
                match location {
                    ApiKeyLocation::Header => "header",
                    ApiKeyLocation::Query => "query",
                },
            );
        }
    }
}

fn body(out: &mut Out, body: &Body) {
    out.header("body", false);
    match body {
        Body::Json { content } => {
            out.string("type", "json");
            out.key("content", &multiline(content));
        }
        Body::Xml { content } => {
            out.string("type", "xml");
            out.key("content", &multiline(content));
        }
        Body::Text {
            content,
            content_type,
        } => {
            out.string("type", "text");
            out.key("content", &multiline(content));
            if let Some(content_type) = content_type {
                out.string("content_type", content_type);
            }
        }
        Body::Form { fields } => {
            out.string("type", "form");
            out.lines("fields", &params(fields));
        }
        Body::Multipart { parts } => {
            out.string("type", "multipart");
            let parts: Vec<String> = parts.iter().map(part).collect();
            out.lines("parts", &parts);
        }
        Body::File { path, content_type } => {
            out.string("type", "file");
            out.string("path", path);
            if let Some(content_type) = content_type {
                out.string("content_type", content_type);
            }
        }
    }
}

fn scripts(out: &mut Out, scripts: &Scripts) {
    if scripts.is_empty() {
        return;
    }
    out.header("scripts", false);
    if let Some(script) = &scripts.pre_request {
        out.key("pre_request", &multiline(script));
    }
    if let Some(script) = &scripts.tests {
        out.key("tests", &multiline(script));
    }
}

fn params(params: &[Param]) -> Vec<String> {
    params
        .iter()
        .map(|param| {
            let disabled = if param.enabled {
                ""
            } else {
                ", enabled = false"
            };
            format!(
                "{{ name = {}, value = {}{disabled} }}",
                basic(&param.name),
                basic(&param.value)
            )
        })
        .collect()
}

fn part(part: &Part) -> String {
    let mut out = format!("{{ name = {}", basic(&part.name));
    match &part.content {
        PartContent::Text(value) => {
            let _ = write!(out, ", value = {}", basic(value));
        }
        PartContent::File(file) => {
            let _ = write!(out, ", file = {}", basic(file));
        }
    }
    if let Some(content_type) = &part.content_type {
        let _ = write!(out, ", content_type = {}", basic(content_type));
    }
    if !part.enabled {
        out.push_str(", enabled = false");
    }
    out.push_str(" }");
    out
}

fn assert(out: &mut Out, assert: &Assert) {
    out.header("asserts", true);
    match assert {
        Assert::Status(status) => {
            let value = match status {
                StatusMatch::Code(code) => code.to_string(),
                StatusMatch::OneOf(codes) => {
                    let codes: Vec<String> = codes.iter().map(u16::to_string).collect();
                    format!("[{}]", codes.join(", "))
                }
                StatusMatch::Class(class) => format!("\"{class}xx\""),
                StatusMatch::Range { min, max } => format!("\"{min}-{max}\""),
            };
            out.key("status", &value);
        }
        Assert::Header { name, check } => {
            out.string("header", name);
            match check {
                HeaderCheck::Exists(exists) => out.key("exists", &exists.to_string()),
                HeaderCheck::Equals(value) => out.string("equals", value),
                HeaderCheck::Contains(value) => out.string("contains", value),
            }
        }
        Assert::JsonPath { path, check } => {
            out.string("jsonpath", path);
            let (key, value) = match check {
                JsonCheck::Exists(exists) => ("exists", exists.to_string()),
                JsonCheck::Equals(value) => ("equals", assert_value(value)),
                JsonCheck::NotEquals(value) => ("not_equals", assert_value(value)),
                JsonCheck::Contains(value) => ("contains", assert_value(value)),
                JsonCheck::Gt(n) => ("gt", number(*n)),
                JsonCheck::Ge(n) => ("ge", number(*n)),
                JsonCheck::Lt(n) => ("lt", number(*n)),
                JsonCheck::Le(n) => ("le", number(*n)),
                JsonCheck::Type(kind) => ("type", basic(json_type(*kind))),
            };
            out.key(key, &value);
        }
        Assert::MaxDuration { ms } => out.key("max_duration_ms", &ms.to_string()),
    }
}

fn json_type(kind: JsonType) -> &'static str {
    match kind {
        JsonType::String => "string",
        JsonType::Number => "number",
        JsonType::Integer => "integer",
        JsonType::Boolean => "boolean",
        JsonType::Array => "array",
        JsonType::Object => "object",
        JsonType::Null => "null",
    }
}

fn assert_value(value: &AssertValue) -> String {
    match value {
        AssertValue::String(s) => basic(s),
        AssertValue::Number(n) => number(*n),
        AssertValue::Boolean(b) => b.to_string(),
        AssertValue::Array(values) => {
            let values: Vec<String> = values.iter().map(assert_value).collect();
            format!("[{}]", values.join(", "))
        }
        AssertValue::Table(table) if table.is_empty() => "{}".to_owned(),
        AssertValue::Table(table) => {
            let entries: Vec<String> = table
                .iter()
                .map(|(key, value)| format!("{} = {}", bare_or_quoted(key), assert_value(value)))
                .collect();
            format!("{{ {} }}", entries.join(", "))
        }
    }
}

/// A TOML integer or float; a float always reads back as a float.
fn number(n: Number) -> String {
    match n {
        Number::Integer(i) => i.to_string(),
        Number::Float(f) if f.is_nan() => "nan".to_owned(),
        Number::Float(f) if f.is_infinite() => if f > 0.0 { "inf" } else { "-inf" }.to_owned(),
        // `Debug` keeps a `.` or an exponent (`1.0`, `1e16`) and the
        // shortest digits that read back as the same value.
        Number::Float(f) => format!("{f:?}"),
    }
}

/// A key as written: bare when TOML allows it, else a basic string. A `.`
/// would make a bare key dotted, so `api.v2` is quoted.
fn bare_or_quoted(key: &str) -> String {
    let bare = !key.is_empty()
        && key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
    if bare { key.to_owned() } else { basic(key) }
}

/// A one-line basic string.
pub fn basic(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => {
                let _ = write!(out, "\\u{:04X}", u32::from(c));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// A multi-line string that reads back as exactly `s`: a literal string
/// (`'''`), which needs no escapes, when `s` can be one; else a basic
/// string (`"""`) with escapes. The newline after the opening quotes is
/// not part of the value.
fn multiline(s: &str) -> String {
    let literal = !s.contains("'''")
        && !s.ends_with('\'')
        && s.chars().all(|c| c == '\n' || c == '\t' || !c.is_control());
    if literal {
        return format!("'''\n{s}'''");
    }
    let mut out = String::from("\"\"\"\n");
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' | '\t' => out.push(c),
            '\r' => out.push_str("\\r"),
            c if c.is_control() => {
                let _ = write!(out, "\\u{:04X}", u32::from(c));
            }
            c => out.push(c),
        }
    }
    out.push_str("\"\"\"");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn value(raw: &str) -> String {
        let doc: toml::Table = toml::from_str(&format!("v = {raw}\n")).unwrap();
        doc["v"].as_str().unwrap().to_owned()
    }

    #[test]
    fn strings_read_back_as_written() {
        for s in [
            "",
            "plain",
            "quote \" and backslash \\",
            "tab\tnew\nline\r\n",
            "bell \u{7} del \u{7f} nel \u{85}",
            "ünïcödé 名前",
            "{{base_url}}/json",
        ] {
            assert_eq!(value(&basic(s)), s, "{s:?}");
            assert_eq!(value(&multiline(s)), s, "{s:?}");
        }
        for s in [
            "{\n  \"a\": 1\n}\n",
            "no final newline",
            "\nstarts with a newline",
            "has ''' three quotes",
            "ends with a quote'",
            "ends with quotes\"\"",
            "a \"\"\" run",
            "crlf\r\nbody\r\n",
            "line ending in a backslash \\\nnext",
        ] {
            assert_eq!(value(&multiline(s)), s, "{s:?}");
        }
        assert_eq!(multiline("{}\n"), "'''\n{}\n'''");
        assert!(multiline("it's '''").starts_with("\"\"\""));
    }

    #[test]
    fn numbers_keep_their_type() {
        assert_eq!(number(Number::Integer(-3)), "-3");
        assert_eq!(number(Number::Float(1.0)), "1.0");
        assert_eq!(number(Number::Float(999.99)), "999.99");
        assert_eq!(number(Number::Float(1e300)), "1e300");
        assert_eq!(number(Number::Float(f64::NEG_INFINITY)), "-inf");
        for raw in ["1.0", "999.99", "1e300", "0.30000000000000004", "-0.5"] {
            let doc: toml::Table = toml::from_str(&format!("v = {raw}\n")).unwrap();
            let f = doc["v"].as_float().unwrap();
            assert_eq!(number(Number::Float(f)), raw);
        }
    }

    #[test]
    fn keys_are_quoted_when_they_must_be() {
        assert_eq!(bare_or_quoted("base_url"), "base_url");
        assert_eq!(bare_or_quoted("x-y"), "x-y");
        assert_eq!(bare_or_quoted("api.v2"), "\"api.v2\"");
        assert_eq!(bare_or_quoted("a b"), "\"a b\"");
        assert_eq!(bare_or_quoted(""), "\"\"");
    }
}
