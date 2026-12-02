# Kerux

Kerux (Greek κῆρυξ, "herald") is an open-source desktop HTTP client in Rust
with a native, GPU-rendered UI (no Electron, no webview), collections stored
as plain files you can keep in Git, and a CLI (`kerux`) that runs the same
collections in CI.

- **Local-first:** no account, no cloud, no telemetry.
- **Fast and light by design:** ≤ 60 MB idle, < 300 ms to a usable window
  ([budget](docs/ROADMAP.md#budget-a-requirement-not-a-goal)), measured and
  published with every release.
- **One engine** for the GUI and the CLI.

Status: **Phase 0 proposed** (feasibility spike). No code yet. See
[docs/ROADMAP.md](docs/ROADMAP.md) and [docs/phase-0/](docs/phase-0/README.md).

## License

Dual-licensed under MIT or Apache-2.0 (license files added in Phase 0,
milestone 2).
