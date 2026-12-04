---
name: collection-format
description: Change or extend the on-disk collection format (request files, folders, environments, secret references, asserts) of Kerux, with spec, golden files and round-trip tests. Use when adding a field or request kind, when a collection file loads or saves wrong, or when touching crates/storage or the serde model in crates/core.
---

# collection-format

Collections are files people commit to Git, so the format is a public
contract: a change that loses data on save or produces noisy diffs is a bug.

**Status:** TOML, spec v1 (Phase 0 milestone 7,
`docs/phase-0/m07-collection-format.md`). The model (`crates/core/src/model`),
reader (`crates/storage/src/folder.rs`) and writer exist since Phase 1
milestones 3, 5 and 6. The writer: `crates/storage/src/render.rs` (the
canonical layout of each file kind and its key order), `edit.rs` (the
format-preserving three-way merge), `write.rs` (conflicts, atomic writes);
the commands that decide what to write are `crates/core/src/commands.rs`.
A new field needs a line in `render.rs` and in its `key_order`.

## Where things live

- `docs/collection-format.md`: the spec (layout, file names, ordering,
  `version`, every field). The spec leads; code follows it.
- `docs/adr/0001-collection-format.md`: why the format was chosen.
- `crates/core`: the model types with serde derives and
  `deny_unknown_fields`.
- `crates/storage`: reading, writing (atomic, comment-preserving if the
  format allows), conflict detection.
- `examples/`: collections that follow the spec; every test fixture starts
  here.

## Steps

1. Write the change in `docs/collection-format.md` first, with an example.
   If it is not backwards compatible, bump `version` and describe how older
   files load.
2. Add or update a file in `examples/` that uses the change.
3. Tests first:
   - the example deserializes into the model;
   - load → save is byte-identical for every file in `examples/`
     (`crates/storage/tests/write.rs`);
   - a golden-file test for any command that writes the new field
     (`crates/storage/tests/commands.rs`, golden files in
     `crates/storage/tests/golden/<case>/`; regenerate with
     `KERUX_BLESS=1 cargo test -p kerux-storage --test commands` and review
     the diff);
   - an older-version file still loads (if `version` moved).
4. Implement it in `core` (model) and `storage` (I/O). Rules:
   - Stable key order and one field per line, so a one-value change is a
     one-line diff.
   - No secret value is ever written; only `SecretRef`s.
   - Saving keeps the user's comments when the format allows it.
   - Unknown fields are errors, never silently dropped.
5. Check the importers (`crates/import`) and cURL export still produce valid
   files: `cargo test -p kerux-import`.
6. `cargo test --workspace`.
7. Commit as `feat(core): ...` / `feat(storage): ...` with the spec change in
   the same commit, or `fix(storage): ...`.
