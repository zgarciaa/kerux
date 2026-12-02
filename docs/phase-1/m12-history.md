# Phase 1, milestone 12 — History in SQLite

[Phase 1](README.md) · Proposed · Labels: `area:storage`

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

_Pending._
