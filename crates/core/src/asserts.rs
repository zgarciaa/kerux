//! Checking a request's asserts against its response
//! ([spec](../../../docs/collection-format.md#asserts)): [`check`] gives one
//! [`TestResult`] per assert, in file order. The CLI's reporters and the
//! GUI's tests tab show that list, and Phase 3's JS tests add to it.
//!
//! Results are safe to print: the request's secrets (and those of its
//! asserts) are `***` wherever the response repeats them, as in the
//! [history](crate::history), and so is the cookie of a `Set-Cookie` header.

use std::cmp::Ordering;
use std::fmt;
use std::io;
use std::time::Duration;

use serde_json::Value;
use serde_json_path::JsonPath;

use crate::http::{PreparedRequest, Response};
use crate::model::{Assert, AssertValue, HeaderCheck, JsonCheck, JsonType, Number, StatusMatch};
use crate::redact::Secrets;

/// The most characters of an actual value a [`Failure`] keeps.
pub const MAX_ACTUAL_CHARS: usize = 200;

/// The outcome of one test: an assert of the request file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TestResult {
    /// The assert in words: `jsonpath $[0].id equals 0`.
    pub name: String,
    /// `None` when it passed.
    pub failure: Option<Failure>,
}

impl TestResult {
    pub fn passed(&self) -> bool {
        self.failure.is_none()
    }
}

/// Why a test failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Failure {
    /// The response is not what the assert expects.
    Mismatch {
        expected: String,
        /// Values are written as JSON, cut after [`MAX_ACTUAL_CHARS`].
        actual: String,
    },
    /// It could not be checked: the body is not JSON, the path is not valid.
    Error(String),
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Failure::Mismatch { expected, actual } => {
                write!(f, "expected {expected}, got {actual}")
            }
            Failure::Error(why) => f.write_str(why),
        }
    }
}

/// Checks the asserts of `request` against its `response`. The body is
/// parsed once, and only if an assert has a path: not for the UI thread.
pub fn check(request: &PreparedRequest, response: &Response) -> Vec<TestResult> {
    if request.asserts.is_empty() {
        return Vec::new();
    }
    let checker = Checker {
        response,
        secrets: Secrets::of(request),
    };
    let mut body = None;
    request
        .asserts
        .iter()
        .map(|assert| match assert.assert() {
            Assert::Status(status) => checker.status(status),
            Assert::MaxDuration { ms } => checker.max_duration(*ms),
            Assert::Header { name, check } => checker.header(name, check),
            Assert::JsonPath { path, check } => {
                let body = body.get_or_insert_with(|| json_body(response));
                checker.json_path(path, check, body.as_ref())
            }
        })
        .collect()
}

struct Checker<'r> {
    response: &'r Response,
    secrets: Secrets,
}

/// A result whose `actual` is only built when it failed.
fn result(
    name: String,
    passed: bool,
    expected: String,
    actual: impl FnOnce() -> String,
) -> TestResult {
    TestResult {
        name,
        failure: (!passed).then(|| Failure::Mismatch {
            expected,
            actual: actual(),
        }),
    }
}

