# Phase 2, milestone 6 — Request editor: URL, params, headers

[Phase 2](README.md) · Proposed · Labels: `area:gui` `area:core`

## Goal

Edit a request's method, URL, params and headers, and save it. Done when:

- URL ↔ params sync both ways, in `core` with unit tests: editing the query
  updates the table and the other way round, keeping order, disabled rows
  and encoding (spaces, `+`, Unicode, a key without a value).
- Params and headers are key/value tables with an enable toggle per row,
  add, delete and reorder.
- `{{variables}}` are highlighted in the URL and the tables; unresolved
  ones are marked (the resolver from Phase 1
  [milestone 4](../phase-1/m04-variables.md)).
- Unsaved state is shown on the tab; Mod+S saves; the saved file matches a
  golden file (GPUI test).

## Results

_Pending._
