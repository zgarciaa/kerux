# Kerux

Open-source desktop HTTP client in Rust: native GPU UI with
GPUI + gpui-component, no webview, collections as plain files in Git, and a
CLI that runs the same collections in CI.
Roadmap, budget, decisions and architecture: [docs/ROADMAP.md](docs/ROADMAP.md).
Each phase is a folder, `docs/phase-N/`: a `README.md` (scope, milestone index,
budget, gate) and one `mNN-<name>.md` per milestone with its goal, design and
results. Implementing a milestone needs the README, its file and the earlier
milestones it cites, not the whole phase. Unsettled points are in
[docs/open-questions.md](docs/open-questions.md): do not invent an answer to
one; follow its *Proposed* line and say so, or ask.

Status: Phase 0 done. Milestone 2 (workspace, licenses, CI) done
2026-12-02 (macOS CI green since 2026-12-03). Milestone 3 (GPUI window)
done 2026-12-02: `kerux-gui` opens the Phase 0 window. Milestone 4 (measurement) done
2026-12-02: `cargo xtask perf-bench` and `bench-server` work; the empty
window's baseline is over the idle budget on every platform (see
`docs/phase-0/m04-measurement.md`). Milestone 5 (async bridge) done
2026-12-03: `HttpClient` in `core`, `HttpEngine` (reqwest + rustls,
current-thread tokio on the engine thread) in `http`, Send / Cancel in the
window. Milestone 6 (large response viewer) done 2026-12-03: JSON line
index in `core::view::json`, virtualized viewer; `large-json` within budget
on Windows, RSS over on WSLg (its idle baseline already is). Milestone 7
(collection format) done 2026-12-03: **TOML**, spec v1 in
`docs/collection-format.md`, ADR 0001, `examples/basic/`. `script`
is still an empty skeleton. Milestone 8 (Gate 1) done 2026-12-03: **GPUI stays**
(`gpui-kit =0.12.0`); the idle budget line checks private memory, not RSS
(16.2 MiB on Windows; WSLg over, lavapipe); CI green on Windows, Ubuntu
and macOS. Phase 1 milestone 2 (measurement first) done 2026-12-03:
`perf-bench --scenario cli-overhead` records the curl baseline (~0.3–0.46
ms per request), the `kerux run` side is `skipped` until milestone 14.
Milestone 3 (collection model) done 2026-12-03: `kerux_core::model`, serde
derives with `deny_unknown_fields`, spec rules checked on load,
credentials print `***`; `examples/basic/` now covers every part of spec
v1 (`admin/` folder). Milestone 4 (variables) done 2026-12-03:
`kerux_core::vars` (`Scope`, `Resolver`, `\{{` escapes, 64-level limit,
`SecretStore` stubbed by `NoSecrets`). Milestone 5 (read collections)
done 2026-12-03: `Storage` trait in `core`, `kerux_storage::FolderStorage`;
a bad file is an `Item::Broken` with path, line and column (a bad
`folder.toml` breaks its whole folder); 1,000 requests load in 118 ms on
Windows, 16 ms on WSL (`perf-bench --scenario load-collection`). Milestone
6 (write collections) done 2026-12-04: `kerux_core::commands` (save,
create, rename, move, reorder, delete), `kerux_core::slug` (NFC via
`icu_normalizer`), a `Revision` per file for conflicts; `storage` edits
files with a three-way `toml_edit` merge, writes atomically, golden files
in `crates/storage/tests/golden/`. Milestone 7 (methods, params and
headers) done 2026-12-04: `kerux_core::prepare` (query encoded once),
`SendOptions` (timeout, redirects; not in the file, Q28 proposed), the
engine follows redirects itself, proxies from the environment and the
system; `bench-server` has `/redirect/<n>`, `/redirect-to` and a local
proxy (`server::spawn_proxy`). Milestone 8 (request bodies) done
2026-12-04: `prepare` encodes every body type into a `RequestBody` of
bytes and file chunks (paths resolved against `Scope::root`), the engine
checks files first (`HttpError::BodyFile`) and streams them with a
`Content-Length` (100 MiB: peak RSS +2–4 MiB); `bench-server` has `/sink`
and `/echo`'s `body_hex`. Milestone 9 (auth) done 2026-12-05: `Scope`
resolves `inherit` (`Scope::inherited_auth`), `prepare` applies Basic,
Bearer and API key (a header set by hand wins, Q29); `vars::Text::shown`
and `PreparedRequest::redaction` give every secret as `***` (`Bearer ***`)
for logs and history; `kerux-http` emits `tracing` `debug` events with
the shown forms and drops secret headers on cross-origin redirects.
Milestone 10 (response model) done 2026-12-05: `Response` has reason,
cookies, sizes (headers, wire, decoded) and timings (first byte, total);
`kerux-http` decodes gzip, deflate and br as the body arrives (flate2,
brotli-decompressor), the 100 MiB cap on decoded bytes; `HttpError` is
`{ url (shown), kind }` with DNS, connect, TLS and decode kinds;
`kerux_core::cookie` parses `Set-Cookie` and keeps a per-collection
`CookieJar` (`SendOptions::cookies`); `bench-server` has `/respond`.
Milestone 11 (secrets) done 2026-12-06: `vars::Keychain` and
`SecretChain` (keychain → `env` / `KERUX_SECRET_<NAME>` → error; a failing
keychain falls through, an empty variable is unset),
`Commands::set_secret` / `forget_secret` / `save_environment`,
`EnvironmentEntry` with a revision; `kerux_storage::OsKeychain` over
`keyring-core` (entries: service `kerux`, user `<id>/<env>/<name>`), mock
store in tests. Milestone 12 (history) done 2026-12-06:
`kerux_core::history` (`Entry::new` redacts the request and what the
response repeats of it, `History` trait), `Redaction` carries the shown
body and the secret values; `kerux_storage::SqliteHistory` (rusqlite
bundled, one thread, `history.db` in the local data folder, 1,000 entries
by default, 1 MiB of bodies each); nothing calls it yet (Q30: the
CLI does not). Milestone 13 (declarative asserts) done 2026-12-07:
`kerux_core::asserts::check` gives a `TestResult` per assert (JSONPath with
`serde_json_path`), secrets hidden through `kerux_core::redact`; asserts
take variables (Q31) and travel resolved in `PreparedRequest::asserts`.
Milestone 14 (CLI `run`) done 2026-12-07: `kerux_core::run` (`Run::new`
checks, `Run::execute` sends in order and emits `Event`s, each secret read
once), `kerux run` with `clap` (exit codes 0, 1, 2; only the files a run
needs have to load), `insta` snapshots in `crates/cli/tests/snapshots/`; a
`--var` over a declared secret is hidden; no history (Q30); overhead vs
curl 0.16 ms per request on Windows.
Milestone 15 (CLI JUnit report) done 2026-12-07: `--reporter junit`
(`crates/cli/src/junit.rs`, XML written by hand) to `--output`, or alone to
stdout; one `<failure>` per request with all its failed asserts, requests
left out by `--bail` are `<skipped>`; the tests check it with `xmllint`
against Jenkins's `junit-10.xsd` (skipped where `xmllint` is missing,
required on the Linux and macOS CI).
Milestone 16 (import cURL) done 2026-12-07: `kerux_import::curl::parse`
gives a `Request` and warnings; own parser for bash (`$'…'`) and `cmd`, no
new dependency; `{{name}}` stays a variable, the auth is never `inherit`,
credentials stay as text in memory, whatever saves them moves them to
secrets first (Q32);
`tests/against_curl.rs` compares with curl itself.
Milestone 17 (export to cURL) done 2026-12-07: `kerux_import::curl::export`
gives a bash command with `{{name}}` kept or resolved (`Names`) and secrets
as `***` or included (`Secrets`; hidden ones are never read); the inherited
auth is written out, there is no `-L`, and what curl cannot send is an
`ExportError`; `tests/against_curl.rs` runs the commands with bash (Unix).
Milestone 18 (import Postman v2.1) done 2026-12-07:
`kerux_import::postman::parse` gives a `NewCollection` and a report, read
from `serde_json::Value`; `Commands::create_collection` writes it in an
empty folder after `NewCollection::move_secrets` turned its credentials into
secrets (Q32); `kerux import postman` with `--possible-secrets move|keep`
and `--no-keychain` (always in tests). Spec v1 has `[scripts]` (Q33): kept,
not run until Phase 3, `kerux run` warns.
Milestone 19 (exit round) done 2026-12-07, and with it **Phase 1**:
`check.yml` runs `examples/basic` with the CLI and uploads the JUnit report;
loading or saving a literal credential in an `[auth]` gives a warning
(`kerux_core::storage::auth_warning`); `perf-bench --scenario cli-memory`.
Phase 2 milestone 2 (measurement first) done 2026-12-08: `perf-bench`
scenarios `collection`, `typing` and `history` (`xtask/src/perf/screens.rs`
lists the ops the app must answer; `skipped` until milestones 4, 7 and 12);
in bench mode the app's settings, state and history go in
`KERUX_BENCH_DATA`; Windows startup is over budget before any feature
(313.5 ms, not a code regression).
Milestone 3 (app shell and themes) done 2026-12-08: `Shell` (title bar,
sidebar, tabs), own dividers (`split.rs`), palettes in `theme.rs` checked
against WCAG AA; `kerux_core::app` (`Settings`, `State`),
`kerux_core::view::tabs`, `kerux_storage::AppFiles` (`settings.toml`, the
user's; `state.toml`, Kerux's, without what may be a secret in a URL, Q34), saved
through the GUI's `Store`; `cargo xtask screenshot`; startup on Windows is
about 15 ms slower and still over budget; WSLg runs (Wayland and X11), its
memory over budget as before (lavapipe), two title bars on its X11.
Milestone 4 (collection tree) done 2026-12-15: `kerux_core::view::tree`
(expand state, selection, flattened rows), a virtualized tree, the last
collection reopens, `State::recent_collections`, `kerux_storage::Watcher`
(`notify`, `watch` feature, GUI only; 150 ms debounce) reloads changes on
disk, `tabs::Linked` flags tabs with edits; bench ops `open`, `reopened`,
`request`, `scroll-tree`. Milestone 5 (editing the tree) done 2026-12-15 on
top of it: new request / folder (prompt; Mod+N, menus), rename in the row (F2,
double click), drag and drop (`Tree::destination`), delete to the OS trash
(`kerux_storage::OsTrash`, own code, `os-trash` feature; Q21 amended),
tabs follow (`Linked::moved`), a conflict shows a notice and reloads.
Milestone 6 (request editor) done 2026-12-16: URL ↔ params per Q35
(`kerux_core::view::query`), `kerux_core::view::editor` (`Edit`, `apply`,
`for_saving`, `is_edited`, `Resolvable` for `{{name}}` marks), params and
headers tables (toggle, add, delete, drag to reorder), Mod+S saves through
`Commands::save_request` (an unsaved tab asks a name), Mod+L focuses the
URL; `Linked` keeps the whole request, drafts keep params and headers
(Q34); golden file `crates/gui/tests/golden/saved-request.toml`.
Milestone 7 (body editor) done 2026-12-21: `kerux_core::view::body` (kinds, `switch` keeps
each kind until save, `check_json`, `format_json` keeping tokens and
`{{vars}}`, `stored_path`), form and part rows in `view::editor`; the GUI's
Body section (`crates/gui/src/request_view/body.rs`) with gpui-component's
code editor, Tree-sitter highlighting (gpui-kit `tree-sitter` feature,
`tree-sitter-xml` registered in `init`), palette colors for the editor,
file picker; bench ops `section`, `body`, `type`. Typing p95 is
2.5–2.9 ms.
Milestone 8 (auth tab) done 2026-12-21: `kerux_core::view::auth` (kinds,
fields, `AuthPlace`: what `inherit` means here), one `AuthEditor` in the
request's Auth section and in the "Auth…" dialog of folders and the
collection; a credential typed as text becomes a secret of the collection
on save (Q36; `Commands::save_edited_request`,
`create_edited_request`, `save_auth`), "Set value…" sets a declared one;
tests use a keychain in memory.
Milestone 9 (environments) done 2026-12-22: a selector in the title bar
(Mod+E, `environment_picker.rs`), the choice per collection in `state.toml`
(`State::environments`, Q20); one dialog (`variables_dialog.rs`) for the
environments and for the variables of a folder or the collection, over
`kerux_core::view::{environments, variables}`; `Commands::save_variables`,
`create_environment`, `delete_environment`; a rename keeps the file, a
duplicate has no secret values (Q37).
Milestone 10 (send, status and response tabs) done 2026-12-22:
`kerux_core::send::SendPlace` (what sending takes from the collection; a
missing variable or secret is a `NotSent`, not in the history),
`kerux_core::view::response` (summary, rows, cookies), the GUI's `Sender`
(client, keychain, history opened by the first send) and response pane
(`request_view/response.rs`: Body, Headers, Cookies, Timings, Tests);
Mod+Enter and Esc work from the tree too; one cookie jar per collection for
the session (Q20); bench op `response`. The Linux binary is over budget
(42.8 MiB, 40.2 with milestone 9).

