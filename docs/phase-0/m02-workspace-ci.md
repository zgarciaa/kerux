# Phase 0, milestone 2 — Workspace, licenses and CI

[Phase 0](README.md) · Proposed · Labels: `area:core` `area:cli` `area:gui`
`area:http` `area:storage` `area:import`

## Goal

The Cargo workspace with the seven crates of the
[roadmap](../ROADMAP.md#architecture-cargo-workspace) and `xtask`, the
licenses, a README, and CI on Windows, Linux and macOS. Done when:

- `cargo build --workspace`, `cargo test --workspace`, `cargo clippy
  --workspace --all-targets -- -D warnings`, `cargo fmt --check` and
  `cargo deny check` pass on the three runners.
- `cargo xtask arch-check` passes on `main` and fails, naming the offending
  edge, on a test fixture where `kerux-core` depends on `reqwest` or
  `gpui` (unit test in `xtask`).
- `cargo deny check` fails if `openssl-sys` enters the tree (ban in
  `deny.toml`).
- `LICENSE-MIT`, `LICENSE-APACHE` and the README's license section are in
  place.

## Design

- Packages are `kerux-<crate>`; the CLI binary is `kerux` and the desktop
  binary `kerux-gui` ([Q1](../open-questions.md#q1)). `publish = false`,
  edition 2024, resolver 3, versions in `[workspace.dependencies]`, as in
  brizna.
- `[profile.release]`: `lto = "fat"`, `codegen-units = 1`, `strip =
  "symbols"`. Panics stay `unwind`: a panic inside a request task is caught at
  the engine boundary and reported instead of closing the window.
  `[profile.profiling]` inherits release with line tables (brizna's).
- No `target-cpu=native` in `.cargo/config.toml`: the binaries are measured
  in CI and distributed. The `xtask` alias is brizna's.
- `arch-check` reads `cargo metadata` and checks the rule of the roadmap:
  `core`'s normal dependencies contain no `kerux-*` crate and none of
  `gpui`, `gpui-component`, `iced`, `reqwest`, `hyper`, `tokio`,
  `rusqlite`, `keyring`, `rquickjs`, `boa_engine`; implementation crates do
  not depend on each other.
- CI (GitHub Actions): matrix `windows-latest`, `ubuntu-latest`,
  `macos-latest`; jobs fmt, clippy, test, deny, arch-check;
  `Swatinem/rust-cache`. The Ubuntu job installs GPUI's system packages
  (taken from Zed's `script/linux`). While the repo is private, macOS
  minutes cost 10×: run macOS on pushes to `main` and nightly, not on every
  PR. The repo stays private until Gate 1 and goes public before v0.1, when
  every job runs on every PR ([Q19](../open-questions.md#q19)).
- CI needs the GitHub repo; until it exists the jobs are run locally on
  Windows and in WSL. Creating the repo is a separate decision.
- `.gitattributes`: LF everywhere (collection fixtures and golden files are
  compared byte for byte on Windows too).

## Results

_Pending._
