//! `[[asserts]]` blocks ([spec](../../../../docs/collection-format.md#asserts)):
//! one subject and one check each. Checking them against a response is
//! Phase 1, milestone 13.

use std::collections::BTreeMap;
use std::fmt;

use serde::de::{self, MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer};

/// One assert.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(try_from = "RawAssert")]
pub enum Assert {
    /// `status = …`.
    Status(StatusMatch),
    /// `header = "<name>"`; names are case-insensitive.
    Header { name: String, check: HeaderCheck },
    /// `jsonpath = "<path>"` (RFC 9535).
    JsonPath { path: String, check: JsonCheck },
    /// `max_duration_ms = <int>`: from sending to the last byte.
    MaxDuration { ms: u64 },
}

/// What `status` accepts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StatusMatch {
    /// `status = 200`.
    Code(u16),
    /// `status = [200, 201]`.
    OneOf(Vec<u16>),
    /// `status = "2xx"`: the class, 1 to 5.
    Class(u8),
    /// `status = "200-299"`, inclusive.
    Range { min: u16, max: u16 },
}

impl StatusMatch {
    pub fn matches(&self, status: u16) -> bool {
        match self {
            StatusMatch::Code(code) => status == *code,
            StatusMatch::OneOf(codes) => codes.contains(&status),
            StatusMatch::Class(class) => status / 100 == u16::from(*class),
            StatusMatch::Range { min, max } => (*min..=*max).contains(&status),
        }
    }
}

/// The check of a `header` assert. A header is compared as a string.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HeaderCheck {
    Exists(bool),
    Equals(String),
    Contains(String),
}

/// The check of a `jsonpath` assert.
#[derive(Clone, Debug, PartialEq)]
pub enum JsonCheck {
    /// The path selects at least one node (`true`) or none (`false`).
    Exists(bool),
    Equals(AssertValue),
    NotEquals(AssertValue),
    /// A string contains the string, or an array contains an element equal
    /// to the value.
    Contains(AssertValue),
    Gt(Number),
    Ge(Number),
    Lt(Number),
    Le(Number),
    Type(JsonType),
}

/// A value in an assert, compared with the response as JSON. TOML has no
/// null: `type = "null"` checks for one.
#[derive(Clone, Debug, PartialEq)]
pub enum AssertValue {
    String(String),
    Number(Number),
    Boolean(bool),
    Array(Vec<AssertValue>),
    Table(BTreeMap<String, AssertValue>),
}

/// A number, compared by numeric value (`1` equals `1.0`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Number {
    Integer(i64),
    Float(f64),
}

/// The JSON types `type = "…"` names.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum JsonType {
    String,
    Number,
    Integer,
    Boolean,
    Array,
    Object,
    Null,
}

impl<'de> Deserialize<'de> for AssertValue {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_any(AssertValueVisitor)
    }
}

struct AssertValueVisitor;

impl<'de> Visitor<'de> for AssertValueVisitor {
    type Value = AssertValue;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a string, number, boolean, array or table")
    }

    fn visit_bool<E: de::Error>(self, v: bool) -> Result<AssertValue, E> {
        Ok(AssertValue::Boolean(v))
    }

    fn visit_i64<E: de::Error>(self, v: i64) -> Result<AssertValue, E> {
        Ok(AssertValue::Number(Number::Integer(v)))
    }

    fn visit_u64<E: de::Error>(self, v: u64) -> Result<AssertValue, E> {
        Ok(AssertValue::Number(match i64::try_from(v) {
            Ok(v) => Number::Integer(v),
            // Precision loss is the price of a number past i64.
            #[allow(clippy::cast_precision_loss)]
            Err(_) => Number::Float(v as f64),
        }))
    }

    fn visit_f64<E: de::Error>(self, v: f64) -> Result<AssertValue, E> {
        Ok(AssertValue::Number(Number::Float(v)))
    }

    fn visit_str<E: de::Error>(self, v: &str) -> Result<AssertValue, E> {
        Ok(AssertValue::String(v.to_owned()))
    }

    fn visit_string<E: de::Error>(self, v: String) -> Result<AssertValue, E> {
        Ok(AssertValue::String(v))
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<AssertValue, A::Error> {
        let mut out = Vec::new();
        while let Some(value) = seq.next_element()? {
            out.push(value);
        }
        Ok(AssertValue::Array(out))
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<AssertValue, A::Error> {
        let mut out = BTreeMap::new();
        while let Some((key, value)) = map.next_entry()? {
            out.insert(key, value);
        }
        Ok(AssertValue::Table(out))
    }
}

impl<'de> Deserialize<'de> for StatusMatch {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_any(StatusVisitor)
    }
}

