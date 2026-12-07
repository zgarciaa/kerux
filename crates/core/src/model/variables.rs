//! `[variables]` tables and secret declarations
//! ([spec](../../../../docs/collection-format.md#variables-and-secrets)).

use std::collections::BTreeMap;
use std::fmt;

use serde::de::value::MapAccessDeserializer;
use serde::de::{self, DeserializeSeed, MapAccess, Visitor};
use serde::{Deserialize, Deserializer};

/// Whether `name` is a variable name: `[A-Za-z_][A-Za-z0-9_.-]*`.
pub fn is_valid_name(name: &str) -> bool {
    let mut chars = name.chars();
    matches!(chars.next(), Some(c) if c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
}

/// The `[variables]` of a folder or request file: names and plain values.
/// Secrets are declared only in the collection file and environment files.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Variables(BTreeMap<String, String>);

impl Variables {
    pub fn get(&self, name: &str) -> Option<&str> {
        self.0.get(name).map(String::as_str)
    }

    /// In name order.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &str)> {
        self.0.iter().map(|(k, v)| (k.as_str(), v.as_str()))
    }

    /// In name order, to change the values.
    pub(crate) fn iter_mut(&mut self) -> impl Iterator<Item = (&str, &mut String)> {
        self.0.iter_mut().map(|(k, v)| (k.as_str(), v))
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl<K: Into<String>, V: Into<String>> FromIterator<(K, V)> for Variables {
    fn from_iter<I: IntoIterator<Item = (K, V)>>(iter: I) -> Self {
        Variables(
            iter.into_iter()
                .map(|(k, v)| (k.into(), v.into()))
                .collect(),
        )
    }
}

/// The `[variables]` of the collection file or an environment file: values
/// and secret declarations.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct VariableDecls(BTreeMap<String, Variable>);

impl VariableDecls {
    pub fn get(&self, name: &str) -> Option<&Variable> {
        self.0.get(name)
    }

    /// Sets `name`, which must be a [valid name](is_valid_name), and
    /// returns what it was.
    pub fn insert(&mut self, name: impl Into<String>, variable: Variable) -> Option<Variable> {
        self.0.insert(name.into(), variable)
    }

    /// In name order.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &Variable)> {
        self.0.iter().map(|(k, v)| (k.as_str(), v))
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl<K: Into<String>> FromIterator<(K, Variable)> for VariableDecls {
    fn from_iter<I: IntoIterator<Item = (K, Variable)>>(iter: I) -> Self {
        VariableDecls(iter.into_iter().map(|(k, v)| (k.into(), v)).collect())
    }
}

/// One entry of a [`VariableDecls`] table.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Variable {
    /// `name = "value"`.
    Value(String),
    /// `name = { secret = true }`: the value lives outside the files.
    Secret(SecretRef),
}

/// A secret declaration, `{ secret = true }` with an optional `env`. It holds
/// no value: the value is in the OS keychain, or in an environment variable
/// (`env`, else `KERUX_SECRET_<NAME>`), and is looked up when a request is
/// sent ([Q11](../../../../docs/open-questions.md#q11)).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SecretRef {
    /// The environment variable to read when the keychain has no value.
    pub env: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawSecretRef {
    secret: bool,
    env: Option<String>,
}

impl TryFrom<RawSecretRef> for SecretRef {
    type Error = String;

    fn try_from(raw: RawSecretRef) -> Result<Self, String> {
        if !raw.secret {
            return Err(
                "`secret = false` declares nothing: write a plain value as a string".to_owned(),
            );
        }
        Ok(SecretRef { env: raw.env })
    }
}

/// Reads one value of a `[variables]` table.
#[derive(Clone, Copy)]
struct ValueSeed {
    allow_secrets: bool,
}

impl<'de> DeserializeSeed<'de> for ValueSeed {
    type Value = Variable;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Variable, D::Error> {
        deserializer.deserialize_any(self)
    }
}

fn not_a_string<E: de::Error>(shown: impl fmt::Display) -> E {
    E::custom(format!(
        "variable values are strings: write \"{shown}\" with quotes"
    ))
}

impl<'de> Visitor<'de> for ValueSeed {
    type Value = Variable;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.allow_secrets {
            f.write_str("a string or a secret declaration `{ secret = true }`")
        } else {
            f.write_str("a string")
        }
    }

    fn visit_str<E: de::Error>(self, v: &str) -> Result<Variable, E> {
        Ok(Variable::Value(v.to_owned()))
    }

    fn visit_string<E: de::Error>(self, v: String) -> Result<Variable, E> {
        Ok(Variable::Value(v))
    }

    fn visit_bool<E: de::Error>(self, v: bool) -> Result<Variable, E> {
        Err(not_a_string(v))
    }

    fn visit_i64<E: de::Error>(self, v: i64) -> Result<Variable, E> {
        Err(not_a_string(v))
    }

    fn visit_u64<E: de::Error>(self, v: u64) -> Result<Variable, E> {
        Err(not_a_string(v))
    }

    fn visit_f64<E: de::Error>(self, v: f64) -> Result<Variable, E> {
        Err(not_a_string(v))
    }

    fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Variable, A::Error> {
        if !self.allow_secrets {
            return Err(de::Error::custom(
                "secrets are declared in the collection file or an environment file, \
                 not in a folder or request file",
            ));
        }
        let raw = RawSecretRef::deserialize(MapAccessDeserializer::new(map))?;
        SecretRef::try_from(raw)
            .map(Variable::Secret)
            .map_err(de::Error::custom)
    }
}

/// Reads a whole `[variables]` table, checking every name.
struct TableVisitor {
    allow_secrets: bool,
}

impl<'de> Visitor<'de> for TableVisitor {
    type Value = BTreeMap<String, Variable>;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a table of variables")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        let mut out = BTreeMap::new();
        while let Some(name) = map.next_key::<String>()? {
            if !is_valid_name(&name) {
                return Err(de::Error::custom(format!(
                    "`{name}` is not a variable name: names match [A-Za-z_][A-Za-z0-9_.-]*"
                )));
            }
            let value = map.next_value_seed(ValueSeed {
                allow_secrets: self.allow_secrets,
            })?;
            out.insert(name, value);
        }
        Ok(out)
    }
}

impl<'de> Deserialize<'de> for Variables {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let table = deserializer.deserialize_map(TableVisitor {
            allow_secrets: false,
        })?;
        Ok(Variables(
            table
                .into_iter()
                .filter_map(|(name, value)| match value {
                    Variable::Value(value) => Some((name, value)),
                    // Rejected by `ValueSeed` with `allow_secrets: false`.
                    Variable::Secret(_) => None,
                })
                .collect(),
        ))
    }
}

impl<'de> Deserialize<'de> for VariableDecls {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer
            .deserialize_map(TableVisitor {
                allow_secrets: true,
            })
            .map(VariableDecls)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn variable_names_follow_the_spec() {
        for name in ["a", "_", "base_url", "api.v2", "x-y", "A9"] {
            assert!(is_valid_name(name), "{name}");
        }
        for name in ["", "9a", "-a", ".a", "a b", "a{", "ñ"] {
            assert!(!is_valid_name(name), "{name}");
        }
    }
}
