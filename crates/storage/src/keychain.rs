//! The OS keychain, through `keyring-core`
//! ([spec](../../../docs/collection-format.md#variables-and-secrets)).
//!
//! Each secret is one entry of the platform's store: the Windows Credential
//! Manager, the macOS login keychain, or the Secret Service (GNOME Keyring,
//! KWallet) on the other Unix desktops. The entry's service is `kerux` and
//! its user is `<collection id>/<environment>/<name>`, the environment
//! empty for a secret of the collection file: two clones of one repo share
//! their entries on a machine, and nothing else does.

use std::sync::{Arc, OnceLock};

use kerux_core::model::Sensitive;
use kerux_core::vars::{Keychain, KeychainError, SecretKey};
use keyring_core::api::CredentialStore;
use keyring_core::{Entry, Error};

/// The service of every Kerux entry.
pub const SERVICE: &str = "kerux";

/// The user of the entry that keeps `key`:
/// `<collection id>/<environment>/<name>`.
pub fn entry_user(key: &SecretKey<'_>) -> String {
    format!(
        "{}/{}/{}",
        key.collection.as_str(),
        key.environment.unwrap_or_default(),
        key.name
    )
}

type Opener = fn() -> keyring_core::Result<Arc<CredentialStore>>;

/// [`Keychain`] over a `keyring-core` store: the OS keychain
/// ([`OsKeychain::new`]) or any other store, such as `keyring-core`'s mock
/// ([`OsKeychain::with_store`]).
///
/// The OS store is opened on first use, so a collection with no secrets
/// never touches it. A system with no keychain (a CI runner with no
/// Secret Service) gives a [`KeychainError`] on every call, and the
/// secret chain moves on to environment variables.
pub struct OsKeychain {
    open: Opener,
    store: OnceLock<Result<Arc<CredentialStore>, String>>,
}

impl OsKeychain {
    /// The platform's keychain.
    pub fn new() -> Self {
        OsKeychain {
            open: open_platform_store,
            store: OnceLock::new(),
        }
    }

    /// The entries of `store`.
    pub fn with_store(store: Arc<CredentialStore>) -> Self {
        let keychain = OsKeychain {
            open: || unreachable!("the store is set"),
            store: OnceLock::new(),
        };
        let _ = keychain.store.set(Ok(store));
        keychain
    }

    fn entry(&self, key: &SecretKey<'_>) -> Result<Entry, KeychainError> {
        let store = self
            .store
            .get_or_init(|| (self.open)().map_err(|err| describe(&err)))
            .as_ref()
            .map_err(|message| KeychainError::new(message.clone()))?;
        Entry::new_in_store(store, SERVICE, &entry_user(key)).map_err(|err| failure(key, &err))
    }
}

impl Default for OsKeychain {
    fn default() -> Self {
        Self::new()
    }
}

impl std::fmt::Debug for OsKeychain {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let store = match self.store.get() {
            None => "not opened".to_owned(),
            Some(Ok(store)) => store.vendor(),
            Some(Err(message)) => message.clone(),
        };
        f.debug_struct("OsKeychain").field("store", &store).finish()
    }
}

impl Keychain for OsKeychain {
    fn get(&self, key: &SecretKey<'_>) -> Result<Option<Sensitive>, KeychainError> {
        // `get_password` decodes what `set_password` stored (UTF-16 on
        // Windows). Its `BadEncoding` error keeps the bytes: `failure` drops
        // them.
        match self.entry(key)?.get_password() {
            Ok(value) => Ok(Some(Sensitive::new(value))),
            Err(Error::NoEntry) => Ok(None),
            Err(err) => Err(failure(key, &err)),
        }
    }

    fn set(&self, key: &SecretKey<'_>, value: &Sensitive) -> Result<(), KeychainError> {
        self.entry(key)?
            .set_password(value.expose())
            .map_err(|err| failure(key, &err))
    }

    fn delete(&self, key: &SecretKey<'_>) -> Result<bool, KeychainError> {
        match self.entry(key)?.delete_credential() {
            Ok(()) => Ok(true),
            Err(Error::NoEntry) => Ok(false),
            Err(err) => Err(failure(key, &err)),
        }
    }
}

/// An error about `key`.
fn failure(key: &SecretKey<'_>, err: &Error) -> KeychainError {
    KeychainError::new(format!("{key}: {}", describe(err)))
}

/// What went wrong, without the data some errors carry: `BadEncoding` and
/// `BadDataFormat` hold the stored bytes, `Ambiguous` the entries.
fn describe(err: &Error) -> String {
    match err {
        Error::BadEncoding(_) => "the keychain value is not UTF-8 text".to_owned(),
        Error::BadDataFormat(_, _) => "the keychain value is malformed".to_owned(),
        Error::Ambiguous(entries) => {
            format!("{} keychain entries match", entries.len())
        }
        // The rest hold no secret: platform errors, names and limits.
        err => err.to_string(),
    }
}

#[cfg(windows)]
fn open_platform_store() -> keyring_core::Result<Arc<CredentialStore>> {
    Ok(windows_native_keyring_store::Store::new()?)
}

#[cfg(target_os = "macos")]
fn open_platform_store() -> keyring_core::Result<Arc<CredentialStore>> {
    Ok(apple_native_keyring_store::keychain::Store::new()?)
}

#[cfg(all(unix, not(target_os = "macos")))]
fn open_platform_store() -> keyring_core::Result<Arc<CredentialStore>> {
    Ok(zbus_secret_service_keyring_store::Store::new()?)
}