## Hard rules

- **The budget is a requirement.** ≤ 60 MB private memory idle with a
  collection open (private working set on Windows; RSS is recorded),
  ≤ 150 MB with a 10 MB JSON response, < 300 ms to a usable window, < 16 ms
  key → frame, < 40 MB binary, < 5 ms per request over curl. Any change that
  can affect them is checked with the `perf-bench` skill before it is
  committed.
- **One engine.** All logic lives in `crates/core`; `gui` and `cli` are thin.
  `core` depends on no implementation crate (`http`, `storage`, `script`,
  `import`) and no UI crate; `cargo xtask arch-check` enforces it.
- **The UI thread never blocks.** Network, scripts, parsing, file and SQLite
  I/O run on the engine thread or GPUI's background executor.
- **Large responses are virtualized.** Never lay out a whole response.
- **Secrets never touch collection files, logs or history.** Keychain via
  `keyring`; files hold references; history stores `***`.
- **Local-first.** No accounts, no telemetry, no network calls of our own.
- **GPUI and gpui-component are pinned to an exact version** (`gpui-kit =
  x.y.z`, which pins its `gpui-pre` snapshot with `=`; upstream no longer
  works from git revs). A bump is its own commit with notes in
  `docs/gpui-notes.md`.
- **Ask before adding a dependency.** No OpenSSL (rustls only).
- **All code comments, docs and identifiers in English.**
- **Conventional Commits** (`feat(core): ...`, `fix(http): ...`,
  `perf(gui): ...`, `docs: ...`, `chore: ...`, `test(storage): ...`), one
  logical change per commit, scope = crate name without the `kerux-`
  prefix.

