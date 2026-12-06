//! Where secret values come from
//! ([spec](../../../../docs/collection-format.md#variables-and-secrets),
//! [Q11](../../../../docs/open-questions.md#q11)).
//!
//! A secret declaration ([`SecretRef`]) holds no value: the resolver asks a
//! [`SecretStore`] for it. [`SecretChain`] is the store of a run: it looks
//! in a [`Keychain`] (the OS keychain is `kerux_storage::OsKeychain`), then
//! in the environment variable the reference names, and fails with an error
//! that names the reference. [`NoSecrets`] has no values at all.

use std::error::Error;
use std::ffi::OsString;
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

/// Where secret values are kept on this machine: the OS keychain, or a
/// mock in tests. An entry is keyed by the whole [`SecretKey`]. Calls can
/// block (and the OS can ask the user to unlock the keychain): run them on
/// the engine thread or a background executor, never on the UI thread.
///
/// An error message never holds a secret value.
pub trait Keychain: Send + Sync {
    /// The value kept for `key`; `None` when there is none.
    fn get(&self, key: &SecretKey<'_>) -> Result<Option<Sensitive>, KeychainError>;

    /// Keeps `value` for `key`, replacing any value it had.
    fn set(&self, key: &SecretKey<'_>, value: &Sensitive) -> Result<(), KeychainError>;

    /// Removes the value of `key`. Returns whether there was one.
    fn delete(&self, key: &SecretKey<'_>) -> Result<bool, KeychainError>;
}

impl<T: Keychain + ?Sized> Keychain for &T {
    fn get(&self, key: &SecretKey<'_>) -> Result<Option<Sensitive>, KeychainError> {
        (**self).get(key)
    }

    fn set(&self, key: &SecretKey<'_>, value: &Sensitive) -> Result<(), KeychainError> {
        (**self).set(key, value)
    }

    fn delete(&self, key: &SecretKey<'_>) -> Result<bool, KeychainError> {
        (**self).delete(key)
    }
}

/// The keychain could not be used: it is locked, the user refused access,
/// or the system has none (a CI runner with no secret service). The
/// message never holds a secret value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeychainError(String);

impl KeychainError {
    pub fn new(message: impl Into<String>) -> Self {
        KeychainError(message.into())
    }
}

impl fmt::Display for KeychainError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl Error for KeychainError {}

/// Reads one environment variable: `None` when it is not set.
type EnvLookup = dyn Fn(&str) -> Option<OsString> + Send + Sync;

/// The secret store of a run ([Q11](../../../../docs/open-questions.md#q11)):
/// the keychain, then the environment variable named in the reference's
/// `env` (or `KERUX_SECRET_<NAME>` without it), then an error that names the
/// reference.
///
/// A keychain that cannot be read does not stop the chain: a CI runner has
/// no keychain and reads its secrets from environment variables. When the
/// variable is not set either, the error says why the keychain failed. An
/// empty variable counts as not set: a CI system gives an empty value for a
/// secret it does not have, and sending an empty credential would hide that.
pub struct SecretChain<K> {
    keychain: K,
    env: Box<EnvLookup>,
}

impl<K: Keychain> SecretChain<K> {
    /// Reads the process's environment variables.
    pub fn new(keychain: K) -> Self {
        Self::with_env(keychain, |name| std::env::var_os(name))
    }

    /// Reads environment variables through `env` (tests, or a CLI that
    /// takes them from elsewhere).
    pub fn with_env(
        keychain: K,
        env: impl Fn(&str) -> Option<OsString> + Send + Sync + 'static,
    ) -> Self {
        SecretChain {
            keychain,
            env: Box::new(env),
        }
    }

    pub fn keychain(&self) -> &K {
        &self.keychain
    }
}

impl<K: Keychain> SecretStore for SecretChain<K> {
    fn get(&self, key: &SecretKey<'_>, reference: &SecretRef) -> Result<Sensitive, SecretError> {
        let keychain = match self.keychain.get(key) {
            Ok(Some(value)) => return Ok(value),
            Ok(None) => Lookup::Missing,
            Err(err) => Lookup::Failed(err),
        };
        let variable = env_var_for(key, reference);
        let env = match (self.env)(&variable) {
            None => EnvState::Unset,
            Some(value) if value.is_empty() => EnvState::Empty,
            Some(value) => {
                return value.into_string().map(Sensitive::new).map_err(|_| {
                    SecretError(format!(
                        "{key}: the environment variable {variable} is not valid Unicode"
                    ))
                });
            }
        };
        Err(SecretError::not_found(key, &variable, &keychain, env))
    }
}

/// What the keychain gave for a secret it did not have.
enum Lookup {
    Missing,
    Failed(KeychainError),
}

/// Why the environment variable gave no value.
#[derive(Clone, Copy)]
enum EnvState {
    Unset,
    Empty,
}

/// The environment variable read for the secret `key` declared as
/// `reference`.
fn env_var_for(key: &SecretKey<'_>, reference: &SecretRef) -> String {
    reference
        .env
        .clone()
        .unwrap_or_else(|| env_var_name(key.name))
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
        let variable = env_var_for(key, reference);
        Self::not_found(key, &variable, &Lookup::Missing, EnvState::Unset)
    }

    fn not_found(key: &SecretKey<'_>, variable: &str, keychain: &Lookup, env: EnvState) -> Self {
        let keychain = match keychain {
            Lookup::Missing => "it is not in the keychain".to_owned(),
            Lookup::Failed(err) => format!("the keychain could not be read ({err})"),
        };
        let env = match env {
            EnvState::Unset => "is not set",
            EnvState::Empty => "is empty",
        };
        SecretError(format!(
            "{key} has no value: {keychain} and the environment variable {variable} {env}"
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

/// A keychain in memory, for tests. `fail` makes every call fail with that
/// message.
#[cfg(test)]
#[derive(Debug, Default)]
pub(crate) struct MemoryKeychain {
    pub entries: std::sync::Mutex<std::collections::BTreeMap<(String, String, String), Sensitive>>,
    pub fail: Option<String>,
}

#[cfg(test)]
impl MemoryKeychain {
    fn id(key: &SecretKey<'_>) -> (String, String, String) {
        (
            key.collection.as_str().to_owned(),
            key.environment.unwrap_or_default().to_owned(),
            key.name.to_owned(),
        )
    }

    fn check(&self) -> Result<(), KeychainError> {
        match &self.fail {
            Some(message) => Err(KeychainError::new(message.clone())),
            None => Ok(()),
        }
    }
}

#[cfg(test)]
impl Keychain for MemoryKeychain {
    fn get(&self, key: &SecretKey<'_>) -> Result<Option<Sensitive>, KeychainError> {
        self.check()?;
        Ok(self.entries.lock().unwrap().get(&Self::id(key)).cloned())
    }

    fn set(&self, key: &SecretKey<'_>, value: &Sensitive) -> Result<(), KeychainError> {
        self.check()?;
        self.entries
            .lock()
            .unwrap()
            .insert(Self::id(key), value.clone());
        Ok(())
    }

    fn delete(&self, key: &SecretKey<'_>) -> Result<bool, KeychainError> {
        self.check()?;
        Ok(self
            .entries
            .lock()
            .unwrap()
            .remove(&Self::id(key))
            .is_some())
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;

    fn id() -> CollectionId {
        CollectionId::try_from("0b6f6a3e-5d2c-4f1e-9a7b-3c8d2e1f4a50".to_owned()).unwrap()
    }

    fn chain(keychain: MemoryKeychain, env: &[(&str, &str)]) -> SecretChain<MemoryKeychain> {
        let env: HashMap<String, OsString> = env
            .iter()
            .map(|(k, v)| ((*k).to_owned(), OsString::from(v)))
            .collect();
        SecretChain::with_env(keychain, move |name| env.get(name).cloned())
    }

    #[test]
    fn the_keychain_comes_first_then_the_environment_variable() {
        let id = id();
        let key = SecretKey {
            collection: &id,
            environment: Some("ci"),
            name: "api_token",
        };
        let reference = SecretRef::default();
        let keychain = MemoryKeychain::default();
        keychain
            .set(&key, &Sensitive::new("from-keychain"))
            .unwrap();
        let both = chain(keychain, &[("KERUX_SECRET_API_TOKEN", "from-env")]);
        assert_eq!(
            both.get(&key, &reference).unwrap().expose(),
            "from-keychain"
        );

        let env_only = chain(
            MemoryKeychain::default(),
            &[("KERUX_SECRET_API_TOKEN", "from-env")],
        );
        assert_eq!(env_only.get(&key, &reference).unwrap().expose(), "from-env");

        // `env` names the variable; KERUX_SECRET_<NAME> is not read then.
        let mapped = SecretRef {
            env: Some("CI_TOKEN".into()),
        };
        assert!(env_only.get(&key, &mapped).is_err());
        let env_mapped = chain(MemoryKeychain::default(), &[("CI_TOKEN", "mapped")]);
        assert_eq!(env_mapped.get(&key, &mapped).unwrap().expose(), "mapped");
    }

    #[test]
    fn entries_are_keyed_by_collection_environment_and_name() {
        let id = id();
        let other =
            CollectionId::try_from("11111111-2222-4333-8444-555555555555".to_owned()).unwrap();
        let key = |collection, environment, name| SecretKey {
            collection,
            environment,
            name,
        };
        let keychain = MemoryKeychain::default();
        keychain
            .set(&key(&id, Some("ci"), "token"), &Sensitive::new("ci"))
            .unwrap();
        keychain
            .set(&key(&id, None, "token"), &Sensitive::new("collection"))
            .unwrap();
        let chain = chain(keychain, &[]);
        let get = |key: SecretKey<'_>| {
            chain
                .get(&key, &SecretRef::default())
                .map(|value| value.expose().to_owned())
        };
        assert_eq!(get(key(&id, Some("ci"), "token")).unwrap(), "ci");
        assert_eq!(get(key(&id, None, "token")).unwrap(), "collection");
        assert!(get(key(&id, Some("local"), "token")).is_err());
        assert!(get(key(&other, Some("ci"), "token")).is_err());
    }

    #[test]
    fn a_keychain_that_fails_falls_through_to_the_environment_variable() {
        let id = id();
        let key = SecretKey {
            collection: &id,
            environment: None,
            name: "api_key",
        };
        let broken = || MemoryKeychain {
            fail: Some("no secret service".into()),
            ..MemoryKeychain::default()
        };
        let runner = chain(broken(), &[("KERUX_SECRET_API_KEY", "from-env")]);
        assert_eq!(
            runner.get(&key, &SecretRef::default()).unwrap().expose(),
            "from-env"
        );
        assert_eq!(
            chain(broken(), &[])
                .get(&key, &SecretRef::default())
                .unwrap_err()
                .to_string(),
            "secret `api_key` of the collection has no value: the keychain could not \
             be read (no secret service) and the environment variable \
             KERUX_SECRET_API_KEY is not set"
        );
    }

    #[test]
    fn an_empty_environment_variable_is_not_a_value() {
        let id = id();
        let key = SecretKey {
            collection: &id,
            environment: Some("ci"),
            name: "admin_password",
        };
        let reference = SecretRef {
            env: Some("CI_ADMIN_PASSWORD".into()),
        };
        assert_eq!(
            chain(MemoryKeychain::default(), &[("CI_ADMIN_PASSWORD", "")])
                .get(&key, &reference)
                .unwrap_err()
                .to_string(),
            "secret `admin_password` of environment `ci` has no value: it is not in \
             the keychain and the environment variable CI_ADMIN_PASSWORD is empty"
        );
    }

    #[test]
    fn a_missing_secret_never_shows_another_secret() {
        let id = id();
        let keychain = MemoryKeychain::default();
        let set = |environment, name, value| {
            keychain
                .set(
                    &SecretKey {
                        collection: &id,
                        environment,
                        name,
                    },
                    &Sensitive::new(value),
                )
                .unwrap();
        };
        set(Some("ci"), "api_token", "s3cr3t-ci-token");
        set(None, "api_token", "s3cr3t-collection-token");
        let chain = chain(keychain, &[("OTHER", "s3cr3t-env")]);
        let key = SecretKey {
            collection: &id,
            environment: Some("local"),
            name: "api_token",
        };
        let message = chain
            .get(&key, &SecretRef::default())
            .unwrap_err()
            .to_string();
        assert!(message.contains("secret `api_token` of environment `local`"));
        assert!(!message.contains("s3cr3t"), "{message}");
    }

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
