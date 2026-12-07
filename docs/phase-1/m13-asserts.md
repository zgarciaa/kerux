# Phase 1, milestone 13 — Declarative asserts

[Phase 1](README.md) · Done 2026-12-07 · Labels: `area:core` `good first issue`

## Goal

Asserts written in the request file and checked against the response. Done
when table-driven tests cover:

- Status: equals, one of, in a range.
- Header: exists, equals, contains (names case-insensitive).
- JSONPath (RFC 9535, `serde_json_path`): exists, equals, not equals,
  contains, greater / less than, type; a path that matches several nodes
  follows the rule spec v1 sets.
- Response time below a threshold.
- Each failure reports the assert, the expected and the actual value; actual
  values longer than 200 chars are cut.
- A body that is not JSON makes JSONPath asserts fail with a clear message,
  not a panic.

## Design

- The schema of asserts is part of spec v1 ([Q13](../open-questions.md#q13)).
- Results are a plain list in `core`, shared by the CLI reporters, the GUI's
  tests tab (Phase 2) and the JS tests of Phase 3, which add to the same
  list.

## Results

Done 2026-12-07, in one session.

**What was built.**

- `kerux_core::asserts`: `check(&request, &response)` gives one
  `TestResult` per assert, in file order: its name in words (`jsonpath
  $[0].id equals 0`) and, if it failed, a `Failure`. A `Mismatch` has the
  expected and the actual value; an `Error` says why it could not be
  checked (the body is not JSON, the path is not valid).
- `PreparedRequest::asserts`: the asserts with their variables resolved, by
  the same `Resolver` as the rest of the request.
- `kerux_core::redact`: the secret search of the history, now shared with
  the results.

**Criteria.** Table-driven tests in `crates/core/src/asserts/tests.rs` cover
every check, passing and failing. `crates/http/tests/asserts.rs` sends every
request of `examples/basic` to bench-server, and all their asserts pass.

**Decisions not in the design.**

- **Variables in asserts** (owner, 2026-12-07,
  [Q31](../open-questions.md#q31)): in the header name, the path and the
  expected strings. A missing name stops the request before it is sent
  (`` `nope` in assert 2``).
- **Results hide secrets**, as the history does: a failed assert ends in a
  CI log, and the server may repeat what it was sent. The cookie of a
  `Set-Cookie` header is hidden too. Values are cut to 200 characters after
  that, so a secret is never cut in half.
- **A path that is not valid JSONPath fails its assert**, not the load: it
  may hold variables.
- **`integer` goes by value**: `1.0` is one. Integers and floats are
  compared exactly, without rounding the integer to a float.
- **A truncated body (over 100 MiB) or one left encoded (`zstd`)** fails
  every `jsonpath` assert and says so. A byte order mark is skipped.
- **Dependencies** (approved 2026-12-07): `serde_json_path 0.7.2` with
  `regex`, and `serde_json` in `core`. New packages: `serde_json_path`, its
  `_core`, `_macros` and `_macros_internal`, `nom 7` (next to GPUI's 8) and
  `minimal-lexical`. `serde_json` has `float_roundtrip`: without it some
  floats parse one bit off the same number in TOML.
- **`serde_json` 1.0.154 → 1.0.157**, now the minimum: RUSTSEC-2026-0650 is
  a stack overflow when an untrusted body is parsed as a `Value` with
  `raw_value` on, which GPUI turns on.

**Limits.**

- `serde_json` reads up to 127 nested levels; a deeper body is "not JSON:
  recursion limit exceeded".
- `serde_json_path` slows down on malformed nested filters (126 ms for 15
  unclosed `@[?`). Only the collection's author writes paths.

Tests: `cargo test --workspace`, clippy, fmt, `deny`, `arch-check` green
on Windows. Not run on WSL: CI covers Ubuntu.

**Measurements** (Windows, release, `perf-bench --no-build`): GUI binary
25.2 MiB (25.1, +44 KiB); idle private 16.3 MiB (16.2), RSS 71.4 MiB.
The machine was loaded (9–57 % CPU used by other applications), so `main`
was built too and the two binaries were run in turns:

| | `main` | This milestone |
|---|---|---|
| Startup, 80 launches each: median | 453 ms | 461 ms |
| Startup: mean | 464 ms | 467 ms |
| Startup: fastest | 342 ms | 312 ms |
| `large-json`, 3 runs: longest frame while formatting | 4.3–11.2 ms | 5.9–8.7 ms |
| `large-json`: RSS | 93.8–96.0 MiB | 93.9–96.3 MiB |

- **Startup is over the 300 ms budget for both binaries**, with no
  measurable difference between them. It has to be measured again on an
  idle machine, as after milestones 9 and 10.
- One earlier `large-json` run had a 17.4 ms frame, over the 16 ms budget.
  It did not happen again in the three runs above.

Left for later: running the asserts in `kerux run`
([milestone 14](m14-cli-run.md)), and the memory of a 10 MB body parsed for
`jsonpath` asserts in the GUI
([Phase 2 milestone 10](../phase-2/m10-send-response.md)): nothing in the
GUI calls `check` yet.
