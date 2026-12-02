# Phase 0, milestone 5 — Async bridge and cancellation

[Phase 0](README.md) · Proposed · Labels: `area:core` `area:http` `area:gui`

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

_Pending._