## Layout (planned, Phase 0 milestone 2)

| Path | Package | Purpose |
|---|---|---|
| `crates/core` | `kerux-core` | model, variables, environments, run loop, asserts, view models; `HttpClient`, `ScriptEngine`, `Storage` traits |
| `crates/http` | `kerux-http` | `HttpClient` with reqwest + rustls on tokio |
| `crates/script` | `kerux-script` | `ScriptEngine` with rquickjs, Boa behind a feature (Phase 3) |
| `crates/storage` | `kerux-storage` | collection files, keychain, SQLite history |
| `crates/import` | `kerux-import` | Postman v2.1, cURL import; cURL export |
| `crates/cli` | `kerux-cli` (bin `kerux`) | CLI binary (clap) |
| `crates/gui` | `kerux-gui` (bin `kerux-gui`) | desktop binary (GPUI + gpui-component) |
| `xtask` | `xtask` | `perf-bench`, `arch-check`, `bench-server`, fixture generators |
| `examples/` | | collections that follow the format spec; the tests' fixtures |

## Commands (planned; each lands with the milestone in brackets)

Windows: Rust is installed via rustup in the user profile; if `cargo` is not
on PATH in a fresh shell, prepend `$env:USERPROFILE\.cargo\bin`. Linux runs
are done in WSL Ubuntu (WSLg).

