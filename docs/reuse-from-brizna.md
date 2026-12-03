# What this project takes from brizna

[brizna](https://github.com/zgarciaa/brizna) (public since 2026-12-03;
local folder `../terminal`) is the owner's Rust terminal. This project copies its way of
working, not its code: brizna is Windows-only on raw D3D11 and ConPTY, with
no async runtime, while this project is cross-platform on GPUI with tokio.

| Item | In brizna | Here |
|---|---|---|
| Planning | `docs/ROADMAP.md` + `docs/phase-N/README.md` (scope, milestone table with status, budget, gate) + `mNN-<name>.md` (Goal / *Done when*, Design, Results) | Same layout. Milestones sized to 1–3 part-time days; Size, Area and good-first-issue columns added for when they become GitHub issues |
| Milestone pattern | m01 design, m02 "measurement first", last = gate round | Same in every phase |
| Budget as a requirement | RAM table in the roadmap, checked by `cargo xtask mem-bench`, exit 1 over budget | `cargo xtask perf-bench`: RSS (plus private), startup, binary size, frame time, typing latency, CLI overhead |
| Bench ops | `BRIZNA_BENCH=1`, `bench:<op>` through window titles, `bench op=…` acks on stderr, unanswered ops reported as `skipped` | `KERUX_BENCH=1`, `bench:<op>` through stdin, same acks and `skipped` rule |
| `frame_max_us` | start of frame to just before present | Same definition |
| CLAUDE.md | hard rules, layout table, commands, conventions, git conventions | Same structure ([CLAUDE.md](../CLAUDE.md)) |
| Skills | `mem-bench` (run, interpret, report), `vt-sequence` (test-first domain workflow) | `perf-bench` (from `mem-bench`), `collection-format` (from `vt-sequence`'s test-first steps) |
| Workspace | resolver 3, edition 2024, `[workspace.dependencies]`, `publish = false`, release `lto = "fat"`, `codegen-units = 1`, `profiling` profile, `xtask` alias | Same, without `panic = "abort"` (a panic in a request must not close the window) and without `target-cpu=native` (binaries are distributed) |
| Theme tokens | dark and light tokens with WCAG contrast tests | Same tests on the GUI's tokens |
| Deterministic corpus | `brizna_term::corpus` for repeatable benchmarks | `xtask` generates the 10 MB JSON, the 500-request collection and the 10k history from fixed seeds |
| Conventions | English everywhere, Conventional Commits with scope = crate name without prefix, one logical change per commit, "ask before adding a dependency" | Same |

Not taken: the D3D11 renderer, ConPTY, the grid and VT code, the
Windows-only measurement APIs (PDH), the custom title bar.
