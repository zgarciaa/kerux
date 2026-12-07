//! Text of an imported request as a Kerux template
//! ([`kerux_core::vars::parse`]): literal text that looks like a variable is
//! escaped (`\{{name}}`), and percent-encoding leaves variables alone.

use kerux_core::model::Param;
use kerux_core::prepare::encode_component;
use kerux_core::vars::{Piece, parse};

/// A template put together from literal text and variables.
#[derive(Default)]
pub(crate) struct Template {
    /// Text, joined, and each variable as `Err(name)`.
    pieces: Vec<Result<String, String>>,
}

impl Template {
    /// Adds text that is sent as it is.
    pub(crate) fn text(&mut self, text: &str) {
        match self.pieces.last_mut() {
            _ if text.is_empty() => {}
            Some(Ok(last)) => last.push_str(text),
            _ => self.pieces.push(Ok(text.to_owned())),
        }
    }

    pub(crate) fn variable(&mut self, name: &str) {
        self.pieces.push(Err(name.to_owned()));
    }

    /// `None` when no template says it: a literal backslash right before
    /// `{{` has no escape.
    pub(crate) fn finish(self) -> Option<String> {
        let mut out = String::new();
        for piece in &self.pieces {
            match piece {
                Ok(text) => {
                    for (range, piece) in parse(text) {
                        if let Piece::Variable(_) = piece {
                            out.push('\\');
                        }
                        out.push_str(&text[range]);
                    }
                }
                Err(name) => out.extend(["{{", name, "}}"]),
            }
        }
        let mut read = Template::default();
        for (_, piece) in parse(&out) {
            match piece {
                Piece::Text(text) => read.text(text),
                Piece::Variable(name) => read.variable(name),
            }
        }
        (read.pieces == self.pieces).then_some(out)
    }
}

/// `text`, sent as it is, as a template.
pub(crate) fn literal(text: &str) -> Option<String> {
    let mut out = Template::default();
    out.text(text);
    out.finish()
}

/// `template` with its text percent-encoded and its variables as they are.
pub(crate) fn encode(template: &str) -> String {
    let mut out = String::new();
    for (range, piece) in parse(template) {
        match piece {
            Piece::Text(text) => encode_component(text, &mut out),
            Piece::Variable(_) => out.push_str(&template[range]),
        }
    }
    out
}

/// The template that [`encode`] would turn into `encoded`, with `+` as a
/// space if `plus`. `None` when it is not percent-encoded UTF-8.
pub(crate) fn decode(encoded: &str, plus: bool) -> Option<String> {
    let mut out = Template::default();
    for (_, piece) in parse(encoded) {
        match piece {
            Piece::Text(text) => out.text(&percent_decode(text, plus)?),
            Piece::Variable(name) => out.variable(name),
        }
    }
    out.finish()
}

fn percent_decode(text: &str, plus: bool) -> Option<String> {
    let mut out = Vec::with_capacity(text.len());
    let mut bytes = text.bytes();
    while let Some(byte) = bytes.next() {
        out.push(match byte {
            b'%' => {
                let mut digit = || char::from(bytes.next()?).to_digit(16);
                let (high, low) = (digit()?, digit()?);
                u8::try_from(high * 16 + low).ok()?
            }
            b'+' if plus => b' ',
            byte => byte,
        });
    }
    String::from_utf8(out).ok()
}

/// The params of a URL's query string. `None` when params would not say the
/// same: it is then kept in the URL, where it is sent as written.
pub(crate) fn query_params(query: &str) -> Option<Vec<Param>> {
    query
        .split('&')
        .map(|pair| match pair.split_once('=') {
            Some((name, value)) => Some(Param::new(decode(name, true)?, decode(value, true)?)),
            // `?{{params}}` may hold several.
            None if pair.is_empty() || has_variables(pair) => None,
            None => Some(Param::new(decode(pair, true)?, "")),
        })
        .collect()
}

