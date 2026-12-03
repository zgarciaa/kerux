# Phase 0, milestone 5 — Async bridge and cancellation

[Phase 0](README.md) · Done 2026-12-03 · Labels: `area:core` `area:http` `area:gui`

## Goal

A request goes UI → engine → network → UI and can be cancelled; the UI thread
never waits on it. Done when:

- `http` integration test against `bench-server`: a GET returns its status
  and body; a request to `/hang` is cancelled and resolves to
  `HttpError::Cancelled` within 50 ms of the cancel; after the cancel the
  runtime's alive task count is back to its value before the request.
- GPUI test: Send then Cancel moves the view state `Idle → Sending →
  Cancelled`, and a second Send works.
- `perf-bench --scenario cancel`: `bench:send <url>/hang`, `bench:stats`,
  `bench:cancel`, `bench:stats`; ack within 50 ms of the cancel; longest
  frame < 16 ms in both windows.

## Design

- `core` defines `HttpClient` (`send(PreparedRequest) -> RequestHandle`)
  and `RequestHandle` (a future of `Result<Response, HttpError>` plus
  `cancel()`), with `futures` types only, no tokio (arch-check enforces it).
- `http` implements it with reqwest + rustls. The engine thread owns the
  tokio runtime; its flavor (current-thread, or multi-thread with 2 workers)
  is chosen by measuring RSS and the `cancel` scenario, and recorded here.
- Results reach GPUI through a oneshot channel awaited in a foreground task
  (`cx.spawn`) that updates the view's state. Zed's `gpui_tokio` is tried
  first; if it does not work at the pinned rev, a channel bridge is written.
- Cancel aborts the tokio task (`AbortHandle`); dropping the handle cancels
  too.

## Results

Done on 2026-12-03. The code was written in an earlier session whose time
was not recorded; checking, measuring and closing took one session.

**What was built.**

- `kerux-core::http`: `PreparedRequest`, `Response`, `HttpError`
  (`Cancelled`, `InvalidRequest`, `Network`, `Engine`), the `HttpClient`
  trait, `RequestHandle` and `Canceller`. It uses `std` types only, not
  even `futures`, so `core` gains no dependency. Cancelling runs the
  implementation's abort once and resolves the handle to `Cancelled` at
  once, without waiting for the abort; dropping an unresolved handle
  cancels.