```powershell
cargo build                                  # [P0 m2]
cargo test --workspace                       # [P0 m2]
cargo clippy --workspace --all-targets -- -D warnings   # [P0 m2]
cargo deny check                             # [P0 m2] licenses, bans (OpenSSL), advisories
cargo xtask arch-check                       # [P0 m2] core's dependency rule
cargo run -p kerux-gui                       # [P0 m3]
cargo xtask perf-bench                       # [P0 m4] idle RSS vs budget
cargo xtask perf-bench --scenario startup    # [P0 m4] 20 launches, median / max
cargo xtask perf-bench --scenario size       # [P0 m4] release binary size
cargo xtask bench-server --port 8787         # [P0 m4] local server: /hang, /json/<bytes>, /echo, /sink, /redirect/<n>, /redirect-to, /respond
cargo xtask perf-bench --scenario cancel     # [P0 m5]
cargo xtask perf-bench --scenario large-json # [P0 m6] 10 MB JSON
cargo xtask perf-bench --scenario cli-overhead   # [P1 m2] vs curl
cargo xtask perf-bench --scenario load-collection   # [P1 m5] 1,000 requests from disk
cargo xtask perf-bench --scenario cli-memory     # [P1 m19] peak RSS of `kerux run examples/basic`
cargo run -p kerux-cli -- run examples/basic --env ci # [P1 m14] the `kerux` binary (secrets: examples/basic/README.md); `--reporter junit --output report.xml` [P1 m15]
cargo run -p kerux-cli -- import postman c.json new-folder   # [P1 m18]
cargo xtask perf-bench --scenario collection # [P2 m2] 500 requests open: idle, tree frames; also `typing`, `history`
cargo xtask screenshot                       # [P2 m3] window captures per theme and scale
```

