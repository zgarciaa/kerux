# Phase 0, milestone 6 — Large response viewer

[Phase 0](README.md) · Proposed · Labels: `area:core` `area:gui`

## Goal

A 10 MB JSON response opens formatted, without freezing the UI and within its
memory budget. Done when:

- `perf-bench --scenario large-json` (`bench:send <url>/json/10485760`, wait
  for the `formatted` ack, `bench:scroll-end`, `bench:stats`): ≤ 150 MB RSS
  with the viewer showing the response; longest frame < 16 ms from Send to
  the end of the scroll; time to the first visible lines and to fully
  formatted recorded.
- Unit tests in `core` for the line index: pretty-printing across chunk
  boundaries, strings with escaped quotes and newlines, deep nesting without
  recursion (no stack overflow at 100k levels), invalid JSON falling back to
  raw lines.
- Closing the response returns its memory: RSS within 10 MB of the value
  before Send (recorded; it becomes a budget row only if the gate round
  agrees).

## Design

- The body is kept once, as bytes. Formatting runs on GPUI's background
  executor and produces a line index (`u32` offset and indent depth per
  line) instead of a second, pretty-printed `String`; a visible line is
  rendered from the raw bytes and its indent.
- The index lives in `core` (`core::view::json`): the GUI only renders it,
  and Phase 2's folding builds on it.
- The view is a virtualized list (gpui-component's virtual list or GPUI's
  `uniform_list`): only visible lines are laid out, and highlighting is per
  visible line.
- Bodies above 100 MB are truncated, with the cap shown; the full body can
  be saved to a temporary file on request ([Q22](../open-questions.md#q22)).

## Results

_Pending._
