//! The URL the request editor shows and its query params, kept in step both
//! ways ([Q35](../../../../docs/open-questions.md#q35)).
//!
//! A request keeps its query as `query` params, literal text that
//! [`prepare`](crate::prepare) encodes once when it sends them. The editor
//! shows one URL: `url`, then the enabled params. It reads like the URL a
//! browser or curl would take, and means the same: a space and a non-ASCII
//! letter are shown as they are, `%XX` is a byte, and `+` is a space. So that
//! a param says the same when it is read back, the characters that would
//! split it or change it are shown escaped: `%`, `&`, `#` and `+`, and `=` in
//! a name. `{{name}}` is never touched.
//!
//! Typing in the URL turns its query into params again ([`split_url`]); the
//! disabled params, which the URL does not show, keep their places.

use crate::model::Param;
use crate::vars::{Piece, parse};

/// The URL the editor shows: `url` with the enabled `query` params after it,
/// before a `#fragment`, escaped as the [module](self) says.
pub fn editor_url(url: &str, query: &[Param]) -> String {
    let (base, fragment) = url.split_at(url.find('#').unwrap_or(url.len()));
    let mut out = base.to_owned();
    let mut separator = match base.find('?') {
        None => Some('?'),
        Some(_) if base.ends_with(['?', '&']) => None,
        Some(_) => Some('&'),
    };
    for param in query.iter().filter(|param| param.enabled) {
        if let Some(separator) = separator {
            out.push(separator);
        }
        separator = Some('&');
        escape(&param.name, true, &mut out);
        // `?{{name}}` alone would stay in the URL when read back.
        if !param.value.is_empty() || is_one_variable(&param.name) {
            out.push('=');
            escape(&param.value, false, &mut out);
        }
    }
    out.push_str(fragment);
    out
}

/// What the editor's URL `text` says: the request's `url` and its `query`
/// params. The query's pairs are the enabled params, in order; the disabled
/// params of `before` keep their places among them (see [`merge`]). The
/// `url` keeps the fragment and loses the query.
///
/// A query with a pair that params cannot hold stays in `url`, where it is
/// sent as written: a `{{name}}` alone may hold several pairs. Only the
/// disabled params are left then.
pub fn split_url(text: &str, before: &[Param]) -> (String, Vec<Param>) {
    let (rest, fragment) = text.split_at(text.find('#').unwrap_or(text.len()));
    let Some((base, query)) = rest.split_once('?') else {
        return (text.to_owned(), merge(before, Vec::new()));
    };
    let pairs: Option<Vec<Param>> = query
        .split('&')
        .filter(|pair| !pair.is_empty())
        .map(|pair| match pair.split_once('=') {
            Some((name, value)) => Some(Param::new(unescape(name), unescape(value))),
            None if is_one_variable(pair) => None,
            None => Some(Param::new(unescape(pair), "")),
        })
        .collect();
    match pairs {
        Some(pairs) => (format!("{base}{fragment}"), merge(before, pairs)),
        None => (text.to_owned(), merge(before, Vec::new())),
    }
}

/// `before` with its enabled params replaced by `enabled`. The params at the
/// start and at the end that did not change stay where they are, and so does
/// every param the URL does not show: a disabled one, or a row whose name and
/// value are still empty. The ones in between take the places of those they
/// replace, in order. Params with no place to take go right after the last
/// replaced one, or, when none was replaced, right before the next enabled
/// param that stayed; if there is none, last but for the empty rows at the
/// end.
pub fn merge(before: &[Param], enabled: Vec<Param>) -> Vec<Param> {
    let old: Vec<&Param> = before.iter().filter(|param| is_shown(param)).collect();
    let prefix = old
        .iter()
        .zip(&enabled)
        .take_while(|(old, new)| **old == *new)
        .count();
    let room = old.len().min(enabled.len()) - prefix;
    let suffix = old
        .iter()
        .rev()
        .zip(enabled.iter().rev())
        .take(room)
        .take_while(|(old, new)| **old == *new)
        .count();
    let old_middle = prefix..old.len() - suffix;
    let mut new_middle = enabled[prefix..enabled.len() - suffix].iter().cloned();

    let mut out = Vec::with_capacity(before.len() - old.len() + enabled.len());
    let mut seen = 0;
    let mut inserted = old_middle.is_empty().then_some(false);
    for param in before {
        if !is_shown(param) {
            out.push(param.clone());
            continue;
        }
        let at = seen;
        seen += 1;
        if old_middle.contains(&at) {
            out.extend(new_middle.next());
            if at + 1 == old_middle.end {
                out.extend(new_middle.by_ref());
            }
        } else {
            if at == old_middle.end && inserted == Some(false) {
                out.extend(new_middle.by_ref());
                inserted = Some(true);
            }
            out.push(param.clone());
        }
    }
    let empty_end = out.iter().rev().take_while(|param| is_blank(param)).count();
    let at = out.len() - empty_end;
    out.splice(at..at, new_middle);
    out
}

