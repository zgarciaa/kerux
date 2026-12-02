# Phase 1, milestone 9 — Basic, Bearer and API key auth

[Phase 1](README.md) · Proposed · Labels: `area:http` `area:core`
`good first issue`

## Goal

Basic, Bearer and API key (as a header or a query param) auth. Done when:

- `bench-server` receives the right `Authorization` header or query param for
  each type, with variables and secrets resolved.
- Inheritance follows spec v1 ([Q13](../open-questions.md#q13)): a request
  set to inherit uses its folder's or collection's auth; one set to none
  sends none.
- A test captures the `tracing` output of a run and asserts that no token,
  password or key appears in it.

## Design

- Auth is applied in `core` while building the `PreparedRequest`, so the CLI
  and the GUI get the same result and the history can record "Bearer ***".

## Results

_Pending._
