# Phase 1, milestone 8 — Request bodies

[Phase 1](README.md) · Proposed · Labels: `area:http`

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

_Pending._
