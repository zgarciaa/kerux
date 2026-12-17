//! The body editor: which kind of body a request has, the bodies of the
//! other kinds kept while the editor switches between them, "Format JSON",
//! the check behind the GUI's "not valid JSON" warning, and how a picked
//! file is written in the request.
//!
//! The edits of a body's content and rows are [`super::editor::Edit`]s.

use std::fmt;
use std::path::{Component, Path};

use crate::model::{Body, Request};
use crate::vars::{Piece, parse};

/// The kinds of body the editor offers, by the spec's `type`, and no body.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    None,
    Json,
    Xml,
    Text,
    /// `form`: URL-encoded fields.
    Form,
    Multipart,
    /// `file`: a file sent as the whole body.
    File,
}

impl Kind {
    /// In the selector's order.
    pub const ALL: [Kind; 7] = [
        Kind::None,
        Kind::Json,
        Kind::Xml,
        Kind::Text,
        Kind::Form,
        Kind::Multipart,
        Kind::File,
    ];

    /// The kind of `body`.
    pub fn of(body: Option<&Body>) -> Kind {
        match body {
            None => Kind::None,
            Some(Body::Json { .. }) => Kind::Json,
            Some(Body::Xml { .. }) => Kind::Xml,
            Some(Body::Text { .. }) => Kind::Text,
            Some(Body::Form { .. }) => Kind::Form,
            Some(Body::Multipart { .. }) => Kind::Multipart,
            Some(Body::File { .. }) => Kind::File,
        }
    }

    /// What the selector shows.
    pub fn label(self) -> &'static str {
        match self {
            Kind::None => "No body",
            Kind::Json => "JSON",
            Kind::Xml => "XML",
            Kind::Text => "Text",
            Kind::Form => "Form URL-encoded",
            Kind::Multipart => "Multipart form",
            Kind::File => "File",
        }
    }

    /// Whether the body is text edited in the code editor: JSON, XML or
    /// text.
    pub fn is_text(self) -> bool {
        matches!(self, Kind::Json | Kind::Xml | Kind::Text)
    }

    /// An empty body of this kind.
    pub fn empty(self) -> Option<Body> {
        let content = String::new();
        Some(match self {
            Kind::None => return None,
            Kind::Json => Body::Json { content },
            Kind::Xml => Body::Xml { content },
            Kind::Text => Body::Text {
                content,
                content_type: None,
            },
            Kind::Form => Body::Form { fields: Vec::new() },
            Kind::Multipart => Body::Multipart { parts: Vec::new() },
            Kind::File => Body::File {
                path: String::new(),
                content_type: None,
            },
        })
    }
}

impl fmt::Display for Kind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label())
    }
}

/// The text of a JSON, XML or text body.
pub fn content(body: Option<&Body>) -> Option<&str> {
    match body? {
        Body::Json { content } | Body::Xml { content } | Body::Text { content, .. } => {
            Some(content)
        }
        _ => None,
    }
}

/// The bodies of the kinds that are not selected, kept while the editor
/// switches between kinds: switching back finds what was there. Only the
/// selected body is saved.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Kept {
    /// At most one per kind.
    bodies: Vec<Body>,
}

impl Kept {
    /// The kept body of `kind`, if any.
    pub fn get(&self, kind: Kind) -> Option<&Body> {
        self.bodies.iter().find(|body| Kind::of(Some(body)) == kind)
    }

    fn take(&mut self, kind: Kind) -> Option<Body> {
        let index = self
            .bodies
            .iter()
            .position(|body| Kind::of(Some(body)) == kind)?;
        Some(self.bodies.remove(index))
    }

    fn put(&mut self, body: Body) {
        let kind = Kind::of(Some(&body));
        self.bodies.retain(|kept| Kind::of(Some(kept)) != kind);
        self.bodies.push(body);
    }
}

/// Gives `request` a body of `kind`: the one kept for that kind, or an empty
/// one, and keeps the body it had. A text kind with nothing kept starts with
/// the text of the body it replaces (JSON written as text stays the same
/// text). Returns whether the kind changed.
pub fn switch(request: &mut Request, kept: &mut Kept, kind: Kind) -> bool {
    if Kind::of(request.body.as_ref()) == kind {
        return false;
    }
    let old = request.body.take();
    let text = content(old.as_ref()).map(str::to_owned);
    if let Some(old) = old {
        kept.put(old);
    }
    request.body = kept.take(kind).or_else(|| {
        let mut body = kind.empty();
        if let (
            Some(text),
            Some(Body::Json { content } | Body::Xml { content } | Body::Text { content, .. }),
        ) = (text, body.as_mut())
        {
            *content = text;
        }
        body
    });
    true
}

