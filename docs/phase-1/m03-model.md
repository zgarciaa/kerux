# Phase 1, milestone 3 — Collection model

[Phase 1](README.md) · Done 2026-12-03 · Labels: `area:core`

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

Done on 2026-12-03, in one session.

**What was built.** `kerux_core::model` (`crates/core/src/model/`):

- One type per file kind, deserialized with serde: `CollectionFile`,
  `FolderFile` (all optional; a folder with no file is
  `FolderFile::default()`), `Request` and `Environment`. Their parts:
  `Param`, `Body` (six types), `Part` / `PartContent`, `Auth` (five types,
  `ApiKeyLocation`), `Variables` (folder and request: plain values only),
  `VariableDecls` / `Variable` / `SecretRef` (collection and environment),
  `Assert` with `StatusMatch`, `HeaderCheck`, `JsonCheck`, `AssertValue`,
  `Number`, `JsonType`. `Method` and `CollectionId` are checked newtypes;
  `SPEC_VERSION = 1`.
- The loaded tree: `Collection` (file, items in display order,
  environments by file stem), `Item` (`Request(RequestEntry)` or
  `Folder`), with lookup by path (`users/create-user.toml`) and a list of
  every request with its path. `Storage` fills it in
  [milestone 5](m05-storage-read.md).
- `Sensitive`, the type of `token`, `password` and an API key's `value`:
  `Debug` and `Display` print `***`, `expose()` gives the text.

**Changes from the design.**

- The spec's rules that serde cannot express are load errors, checked
  while deserializing (`try_from` a raw struct), each with a message that
  names the key: the fields each auth and body type takes, one subject and
  one check per assert (and no check on `status` or `max_duration_ms`), a
  header compared as a string, numbers for `gt`/`ge`/`lt`/`le`, no secrets
  in folder or request variables, variable values are strings and names
  match the spec, `secret = false` declares nothing, no `inherit` in the
  collection file, statuses 100–599 and ranges `"2xx"` / `"200-299"`,
  lowercase hyphenated UUIDs (the version digit is not checked), RFC 9110
  method tokens. toml's errors add the line and column.
- `fields` (form) and `parts` (multipart) may be left out and load empty:
  the writer leaves empty arrays out, so they cannot be required.
- `Variables` and `VariableDecls` are sorted by name, not in file order:
  resolution is by name, and saving edits the file, not the model.
- The model only deserializes; no `Serialize`. [Milestone 6](m06-storage-write.md)
  writes by editing the parsed document, and new files in the spec's layout.
- `examples/basic/` did not use every part of the spec, as its README
  says: it had no `xml`, `text`, `form` or `file` body, no `api_key` auth,
  no explicit `inherit`, no folder `description` or `auth`, no disabled
  part, no collection secret and no `not_equals`, `gt`, `ge`, `lt`, `le` or
  header `exists`/`equals` assert. An `admin/` folder (API key auth, one
  request per missing body type), four numeric asserts in `get-items`, a
  disabled part and an `api_key` collection secret fill the gaps; the
  asserts hold against `bench-server`.

**Criteria.**

- Every file in `examples/` deserializes with `deny_unknown_fields`: done.
  The coverage test reads the tables of `docs/collection-format.md` (file
  keys, body and auth types with their fields and quoted values, assert
  subjects in each form with their checks) plus the fields defined in
  prose (params, parts, secret declarations), and fails naming what
  `examples/` never uses. Together the two make a field of the spec with
  no counterpart in the model a failure; checked by hand: without
  `admin/` it lists 19 gaps, and a new row in the spec fails it until an
  example uses the field, which then fails deserialization. Every ` ```toml `
  example in the spec deserializes too.
- `Debug` and `Display` print `***` for credentials, alone and inside a
  whole `Collection`: done (tests in `core`).
- No I/O in the model; `arch-check` ok. `serde` (derive) is `core`'s first
  dependency; `toml` 1.x is a dev-dependency of `kerux-storage`. Both were
  already in `Cargo.lock` through GPUI: no new package.
- Tests: 11 in `core` (redaction, tree lookup, ids, methods, names, status
  ranges), 12 in `crates/storage/tests/model.rs` (the four above, plus
  refusals for unknown keys in every file kind and every auth, body,
  variable and assert rule, and the error line). Workspace tests, clippy,
  fmt, `cargo deny check` and `arch-check` green on Windows.
- Budget: no binary uses the model yet, so nothing at run time changes.
  `perf-bench --scenario size` on Windows: GUI 24.7 MiB (< 40 MiB), the
  same as after [Phase 0 milestone 6](../phase-0/m06-large-response.md).
