//! `-F name=content`: one part of a multipart body, with curl's own syntax
//! for files, types and quotes.

use kerux_core::model::{Part, PartContent};

/// The part `spec` says, or `None` when Kerux has no part like it. Each
/// difference from what curl sends is a warning.
pub(super) fn part(spec: &str, warnings: &mut Vec<String>) -> Option<Part> {
    let Some((name, content)) = spec.split_once('=') else {
        warnings.push("a `--form` without `=` is left out".to_owned());
        return None;
    };
    let mut warn = |text: &str| warnings.push(format!("`--form {name}`: {text}"));
    let is_file = match content.chars().next() {
        Some('@') => true,
        Some('<') => {
            warn("left out, a text part cannot be read from a file");
            return None;
        }
        Some('(') => {
            warn("nested multipart bodies are not supported, its parts go in the body itself");
            return None;
        }
        Some(')') if name.is_empty() => return None,
        _ => false,
    };
    let (value, quoted, mut rest) = word(if is_file { &content[1..] } else { content });
    if is_file && !quoted && value.contains(',') {
        warn("left out, several files in one part are not supported");
        return None;
    }

    let mut content_type: Option<String> = None;
    while let Some(params) = rest.strip_prefix(';') {
        let params = params.trim_start();
        if let Some(text) = params.strip_prefix("type=") {
            let (value, after) = text.split_at(type_end(text));
            content_type = Some(value.trim().to_owned());
            rest = after;
        } else if let Some(text) = params.strip_prefix("filename=") {
            let (file_name, _, after) = word(text);
            if !is_file || value.rsplit(['/', '\\']).next() != Some(&*file_name) {
                warn("`filename` is left out, a file is sent with its own name");
            }
            rest = after;
        } else {
            rest = word(params).2;
            if !params.is_empty() {
                warn("text after `;` is left out (quote the value if it is part of it)");
            }
        }
    }
    if is_file {
        content_type = content_type
            .or_else(|| guessed_type(&value).map(str::to_owned))
            // What Kerux sends for a file without a type.
            .filter(|content_type| content_type != super::BINARY);
    }
    Some(Part {
        name: name.to_owned(),
        content: if is_file {
            PartContent::File(value)
        } else {
            PartContent::Text(value)
        },
        content_type,
        enabled: true,
    })
}

/// A part that is all text (`--form-string`).
pub(super) fn text_part(spec: &str, warnings: &mut Vec<String>) -> Option<Part> {
    let Some((name, value)) = spec.split_once('=') else {
        warnings.push("a `--form-string` without `=` is left out".to_owned());
        return None;
    };
    Some(Part {
        name: name.to_owned(),
        content: PartContent::Text(value.to_owned()),
        content_type: None,
        enabled: true,
    })
}

/// The value at the start of `text`, up to a `;`: in quotes (with `\"` and
/// `\\`), or without the blanks around it. Then whether it was quoted, and
/// what is left from the `;` on.
fn word(text: &str) -> (String, bool, &str) {
    let text = text.trim_start_matches([' ', '\t']);
    if let Some(quoted) = text.strip_prefix('"') {
        let mut value = String::new();
        let mut chars = quoted.chars();
        while let Some(c) = chars.next() {
            match c {
                '"' => {
                    let rest = chars.as_str();
                    return (value, true, &rest[rest.find(';').unwrap_or(rest.len())..]);
                }
                '\\' if chars.as_str().starts_with(['"', '\\']) => value.extend(chars.next()),
                c => value.push(c),
            }
        }
        // Never closed: the quote is text.
    }
    let (value, rest) = text.split_at(text.find(';').unwrap_or(text.len()));
    (value.trim_end().to_owned(), false, rest)
}

/// Where a `type=` ends: its own parameters (`; charset=utf-8`) are part of
/// it, the part's are not.
fn type_end(text: &str) -> usize {
    text.match_indices(';')
        .map(|(at, _)| at)
        .find(|at| {
            let param = text[at + 1..].trim_start();
            ["type=", "filename=", "headers=", "encoder="]
                .iter()
                .any(|name| param.starts_with(name))
        })
        .unwrap_or(text.len())
}

/// The type curl gives a file without one, by its extension; `None` for
/// `application/octet-stream`.
fn guessed_type(path: &str) -> Option<&'static str> {
    let (_, extension) = path.rsplit_once('.')?;
    Some(match extension.to_ascii_lowercase().as_str() {
        "gif" => "image/gif",
        "jpg" | "jpeg" => "image/jpeg",
        "png" => "image/png",
        "svg" => "image/svg+xml",
        "txt" => "text/plain",
        "htm" | "html" => "text/html",
        "pdf" => "application/pdf",
        "xml" => "application/xml",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(value: &str) -> PartContent {
        PartContent::Text(value.to_owned())
    }

    fn file(path: &str) -> PartContent {
        PartContent::File(path.to_owned())
    }

    #[test]
    fn parts_follow_curls_syntax() {
        let json = r#"a={"b":1};type=application/json"#;
        let charset = "a=x;type=text/plain; charset=utf-8;filename=f";
        let cases = [
            ("a=1", text("1"), None, 0),
            ("a= x y ", text("x y"), None, 0),
            ("a=x;y", text("x"), None, 1),
            (r#"a="x;y\"\\z""#, text(r#"x;y"\z"#), None, 0),
            (r#"a="x"#, text(r#""x"#), None, 0),
            (json, text(r#"{"b":1}"#), Some("application/json"), 0),
            (charset, text("x"), Some("text/plain; charset=utf-8"), 1),
            (
                "a=@d/r.csv;type=text/csv",
                file("d/r.csv"),
                Some("text/csv"),
                0,
            ),
            ("a=@d/r.csv;filename=r.csv", file("d/r.csv"), None, 0),
            ("a=@r.csv;filename=other.csv", file("r.csv"), None, 1),
            ("a=@p.PNG", file("p.PNG"), Some("image/png"), 0),
            (
                "a=@p.png;type=application/octet-stream",
                file("p.png"),
                None,
                0,
            ),
            (r#"a=@"x,y;z""#, file("x,y;z"), None, 0),
        ];
        for (spec, content, content_type, warned) in cases {
            let mut warnings = Vec::new();
            let got = part(spec, &mut warnings).unwrap();
            assert_eq!(got.content, content, "{spec}");
            assert_eq!(got.content_type.as_deref(), content_type, "{spec}");
            assert_eq!(warnings.len(), warned, "{spec}: {warnings:?}");
        }
        for spec in ["a", "a=<f", "a=(;type=multipart/mixed", "a=@x,y"] {
            let mut warnings = Vec::new();
            assert_eq!(part(spec, &mut warnings), None, "{spec}");
            assert_eq!(warnings.len(), 1, "{spec}");
        }
    }
}
