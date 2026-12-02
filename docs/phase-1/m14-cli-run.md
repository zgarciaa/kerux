# Phase 1, milestone 14 — CLI `run`

[Phase 1](README.md) · Proposed · Labels: `area:cli` `good first issue`

## Goal

`kerux run <collection> [--env <name>] [--folder <path>]
[--var key=value] [--bail] [--allow-unresolved]` runs the requests in order
and prints the result. Done when (`assert_cmd` + `bench-server`):

- Each request prints method, URL, status, time and its asserts; a summary
  ends the run. Output snapshots (`insta`) with `NO_COLOR=1`.
- Exit code 0 when every assert passes, 1 when any fails or a request
  errors, 2 for bad input (unknown collection, environment or option, a
  malformed file).
- `--folder` runs only that subtree; `--bail` stops at the first failure.
- `--var` overrides at the highest precedence.
- `perf-bench --scenario cli-overhead` now measures the CLI side.

## Design

- The run loop lives in `core` (`core::run`), which emits events (request
  started, response, assert results, finished); the CLI only formats them.
  The GUI's "run folder" uses the same loop later.

## Results

_Pending._
