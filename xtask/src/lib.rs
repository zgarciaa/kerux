//! The parts of xtask that tests use: `server` is the local HTTP server
//! (`cargo xtask bench-server`) of perf-bench and of the tests that need one.
//! Workspace crates take it as a dev-dependency only.

pub mod server;
