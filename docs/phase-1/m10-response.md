# Phase 1, milestone 10 — Response model

[Phase 1](README.md) · Proposed · Labels: `area:core` `area:http`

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

_Pending._
