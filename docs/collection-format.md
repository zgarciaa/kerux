# Kerux collection format, version 1

Proposed 2026-12-03 (Phase 0, [milestone 7](phase-0/m07-collection-format.md)).
Why TOML: [ADR 0001](adr/0001-collection-format.md).

A collection is a folder of plain text files meant to be committed to Git.
The format is a public contract: a save that loses data or produces a noisy
diff is a bug. [`examples/basic/`](../examples/basic/) follows this spec and
uses every part of it; the examples below come from it.

## Contents

- [Files](#files)
- [Layout](#layout)
- [File names](#file-names)
- [Order](#order)
- [Collection file](#collection-file)
- [Folder file](#folder-file)
- [Request file](#request-file)
- [Body](#body)
- [Auth](#auth)
- [Variables and secrets](#variables-and-secrets)
- [Environment file](#environment-file)
- [Scripts](#scripts)
- [Asserts](#asserts)
- [How Kerux writes files](#how-kerux-writes-files)
- [Versions](#versions)

## Files

- Every file of the format is [TOML 1.0](https://toml.io/en/v1.0.0),
  UTF-8, with the extension `.toml`.
- Kerux writes LF line endings and a final newline. It reads CRLF too (a
  Windows checkout with `core.autocrlf`); collections should commit
  `*.toml text eol=lf` in `.gitattributes`.
- Comments are allowed anywhere, and Kerux keeps them when it saves a file.
- Unknown keys are errors that name the file, line and column, never
  dropped: a file written by a newer Kerux fails loudly in an older one
  instead of losing data on the next save.
- Every string value is a string: TOML has no unquoted strings, so there is
  no `no` → `false` or `1.10` → `1.1` surprise. Where a field takes a
  number or a boolean, this spec says so.

## Layout

```
basic/
├── collection.toml         collection file: version, id, name, order, variables, auth
├── get-items.toml          a request
├── users/                  a folder
│   ├── folder.toml         folder file: name, order, variables, auth
│   ├── create-user.toml
│   ├── upload-report.toml
│   ├── log-in.toml
│   └── delete-user.toml
├── admin/                  a folder with its own auth: the other body types
│   ├── folder.toml
│   ├── import-items.toml
│   ├── send-note.toml
│   ├── update-settings.toml
│   └── upload-archive.toml
├── environments/
│   ├── local.toml          an environment
│   └── ci.toml
├── files/
│   └── report.csv          a file a request sends (not part of the tree)
└── README.md               ignored
```

- The **collection** is the folder that holds `collection.toml`. Kerux opens
  a collection by that file.
- A **request** is any other `.toml` file in the collection folder or in a
  folder below it.
- A **folder** is a subdirectory that holds `folder.toml`, a request, or a
  folder (recursively). `folder.toml` is optional: without it the folder is
  named after its directory and has no variables and inherited auth. Kerux
  writes one as soon as a folder has a name, order, variables or auth.
- `environments/` at the top level holds the [environment
  files](#environment-file); it is never a folder.
- Directories whose name starts with `.` are ignored (`.git`, `.vscode`).
- Files and directories the spec does not name are ignored: a README, a
  `files/` directory with attachments, scripts. They can be referenced by
  requests (see [file paths](#file-paths)).

## File names

A request's file name and a folder's directory name come from its name when
Kerux creates or renames it. After that the name in the file is the display
name and the path is the identity: a request renamed by hand on disk still
loads, and renaming it in Kerux renames the file.

The slug rule, applied to the name:

1. Lowercase it.
2. Keep letters and digits (Unicode `Alphabetic` and `Numeric`, normalized
   to NFC); replace every run of other characters by one `-`.
3. Trim `-` from both ends and cut to 60 bytes at a character boundary
   (trimming `-` again).
4. An empty result becomes `request` (or `folder`, or `environment`).
5. A result that is a reserved name gets `-1`: `collection` at the top
   level, `folder` inside a folder, `environments` at the top level, and the
   Windows device names `con`, `prn`, `aux`, `nul`, `com1`–`com9`,
   `lpt1`–`lpt9`.
6. A result that collides with a sibling (compared case-insensitively, as
   macOS and Windows do) gets the first free suffix `-2`, `-3`, …

Requests add `.toml`. Examples: `Create user` → `create-user.toml`,
`Log in (Basic auth)` → `log-in-basic-auth.toml`, `Crear sesión` →
`crear-sesión.toml`, `???` → `request.toml`.

## Order

Each folder file, and the collection file for the top level, may hold an
`order` list of the entries of that folder ([Q12](open-questions.md#q12)):
request file names (`"create-user.toml"`) and folder directory names with a
trailing slash (`"users/"`), in display order, mixed.

```toml
order = [
  "get-items.toml",
  "users/",
  "admin/",
]
```

- Reordering rewrites only this list: a one-line diff.
- Entries on disk that the list does not name (added by hand or by a merge)
  come after the listed ones, sorted by file name (byte order of the UTF-8
  name, folders and requests mixed).
- Names in the list with no entry on disk are ignored, and dropped the next
  time Kerux writes the file.
- With no `order`, the folder is sorted by file name.

When Kerux changes a folder:

- A new or moved entry placed at a given position makes the list name every
  entry of the folder, in display order. Placed with no position, it is
  appended to the list, or, in a folder with no `order`, it takes its place
  by file name and no file is written.
- A reorder writes the folder's whole display order: one list in one file.
- A rename, move or delete replaces or drops the entry's name in the lists
  that hold it.
- A folder Kerux creates gets a `folder.toml` with its `name`, and a folder
  Kerux renames gets the new `name` there; the directory follows the slug
  rule.

## Collection file

`collection.toml`, at the top of the collection. Keys in this order:

| Key | Type | Required | Meaning |
|---|---|---|---|
| `version` | integer | yes | The spec version: `1`. See [Versions](#versions). |
| `id` | string | yes | A UUID (v4, lowercase, hyphenated), written once when the collection is created. It keys the collection's secrets in the keychain, so clones of one repo share them on a machine. |
| `name` | string | yes | Display name. |
| `description` | string | no | Free text (Markdown). |
| `order` | array of strings | no | Order of the top level. |
| `[variables]` | table | no | Collection variables and secrets. |
| `[auth]` | table | no | Auth inherited by every folder and request; default `type = "none"`. `inherit` is not allowed here. |
| `[scripts]` | table | no | See [Scripts](#scripts). |

```toml
version = 1
id = "0b6f6a3e-5d2c-4f1e-9a7b-3c8d2e1f4a50"
name = "Basic"
description = "Every part of spec v1 once, against bench-server."
order = [
  "get-items.toml",
  "users/",
  "admin/",
]

[variables]
base_url = "http://127.0.0.1:8787"
api_version = "v1"

[auth]
type = "bearer"
token = "{{api_token}}"
```

## Folder file

`folder.toml`, in a folder's directory. Keys in this order, all optional:

| Key | Type | Meaning |
|---|---|---|
| `name` | string | Display name; default the directory name. |
| `description` | string | Free text (Markdown). |
| `order` | array of strings | Order inside the folder. |
| `[variables]` | table | Folder variables (no secrets). |
| `[auth]` | table | Auth for the folder's requests and subfolders; default `type = "inherit"`. |
| `[scripts]` | table | See [Scripts](#scripts). |

```toml
name = "Users"
order = [
  "create-user.toml",
  "upload-report.toml",
  "log-in.toml",
  "delete-user.toml",
]

[variables]
resource = "users"
```

## Request file

One file per request. Keys in this order:

| Key | Type | Required | Meaning |
|---|---|---|---|
| `name` | string | yes | Display name. |
| `description` | string | no | Free text (Markdown). |
| `method` | string | yes | Any HTTP method token, written in uppercase for the standard ones (`GET`, `POST`, …). |
| `url` | string | yes | The URL, without its query string (see below). May hold variables. |
| `query` | array of params | no | Query parameters, in order. |
| `headers` | array of params | no | Request headers, in order. |
| `[variables]` | table | no | Request variables (no secrets). |
| `[auth]` | table | no | See [Auth](#auth); default `type = "inherit"`. |
| `[body]` | table | no | See [Body](#body); no `[body]`, no body. |
| `[scripts]` | table | no | See [Scripts](#scripts). |
| `[[asserts]]` | array of tables | no | See [Asserts](#asserts). |

A **param** is an inline table `{ name = "…", value = "…" }` with an
optional `enabled = false`; a disabled param is kept in the file and not
sent. Names may repeat (`tag=a&tag=b`, two `Accept` headers); order is kept.
Values are written as the user sees them, not percent-encoded: Kerux encodes
query values when it sends the request. Query names and values are encoded
as URI components: every byte but `A-Z a-z 0-9 - . _ ~` becomes `%XX` (a
space is `%20`, a `%` is `%25`). A query param with an empty value is sent
as its name alone (`?flag`).

The query string lives in `query`, not in `url`, so that one changed
parameter is a one-line diff and disabled parameters have a place. A `url`
that holds a `?` (written by hand) is valid: its query string is sent as
written, followed by the enabled `query` params.

```toml
name = "Get items"
method = "GET"
url = "{{base_url}}/json/{{size}}"
query = [
  { name = "page", value = "2" },
  { name = "per_page", value = "50" },
  { name = "debug", value = "true", enabled = false },
]
headers = [
  { name = "Accept", value = "application/json" },
  { name = "X-Api-Version", value = "{{api_version}}" },
]

[variables]
size = "4096"
```

## Body

`[body]` has a `type` and the fields of that type:

| `type` | Fields | Default `Content-Type` |
|---|---|---|
| `json` | `content` (string) | `application/json` |
| `xml` | `content` | `application/xml` |
| `text` | `content`, optional `content_type` | `text/plain; charset=utf-8`, or `content_type` |
| `form` | `fields` (array of params) | `application/x-www-form-urlencoded` |
| `multipart` | `parts` (array of parts) | `multipart/form-data` with a generated boundary |
| `file` | `path` (string), optional `content_type` | `application/octet-stream`, or `content_type` |

- `content` is sent exactly as written after variables are resolved,
  trailing newline included. Kerux writes it as a multi-line literal string
  (`'''`), which needs no escaping; a body that contains `'''` is written as
  a multi-line basic string (`"""`) with escapes instead.
- `json` bodies are not reformatted or validated on save; the GUI warns
  when one is not valid JSON.
- A `Content-Type` in `headers` overrides the default of every type. For
  `multipart`, a `multipart/…` type written without a `boundary` parameter
  gets the generated boundary appended, so the body stays readable.
- `form` fields are sent as `name=value` pairs joined with `&`, names and
  values encoded like query values (every byte but `A-Z a-z 0-9 - . _ ~`
  becomes `%XX`; a space is `%20`, a `+` is `%2B`). An empty value keeps its
  `=`. Disabled fields are not sent.
- A **part** is an inline table with `name` and either `value` (a text
  part) or `file` (a file part, sent with its file name), an optional
  `content_type` and an optional `enabled = false`.
- `multipart` bodies follow RFC 7578. A text part has no `Content-Type`
  unless it sets one; a file part is sent with `filename` (the last segment
  of its path) and `application/octet-stream` unless it sets one. In `name`
  and `filename`, `"`, CR and LF are sent as `%22`, `%0D` and `%0A`, as
  browsers do; other characters, non-ASCII included, as UTF-8.
- Files (`file` bodies and file parts) are sent byte for byte, as they are
  on disk when the request is sent; variables in them are not resolved.
  Every body is sent with a `Content-Length`.

```toml
[body]
type = "json"
content = '''
{
  "name": "{{user_name}}",
  "email": "ada@example.com",
  "roles": ["admin", "author"]
}
'''
```

```toml
[body]
type = "multipart"
parts = [
  { name = "title", value = "Weekly report" },
  { name = "report", file = "files/report.csv", content_type = "text/csv" },
]
```

### File paths

`file` in a part and `path` in a `file` body are paths relative to the
collection folder, with `/` as the separator on every platform, so the
collection works on any machine that clones it. Absolute paths and paths
that leave the collection folder (`../`) are accepted but reported as a
warning when the collection is loaded, because they make it non-portable.
A missing file is an error naming it when the request is sent.

## Auth

`[auth]` has a `type` and the fields of that type
([Q13](open-questions.md#q13)):

| `type` | Fields | Sends |
|---|---|---|
| `inherit` | — | The auth of the nearest folder above that does not inherit, or of the collection. Default in folders and requests. |
| `none` | — | Nothing, even if a folder or the collection has auth. Default in the collection file. |
| `bearer` | `token` | `Authorization: Bearer <token>` |
| `basic` | `username`, `password` | `Authorization: Basic <base64(username:password)>` |
| `api_key` | `name`, `value`, `in` (`"header"` or `"query"`) | A header or a query param |

- An inherited auth's variables are resolved in the request's scope, with
  the request's precedence, as if the request had set that auth itself.
- A header written by hand with the auth's header name (`Authorization`,
  or an API key's `name`; any case) is sent instead of the auth's header
  ([Q29](open-questions.md#q29)). An API key in the query is appended after
  the query params, even if one has the same name.
- `basic` encodes `username:password` as UTF-8 (RFC 7617).

Values are strings that may hold variables. A token, password or key is
never written as a literal by Kerux: it writes a variable that is a
[secret](#variables-and-secrets) (`token = "{{api_token}}"`). A literal
value written by hand still works, and Kerux warns that it is in plain text.

Phase 3 adds types (OAuth 2.0, …) as new `type` values; a file that uses one
needs a newer `version`.

```toml
[auth]
type = "basic"
username = "ada"
password = "{{admin_password}}"
```

## Variables and secrets

`[variables]` maps names to values in the collection file, folder files,
request files and environment files.

- A name is `[A-Za-z_][A-Za-z0-9_.-]*`.
- A value is a string, or, in the collection file and environment files
  only, a secret declaration (below). Numbers and booleans are errors: write
  `"42"`.
- `{{name}}` in any string value (URL, params, headers, body content, auth
  fields, asserts, other variables) is replaced by the variable's value when
  the request is sent. That covers the names and values of params, headers,
  form fields and parts, part and body file paths, `content_type`, and the
  strings of [asserts](#asserts).
  Text in `{{ }}` that is not exactly a valid name is sent as written:
  `{{ name }}`, `{{}}`.
- Precedence ([Q10](open-questions.md#q10)): CLI `--var` > request > folder
  (innermost first) > environment > collection.
- A variable may use other variables, looked up with the same precedence,
  up to 64 levels deep. A cycle (`a = "{{b}}"` with `b = "{{a}}"`, or
  `a = "{{a}}"`) is an error that names it. A secret's value is used as is:
  `{{` in it is not resolved.
- `\{{` is an escape: one backslash right before `{{` is dropped and the
  braces are sent as text, so `\{{name}}` is sent as `{{name}}`. Two or
  more backslashes are sent as written and the variable is resolved, so a
  JSON `\\` before a variable keeps working. In a TOML basic string
  (`"…"`) the backslash itself is written `\\`; literal strings (`'…'`,
  `'''…'''`) need no escaping.
- A name that no scope defines is an error that lists every missing name
  and where it is used, and the request is not sent; `kerux run
  --allow-unresolved` sends `{{name}}` as written instead. Disabled params,
  fields and parts are not resolved, so a missing name in one is no error.

```toml
[variables]
host = "127.0.0.1:8787"
base_url = "http://{{host}}"   # http://127.0.0.1:8787
example = '\{{host}}'          # {{host}}, not resolved
```

A **secret** is a variable whose value lives outside the files:

```toml
[variables]
api_token = { secret = true }
admin_password = { secret = true, env = "CI_ADMIN_PASSWORD" }
```

- The file holds the declaration only; the value is in the OS keychain,
  keyed by the collection `id`, the environment (empty for a collection
  secret) and the variable name.
  The keychain entry's service is `kerux` and its user is
  `<id>/<environment>/<name>`, where `<environment>` is the environment's
  file stem: `0b6f6a3e-…-3c8d2e1f4a50/ci/api_token`, or
  `0b6f6a3e-…-3c8d2e1f4a50//api_key` for a collection secret. The keychain
  is the Windows Credential Manager, the macOS login keychain, or the
  Secret Service (GNOME Keyring, KWallet) on Linux.
- Resolution ([Q11](open-questions.md#q11)): keychain → the environment
  variable named in `env`, or `KERUX_SECRET_<NAME>` without it (`<NAME>` is
  the variable name in uppercase with every character other than `A`–`Z`
  and `0`–`9` replaced by `_`) → an error that names the reference.
  A keychain that cannot be read (a CI runner has none) moves on to the
  environment variable, and the error says why it failed when the variable
  is not set either. An empty environment variable counts as not set: CI
  systems give an empty value for a secret they do not have.
- Secret values never appear in collection files, logs or history (history
  stores `***`). A `--var` that gives the value of a declared secret is
  hidden the same way.

## Environment file

`environments/<slug>.toml`, one per environment. The active environment is
local app state, never stored in the collection
([Q20](open-questions.md#q20)).

The file name comes from the name when Kerux creates the environment (the
[slug rule](#file-names), among the other environments) and does not follow a
rename: its stem is what `kerux run --env` takes and what the keychain
entries of the environment's secrets are named after
([Q37](open-questions.md#q37)).

Keys in this order:

| Key | Type | Required | Meaning |
|---|---|---|---|
| `name` | string | yes | Display name. |
| `[variables]` | table | no | Environment variables and secrets. |

```toml
name = "CI"

[variables]
base_url = "http://127.0.0.1:8787"
api_token = { secret = true }
admin_password = { secret = true, env = "CI_ADMIN_PASSWORD" }
```

## Scripts

`[scripts]` holds JavaScript, in the collection file, folder files and
request files ([Q33](open-questions.md#q33)):

| Key | Type | Meaning |
|---|---|---|
| `pre_request` | string | For before a request is sent. |
| `tests` | string | For after its response arrives. |

- **Kerux does not run them yet**: Phase 3 does. Until then they are kept as
  written, and `kerux run` warns when a run has any. An import from Postman
  puts its scripts here.
- They are text, not templates: `{{name}}` in them is not replaced.
- A script is a file that gets committed: it must not hold secrets.
- They are written like a body's `content`, as a multi-line literal string.

```toml
[scripts]
tests = '''
pm.test("deleted", () => {
  pm.response.to.have.status(204);
});
'''
```

## Asserts

`[[asserts]]` blocks at the end of the request file are checked against the
response, in order ([Q13](open-questions.md#q13)). Each block has one
subject and one check:

| Subject | Checks |
|---|---|
| `status = <int>` | the status equals it |
| `status = [<int>, …]` | the status is one of them |
| `status = "<range>"` | the status is in the range: `"2xx"` (a class) or `"200-299"` (inclusive) |
| `header = "<name>"` | `exists`, `equals`, `contains` |
| `jsonpath = "<path>"` | `exists`, `equals`, `not_equals`, `contains`, `gt`, `ge`, `lt`, `le`, `type` |
| `max_duration_ms = <int>` | the response took at most this long (from sending to the last byte) |

Checks:

- `exists = true | false`: the subject is present (a header) or the path
  selects at least one node; `false` passes when it selects none.
- `equals`, `not_equals`: compared with the value as JSON (a TOML string
  with a JSON string, integers and floats by numeric value, booleans,
  arrays and tables element by element). For a header the value is a
  string.
- `contains`: a string contains the string, or an array contains an element
  equal to the value.
- `gt`, `ge`, `lt`, `le`: numeric comparison; a non-number fails.
- `type`: one of `"string"`, `"number"`, `"integer"`, `"boolean"`,
  `"array"`, `"object"`, `"null"`. A number with no fractional part is an
  `integer`, however it is written (`1.0`, `1e3`). TOML has no null:
  `type = "null"` is how to check for one.

Rules:

- Header names are case-insensitive. A header that appears several times
  passes `equals` or `contains` if any of its values does.
- Paths are JSONPath ([RFC 9535](https://www.rfc-editor.org/rfc/rfc9535)).
  `exists` counts nodes; every other check needs the path to select exactly
  one node, and fails naming the count otherwise. To check several nodes,
  write a path that selects one (a filter or an index).
- A path that is not valid JSONPath fails its assert, not the load: it may
  hold variables.
- A body that is not JSON fails every `jsonpath` assert with that message.
- Variables are resolved in the header name, the path and the strings of
  `equals`, `not_equals` and `contains` (inside arrays and tables too, not
  in a table's keys), before the request is sent
  ([Q31](open-questions.md#q31)). The result is a string: with
  `count = "3"`, `equals = "{{count}}"` is `"3"`, which the number 3 does
  not equal.
- A block with no subject, two subjects, a check its subject does not take,
  or (other than `status` and `max_duration_ms`) no check is a load error.
- An assert can be turned off by commenting it out; Kerux keeps comments.

```toml
[[asserts]]
status = 200

[[asserts]]
header = "Content-Type"
contains = "application/json"

[[asserts]]
jsonpath = "$[0].id"
equals = 0

[[asserts]]
max_duration_ms = 500
```

## How Kerux writes files

So that a one-value change is a one-line diff:

- Keys in the order of the tables above; tables (`[variables]`, `[auth]`,
  `[body]`, `[scripts]`, `[[asserts]]`) after the plain keys, in that order.
- One key per line. Arrays of params, parts and `order` have one element
  per line, a trailing comma, and two spaces of indent; an empty array is
  left out.
- Default values are left out: `enabled = true`, `type = "inherit"` in
  folders and requests, `type = "none"` in the collection, empty tables.
- Strings are basic strings (`"…"`) on one line; `content`, scripts and
  multi-line `description` use multi-line strings (see [Body](#body)).
- Saving edits the file that is on disk (format-preserving, `toml_edit`):
  comments, blank lines and the order of keys the user wrote are kept, and
  only the changed values are rewritten. A new file is written in the layout
  above.
  - A changed value keeps the space and comment around it. A value written
    by hand in another form that means the same (`enabled = true`, a
    compact inline table) stays as written until it changes.
  - Arrays are compared element by element: a reorder moves lines, and a
    comment at the end of an element's line, or on the lines above it,
    moves with the element. A one-line array (`[200, 201]`) stays on one
    line.
  - A removed key or table takes the comment lines above it. A new key goes
    after the keys that precede it in the tables above, a new table after
    the tables that precede it.
  - A file checked out with CRLF line endings keeps them.
- Writes are atomic: the new file is written to `.<name>.<pid>-<n>.tmp` in
  the same folder, then renamed over the old one. A leftover temporary file
  (the process died between the two steps) is not a `.toml` file, so it is
  never loaded.
- A file that changed on disk since it was loaded (its bytes differ, or it
  is gone, or a `folder.toml` appeared) is not overwritten: the save fails
  with a conflict and the collection must be reloaded. Contents are
  compared, not times.
- Loading a file and saving it unchanged writes the same bytes; a file
  whose contents do not change is not written at all.

## Versions

`version` in the collection file is the spec version of the whole
collection; folder, request and environment files carry none.

- Kerux reads every version up to the one it implements. A collection with
  a higher `version` is refused with a message to update Kerux, before any
  file is read.
- A change that an older Kerux could not read (a new field, a new `type`)
  bumps `version`. Kerux writes the old version as long as the collection
  uses nothing newer, and bumps it, with a note in the GUI and the CLI,
  when a newer feature is first used.
- Each new version lists here what changed and how files of older versions
  load.

Version 1: this document.
