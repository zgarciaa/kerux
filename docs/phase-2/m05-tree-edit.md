# Phase 2, milestone 5 — Editing the tree

[Phase 2](README.md) · Proposed · Labels: `area:gui`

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

_Pending._
