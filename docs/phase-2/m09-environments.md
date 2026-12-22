# Phase 2, milestone 9 — Environments

[Phase 2](README.md) · Done 2026-12-22 · Labels: `area:gui` `area:core`

## Goal

Pick and edit environments. Done when:

- A selector in the toolbar (Mod+E) switches the active environment; the
  editor resolves variables against it at once.
- An environment editor: name / value / secret rows; create, rename,
  duplicate, delete environments; secret values go to the keychain.
- Collection and folder variables are edited in their own settings view.
- The active environment is remembered as local app state, never in the
  collection, so switching does not dirty the Git tree
  ([Q20](../open-questions.md#q20)).

## Results

Done 2026-12-22.

- **Selector** in the title bar, with the environments by name; Mod+E opens
  and closes it, the arrows and Enter choose. The variables of every open tab
  are marked again at once, and an auth resolves with the choice too. An
  environment that does not load is listed but cannot be chosen. When the
  chosen one is gone, none is active and the button says why; it is active
  again when its file comes back (another branch).
- **The choice** is per collection, in `state.toml`
  (`app::State::environments`), for the recent collections. A test compares
  the collection's files before and after switching.
- **One dialog** edits the environments ("Edit environments…" in the selector,
  "Environments…" in the collection's menu) and the variables of a folder or
  the collection ("Variables…" in their menus). The rows, their problems and
  the drafts are `kerux_core::view::variables`. Edits to several environments
  are saved together; one that is not saved (a keychain that fails) keeps its
  edits and the dialog says why.
- **Secrets**: the value goes to the keychain and is never read back; an empty
  field leaves the one there as it is. The file is checked for conflicts
  before the keychain is written. A folder has no secrets, as the spec says.
- **A file that changes on disk** while it is being edited keeps the edits,
  with a note; saving then writes over it. Without edits, the dialog follows
  the file.
- **Create, rename, duplicate, delete** follow
  [Q37](../open-questions.md#q37): a rename keeps the file, a
  duplicate has no secret values, a deleted file goes to the trash and its
  values stay in the keychain. The first environment made becomes the active
  one.
- Golden files `save-environment`, `save-variables` and `environments`. The
  GPUI tests use a keychain in memory. `cargo xtask screenshot` adds
  `environments` and `variables-folder`; bench ops `environment`,
  `environments`, `variables`, `close-dialog`.

**Measured on Windows 11** (2026-12-22, release build, MiB; milestone 8 from
its results, except startup, where both binaries ran in turns):

| Scenario | Budget | Milestone 8 | Now |
|---|---|---|---|
| Idle private, 500 requests, 30 s | ≤ 60 | 19.1 | 18.9 |
| GUI binary | < 40 | 29.6 | 30.1 |
| Longest frame, opening / scrolling the tree | < 16 ms | 3.5 / 2.8–3.7 ms | 3.3 / 3.9 ms |
| Key to frame, p95, 1 MB JSON body | < 16 ms | 2.9–3.0 ms | 3.1 ms |
| First frame, median of 20, collection reopened, three rounds | < 300 ms | **383, 394, 398.5 ms** | **390.5, 394.5, 400.5 ms** |

Startup is over budget as before. The machine was slower that day for both
binaries (milestone 8 had measured 349.5–360 ms).

**Measured on WSLg** (2026-12-22, release build, software Vulkan, MiB; other
programs were using the machine, so the times are higher than milestone 8's
and vary from run to run):

| Scenario | Budget | Wayland | X11 |
|---|---|---|---|
| Idle private, 500 requests, 30 s | ≤ 60 | **159.8 (over)** | **165.5 (over)** |
| Longest frame, opening / scrolling the tree | < 16 ms | 8.8 / 4.2 ms | 2.7 / 3.6 ms |
| Key to frame, p95, 1 MB JSON body, four runs | < 16 ms | 4.8–12.1 ms | 4.7–8.8 ms |
| First frame, median of 20, collection reopened, two runs | < 300 ms | 288 ms, **333.5 ms (over)** | **320.5, 369.5 ms (over)** |

The memory is the software renderer's, as before (159.5 and 165.1). There was
no Linux binary of milestone 8 to compare the times with; on Windows, under
the same load and in turns, typing took 4.0–6.4 ms with milestone 8's and
4.3–5.1 ms with this one. The WSLg times are to be measured again on an idle
machine. `cargo test --workspace` passes there too.

Not done: choosing which file declares a credential typed in an auth (it is
still the collection); `{{name}}` marks inside these tables; editing a
secret's `env`, which is kept and shown; saying whether the keychain has a
value; the variables of a request.
