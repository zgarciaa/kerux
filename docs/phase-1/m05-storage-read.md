# Phase 1, milestone 5 — Read collections from disk

[Phase 1](README.md) · Proposed · Labels: `area:storage`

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

_Pending._