- `kerux-http::HttpEngine`: the `kerux-engine` thread owns the tokio
  runtime; `send` spawns the request there and wraps the tokio
  `JoinHandle` and its `AbortHandle` in a `RequestHandle`. reqwest 0.13
  with `rustls-no-provider`, rustls with ring (already in the tree through
  GPUI, instead of reqwest's default aws-lc-rs), certificates checked
  against the OS store, HTTP/1 only. The reqwest client is built on the
  first request, so an app that sends nothing pays nothing for TLS setup.
  `alive_tasks()` exposes the runtime's task count for the tests.
- `kerux-gui`: Send hands the request to `Arc<dyn HttpClient>` and awaits
  the handle in a `cx.spawn` task; while a request is in flight the button
  is Cancel (`Cancel` action). Cancel calls the `Canceller` and sets the
  state itself. Sending again cancels the request in flight. The response
  pane shows status, size and time; the viewer is milestone 6.
- Bench mode: `send <url>` and `cancel` ops, acked after the present of
  the frame that shows the new state; perf-bench fails `cancel` if the ack
  reports another state. `KERUX_BENCH_RUNTIME` picks the flavor in bench
  mode only.
- `xtask` gains a library target (`xtask::server`) so that `kerux-http`'s
  tests start `bench-server` in process (dev-dependency only).

**Changes from the design.** No oneshot channel: Zed's `gpui_tokio` is not
published at this pin, and none is needed, because a tokio `JoinHandle`
is an ordinary future woken by whoever polls it. The GPUI task awaits the
`RequestHandle` directly (see `docs/gpui-notes.md`, *Async bridge*).

**Runtime flavor: current-thread.** With 2 workers, idle RSS and cancel
latency were the same within noise on every platform, and it costs two
threads. `Flavor::default()` is `CurrentThread`;
`KERUX_BENCH_RUNTIME=multi-thread` measures the other one again.

**Criteria.**

- `crates/http/tests/bench_server.rs` (each test runs on both flavors
  where it matters): a GET returns status, headers and body; headers and
  body reach `/echo`; a bad URL or method is `InvalidRequest`; a refused
  connection is `Network`; a request to `/hang` is cancelled and resolves
  to `Cancelled` within 50 ms, and `alive_tasks()` is back to its value
  from before the request within 50 ms; dropping the handle does the same;
  a request after a cancel works. Green on Windows and WSL Ubuntu.
- GPUI tests (`request_view.rs`): Send → Cancel → Send moves the state
  `Idle → Sending → Cancelled → Sending → Received`, the client's request
  is aborted, and a result that arrives after the cancel changes nothing;
  a failure shows its error; sending again aborts the previous request.
- `perf-bench --scenario cancel`: within budget on every platform and
  flavor (table below).

**Measurements**, release build (fat LTO), `cargo xtask perf-bench
--no-build`, same machine as milestone 4 (Windows: Direct3D 11; WSLg:
lavapipe). Memory and sizes in MiB. "cancel shown" runs from writing
`bench:cancel` to the ack after the frame that shows it (budget ≤ 50 ms);
frames are the longest render-to-paint while the request runs and after
the cancel (budget < 16 ms).

| Scenario | Windows 11 | WSLg Wayland | WSLg X11 |
|---|---|---|---|
| cancel shown, current-thread (ms) | 4.3, 1.9 | 6.5, 6.8, 23.4, 23.9 | 33.2, 12.3, 12.1, 6.5 |
| cancel shown, multi-thread (ms) | 8.2, 1.5 | 11.9, 13.1, 5.4, 21.2 | 10.2, 9.5, 10.4, 7.1 |
| Longest frame, request running / after cancel, worst of all runs | 2.1 / 0.7 ms | 4.6 / 2.2 ms | 2.9 / 1.0 ms |
| Idle RSS, current-thread | **73.7 (over)** | **164.4 (over)** | **163.7 (over)** |
| Idle RSS, multi-thread | **73.8 (over)** | **167.1, 167.4 (over)** | **163.4 (over)** |
| Idle private, current-thread / multi-thread | 89.3 / 89.4 | 153.7 / 153.9 | 159.9 / 159.7 |
| First frame, median of 20 | **304.5 ms (over)** | — | — |
| GUI binary | 21.9 → 24.6 | 32.5 → 34.7 | 32.5 → 34.7 |

The 20 Windows launches (ms): 308 316 306 305 294 300 308 299 305 307 292
302 304 342 302 314 296 325 300 285.

**Against the milestone 4 baseline.** Idle RSS did not grow (Windows 76.2
→ 73.7, Wayland 173.2 → 164.4, X11 168.5 → 163.7, inside run-to-run
noise or below it): the engine thread and an idle tokio runtime cost
nothing measurable, and the reqwest client is not built until the first
request. Startup is unchanged (302.5 → 304.5 ms median), still 4.5 ms
over the budget it was already over. reqwest + rustls add 2.7 MiB to the
Windows binary and 2.2 MiB to the Linux one; Linux has 5.3 MiB left under
the 40 MiB budget.

**Observations.**

- On WSLg the cancel latency is set by the frame (lavapipe), not by the
  engine: the http test shows the handle resolving at once. The worst
  reading, 33.2 ms on X11, was the first run after the build; the next
  three were 6–12 ms.
- Frames while idle vary with whether the window keeps focus during the
  30 s (the cursor blinks at 2 Hz only when focused): 61–62 on Windows
  now (26 in milestone 4), 2–66 on WSLg. They do not affect RSS; read the
  longest idle frame, not the count.
- Not measured: RSS while a request is in flight (the `cancel` scenario
  does not sample memory) and the hardware GPU path on WSLg. macOS CI is
  still pending (milestone 2).
