# Phase 2, milestone 4 — Collection tree

[Phase 2](README.md) · Done 2026-12-15 · Labels: `area:gui` `area:core`

## Goal

Open a collection folder and browse it. Done when:

- Open from a folder dialog and from a recent list; the last one reopens at
  start.
- The tree is virtualized: `perf-bench --scenario collection` scrolls the
  500-request tree with frames < 16 ms.
- The tree view model (expand state, selection, flattening for the list) is
  in `core` with unit tests; the GUI test clicks a request and a tab opens
  with it.
- Changes made outside the app (a `git checkout`, an editor) show up within
  1 s; a request open with unsaved edits is flagged instead of being
  replaced (test writes files behind the app).
- Broken files from Phase 1 [milestone 5](../phase-1/m05-storage-read.md)
  show as broken with their error.

## Design

- File watching with the `notify` crate on a background thread, debounced;
  reloads go through `Storage`.

## Results

Done 2026-12-15, recorded after [milestone 5](m05-tree-edit.md), which was
built on this one's branch; both are in `main`.

- **Open**: the Collection panel opens a folder from a dialog or from the
  recent list (`State::recent_collections`, the last 8). The last
  collection reopens at start, its files read while GPUI starts, and tabs
  linked to its requests come back with it. A folder that holds no
  collection shows a notice.
- **Tree view model** in `kerux_core::view::tree::Tree`: entries by path in
  display order, expand state (folders start collapsed), selection, key
  moves and the visible rows flattened for a virtualized list; a reload
  keeps what is still there. Unit tests, among them 500 requests in 130
  folders flattened.
- **Virtualized tree** in `crates/gui/src/collection_view.rs`, with the keys
  (up, down, left, right, Enter). A click or Enter on a request opens it:
  the blank tab takes the first one, the next get tabs of their own, and a
  request already open switches to its tab.
- **Changes on disk**: `kerux_storage::Watcher` (`notify =9.0.0`, behind
  the `watch` feature, which only `kerux-gui` turns on: the `kerux` binary
  goes without it) calls back once changes settle for 150 ms; names that
  start with `.` (`.git`) and reads do not count. The collection loads
  again through `Storage`. A tab without edits follows its file; one with
  edits keeps them and is flagged (changed, removed, broken) by
  `tabs::Linked`.
- **Broken files** show in the tree with their path, line and column.
- GPUI tests: `a_collection_opens_and_a_click_opens_a_request` (the dialog,
  a broken file with its error, tabs, keys, the state saved),
  `the_last_collection_reopens_with_its_tabs`,
  `changes_on_disk_show_up_and_edits_are_kept` (files written behind the
  app show up in under 1 s; a removed and a broken file flag their tabs),
  `a_folder_without_a_collection_shows_a_notice`. The watcher's own test
  checks that a burst of changes is one call within a second.
- `cargo xtask screenshot` has a `collection` screen (`examples/basic`,
  `Log in` open): 16 captures written on Windows; the collection ones
  reviewed in both themes at 100 % and 150 %. The request opened by the
  bench op is not selected in the tree: the op opens it without a click.
- Bench ops `open`, `reopened`, `request` and `scroll-tree`: the
  `collection` scenario and `startup`'s reopened collection measure since
  this milestone.

**Measured on Windows 11** (release build, MiB), in the rounds of
[milestone 5](m05-tree-edit.md#results), which built this milestone's
binary again and ran the two in turns:

| Scenario | Budget | Milestone 4 |
|---|---|---|
| Idle private, 500 requests, 30 s | ≤ 60 | 18.4–18.5 |
| Longest frame, opening | < 16 ms | 1.6–1.9 ms |
| Longest frame, scrolling the tree | < 16 ms | 2.5 ms |
| First frame, median of 20, collection reopened | < 300 ms | **330.5, 306.5**, 298 ms |
| GUI binary | < 40 | 27.6 |

Startup is at the line, over it in two rounds of three, as since
[milestone 2](m02-measurement.md): the time is GPUI's
([milestone 3](m03-app-shell.md)).

**WSLg** was not measured with this milestone alone; with milestone 5 on
top, the tree's frames are within budget and the memory is over it, the
software renderer's as before (see [milestone 5](m05-tree-edit.md#results)).
