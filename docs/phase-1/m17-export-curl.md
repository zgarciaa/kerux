# Phase 1, milestone 17 — Export to cURL

[Phase 1](README.md) · Proposed · Labels: `area:import` `good first issue`

## Goal

A request becomes a `curl` command. Done when:

- Round trip: `import(export(r)) == r` for every request in `examples/`.
- Quoting is correct for bash (single quotes, embedded quotes); there is no
  PowerShell form unless users ask for one ([Q25](../open-questions.md#q25)).
- Variables can be left as `{{name}}` or resolved; secrets are `***` unless
  explicitly included.

## Results

_Pending._
