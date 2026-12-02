# Phase 2, milestone 11 — JSON viewer with folding

[Phase 2](README.md) · Proposed · Labels: `area:gui` `area:core`

## Goal

Formatted, highlighted, foldable JSON on top of the Phase 0 line index. Done
when:

- Fold / unfold any object or array, fold all, unfold all; the fold index
  lives in `core` with unit tests (nested folds, folding the root, unfolding
  inside a folded parent).
- Pretty / raw toggle; copy the whole body or a node's value.
- Non-JSON bodies show as text (with Tree-sitter highlighting for XML and
  HTML if gpui-component has it at the pinned rev).
- `perf-bench --scenario large-json`: ≤ 150 MB RSS; longest frame < 16 ms
  while folding the root of a 10 MB response and while scrolling.

## Results

_Pending._