/// Takes `user:password@` out of a URL, decoded. `None`, with the URL as it
/// was, when it has none or it does not decode.
pub(crate) fn take_userinfo(url: &mut String) -> Option<(String, String)> {
    let start = url.find("://")? + "://".len();
    let rest = &url[start..];
    let authority = &rest[..rest.find(['/', '?']).unwrap_or(rest.len())];
    let (userinfo, _) = authority.rsplit_once('@')?;
    let (name, password) = userinfo.split_once(':').unwrap_or((userinfo, ""));
    let decoded = (decode(name, false)?, decode(password, false)?);
    let end = start + userinfo.len() + 1;
    url.replace_range(start..end, "");
    Some(decoded)
}

/// The fields of a urlencoded body. `None` when it is something else sent
/// with that type, as `curl -d '{"a": 1}'` does.
pub(crate) fn form_fields(body: &str) -> Option<Vec<Param>> {
    if body.is_empty() {
        return Some(Vec::new());
    }
    let text_only = parse(body).into_iter().all(|(_, piece)| match piece {
        Piece::Text(text) => !text
            .contains(|c: char| c.is_control() || matches!(c, '"' | '<' | '>' | '\\' | '{' | '}')),
        Piece::Variable(_) => true,
    });
    if !text_only {
        return None;
    }
    body.split('&')
        .map(|pair| {
            let (name, value) = pair.split_once('=')?;
            Some(Param::new(decode(name, true)?, decode(value, true)?))
        })
        .collect()
}

pub(crate) fn has_variables(template: &str) -> bool {
    parse(template)
        .iter()
        .any(|(_, piece)| matches!(piece, Piece::Variable(_)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn literal_text_is_escaped() {
        assert_eq!(literal("a {{b}} {{ c }}").unwrap(), r"a \{{b}} {{ c }}");
        assert_eq!(literal(r"a\b {").unwrap(), r"a\b {");
        // No template sends a backslash and then `{{`.
        assert_eq!(literal(r"\{{b}}"), None);
        assert_eq!(literal(r"\{{"), None);
    }

    #[test]
    fn encoding_leaves_variables_alone() {
        for (template, encoded) in [
            ("a b{{c}}&", "a%20b{{c}}%26"),
            (r"\{{c}}", "%7B%7Bc%7D%7D"),
            ("é+", "%C3%A9%2B"),
        ] {
            assert_eq!(encode(template), encoded);
            assert_eq!(decode(encoded, true).unwrap(), template);
        }
        assert_eq!(decode("a+b", true).unwrap(), "a b");
        assert_eq!(decode("a+b", false).unwrap(), "a+b");
        for bad in ["%", "%4", "%zz", "%+1", "%FF", "%5C{{a}}"] {
            assert_eq!(decode(bad, true), None, "{bad}");
        }
    }

    #[test]
    fn only_forms_become_fields() {
        let fields = form_fields("a=1&b[]=x+y%26&c=&d={{v}}").unwrap();
        let want = [("a", "1"), ("b[]", "x y&"), ("c", ""), ("d", "{{v}}")];
        assert_eq!(fields, want.map(|(n, v)| Param::new(n, v)));
        for other in [
            r#"{"a":"b=c"}"#,
            "<a b=c>",
            "hello",
            "a=1&b",
            "a=1&&b=2",
            "a=100%",
            "a=1\nb=2",
        ] {
            assert_eq!(form_fields(other), None, "{other}");
        }
    }

    #[test]
    fn queries_that_params_cannot_say_stay_in_the_url() {
        let params = query_params("a=1&flag&q={\"x\":1}").unwrap();
        let want = [("a", "1"), ("flag", ""), ("q", "{\"x\":1}")];
        assert_eq!(params, want.map(|(n, v)| Param::new(n, v)));
        for raw in ["a=%E9", "a=1&&b=2", "{{params}}", "a=100%"] {
            assert_eq!(query_params(raw), None, "{raw}");
        }
    }
}
