# Phase 0, milestone 2 — Workspace, licenses and CI

[Phase 0](README.md) · Done 2026-12-02 (macOS pending) · Labels: `area:core`
`area:cli` `area:gui` `area:http` `area:storage` `area:import`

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
  minutes cost 10×: run macOS on pushes to `main` and on manual runs, not on
  every PR, in its own workflow so it never blocks CI, and no nightly
  schedule (changed 2026-12-02, see *Results*; manual runs only since
  milestone 3).
  The repo stays private until Gate 1 and goes public before v0.1, when
  every job runs on every PR ([Q19](../open-questions.md#q19)).
- CI needs the GitHub repo; until it exists the jobs are run locally on
  Windows and in WSL. Creating the repo is a separate decision.
- `.gitattributes`: LF everywhere (collection fixtures and golden files are
  compared byte for byte on Windows too).

## Results

Done on 2026-12-02, in one session, except for macOS: CI is green on the
GitHub runners for Windows, Ubuntu and `deny`, but the macOS job has not run
yet (see below).

**First CI run** ([46913929910](https://github.com/zgarciaa/kerux/actions/runs/46913929910),
push of `5fe82d4`): `check (windows-latest)` 48 s, `check (ubuntu-latest)`
48 s, `deny` 34 s, all green. `check (macos-latest)` was cancelled twice
(the run and one re-run) after 15 minutes in the queue with "The job was not
acquired by Runner of type hosted even after multiple attempts" and GitHub's
note on capacity constraints for macOS arm64 runners; it never started. The
Actions minutes were checked first: the account is on the free plan (2,000
minutes a month), December had used none, and November's 2,144 Linux minutes
came from other repos.

**Checked**, on Windows 11 (Rust 1.100.0) and WSL Ubuntu (Rust 1.100.1,
gcc 15.2): `cargo build --workspace` with no warnings, `cargo fmt --all
--check`, `cargo clippy --workspace --all-targets --locked -- -D warnings`,
`cargo test --workspace --locked` (10 tests, all in `xtask`), `cargo xtask
arch-check` and `cargo deny check` all pass. The `release` and `profiling`
profiles build; the stub binaries are 112 KB.

**The failure cases**, run on a scratch copy of the workspace with
`openssl-sys` and `tokio` added to `kerux-core`:

```
arch-check: kerux-core -> tokio: kerux-core must not depend on a kerux-* crate or a UI/implementation crate
arch-check: 1 violation(s)                                      (exit 1)
error[banned]: crate 'openssl-sys = 0.9.118' is explicitly banned  (exit 2)
```

The unit tests in `xtask/src/arch.rs` cover `kerux-core` → `reqwest`,
`gpui`, every banned crate, a `kerux-*` crate, a transitive chain
(`kerux-core -> some-helper -> tokio`), two implementation crates that depend
on each other, dev-dependencies (allowed), and metadata missing `kerux-core`
or the resolve graph.

**Decisions and deviations from the design:**

- `xtask` depends on `serde_json` to read `cargo metadata`. The owner
  approved it on 2026-12-02 over `cargo_metadata` (more crates) and parsing
  `cargo tree` text. It is the only external crate in the workspace.
- `arch-check` checks more than the design asks: it walks `kerux-core`'s
  normal dependencies transitively, across all platforms and with resolved
  features, and reports each forbidden crate through its shortest chain.
  Dev-dependencies are not checked. For implementation crates it checks
  direct edges to any `kerux-*` crate other than `kerux-core`.
- The crates have no path dependencies on one another yet. Cargo 1.100
  warns about unused dependencies and unused workspace dependencies, so each
  edge (`http` → `core`, `gui` → `http`, …) and its
  `[workspace.dependencies]` entry is added with the first code that uses
  it, starting in milestone 5. Until then the rule on real edges is covered
  by the unit tests, which model the full layout.
- CI runs one job per OS with fmt, clippy, test and arch-check as steps, so
  the cache is restored once instead of five times. `deny` is a single Linux
  job: `cargo-deny-action` is a Linux container, and cargo-deny checks every
  target from one host. The steps live in a reusable workflow
  (`check.yml`) called by `ci.yml` (Windows and Ubuntu) and `ci-macos.yml`.
- macOS is a separate workflow, `CI macOS`, on pushes to `main` and manual
  runs only (owner, 2026-12-02). After the two runs that got no runner, it
  must not block CI: `continue-on-error` is not enough, because a job that
  never gets a runner ends cancelled and still marks the run as failed. The
  m02 criterion for macOS stays open until `CI macOS` passes once.
  Changed in [milestone 3](m03-window.md) (owner, 2026-12-02): with GPUI in
  the build a run costs far more, so `CI macOS` runs by hand only; it is
  started once to close this criterion and again before Gate 1.
- No nightly schedule while the repo is private (owner, 2026-12-02): the free plan's Actions minutes are limited. With empty crates every
  job takes under a minute, so a push to `main` costs about 14 billed
  minutes (Windows 1 min at 2×, two Linux jobs, macOS 1 min at 10×); a
  nightly run would add some 420 a month for no change. Reconsider when the
  repo goes public (Q19).
- `deny.toml` bans `native-tls` besides `openssl` and `openssl-sys`
  ("rustls only"). `allow-git` is empty; GPUI's repo was to go there in
  milestone 3, which took GPUI from crates.io instead, so it stays empty.
- The GPUI system packages in the Ubuntu job come from Zed's `script/linux`,
  without what only Zed needs (libssl, libgit2, sqlite, libva, musl,
  webrtc's toolchain). They are untested until GPUI enters the tree in
  milestone 3.
- Workspace version `0.0.0` (there are no releases before v0.1, Q18);
  `rust-version = "1.85"`, the first release with edition 2024. The license
  holder is "The Kerux contributors"; `LICENSE-APACHE` is the text from
  apache.org.
- Tooling installed for this milestone: cargo-deny 0.22.2 on Windows and in
  WSL; rustup, `build-essential` and `pkg-config` in WSL Ubuntu.
