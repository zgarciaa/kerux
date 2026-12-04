# Phase 1, milestone 6 — Write collections to disk

[Phase 1](README.md) · Done 2026-12-04 · Labels: `area:storage` `area:core`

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

Done on 2026-12-04, in one session.

**What was built.**

- `kerux_core::commands` (`crates/core/src/commands.rs`): `Commands`
  (a `Storage` and a `Trash`) with `save_request`, `save_folder`,
  `save_collection`, `create_request`, `create_folder`, `rename`,
  `move_to`, `reorder` and `delete`. Each one writes through the storage
  and updates the in-memory `Collection` (items, display order, revisions,
  warnings, the paths in broken entries), so the reloaded collection
  equals the one in memory. Paths as `Collection::request` takes them;
  folders as `users/` or `users`.
- `kerux_core::slug`: the slug rule (steps 1–5) and the `-2`, `-3`, …
  candidates (step 6), compared case-insensitively. NFC through
  `icu_normalizer` (decided 2026-12-04: already in the tree through
  url → idna, so no new package in `Cargo.lock` and no new data in the
  binaries).
- `kerux_core::model::Revision`: length and 64-bit hash of a file's bytes
  as loaded or last written. On `RequestEntry`, `Folder` (`None` while it
  has no `folder.toml`), `BrokenEntry` and `Collection` (with the new
  `root`). The `Storage` trait gains `write(root, path, FileRef, Expect)`,
  `check`, `rename` (never replaces) and `create_dir`; `Trash` removes.
- `kerux_storage`: `render.rs` (the canonical layout of each file kind and
  its key order), `edit.rs` (the format-preserving merge), `atomic.rs`,
  `write.rs` (conflicts, the write side of `FolderStorage`, and
  `Permanent`, the trash of tests and the CLI). `toml_edit` is a normal
  dependency now.

**Decisions not in the design.**

- **Saving is a three-way merge.** The model as loaded and the model to
  save are both rendered in the canonical layout; only what differs
  between those two texts is applied to the file on disk. Defaults and
  hand-written forms (`enabled = true`, a compact inline table, an empty
  `query = []`) render the same on both sides, so they stay until their
  value changes. The edited text is read back and must equal the new
  model; if a merge case ever got it wrong, the canonical text is written
  instead (data over layout) and debug builds fail.
- **Arrays diff with a longest common subsequence**, with moves detected:
  a reorder moves lines, a changed param rewrites its line, and a comment
  at the end of an element's line (which `toml_edit` keeps in the next
  element's prefix) is given back to its element and moves with it.
- **Conflicts compare contents, not times**: a `Revision` per file, checked
  right before the write. The window between the check and the rename
  stays open (closing it needs locks editors do not take). A
  `folder.toml` that appeared since the load is a conflict, not a taken
  name. A delete checks every loaded file under the entry first.
- **`order` rules** (now in the spec): with an index, the list names every
  entry; without one, the name is appended to an existing list, and a
  folder with no list keeps sorting by name with no file written. Names
  with no entry are dropped whenever a list is written.
- Folders that Kerux creates or renames get `name` in `folder.toml`.
  A rename to the same name does nothing; one whose slug is the current
  file name rewrites only the name.
- A command does its steps in turn (file, rename, `order`); on an error
  the earlier steps stay done and the GUI reloads (Phase 2 milestone 5).
- `FileRef::Environment` exists and environment files are written the
  same way, but no command writes them yet: the environment editor
  (Phase 2 milestone 9) adds that, with revisions on environments.
- Windows: renames retry for up to ~1 s on "access denied" (antivirus,
  indexer). The temporary file keeps the old file's permissions; on Unix
  the directory is synced after the rename.

**Criteria.**

- Golden files: done. 13 cases in `crates/storage/tests/commands.rs`
  (save request with and without comments, save folder and collection,
  create request with and without an index and with a taken name, create
  folder, rename request and folder, move request and folder, reorder,
  delete request and folder), each on a copy of `examples/basic`, compared
  byte for byte against `tests/golden/<case>/` (34 files) with every other
  file unchanged, then reloaded with no errors or warnings and compared
  with the collection in memory. `KERUX_BLESS=1` regenerates them.
- Load → save of every file in `examples/` byte-identical: done (14
  files, environments included); also a one-value change is a one-line
  diff in each of them, and the canonical layout of every file reads back
  as the same model (three comment-free files come out byte-identical).
- Atomic writes: done. A write stopped between the temporary file and the
  rename (a panic, so no cleanup runs, as with a kill) leaves the old file
  intact and a leftover `.a.toml.<pid>-<n>.tmp` that no load reads; a
  failed rename cleans up.
- Conflicts: done. An edited file, a removed file, an edited file inside
  a folder being deleted, and a `folder.toml` that appeared all return
  `Conflict` and leave the disk as it was; after a reload the save goes
  through.
- Windows: the tests run on Windows (locally and the Windows runner);
  renames never replace (refused before `fs::rename`, which replaces a
  file everywhere and an empty directory on Unix); a change of case only
  is allowed. Green on WSL Ubuntu as well.
- Tests: 74 in `core` (18 new: revisions, slug, and 11 command tests on
  an in-memory storage that logs each file operation), 12 unit tests in
  `storage` (merge, layout, atomic writes), 7 in `tests/write.rs`, 13 in
  `tests/commands.rs`. Workspace tests, clippy, fmt, `cargo deny check`
  and `arch-check` green on Windows.
- Budget: `perf-bench --scenario size` on Windows: GUI 24.7 MiB, unchanged
  (the GUI does not call the new code yet). `load-collection` now hashes
  every file it reads: median 131.7 ms on Windows (< 200 ms), but this
  machine swung between 112 and 231 ms within minutes, so `main` and this
  branch were run alternately, five pairs of 20 loads each: medians
  112.0 / 111.0, 125.2 / 122.2, 116.4 / 120.8, 140.2 / 129.9,
  137.2 / 139.0 ms. No difference. No new package in `Cargo.lock`.
