# Phase 2, milestone 5 — Editing the tree

[Phase 2](README.md) · Done 2026-12-15 · Labels: `area:gui`

## Goal

Create, rename, move and delete requests and folders from the tree. Done
when GPUI tests, one per operation, check the files on disk afterwards:

- New request / folder (context menu, Mod+N) with a name prompt.
- Rename inline (F2, double click).
- Move by drag and drop, inside a folder (reorder: only the folder's
  `order` list changes, [Q12](../open-questions.md#q12)) and across
  folders.
- Delete with a confirmation, to the OS trash
  ([Q21](../open-questions.md#q21)).
- A `Conflict` from Phase 1 [milestone 6](../phase-1/m06-storage-write.md)
  shows a message and reloads; nothing is overwritten.

## Design

- Every operation is a `core` command from Phase 1; the GUI adds the
  prompts and the drag feedback only.

## Results

Done 2026-12-15, on top of [milestone 4](m04-tree.md)'s branch (both in
`main` since).

- **New request or folder**: Mod+N (in the selected folder, or the folder
  of the selected request; a new tab when no collection is open), the
  row's context menu (in its folder) and the panel's menu (top level). A
  prompt asks the name; nothing is made without one or after Esc. A new
  request is `GET` with no URL (`Request::new`) and opens in a tab with the
  focus on its URL.
- **Rename** in the row: F2 or a double click; Enter keeps the name, Esc
  drops it, a click elsewhere keeps it. The input's Enter does not reach the
  tree.
- **Move** by drag and drop: a line before or after a row, or a highlight on
  a folder (the middle half of its row) for into; below an expanded folder
  is first in it, below the last row is last at the top level. Where a drop
  goes is `kerux_core::view::tree::Tree::destination` (unit tests); a folder
  never goes into itself, and a drop that moves nothing writes nothing.
  Within a folder only its `order` changes (Q12).
- **Delete**: Delete (Cmd+Backspace on macOS) or the menu, after a
  confirmation, to the OS trash. The `trash` crate turned out to be
  unmaintained, so `kerux-storage` has its own `OsTrash` behind the GUI's
  `os-trash` feature ([Q21](../open-questions.md#q21) amended): the
  Recycle Bin through `SHFileOperationW` (the shell asks before deleting
  for good what the bin cannot take), `NSFileManager`'s `trashItemAtURL`,
  and the freedesktop.org trash (home trash, or the mount point's
  `.Trash/$uid` / `.Trash-$uid`). No new package. Tried for real on Windows
  and on WSL (home trash, and `/dev/shm` as another file system); macOS
  only compiles in CI, its ignored test was not run.
- **Tabs follow edits**: a renamed or moved request, or one in a renamed or
  moved folder, keeps its tab, edits and all, without a "changed on disk"
  flag (`Linked::moved`); the tabs of a deleted request close, or become
  drafts if they have edits.
- **Conflict**: a command that finds a file changed since it loaded writes
  nothing over it; a notice says so and the collection loads again.
- Each edit is a `core` command run on the background executor, one at a
  time, on a copy of the collection; the UI thread does no file I/O.
- GPUI tests, one per operation, check the files on disk:
  `new_requests_and_folders_are_named_in_a_prompt`,
  `names_are_edited_in_their_row`, `drag_and_drop_reorders_and_moves`,
  `deleting_asks_and_goes_to_the_trash`,
  `a_conflict_shows_a_notice_and_overwrites_nothing`. They let the file
  watcher's thread run (`allow_parking`), as the test of changes on disk
  does: the edits write files.
- Found on the way: the conflict message had a run of spaces in it (fixed),
  and `serde` 1.0.229, in `main`'s lock file, was yanked, which fails
  `cargo deny` (updated to 1.0.230 on milestone 4's branch, under this one).

**Measured on Windows 11** (release build, MiB). The milestone 4 binary was
built again and the two ran in turns, three rounds:

| Scenario | Budget | Milestone 4 | Now |
|---|---|---|---|
| Idle private, 500 requests, 30 s | ≤ 60 | 18.4–18.5 | 18.4–18.6 |
| Longest frame, opening | < 16 ms | 1.6–1.9 ms | 1.9–2.3 ms |
| Longest frame, scrolling the tree | < 16 ms | 2.5 ms | 2.6–2.7 ms |
| First frame, median of 20, collection reopened | < 300 ms | **330.5, 306.5**, 298 ms | **311, 300.5, 300 ms** |
| GUI binary | < 40 | 27.6 | 28.0 |

Startup stays at the line, over it in most rounds, as before this
milestone: the time is GPUI's ([milestone 3](m03-app-shell.md)). Idle
private with no collection: 17.2 MiB.

**Measured on WSLg** (release build, software Vulkan):

| Scenario | Budget | Wayland | X11 |
|---|---|---|---|
| Idle private, 500 requests, 30 s | ≤ 60 | **158.1 (over)** | **164.2 (over)** |
| Idle RSS, 500 requests | — | 172.5 | 169.3 |
| Longest frame, opening | < 16 ms | 2.0 ms | 1.4 ms |
| Longest frame, scrolling the tree | < 16 ms | 2.7 ms | 2.5 ms |

The memory over budget is the software renderer's, as in every milestone
since [milestone 2](m02-measurement.md). `cargo test` passes there too.

Not done: no screenshot of the prompts or the drag line (`cargo xtask
screenshot` does not open them), and the context menu has no keyboard
shortcuts shown next to its items.
