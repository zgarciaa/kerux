# Phase 1 — Core and CLI

Proposed 2026-12-01, done 2026-12-07. Scope, budget and the other phases are in the
[roadmap](../ROADMAP.md). Estimate: 2–3 weeks part-time (re-estimated at Gate 1; was 4–6).

The engine, with no UI: the collection model, variables with inheritance,
storage (collection files, keychain, SQLite history), the HTTP engine (every
method, the body types, Basic / Bearer / API key auth), declarative asserts,
cURL and Postman v2.1 import, cURL export, and a CLI that runs a collection
with human-readable and JUnit output and fails the build when an assert
fails. *Exit ([Q16](../open-questions.md#q16)): the `examples/`
collections run through the CLI on the three CI runners with a JUnit report;
the overhead per request is < 5 ms over curl; spec v1 is fully implemented.*

## Scope

All logic goes in `core`; `cli` parses arguments, wires the implementation
crates and prints. Phase 2's GUI calls the same `core` API, so every
operation the GUI will need (create, rename, move, delete, run, read
history) is written and tested here.

Needs [Phase 0 milestone 7](../phase-0/m07-collection-format.md) (spec v1)
and [milestone 5](../phase-0/m05-async-bridge.md) (`HttpClient`). It starts
before Gate 1 closes ([Q3](../open-questions.md#q3)). Its estimate is
revised at Gate 1 ([Q26](../open-questions.md#q26)).

Out of scope: the GUI (Phase 2); JS scripts, OAuth2 and client certificates
(Phase 3); WebSocket, GraphQL and gRPC (Phase 4); OpenAPI import (Phase 5,
[Q15](../open-questions.md#q15)).

## Milestones

`gfi` = a good first issue: bounded, no GPUI, fixtures make it testable alone.

| # | Milestone | Size | Area | gfi | Status |
|---|---|---|---|---|---|
| 1 | Phase 1 design (these documents) | S | docs | | Proposed 2026-12-01 |
| 2 | [Measurement first](m02-measurement.md) | S | cli | | Done 2026-12-03 |
| 3 | [Collection model](m03-model.md) | M | core | | Done 2026-12-03 |
| 4 | [Variables and inheritance](m04-variables.md) | M | core | ✓ | Done 2026-12-03 |
| 5 | [Read collections from disk](m05-storage-read.md) | M | storage | | Done 2026-12-03 |
| 6 | [Write collections to disk](m06-storage-write.md) | M | storage, core | | Done 2026-12-04 |
| 7 | [Methods, params and headers](m07-http-requests.md) | M | http | | Done 2026-12-04 |
| 8 | [Request bodies](m08-http-bodies.md) | M | http | | Done 2026-12-04 |
| 9 | [Basic, Bearer and API key auth](m09-http-auth.md) | S | http, core | ✓ | Done 2026-12-05 |
| 10 | [Response model](m10-response.md) | M | core, http | | Done 2026-12-05 |
| 11 | [Secrets in the keychain](m11-secrets.md) | M | storage, core | | Done 2026-12-06 |
| 12 | [History in SQLite](m12-history.md) | M | storage | | Done 2026-12-06 |
| 13 | [Declarative asserts](m13-asserts.md) | M | core | ✓ | Done 2026-12-07 |
| 14 | [CLI `run`](m14-cli-run.md) | M | cli | ✓ | Done 2026-12-07 |
| 15 | [CLI JUnit report](m15-cli-junit.md) | S | cli | ✓ | Done 2026-12-07 |
| 16 | [Import cURL](m16-import-curl.md) | M | import | ✓ | Done 2026-12-07 |
| 17 | [Export to cURL](m17-export-curl.md) | S | import | ✓ | Done 2026-12-07 |
| 18 | [Import Postman v2.1](m18-import-postman.md) | M | import | ✓ | Done 2026-12-07 |
| 19 | [Exit round](m19-exit.md) | S | — | | Done 2026-12-07 |

Dependencies: 3 → 4; 3 → 5 → 6; 5 → 11; 3 → 7 → 8 → 9 → 10; 10 → 12;
4 + 10 → 13 → 14 → 15; 3 → 16 → 17; 3 + 6 → 18. Milestone 2 only needs
Phase 0's `bench-server`. Critical path: 3 → 4 → 5 → 7 → 8 → 10 → 13 → 14
→ 19.

## Budget

| Scenario | Target |
|---|---|
| Overhead per request vs curl, 1,000 local requests | < 5 ms ([Q8](../open-questions.md#q8)) |
| CLI RSS while running `examples/` | recorded, not budgeted |
| CLI binary size | recorded, not budgeted |

## Exit criteria

- `kerux run examples/basic --env ci --reporter junit --output report.xml`
  passes on the Windows, Linux and macOS runners against `bench-server`, and
  the report is uploaded as a CI artifact.
- `perf-bench --scenario cli-overhead` < 5 ms per request.
- Every file in `examples/` loads, round-trips byte for byte and runs.
- `cargo test --workspace`, clippy, fmt, `cargo deny check`, `arch-check`
  green on the three runners.

Results: [milestone 19](m19-exit.md).
