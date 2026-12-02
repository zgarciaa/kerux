# Phase 2, milestone 2 — Measurement first

[Phase 2](README.md) · Proposed · Labels: `area:gui`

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

_Pending._
