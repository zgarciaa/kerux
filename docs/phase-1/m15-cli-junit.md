# Phase 1, milestone 15 — CLI JUnit report

[Phase 1](README.md) · Proposed · Labels: `area:cli` `good first issue`

## Goal

`--reporter junit --output <file>` writes a JUnit XML report. Done when:

- The report validates against the JUnit XSD used by Jenkins and GitLab (a
  copy of the schema in `tests/fixtures`).
- One test suite per folder, one test case per request; failed asserts
  become `<failure>` with the messages from
  [milestone 13](m13-asserts.md); request errors become `<error>`; times in
  seconds.
- The human output still goes to stdout when the report goes to a file.

## Design

- Reporters consume the run events of [milestone 14](m14-cli-run.md);
  adding another one later (JSON) touches only `cli`.

## Results

_Pending._
