# Phase 1, milestone 7 — Methods, params and headers

[Phase 1](README.md) · Proposed · Labels: `area:http`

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

_Pending._
