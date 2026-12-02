# Phase 0, milestone 7 — Collection format decision

[Phase 0](README.md) · Proposed · Labels: `area:core` `area:storage`

## Goal

Choose YAML or TOML and write version 1 of the collection format. Done when:

- `docs/adr/0001-collection-format.md` compares both formats on the same
  sample set: a GET with query params, a POST with a multi-line JSON body, a
  multipart form with a file, Bearer auth with a secret reference,
  declarative asserts (status, header, JSONPath), variables at collection,
  folder and request level, and an environment file.
- `docs/collection-format.md` (spec v1) defines the folder layout, file names
  and how request names map to them, ordering inside a folder (an `order`
  list in each folder's metadata file, [Q12](../open-questions.md#q12)), the
  `version` field, every request field, environments, secret references,
  asserts (a section of the request file) and auth inheritance (`inherit` by
  default, or `none`; [Q13](../open-questions.md#q13)).
- `examples/basic/` is a collection that follows the spec; later milestones
  use it as their fixture.
- A test parses every file of `examples/basic/` with the chosen crate and
  serializes it back byte for byte.

## Design

Criteria, weighed in the ADR (this document makes no choice):

- Diffs: one field per line, stable key order, no reflow when one value
  changes.
- Multi-line bodies without escaping (TOML multi-line literal strings, YAML
  block scalars).
- Error messages with file, line and column.
- Saving from the GUI keeps the user's comments and layout (`toml_edit` does
  this; check what exists for YAML).
- Crate health: `serde_yaml` is archived (2024); the candidates are its forks
  (`serde_yaml_ng`, `serde_norway`) or `saphyr`; `toml` and `toml_edit` are
  maintained.
- Typing pitfalls (YAML 1.1 `no` → `false`, unquoted versions and times).
- What the other tools do (Bruno's `.bru`, Yaak, HTTPie), for import and
  for people moving over.

## Results

_Pending._
