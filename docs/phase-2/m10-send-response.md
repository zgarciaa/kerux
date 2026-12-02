# Phase 2, milestone 10 — Send, status and response tabs

[Phase 2](README.md) · Proposed · Labels: `area:gui`

## Goal

Send the request and see the response's metadata. Done when GPUI tests
against `bench-server` cover:

- Mod+Enter sends, Esc cancels; status, total time and size appear in a
  summary bar.
- Tabs: body (raw for now; [milestone 11](m11-json-viewer.md) formats it),
  headers, cookies, timings, asserts (results from Phase 1
  [milestone 13](../phase-1/m13-asserts.md)).
- Errors (DNS, connect, TLS, timeout) show the typed message from Phase 1
  [milestone 10](../phase-1/m10-response.md).
- Each send is in the history.
- Longest frame < 16 ms during a send and a cancel (`perf-bench --scenario
  cancel` through the real editor).

## Results

_Pending._
