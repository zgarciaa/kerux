# Phase 1, milestone 9 — Basic, Bearer and API key auth

[Phase 1](README.md) · Done 2026-12-05 · Labels: `area:http` `area:core`
`good first issue`

## Goal

Basic, Bearer and API key (as a header or a query param) auth. Done when:

- `bench-server` receives the right `Authorization` header or query param for
  each type, with variables and secrets resolved.
- Inheritance follows spec v1 ([Q13](../open-questions.md#q13)): a request
  set to inherit uses its folder's or collection's auth; one set to none
  sends none.
- A test captures the `tracing` output of a run and asserts that no token,
  password or key appears in it.

## Design

- Auth is applied in `core` while building the `PreparedRequest`, so the CLI
  and the GUI get the same result and the history can record "Bearer ***".

## Results

Done 2026-12-05, in one session.

- **Inheritance** (`kerux_core::vars`): `Scope::for_request` records the
  auth an `inherit` request gets, the innermost folder's that does not
  inherit or the collection's, with where it is set
  (`Scope::inherited_auth`). `Resolver::auth` resolves it in the
  request's scope, so an inherited auth's variables follow the request's
  precedence (now written in the spec). `ResolvedAuth` lost `Inherit`.
- **Applying it** (`kerux_core::prepare`): Bearer and Basic send
  `Authorization`, an API key its header, after the request's headers;
  a header written by hand with that name, any case, is sent instead
  ([Q29](../open-questions.md#q29), answered by the owner). An API key in
  the query goes after the query params. Basic is base64 of the UTF-8
  `username:password`; base64 is 20 lines in `prepare` rather than a
  dependency, checked against RFC 4648's vectors and RFC 7617's example.
- **Secrets shown as `***`**: `vars::Text` keeps a shown form with each
  secret part hidden (`Key ***` for `Key {{api_key}}`; a credential
  field is `***` whole, even a literal). `PreparedRequest::redaction`
  holds the shown URL (`?api_key=***`), the shown value of each header
  that holds a secret (`Bearer ***`, `Basic ***`) and whether the body
  holds one; `PreparedRequest`'s `Debug` prints only those. Milestone 12's
  history uses the same fields.
- **Engine** (`kerux-http`): one `tracing` `debug` event per request
  (method, shown URL, shown headers) and per outcome (status, time,
  size, or the error). `tracing` 0.1.44 was already in the tree through
  hyper-util and GPUI, so no new package (approved 2026-12-05). No
  subscriber ships yet. Errors show the shown URL and never a header
  value; reqwest's errors drop their URL (`without_url`). Headers that
  hold a secret are marked sensitive and are dropped on a cross-origin
  redirect, like `Authorization`: before this, an API key header followed
  a redirect to another origin.
- **Tests**: `crates/http/tests/auth.rs` sends a collection that covers
  every auth type through the engine to `bench-server`. The collection
  has a bearer on the collection, Basic on a folder, an API key header on
  a subfolder, plus `none`, a query key and a literal token, with the
  credentials as secrets from a test store. It also checks the
  header-by-hand rule and that the key header is not sent across
  origins. `crates/http/tests/auth_tracing.rs` installs a process-wide
  subscriber that records every event and span of every crate at every
  level. It runs the six requests and three failures (connection
  refused with the key in the query, bad URL, a token that is no header
  value) and asserts that no token, password, key or Basic credential
  appears in the log, the errors or `Debug`. The shown forms do appear.

Tests: `cargo test --workspace`, clippy, fmt, `deny`, `arch-check` green
on Windows.

**Measurements** (Windows, release, `perf-bench --no-build`): GUI binary
24.8 MiB (24.8); idle private 16.2 MiB (16.4–16.5), RSS 71.4 MiB. Startup
median of 20: **463.5 ms, over the 300 ms budget**, on a loaded machine
(about 40 % CPU used by other applications during the run). This change
does not touch the GUI's startup path. It has to be re-measured on an
idle machine before it counts either way. `cli-overhead`'s `kerux run`
side is still `skipped` (milestone 14): the per-request cost of `prepare`
gets measured there.

Left for later: `reqwest` logs through `log`, not `tracing`, and nothing
records it yet; the CLI's subscriber (milestone 14) decides whether to
bridge it, and it would have to stay at a level that prints no URL. A
body that holds a secret is only flagged; how the history keeps one is
milestone 12.
