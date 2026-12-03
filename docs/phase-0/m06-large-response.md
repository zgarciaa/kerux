# Phase 0, milestone 6 — Large response viewer

[Phase 0](README.md) · Done 2026-12-03 · Labels: `area:core` `area:gui`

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

Done on 2026-12-03, in the same session as milestone 7; the session's time
was not split between the two.

**What was built.**

- `kerux-core::view::json`: `Line { offset: u32, depth: u32 }` (8 bytes per
  line); `JsonIndexer`, a byte-at-a-time state machine that validates the
  JSON and records where each pretty-printed line starts, with an explicit
  stack (one byte per open container) and no recursion; `Formatter`, which
  drives it over the body in steps (64 KiB first, so the first lines show
  early, then 1 MiB); `LineIndex`, pretty or raw (a body that is not JSON
  falls back to its own lines), which hides its last line while it is still
  being built; and `LineIndex::render`, which turns one line into text plus
  token kinds (key, string, number, literal, punctuation) from the raw bytes
  and its depth. No dependency was added.
- `kerux-http`: the body is read chunk by chunk into one buffer sized from
  `Content-Length`. Before, `bytes().to_vec()` held two copies of it for a
  moment. Reading stops at `core::MAX_BODY_BYTES` (100 MiB) and the response
  is flagged `truncated`; `HttpEngine::with_body_cap` lowers the cap for
  tests.
- `kerux-gui`: the body moves into an `Arc<Vec<u8>>` without a copy and is
  indexed on GPUI's background executor; after each step the new lines are
  appended on the main thread, so the list grows while the rest is indexed.
  A `uniform_list` lays out only the visible lines, each rendered from the
  body and highlighted with theme colors. The pane's header shows status,
  size, time, line count and layout, plus Close. Close and a new Send drop
  the body and its index. Lines longer than 1024 bytes are cut and end in
  `…` (no horizontal scrolling until Phase 2).
- Bench mode: the `first-lines` and `formatted` acks, sent by the app after
  the frame that shows them, and the `scroll-end` (20 jumps to the last
  line, one per frame) and `close` ops. `perf-bench --scenario large-json`
  reads memory before Send, with the response shown and after Close, and the
  longest frame while loading and while scrolling.

**Changes from the design.**

- The temporary file for bodies over 100 MB is not built. The engine stops
  reading at the cap and the viewer says the body was truncated. Saving the
  rest to a file needs the engine to keep streaming to disk after the cap,
  which belongs with the response model of Phase 1
  ([milestone 10](../phase-1/m10-response.md), "truncated and flagged").
  Proposed: add it there. The owner decides.
- `depth` is a `u32`, not a `u16`: the 100k-level test is deeper than
  `u16::MAX`.

**Criteria.**

- `perf-bench --scenario large-json`: the longest frame is within budget on
  every platform, while loading and while scrolling. RSS with the response
  shown is within budget on Windows and over it on WSLg (see below).
  Time to first lines and to formatted is recorded.
- Unit tests in `core` (`view::json`, 13 tests): two-space layout, body
  whitespace ignored, top-level scalars, escaped quotes, newlines and
  brackets inside strings, every split of a mixed document into two chunks
  (and 1, 2, 3, 7 and 64-byte chunks) giving the same lines, the formatter's
  steps, the hidden last line of an index in progress, 100,000 levels of
  nesting without recursion (and an unbalanced one rejected), 19 kinds of
  invalid JSON rejected at the right byte, the raw fallback, lines cut at a
  character boundary, token kinds, and non-UTF-8 strings. GPUI tests: a JSON
  response shown formatted, a non-JSON body shown as text, Close and a new
  Send dropping the response (the body's `Arc` is released). An `http` test:
  a body over the cap is cut and flagged, one at the cap is not.
- Closing the response returns its memory: within 10 MiB on Windows (+6.5
  to +7.4 MiB) and on X11 (+9.2, +9.6), and +8.1 and +11.2 MiB on Wayland.
  Some of it stays by design: the reqwest client and its TLS configuration
  are built on the first request and kept. Recorded; whether it becomes a
  budget row is for the gate round.

**Measurements**, release build (fat LTO), `cargo xtask perf-bench
--scenario large-json --no-build`, same machine as milestones 4 and 5
(Windows: Direct3D 11; WSLg: lavapipe). Memory in MiB. 10 MiB body, 960,107
pretty lines, 6,161 lines after the first step.

| Scenario | Windows 11 | WSLg Wayland | WSLg X11 |
|---|---|---|---|
| RSS, response shown (budget ≤ 150) | 105.5, 93.7, 93.8, 94.0 | **192.4, 192.5 (over)** | **190.7, 190.6 (over)** |
| Private, response shown | 111.4, 110.7, 112.0, 111.0 | 179.3, 179.4 | 187.0, 186.8 |
| RSS before Send | 79.3, 66.9, 67.6, 67.7 | 164.0, 167.1 | 163.9, 164.2 |
| RSS after Close | 85.8, 74.3, 74.2, 74.3 | 175.2, 175.2 | 173.5, 173.4 |
| Send to first lines shown (ms) | 169.7, 186.4, 167.6, 211.1 | 375.4, 196.7 | 138.9, 172.4 |
| Send to formatted (ms) | 237.7, 247.8, 219.3, 283.7 | 485.0, 296.2 | 204.7, 233.5 |
| Longest frame, Send to formatted (ms) | 15.4, 8.3, 5.4, 5.5 | 8.0, 4.8 | 4.2, 4.4 |
| Longest frame, scrolling to the end (ms) | 3.3, 4.1, 1.9, 3.7 | 4.0, 3.7 | 2.0, 1.6 |

Other scenarios after the change (Windows): idle RSS 71.3 MiB (73.7 in
milestone 5), cancel shown in 8.7 ms with frames of 3.0 / 1.4 ms, GUI binary
24.6 → 24.7 MiB. Startup could not be compared with milestone 5's 304.5 ms
median: the machine was loaded this time (other applications, the WSL VM
after its build, 2.8 GB free). Alternating the milestone 5 and milestone 6
binaries, 20 launches each, gave medians of 359.5, 365, 418 and 439 ms
(5, 6, 5, 6): the drift between rounds is larger than any difference
between the binaries, and nothing of this milestone runs before the first
frame. To re-measure at the gate on an idle machine.

**Observations.**

- The response costs the same on every platform: +26 to +28 MiB over the
  RSS before Send, of which 10 MiB are the body and 7.3 MiB the index
  (960,107 × 8 bytes). WSLg is over the 150 MiB budget because the app
  already uses 164 MiB before Send with software rendering (lavapipe), the
  same gap as in idle since milestone 4; the viewer itself fits.
- The 15.4 ms frame was the first run after the build (cold file cache, as
  the perf-bench skill warns); the next three runs were 5.4 to 8.3 ms.
- Send to first lines is mostly the transfer: the body arrives whole, and
  `bench-server` runs inside the xtask, a debug build, which generates the
  10 MB document on each request. Indexing all of it takes about 50 to
  100 ms more (first lines to formatted), on a background thread.
- A capture of the window (Windows, `PrintWindow`) showed the formatted,
  highlighted response at the top and its last line after `scroll-end`.
