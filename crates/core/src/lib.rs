//! The Kerux engine: collection model, variables and environments, the run
//! loop, asserts and the view models the GUI renders.
//!
//! It defines the `HttpClient`, `ScriptEngine` and `Storage` traits and
//! depends on no implementation crate and no UI crate; `cargo xtask
//! arch-check` enforces that rule.

pub mod http;
pub mod model;
pub mod storage;
pub mod vars;
pub mod view;

pub use http::{
    Canceller, HttpClient, HttpError, MAX_BODY_BYTES, PreparedRequest, RequestHandle, Response,
};
pub use storage::{OpenError, Storage};
