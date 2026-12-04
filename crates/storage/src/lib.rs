//! `Storage` for `kerux-core`: collection files, keychain references and the
//! SQLite history.
//!
//! [`FolderStorage`] reads a collection folder of spec v1
//! ([docs/collection-format.md](../../../docs/collection-format.md)) into the
//! model. Every file is parsed on its own: one that does not load becomes a
//! broken entry with its path, line and column, and the rest of the
//! collection loads. Files the spec does not name are ignored.

mod folder;

pub use folder::FolderStorage;
