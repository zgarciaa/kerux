# Phase 1, milestone 13 — Declarative asserts

[Phase 1](README.md) · Proposed · Labels: `area:core` `good first issue`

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

_Pending._
