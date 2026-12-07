# Phase 1, milestone 15 — CLI JUnit report

[Phase 1](README.md) · Done 2026-12-07 · Labels: `area:cli` `good first issue`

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

Done 2026-12-07, in one session. No new dependency: the XML is written by
hand in `crates/cli/src/junit.rs`.

```xml
<testsuite name="b" tests="1" failures="1" errors="0" skipped="0" time="0.001">
  <testcase classname="b.wrong" name="Wrong" time="0.001">
    <failure type="assert" message="2 of 3 asserts failed">GET http://127.0.0.1:8787/echo?key=***  200 OK
status is one of 201, 204: expected one of 201, 204, got 200
jsonpath $.uri equals &quot;/&quot;: expected &quot;/&quot;, got &quot;/echo?key=***&quot;</failure>
  </testcase>
</testsuite>
```

**Criteria.** `crates/cli/tests/run.rs` runs the binary against
bench-server and compares three reports with `insta` snapshots; the human
output with a report in a file is the same snapshot as without one.

- **The schema** is `junit-10.xsd` of Jenkins's xunit plugin (MIT), in
  `crates/cli/tests/fixtures/`. GitLab has none: its parser and Jenkins's
  were read instead. The report was not uploaded to either.
- **`xmllint` validates it**: no crate in the tree does. Where it is not
  installed the check is left out, except on the Linux and macOS CI
  runners, where the test fails; `check.yml` installs it on Linux.

**Decisions not in the design.**

- **One `<failure>` per request**, with every failed assert in its text:
  Jenkins reads only the first. The text repeats the request line and the
  messages, for viewers that leave out the `message` attribute.
- **`classname` is the request's path** with dots, `users.create-user`:
  GitLab tells tests apart by suite, class and name, and display names can
  repeat. Jenkins groups by what is before the last dot.
- **A suite is named by its folder's path**; the top level, by the
  collection's name. A folder with no requests of its own has none.
- **What `--bail` leaves out is `<skipped>`**, so every request is in the
  report. `Run::requests` in `core` lists them.
- **Times have three decimals**, the most the schema takes in a suite. A
  request with no response counts from its start: a timeout shows as 30 s.
- **Without `--output` the report goes to stdout, alone.**
- **The file is created before anything is sent**: if it cannot be, exit
  code 2. Its folder has to exist. A report that cannot be written at the
  end is exit code 1.
- **No timestamp or host name**: both are optional, and a date needs a
  dependency or a calendar by hand.
- Characters that XML 1.0 does not allow become U+FFFD.

Tests: `cargo test --workspace`, clippy, fmt, `deny`, `arch-check` green
on Windows, with `xmllint` installed. Not run on WSL: CI covers Ubuntu.

**Measurements** (Windows, release, `cli-overhead`, without a report):
curl 333 µs per request, `kerux run` 498 µs, overhead **0.2 ms** (budget
< 5 ms). `kerux.exe` is 6.3 MiB, as before.

Left for later: the CI step that runs `examples/basic` and uploads the
report ([milestone 19](m19-exit.md)).
