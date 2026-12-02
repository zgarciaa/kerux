# Phase 0, milestone 4 — Measurement first

[Phase 0](README.md) · Done 2026-12-02 · Labels: `area:gui`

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

Done on 2026-12-02, in one session.

**Baseline** of the milestone 3 window, release build (fat LTO), measured
with `cargo xtask perf-bench --no-build --scenario <name>` on the same
machine (Windows 11, Rust 1.100; WSL Ubuntu with 7 GB, Rust 1.100.1).
Memory and sizes in MiB.

| Scenario | Budget | Windows 11 | WSLg Wayland | WSLg X11 |
|---|---|---|---|---|
| GPU path | | Direct3D 11 (GPUI's DirectX renderer) | lavapipe (software Vulkan) | lavapipe (software Vulkan) |
| Idle RSS, 30 s, 1 window | ≤ 60 | **76.2 (over)** | **173.2 (over)** | **168.5 (over)** |
| Idle private | — | 89.2 | 158.3 | 162.9 |
| First frame, median of 20 | < 300 ms | **302.5 ms (over)** | 149.5 ms | 156.5 ms |
| First frame, max of 20 | — | 341 ms | 162 ms | 171 ms |
| GUI binary | < 40 | 21.9 | 32.5 | 32.5 |
| CLI binary (skeleton) | — | 0.1 | 0.3 | 0.3 |
| Longest frame while idle | — | 1.4 ms | 0.6 ms | 0.6 ms |
| Frames in 30 s idle (cursor blink) | — | 26 | 63 | 65 |

The 20 Windows launches (ms): 306 322 308 341 310 300 321 314 305 301 292
286 297 289 295 301 296 294 304 307.

`--scenario cancel` and `--scenario large-json` run to the end on the three
platforms: the bench-server starts, `bench:send` gets `bench unknown op=send`
and is reported as skipped, the ops that depend on it (`cancel`,
`formatted`, `scroll-end`) are skipped without being sent, `bench:stats`
answers, every budget line is `skipped` and the run exits 0.

**What the baseline says.** The empty window is already over the idle
budget on every platform and, by 2.5 ms, over the startup budget on
Windows, before any feature lands. This is the number Gate 1
([milestone 8](m08-gate.md)) has to weigh; milestone 4 only records it.
On WSLg the RSS is the software renderer's (lavapipe), so it is not
comparable with a hardware path. Whether to build a Mesa with `dzn` to
measure one was left open in milestone 3: not tried here, it stays for the
owner or the gate round.

**Checked:**

- `perf-bench` (idle), `--scenario startup` and `--scenario size` run on
  Windows and on WSLg with Wayland and with X11 (`WAYLAND_DISPLAY` unset);
  numbers above.
- The budget check exits 1 when a value is over budget: unit tests in
  `xtask/src/perf/budget.rs` feed fake samples (a startup median of 305 ms,
  an idle RSS sample of 61.5 MiB) and assert `over_budget`; skipped and
  informational lines never fail. The real runs above exit 1 for idle and
  for Windows startup.
- `cancel` and `large-json` report the ops nobody answers yet as `skipped`.
- The `perf-bench` skill matches the commands (`--no-build`, `--runs`,
  `--idle-secs`, the scenarios of later milestones, how it works).
- `cargo fmt --all --check`, `cargo clippy --workspace --all-targets
  --locked -- -D warnings`, `cargo test --workspace` (35 tests: 30 in
  `xtask`, 5 in `kerux-gui`), `cargo xtask arch-check` and `cargo deny
  check` pass on Windows; clippy and the tests of `xtask` and `kerux-gui`
  pass in WSL.

**What was built.**

- `kerux-gui` bench mode (`crates/gui/src/bench.rs`), active only with
  `KERUX_BENCH=1`: a stdin thread feeds `bench:<op>` lines through a small
  async queue to a foreground task (no polling); ops `stats` and `quit`;
  unknown ops answer `bench unknown op=<op>`.
- `xtask perf-bench` (`xtask/src/perf.rs`, `perf/`): builds the release
  binaries, launches the app, waits for `first_frame_ms`, drives the ops,
  samples memory and prints ops and a budget table.
- `xtask bench-server` (`xtask/src/server.rs`): hyper on a current-thread
  tokio runtime, on its own thread; perf-bench starts it in-process on a
  free port, and `cargo xtask bench-server [--port N]` runs it alone.

**Decisions and deviations from the design:**

- **Dependencies** (owner, 2026-12-02): `tokio`, `hyper`, `hyper-util`,
  `http-body-util` and `windows-sys` 0.61 in `xtask`; `windows-sys`
  (Windows only) and `libc` (Linux only) in `kerux-gui`, used only for the
  process start time. All were already in `Cargo.lock` through GPUI; the one
  package the lock gained is `httpdate` 1.0.3 (MIT OR Apache-2.0), which
  hyper's `server` feature pulls in.
- **Frame time.** GPUI has no public hook at the start and end of a frame
  (its own timing is behind the `profiler` feature, which would change the
  build being measured). A frame is timed from the start of the request
  view's `render` to the paint of a zero-size `canvas` drawn last (a
  `deferred` element with the highest priority, after overlays). It covers
  the view's render, layout, prepaint and paint; it leaves out GPUI's work
  before the root renders and after paint (focus listeners, input handler)
  and the present. Details in the
  [GPUI notes](../gpui-notes.md#frame-timing).
- **First frame** is printed from a `cx.defer` queued in that paint: effects
  flush when the window update that draws *and presents* ends, so the value
  includes the present of the first frame in which the URL input has focus.
  Process creation comes from `GetProcessTimes` on Windows and from
  `/proc/self/stat` (10 ms steps) against `CLOCK_BOOTTIME` on Linux; macOS
  falls back to the time since `main`.
- **Unknown ops** are answered at once (`bench unknown op=<op>`) instead of
  waiting for the 2 s / 10 s timeout, which still covers an app that hangs.
  Ops whose prerequisite was skipped are not sent.
- **Sampling:** the largest of 5 samples 200 ms apart (RSS and private
  separately). On Windows the idle wait matters: the working set was
  88.9 MiB at 3 s and 76.2 MiB at 30 s.
- **Startup** adds one uncounted warm-up launch before the 20 (Q6: warm file
  cache). The first launch after a build is visibly slower (725 ms on WSLg
  Wayland, 466 ms on Windows).
- **`/echo`** answers a JSON description of the request (method, URI,
  headers as ordered pairs, body), so later tests can assert headers.
  `/json/<bytes>` is one compact line of records with nested objects,
  arrays and escaped strings, exactly `<bytes>` long (space-padded before
  the closing `]`), between 2 bytes and 512 MiB.
- **Units:** MiB, like Task Manager and brizna.

**Open:**

- perf-bench is not in CI: it needs a display and stable timings. macOS is
  not measured (Q4).
- The idle and startup overruns above go to the gate round.

**Duration:** one session (2026-12-02). Release builds with fat LTO and
`-j 4`: 11 min on Windows, 13 min 47 s in WSL.
