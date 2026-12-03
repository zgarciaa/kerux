# Contributing to Kerux

Thanks for your interest. Kerux is early: there are no releases before v0.1,
and the plan, the budget and the open decisions are in
[docs/ROADMAP.md](docs/ROADMAP.md) and
[docs/open-questions.md](docs/open-questions.md). Read them before proposing
a large change; an issue first saves work on both sides.

## How changes land

- `main` is the only long-lived branch. It is protected: no force pushes, no
  deletion, and every change goes through a pull request with green CI.
- Work on a branch in your fork (`feat/json-folding`, `fix/cancel-race`) and
  open a pull request against `main`.
- Pull requests are merged with **rebase**, so every commit of the branch
  lands on `main` as it is. Clean up the branch before review (squash fixups,
  reword) so that each commit stands on its own.
- History stays linear: rebase on `main` instead of merging it into your
  branch.

## Commits

[Conventional Commits](https://www.conventionalcommits.org/), one logical
change per commit:

```
feat(core): add variable inheritance for folders
fix(http): keep the body cap when the server lies about Content-Length
perf(gui): skip layout of off-screen response lines
test(storage): round-trip a collection with secret references
docs: record phase 1 milestone 3 results
ci: cache the WSL toolchain
chore: bump cargo-deny config
```

- Types: `feat`, `fix`, `perf`, `refactor`, `test`, `docs`, `ci`, `chore`.
- The scope is the crate name without the `kerux-` prefix: `core`, `http`,
  `script`, `storage`, `import`, `cli`, `gui`, `xtask`. Changes that are not
  in one crate (docs, CI, workspace files) go without a scope.
- Subject in the imperative, lower case, no trailing period, under about
  72 characters. The body explains why, when the subject does not.
- Everything (code, comments, identifiers, docs, commit messages) is in
  English.

## Before you open a pull request

Run what CI runs:

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo xtask arch-check
cargo deny check          # needs cargo-deny
```

And, depending on the change:

- **Anything that can affect the budget** (GUI views, the response viewer,
  the engine thread, the tokio runtime, dependencies, build profiles):
  measure with `cargo xtask perf-bench` and the relevant `--scenario`, and
  paste the numbers before and after in the pull request. The
  [budget](docs/ROADMAP.md#budget-a-requirement-not-a-goal) is a
  requirement, not a goal.
- **A new dependency:** open an issue first. Dependencies are added only
  after discussion; OpenSSL is not allowed (rustls only), and `cargo deny`
  enforces licenses and bans.
- **The collection format:** the spec in
  [docs/collection-format.md](docs/collection-format.md) changes first, then
  golden files, then code; round trips are byte-identical.
- **Tests that need a server** use `cargo xtask bench-server` on localhost,
  never an external host.

## Rules the code follows

- All logic lives in `crates/core`; `gui` and `cli` stay thin. `core`
  depends on no implementation crate and no UI crate (`arch-check`).
- The UI thread never blocks: network, scripts, parsing and file I/O run on
  the engine thread or GPUI's background executor.
- Large responses are virtualized; nothing lays out a whole response.
- Secrets never reach collection files, logs or history.
- No accounts, no telemetry, no network calls of the app's own.
- GPUI and gpui-component are pinned to an exact version; a bump is its own
  pull request with notes in [docs/gpui-notes.md](docs/gpui-notes.md).
- Files use LF line endings (`.gitattributes`).

## Reporting bugs and security issues

Bugs and feature requests: [open an issue](https://github.com/zgarciaa/kerux/issues/new/choose).
Security vulnerabilities: privately, as described in
[SECURITY.md](SECURITY.md), never in a public issue.

This project follows a [code of conduct](CODE_OF_CONDUCT.md).

## License

Unless you explicitly state otherwise, any contribution intentionally
submitted for inclusion in the work by you, as defined in the Apache-2.0
license, shall be dual licensed under the MIT and Apache-2.0 licenses,
without any additional terms or conditions.
