//! `Storage` for `kerux-core`: collection files, keychain references and the
//! SQLite history.
//!
//! [`FolderStorage`] reads a collection folder of spec v1
//! ([docs/collection-format.md](../../../docs/collection-format.md)) into the
//! model, and writes it back. Every file is parsed on its own: one that does
//! not load becomes a broken entry with its path, line and column, and the
//! rest of the collection loads. Files the spec does not name are ignored.
//!
//! Writes edit the file on disk with `toml_edit` instead of re-serializing
//! it, so comments and the user's layout survive and a one-value change is
//! a one-line diff; they are atomic, and refuse to overwrite a file that
//! changed since it was loaded. [`Permanent`] deletes for good.
//!
//! [`OsKeychain`] keeps secret values in the OS keychain. [`SqliteHistory`]
//! keeps what was sent, in the user's data folder ([`history_path`]).
//! [`AppFiles`] keeps the desktop app's settings and window state in the
//! user's config folder ([`config_dir`]). With the `watch` feature,
//! `Watcher` reports changes made to a collection folder outside the app;
//! with `os-trash`, `OsTrash` deletes to the OS trash.

mod app_files;
mod atomic;
mod edit;
mod folder;
mod history;
mod keychain;
#[cfg(feature = "os-trash")]
mod os_trash;
mod render;
#[cfg(feature = "watch")]
mod watch;
mod write;

pub use app_files::{AppFileError, AppFiles, config_dir};
pub use folder::FolderStorage;
pub use history::{SqliteHistory, history_path};
pub use keychain::{OsKeychain, SERVICE as KEYCHAIN_SERVICE, entry_user};
#[cfg(feature = "os-trash")]
pub use os_trash::OsTrash;
#[cfg(feature = "watch")]
pub use watch::Watcher;
pub use write::Permanent;
