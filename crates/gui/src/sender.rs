//! What a tab sends its request through: the HTTP client, the secrets and
//! the history. One for the window; every tab has a clone.

use std::fmt;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use kerux_core::history::{DEFAULT_MAX_ENTRIES, Entry};
use kerux_core::model::Request;
use kerux_core::vars::{Keychain, SecretChain};
use kerux_core::{
    History, HistoryError, HttpClient, NotSent, PreparedRequest, SendOptions, SendPlace,
};
use kerux_storage::SqliteHistory;

#[derive(Clone)]
pub(crate) struct Sender {
    pub(crate) client: Arc<dyn HttpClient>,
    pub(crate) keychain: Arc<dyn Keychain>,
    pub(crate) history: Arc<Recorder>,
    /// The timeout and the redirects of every request; the cookie jar is
    /// the [`SendPlace`]'s.
    pub(crate) options: SendOptions,
}

impl Sender {
    pub(crate) fn new(
        client: Arc<dyn HttpClient>,
        keychain: Arc<dyn Keychain>,
        history: Recorder,
    ) -> Self {
        Sender {
            client,
            keychain,
            history: Arc::new(history),
            options: SendOptions::default(),
        }
    }

    /// Resolves the variables and secrets of `request`. The keychain can
    /// take long, or ask the user: not for the UI thread.
    pub(crate) fn prepare(
        &self,
        place: &SendPlace,
        request: Request,
    ) -> Result<PreparedRequest, NotSent> {
        let secrets = SecretChain::new(&*self.keychain);
        place.prepare(request, &secrets, self.options.clone())
    }
}

/// The history, opened when the first request is recorded: an app that sends
/// nothing pays neither the time nor the memory of SQLite.
#[derive(Default)]
pub(crate) struct Recorder {
    /// The database; `None`: nothing is recorded.
    path: Option<PathBuf>,
    open: Mutex<Option<Arc<SqliteHistory>>>,
}

impl fmt::Debug for Recorder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Recorder").field(&self.path).finish()
    }
}

impl Recorder {
    /// Records in the database at `path`.
    pub(crate) fn at(path: Option<PathBuf>) -> Self {
        Recorder {
            path,
            open: Mutex::default(),
        }
    }

    /// Adds `entry` and waits until it is stored: not for the UI thread. A
    /// database that did not open is tried again by the next entry.
    pub(crate) fn record(&self, entry: Entry) -> Result<(), HistoryError> {
        let Some(path) = &self.path else {
            return Ok(());
        };
        let history = {
            let mut open = self.open.lock().unwrap();
            match &*open {
                Some(history) => history.clone(),
                None => open
                    .insert(Arc::new(SqliteHistory::open(path, DEFAULT_MAX_ENTRIES)?))
                    .clone(),
            }
        };
        history.record(entry);
        history.flush()
    }
}

#[cfg(test)]
impl Sender {
    /// Through `client`, with no secrets and no history.
    pub(crate) fn for_tests(client: Arc<dyn HttpClient>) -> Self {
        use kerux_core::model::Sensitive;
        use kerux_core::vars::{KeychainError, SecretKey};

        struct Empty;
        impl Keychain for Empty {
            fn get(&self, _: &SecretKey<'_>) -> Result<Option<Sensitive>, KeychainError> {
                Ok(None)
            }
            fn set(&self, _: &SecretKey<'_>, _: &Sensitive) -> Result<(), KeychainError> {
                Ok(())
            }
            fn delete(&self, _: &SecretKey<'_>) -> Result<bool, KeychainError> {
                Ok(false)
            }
        }
        Sender::new(client, Arc::new(Empty), Recorder::default())
    }
}
