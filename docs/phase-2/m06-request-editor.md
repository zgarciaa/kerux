# Phase 2, milestone 6 — Request editor: URL, params, headers

[Phase 2](README.md) · Done 2026-12-16 · Labels: `area:gui` `area:core`

## Goal

Edit a request's method, URL, params and headers, and save it. Done when:

- URL ↔ params sync both ways, in `core` with unit tests: editing the query
  updates the table and the other way round, keeping order, disabled rows
  and encoding (spaces, `+`, Unicode, a key without a value).
- Params and headers are key/value tables with an enable toggle per row,
  add, delete and reorder.
- `{{variables}}` are highlighted in the URL and the tables; unresolved
  ones are marked (the resolver from Phase 1
  [milestone 4](../phase-1/m04-variables.md)).
- Unsaved state is shown on the tab; Mod+S saves; the saved file matches a
  golden file (GPUI test).

## Results

Done 2026-12-16.

- **URL ↔ params** follow [Q35](../open-questions.md#q35) (proposed, and
  followed here): `kerux_core::view::query` (`editor_url`, `split_url`,
  `merge`) and `kerux_core::view::editor`, with unit tests. Typing in the
  URL turns its query into params; the disabled params, and the rows added
  and not filled yet, keep their places. A table edit returns whether the
  URL must be shown again (`editor::apply`); typing in the URL never
  rewrites it under the cursor.
- **Tables**: params and headers, each row with an enable box, name, value,
  a drag handle to reorder and a delete button; "Add param" / "Add header"
  puts the focus on the new name. A row whose name and value are both empty
  is not in the URL, not saved and not an edit (`editor::for_saving`,
  `editor::is_edited`).
- **Variables**: `editor::Resolvable` lists the names that resolve where
  the request is (one pass per load of the collection, no secret read; a
  secret counts as resolved, since only Send knows whether the keychain has
  it). The URL and every cell mark `{{name}}` in the theme's cyan, or red
  with a wavy underline when it does not resolve; `Scope::names` is new. A
  tab of no request sees the collection's variables only.
- **Unsaved state and Mod+S**: the tab shows that it has edits; Mod+S saves
  through `Commands::save_request` (the three-way merge of Phase 1
  milestone 6) on the background executor, and saving a tab with no edits
  writes nothing. An unsaved tab asks a name ("Save request") and becomes
  a request of the collection where Mod+N would put it; with no collection
  open a notice says so. Mod+L focuses the URL.
- **Tabs and drafts**: `Linked` keeps the whole request of its file, so
  body, auth and asserts, which the editor does not show yet, go back to
  the file as they were. A `Draft` in `state.toml` keeps params and headers
  too, with the value dropped where the name may be a secret's (Q34).
- GPUI tests: `params_and_the_url_follow_each_other`,
  `variables_are_marked_where_they_do_not_resolve`,
  `the_save_key_writes_the_request_to_its_file` (against
  `crates/gui/tests/golden/saved-request.toml`: method, Unicode, `&` in a
  value, a disabled row, a key without a value, a variable),
  `an_unsaved_tab_is_saved_into_the_collection`.
- `cargo xtask screenshot` now shows `examples/basic`'s `get-items.toml`,
  which has params and headers.
- Found on the way: the variable marks kept the colors of the theme they
  were made in, so switching to the light theme left the dark theme's cyan
  on white, under WCAG AA. They are marked again when the theme changes,
  and the test checks both themes.

**Measured on Windows 11** (release build, MiB). The milestone 5 binary
(`main`) was built again and the two ran in turns, three rounds:

| Scenario | Budget | Milestone 5 | Now |
|---|---|---|---|
| Idle private, 500 requests, 30 s | ≤ 60 | 18.5–18.7 | 18.7–18.9 |
| Longest frame, opening | < 16 ms | 2.7–2.9 ms | 2.3–3.1 ms |
| Longest frame, scrolling the tree | < 16 ms | 3.4–4.5 ms | 3.0–4.1 ms |
| First frame, median of 20, collection reopened | < 300 ms | **341.5, 430.5, 368.5 ms** | **484, 376.5, 357 ms** |
| GUI binary | < 40 | 28.0 | 28.4 |

Startup was over the line for both binaries today, `main` too (300–330 ms
yesterday): the machine was slower, and the rounds do not show this
milestone costing time. Startup stays GPUI's ([milestone 3](m03-app-shell.md)).

**Measured on WSLg** (release build, software Vulkan):

| Scenario | Budget | Wayland | X11 |
|---|---|---|---|
| Idle private, 500 requests, 30 s | ≤ 60 | **158.3 (over)** | **164.2 (over)** |
| Idle RSS, 500 requests | — | 173.0 | 169.5 |
| Longest frame, opening | < 16 ms | 3.0 ms | 2.1 ms |
| Longest frame, scrolling the tree | < 16 ms | 2.5 ms | 3.2 ms |

The memory over budget is the software renderer's, as in milestone 5
(158.1 and 164.2). `cargo test --workspace` passes there too (run before the
theme fix).

Not done: typing latency in the editor is measured with the body editor
(milestone 7, `typing` scenario); the tables are not virtualized (a request
with hundreds of headers lays out every row).
