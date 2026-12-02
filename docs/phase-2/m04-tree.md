# Phase 2, milestone 4 — Collection tree

[Phase 2](README.md) · Proposed · Labels: `area:gui` `area:core`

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

_Pending._