/// Where a JSON body stops being JSON, for the warning and for "Format
/// JSON", which leaves such a body as it is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JsonProblem {
    /// 1-based.
    pub line: usize,
    /// 1-based, in bytes.
    pub column: usize,
    pub message: String,
}

impl fmt::Display for JsonProblem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "Not valid JSON: {} (line {}, column {})",
            self.message, self.line, self.column
        )
    }
}

/// Checks that `text` is JSON once its variables are resolved: a
/// `{{name}}` outside a string stands for a value (`"id": {{id}}`), one
/// inside a string is part of it. An empty body is no problem.
pub fn check_json(text: &str) -> Result<(), JsonProblem> {
    if text.trim().is_empty() {
        return Ok(());
    }
    let atoms = atoms(text);
    let masked;
    let checked = if atoms.is_empty() {
        text
    } else {
        // Each variable becomes `0` and spaces: same length, so the line and
        // column of an error are those of the text as written.
        let mut bytes = text.as_bytes().to_vec();
        for range in &atoms {
            bytes[range.start] = b'0';
            bytes[range.start + 1..range.end].fill(b' ');
        }
        masked = String::from_utf8(bytes).expect("ASCII replaced ASCII");
        &masked
    };
    serde_json::from_str::<serde::de::IgnoredAny>(checked)
        .map(|_| ())
        .map_err(|err| {
            let message = err.to_string();
            // serde_json appends " at line L column C"; the fields hold them.
            let message = match message.rfind(" at line ") {
                Some(at) => message[..at].to_owned(),
                None => message,
            };
            JsonProblem {
                line: err.line(),
                column: err.column(),
                message,
            }
        })
}

/// Spaces per level of [`format_json`].
pub const FORMAT_INDENT: usize = 2;

/// `text` laid out with one member or element per line, two spaces per
/// level, a space after `:` and empty `{}` / `[]` on one line, as
/// `JSON.stringify(v, null, 2)` does. Unlike a parse and print, it keeps
/// every token as written: numbers, string escapes, key order, duplicate
/// keys and `{{variables}}`. A trailing newline stays; other whitespace
/// outside strings is replaced. A body that is not JSON is an error and is
/// left alone.
pub fn format_json(text: &str) -> Result<String, JsonProblem> {
    check_json(text)?;
    if text.trim().is_empty() {
        return Ok(text.to_owned());
    }
    let atoms = atoms(text);
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len() + text.len() / 4);
    let mut depth = 0usize;
    let mut atom = atoms.iter().peekable();
    let newline = |out: &mut String, depth: usize| {
        out.push('\n');
        out.extend(std::iter::repeat_n(' ', depth * FORMAT_INDENT));
    };
    let mut i = 0;
    while i < bytes.len() {
        if let Some(range) = atom.next_if(|range| range.start == i) {
            out.push_str(&text[range.clone()]);
            i = range.end;
            continue;
        }
        match bytes[i] {
            b'"' => {
                let end = string_end(bytes, i);
                out.push_str(&text[i..end]);
                i = end;
                continue;
            }
            b'{' | b'[' => {
                let close = if bytes[i] == b'{' { b'}' } else { b']' };
                let next = skip_space(bytes, i + 1);
                if bytes.get(next) == Some(&close) {
                    out.push(bytes[i] as char);
                    out.push(close as char);
                    i = next + 1;
                    continue;
                }
                out.push(bytes[i] as char);
                depth += 1;
                newline(&mut out, depth);
            }
            b'}' | b']' => {
                depth = depth.saturating_sub(1);
                newline(&mut out, depth);
                out.push(bytes[i] as char);
            }
            b',' => {
                out.push(',');
                newline(&mut out, depth);
            }
            b':' => out.push_str(": "),
            b' ' | b'\t' | b'\n' | b'\r' => {}
            _ => {
                // A number or a literal: up to the next delimiter.
                let start = i;
                while i < bytes.len()
                    && !matches!(
                        bytes[i],
                        b',' | b':'
                            | b'{'
                            | b'}'
                            | b'['
                            | b']'
                            | b'"'
                            | b' '
                            | b'\t'
                            | b'\n'
                            | b'\r'
                    )
                    && atom.peek().is_none_or(|range| range.start != i)
                {
                    i += 1;
                }
                out.push_str(&text[start..i]);
                continue;
            }
        }
        i += 1;
    }
    if text.ends_with('\n') {
        out.push('\n');
    }
    Ok(out)
}

