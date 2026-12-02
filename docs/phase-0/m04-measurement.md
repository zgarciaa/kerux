# Phase 0, milestone 4 — Measurement first

[Phase 0](README.md) · Proposed · Labels: `area:gui`

## Goal

`cargo xtask perf-bench` from day one, with a baseline of the
[milestone 3](m03-window.md) window before any feature lands. Done when:

- `perf-bench` (idle), `--scenario startup` and `--scenario size` run on
  Windows and on WSLg (Wayland and X11), and their baseline is in *Results*.
- The budget check exits 1 when a value is over budget (unit test on the
  check function with fake samples).
- `--scenario cancel` and `--scenario large-json` run to the end on today's
  build and report the ops nobody answers yet as `skipped`, not as failures.
- The `perf-bench` skill in `.claude/skills/` matches the commands.

## Design

- Brizna's mechanism, made cross-platform: the xtask builds the release
  binary, launches it with `KERUX_BENCH=1`, waits, samples memory
  several times and prints the result against the budget table.
- Memory: Windows `GetProcessMemoryInfo` (Working Set = RSS, Private Bytes
  recorded); Linux `/proc/<pid>/status` `VmRSS` and `smaps_rollup`
  `Private_*`. Idle is sampled after 30 s without input (the proposal's
  rule).
- Startup: the app prints `first_frame_ms=<n>` to stderr, from the OS process
  creation time to the end of the first frame after which the URL input has
  focus and takes keys. Median and max of 20 launches. "Cold" means a new
  process with the OS file cache warm and no instance running
  ([Q6](../open-questions.md#q6)).
- Bench ops: with `KERUX_BENCH=1` the app reads `bench:<op> [args]`
  lines from stdin and acks on stderr with `bench op=<op> …` (brizna used
  window titles because its shell owned stdin; here stdin is free). An op not
  acked in 2 s is `skipped` (10 s for ops that wait on the network).
- `bench:stats` reports `frame_max_us` since the previous `bench:stats`,
  from the start of the frame to just before the present (brizna's
  definition, so vsync waits do not count).
- `xtask bench-server`: a local HTTP server (hyper on tokio, dev-only) with
  the routes the scenarios need: `/hang` (accepts and never answers),
  `/json/<bytes>` (deterministic generated JSON), `/echo`.
- `--scenario size`: size of the release GUI binary, and of the CLI binary
  once it exists.

## Results

_Pending._