fn status_code<E: de::Error>(v: i64) -> Result<u16, E> {
    u16::try_from(v)
        .ok()
        .filter(|code| (100..=599).contains(code))
        .ok_or_else(|| E::custom(format!("{v} is not an HTTP status (100 to 599)")))
}

fn parse_range(range: &str) -> Option<StatusMatch> {
    if let Some(class) = range.strip_suffix("xx") {
        return match class.as_bytes() {
            [digit @ b'1'..=b'5'] => Some(StatusMatch::Class(digit - b'0')),
            _ => None,
        };
    }
    let (min, max) = range.split_once('-')?;
    let code = |s: &str| {
        let code: u16 = s.parse().ok()?;
        (s.len() == 3 && (100..=599).contains(&code)).then_some(code)
    };
    let (min, max) = (code(min)?, code(max)?);
    (min <= max).then_some(StatusMatch::Range { min, max })
}

struct StatusVisitor;

impl<'de> Visitor<'de> for StatusVisitor {
    type Value = StatusMatch;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(r#"a status (`200`), a list (`[200, 201]`) or a range (`"2xx"`, `"200-299"`)"#)
    }

    fn visit_i64<E: de::Error>(self, v: i64) -> Result<StatusMatch, E> {
        status_code(v).map(StatusMatch::Code)
    }

