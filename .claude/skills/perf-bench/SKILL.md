---
name: perf-bench
description: Measure Kerux's RAM (RSS, plus private), startup, binary size, frame time, typing latency and CLI overhead against the project budget with `cargo xtask perf-bench`. Use after any change that can affect them (GUI views, response viewer, engine thread, tokio runtime, dependencies, profiles) and before committing it, or when asked how much RAM or how fast the app is.
---

# perf-bench

The budget in `docs/ROADMAP.md` is a hard requirement. This skill runs the
benchmark, interprets it and reports it.

**Status:** the xtask exists since Phase 0 milestone 4
(`docs/phase-0/m04-measurement.md`): `idle`, `startup`, `size`, `cancel` and
`large-json` run. `cancel` measures since milestone 5
(`docs/phase-0/m05-async-bridge.md`), `large-json` since milestone 6
(`docs/phase-0/m06-large-response.md`). `cli-overhead` measures the curl
side since Phase 1 milestone 2 (`docs/phase-1/m02-measurement.md`) and
`kerux run` since milestone 14 (`docs/phase-1/m14-cli-run.md`). `load-collection`
measures since Phase 1 milestone 5 (`docs/phase-1/m05-storage-read.md`). `collection`, `typing` and `history`
run since Phase 2 milestone 2 (`docs/phase-2/m02-measurement.md`).
`collection` and `startup`'s reopened collection measure since milestone 4
(`docs/phase-2/m04-tree.md`); `typing` and `history` stay `skipped` until
milestones 7 and 12. Never improvise a measurement the xtask does not
make.

## Run

```powershell
cargo xtask perf-bench                         # idle: RSS after 30 s, vs budget
cargo xtask perf-bench --no-build              # reuse the release binary
cargo xtask perf-bench --idle-secs 5           # shorter idle wait (not a budget reading)
cargo xtask perf-bench --scenario startup      # 20 launches (+1 warm-up): median and max to a usable frame, last collection reopened (P2 m4)
cargo xtask perf-bench --scenario startup --runs 5
cargo xtask perf-bench --scenario size         # release binary sizes
cargo xtask perf-bench --scenario cancel       # P0 m5: cancel a hung request, frames
$env:KERUX_BENCH_RUNTIME = "multi-thread"      # bench mode only: engine runtime with 2 workers (default current-thread)
cargo xtask perf-bench --scenario large-json   # P0 m6: 10 MB JSON, RSS and frames
cargo xtask perf-bench --scenario cli-overhead # P1 m14: `kerux run` per request vs curl, < 5 ms
cargo xtask perf-bench --scenario cli-overhead --runs 10
cargo xtask perf-bench --scenario cli-memory   # P1 m19: peak RSS of `kerux run examples/basic`, recorded
cargo xtask perf-bench --scenario load-collection  # P1 m5: load a generated 1,000-request collection, < 200 ms
cargo xtask perf-bench --scenario collection   # P2 m4: idle with a 500-request collection, tree frames
cargo xtask perf-bench --scenario typing       # P2 m7: key -> frame p50 / p95 / max, 1 MB body
cargo xtask perf-bench --scenario history      # P2 m12: 10k entries, first page, memory back
cargo xtask bench-server --port 8787           # the local server alone: /hang, /json/<bytes>, /echo, /sink, /redirect/<n>, /redirect-to, /respond
```

The release build uses fat LTO and takes minutes; on this machine build with
`-j 4` (`cargo build --release -p kerux-gui -j 4`) and then run with
`--no-build`. In WSL, set `CARGO_TARGET_DIR=~/.cache/kerux-target` so the
Windows and Linux builds do not share `target/`.

Linux numbers come from WSL Ubuntu (WSLg): run the same command there, once
with Wayland and once with `WAYLAND_DISPLAY` unset (X11 through XWayland).

## How it works

