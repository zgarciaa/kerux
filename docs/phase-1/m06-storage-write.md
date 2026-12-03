# Phase 1, milestone 6 — Write collections to disk

[Phase 1](README.md) · Proposed · Labels: `area:storage` `area:core`

## Goal

Create, save, rename, move, reorder and delete requests and folders through
`core` commands, writing files that diff well; a reorder rewrites only the
folder's `order` list ([Q12](../open-questions.md#q12)). Done when:

- Golden-file tests: each command on `examples/basic/` produces exactly the
  expected tree and bytes.
- Load → save of every file in `examples/` is byte-identical.
- Writes are atomic (temporary file in the same folder, then rename); a test
  kills the write between the two steps and the old file is intact.
- Saving a file that changed on disk since it was loaded returns a
  `Conflict` error instead of overwriting it (test edits the file behind
  the model's back).
- The tests run on the Windows runner too (rename-over-existing and file
  locking differ there).

## Design

- File names come from request names with the slug rule of spec v1;
  collisions get a numeric suffix.
- The format keeps comments (`toml_edit`, [ADR 0001](../adr/0001-collection-format.md)): saving edits the
  existing document instead of re-serializing it, so the user's comments
  survive.
- Delete is permanent in `core` commands (tests, CLI); the GUI passes a
  `Trash` implementation that moves files to the OS trash
  ([Q21](../open-questions.md#q21)).

## Results

_Pending._
