//! `{{name}}` templates
//! ([spec](../../../../docs/collection-format.md#variables-and-secrets)).
//!
//! A template is any string value that can hold variables. [`parse`] splits
//! it into text and variable references, with the byte range each piece
//! comes from, so the resolver and the GUI's highlighting (Phase 2) read
//! templates the same way.

use std::ops::Range;

use crate::model::is_valid_name;

/// One piece of a template.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Piece<'a> {
    /// Sent as written. An escaped `\{{` is the text `{{`.
    Text(&'a str),
    /// `{{name}}`: the name.
    Variable(&'a str),
}

/// Whether `byte` can be part of a variable name.
fn is_name_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b'-')
}

/// The pieces of `template` in order, each with the byte range of the
/// template it comes from. The rules:
///
/// - `{{name}}` with a valid name and nothing else between the braces is a
///   variable; anything else (`{{ name }}`, `{{}}`, `{{9}}`) is text.
/// - Exactly one backslash right before `{{` escapes it: the backslash is
///   dropped and `{{` is text, so `\{{name}}` is sent as `{{name}}`. Two or
///   more backslashes are text and the variable is still read, so a JSON
///   `\\` before a variable keeps working.
///
/// Runs in time linear in the template's length.
pub fn parse(template: &str) -> Vec<(Range<usize>, Piece<'_>)> {
    let bytes = template.as_bytes();
    let mut out = Vec::new();
    let mut text_start = 0;
    let flush = |out: &mut Vec<_>, range: Range<usize>| {
        if !range.is_empty() {
            out.push((range.clone(), Piece::Text(&template[range])));
        }
    };
    let mut i = 0;
    while i + 1 < bytes.len() {
        if bytes[i] != b'{' || bytes[i + 1] != b'{' {
            i += 1;
            continue;
        }
        // The byte before a backslash at `text_start` ends the previous
        // piece, which is never a backslash (it ends in `{` or `}`).
        let escaped = i > text_start && bytes[i - 1] == b'\\' && (i < 2 || bytes[i - 2] != b'\\');
        if escaped {
            flush(&mut out, text_start..i - 1);
            out.push((i - 1..i + 2, Piece::Text(&template[i..i + 2])));
            i += 2;
            text_start = i;
            continue;
        }
        let name_start = i + 2;
        let name_end = name_start
            + bytes[name_start..]
                .iter()
                .take_while(|&&b| is_name_byte(b))
                .count();
        let name = &template[name_start..name_end];
        if bytes[name_end..].starts_with(b"}}") && is_valid_name(name) {
            flush(&mut out, text_start..i);
            out.push((i..name_end + 2, Piece::Variable(name)));
            i = name_end + 2;
            text_start = i;
            continue;
        }
        i += 1;
    }
    flush(&mut out, text_start..bytes.len());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The template with every variable written `<name>`.
    fn shown(template: &str) -> String {
        parse(template)
            .into_iter()
            .map(|(_, piece)| match piece {
                Piece::Text(text) => text.to_owned(),
                Piece::Variable(name) => format!("<{name}>"),
            })
            .collect()
    }

    #[test]
    fn templates_split_into_text_and_variables() {
        let cases = [
            ("", ""),
            ("plain", "plain"),
            ("{{a}}", "<a>"),
            ("{{base_url}}/json/{{size}}", "<base_url>/json/<size>"),
            ("{{api.v2}}{{x-y}}{{_}}", "<api.v2><x-y><_>"),
            // Not a valid name: sent as written.
            ("{{ a }}", "{{ a }}"),
            ("{{}}", "{{}}"),
            ("{{9a}}", "{{9a}}"),
            ("{{a b}}", "{{a b}}"),
            ("{{ñ}}", "{{ñ}}"),
            ("{{a", "{{a"),
            ("{{a}", "{{a}"),
            ("{a}}", "{a}}"),
            ("{", "{"),
            ("}}", "}}"),
            // Extra braces stay around the variable.
            ("{{{a}}}", "{<a>}"),
            ("{{{{a}}}}", "{{<a>}}"),
            // Escapes.
            (r"\{{a}}", "{{a}}"),
            (r"x\{{a}} {{b}}", "x{{a}} <b>"),
            (r"\{{a}}\{{b}}", "{{a}}{{b}}"),
            (r"\{{", "{{"),
            (r"\\{{a}}", r"\\<a>"),
            (r"\\\{{a}}", r"\\\<a>"),
            (r"a\b{{c}}", r"a\b<c>"),
            (r"{{a}}\{{b}}", "<a>{{b}}"),
            (r"\", r"\"),
            ("ü{{a}}ü", "ü<a>ü"),
        ];
        for (template, expected) in cases {
            assert_eq!(shown(template), expected, "{template:?}");
        }
    }

    #[test]
    fn ranges_cover_the_template_in_order() {
        let template = r"x {{a}} \{{b}} {{ c }}";
        let pieces = parse(template);
        let mut at = 0;
        for (range, _) in &pieces {
            assert_eq!(range.start, at, "{pieces:?}");
            at = range.end;
        }
        assert_eq!(at, template.len());
        assert_eq!(pieces[1], (2..7, Piece::Variable("a")));
        assert_eq!(pieces[3], (8..11, Piece::Text("{{")));
    }

    #[test]
    fn long_templates_parse_in_linear_time() {
        // Quadratic scanning would take seconds on these.
        let n = 1 << 20;
        for template in [
            "{".repeat(n),
            format!("{{{{{}", "a".repeat(n)),
            "{{a".repeat(n / 3),
            r"\{{".repeat(n / 3),
        ] {
            let pieces = parse(&template);
            assert!(!pieces.is_empty());
        }
    }
}