The xtask builds the release binary and launches it with
`KERUX_BENCH=1` (`crates/gui/src/bench.rs`). The app prints
`first_frame_ms=<n>` to stderr: OS process creation (Windows
`GetProcessTimes`; Linux `/proc/self/stat` start time, 10 ms steps) to just
after the present of the first frame in which the URL input has focus. It
reads `bench:<op> [args]` lines from stdin and acks each on stderr with
`bench op=<op> key=value…`; an op it does not know yet gets `bench unknown
op=<op>`. Either that or no ack in 2 s (10 s for network ops) is `skipped`,
not failed. `bench:stats` reports `frame_max_us` and `frames` since the last
`bench:stats`; `bench:send <url>` and `bench:cancel` are acked after the
present of the next frame with the request state it shows
(`state=sending`, `state=cancelled`), and `cancel` fails the run if the
state is not the expected one. A frame is timed from the start of the shell's
`render` to the end of its paint (a deferred canvas painted last), so
present and vsync waits do not count. `bench:quit` exits. Memory: Windows
`GetProcessMemoryInfo` with `PROCESS_MEMORY_COUNTERS_EX2` (private working
set as "private", Working Set as RSS, Private Bytes recorded); Linux
`smaps_rollup` private and `VmRSS`; the largest of 5 samples 200 ms apart.
The idle line checks **private** memory, not RSS (Gate 1, Phase 0
milestone 8): on Windows most of the RSS is system and GPU-driver DLL pages
shared with other processes. On Linux `Private_*` also counts library pages
that no other process maps (lavapipe's libLLVM on WSLg).
Memory and sizes are MiB. Network scenarios start `bench-server` on
127.0.0.1 inside the xtask. Exit code 1 means a budget was exceeded or the
app could not be measured; 2 is a usage error.

`large-json` also waits for the acks the app sends on its own after a
`send` (`ended` comes first, with the state the request ended in; only the
screenshots wait for it): `first-lines` (the viewer shows its first lines) and `formatted
lines=<n> layout=pretty|raw` (the body is fully indexed).
`bench:scroll-end` jumps to the last line in 20 frames, one per frame, and
`bench:close` drops the response, after which memory is sampled again (RSS
after close vs before Send is recorded, not a budget line).

Every launch gets `KERUX_BENCH_DATA=<target>/perf/data-<scenario>`, emptied
when the scenario starts: in bench mode the app must keep its settings,
state and history there, never in the user's folders (`settings.toml` and
`state.toml` since Phase 2 milestone 3, `history.db` since milestone 10,
created by the first `send`).

The ops of `collection`, `typing`, `history` and `startup`'s reopening, with
the fields each must answer, are listed in `xtask/src/perf/screens.rs`. An
answer with the wrong count (requests, bytes, keys) fails the run.

- `startup`: the warm-up launch opens the 500-request collection; each timed
  launch counts up to the later of the first usable frame and the frame that
  shows the reopened collection.
- `collection`: idle private memory with the 500-request collection
  (`xtask::fixtures::nested`, 3 folder levels) against the 60 MB line, the
  longest frame while it opens and while the tree scrolls, and idle memory
  with `examples/basic` for reference.
- `typing`: 200 keystrokes in a 1 MB JSON body; only the p95 is checked.
- `history`: `kerux-storage`'s `history` example writes 10,000 entries to
  `history.db` in the data folder. Recorded, no budget line.

`cli-overhead` launches no window: it builds `kerux-cli` in release,
generates a collection of 1,000 copies of `GET /echo`
(`xtask::fixtures::copies`) in `<target>/perf/`, and times whole processes,
curl and `kerux run` in turns, after one warm-up of each. The run fails if
a response is not a `200` or either side opens more than one connection.

`cli-memory` launches no window: it runs `kerux run examples/basic --env ci`
against bench-server and reads the peak RSS of the process (Peak Working Set
on Windows; on Linux the last `VmHWM` before it exits). No budget line.

`load-collection` launches no window: it generates a collection of 1,000
requests (`xtask::fixtures::collection`, 20 folders of 50) in
`<target>/perf/`, builds `kerux-storage`'s `load-collection` example in
release, and that process loads it once to warm the file cache and then
`--runs` times (default 20). The median is checked against 200 ms, a
milestone criterion rather than a roadmap budget row; the run fails if the
collection does not load whole (1,000 requests, no errors or warnings).

## Interpret

| Metric | Budget |
|---|---|
| Idle, 1 window, 1 collection open | ≤ 60 MB private (RSS recorded) |
| 10 MB JSON response in the viewer | ≤ 150 MB RSS |
| Cold start to a usable window | < 300 ms (median of 20) |
| Typing in the body editor | < 16 ms key → frame (p95) |
| Release GUI binary | < 40 MB |
| Overhead per request vs curl | < 5 ms |
| Longest frame while loading, scrolling, folding, cancelling | < 16 ms |

Not in the roadmap's budget: loading 1,000 requests from disk < 200 ms
(Phase 1 milestone 5; it becomes a budget row only if Phase 2 needs it).
On Windows most of that time is opening files, not parsing (≈ 7× WSL's).

- On WSLg, the GPU path (Vulkan via `dzn`, or a software rasterizer) moves
  RAM and startup a lot; always report which one ran. As of Phase 0
  milestone 3 it is lavapipe (software Vulkan): see `docs/gpui-notes.md`.
- `frames while idle` is not zero: the URL input's cursor blinks.
- If idle regresses, compare the tokio runtime flavor and worker count and
  the GPUI rev before anything else (`KERUX_BENCH_RUNTIME=current-thread`
  or `multi-thread` switches the flavor without a rebuild; the report
  notes it).
- The first run after a build is slower (cold file cache): repeat a run
  whose frame times look off before reading anything into it.

## Report

Always give: platform (Windows, WSLg Wayland, WSLg X11, macOS) and GPU path,
RSS and private memory, first-frame time, pass / fail per budget line, the
skipped ops, and the delta against the previous measurement if one is known.
Never round a failure into a pass.