#[cfg(not(any(windows, unix)))]
fn open_platform_store() -> keyring_core::Result<Arc<CredentialStore>> {
    Err(Error::NotSupportedByStore(
        "this system has no keychain Kerux can use".to_owned(),
    ))
}

#[cfg(test)]
mod tests {
    use kerux_core::model::CollectionId;
    use keyring_core::mock;

    use super::*;

    fn id() -> CollectionId {
        CollectionId::try_from("0b6f6a3e-5d2c-4f1e-9a7b-3c8d2e1f4a50".to_owned()).unwrap()
    }

    fn mock_keychain() -> (Arc<mock::Store>, OsKeychain) {
        let store = mock::Store::new().unwrap();
        (store.clone(), OsKeychain::with_store(store))
    }

    #[test]
    fn entries_are_named_after_collection_environment_and_name() {
        let id = id();
        let key = |environment, name| SecretKey {
            collection: &id,
            environment,
            name,
        };
        assert_eq!(
            entry_user(&key(Some("ci"), "api_token")),
            "0b6f6a3e-5d2c-4f1e-9a7b-3c8d2e1f4a50/ci/api_token"
        );
        assert_eq!(
            entry_user(&key(None, "api.v2-key")),
            "0b6f6a3e-5d2c-4f1e-9a7b-3c8d2e1f4a50//api.v2-key"
        );
    }

    #[test]
    fn set_get_and_delete_with_the_mock_store() {
        let (store, keychain) = mock_keychain();
        let id = id();
        let key = SecretKey {
            collection: &id,
            environment: Some("ci"),
            name: "api_token",
        };
        assert_eq!(keychain.get(&key).unwrap(), None);
        keychain.set(&key, &Sensitive::new("s3cr3t")).unwrap();
        assert_eq!(keychain.get(&key).unwrap().unwrap().expose(), "s3cr3t");
        keychain.set(&key, &Sensitive::new("n3w")).unwrap();
        assert_eq!(keychain.get(&key).unwrap().unwrap().expose(), "n3w");

        // The entry is the one keyring-core gives for (service, user).
        let entry =
            Entry::new_in_store(&(store as Arc<CredentialStore>), SERVICE, &entry_user(&key))
                .unwrap();
        assert_eq!(entry.get_password().unwrap(), "n3w");

        // A collection secret of the same name is another entry.
        let shared = SecretKey {
            environment: None,
            ..key
        };
        assert_eq!(keychain.get(&shared).unwrap(), None);

        assert!(keychain.delete(&key).unwrap());
        assert!(!keychain.delete(&key).unwrap());
        assert_eq!(keychain.get(&key).unwrap(), None);
    }

    #[test]
    fn errors_name_the_secret_and_hold_no_value() {
        let (store, keychain) = mock_keychain();
        let id = id();
        let key = SecretKey {
            collection: &id,
            environment: None,
            name: "api_key",
        };
        let entry =
            Entry::new_in_store(&(store as Arc<CredentialStore>), SERVICE, &entry_user(&key))
                .unwrap();
        let cred: &mock::Cred = entry.as_any().downcast_ref().unwrap();

        cred.set_error(Error::BadEncoding(b"s3cr3t\xff".to_vec()));
        let message = keychain.get(&key).unwrap_err().to_string();
        assert_eq!(
            message,
            "secret `api_key` of the collection: the keychain value is not UTF-8 text"
        );

        cred.set_error(Error::NoStorageAccess("the keychain is locked".into()));
        assert_eq!(
            keychain
                .set(&key, &Sensitive::new("s3cr3t"))
                .unwrap_err()
                .to_string(),
            "secret `api_key` of the collection: Couldn't access platform storage: \
             the keychain is locked"
        );
        // A value that is not UTF-8, written by another program.
        entry.set_secret(b"s3cr3t\xff").unwrap();
        let message = keychain.get(&key).unwrap_err().to_string();
        assert!(!message.contains("s3cr3t"), "{message}");
    }

    #[test]
    fn a_store_that_does_not_open_fails_every_call() {
        let keychain = OsKeychain {
            open: || Err(Error::NoStorageAccess("no Secret Service".into())),
            store: OnceLock::new(),
        };
        let id = id();
        let key = SecretKey {
            collection: &id,
            environment: None,
            name: "api_key",
        };
        let message = "Couldn't access platform storage: no Secret Service";
        assert_eq!(keychain.get(&key).unwrap_err().to_string(), message);
        assert_eq!(keychain.delete(&key).unwrap_err().to_string(), message);
    }

    /// The real keychain of this machine. Run by hand:
    /// `cargo test -p kerux-storage -- --ignored os_keychain`.
    /// It writes one entry under a random collection id and removes it.
    #[test]
    #[ignore = "uses the OS keychain"]
    fn os_keychain_set_get_and_delete() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let id = CollectionId::try_from(format!(
            "00000000-0000-4000-8000-{:012x}",
            nanos & 0xffff_ffff_ffff
        ))
        .unwrap();
        let key = SecretKey {
            collection: &id,
            environment: Some("test"),
            name: "os_keychain",
        };
        let keychain = OsKeychain::new();
        assert_eq!(keychain.get(&key).unwrap(), None);
        keychain.set(&key, &Sensitive::new("s3cr3t ✓")).unwrap();
        let read = keychain.get(&key);
        let deleted = keychain.delete(&key);
        assert_eq!(read.unwrap().unwrap().expose(), "s3cr3t ✓");
        assert!(deleted.unwrap());
        assert_eq!(keychain.get(&key).unwrap(), None);
    }
}
