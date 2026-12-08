# Phase 2, milestone 2 — Measurement first

[Phase 2](README.md) · Done 2026-12-08 · Labels: `area:gui`

## Goal

The Phase 2 scenarios exist and have a baseline before the features land.
Done when `perf-bench --scenario collection | typing | history` run to the
end on today's build (ops not answered yet are `skipped`) and the baseline
of idle, `startup`, `large-json` and `size` on the Phase 0 window is in
*Results*.

## Design

- `collection`: `xtask` generates a collection (500 requests in 3
  folder levels, [Q5](../open-questions.md#q5)),
  `bench:open <path>`, idle sample after 30 s.
- `typing`: a 1 MB JSON body in the editor; `bench:type <text>` injects 200
  keystrokes through GPUI's input path; the app records key-event → present
  per keystroke and acks with p50 / p95 / max.
- `history`: 10k entries written into a scenario database; `bench:history`
  opens the panel and acks with the time to the first page and the RSS
  added; closing it returns the memory (recorded).
- `startup` reopens the last collection, so the start budget includes it.

## Results

Done 2026-12-08, in one session.

`perf-bench --scenario collection`, `typing` and `history` run to the end
on Windows and on WSLg (Wayland and X11). The app answers none of their ops
yet, so every line is `skipped` and the run exits 0. The app did not change.

**Baseline** of the Phase 0 window (release build, MiB):

| Scenario | Budget | Windows 11 | WSLg Wayland | WSLg X11 |
|---|---|---|---|---|
| Idle private, 30 s, no collection | ≤ 60 | 16.5 | **153.6 (over)** | **159.3 (over)** |
| Idle RSS | — | 85.7 | 167.3 | 163.4 |
| First frame, median of 20, no collection | < 300 ms | **313.5 ms (over)** | 152.5 ms | 155.5 ms |
| First frame, max of 20 | — | 357 ms | 194 ms | 171 ms |
| RSS, 10 MB JSON shown | ≤ 150 | 96.2 | **193.8 (over)** | **190.4 (over)** |
| Longest frame, Send to formatted | < 16 ms | 4.5 ms | 3.2 ms | 3.1 ms |
| Longest frame, scrolling to the end | < 16 ms | 2.6 ms | 1.5 ms | 1.5 ms |
| GUI binary | < 40 | 25.2 | 35.1 | 35.1 |

WSLg still has no hardware Vulkan driver (no `dzn` ICD): its memory is the
software renderer's, as at [Gate 1](../phase-0/m08-gate.md), and the numbers
are the same as then.

**Windows startup is over budget before any feature lands.** Five more
rounds of 20 launches gave 315 to 333 ms. Gate 1 had re-measured 276 ms, so
its binary (`35b8721`) was built again and run in turns with today's:

| | Round 1 | Round 2 | Round 3 |
|---|---|---|---|
| Today | 319 ms | 315 ms | 317.5 ms |
| Gate 1 | 311.5 ms | 334 ms | 344.5 ms |

The code did not get slower: the same binary is slower on the machine today
(plugged in, high-performance plan, 9 % CPU load after the runs). Why is not
known. Startup has no margin on this machine, and
[milestone 4](m04-tree.md) adds the reopened collection to it.

**For the milestones that answer the ops.** The ops and their fields are
listed in `xtask/src/perf/screens.rs`.

| Milestone | Ops |
|---|---|
| [3](m03-app-shell.md) | none, but in bench mode settings and state go in `KERUX_BENCH_DATA` |
| [4](m04-tree.md) | `open`, `reopened`, `scroll-tree` |
| [7](m07-body-editor.md) | `body`, `type` |
| [12](m12-history.md) | `history`, `history-close`; reads `history.db` in `KERUX_BENCH_DATA` |

**Changes from the design.**

- **A data folder per scenario**: perf-bench sets `KERUX_BENCH_DATA` to an
  empty folder in `<target>/perf/`, so that a run never reads or changes the
  user's settings and history.
- **`startup`** counts up to the later of the first usable frame and the
  frame that shows the reopened collection. The warm-up launch opens it.
- **`collection`** also measures the longest frame while opening and while
  scrolling the tree, which milestone 4 asks for, and idle memory with
  `examples/basic` (Q5).
- **`typing`** loads the body with an op of its own, `body <file>`.
- **`history`**: the xtask times the first page and samples the memory, as
  in the other scenarios; the app only acks.
- An answer with the wrong number of requests, bytes or keys fails the run.
