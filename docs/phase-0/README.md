# Phase 0 — Feasibility spike

Proposed 2026-12-01. Scope, budget and the other phases are in the
[roadmap](../ROADMAP.md). Estimate: 2–3 weeks part-time.

Prove that GPUI + gpui-component can carry the app inside the budget before
anything is built on top of it: a window with a URL bar, a Send button and a
response viewer; a tokio runtime on its own thread with a cancellable request
whose result comes back to the UI; a 10 MB JSON response that opens without
freezing the UI; measurement from day one; and the collection file format
decided and written down. *Gate 1: ≤ 60 MB idle, < 300 ms cold start, a
cancellable request working. If it fails, the UI moves to iced 0.14 before
Phase 2's GUI work.*

## Scope

What stays after the phase: the workspace, the CI, `cargo xtask perf-bench`
and `arch-check`, the `HttpClient` trait and the async bridge, the response
line index and the format spec. The window itself is throwaway; Phase 2
rebuilds it.

Measured on Windows (native) and Linux (WSLg: Wayland, and X11 with
`WAYLAND_DISPLAY` unset). macOS builds and runs the tests in CI only
([Q4](../open-questions.md#q4)).

Each milestone's *Results* records its real duration, which re-estimates
Phases 1 and 2 at the gate ([Q26](../open-questions.md#q26)). Phase 1 can
start once milestones 5 and 7 are done, before the gate
([Q3](../open-questions.md#q3)).

Out of scope: collections in the UI, environments, auth, storage, the CLI.

## Milestones

| # | Milestone | Size | Area | Status |
|---|---|---|---|---|
| 1 | Phase 0 design (these documents) | S | docs | Done 2026-12-01 |
| 2 | [Workspace, licenses and CI](m02-workspace-ci.md) | M | all | Done 2026-12-02 (macOS CI pending) |
| 3 | [GPUI window](m03-window.md) | M | gui | Done 2026-12-02 |
| 4 | [Measurement first](m04-measurement.md) | M | xtask | Done 2026-12-02 |
| 5 | [Async bridge and cancellation](m05-async-bridge.md) | M | core, http, gui | Done 2026-12-03 |
| 6 | [Large response viewer](m06-large-response.md) | M | core, gui | Done 2026-12-03 |
| 7 | [Collection format decision](m07-collection-format.md) | M | core, storage | Done 2026-12-03 (TOML) |
| 8 | [Gate round](m08-gate.md) | S | — | Done 2026-12-03: GPUI stays (macOS CI pending) |

Milestones 2 → 3 → 4 → 5 → 6 → 8 depend on each other (the critical path).
Milestone 7 only needs 2 and runs in parallel with 3–6; it blocks Phase 1,
not the gate.

## Budget

The rows of the [roadmap budget](../ROADMAP.md#budget-a-requirement-not-a-goal)
measured in this phase:

| Scenario | Target |
|---|---|
| Idle, 1 window (no collection yet) | ≤ 60 MB RSS |
| 10 MB JSON response in the viewer | ≤ 150 MB RSS |
| Cold start to a usable window | < 300 ms, median of 20 launches |
| Release binary (GUI) | < 40 MB |
| Longest frame while a request runs, is cancelled, or a 10 MB response loads and scrolls | < 16 ms ([Q9](../open-questions.md#q9)) |

## Gate criteria

- `cargo xtask perf-bench` on Windows and on WSLg (Wayland and X11): idle
  ≤ 60 MB RSS, first usable frame < 300 ms (median of 20), binary < 40 MB.
- `--scenario large-json`: ≤ 150 MB RSS with the viewer showing the
  response; longest frame < 16 ms from Send until it is formatted and while
  scrolling to the end.
- `--scenario cancel`: a request to a server that never answers is cancelled
  and the UI shows it within 50 ms; longest frame < 16 ms throughout.
- `cargo test --workspace`, `cargo clippy --workspace --all-targets
  -- -D warnings`, `cargo fmt --check`, `cargo deny check` and `cargo xtask
  arch-check` green on the Windows, Linux and macOS CI runners.
- `docs/collection-format.md` v1 and `docs/adr/0001-collection-format.md`
  merged.
- The decision is written in [milestone 8](m08-gate.md): GPUI stays (rev
  recorded) or the UI moves to iced.

Results of the gate round: [milestone 8](m08-gate.md). Gate 1 did not pass
as written (idle RSS over on every platform, Windows startup over on a
loaded machine, 276 ms when re-measured); the
owner kept GPUI and moved the idle line from RSS to private memory, after
measuring where the RSS goes and what iced 0.14 uses.
