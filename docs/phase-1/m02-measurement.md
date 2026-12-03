# Phase 1, milestone 2 — Measurement first

[Phase 1](README.md) · Done 2026-12-03 · Labels: `area:cli`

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

Done on 2026-12-03, in one session.

**What was built.** `cargo xtask perf-bench --scenario cli-overhead`
(`xtask/src/perf/overhead.rs`). It starts `bench-server` in process, writes
a curl config file with `url = "<server>/echo"` 1,000 times and runs
`curl -q --silent --show-error --noproxy * --write-out … --config <file>`
once as a warm-up and then `--runs` times (default 5), each timed as a
whole, startup included. The mean per request is the median run's time
divided by 1,000; the slowest run is recorded too. The `kerux run
overhead per request` line (budget < 5 ms, `budget::CLI_OVERHEAD_MS`) is
`skipped` until [milestone 14](m14-cli-run.md). No GUI is built or
launched for this scenario.

**Changes from the design.**

- The URLs go in a config file (`--config`), not on the command line:
  1,000 URLs come close to Windows' 32 K command-line limit. `-q` keeps the
  user's `.curlrc` out and `--noproxy *` an environment proxy.
- The run checks Q8's condition instead of assuming it: `--write-out`
  prints each transfer's status and new connections on stderr, and the
  scenario fails if a request was not a `200`, fewer than 1,000 were made,
  or curl opened more than one connection.
- The kerux side's collection generator was not written: it has no user
  until `kerux run` exists, so it lands with milestone 14.
- `bench-server` needed no change: hyper's HTTP/1 server keeps the
  connection alive by default.

**Criteria.** The scenario runs on Windows and WSL Ubuntu; the CLI side is
reported as `skipped`. Unit tests cover the config file and the
`--write-out` check (failed status, short run, more than one connection).

**curl baseline** (1,000 requests to `/echo` on one connection, per
request, the median of the runs; the slowest run in brackets):

| Platform | curl | 5 runs | 10 runs |
|---|---|---|---|
| Windows 11 | 8.23.0 (`System32\curl.exe`, Schannel) | 462 µs (519) | 319 µs (519) |
| WSL Ubuntu | 8.18.0 (OpenSSL) | 296 µs (506) | 305 µs (388) |

- Runs vary by up to 2× on both platforms (Windows, 10 runs: 261–519 ms
  for the 1,000 requests). That is far below the 5 ms budget line, and a
  run takes under a second, so the default stays at 5 runs.
- `bench-server` runs inside the xtask, which `cargo xtask` builds in the
  dev profile. On Windows an optimized xtask gave 381 µs against 462 µs
  in the same conditions: about 80 µs per request is the server's. Both
  sides pay it, so the overhead (a difference) is not biased by it.
- On Windows the curl that runs is the first on `PATH`; the report names
  its version. From PowerShell it is `System32\curl.exe`; Git Bash puts
  its own (8.6.0, mingw) first.
