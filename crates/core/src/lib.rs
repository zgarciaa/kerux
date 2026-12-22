//! The Kerux engine: collection model, variables and environments, the run
//! loop, asserts and the view models the GUI renders.
//!
//! It defines the `HttpClient`, `ScriptEngine`, `Storage` and `History`
//! traits and depends on no implementation crate and no UI crate; `cargo xtask
//! arch-check` enforces that rule. The [`commands`] that change a
//! collection live here too, so the GUI and the CLI share them.

pub mod app;
pub mod asserts;
pub mod commands;
pub mod cookie;
pub mod history;
pub mod http;
pub mod model;
pub mod new_collection;
pub mod prepare;
mod redact;
pub mod run;
pub mod send;
pub mod slug;
pub mod storage;
pub mod vars;
pub mod view;

pub use commands::{CommandError, Commands, EditedVariables, VariablesFile, VariablesPlace};
pub use cookie::{Cookie, CookieJar, CookieUrl};
pub use history::{History, HistoryError};
pub use http::{
    BodyChunk, Canceller, DEFAULT_MAX_REDIRECTS, DEFAULT_TIMEOUT, HttpClient, HttpError,
    HttpErrorKind, MAX_BODY_BYTES, PreparedRequest, Redaction, Redirects, RequestBody,
    RequestHandle, Response, ResponseSize, SendOptions, Timings,
};
pub use new_collection::{NewCollection, NewFolder, NewItem, PossibleSecrets};
pub use prepare::{prepare, prepare_request};
pub use run::{Run, RunError, RunOptions};
pub use send::{NotSent, SendPlace};
pub use storage::{Expect, FileRef, OpenError, Storage, Trash, WriteError};
