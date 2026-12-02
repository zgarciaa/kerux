# Phase 2, milestone 15 — Packaging with cargo-dist

[Phase 2](README.md) · Proposed

## Goal

Release artifacts for the three platforms. Done when:

- `cargo-dist` builds the GUI and the CLI for Windows (x86_64), Linux
  (x86_64) and macOS (aarch64, x86_64) on a tag, with checksums.
- A CI check fails a release when the GUI binary is ≥ 40 MB.
- A dry-run on a test tag produces every artifact.
- Installed artifacts start and pass a smoke test (the CLI runs
  `examples/basic` against `bench-server`).

## Design

- Artifacts carry the name Kerux: the `kerux` CLI and the `kerux-gui`
  desktop app ([Q1](../open-questions.md#q1)).
- Distributed binaries are built for a baseline CPU (`x86-64-v2`), not
  `native` (brizna's lesson).
- v0.1 ships unsigned on Windows and macOS, and the README says so
  ([Q19](../open-questions.md#q19)); signing needs certificates and comes
  later.

## Results

_Pending._
