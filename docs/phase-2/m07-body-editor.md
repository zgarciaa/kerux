# Phase 2, milestone 7 — Body editor

[Phase 2](README.md) · Proposed · Labels: `area:gui`

## Goal

Edit every body type. Done when:

- A body type selector (none, JSON, form-urlencoded, multipart, raw, binary);
  switching keeps each type's content until save (GPUI test).
- JSON and raw use gpui-component's code editor with Tree-sitter
  highlighting (JSON, XML, plain text); "Format JSON" reformats in place.
- Form-urlencoded and multipart use key/value tables; multipart rows can be
  a file (file picker, stored relative to the collection when inside it).
- Binary picks a file.
- `perf-bench --scenario typing`: p95 key → frame < 16 ms with a 1 MB JSON
  body.

## Results

_Pending._
