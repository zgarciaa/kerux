# Phase 1, milestone 8 — Request bodies

[Phase 1](README.md) · Done 2026-12-04 · Labels: `area:http`

## Goal

JSON, form-urlencoded, multipart, raw and binary bodies. Done when
`bench-server` asserts the exact bytes and `Content-Type` received for:

- JSON (sent as written, `application/json` unless a header overrides it).
- form-urlencoded (encoding of `&`, `=`, `+`, spaces and Unicode).
- multipart with text fields and a file (boundary, file name, part content
  type).
- raw with a user-chosen content type.
- binary from a file.

Also: file paths are resolved relative to the collection root, and a missing
file is an error naming it; a 100 MB binary body is streamed (RSS growth
recorded; it must not hold the whole file).

## Design

- File references are paths inside the collection, so a collection stays
  portable across machines (spec v1 decides how absolute paths are
  treated).

## Results

Done on 2026-12-04, in one session.

**What was built.**

- `kerux_core::http`: `PreparedRequest::body` is a `RequestBody`, a list
  of `BodyChunk`s (`Bytes` or `File(path)`); no chunks is no body. Files are
  named, not read: the client reads them while it sends. `HttpError` gains
  `BodyFile { path, reason }`.
- `kerux_core::prepare` encodes every body type of spec v1 and appends its
  default `Content-Type` unless a header sets one; `prepare` now takes the
  collection folder (`Scope::root`) to resolve file paths.
  `form_urlencoded` is public; the multipart framing (RFC 7578) is built
  here, so `core` tests compare whole bodies with a fixed boundary.
- `kerux-http` (`src/body.rs`): before anything is sent, each file is
  checked (size, is a file); the body is then sent with a `Content-Length`
  (the files' sizes plus the bytes), a file read 256 KiB at a time on
  tokio's blocking pool. A body without files goes out as shared bytes.
  The request is built without its body and the body opened again for each
  hop, so a `307`/`308` sends a file body again.
- `bench-server`: `/echo` adds `body_hex` (the exact bytes); `/sink` counts
  and hashes (FNV-1a 64) a body without keeping it; the redirect routes
  read the body before answering. `xtask::own_memory` reads the calling
  process's RSS and peak RSS (Windows, Linux).
- Tests: `crates/http/tests/bodies.rs` (model → `prepare_request` →
  engine → `/echo`), `crates/http/tests/upload.rs` (100 MiB, its own test
  binary so no other test moves the peak); unit tests in `core::prepare`,
  `core::http` and `xtask::server`.

**Criteria.**

- JSON: sent as written, variables replaced without escaping, trailing
  newline kept; `application/json`; a `content-type` header (any case)
  overrides it.
- form-urlencoded: `q=a b`, `1+1=2`, `x&y`, `São Paulo/東京` arrive as
  `q=a%20b&expr=1%2B1%3D2&and=x%26y&city=S%C3%A3o%20Paulo%2F%E6%9D%B1%E4%BA%AC`;
  disabled fields are not sent (nor their variables resolved); an empty
  value keeps its `=`; repeated names are kept.
- multipart: the received bytes equal the expected body built from the
  boundary in the received `Content-Type`: two text parts (one with its own
  type), a CSV file part with `text/csv`, a binary file part with
  `filename="blob.bin"` and `application/octet-stream`, a non-ASCII name;
  the disabled part is not sent.
- raw: `text` with `content_type = "application/x-ndjson"` arrives with
  that type; without one, `text/plain; charset=utf-8`; `xml` is
  `application/xml`.
- binary from a file: 281,600 bytes holding every byte value arrive
  unchanged with `application/octet-stream`, or the type the body sets; an
  empty file is `Content-Length: 0`.
- File paths resolve against the collection folder; a missing file fails
  the request before anything is sent with
  ``cannot read body file `<root>/files/missing.bin`: the file does not exist``
  (also for a file part); a folder is `it is not a file`.
- 100 MiB file body (`/sink` checks length and hash): the peak RSS grew
  **1.9 MiB** in debug and **3.9 MiB** in release on Windows (RSS 10.8 →
  peak 12.8 MiB), **1.8 MiB** on WSL. The test fails over 32 MiB; reading
  the file into memory instead fails it at 100.9 MiB, so the probe works.
  Sent in 0.78 s (release) to 2.1 s (debug) over loopback.

**Decisions not in the design.**

- **Form encoding is the query's** (`%20` for a space, `+` as `%2B`), as
  curl's `--data-urlencode` and Postman send it, not HTML's `+` for a
  space: every form decoder reads `%20`, while a `+` is ambiguous outside
  form decoding. Written in the spec.
- **A `multipart/…` Content-Type set by hand without `boundary`** gets the
  generated one appended (otherwise the body cannot be parsed); with a
  boundary, or any other type, the header is the user's. Written in the
  spec.
- **Part headers**: a text part has no `Content-Type` unless it sets one; a
  file part defaults to `application/octet-stream` (no type guessing from
  the extension: that needs a table or a dependency). `"`, CR and LF in
  `name` and `filename` go as `%22`, `%0D`, `%0A`, as browsers do; CR and LF
  in a part's `content_type` become spaces. Written in the spec.
- **Boundary**: `kerux-` and 32 hex digits from std's randomly keyed
  hasher (no dependency); it is not checked against the files' contents,
  which are not read before sending.
- **Content-Length always**, `0` included (as curl), unless the request
  sets one. hyper would send none for an empty body.
- **A file that changes while it is sent**: at most its checked size is
  read, so the length stays right; a file that shrinks fails the request.
- **Dependencies** (approved 2026-12-04): `http-body 1` and `bytes 1`
  direct in `kerux-http` (both already in the tree through reqwest and
  hyper: no new package in `Cargo.lock`), tokio's `fs` feature; `windows-sys`
  `Win32_System_Threading` for xtask only.

Tests: `cargo test --workspace`, clippy, fmt, `deny`, `arch-check` green
on Windows; `cargo test --workspace --exclude kerux-gui` green on WSL
Ubuntu.

**Measurements** (Windows, release, `perf-bench --no-build`): GUI binary
24.8 MiB (24.7); idle private 16.4–16.5 MiB (16.2), RSS 76.2–88.3 MiB
(76.0, shared pages vary between launches); `cancel` shown in 3.1 ms,
longest frame 3.0 ms; `large-json` RSS 98.7 MiB (private 37.6), longest
frame 3.8–4.6 ms (13.2 ms on the first, cold run). All within budget; the
GUI does not send bodies yet.