impl Checker<'_> {
    fn status(&self, status: &StatusMatch) -> TestResult {
        let expected = match status {
            StatusMatch::Code(code) => code.to_string(),
            StatusMatch::OneOf(codes) => {
                let codes: Vec<String> = codes.iter().map(u16::to_string).collect();
                format!("one of {}", codes.join(", "))
            }
            StatusMatch::Class(class) => format!("{class}xx"),
            StatusMatch::Range { min, max } => format!("{min}-{max}"),
        };
        let actual = self.response.status;
        result(
            format!("status is {expected}"),
            status.matches(actual),
            expected,
            || actual.to_string(),
        )
    }

    fn max_duration(&self, ms: u64) -> TestResult {
        let total = self.response.timings.total;
        result(
            format!("duration is at most {ms} ms"),
            total <= Duration::from_millis(ms),
            format!("at most {ms} ms"),
            || format!("{:.3} ms", total.as_secs_f64() * 1000.0),
        )
    }

    fn header(&self, name: &str, check: &HeaderCheck) -> TestResult {
        let values: Vec<&str> = self
            .response
            .headers
            .iter()
            .filter(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
            .collect();
        let (verb, passed, expected) = match check {
            HeaderCheck::Exists(true) => (
                "exists".to_owned(),
                !values.is_empty(),
                "the header".to_owned(),
            ),
            HeaderCheck::Exists(false) => (
                "does not exist".to_owned(),
                values.is_empty(),
                "no header".to_owned(),
            ),
            HeaderCheck::Equals(want) => {
                let shown = quoted(want);
                (
                    format!("equals {shown}"),
                    values.contains(&want.as_str()),
                    shown,
                )
            }
            HeaderCheck::Contains(want) => {
                let shown = quoted(want);
                (
                    format!("contains {shown}"),
                    values.iter().any(|value| value.contains(want)),
                    format!("a value that contains {shown}"),
                )
            }
        };
        result(
            self.secrets.hide(&format!("header {name} {verb}")),
            passed,
            self.secrets.hide(&expected),
            || {
                if values.is_empty() {
                    return "no header".to_owned();
                }
                let values: Vec<String> = values
                    .iter()
                    .map(|value| quoted(&self.secrets.hide_response_header(name, value)))
                    .collect();
                cut(&values.join(", "), false)
            },
        )
    }

    fn json_path(
        &self,
        path: &str,
        check: &JsonCheck,
        body: Result<&Value, &String>,
    ) -> TestResult {
        let (verb, expected) = describe(check);
        let name = self.secrets.hide(&format!("jsonpath {path} {verb}"));
        let error = |why: String| TestResult {
            name: name.clone(),
            failure: Some(Failure::Error(why)),
        };
        let parsed = match JsonPath::parse(path) {
            Ok(parsed) => parsed,
            Err(err) => return error(self.secrets.hide(&format!("invalid JSONPath: {err}"))),
        };
        let body = match body {
            Ok(body) => body,
            Err(why) => return error(why.clone()),
        };
        let nodes = parsed.query(body).all();
        let (passed, node) = match (check, nodes.as_slice()) {
            (JsonCheck::Exists(exists), nodes) => (nodes.is_empty() != *exists, None),
            (check, [node]) => (matches(check, node), Some(*node)),
            (_, _) => (false, None),
        };
        result(name, passed, self.secrets.hide(&expected), || {
            let needs_one = !matches!(check, JsonCheck::Exists(_));
            match (node, nodes.len()) {
                (Some(node), _) => self.shown(node),
                (None, 0) => "no node".to_owned(),
                (None, 1) => "1 node".to_owned(),
                (None, n) if needs_one => format!("{n} nodes (the path must select exactly one)"),
                (None, n) => format!("{n} nodes"),
            }
        })
    }

    /// `value` as JSON, secrets hidden, then cut: a secret is never cut in
    /// half. Only the start of a long value is written out.
    fn shown(&self, value: &Value) -> String {
        // A character is up to 4 bytes.
        let keep = MAX_ACTUAL_CHARS * 4 + 4;
        // A secret that starts in what is kept is whole. Needles are sorted,
        // the longest first.
        let longest = self.secrets.needles.first().map_or(0, Vec::len);
        let mut head = Head {
            bytes: Vec::new(),
            max: keep + longest,
        };
        let whole = serde_json::to_writer(&mut head, value).is_ok();
        let hidden = self.secrets.hide_bytes(&head.bytes, keep);
        let more = !whole || head.bytes.len() > keep;
        cut(&String::from_utf8_lossy(&hidden), more)
    }
}

/// Keeps the first `max` bytes written to it, then fails.
struct Head {
    bytes: Vec<u8>,
    max: usize,
}

