# Phase 2, milestone 8 — Auth tab

[Phase 2](README.md) · Done 2026-12-21 · Labels: `area:gui` `area:core`

## Goal

Set Basic, Bearer, API key, inherit or none on a request, folder or
collection. Done when:

- GPUI tests: each type saved shows a secret reference in the file and the
  value in the keychain (mock store), never the value in the file.
- Secret fields are masked with a reveal toggle.
- "Inherit" shows where the auth comes from (folder or collection).

## Results

- **Auth section** (`crates/gui/src/auth_editor.rs`, logic in
  `kerux_core::view::auth`): a type selector (Inherit, No auth, Bearer
  token, Basic, API key) that keeps what each type had until save, as the
  body's does, and the fields of the type. Its tab says the type when it is
  not inherited. The editor is made the first time the section shows.
- **Folders and the collection** have the same editor in a dialog, "Auth…"
  in a folder's context menu and in the collection's menu. The collection
  has no "Inherit". If the file got another auth while the dialog was open,
  saving is a conflict.
- **Typed credentials are secrets** ([Q36](../open-questions.md#q36)):
  on save, the text of a token, password or key goes to the keychain,
  `collection.toml` declares `name = { secret = true }` and the auth gets `{{name}}` (`Commands::save_edited_request`,
  `create_edited_request`, `save_auth`). The files are checked for conflicts
  before the keychain is written. When the keychain refuses, nothing is
  saved, the tab keeps its edits and the notice says that a `{{variable}}`
  needs no keychain.
- **"Set value…"** next to a credential that uses a declared secret asks for
  its value and keeps it in the keychain: a new token, or the first value
  after a clone. The value there is not read back.
- **Hidden** behind dots, with a button to show it, unless the text is only
  `{{variables}}`, which name the credential and are not one. A hidden
  field cannot be copied from (gpui-component).
- **Inherit** says what is sent and where it is set: "API key, set in the
  folder “Admin”." (`view::auth::AuthPlace`, with the new
  `Scope::for_folder`).
- `state.toml` keeps an unsaved tab's auth as
  [Q34](../open-questions.md#q34) says: without its credential, and without
  a Basic user name, which some APIs take their key in, unless they are only
  variables.
- A saved tab takes its file without a "changed on disk" flag when the file
  differs from what it sent (`tabs::Linked::saved_as`), and keeps what was
  typed while it was being saved. Before, typing during a save flagged the
  tab.
- GPUI tests: `each_auth_type_saves_a_secrets_name_and_keeps_its_value` (no
  file of the collection or of the app has a value; the keychain is one in
  memory), `a_secrets_value_is_set_from_the_credential_that_uses_it`,
  `folders_and_the_collection_have_an_auth_that_requests_inherit`.
  `cargo xtask screenshot` adds `auth-inherit` and `auth-api-key`; the bench
  op `section` takes `auth`.

**Measured on Windows 11** (2026-12-21, release build, MiB; the binaries
of milestones 6, 7 and 8 in turns on an idle machine):

| Scenario | Budget | Milestone 7 | Now |
|---|---|---|---|
| Idle private, 500 requests, 30 s | ≤ 60 | 18.8 | 19.1 |
| GUI binary | < 40 | 29.3 | 29.6 |
| Longest frame, opening / scrolling the tree | < 16 ms | 3.8 / 2.9 ms | 3.5 / 2.8–3.7 ms |
| Key to frame, p95, 1 MB JSON body | < 16 ms | 2.5–2.9 ms | 2.9–3.0 ms |
| First frame, median of 20, collection reopened, three rounds | < 300 ms | **351.5, 356, 360 ms** | **353, 349.5, 360 ms** |

Startup is over budget as before (milestone 6's binary: 343, 350, 359.5
ms): this milestone does not cost time, since the editor is made when it
shows.

**Measured on WSLg** (2026-12-21, release build, software Vulkan, MiB):

| Scenario | Budget | Wayland | X11 |
|---|---|---|---|
| Idle private, 500 requests, 30 s | ≤ 60 | **159.5 (over)** | **165.1 (over)** |
| Longest frame, opening / scrolling the tree | < 16 ms | 2.0 / 3.3 ms | 1.7 / 2.9 ms |
| Key to frame, p95, 1 MB JSON body | < 16 ms | 2.7 ms | 2.9 ms |
| First frame, median of 20, collection reopened | < 300 ms | 254 ms | 231.5 ms |

The memory over budget is the software renderer's, as in milestone 6 (158.3
and 164.2). `cargo test --workspace` passes there too.

Not done: which environment declares a new secret cannot be chosen
(milestone 9 has the active environment); a Basic user name typed as text
stays in the file, as the spec has it; an `Authorization` header written by
hand in the headers table is not moved to the keychain.
