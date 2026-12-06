# Phase 1, milestone 12 — History in SQLite

[Phase 1](README.md) · Done 2026-12-06 · Labels: `area:storage`

## Goal

Every request sent is recorded in a local SQLite database. Done when:

- An entry holds the prepared request (secrets as `***`), the response
  status, headers, timings, sizes and the body up to 1 MB per entry
  ([Q22](../open-questions.md#q22)); a test checks the redaction.
- Paged queries newest-first, filtered by URL text, method and status;
  10k entries inserted and the first page read in < 50 ms (recorded).
- Retention: entries over the limit (count, configurable) are pruned on
  insert.
- Schema migrations through `PRAGMA user_version`; a test opens a v0 file and
  migrates it.
- The database lives in the platform data folder (`directories` crate),
  outside the collection, so history is never committed to Git.

## Design

- rusqlite with the `bundled` feature, so no system SQLite is needed on any
  platform.
- Writes go through one connection on a background thread; the UI never
  waits on SQLite.

## Results

Done 2026-12-06, in one session.

**What was built.**

- `kerux_core::history`:
  - `Entry::new(&request, &result, sent_at)` builds what is kept: the
    request as shown, and the response or the error text. Everything is
    redacted here, so the store never sees a secret.
  - `History`, the trait: `record` (returns at once), `flush`, `page`
    (`Filter`, the id to continue from, a limit), `entry`, `clear`.
- `Redaction` (in `PreparedRequest`): `body` is now the shown body
  (`field=kept%20***`) instead of a flag, and `secrets` lists the secret
  values the request holds. `vars::Text` tracks them.
- `kerux_storage::SqliteHistory`, and `history_path()`: `history.db` in
  `%LOCALAPPDATA%\kerux\data`, `~/Library/Application Support/kerux` or
  `~/.local/share/kerux`. One thread owns the connection and writes
  what is queued in batches of up to 256 entries. Reads go through the
  same queue, so they see every entry recorded before them.
- Schema v1: `entries` (what a list shows and filters) and `exchanges`
  (headers and bodies), so a filter scans no body.
- Tests: `kerux_core::history` (6), `kerux-storage`'s `history` (4) and
  `crates/storage/tests/history.rs` (11, plus one on Unix), one in
  `crates/http/tests/auth.rs`.

**Criteria.**

- Redaction: every request of `examples/basic`, with its own body and with
  a JSON, form, multipart and file body that hold a secret, is recorded
  with a response that repeats the URL, headers and body. No secret and no
  Basic credential is in the bytes of the database or its WAL. Against
  bench-server, `/echo`'s answer to each auth type is kept with `***`.
- 10,000 entries with 2 KB responses (`cargo run --release -p
  kerux-storage --example history -- <new-file>`, three runs on Windows,
  one on WSL):

  | | Windows | WSL |
  |---|---|---|
  | First page (50) | 0.3–0.4 ms | 0.3 ms |
  | First page, three filters | 0.6–0.8 ms | 0.7 ms |
  | Filter with no match (scans all) | 4.0–4.5 ms | 4.6 ms |
  | Open the file | 2.2–2.7 ms | 0.5 ms |
  | Record all 10,000 | 417–615 ms | 142 ms |

  The file is 40 MiB. The 50 ms line is read as the first page's.
- Retention: 1,000 entries recorded with a limit of 3 leave the newest 3.
- Migrations: a v0 file (a SQLite file without the schema) is migrated and
  keeps its own table. A failed step changes nothing. A file from a newer
  Kerux is an error and is not touched.

**Decisions not in the design.**

- **Credentials in responses** (owner, 2026-12-06): hidden as `***` are the
  values of `Set-Cookie`, `Cookie` and `Authorization` /
  `Proxy-Authorization` written by hand, and the request's secrets wherever
  the response repeats them. A credential the server creates, such as the
  token in a login's response body, is kept. The password of
  `http://user:password@host/` is hidden too.
- **Limits of that search**: it finds a secret as it is, percent-encoded or
  JSON-escaped, not in hex, UTF-16 or HTML escapes. A very short secret
  (`1`) is hidden everywhere it appears. A body left encoded (`zstd`) is
  not kept when the request has secrets.
- **1,000 entries by default** (owner, 2026-12-06): about 1 GB at worst.
- **1 MiB per entry covers both bodies**: the request keeps up to half,
  the response the rest. A file in a request body is kept as its path.
- **`clear` removes the data from the disk** (`VACUUM` and a WAL
  checkpoint). Pruned entries only free their space for new ones.
- **On Unix only the owner can read the file** (`0600`, new folders
  `0700`).
- **A failed write never fails a request**: the next `flush` gives the
  first error. A failed batch is lost whole.
- **Errors and cancels are entries too**, with no status.
- **Dependencies** (approved 2026-12-06): `rusqlite 0.43` (`bundled`, no
  default features) and `directories 6`. New packages: those two,
  `libsqlite3-sys`, `fallible-iterator`, `fallible-streaming-iterator` and
  `vcpkg` (build only).

Tests: `cargo test --workspace`, clippy, fmt, `deny`, `arch-check` green
on Windows. `kerux-core` and `kerux-storage` tests green on WSL Ubuntu.

**Measurements** (Windows, release): GUI binary 25.1 MiB (25.1), idle
private 16.2 MiB (16.3). Neither binary links `kerux-storage` yet: SQLite's
share of the size is measured when the CLI (milestone 14) or the GUI
(Phase 2) does.

Left for later: calling `record` on each send
([Phase 2 milestone 10](../phase-2/m10-send-response.md)), and whether
`kerux run` does ([Q30](../open-questions.md#q30), milestone 14).