impl io::Write for Head {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let room = self.max - self.bytes.len();
        if room == 0 && !bytes.is_empty() {
            return Err(io::ErrorKind::WriteZero.into());
        }
        let taken = bytes.len().min(room);
        self.bytes.extend_from_slice(&bytes[..taken]);
        Ok(taken)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// The first [`MAX_ACTUAL_CHARS`] of `text`, with `…` if that leaves
/// something out or there is `more` after `text`.
fn cut(text: &str, more: bool) -> String {
    match text.char_indices().nth(MAX_ACTUAL_CHARS) {
        Some((at, _)) => format!("{}…", &text[..at]),
        None if more => format!("{text}…"),
        None => text.to_owned(),
    }
}

/// The response's body as JSON, or why it is not. The reason holds nothing
/// of the body.
fn json_body(response: &Response) -> Result<Value, String> {
    if let Some(encoding) = &response.encoding {
        return Err(format!(
            "the body is not JSON: it is encoded as `{encoding}`, which Kerux does not decode"
        ));
    }
    if response.truncated {
        return Err(format!(
            "the body is too large to check: only its first {} bytes were read",
            response.body.len()
        ));
    }
    // Some servers send a byte order mark, which RFC 8259 lets a parser skip.
    let body = response
        .body
        .strip_prefix(b"\xEF\xBB\xBF")
        .unwrap_or(&response.body);
    if body.is_empty() {
        return Err("the body is not JSON: it is empty".to_owned());
    }
    serde_json::from_slice(body).map_err(|err| format!("the body is not JSON: {err}"))
}

/// `check` in words, for the test's name, and what it expects.
fn describe(check: &JsonCheck) -> (String, String) {
    let number = |sign: &str, n: &Number| {
        let text = format!("{sign} {}", number(*n));
        (format!("is {text}"), text)
    };
    match check {
        JsonCheck::Exists(true) => ("exists".into(), "at least one node".into()),
        JsonCheck::Exists(false) => ("does not exist".into(), "no node".into()),
        JsonCheck::Equals(want) => {
            let want = value(want);
            (format!("equals {want}"), want)
        }
        JsonCheck::NotEquals(want) => {
            let want = value(want);
            (
                format!("does not equal {want}"),
                format!("anything but {want}"),
            )
        }
        JsonCheck::Contains(want) => {
            let want = value(want);
            (
                format!("contains {want}"),
                format!("a string or array that contains {want}"),
            )
        }
        JsonCheck::Gt(n) => number(">", n),
        JsonCheck::Ge(n) => number(">=", n),
        JsonCheck::Lt(n) => number("<", n),
        JsonCheck::Le(n) => number("<=", n),
        JsonCheck::Type(kind) => {
            let kind = match kind {
                JsonType::String => "a string",
                JsonType::Number => "a number",
                JsonType::Integer => "an integer",
                JsonType::Boolean => "a boolean",
                JsonType::Array => "an array",
                JsonType::Object => "an object",
                JsonType::Null => "null",
            };
            (format!("is {kind}"), kind.into())
        }
    }
}

fn quoted(text: &str) -> String {
    Value::from(text).to_string()
}

fn number(n: Number) -> String {
    match n {
        Number::Integer(n) => n.to_string(),
        // `1.0`, not `1`.
        Number::Float(n) => format!("{n:?}"),
    }
}

/// `value` as JSON.
fn value(v: &AssertValue) -> String {
    match v {
        AssertValue::String(text) => quoted(text),
        AssertValue::Number(n) => number(*n),
        AssertValue::Boolean(b) => b.to_string(),
        AssertValue::Array(values) => {
            let values: Vec<String> = values.iter().map(value).collect();
            format!("[{}]", values.join(","))
        }
        AssertValue::Table(table) => {
            let pairs: Vec<String> = table
                .iter()
                .map(|(key, v)| format!("{}:{}", quoted(key), value(v)))
                .collect();
            format!("{{{}}}", pairs.join(","))
        }
    }
}

/// Whether the one node a path selects passes `check`.
fn matches(check: &JsonCheck, node: &Value) -> bool {
    let compare = |n: &Number| match node {
        Value::Number(actual) => compare(actual, *n),
        _ => None,
    };
    match check {
        JsonCheck::Exists(exists) => *exists,
        JsonCheck::Equals(want) => equals(node, want),
        JsonCheck::NotEquals(want) => !equals(node, want),
        JsonCheck::Contains(want) => match (node, want) {
            (Value::String(text), AssertValue::String(want)) => text.contains(want),
            (Value::Array(values), want) => values.iter().any(|value| equals(value, want)),
            _ => false,
        },
        JsonCheck::Gt(n) => compare(n).is_some_and(Ordering::is_gt),
        JsonCheck::Ge(n) => compare(n).is_some_and(Ordering::is_ge),
        JsonCheck::Lt(n) => compare(n).is_some_and(Ordering::is_lt),
        JsonCheck::Le(n) => compare(n).is_some_and(Ordering::is_le),
        JsonCheck::Type(kind) => match kind {
            JsonType::String => node.is_string(),
            JsonType::Number => node.is_number(),
            JsonType::Integer => match node {
                Value::Number(n) => {
                    integer(n).is_some() || n.as_f64().is_some_and(|n| n.fract() == 0.0)
                }
                _ => false,
            },
            JsonType::Boolean => node.is_boolean(),
            JsonType::Array => node.is_array(),
            JsonType::Object => node.is_object(),
            JsonType::Null => node.is_null(),
        },
    }
}

fn equals(node: &Value, want: &AssertValue) -> bool {
    match (node, want) {
        (Value::String(text), AssertValue::String(want)) => text == want,
        (Value::Number(n), AssertValue::Number(want)) => {
            compare(n, *want).is_some_and(Ordering::is_eq)
        }
        (Value::Bool(b), AssertValue::Boolean(want)) => b == want,
        (Value::Array(values), AssertValue::Array(want)) => {
            values.len() == want.len() && values.iter().zip(want).all(|(v, want)| equals(v, want))
        }
        (Value::Object(object), AssertValue::Table(want)) => {
            object.len() == want.len()
                && want
                    .iter()
                    .all(|(key, want)| object.get(key).is_some_and(|v| equals(v, want)))
        }
        _ => false,
    }
}

/// `n` if it was written as an integer that fits 64 bits.
fn integer(n: &serde_json::Number) -> Option<i128> {
    n.as_i64()
        .map(i128::from)
        .or_else(|| n.as_u64().map(i128::from))
}

/// By numeric value, exactly: an integer is not rounded to a float. `None`
/// for a NaN.
fn compare(actual: &serde_json::Number, want: Number) -> Option<Ordering> {
    match (integer(actual), want) {
        (Some(actual), Number::Integer(want)) => Some(actual.cmp(&i128::from(want))),
        (Some(actual), Number::Float(want)) => compare_exact(actual, want),
        (None, Number::Integer(want)) => {
            compare_exact(i128::from(want), actual.as_f64()?).map(Ordering::reverse)
        }
        (None, Number::Float(want)) => actual.as_f64()?.partial_cmp(&want),
    }
}

/// `integer`, which fits 64 bits, against `float`.
fn compare_exact(integer: i128, float: f64) -> Option<Ordering> {
    if float.is_nan() {
        return None;
    }
    // The cast saturates past i128, far outside what `integer` can be.
    #[allow(clippy::cast_possible_truncation)]
    let whole = float.trunc() as i128;
    Some(integer.cmp(&whole).then_with(|| {
        // Equal whole parts: the fraction decides.
        0.0_f64
            .partial_cmp(&float.fract())
            .unwrap_or(Ordering::Equal)
    }))
}

#[cfg(test)]
mod tests;
