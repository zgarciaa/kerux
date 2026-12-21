# Phase 2, milestone 7 — Body editor

[Phase 2](README.md) · Done 2026-12-21 · Labels: `area:gui`

## Goal

Edit every body type. Done when:

- A body type selector (none, JSON, form-urlencoded, multipart, raw, binary);
  switching keeps each type's content until save (GPUI test).
- JSON and raw use gpui-component's code editor with Tree-sitter
  highlighting (JSON, XML, plain text); "Format JSON" reformats in place.
- Form-urlencoded and multipart use key/value tables; multipart rows can be
  a file (file picker, stored relative to the collection when inside it).
- Binary picks a file.
- `perf-bench --scenario typing`: p95 key → frame < 16 ms with a 1 MB JSON
  body.

## Results

Code done 2026-12-17, timings measured 2026-12-21.

- **Types**: the selector offers the spec's types (no body, JSON, XML,
  text, form URL-encoded, multipart form, file): the goal's "raw" is XML
  or text, its "binary" the `file` type. `kerux_core::view::body::switch`
  keeps the body of each type the selector leaves; switching back finds
  it, and a text type with nothing kept starts with the text it replaces
  (JSON written as text stays the same text). Only the selected body is
  saved; once saved, or read again from its file, the others are dropped.
- **Code editor**: JSON, XML and text each have a gpui-component code
  editor, made the first time it shows, with line numbers and Tree-sitter
  highlighting: gpui-kit's `tree-sitter` feature (JSON) and
  `tree-sitter-xml`, registered at start (new packages: `tree-sitter`,
  `tree-sitter-language`, `tree-sitter-json`, `tree-sitter-xml`,
  `streaming-iterator`; approved 2026-12-17). Each palette gives the
  editor its background, line numbers and token colors, checked against
  WCAG AA on a line and on the cursor's line.
- **Format JSON** (`view::body::format_json`) lays the body out with two
  spaces, as `JSON.stringify(v, null, 2)` does, but keeps every token as
  written: numbers, escapes, key order, duplicate keys and `{{variables}}`
  outside strings (`"id": {{id}}`), which stand for values. A body that is
  not JSON is left alone. It runs on the background executor and the
  result can be undone. A JSON body is also checked once typing pauses
  for 300 ms (`check_json`, background executor): "Not valid JSON:
  expected `:` (line 3, column 7)" shows next to the selector, as the spec
  asks.
- **Form and multipart** use the params table (toggle, drag to reorder,
  delete). A part says whether it sends text or a file; a file part has a
  button that opens the OS file dialog. **File** bodies have a path input
  and the same button. A picked file inside the collection folder is
  written relative to it with `/` (`view::body::stored_path`, compared
  without regard to case on Windows); outside it, its whole path, which
  the collection reports when it loads.
- `view::editor::is_edited` now compares without copying the request, so
  a 1 MB body costs one comparison per frame of the tab bar.
- GPUI tests: `switching_the_body_type_keeps_each_ones_content`,
  `json_is_checked_and_formatted`,
  `picked_files_are_written_relative_to_the_collection`,
  `the_body_saves_its_type_and_drops_the_others` (golden files
  `crates/gui/tests/golden/saved-multipart.toml` and
  `saved-json-body.toml`).
- Bench: ops `section`, `body <file>` and `type <text>` (keys through
  `Window::dispatch_keystroke`, each timed to just after the present of
  the frame that shows it, Q7); the `type` ack gives the body's size, and
  `perf-bench --scenario typing` checks that the 200 keys reached it.
  `cargo xtask screenshot` adds `body-json` and `body-multipart`.

**Measured on Windows 11** (release build, MiB):

| Scenario | Budget | Milestone 6 | Now |
|---|---|---|---|
| Idle private, 500 requests, 30 s | ≤ 60 | 18.7–18.9 | 18.8 |
| GUI binary | < 40 | 28.4 | 29.3 |
| Key to frame, p95, 1 MB JSON body | < 16 ms | — | 2.5–2.9 ms |
| Longest frame, opening / scrolling the tree | < 16 ms | 2.3–3.1 / 3.0–4.1 ms | 3.8 / 2.9 ms |
| First frame, median of 20, collection reopened, three rounds | < 300 ms | **343, 350, 359.5 ms** | **351.5, 356, 360 ms** |

The binary grows 0.9 MiB with the grammars and the editor. Startup
was measured against the milestone 6 binary in turns, on an idle machine:
both are over the line, as before, and the difference (0.5 to 8.5 ms a
round) is close to the spread between rounds.

**Measured on WSLg** (2026-12-21, release build, software Vulkan, MiB, with milestone
8 on top):

| Scenario | Budget | Wayland | X11 |
|---|---|---|---|
| Idle private, 500 requests, 30 s | ≤ 60 | **159.5 (over)** | **165.1 (over)** |
| Longest frame, opening / scrolling the tree | < 16 ms | 2.0 / 3.3 ms | 1.7 / 2.9 ms |
| Key to frame, p95, 1 MB JSON body | < 16 ms | 2.7 ms | 2.9 ms |
| First frame, median of 20, collection reopened | < 300 ms | 254 ms | 231.5 ms |

The memory over budget is the software renderer's, as in milestone 6 (158.3
and 164.2).

Not done: `{{variables}}` are not marked in the body editor (the URL and
the tables mark them); a text or file body's `content_type` and a part's
are kept as written in the file but not edited here (a `Content-Type`
header overrides them); the body of an unsaved tab is not kept in
`state.toml` (Q34 keeps params and headers).
