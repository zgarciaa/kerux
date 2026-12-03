# Phase 1, milestone 3 — Collection model

[Phase 1](README.md) · Proposed · Labels: `area:core`

## Goal

The types of spec v1 in `core`: `Collection`, `Folder`, `Request` (method,
URL, params, headers, body, auth, asserts, variables), `Environment`,
`SecretRef`. Done when:

- Every file in `examples/` deserializes into the model with
  `deny_unknown_fields`, and a test fails when a field of the spec has no
  counterpart in the model (the spec's example list drives it).
- `Debug` and `Display` of anything that holds a secret print `***` (test).
- The model has no I/O: `core` still passes `arch-check`.

## Design

- `serde` derives live in `core` (serde is not an implementation crate); the
  file format crate (`toml_edit`, [ADR 0001](../adr/0001-collection-format.md))
  lives in `storage`.
- Ids: a request is identified by its path inside the collection; moves and
  renames are path changes handled by [milestone 6](m06-storage-write.md).
- Unknown future fields: rejected in v1 (`deny_unknown_fields`), so a newer
  file read by an older build fails loudly instead of losing data on save.

## Results

_Pending._
