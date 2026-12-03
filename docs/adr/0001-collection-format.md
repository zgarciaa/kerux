# ADR 0001: TOML for collection files

- Status: accepted, 2026-12-03 (owner's decision)
- Milestone: Phase 0, [milestone 7](../phase-0/m07-collection-format.md)
- Result: [spec v1](../collection-format.md), [`examples/basic/`](../../examples/basic/)

## Context

Collections are folders of files that people commit to Git, one file per
request ([roadmap](../ROADMAP.md), principle 2). The roadmap leaves the file
syntax open between YAML and TOML, read and written through serde. The
choice is hard to undo once collections exist in other people's repos, so it
is made before Phase 1 writes the reader and writer.

Both formats can carry the same model. The comparison below writes the same
seven samples in both, with the field names of spec v1, and weighs them on
the criteria of milestone 7.

## Samples

### 1. GET with query params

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
]
```

```yaml
name: Get items
method: GET
url: "{{base_url}}/json/{{size}}"
query:
  - name: page
    value: "2"
  - name: per_page
    value: "50"
  - name: debug
    value: "true"
    enabled: false
headers:
  - name: Accept
    value: application/json
```

YAML needs quotes on `"2"`, `"50"` and `"true"` (else they load as a number
and a boolean) and on any value that starts with `{` (else it is a flow
mapping): `"{{base_url}}…"` must be quoted, which is easy to forget in the
format's most common value. TOML quotes every string, so there is nothing to
remember. TOML puts one param per line; YAML spreads one over two or three.

### 2. POST with a multi-line JSON body

```toml
name = "Create user"
method = "POST"
url = "{{base_url}}/echo"

[body]
type = "json"
content = '''
{
  "name": "{{user_name}}",
  "roles": ["admin", "author"]
}
'''
```

```yaml
name: Create user
method: POST
url: "{{base_url}}/echo"
body:
  type: json
  content: |
    {
      "name": "{{user_name}}",
      "roles": ["admin", "author"]
    }
```

Both carry the body without escaping. YAML's block scalar is re-indented
under its key, so pasting a body means indenting it, and its trailing
newline depends on the chomping indicator (`|` keeps one, `|-` none, `|+`
all): an exact body is one character away from a different one. TOML's
`'''` string is the body verbatim, at column 0, newline included; it cannot
contain `'''` (Kerux then writes a `"""` string with escapes).

### 3. Multipart form with a file

```toml
[body]
type = "multipart"
parts = [
  { name = "title", value = "Weekly report" },
  { name = "report", file = "files/report.csv", content_type = "text/csv" },
]
```

```yaml
body:
  type: multipart
  parts:
    - name: title
      value: Weekly report
    - name: report
      file: files/report.csv
      content_type: text/csv
```

### 4. Bearer auth with a secret reference

```toml
# request or folder file
[auth]
type = "bearer"
token = "{{api_token}}"

# environment file
[variables]
api_token = { secret = true }
```

```yaml
auth:
  type: bearer
  token: "{{api_token}}"

variables:
  api_token:
    secret: true
```

### 5. Declarative asserts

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
jsonpath = "$.deleted_at"
type = "null"
```

```yaml
asserts:
  - status: 200
  - header: Content-Type
    contains: application/json
  - jsonpath: "$[0].id"
    equals: 0
  - jsonpath: $.deleted_at
    equals: null
```

YAML is shorter here. TOML has no null, so a null check is `type = "null"`
instead of `equals = null`.

### 6. Variables at collection, folder and request level

```toml
# collection.toml
[variables]
base_url = "http://127.0.0.1:8787"

# users/folder.toml
[variables]
resource = "users"

# users/create-user.toml
[variables]
user_name = "Ada Lovelace"
```

```yaml
# collection.yml
variables:
  base_url: http://127.0.0.1:8787

# users/folder.yml
variables:
  resource: users

# users/create-user.yml
variables:
  user_name: Ada Lovelace
```

A YAML variable `version: 1.10` loads as the float `1.1`, and `port: 08`
loads as the integer 8 or as the string `"08"` depending on the parser's
YAML version; the spec would have to say "quote every value". In TOML an
unquoted `version = 1.10` is visibly not a string, and Kerux rejects it
(variable values are strings) with its line and column.

### 7. Environment file

```toml
name = "CI"

[variables]
base_url = "http://127.0.0.1:8787"
api_token = { secret = true }
admin_password = { secret = true, env = "CI_ADMIN_PASSWORD" }
```

```yaml
name: CI
variables:
  base_url: http://127.0.0.1:8787
  api_token:
    secret: true
  admin_password:
    secret: true
    env: CI_ADMIN_PASSWORD
```

## Criteria

| Criterion | TOML | YAML |
|---|---|---|
| **Diffs**: one field per line, stable order, no reflow | Yes. Inline tables keep a param on one line, so adding or changing one is a one-line diff. | Yes for scalars. A list item spans several lines; a change of indent (moving a block under a key) touches every line of it. |
| **Multi-line bodies** without escaping | `'''` literal strings, verbatim at column 0. Not usable when the body contains `'''`. | Block scalars, re-indented under the key; the chomping indicator decides the trailing newline. |
| **Errors** with file, line and column | `toml_edit` reports line, column and a snippet. | `serde-saphyr` and the `serde_yaml` forks report line and column. Indentation mistakes often produce a valid document of another shape instead of an error. |
| **Saving keeps comments and layout** | `toml_edit` is the format-preserving editor of the `toml` crates (Cargo uses it to edit `Cargo.toml`): parse, change values, write, and everything else is byte-identical. | No mature equivalent. `yaml-edit` (rowan, lossless), `fyaml` and `ayaml-edit` exist but are young; one public comparison found `yaml-edit` changing a document's structure. `serde-saphyr` captures comments but is a serde library, not an editor. |
| **Crate health** | `toml` 1.x and `toml_edit` 0.25 (TOML 1.1), actively maintained, already in Kerux's `Cargo.lock` through GPUI's tree. | `serde_yaml` archived in 2024. Its forks (`serde_norway`, `serde_yaml_ng`) see little activity; `yaml_serde` (YAML organization, 2026) is new; `serde-saphyr` is maintained and young, with forks of uncertain authority. |
| **Typing pitfalls** | None: every string is quoted. No null type (a null check is `type = "null"`); unquoted dates parse as datetimes, but no field takes one. | `"2"`, `"true"`, `"{{…}}"` must be quoted; YAML 1.1 parsers turn `no`/`yes`/`on` into booleans; `1.10` → `1.1`. |
| **Deep structures** | Verbose past two levels (`[[asserts]]` blocks, dotted tables). Kerux's files are shallow by design. | Natural at any depth. |
| **What other tools do** | No API client found uses it for collections. It is Cargo's format, and Cargo edits it with `toml_edit`. | Bruno 3.0 added YAML collections following the OpenCollection spec and made it the default in 3.1 (`opencollection.yml`, `folder.yml`, one `.yml` per request); Yaak imports them. Bruno's `.bru` is its own format. HTTPie's storage was not checked. |

Importers read other tools' formats with their own parser whatever Kerux
writes, so familiarity is the only part of the last row that matters, and
it favors YAML for people coming from Bruno 3.

## Decision

**TOML**, read and written with `toml_edit` (and `toml`'s serde support for
the model, Phase 1). The owner chose it on 2026-12-03 from this comparison.

What decides it is saving from the GUI. Kerux rewrites files every time a
user edits a request, and those files live in the user's Git history next
to their comments. `toml_edit` makes "change one value, keep everything
else byte for byte" the normal case; in YAML it would rest on a young
editing crate or on re-serializing (losing comments). TOML also removes
the quoting rules the spec would otherwise need for the format's most
common values (`"{{base_url}}…"`, numeric strings), and its crates are the
best maintained of the candidates.

Accepted costs: TOML is more verbose for asserts and has no null; people
coming from Bruno 3 know YAML; a body containing `'''` is written with
escapes. Kerux's files are kept shallow so that TOML's weak spot (deep
nesting) does not show.

## Consequences

- Spec v1 ([`docs/collection-format.md`](../collection-format.md)) is TOML
  1.0; Kerux writes nothing that needs TOML 1.1.
- `kerux-storage` depends on `toml_edit` (a dev-dependency in Phase 0, for
  the round-trip test of `examples/basic/`; a normal one from Phase 1,
  milestone 5). Phase 1, milestone 6 saves by editing the parsed document.
- Phase 1, milestone 3 puts serde derives on the model in `core`; TOML
  stays in `storage`.
- An OpenCollection YAML importer is a candidate for Phase 5's importers if
  users ask for it.
