# Phase 1, milestone 16 — Import cURL

[Phase 1](README.md) · Done 2026-12-07 · Labels: `area:import` `good first issue`

## Goal

A `curl` command line becomes a `Request`. Done when fixture tests pass for:

- `-X`, `-H`, `-d` / `--data` / `--data-raw` / `--data-binary`,
  `--data-urlencode`, `-F`, `-u`, `-b`, `--url`, `-G`, `-k`, `-L`,
  `--compressed`.
- Commands copied with "Copy as cURL" from Chrome and Firefox, in their
  bash and `cmd` forms ([Q25](../open-questions.md#q25)).
- Unknown flags produce warnings in the result, not a failure.

## Design

- First check whether `curl-parser` is maintained and covers the list
  ([Q15](../open-questions.md#q15)); otherwise a small parser on top of
  `shell-words`.

## Results

Done 2026-12-07, in one session. `kerux_import::curl::parse` gives an
`Import`: the `Request` and its warnings. No new dependency. Nothing calls
it yet: the GUI does in [Phase 2 milestone 13](../phase-2/m13-import-export.md).

**Crates** ([Q15](../open-questions.md#q15)). `curl-parser` 0.6.0 (August
2025) documents six of the options and neither `$'…'` nor `cmd`.
`shell-words` has no `$'…'`, which both browsers write. The parser is our
own.

**Criteria.**

- **Options**: every one on the list, and `--json`, `--form-string`, `-A`,
  `-e`, `-I`, `-g` and `--oauth2-bearer`.
- **Browsers**: `crates/import/tests/fixtures/curl/` has a GET, a JSON, a
  form and a multipart request (bash only) as Chrome and Firefox copy them.
  They were generated with a transcription of both browsers' escaping code
  (December 2026), not copied from a running browser.
- **Unknown options are warnings.** The options that take a value come from
  curl 8.23, so a value is never read as the URL. Warnings name the option,
  not its value.
- **Against curl**: `tests/against_curl.rs` sends 18 commands with curl and
  with the imported request to bench-server and compares what arrives. It
  is left out where curl is not installed, except in CI.

**Decisions not in the design.**

- **`{{name}}` in a command is a variable**, for
  [milestone 17](m17-export-curl.md)'s round trip. Percent-encoded braces
  are text (`\{{name}}`).
- **No auth means `none`, not `inherit`**: the collection's token would go
  to whatever host the command names. Milestone 17's round trip has to
  account for it.
- **An `Authorization` header becomes Bearer or Basic auth**, whose
  credentials are hidden in the history. Other schemes stay as headers.
- **Credentials stay in the request as text**
  ([Q32](../open-questions.md#q32)); what saves it moves them to secrets.
- **The query becomes params, a urlencoded body becomes fields.** The
  encoding can change (`+` is sent as `%20`, `,` as `%2C`, `?a=` as `?a`).
  What does not decode stays as written.
- **A body's type comes from its `Content-Type`.** `-d '{"a":1}'` without
  one is text sent as a form, as curl does.
- **Left out of the headers**: `Content-Length`, `Transfer-Encoding`, and
  `Accept-Encoding` with `--compressed` or when it asks for zstd, which
  Kerux does not decode.
- **`-k` is a warning**: Kerux has no such setting. Timeouts and proxies
  too. `-L` is what Kerux does ([Q28](../open-questions.md#q28)).
- **Two browser bugs are undone.** For `cmd` they double every backslash and
  curl sends `\\n` for `\n` (checked with curl 8.23); Firefox writes `é` as
  `\xe9`, which is not UTF-8. Chrome's `cmd` form has spaces for what is not
  ASCII: that is lost.
- **Only the first command and URL are imported**; the rest is a warning.
- File paths are kept, with a warning: they are looked for in the
  collection folder.

Tests: `cargo test --workspace`, clippy, fmt, `deny`, `arch-check` green on
Windows. Not run on WSL: CI covers Ubuntu. No measurements: no binary uses
the crate.
