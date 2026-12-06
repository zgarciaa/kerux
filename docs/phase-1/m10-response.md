# Phase 1, milestone 10 — Response model

[Phase 1](README.md) · Done 2026-12-05 · Labels: `area:core` `area:http`

## Goal

The response the viewer, the asserts and the history read. Done when tests
cover:

- Status code and reason; headers in order with repeats; cookies parsed from
  `Set-Cookie` (name, value, domain, path, expiry, flags).
- Body as bytes, decompressed (gzip, br, deflate), with both sizes kept
  (on the wire and decoded); header size too.
- Bodies over 100 MB are truncated and flagged
  ([Q22](../open-questions.md#q22)).
- Timings: total and time to first byte. DNS, connect and TLS are left for
  later, if users ask ([Q14](../open-questions.md#q14)).
- Errors are typed (DNS, connect, TLS, timeout, cancelled, too many
  redirects) with the URL in the message.

## Design

- A cookie jar per collection keeps cookies between requests for the
  session, in memory only, never in the collection
  ([Q20](../open-questions.md#q20)); a test checks that a cookie set by one
  response is sent with the next request.

## Results

Done 2026-12-05, in one session.

**What was built.**

- `kerux_core::http::Response`: `status`, `reason` (the standard phrase of
  the code, empty for a code without one), `headers`, `cookies`, `body`
  (decoded), `encoding` (a `Content-Encoding` left on the body),
  `truncated`, `size` (`headers`, `wire`, `decoded`) and `timings`
  (`first_byte`, `total`). `elapsed` is gone: `timings.total`.
- `HttpError` is a struct, `{ url, kind }`: `url` is the request's shown
  URL (secrets as `***`), and it displays as `<url>: <reason>`. Kinds:
  `Cancelled`, `InvalidRequest`, `Dns { host, reason }`, `Connect`, `Tls`,
  `Timeout`, `TooManyRedirects`, `BodyFile`, `Decode { encoding, reason }`,
  `Network` (after connecting) and `Engine`. `RequestHandle::new` takes the
  shown URL, so a cancel resolves to an error that names it too.
- `kerux_core::cookie`: `Cookie::parse` (RFC 6265 section 5.2, plus
  RFC 6265bis's nameless cookies and `SameSite`), the cookie-date
  algorithm, and `CookieJar`: domain and path matching, host-only cookies,
  `Secure` set and sent only over https, the `__Secure-` and `__Host-`
  prefixes, replacing a cookie in place, deleting by expiry, and the
  `Cookie` header's order (longer paths first, then older). A jar is a
  cheap handle (`Arc<Mutex<…>>`); the caller keeps one per collection and
  sets it in `SendOptions::cookies`, which is no longer `Copy`. `Cookie`'s
  `Debug` prints the value as `***`.
- `kerux-http`:
  - `decode`: the body goes through a chain of `Write` decoders (flate2's
    `MultiGzDecoder`, `ZlibDecoder` or `DeflateDecoder`, and
    brotli-decompressor) into a buffer that refuses bytes past the cap,
    which stops the chain at once. A small gzip that inflates to
    gigabytes stops at the cap. `deflate` is zlib or raw deflate,
    decided by the first two bytes as browsers do. Codings stack
    (`br, gzip`). A `HEAD` or empty body is not decoded.
  - `dns`: host names resolve through `tokio::net::lookup_host` (what
    reqwest's default resolver does) behind our own error type, so a
    failed lookup is `Dns` whatever the OS message says. TLS failures are
    found by looking through the `io::Error`s for rustls's error. Any
    other failure to reach the host is `Connect`, with the OS's reason
    instead of reqwest's wrapping.
  - Cookies: before each hop the jar's `Cookie` header goes in, marked
    sensitive; after each response, redirects included, its `Set-Cookie`
    headers go into the jar.
  - Sends `Accept-Encoding: gzip, deflate, br` unless the request sets one.
- `bench-server` `/respond?status=&header=Name:Value&delay_ms=&body_delay_ms=`
  answers with that status and those headers, and with the request's body
  as its body, byte for byte. Tests send the compressed body they want
  back. `body_delay_ms` sends the headers first.
- Tests: `crates/http/tests/response.rs` (14, against bench-server), unit
  tests in `core::cookie` (15), `kerux-http`'s `decode` (7) and
  `xtask::server` (`/respond`). `crates/http/tests/fixtures/json-65536.br`
  is `/json/65536` compressed by the reference `brotli -q 11` (1.1.0).
  `*.br` files are binary in `.gitattributes`.

**Criteria.**

- Status `201 Created`; `299` has an empty reason. Headers keep repeats
  (`x-repeat: a`, `x-repeat: b, c`). `size.headers` equals the bytes of
  the status line and headers bench-server sends, read raw from a socket
  (126 bytes for a `404` with two extra headers).
- Four `Set-Cookie` headers: three cookies with name, value, `Domain`
  (lowercased, without the dot), `Path`, `Max-Age` counted from receipt
  (it wins over `Expires`), `Expires`, `Secure`, `HttpOnly` and `SameSite`.
  The fourth, with no name and no value, is left out. The headers stay
  as received.
- Cookie jar: a cookie set by one response goes with the next request to
  `/echo` (`cookie: sid=abc`). One set on a `302` goes to where the
  redirect leads (`sid=abc; hop=1`). `Max-Age=0` deletes it. A
  `Cookie` header written by hand is sent alone, and with no jar nothing
  is sent.
- gzip, x-gzip, deflate (zlib and raw), br and `br, gzip` decode to the
  same 64 KiB; `size.wire` is the compressed length, `size.decoded` the
  decoded one. `Content-Encoding: gzip, zstd` keeps the body as received,
  with `encoding = "gzip, zstd"`. A body that is not gzip fails with
  `Decode` and the URL.
- Cap: with a 1,000-byte cap, 300 KB of gzipped JSON gives its first 1,000
  bytes, `truncated`. With the default cap, 101 MiB of gzipped zeros
  (about 100 KiB on the wire) gives exactly `MAX_BODY_BYTES`, `truncated`.
- Timings: `delay_ms=150&body_delay_ms=150` gives `first_byte` between 150
  and 290 ms, `total` ≥ 300 ms.
- Errors: `kerux-test.invalid` is `Dns { host: "kerux-test.invalid" }`. A
  closed port is `Connect` with the OS reason. `https://` to bench-server
  is `Tls` (as is the tunnel test through the proxy, which used to be
  `Network`), with `?key=***` in the message and never the key. Timeouts,
  too many redirects and cancels name the URL.

**Decisions not in the design.**

- **Header order**: hyper's `HeaderMap` groups the values of a name at
  that name's first appearance. Repeats and their order are kept, but
  how different names interleave on the wire is not. Keeping it needs
  hyper's `preserve_header_order`, which reqwest does not expose.
- **Reason** is the standard phrase, not the one on the wire: reqwest
  exposes only the code. A custom phrase would need hyper as a direct
  dependency, to read its `ReasonPhrase` extension.
- **Header size** is counted as HTTP/1.1 sends the headers (status line,
  `name: value` lines, CRLFs, blank line), from the parsed headers. It
  matches the wire for HTTP/1.1, which is all the client speaks.
- **Error URL**: the request's shown URL, before any redirect. The URL of a
  later hop comes from the server and could carry what it echoes back.
- **A `Cookie` header written by hand** is sent and the jar adds none, the
  rule [Q29](../open-questions.md#q29) set for `Authorization`.
- **Jar without a public suffix list**: it refuses a dotless `Domain` that
  is not the host itself (`Domain=com`), but not `Domain=co.uk`. That is
  acceptable in a session jar a user fills with their own APIs.
- **A body that does not decode** fails the request (`Decode`), as curl
  `--compressed` does, rather than showing a half-decoded body. An
  unsupported coding is not an error: the body is kept as received. Some
  truncated streams pass unnoticed: zlib and raw deflate cut short (gzip
  and br are checked).
- **Decoding runs on the engine thread**. A 100 MiB gunzip blocks the
  engine's other requests for its duration, never the UI.
- **Dependencies** (approved 2026-12-05): `flate2 1.1` (rust backend,
  already in the tree through GPUI) and `brotli-decompressor 6` (new, with
  `alloc-no-stdlib` and `alloc-stdlib`; BSD-3-Clause/MIT) in `kerux-http`;
  tokio `time` for xtask. No new duplicate in `cargo deny`'s list.

Tests: `cargo test --workspace`, clippy, fmt, `deny`, `arch-check` green
on Windows.

**Measurements** (Windows, release, `perf-bench --no-build`): GUI binary
**25.1 MiB** (24.8, +0.3 for the decoders); idle private 16.3 MiB (16.2),
RSS 71.4 MiB; `large-json` RSS 94.1 MiB (private 37.5), longest frame 8.1
ms while formatting, 3.9 ms scrolling; `cancel` shown in 4.9 ms. Startup
median of 20: **399.5 ms, over the 300 ms budget**, with about 45 % of the
CPU used by other applications (the same conditions gave 406 ms at Gate 1,
276 ms when measured again on an idle machine). This change does not touch
the startup path (the HTTP client is built on the first request); startup
has to be measured again on an idle machine.

Left for later: a custom reason phrase and the original header order
(both need hyper's extensions); timing phases ([Q14](../open-questions.md#q14));
saving a truncated body to a temp file on request (Q22, with the viewer);
how the history keeps cookies and `Set-Cookie` (milestone 12).