/// Whether the editor's URL shows `param`.
fn is_shown(param: &Param) -> bool {
    param.enabled && !is_blank(param)
}

/// A row added and not filled yet.
pub(crate) fn is_blank(param: &Param) -> bool {
    param.name.is_empty() && param.value.is_empty()
}

/// Appends the template `text` as the URL shows it: the characters that would
/// split a pair or change its meaning escaped (`=` only in a `name`), and
/// control characters too. Variables and `\{{` are written as they are.
fn escape(text: &str, name: bool, out: &mut String) {
    for (range, piece) in parse(text) {
        let Piece::Text(literal) = piece else {
            out.push_str(&text[range]);
            continue;
        };
        if literal.len() != range.len() {
            // `\{{`: as written.
            out.push_str(&text[range]);
            continue;
        }
        for (at, c) in literal.char_indices() {
            match c {
                '%' if starts_with_hex_pair(&literal[at + 1..]) => out.push_str("%25"),
                '&' => out.push_str("%26"),
                '#' => out.push_str("%23"),
                '+' => out.push_str("%2B"),
                '=' if name => out.push_str("%3D"),
                c if c.is_control() => {
                    let mut buf = [0; 4];
                    for byte in c.encode_utf8(&mut buf).bytes() {
                        out.push_str(&format!("%{byte:02X}"));
                    }
                }
                c => out.push(c),
            }
        }
    }
}

/// The template a name or value of the URL stands for: `+` is a space and
/// `%XX` a byte. Text whose bytes are not UTF-8 is kept as typed, and so is
/// text that would read differently as a template once decoded (`%7B%7B`
/// would start a variable).
fn unescape(text: &str) -> String {
    let pieces = parse(text);
    let mut out = String::with_capacity(text.len());
    for (i, (range, piece)) in pieces.iter().enumerate() {
        let decoded = match piece {
            Piece::Text(literal) if literal.len() == range.len() => decode(literal),
            _ => None,
        };
        let raw = &text[range.clone()];
        match decoded {
            Some(decoded) if decoded != raw && reads_as_text(&decoded, pieces.get(i + 1)) => {
                out.push_str(&decoded);
            }
            _ => out.push_str(raw),
        }
    }
    out
}

/// Whether `decoded`, put where a text piece was and followed by `next`,
/// reads as that text alone: it starts no variable and escapes nothing.
fn reads_as_text(decoded: &str, next: Option<&(std::ops::Range<usize>, Piece<'_>)>) -> bool {
    let followed_by_braces = next.is_some();
    !decoded.contains("{{")
        && !(followed_by_braces && (decoded.ends_with('\\') || decoded.ends_with('{')))
}

/// `text` with `+` as a space and `%XX` as bytes; `None` when the bytes are
/// not UTF-8. A `%` without two hex digits after it stays a `%`.
fn decode(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' if starts_with_hex_pair(&text[i + 1..]) => {
                out.push(u8::from_str_radix(&text[i + 1..i + 3], 16).ok()?);
                i += 3;
                continue;
            }
            b'+' => out.push(b' '),
            byte => out.push(byte),
        }
        i += 1;
    }
    String::from_utf8(out).ok()
}

fn starts_with_hex_pair(text: &str) -> bool {
    let bytes = text.as_bytes();
    bytes.len() >= 2 && bytes[0].is_ascii_hexdigit() && bytes[1].is_ascii_hexdigit()
}