/// The byte ranges of the `{{variables}}` of `text` that are outside JSON
/// strings, in order.
fn atoms(text: &str) -> Vec<std::ops::Range<usize>> {
    let variables: Vec<_> = parse(text)
        .into_iter()
        .filter_map(|(range, piece)| matches!(piece, Piece::Variable(_)).then_some(range))
        .collect();
    if variables.is_empty() {
        return variables;
    }
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut next = variables.into_iter().peekable();
    let mut i = 0;
    while i < bytes.len() {
        // Variables inside the string just skipped are part of it.
        while next.next_if(|range| range.start < i).is_some() {}
        if let Some(range) = next.next_if(|range| range.start == i) {
            i = range.end;
            out.push(range);
            continue;
        }
        if bytes[i] == b'"' {
            i = string_end(bytes, i);
        } else {
            i += 1;
        }
    }
    out
}

/// The end of the string that starts with the quote at `start`: just past
/// its closing quote, or the end of the text.
fn string_end(bytes: &[u8], start: usize) -> usize {
    let mut i = start + 1;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => i += 2,
            b'"' => return i + 1,
            _ => i += 1,
        }
    }
    bytes.len()
}

fn skip_space(bytes: &[u8], mut i: usize) -> usize {
    while i < bytes.len() && matches!(bytes[i], b' ' | b'\t' | b'\n' | b'\r') {
        i += 1;
    }
    i
}

/// How a picked file is written in the request (a `file` body or a file
/// part): relative to the collection folder `root` when it is inside it,
/// else its whole path, which works on this machine only (the collection
/// reports it when it loads). `/` separates the parts either way.
///
/// Compares the paths as written, without reading the disk; on Windows
/// without regard to case, as its file systems do.
pub fn stored_path(root: Option<&Path>, picked: &Path) -> String {
    let slashes = |path: &Path| path.to_string_lossy().replace('\\', "/");
    let Some(root) = root else {
        return slashes(picked);
    };
    let mut rest = picked.components();
    for part in root.components() {
        if matches!(part, Component::CurDir) {
            continue;
        }
        match rest.next() {
            Some(other) if same(part, other) => {}
            _ => return slashes(picked),
        }
    }
    let relative: Vec<_> = rest
        .map(|part| part.as_os_str().to_string_lossy().into_owned())
        .collect();
    if relative.is_empty() {
        return slashes(picked);
    }
    relative.join("/")
}

