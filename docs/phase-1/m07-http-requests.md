# Phase 1, milestone 7 — Methods, params and headers

[Phase 1](README.md) · Done 2026-12-04 · Labels: `area:http`

## Goal

The engine sends any method with params and headers from a resolved request.
Done when integration tests against `bench-server` (`/echo` returns what it
received) cover:

- GET, POST, PUT, PATCH, DELETE, HEAD, OPTIONS and a custom method.
- Query params: disabled ones skipped; spaces, Unicode and reserved
  characters encoded once (not twice when the URL already has a query).
- Headers: order kept, repeated names sent as separate headers, disabled
  ones skipped.
- Timeout: a request to `/hang` with a 200 ms timeout fails with `Timeout`
  in < 250 ms.
- Redirects: followed up to a limit by default, configurable per request.
- Proxy: the system / `HTTPS_PROXY` settings are honored (test with a local
  proxy in `bench-server`).
- `cargo deny check` still bans OpenSSL (rustls only).

## Design

- `core` turns a `Request` plus scopes into a `PreparedRequest` (all
  variables resolved); `http` only sends `PreparedRequest`s. The CLI and the
  GUI never build a reqwest request themselves.
- One reqwest `Client` per collection run, so connections are reused.

## Results

Done on 2026-12-04, in one session.

**What was built.**

- `kerux_core::prepare` (`crates/core/src/prepare.rs`): `prepare` turns a
  `ResolvedRequest` into a `PreparedRequest`; `prepare_request` resolves
  and prepares a request of a `Scope` in one call (what a run does per
  request). `url_with_query` appends the enabled query params after a
  query written by hand in `url` (joined with `&`, before a `#fragment`);
  `encode_component` percent-encodes them. No new dependency: the encoder
  is a dozen lines.
- `PreparedRequest` gains `options: SendOptions` (`timeout`, `redirects`:
  `Redirects::Follow { max }` or `Manual`). `HttpError` gains `Timeout`
  and `TooManyRedirects { max }`; milestone 10 types the rest.
- `kerux-http`: the timeout is a deadline taken in `send` and covers the
  whole exchange (`tokio::time::timeout_at`); redirects are followed by the engine with
  reqwest's own policy off; proxies from the environment and the system.
- `bench-server`: `/redirect/<n>[?status=]`, `/redirect-to?url=&status=`,
  `/echo` for any method (it was already), and `server::spawn_proxy`, a
  forward proxy that forwards absolute-form requests, tunnels `CONNECT`
  and logs each request line.
- Tests: `crates/http/tests/requests.rs` (model → `prepare_request` →
  engine → `/echo`) and `crates/http/tests/proxy.rs`; unit tests in
  `core::prepare` and `xtask::server`.

**Criteria.**

- Methods: GET, POST, PUT, PATCH, DELETE, OPTIONS and the custom PROPFIND
  and PURGE reach `/echo` as written; HEAD gets the status and headers
  without a body.
- Query params: disabled ones are not sent (nor their variables
  resolved); `a b`, `São Paulo/東京` and `&=?#+%/` arrive encoded once; a
  hand-written `?raw=a%20b&sp=c d&x` arrives as `raw=a%20b&sp=c%20d&x`
  (the `url` crate makes it valid, nothing is encoded twice), then the
  params.
- Headers: disabled ones skipped, each value its own header line, and
  names in the order of their first appearance. **hyper writes a repeated
  name's lines together**, at the place of its first one: `A, R:1, B, R:2`
  goes out as `A, R:1, R:2, B`. Servers must not depend on the order of
  different names (RFC 9110 §5.3), so this stays; the test pins it.
- Timeout: `/hang` with 200 ms fails with `Timeout(200ms)` between 200 and
  250 ms on both runtime flavors, on Windows and WSL (the test asserts it;
  the two take ≈ 0.4 s together). The first version started the timeout
  after building the reqwest client, which the first request of an engine
  does (TLS setup, OS certificates): on WSL, with the other tests running,
  it fired at 257 ms. The deadline is now taken in `send`, so that setup
  counts against it.
- Redirects: followed up to 10 by default (11 hops is
  `TooManyRedirects { max: 10 }`), per request `Follow { max }` or
  `Manual` (the `302` is the response).
- Proxy: a child process with `HTTP_PROXY` and `HTTPS_PROXY` pointing at
  `spawn_proxy`: the http request is forwarded through it, the https one
  opens a `CONNECT` tunnel (the TLS handshake then fails: `bench-server`
  has no TLS). The child keeps the parent's environment untouched.
- `cargo deny check`: bans ok (no OpenSSL), licenses ok.

**Decisions not in the design.**

- **Timeout and redirects are not in the file**
  ([Q28](../open-questions.md#q28), *Proposed*): `SendOptions` set by the
  caller; defaults 30 s over the whole exchange and 10 redirects.
- **The engine follows redirects itself**, so requests with different
  settings share one reqwest client and its connection pool (a reqwest
  policy is per client). It follows the Fetch standard: a `303`, or a
  `301`/`302` to a `POST`, becomes a `GET` without its body and its
  `Content-*` headers (`HEAD` stays `HEAD`); `307`/`308` keep the method
  and body; another origin (scheme, host or port) gets no
  `Authorization`, `Cookie`, `Proxy-Authorization` or `WWW-Authenticate`.
  Only `http`/`https` targets are followed; a `3xx` without a usable
  `Location` is the response.
- **System proxy settings**: reqwest's `system-proxy` feature (approved
  2026-12-04). The variables win over the system settings. On Windows it
  reuses windows-registry 0.4, already in the tree; on macOS it adds
  system-configuration 0.7 next to GPUI's 0.6, the only new package in
  `Cargo.lock`.
- **Query encoding**, now written in the spec: everything but RFC 3986's
  unreserved characters is `%XX` (space `%20`, not `+`); an empty value
  is sent as the name alone, as Postman does. Bodies (milestone 8) and auth
  (milestone 9) are not prepared yet: `prepare` leaves them out.
- "One reqwest `Client` per collection run": the client belongs to the
  `HttpEngine` (built on its first request), so a run, and every run of
  the process, reuses its connections.

Tests: `cargo test --workspace`, clippy, fmt, `deny`, `arch-check` green
on Windows; `cargo test --workspace --exclude kerux-gui` green on WSL
Ubuntu, `kerux-http` five runs in a row.

**Measurements** (Windows, release, `perf-bench --no-build`): GUI binary
24.7 MiB (unchanged); idle private 16.2 MiB (RSS 76.0); `cancel` shown in
2.8 ms, longest frame 3.2 ms; `large-json` RSS 99.0 MiB (private 37.8),
longest frame 4.6 ms. All within budget; the GUI does not call
`prepare` yet.
