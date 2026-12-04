//! Where secret values come from
//! ([spec](../../../../docs/collection-format.md#variables-and-secrets),
//! [Q11](../../../../docs/open-questions.md#q11)).
//!
//! A secret declaration ([`SecretRef`]) holds no value: the resolver asks a
//! [`SecretStore`] for it. The keychain-backed store lives in `kerux-storage`
//! (Phase 1, milestone 11); until then [`NoSecrets`] stands in.

use std::error::Error;
use std::fmt;

use crate::model::{CollectionId, SecretRef, Sensitive};

/// What identifies a secret's value: the keychain key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SecretKey<'a> {
    pub collection: &'a CollectionId,
    /// The environment's file stem; `None` for a secret of the collection
    /// file, shared by every environment.
    pub environment: Option<&'a str>,
    /// The variable name.
    pub name: &'a str,
}

impl fmt::Display for SecretKey<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.environment {
            Some(environment) => write!(f, "secret `{}` of environment `{environment}`", self.name),
            None => write!(f, "secret `{}` of the collection", self.name),
        }
    }
}

/// Gives the value of a secret. Called at most once per secret and request.
pub trait SecretStore {
    /// The value of the secret `key`, declared as `reference`. An error names
    /// the reference and never holds a secret value.
    fn get(&self, key: &SecretKey<'_>, reference: &SecretRef) -> Result<Sensitive, SecretError>;
}

/// A store with no values: every secret is missing.
#[derive(Clone, Copy, Debug, Default)]
pub struct NoSecrets;

impl SecretStore for NoSecrets {
    fn get(&self, key: &SecretKey<'_>, reference: &SecretRef) -> Result<Sensitive, SecretError> {
        Err(SecretError::missing(key, reference))
    }
}

/// A secret that could not be read. Its message names the reference, never
/// a value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SecretError(String);

impl SecretError {
    /// A message from the store, such as a keychain failure.
    pub fn new(message: impl Into<String>) -> Self {
        SecretError(message.into())
    }

    /// The secret has no value anywhere it is looked for.
    pub fn missing(key: &SecretKey<'_>, reference: &SecretRef) -> Self {
        let variable = reference
            .env
            .clone()
            .unwrap_or_else(|| env_var_name(key.name));
        SecretError(format!(
            "{key} has no value: it is not in the keychain and the environment \
             variable {variable} is not set"
        ))
    }
}

impl fmt::Display for SecretError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl Error for SecretError {}

/// The environment variable read for a secret without `env`:
/// `KERUX_SECRET_<NAME>`, the name in uppercase with every character other
/// than `A`–`Z` and `0`–`9` replaced by `_`.
pub fn env_var_name(name: &str) -> String {
    let name: String = name
        .chars()
        .map(|c| match c.to_ascii_uppercase() {
            c @ ('A'..='Z' | '0'..='9') => c,
            _ => '_',
        })
        .collect();
    format!("KERUX_SECRET_{name}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secret_env_var_names_follow_the_spec() {
        for (name, expected) in [
            ("api_token", "KERUX_SECRET_API_TOKEN"),
            ("apiKey", "KERUX_SECRET_APIKEY"),
            ("api.v2-key", "KERUX_SECRET_API_V2_KEY"),
            ("_9", "KERUX_SECRET__9"),
        ] {
            assert_eq!(env_var_name(name), expected);
        }
    }

    #[test]
    fn a_missing_secret_names_its_reference() {
        let id = CollectionId::try_from("0b6f6a3e-5d2c-4f1e-9a7b-3c8d2e1f4a50".to_owned()).unwrap();
        let key = SecretKey {
            collection: &id,
            environment: Some("ci"),
            name: "admin_password",
        };
        let mapped = SecretRef {
            env: Some("CI_ADMIN_PASSWORD".into()),
        };
        assert_eq!(
            NoSecrets.get(&key, &mapped).unwrap_err().to_string(),
            "secret `admin_password` of environment `ci` has no value: it is not in \
             the keychain and the environment variable CI_ADMIN_PASSWORD is not set"
        );
        let key = SecretKey {
            environment: None,
            name: "api_key",
            ..key
        };
        assert_eq!(
            NoSecrets
                .get(&key, &SecretRef::default())
                .unwrap_err()
                .to_string(),
            "secret `api_key` of the collection has no value: it is not in the \
             keychain and the environment variable KERUX_SECRET_API_KEY is not set"
        );
    }
}