fn same(a: Component<'_>, b: Component<'_>) -> bool {
    if cfg!(windows) {
        a.as_os_str().to_string_lossy().to_lowercase()
            == b.as_os_str().to_string_lossy().to_lowercase()
    } else {
        a == b
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Param, Part, PartContent};

    fn json(content: &str) -> Option<Body> {
        Some(Body::Json {
            content: content.into(),
        })
    }

    #[test]
    fn switching_keeps_each_kind_until_it_comes_back() {
        let mut request = Request::new("R");
        let mut kept = Kept::default();
        assert!(switch(&mut request, &mut kept, Kind::Json));
        assert_eq!(request.body, json(""));
        request.body = json("{\"a\": 1}");

        // Text kinds start with the text they replace.
        assert!(switch(&mut request, &mut kept, Kind::Text));
        assert_eq!(
            request.body,
            Some(Body::Text {
                content: "{\"a\": 1}".into(),
                content_type: None
            })
        );
        request.body = Some(Body::Text {
            content: "plain".into(),
            content_type: Some("text/csv".into()),
        });
        assert!(switch(&mut request, &mut kept, Kind::Form));
        request.body = Some(Body::Form {
            fields: vec![Param::new("a", "1")],
        });
        assert!(switch(&mut request, &mut kept, Kind::None));
        assert_eq!(request.body, None);

        // Each kind finds what it had.
        assert!(switch(&mut request, &mut kept, Kind::Json));
        assert_eq!(request.body, json("{\"a\": 1}"));
        assert!(switch(&mut request, &mut kept, Kind::Text));
        assert_eq!(
            request.body,
            Some(Body::Text {
                content: "plain".into(),
                content_type: Some("text/csv".into())
            })
        );
        assert!(switch(&mut request, &mut kept, Kind::Form));
        assert_eq!(
            request.body,
            Some(Body::Form {
                fields: vec![Param::new("a", "1")]
            })
        );
        assert!(!switch(&mut request, &mut kept, Kind::Form));
        // A kind not used yet starts empty, not with the form's fields.
        assert!(switch(&mut request, &mut kept, Kind::Multipart));
        assert_eq!(request.body, Some(Body::Multipart { parts: vec![] }));
        assert_eq!(kept.get(Kind::None), None);
        assert_eq!(
            kept.get(Kind::Json).and_then(|body| content(Some(body))),
            Some("{\"a\": 1}")
        );
    }

    #[test]
    fn json_with_variables_is_checked_as_its_values() {
        assert_eq!(check_json(""), Ok(()));
        assert_eq!(check_json("  \n"), Ok(()));
        assert_eq!(check_json(r#"{"id": {{id}}, "n": "{{name}}"}"#), Ok(()));
        assert_eq!(check_json("[{{a}},{{b}}]"), Ok(()));
        let problem = check_json("{\n  \"a\": 1,\n  \"b\" 2\n}").unwrap_err();
        assert_eq!((problem.line, problem.column), (3, 7));
        assert_eq!(problem.message, "expected `:`");
        assert_eq!(
            problem.to_string(),
            "Not valid JSON: expected `:` (line 3, column 7)"
        );
        // A variable with spaces is not a variable.
        assert!(check_json("{\"a\": {{ a }}}").is_err());
        // An escaped one is text, and not JSON outside a string.
        assert!(check_json("{\"a\": \\{{a}}}").is_err());
    }

    #[test]
    fn format_keeps_every_token_as_written() {
        let text = "{\"b\":1.50,\"a\" : [ 1e3,true , null,{}, [ ] ],\"s\":\"x, {y}: \\\"[\\u00e9\",\"v\":{{v}},\"w\":\"{{w}}\" ,\"b\":-0}\n";
        let expected = r#"{
  "b": 1.50,
  "a": [
    1e3,
    true,
    null,
    {},
    []
  ],
  "s": "x, {y}: \"[\u00e9",
  "v": {{v}},
  "w": "{{w}}",
  "b": -0
}
"#;
        assert_eq!(format_json(text).unwrap(), expected);
        // Formatting what is formatted changes nothing.
        assert_eq!(format_json(expected).unwrap(), expected);
        // No trailing newline is added; top-level scalars and empties stay.
        assert_eq!(format_json("[1,2]").unwrap(), "[\n  1,\n  2\n]");
        assert_eq!(format_json(" 42 ").unwrap(), "42");
        assert_eq!(format_json("{{body}}").unwrap(), "{{body}}");
        assert_eq!(format_json("{ }").unwrap(), "{}");
        assert_eq!(format_json("").unwrap(), "");
        assert_eq!(
            format_json("\r\n[1,\r\n2]\r\n").unwrap(),
            "[\n  1,\n  2\n]\n"
        );
    }

    #[test]
    fn format_leaves_what_is_not_json() {
        let problem = format_json("{\"a\": }").unwrap_err();
        assert_eq!((problem.line, problem.column), (1, 7));
        assert!(format_json("[1,]").is_err());
        assert!(format_json("{'a': 1}").is_err());
    }

    #[test]
    fn picked_files_are_relative_to_the_collection() {
        let root = if cfg!(windows) {
            Path::new(r"C:\work\api")
        } else {
            Path::new("/work/api")
        };
        let inside = root.join("files").join("report.csv");
        assert_eq!(stored_path(Some(root), &inside), "files/report.csv");
        let outside = root.parent().unwrap().join("other.bin");
        let whole = outside.to_string_lossy().replace('\\', "/");
        assert_eq!(stored_path(Some(root), &outside), whole);
        // A sibling whose name starts like the root is outside it.
        let sibling = root.parent().unwrap().join("api2").join("a.bin");
        assert_ne!(stored_path(Some(root), &sibling), "a.bin");
        assert_eq!(
            stored_path(None, &inside),
            inside.to_string_lossy().replace('\\', "/")
        );
        // The root itself is not a file of it.
        assert_eq!(
            stored_path(Some(root), root),
            root.to_string_lossy().replace('\\', "/")
        );
        if cfg!(windows) {
            assert_eq!(
                stored_path(Some(root), Path::new(r"c:\WORK\api\b.bin")),
                "b.bin"
            );
        }
    }

    #[test]
    fn kinds_round_trip() {
        for kind in Kind::ALL {
            assert_eq!(Kind::of(kind.empty().as_ref()), kind);
        }
        let part = Part {
            name: "f".into(),
            content: PartContent::File("a.bin".into()),
            content_type: None,
            enabled: true,
        };
        let body = Body::Multipart { parts: vec![part] };
        assert_eq!(Kind::of(Some(&body)), Kind::Multipart);
        assert_eq!(content(Some(&body)), None);
        assert!(Kind::Xml.is_text() && !Kind::File.is_text());
    }
}