## Conventions

- Format changes follow the `collection-format` skill: spec first, golden
  files, byte-identical round trips.
- Logic that a view needs (tree flattening, URL ↔ params sync, JSON fold
  index) goes in `core` with unit tests; `gui` gets GPUI tests for wiring.
- Tests that need a server use `xtask bench-server` (local only, no external
  hosts in tests).
- Files are LF (`.gitattributes`); golden files are compared byte for byte
  on Windows too.
- Milestone results are recorded in their `mNN` file (*Results*) in a
  `docs:` commit, as in brizna.
- Git: personal repo `zgarciaa/kerux`, public. Commits use the repo-local
  identity (`zgarciaa`, GitHub noreply email, never a personal address) and
  are pushed over SSH. `main` is protected
  ([docs/repo-settings.md](docs/repo-settings.md)): no force push or
  deletion for anyone; changes go through a PR with green CI (Windows,
  Ubuntu, `deny`), merged by rebase only. The owner can bypass the PR rule;
  push straight to `main` only when the owner says so (e.g. a `docs:`
  results commit), otherwise work on a branch and open a PR. Contributor
  rules: [CONTRIBUTING.md](CONTRIBUTING.md). Create or manage the GitHub
  repo, issues and milestones with `gh`. The owner's local setup (SSH host,
  which `gh` account) is in their user-level CLAUDE.md, not in this repo.
