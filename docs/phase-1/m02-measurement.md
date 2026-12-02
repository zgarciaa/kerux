# Phase 1, milestone 2 — Measurement first

[Phase 1](README.md) · Proposed · Labels: `area:cli`

## Goal

`perf-bench --scenario cli-overhead` with the curl baseline recorded before
the CLI exists. Done when: the scenario runs on Windows and WSL; the curl
side is in *Results*; the CLI side is reported as `skipped` until
[milestone 14](m14-cli-run.md) lands.

## Design

- `bench-server` serves `GET /echo` on localhost (keep-alive on).
- curl side: one `curl` invocation with the URL 1,000 times (curl reuses the
  connection), timed as a whole; mean per request.
- CLI side: a generated collection of 1,000 copies of the same request, run
  with `kerux run`; mean per request.
- Overhead = CLI mean − curl mean. Process startup is paid once on each
  side ([Q8](../open-questions.md#q8)).

## Results

_Pending._