    fn visit_u64<E: de::Error>(self, v: u64) -> Result<StatusMatch, E> {
        self.visit_i64(i64::try_from(v).unwrap_or(i64::MAX))
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<StatusMatch, A::Error> {
        let mut codes = Vec::new();
        while let Some(code) = seq.next_element::<i64>()? {
            codes.push(status_code(code)?);
        }
        if codes.is_empty() {
            return Err(de::Error::custom("`status = []` matches no status"));
        }
        Ok(StatusMatch::OneOf(codes))
    }

    fn visit_str<E: de::Error>(self, v: &str) -> Result<StatusMatch, E> {
        parse_range(v).ok_or_else(|| {
            E::custom(format!(
                r#"`"{v}"` is not a status range: write a class (`"2xx"`) or an inclusive range (`"200-299"`)"#
            ))
        })
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawAssert {
    status: Option<StatusMatch>,
    header: Option<String>,
    jsonpath: Option<String>,
    max_duration_ms: Option<u64>,
    exists: Option<bool>,
    equals: Option<AssertValue>,
    not_equals: Option<AssertValue>,
    contains: Option<AssertValue>,
    gt: Option<AssertValue>,
    ge: Option<AssertValue>,
    lt: Option<AssertValue>,
    le: Option<AssertValue>,
    #[serde(rename = "type")]
    kind: Option<JsonType>,
}

/// The one check of a block, before its subject says whether it takes it.
enum RawCheck {
    Exists(bool),
    Equals(AssertValue),
    NotEquals(AssertValue),
    Contains(AssertValue),
    Gt(AssertValue),
    Ge(AssertValue),
    Lt(AssertValue),
    Le(AssertValue),
    Type(JsonType),
}

impl RawCheck {
    fn key(&self) -> &'static str {
        match self {
            RawCheck::Exists(_) => "exists",
            RawCheck::Equals(_) => "equals",
            RawCheck::NotEquals(_) => "not_equals",
            RawCheck::Contains(_) => "contains",
            RawCheck::Gt(_) => "gt",
            RawCheck::Ge(_) => "ge",
            RawCheck::Lt(_) => "lt",
            RawCheck::Le(_) => "le",
            RawCheck::Type(_) => "type",
        }
    }
}

fn names(keys: &[&str]) -> String {
    keys.iter()
        .map(|key| format!("`{key}`"))
        .collect::<Vec<_>>()
        .join(" and ")
}

fn number(key: &str, value: AssertValue) -> Result<Number, String> {
    match value {
        AssertValue::Number(n) => Ok(n),
        _ => Err(format!("`{key}` compares numbers: write a number")),
    }
}

fn header_string(key: &str, value: AssertValue) -> Result<String, String> {
    match value {
        AssertValue::String(s) => Ok(s),
        _ => Err(format!(
            "a header is compared as a string: write `{key}` in quotes"
        )),
    }
}

impl TryFrom<RawAssert> for Assert {
    type Error = String;

    fn try_from(raw: RawAssert) -> Result<Self, String> {
        let subjects: Vec<&str> = [
            ("status", raw.status.is_some()),
            ("header", raw.header.is_some()),
            ("jsonpath", raw.jsonpath.is_some()),
            ("max_duration_ms", raw.max_duration_ms.is_some()),
        ]
        .into_iter()
        .filter_map(|(key, present)| present.then_some(key))
        .collect();
        match subjects.len() {
            0 => {
                return Err("an assert needs a subject: `status`, `header`, `jsonpath` \
                            or `max_duration_ms`"
                    .to_owned());
            }
            1 => {}
            _ => {
                return Err(format!(
                    "an assert has one subject; this one has {}",
                    names(&subjects)
                ));
            }
        }

        let mut checks: Vec<RawCheck> = [
            raw.exists.map(RawCheck::Exists),
            raw.equals.map(RawCheck::Equals),
            raw.not_equals.map(RawCheck::NotEquals),
            raw.contains.map(RawCheck::Contains),
            raw.gt.map(RawCheck::Gt),
            raw.ge.map(RawCheck::Ge),
            raw.lt.map(RawCheck::Lt),
            raw.le.map(RawCheck::Le),
            raw.kind.map(RawCheck::Type),
        ]
        .into_iter()
        .flatten()
        .collect();
        if checks.len() > 1 {
            let keys: Vec<&str> = checks.iter().map(RawCheck::key).collect();
            return Err(format!(
                "an assert has one check; this one has {}",
                names(&keys)
            ));
        }
        let check = checks.pop();

        if let Some(status) = raw.status {
            return match check {
                None => Ok(Assert::Status(status)),
                Some(check) => Err(format!("`status` takes no check; found `{}`", check.key())),
            };
        }
        if let Some(ms) = raw.max_duration_ms {
            return match check {
                None => Ok(Assert::MaxDuration { ms }),
                Some(check) => Err(format!(
                    "`max_duration_ms` takes no check; found `{}`",
                    check.key()
                )),
            };
        }
        if let Some(name) = raw.header {
            let check = match check {
                None => {
                    return Err(
                        "`header` needs a check: `exists`, `equals` or `contains`".to_owned()
                    );
                }
                Some(RawCheck::Exists(v)) => HeaderCheck::Exists(v),
                Some(RawCheck::Equals(v)) => HeaderCheck::Equals(header_string("equals", v)?),
                Some(RawCheck::Contains(v)) => HeaderCheck::Contains(header_string("contains", v)?),
                Some(other) => {
                    return Err(format!(
                        "`header` takes `exists`, `equals` or `contains`, not `{}`",
                        other.key()
                    ));
                }
            };
            return Ok(Assert::Header { name, check });
        }
        let path = raw.jsonpath.unwrap_or_default();
        let check = match check {
            None => {
                return Err(
                    "`jsonpath` needs a check: `exists`, `equals`, `not_equals`, \
                            `contains`, `gt`, `ge`, `lt`, `le` or `type`"
                        .to_owned(),
                );
            }
            Some(RawCheck::Exists(v)) => JsonCheck::Exists(v),
            Some(RawCheck::Equals(v)) => JsonCheck::Equals(v),
            Some(RawCheck::NotEquals(v)) => JsonCheck::NotEquals(v),
            Some(RawCheck::Contains(v)) => JsonCheck::Contains(v),
            Some(RawCheck::Gt(v)) => JsonCheck::Gt(number("gt", v)?),
            Some(RawCheck::Ge(v)) => JsonCheck::Ge(number("ge", v)?),
            Some(RawCheck::Lt(v)) => JsonCheck::Lt(number("lt", v)?),
            Some(RawCheck::Le(v)) => JsonCheck::Le(number("le", v)?),
            Some(RawCheck::Type(t)) => JsonCheck::Type(t),
        };
        Ok(Assert::JsonPath { path, check })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_ranges() {
        assert_eq!(parse_range("2xx"), Some(StatusMatch::Class(2)));
        assert_eq!(parse_range("5xx"), Some(StatusMatch::Class(5)));
        assert_eq!(
            parse_range("200-299"),
            Some(StatusMatch::Range { min: 200, max: 299 })
        );
        assert_eq!(
            parse_range("404-404"),
            Some(StatusMatch::Range { min: 404, max: 404 })
        );
        for bad in [
            "", "xx", "0xx", "6xx", "22xx", "+2xx", "2XX", "299-200", "200-", "-299", "99-200",
            "200-600", "0200-299", "200", "2xx-3xx",
        ] {
            assert_eq!(parse_range(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn status_matching() {
        assert!(StatusMatch::Code(200).matches(200));
        assert!(!StatusMatch::Code(200).matches(201));
        assert!(StatusMatch::OneOf(vec![200, 201]).matches(201));
        assert!(StatusMatch::Class(2).matches(299));
        assert!(!StatusMatch::Class(2).matches(300));
        assert!(StatusMatch::Range { min: 200, max: 204 }.matches(204));
        assert!(!StatusMatch::Range { min: 200, max: 204 }.matches(205));
    }
}
