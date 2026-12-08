# Kerux roadmap

Kerux (Greek κῆρυξ, "herald") is an open-source desktop HTTP client written
in Rust, **without a webview**: a GPU-rendered native UI, instant startup and
low RAM. It covers the daily REST
work people do in Postman, keeps collections as plain text files that live in
Git, and ships a CLI that runs the same collections in CI/CD.

What sets it apart from Postman, Insomnia, Bruno and Yaak:

- Native GPU-rendered UI, no Electron and no webview (Yaak, the closest, is
  Tauri + React).
- The GUI and the CLI share the exact same engine.
- Local-first: no account, no mandatory cloud, no telemetry.
- Measurements published with every release.

## Principles (not negotiable)

1. **Local-first.** Nothing needs an account or a connection to a service of
   ours.
2. **Collections are files.** One file per request, folders are the
   collection's folders, diffs are readable.
3. **One engine.** All logic lives in `core`; the GUI and the CLI are thin
   layers. Enforced by `cargo xtask arch-check` (Phase 0,
   [milestone 2](phase-0/m02-workspace-ci.md)).
4. **The UI thread never blocks.** Network, scripts and parsing run in the
   background.
5. **Large responses are virtualized.** A response is never painted whole.
6. **Secrets stay out of the files.** Tokens live in the OS keychain; files
   hold references only.

## Budget (a requirement, not a goal)

Measured with `cargo xtask perf-bench` (Phase 0,
[milestone 4](phase-0/m04-measurement.md)). Memory is **RSS** (Working Set on
Windows), as the proposal states, except the idle line: since Gate 1 it
checks the app's **private** resident memory (private working set on
Windows, `smaps_rollup` private on Linux), because most of a GPU app's RSS
on Windows is system and driver DLL pages shared with other processes
([Phase 0 milestone 8](phase-0/m08-gate.md)). RSS and Private Bytes are
recorded next to it.

