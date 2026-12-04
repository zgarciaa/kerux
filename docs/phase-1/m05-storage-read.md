# Phase 1, milestone 5 — Read collections from disk

[Phase 1](README.md) · Done 2026-12-03 · Labels: `area:storage`

## Goal

`Storage::open(path)` loads a collection folder into the model. Done when:

- `examples/basic/` loads, and the tree (folders, requests, order) matches
  the spec's description of it.
- A malformed request file produces an error with its path, line and column;
  the rest of the collection still loads and that request is marked broken
  (test with a fixture holding one bad file).
- Files the spec does not know (a README, `.git`) are ignored, not errors.
- Loading a generated collection of 1,000 requests takes < 200 ms in release
  (recorded on Windows and WSL; it becomes a budget row only if Phase 2's
  idle measurement needs it).

## Design

- `Storage` is the trait in `core`; this crate implements it for folders.
- Parsing per file is independent, so a later version can parallelize it;
  this one is sequential and measured.

## Results

Done on 2026-12-03, in one session.

**What was built.**

- `kerux_core::storage` (`crates/core/src/storage.rs`): the `Storage`
  trait (`open(path) -> Result<Collection, OpenError>`, `Send + Sync`,
  blocking: callers run it off the UI thread) and the spec rules any
  implementation applies, as pure functions with unit tests: `arrange`
  (the `order` list, then the rest by name on disk) and `path_problem` /
  `request_warnings` (absolute paths, `../` out of the collection, `\`).
- `kerux_core::model`: `FileError` (path in the collection, `Position`
  with line and column from 1, columns in characters; prints
  `users/bad.toml:3:7: message`), `Warning`, `Item::Broken(BrokenEntry)`
  (kind, name on disk, error), and on `Collection` the
  `broken_environments` and `warnings` fields and `errors()`.
- `kerux_storage::FolderStorage` (`crates/storage/src/folder.rs`): opens
  a collection by its folder or by its `collection.toml`, reads `version`
  first, then the tree and `environments/`, one file at a time.
  `toml` and `kerux-core` are now normal dependencies of `kerux-storage`;
  `toml_edit` stays a dev-dependency until milestone 6 writes files.
- `cargo xtask perf-bench --scenario load-collection`: generates a
  collection of 1,000 requests (`xtask::fixtures::collection`, 20 folders
  of 50, each `order` reversed so ordering does work) and times
  `kerux-storage`'s `load-collection` example in release.
- The variables test (milestone 4) now loads `examples/basic` through
  `FolderStorage` instead of its own loader.

**Decisions not in the design.**

- A malformed request is an `Item::Broken` in its place in the tree, so
  the GUI can show it and its error; `requests()` and `request(path)` skip
  it. A malformed `folder.toml` breaks the whole folder: its entries are
  not loaded, because without the folder's variables and auth they would
  resolve to other values (a collection `base_url` and token instead of the
  folder's). A malformed environment goes to `broken_environments`, not
  `environments`, so it cannot be selected.
- Only a collection that cannot be opened is an error: missing path, no
  `collection.toml`, unreadable folder, `collection.toml` that does not
  load, or a newer `version`. `version` is read first with a lenient probe,
  so a newer file with keys this build does not know is refused with the
  "update Kerux" message, not an unknown-key error. `version = 0` is
  refused (versions start at 1); the model alone accepted it.
- A file that is not UTF-8 is broken at its first bad byte (line and
  column of it). Names that are not UTF-8 are ignored with a warning.
- Links to files are followed; links to directories are not (a link loop
  cannot hang the load), with a warning unless the name starts with `.`.
- Unlisted entries sort by their name on disk without the folder's `/`
  (`users` before `users-old.toml`), the reading of the spec's "sorted by
  file name".
- Warnings are sorted by path, so their order does not depend on the
  platform's `read_dir` order.

**Criteria.**

- `examples/basic/` loads, and its tree (names, folders, order) and
  environments match the spec's description: done
  (`crates/storage/tests/open.rs`), with no errors or warnings; opening by
  `collection.toml` gives the same collection.
- A malformed request produces an error with its path, line and column,
  and the rest loads with that request marked broken: done, with three
  bad files (TOML syntax, unknown key, a model rule), plus a broken
  `folder.toml`, a broken environment, CRLF files and a non-UTF-8 file.
- Files the spec does not name are ignored: done (README, `.git/`,
  `.vscode/`, `files/`, an empty directory, other files in
  `environments/`); below the top level `environments/` is a folder and
  `collection.toml` a request, as the spec reads.
- 1,000 requests load in < 200 ms in release: done. Median of 20 loads
  after one warm-up, in one process:

  | Platform | Median | Slowest |
  |---|---|---|
  | Windows | 117.6 ms | 139.1 ms |
  | WSL Ubuntu (ext4) | 16.0 ms | 25.9 ms |

  On Windows the time is opening and reading 1,021 files (antivirus
  scanning included), not parsing: the same code takes a seventh of it on
  WSL. Parsing in parallel would help Windows most; it is not needed for
  the criterion, so loading stays sequential. Not a budget row
  ([Phase 2](../phase-2/README.md) decides).
- Tests: 56 in `core` (10 new: positions, diagnostics, order, broken
  entries, path warnings, open errors), 12 in
  `crates/storage/tests/open.rs`, the generated collection loads whole, and
  a parser test in xtask. Workspace tests, clippy, fmt, `cargo deny check`
  and `arch-check` green on Windows; `core`, `storage` and `xtask` tests
  green on WSL Ubuntu.
- Budget: no binary links `kerux-storage` yet (the CLI uses it from
  milestone 14, the GUI in Phase 2), so idle memory, startup and binary
  size do not change. No new package in `Cargo.lock`.
