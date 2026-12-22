# Phase 2, milestone 10 — Send, status and response tabs

[Phase 2](README.md) · Done 2026-12-22 · Labels: `area:gui`

## Goal

Send the request and see the response's metadata. Done when GPUI tests
against `bench-server` cover:

- Mod+Enter sends, Esc cancels; status, total time and size appear in a
  summary bar.
- Tabs: body (raw for now; [milestone 11](m11-json-viewer.md) formats it),
  headers, cookies, timings, asserts (results from Phase 1
  [milestone 13](../phase-1/m13-asserts.md)).
- Errors (DNS, connect, TLS, timeout) show the typed message from Phase 1
  [milestone 10](../phase-1/m10-response.md).
- Each send is in the history.
- Longest frame < 16 ms during a send and a cancel (`perf-bench --scenario
  cancel` through the real editor).

## Results

Done 2026-12-22.

- **What is sent** is the request in the editor, saved or not, with the
  variables, secrets, inherited auth and cookies of where it is
  (`kerux_core::send::SendPlace`). Until now the window sent only the method
  and the URL as typed. Secrets are read on the background executor. A
  variable or secret with no value, or a chosen environment that does not
  load, stops the request: the pane says "The request was not sent" and why,
  and nothing goes in the history.
- **Mod+Enter and Esc** work with the focus anywhere in the window, the tree
  and the body's code editor included. Esc shows "Cancelled" at once, without
  waiting for the engine. Sending again cancels the request in flight.
- **Summary bar**: status (colored by class), total time, size, and a note
  when the body was cut.
- **Tabs**: Body, Headers, Cookies, Timings (first byte, download, total;
  sizes) and Tests, with the asserts that passed over all of them. The tab
  chosen stays for the next response. Header and cookie values over 4,096
  characters are cut on screen.
- **Errors** show the typed message of Phase 1 under "No response".
- **Cookies**: one jar per collection for the session
  ([Q20](../open-questions.md#q20)), and one for the tabs without a
  collection.
- **History**: responses, errors and cancelled requests are recorded, with
  secrets as `***`. The database opens with the first send. If recording
  fails, the response shows all the same and a notice says why, once.
- The timeout and redirects are the defaults of
  [Q28](../open-questions.md#q28) (its *Proposed* line): the settings have no
  field for them yet.
- The GPUI tests send through the real engine to `bench-server`: variables,
  a secret, inherited auth, cookies, asserts, DNS, connect, TLS and timeout
  errors, Esc from three places, and the history of each. `cargo xtask
  screenshot` adds six `response-*` screens; bench op `response`, and an
  `ended` ack after a `send`.

**Measured on Windows 11** (2026-12-22, release build, MiB; milestone 9's
binary measured the same day, except where noted):

| Scenario | Budget | Milestone 9 | Now |
|---|---|---|---|
| Longest frame, request running | < 16 ms | 2.5 ms | 2.7, 4.1 ms |
| Longest frame, after cancel | < 16 ms | 1.2 ms | 1.4, 1.8 ms |
| Cancel shown | ≤ 50 ms | 5.8 ms | 7.7, 8.6 ms |
| RSS, 10 MB JSON shown | ≤ 150 | 99.4 | 102.0, 103.2 |
| Longest frame, Send to formatted | < 16 ms | 4.2 ms | 7.0, 8.6 ms |
| Idle private, 500 requests, 30 s | ≤ 60 | 18.9 (its results) | 19.0 |
| Key to frame, p95, 1 MB JSON body | < 16 ms | 3.1 ms (its results) | 3.5 ms |
| GUI binary | < 40 | 30.1 | 32.3 |
| First frame, median of 12, collection reopened, three rounds in turns | < 300 ms | **322, 338.5, 388.5 ms** | **318.5, 341.5, 362 ms** |

Startup is over budget as before. In an earlier pair of rounds of 20 launches,
always with milestone 9 first, this binary was 31 and 39 ms slower; with the
order mixed there was no difference. The binary grew 2.3 MiB, most likely
SQLite, which nothing in the window used until now.

**Measured on WSLg** (2026-12-22, release build, software Vulkan, MiB, one
run on its default display):

| Scenario | Budget | Milestone 9 | Now |
|---|---|---|---|
| GUI binary | < 40 | **40.2 (over)** | **42.8 (over)** |
| Longest frame, request running / after cancel | < 16 ms | - | 3.6 / 1.1 ms |
| Cancel shown | ≤ 50 ms | - | 7.0 ms |
| RSS, 10 MB JSON shown | ≤ 150 | - | **203.4 (over)** |
| Longest frame, Send to formatted | < 16 ms | - | 3.7 ms |
| Idle private, 500 requests, 30 s | ≤ 60 | **159.8 (over)** | **162.6 (over)** |

The memory is the software renderer's, as before (169.5 MiB of RSS before the
request is sent). **The Linux binary is over budget**, and already was with
milestone 9: the last Linux size recorded was milestone 3's, 36.2 MiB. It has
to be under 40 before [milestone 15](m15-packaging.md), whose CI check would
fail the release. Startup was not measured on WSLg.

`cargo test --workspace` passes on Windows and on WSL.

Not done: a request in flight when the app quits is not in the history;
copying from the headers and cookies tables.