/// Whether `pair` is one `{{name}}` and nothing else.
fn is_one_variable(pair: &str) -> bool {
    matches!(parse(pair).as_slice(), [(_, Piece::Variable(_))])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn params(list: &[(&str, &str, bool)]) -> Vec<Param> {
        list.iter()
            .map(|(name, value, enabled)| Param {
                enabled: *enabled,
                ..Param::new(*name, *value)
            })
            .collect()
    }

    fn on(list: &[(&str, &str)]) -> Vec<Param> {
        list.iter().map(|(n, v)| Param::new(*n, *v)).collect()
    }

    #[test]
    fn the_url_shows_the_enabled_params() {
        let page = params(&[("page", "2", true), ("off", "x", false), ("flag", "", true)]);
        assert_eq!(editor_url("{{base}}/a", &page), "{{base}}/a?page=2&flag");
        assert_eq!(editor_url("/a?b=1#top", &page), "/a?b=1&page=2&flag#top");
        assert_eq!(editor_url("/a?", &on(&[("q", "a b")])), "/a?q=a b");
        assert_eq!(editor_url("/a", &[]), "/a");
    }

    #[test]
    fn what_would_change_a_param_is_shown_escaped() {
        for (name, value, shown) in [
            ("q", "a b", "q=a b"),
            ("q", "José 日本 😀", "q=José 日本 😀"),
            ("q", "a+b", "q=a%2Bb"),
            ("q", "a&b=c#d", "q=a%26b=c%23d"),
            ("a=b", "c", "a%3Db=c"),
            ("q", "100%", "q=100%"),
            ("q", "a%20b", "q=a%2520b"),
            ("q", "line\nbreak", "q=line%0Abreak"),
            ("q", "{{a}}&{{b}}", "q={{a}}%26{{b}}"),
            ("q", r"\{{a}}+", r"q=\{{a}}%2B"),
            ("{{name}}", "", "{{name}}="),
        ] {
            let query = on(&[(name, value)]);
            let url = editor_url("/a", &query);
            assert_eq!(url, format!("/a?{shown}"), "{name:?} = {value:?}");
            // And it reads back as the same param.
            assert_eq!(split_url(&url, &[]), ("/a".to_owned(), query));
        }
    }

    #[test]
    fn the_query_becomes_params() {
        let split = |text| split_url(text, &[]);
        assert_eq!(
            split("{{base}}/a?page=2&flag&q=a b#top"),
            (
                "{{base}}/a#top".to_owned(),
                on(&[("page", "2"), ("flag", ""), ("q", "a b")])
            )
        );
        // `+` is a space and `%XX` a byte, as a server reads them.
        assert_eq!(
            split("/a?q=a+b%2Bc&name=Jos%C3%A9&e=").1,
            on(&[("q", "a b+c"), ("name", "José"), ("e", "")])
        );
        // A value can hold `=`; empty pairs are nothing.
        assert_eq!(split("/a?a=b=c&&b=1&").1, on(&[("a", "b=c"), ("b", "1")]));
        // What does not decode is kept as typed.
        assert_eq!(
            split("/a?a=100%&b=%FF&c=%7B%7Bx%7D%7D&d=%5C{{x}}").1,
            on(&[
                ("a", "100%"),
                ("b", "%FF"),
                ("c", "%7B%7Bx%7D%7D"),
                ("d", "%5C{{x}}")
            ])
        );
        assert_eq!(split("/a?").0, "/a");
        assert_eq!(split("/a#f?x=1"), ("/a#f?x=1".to_owned(), Vec::new()));
        // A variable alone may be several pairs: the query stays in the URL.
        assert_eq!(
            split("/a?x=1&{{params}}#f"),
            ("/a?x=1&{{params}}#f".to_owned(), Vec::new())
        );
        assert_eq!(split("/a?{{p}}=1").1, on(&[("{{p}}", "1")]));
    }

    #[test]
    fn disabled_params_keep_their_places() {
        let before = params(&[("a", "1", true), ("x", "0", false), ("b", "2", true)]);
        let after = |text: &str| {
            split_url(text, &before)
                .1
                .iter()
                .map(|p| format!("{}={}{}", p.name, p.value, if p.enabled { "" } else { "!" }))
                .collect::<Vec<_>>()
                .join(" ")
        };
        // Typing in a value.
        assert_eq!(after("/p?a=12&b=2"), "a=12 x=0! b=2");
        assert_eq!(after("/p?a=1&b=23"), "a=1 x=0! b=23");
        // A param added at the end, in the middle, at the start.
        assert_eq!(after("/p?a=1&b=2&c=3"), "a=1 x=0! b=2 c=3");
        assert_eq!(after("/p?a=1&c=3&b=2"), "a=1 x=0! c=3 b=2");
        assert_eq!(after("/p?c=3&a=1&b=2"), "c=3 a=1 x=0! b=2");
        // Removed.
        assert_eq!(after("/p?b=2"), "x=0! b=2");
        assert_eq!(after("/p?a=1"), "a=1 x=0!");
        assert_eq!(after("/p"), "x=0!");
        // Replaced by more than there were.
        assert_eq!(after("/p?c=3&d=4&b=2"), "c=3 d=4 x=0! b=2");
        // Two equal params.
        let twice = params(&[("t", "x", true), ("t", "x", true)]);
        assert_eq!(merge(&twice, on(&[("t", "x")])), on(&[("t", "x")]));
        assert_eq!(merge(&[], on(&[("t", "x")])), on(&[("t", "x")]));
    }

    #[test]
    fn editing_round_trips() {
        let before = params(&[
            ("q", "a b+c", true),
            ("off", "1", false),
            ("ñ", "日本", true),
            ("flag", "", true),
            ("v", "{{id}}", true),
        ]);
        let url = editor_url("{{base}}/s#top", &before);
        assert_eq!(url, "{{base}}/s?q=a b%2Bc&ñ=日本&flag&v={{id}}#top");
        assert_eq!(
            split_url(&url, &before),
            ("{{base}}/s#top".to_owned(), before)
        );
    }
}
