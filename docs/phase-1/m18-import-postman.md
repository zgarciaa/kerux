# Phase 1, milestone 18 — Import Postman v2.1

[Phase 1](README.md) · Proposed · Labels: `area:import` `good first issue`

## Goal

A Postman v2.1 collection becomes a collection folder. Done when:

- Fixtures (collections written for the tests, or public ones with a
  compatible license) convert: folders, requests, every body type, Basic /
  Bearer / API key auth, collection and folder variables.
- The result loads with `storage`, round-trips, and runs with the CLI against
  `bench-server`.
- Anything unsupported (pre-request and test scripts, OAuth2, other auth
  types) is listed in an import report with its location; scripts are kept
  in the request file in the form spec v1 sets aside for Phase 3.

## Design

- First check whether `parse_postman_collection` is maintained
  ([Q15](../open-questions.md#q15)); otherwise own serde types from the
  official v2.1 JSON schema.

## Results

_Pending._
