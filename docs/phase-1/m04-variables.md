# Phase 1, milestone 4 — Variables and inheritance

[Phase 1](README.md) · Proposed · Labels: `area:core` `good first issue`

## Goal

`{{name}}` interpolation with inheritance collection → folder → request and
the active environment. Done when table-driven tests cover:

- Precedence, highest first: CLI `--var` > request > folder (innermost
  first) > environment > collection ([Q10](../open-questions.md#q10)).
- Interpolation in the URL, params, headers, body (every type) and auth
  fields.
- A variable whose value uses another variable; a cycle is an error naming
  the cycle (no stack overflow).
- An unresolved variable is an error that lists every missing name and where
  it is used; `--allow-unresolved` (CLI) leaves it as text.
- Escaping: `\{{x}}` stays literal.
- Secrets resolve through `SecretRef` (stubbed here, real in
  [milestone 11](m11-secrets.md)) and are never copied into error messages.

## Design

- A `Scope` chain built once per run; resolution is a pure function in
  `core`, so the GUI's highlighting of unresolved variables (Phase 2) reuses
  it.
- The environment sits below request and folder values, so a request can
  override a `base_url` the environment sets, and above the collection's
  defaults (Postman's order between those two).

## Results

_Pending._