| Metric | Target | How it is measured |
|---|---|---|
| RAM idle (1 window, 1 collection open) | **≤ 60 MB** | private resident memory after 30 s without input, with a generated 500-request collection ([Q5](open-questions.md#q5)); RSS recorded |
| RAM with a 10 MB JSON response open | **≤ 150 MB** | RSS with the viewer showing the response |
| Cold start to a usable window | **< 300 ms** | process creation → first frame after which the URL bar takes input; new process, OS file cache warm; median of 20 launches ([Q6](open-questions.md#q6)) |
| Typing latency in editors | **< 16 ms** | key event → present of the frame that shows it, in the body editor, p95 ([Q7](open-questions.md#q7)) |
| Binary size | **< 40 MB** | release build with LTO, GUI binary |
| Overhead per request vs curl | **< 5 ms** | same local request, 1,000 repetitions; connection reused and startup paid once on both sides ([Q8](open-questions.md#q8)) |
| UI frame time while loading / scrolling large data | **< 16 ms** | longest frame, from `bench:stats` ([Q9](open-questions.md#q9)) |

Platforms measured: Windows (native) and Linux (WSLg, Wayland and X11 via
XWayland). macOS builds and runs its tests in CI; it is measured once a Mac
is available ([Q4](open-questions.md#q4)).

## Technical decisions

| Area | Choice | Notes |
|---|---|---|
| GUI | **GPUI + gpui-component** | Tree-sitter editor, virtualized tables and lists already there. Pre-1.0: pinned to an exact version (`gpui-kit`, see `docs/gpui-notes.md`). Kept at Gate 1 ([Phase 0 milestone 8](phase-0/m08-gate.md)); iced 0.14, the plan B, was measured there and uses more memory on every GPU backend |
| Async runtime | tokio | On a dedicated engine thread; results come back to GPUI through channels. Zed's `gpui_tokio` is a candidate bridge |
| HTTP | reqwest (hyper) + rustls | No OpenSSL (banned in `deny.toml`); timeouts, proxies, client certs. Phase timings (DNS, connect, TLS) are not exposed by reqwest: v0.1 shows total and time to first byte ([Q14](open-questions.md#q14)) |
| WebSocket (Phase 4) | tokio-tungstenite | |
| gRPC (Phase 4) | tonic + prost-reflect | `.proto` parsed at runtime with `protox` (pure Rust, no `protoc`) |
| JS scripts (Phase 3) | rquickjs (QuickJS-NG) | Behind the `ScriptEngine` trait; Boa behind a feature flag |
| Collection format | **TOML** (`toml_edit`, serde) | Decided in Phase 0 [milestone 7](phase-0/m07-collection-format.md) ([ADR 0001](adr/0001-collection-format.md)); [spec v1](collection-format.md). Saving edits the file, so comments survive |
| JSONPath | serde_json_path | RFC 9535 |
| Secrets | keyring | Mock credential store in tests; keychain → `KERUX_SECRET_<NAME>` env var, for CI ([Q11](open-questions.md#q11)) |
| History | rusqlite (SQLite, bundled) | Migrations through `PRAGMA user_version` |
| Importers | Postman v2.1, cURL, OpenAPI | Crates in the proposal (`parse_postman_collection`, `curl-parser`, `openapiv3`) need a maintenance check first ([Q15](open-questions.md#q15)) |
| CLI | clap | |
| Releases | cargo-dist | |
| License | MIT OR Apache-2.0 | Dependencies checked with `cargo-deny` |

The app is native Rust with no webview and no Electron; it is not "100% Rust":
QuickJS-NG, SQLite (bundled) and parts of rustls' crypto backend are C or
assembly, which is accepted ([Q2](open-questions.md#q2)).

## Architecture (Cargo workspace)

| Path | Package | Purpose |
|---|---|---|
| `crates/core` | `kerux-core` | collection model, variables and environments, execution, asserts, history API, view models (tree, JSON index). Defines the `HttpClient`, `ScriptEngine` and `Storage` traits. No UI and no implementation crate |
| `crates/http` | `kerux-http` | `HttpClient` with reqwest + tokio (WebSocket and gRPC later) |
| `crates/script` | `kerux-script` | `ScriptEngine` with rquickjs; Boa behind a feature (Phase 3) |
| `crates/storage` | `kerux-storage` | `Storage`: collection files, keyring, SQLite |
| `crates/import` | `kerux-import` | Postman v2.1, OpenAPI and cURL import; cURL export |
| `crates/cli` | `kerux-cli` (bin `kerux`) | CLI binary (clap) |
| `crates/gui` | `kerux-gui` (bin `kerux-gui`) | desktop binary (GPUI + gpui-component) |
| `xtask` | `xtask` | `perf-bench`, `arch-check`, bench server, fixtures |

Rule: `gui` and `cli` depend on `core` and wire in the implementation crates;
`core` depends on no implementation crate and no UI crate. Implementation
crates depend on `core`, never on each other.

## Threads

```
 UI thread (GPUI main)
   input -> views -> core commands --channel--> engine thread
   <- results (awaited in a GPUI foreground task, cx.spawn)
 GPUI background executor: response formatting, JSON index, file I/O, import
 Engine thread: tokio runtime -> HttpClient (reqwest) ; later scripts on demand
```

## Phases

| Phase | Estimate | Milestones | Exit |
|---|---|---|---|
| [0 — Feasibility spike](phase-0/README.md) | 2–3 weeks (took 3 days) | 8 | **Gate 1**: ≤ 60 MB idle, < 300 ms start, cancellable request. Fail → iced |
| [1 — Core and CLI](phase-1/README.md) | 2–3 weeks (was 4–6; re-estimated at Gate 1) | 19 | Exit round ([Q16](open-questions.md#q16)) |
| [2 — GUI MVP → v0.1](phase-2/README.md) | 3–5 weeks (was 8–10; re-estimated at Gate 1) | 16 | v0.1 released with measurements; **Gate 2**: outside users' feedback orders Phases 3 and 4 |
| [3 — Scripts and auth → v0.2](phase-3/README.md) | 6–8 weeks | 13 (high level) | v0.2 |
| [4 — More protocols → v0.3](phase-4/README.md) | 6–8 weeks | 9 (high level) | v0.3 |
| [5 — Extensibility](phase-5/README.md) | ongoing | 5 (high level) | — |

Each phase is a folder `docs/phase-N/`: a `README.md` (scope, milestone index,
budget, gate) and, for Phases 0–2, one `mNN-<name>.md` per milestone with its
goal and *Done when*, its design and, once done, its results. A milestone fits
1–3 days of one part-time person; anything larger is split.

**Critical path to v0.1:** Phase 0 m02 → m03 → m04 → m05 → m06 → m08 (Gate 1)
→ Phase 2 m02 → m03 → m04 → m06 → m10 → m11 → m15 → m16. Phase 1 runs
alongside: it starts once Phase 0 m05 and m07 are done, without waiting for
Gate 1 ([Q3](open-questions.md#q3)), and Phase 2 starts when both Gate 1 and
Phase 1's exit (m03 → m04 → m05 → m07 → m08 → m10 → m13 → m14 → m19) are
done.

## Out of scope (for now)

Cloud sync, real-time collaboration, user accounts, telemetry, a paid
marketplace. "No" is written down here when a request comes in.

## Risks

| Risk | Mitigation |
|---|---|
| GPUI changes its API before 1.0 | Pinned version; `core` has no UI; iced as plan B |
| Thin GPUI documentation | gpui-component examples and Zed's code; what is learned goes to `docs/gpui-notes.md` |
| GPUI executor + tokio integration | Solved first, Phase 0 [milestone 5](phase-0/m05-async-bridge.md) |
| Platform differences | CI on the three platforms from day one |
| Linux numbers from WSLg are not native Linux numbers | Record the GPU backend in every result; re-measure on native Linux before v0.1 ([Q4](open-questions.md#q4)) |
| The JS engine inflates RAM | Runtime on demand, limits per script (Phase 3) |
| Scope creep and burnout | Small MVP; releases every 4–6 weeks from v0.1 on ([Q18](open-questions.md#q18)); "no" written here |

## Status

### Phase 0 — done 2026-12-03

Design and milestones: [phase-0/](phase-0/README.md). **Gate 1: GPUI
stays**, at `gpui-kit =0.12.0` (`gpui-pre =0.3.15`, `zed@a36d485`). The
gate did not pass as written: idle RSS was over on every platform and
Windows startup was over on a loaded machine (276 ms when re-measured).
Most of the Windows RSS is shared system and GPU-driver pages, and iced
0.14 uses more with any GPU backend. The idle line now checks private
memory (16.2 MiB on Windows). Results and the decision:
[milestone 8](phase-0/m08-gate.md).

### Phase 1 — done 2026-12-07

Design and milestones: [phase-1/](phase-1/README.md). `kerux run` passes
`examples/basic` on the three CI runners, with a JUnit report, and adds
0.1 ms per request over curl on Windows. Results:
[milestone 19](phase-1/m19-exit.md).

### Phase 2 — in progress

Milestones: [phase-2/](phase-2/README.md). Milestone 2 is done: the
scenarios exist, and Windows startup is over budget (313.5 ms) before any
feature lands ([results](phase-2/m02-measurement.md#results)).
