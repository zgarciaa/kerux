---
name: perf-bench
description: Measure Kerux's RAM (RSS, plus private), startup, binary size, frame time, typing latency and CLI overhead against the project budget with `cargo xtask perf-bench`. Use after any change that can affect them (GUI views, response viewer, engine thread, tokio runtime, dependencies, profiles) and before committing it, or when asked how much RAM or how fast the app is.
---

# perf-bench

The budget in `docs/ROADMAP.md` is a hard requirement. This skill runs the
benchmark, interprets it and reports it.

**Status:** the xtask lands in Phase 0 milestone 4
(`docs/phase-0/m04-measurement.md`). Until then, say that it does not exist
yet instead of improvising a measurement. Scenarios marked with a milestone
exist from that milestone on; before it, their ops are reported as
`skipped`.

## Run

```powershell
cargo xtask perf-bench                         # idle: RSS after 30 s, vs budget
cargo xtask perf-bench --no-build              # reuse the release binary
cargo xtask perf-bench --scenario startup      # 20 launches: median and max to a usable frame
cargo xtask perf-bench --scenario size         # release binary sizes
cargo xtask perf-bench --scenario cancel       # P0 m5: cancel a hung request, frames
cargo xtask perf-bench --scenario large-json   # P0 m6: 10 MB JSON, RSS and frames
cargo xtask perf-bench --scenario cli-overhead # P1 m2: per request vs curl
cargo xtask perf-bench --scenario collection   # P2 m2: idle with a 500-request collection
cargo xtask perf-bench --scenario typing       # P2 m2: key -> frame p50 / p95 / max
cargo xtask perf-bench --scenario history      # P2 m2: 10k entries, first page, memory back
```

Linux numbers come from WSL Ubuntu (WSLg): run the same command there, once
with Wayland and once with `WAYLAND_DISPLAY` unset (X11 through XWayland).

## How it works

The xtask builds the release binary and launches it with
`KERUX_BENCH=1`. The app prints `first_frame_ms=<n>` to stderr, reads
`bench:<op> [args]` lines from stdin and acks each on stderr with
`bench op=<op> …`. An op not acked in 2 s (10 s for network ops) is
`skipped`, not failed. `bench:stats` reports `frame_max_us` since the last
`bench:stats` (frame start to just before present). Memory: Windows
`GetProcessMemoryInfo` (Working Set as RSS, Private Bytes recorded); Linux
`VmRSS` and `smaps_rollup` private. Network scenarios use `xtask
bench-server` on localhost. Exit code 1 means a budget was exceeded.

## Interpret

| Metric | Budget |
|---|---|
| Idle, 1 window, 1 collection open | ≤ 60 MB RSS |
| 10 MB JSON response in the viewer | ≤ 150 MB RSS |
| Cold start to a usable window | < 300 ms (median of 20) |
| Typing in the body editor | < 16 ms key → frame (p95) |
| Release GUI binary | < 40 MB |
| Overhead per request vs curl | < 5 ms |
| Longest frame while loading, scrolling, folding, cancelling | < 16 ms |

- On WSLg, the GPU path (Vulkan via `dzn`, or a software rasterizer) moves
  RAM and startup a lot; always report which one ran.
- If idle regresses, compare the tokio runtime flavor and worker count and
  the GPUI rev before anything else.

## Report

Always give: platform (Windows, WSLg Wayland, WSLg X11, macOS) and GPU path,
RSS and private memory, first-frame time, pass / fail per budget line, the
skipped ops, and the delta against the previous measurement if one is known.
Never round a failure into a pass.
