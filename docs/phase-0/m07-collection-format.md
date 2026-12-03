# Phase 0, milestone 7 — Collection format decision

[Phase 0](README.md) · Done 2026-12-03 · Labels: `area:core` `area:storage`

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

Done on 2026-12-03, in the same session as milestone 6; the session's time
was not split between the two.

**Decision: TOML**, chosen by the owner from the comparison in
[ADR 0001](../adr/0001-collection-format.md). What decided it: saving from
the GUI edits the parsed file with `toml_edit`, so the user's comments and
layout survive, while YAML would rest on a young editing crate; and TOML
quotes every string, so `"{{base_url}}…"` and numeric strings need no
quoting rules. Accepted costs: asserts are more verbose, there is no null
(`type = "null"` checks for one), and Bruno 3 users know YAML
(OpenCollection).

**What was written.**

- `docs/adr/0001-collection-format.md`: the seven samples of the goal in
  both formats, the criteria table, the decision and its consequences.
- `docs/collection-format.md`, spec v1: layout, the slug rule for file
  names, `order` lists, every key of the collection, folder, request and
  environment files in write order, bodies (`json`, `xml`, `text`, `form`,
  `multipart`, `file`), auth (`inherit`, `none`, `bearer`, `basic`,
  `api_key`), variables and secrets, asserts, how Kerux writes files, and
  the `version` rule.
- `examples/basic/`: a collection file, a top-level request, a `users/`
  folder with four requests, two environments, a file for the multipart
  body and a README the loader must ignore. Its requests target
  `bench-server`.
- `crates/storage/tests/examples.rs`: every `.toml` file parses with
  `toml_edit` and is written back byte for byte (LF, one final newline);
  changing one value in the parsed document is a one-line diff with the
  comments kept; the top-level keys of every file follow the spec's order;
  `version = 1` and a lowercase UUID `id`; every `order` list names exactly
  the entries on disk. `toml_edit` 0.25 (`parse`, `display`) is a
  dev-dependency of `kerux-storage` until Phase 1 milestone 5; it was
  already in `Cargo.lock` through GPUI's tree.

**Decided in the spec, for review.** The open questions did not settle
these; the spec does, and Phase 1 can still change them before the reader
exists:

- The root file is `collection.toml` (it marks the collection); folder
  files are `folder.toml` and optional; `environments/` is reserved;
  directories without requests are not folders (so `files/` holds
  attachments).
- `order` names folders with a trailing slash (`"users/"`).
- The query string lives in `query = [...]`, not in `url`, so a parameter
  is a one-line diff and disabled ones have a place; a hand-written `?` in
  the URL still works.
- A secret is a variable declaration, `api_token = { secret = true }` with
  an optional `env = "…"` for CI, allowed in the collection file and
  environment files; requests use it as `{{api_token}}`. The keychain key
  is collection `id` + environment + name (Phase 1 milestone 11).
- Variable values are strings only.
- Asserts are `[[asserts]]` blocks with one subject (`status`, `header`,
  `jsonpath`, `max_duration_ms`) and one check; a JSONPath must select
  exactly one node for every check but `exists`.
- File paths are relative to the collection folder; absolute and `../`
  paths load with a warning.
- `version` lives only in `collection.toml` and covers the whole
  collection.

**Criteria.**

- ADR comparing both formats on the sample set: done.
- Spec v1 with layout, file names, ordering ([Q12](../open-questions.md#q12)),
  `version`, every request field, environments, secret references, asserts
  and auth inheritance ([Q13](../open-questions.md#q13)): done.
- `examples/basic/` follows the spec: done; the test checks the parts that
  can be checked without a model (key order, order lists, `version`, `id`).
- Byte-for-byte round trip of every file with the chosen crate: done
  (`cargo test -p kerux-storage`), green on Windows and WSL Ubuntu.
