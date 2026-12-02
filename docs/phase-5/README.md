# Phase 5 — Extensibility (ongoing)

Proposed 2026-12-01, at a high level. No end date: each milestone is its own
release once it is ready.

## Milestones

| # | Milestone | Area | Done when (summary) |
|---|---|---|---|
| 1 | Plugin protocol | docs | ADR for external-process plugins speaking JSON-RPC over stdio ([Q24](../open-questions.md#q24)): manifest, capabilities (importer, exporter, auth type, theme), lifecycle (start on first use, stop when idle), opt-in per plugin, nothing fetched from the network |
| 2 | Plugin host | core | the host starts, talks to and stops an example plugin (an auth type or an importer) with tests |
| 3 | Collections from OpenAPI | import | an OpenAPI document generates a collection with one request per operation and its examples; the crate is checked first ([Q15](../open-questions.md#q15)); `openapiv3` covers 3.0 only, so 3.1 needs another crate or own types |
| 4 | Mock server | core, cli | `kerux mock <collection>` serves saved example responses; tests drive it with the CLI runner |
| 5 | Community themes | gui | a documented theme file format, loaded from the config folder, checked against the WCAG tests on load |
