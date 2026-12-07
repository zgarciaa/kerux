# Phase 1, milestone 14 — CLI `run`

[Phase 1](README.md) · Done 2026-12-07 · Labels: `area:cli` `good first issue`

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

Done 2026-12-07, in one session.

**What was built.**

- `kerux_core::run`: `Run::new` checks the environment, the folder and the
  files the run needs; `Run::execute` sends the requests in display order
  and emits `Started`, `Received` and `Finished` for each, then returns a
  `Summary`. Its future is `Send`, and dropping it cancels the request in
  flight, for the GUI's "run folder".
- `kerux run` in `crates/cli`: arguments (`clap`), the output for people
  (`human.rs`) and color (`terminal.rs`).
- `perf-bench --scenario cli-overhead` times `kerux run` too, in turns with
  curl, and fails if it opens more than one connection.

```text
b/wrong.toml
  GET http://127.0.0.1:8787/echo?key=***  200 OK  1.2 ms
    FAIL  status is one of 201, 204: expected one of 201, 204, got 200
    pass  jsonpath $.method equals "GET"
```

**Criteria.** `crates/cli/tests/run.rs` runs the binary against
bench-server: every request of `examples/basic`, the three exit codes,
`--folder`, `--bail`, `--var` and `--allow-unresolved`. Three outputs are
`insta` snapshots.

**Decisions not in the design.**

- **Dependencies** (approved 2026-12-07): `clap` with its builder API,
  already in the tree, and `insta` without default features, one new
  package for the tests. No `assert_cmd`: `std::process::Command` does.
- **No history** (owner, 2026-12-07, [Q30](../open-questions.md#q30)).
- **A `--var` that sets a declared secret is hidden** as the secret is.
  Before, `--var api_key=…` would have been printed in a URL. Written into
  the spec.
- **Only the files a run needs have to load.** A broken one among them is
  exit code 2 with nothing sent; one outside `--folder`, or another
  environment, is a warning on stderr.
- **Only asserts judge a response**: a `500` with no asserts passes. A run
  with no requests exits 0.
- **An unresolved variable or a missing secret fails its request** (exit
  code 1), and the rest still run.
- **Each secret is read once per run**: a keychain can be slow, or ask the
  user each time.
- **One cookie jar per run**, so a login request works for the next ones.
- **ASCII marks** (`pass`, `FAIL`, `ERROR`): a Windows pipe may not be
  UTF-8. Color only on a terminal and without `NO_COLOR`; on Windows two
  `kernel32` calls turn it on, declared by hand. Color was not looked at in
  a real console.

Tests: `cargo test --workspace`, clippy, fmt, `deny`, `arch-check` green
on Windows. Not run on WSL: CI covers Ubuntu.

**Measurements** (Windows, release, `cli-overhead --no-build --runs 10`,
24 % CPU in use before the run):

| Per request, 1,000 requests to `/echo` | Median | Slowest run |
|---|---|---|
| curl 8.23.0 | 404 µs | 480 µs |
| `kerux run` | 568 µs | 791 µs |
| Overhead (budget < 5 ms) | **0.16 ms** | |

- The overhead includes loading the 1,000 files.
- `kerux.exe` is 6.3 MiB, with the HTTP engine, TLS and the keychain.
- The GUI was not measured: it does not call the run loop.

Left for later: flags for the timeout and redirects
([Q28](../open-questions.md#q28)); a `tracing` subscriber; the overhead on
WSL and the CLI's RSS ([milestone 19](m19-exit.md)). The exit criteria run
`examples/basic` without `--env`, which leaves `api_token` undefined: that
command needs `--env ci`.
