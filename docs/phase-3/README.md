# Phase 3 — Scripts and auth → v0.2

Proposed 2026-12-01, at a high level: milestone files are written when the
phase starts, after Gate 2 confirms its place
([Q17](../open-questions.md#q17)). Estimate: 6–8 weeks part-time.

Pre-request and test scripts in JavaScript with rquickjs, covering the most
used part of Postman's `pm.*` API with a published compatibility table; a JS
runtime created on demand and dropped afterwards, with time and memory
limits per script; OAuth2 (authorization code with PKCE, client
credentials) and client certificates. *Gate: v0.2 released; idle and the
other budget rows unchanged; a script run returns its memory.*

## Milestones

| # | Milestone | Area | Done when (summary) |
|---|---|---|---|
| 1 | Phase 3 design | docs | milestone files written, budget rows for scripts agreed |
| 2 | Measurement first | script | `perf-bench --scenario script`: RSS before, during and after 1,000 script runs; baseline |
| 3 | `ScriptEngine` and the rquickjs runtime | core, script | runtime created per run and dropped; RSS back to idle within a recorded margin |
| 4 | Limits | script | a `while(true)` script stops at the time limit; an allocation loop stops at the memory limit; the UI never blocks |
| 5 | Pre-request scripts | core, script | `pm.environment`, `pm.variables`, `pm.collectionVariables` get / set; `pm.request` edits reach the prepared request |
| 6 | Test scripts | core, script | `pm.test`, `pm.response`, the `pm.expect` subset ([Q23](../open-questions.md#q23)); results join the declarative asserts in the CLI, JUnit and the GUI |
| 7 | Compatibility table and Postman scripts | import, docs | `docs/pm-compat.md` generated from the test suite; Postman import keeps scripts and runs the supported ones |
| 8 | Boa behind a feature flag | script | the same script test suite passes with `--features boa` |
| 9 | OAuth2 client credentials | core, http | token fetched, cached in the keychain, refreshed on expiry (tests against a local mock IdP) |
| 10 | OAuth2 authorization code + PKCE | core, http, gui | system browser + loopback redirect; state and PKCE verified; refresh tokens |
| 11 | Client certificates and custom CA | http | PEM and PKCS#12 client certs per host; extra CA bundle; mTLS test against `bench-server` |
| 12 | GUI for scripts and OAuth2 | gui | script editors with JS highlighting, console output, test results tab, OAuth2 forms |
| 13 | Gate round and v0.2 | — | budget rows measured, v0.2 tagged with measurements |

Notes:

- `pm.expect` is our own JS prelude with the Chai chains Postman
  collections use most, precompiled to QuickJS bytecode; Chai itself only if
  it measures within budget and users ask ([Q23](../open-questions.md#q23)).
- A panic or an exception in a script must never close the app; the engine
  boundary of Phase 0 [milestone 2](../phase-0/m02-workspace-ci.md) catches
  it.
