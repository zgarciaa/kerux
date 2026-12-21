# Phase 2 — GUI MVP → v0.1

Proposed 2026-12-01. Scope, budget and the other phases are in the
[roadmap](../ROADMAP.md). Estimate: 3–5 weeks part-time (re-estimated at Gate 1; was 8–10).

The desktop app on top of Phase 1's engine: the collection tree with
editing, a request editor with tabs (params, headers, body with
highlighting, auth), environments, a virtualized response viewer (formatted
and foldable JSON, headers, cookies, timings, size), the history, import
from the GUI and copy as cURL, light and dark themes, keyboard shortcuts and
a command palette, then the v0.1 release with `cargo-dist` and the
measurements in the README. *Gate 2: at least 5 people outside the project use
v0.1 for 2 weeks, and their feedback decides the order of Phases 3 and 4
([Q17](../open-questions.md#q17)).*

## Scope

The GUI holds no logic of its own: every command goes through the `core`
API from Phase 1 (rule 3 of the roadmap). View models that are not drawing
(the tree's expand state, URL ↔ params sync, the JSON fold index) live in
`core` with unit tests; `gui` renders them and has GPUI tests for wiring.

Needs Gate 1 passed (GPUI kept, or the iced redo done) and Phase 1's exit.

Out of scope: scripts, OAuth2, client certificates (Phase 3); other
protocols (Phase 4); plugins, OpenAPI, mocks (Phase 5); configurable
keybindings (the table is fixed in v0.1); search inside a response.

## Milestones

| # | Milestone | Size | Area | Status |
|---|---|---|---|---|
| 1 | Phase 2 design (these documents) | S | docs | Proposed 2026-12-01 |
| 2 | [Measurement first](m02-measurement.md) | M | gui | Done 2026-12-08 |
| 3 | [App shell and themes](m03-app-shell.md) | M | gui | Done 2026-12-08 |
| 4 | [Collection tree](m04-tree.md) | M | gui, core | Done 2026-12-15 |
| 5 | [Editing the tree](m05-tree-edit.md) | M | gui | Done 2026-12-15 |
| 6 | [Request editor: URL, params, headers](m06-request-editor.md) | M | gui, core | Done 2026-12-16 |
| 7 | [Body editor](m07-body-editor.md) | M | gui | In progress (WSLg pending) |
| 8 | [Auth tab](m08-auth-tab.md) | S | gui, core | In progress (WSLg pending) |
| 9 | [Environments](m09-environments.md) | M | gui, core | Proposed |
| 10 | [Send, status and response tabs](m10-send-response.md) | M | gui | Proposed |
| 11 | [JSON viewer with folding](m11-json-viewer.md) | M | gui, core | Proposed |
| 12 | [History panel](m12-history.md) | S | gui | Proposed |
| 13 | [Import and copy as cURL](m13-import-export.md) | S | gui | Proposed |
| 14 | [Shortcuts and command palette](m14-palette.md) | M | gui | Proposed |
| 15 | [Packaging with cargo-dist](m15-packaging.md) | M | — | Proposed |
| 16 | [Gate round and v0.1](m16-gate.md) | S | — | Proposed |

Dependencies: 3 → 4 → 5; 3 → 6 → 7, 8; 6 → 9; 6 → 10 → 11; 10 → 12;
6 → 13; 3 → 14 (its entries grow as the other milestones land); all → 15
→ 16. Critical path: 2 → 3 → 4 → 6 → 10 → 11 → 15 → 16.

## Keybindings

Fixed table in `crates/gui/src/keymap.rs` (configurable later). `Mod` is
Ctrl on Windows and Linux, Cmd on macOS.

| Action | Keys | Milestone |
|---|---|---|
| Send / cancel | Mod+Enter / Esc | 10 |
| Save request | Mod+S | 6 |
| New request | Mod+N | 5 |
| Close tab | Mod+W | 3 |
| Rename in the tree | F2 | 5 |
| Delete in the tree (asks first) | Delete; Cmd+Backspace on macOS | 5 |
| Focus URL | Mod+L | 6 |
| Switch environment | Mod+E | 9 |
| Command palette | Mod+Shift+P | 14 |
| Quick open a request | Mod+P | 14 |

## Budget

The roadmap budget applies in full from this phase on:

| Scenario | Target |
|---|---|
| Idle, 1 window, 1 collection open | ≤ 60 MB private, RSS recorded ([Q5](../open-questions.md#q5), [Gate 1](../phase-0/m08-gate.md)) |
| 10 MB JSON response in the viewer | ≤ 150 MB RSS |
| Cold start to a usable window, with the last collection reopened | < 300 ms |
| Typing in the body editor | < 16 ms key → frame, p95 |
| Release GUI binary | < 40 MB |
| Longest frame while folding, scrolling or loading | < 16 ms |
| History panel with 10k entries | recorded |

## Gate criteria

- `cargo xtask perf-bench` on Windows and WSLg (and macOS if available):
  every row of the budget above.
- GPUI tests for every milestone's wiring; `cargo test --workspace`,
  clippy, fmt, deny and arch-check green on the three runners.
- Theme tokens pass the WCAG contrast tests (both themes).
- `cargo xtask screenshot` captures of each screen in both themes at 100 %
  and 150 %, reviewed (macOS by hand; [Q27](../open-questions.md#q27)).
- `cargo-dist` release on tag `v0.1.0` with artifacts for Windows, Linux and
  macOS; measurements published in the README.
- Gate 2: at least 5 outside people use v0.1 for 2 weeks; their feedback is
  summarized in the gate's results ([Q17](../open-questions.md#q17)).

Results of the gate round: [milestone 16](m16-gate.md).
