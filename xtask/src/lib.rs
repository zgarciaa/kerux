//! The parts of xtask that tests use: `server` is the local HTTP server
//! (`cargo xtask bench-server`) of perf-bench and of the tests that need one;
//! `fixtures` generates the large inputs perf-bench measures; `own_memory`
//! reads the calling process's RSS. Workspace crates take it as a
//! dev-dependency only.

pub mod fixtures;
pub mod own_memory;
pub mod server;
