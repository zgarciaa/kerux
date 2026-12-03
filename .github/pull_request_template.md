<!--
Title: a Conventional Commit, e.g. "feat(core): add folder variables".
PRs are merged with rebase: every commit lands on main as it is, so each one
should follow Conventional Commits and stand on its own. See CONTRIBUTING.md.
-->

## What and why

<!-- What changes, and why. Link the issue (Closes #123) or the milestone file. -->

## How it was tested

<!-- Commands run, platforms (Windows, Linux X11/Wayland, macOS), manual checks. -->

## Checklist

- [ ] `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`, `cargo xtask arch-check` and `cargo deny check` pass locally
- [ ] Commits follow Conventional Commits (scope = crate name), one logical change each
- [ ] If the change can affect the budget: `cargo xtask perf-bench` numbers before and after are below
- [ ] No new dependency, or it was agreed in an issue first
- [ ] Docs, the format spec or the milestone file are updated where needed
- [ ] No secrets in code, fixtures, logs or test output

## Measurements

<!-- perf-bench output, if the budget is affected. Delete otherwise. -->
