# Phase 1, milestone 18 — Import Postman v2.1

[Phase 1](README.md) · Done 2026-12-07 · Labels: `area:import` `good first issue`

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

Done 2026-12-07, in one session. `kerux import postman <file> <folder>`
writes the collection and prints the report. The command was not in the
goal; the owner asked for it.

**Crates** ([Q15](../open-questions.md#q15)). `parse_postman_collection`
0.2.4 (December 2025) brings `serde_yaml`, which is not maintained, and
`error-chain`. The importer is our own, over `serde_json::Value` and not
types: an odd field costs at most its request. `getrandom` gives the new
collection's `id`.

**Criteria.**

- **Conversion**: `crates/import/tests/fixtures/postman/shop.json`, written
  for the tests, has folders, the body modes (raw JSON, XML and text, form,
  multipart, file, GraphQL), Basic, Bearer and API key auth, and collection
  and folder variables. What it becomes is in `shop/` next to it.
- **The result** loads as the collection that was created, saves back byte
  for byte, and runs with the CLI against bench-server (14 requests).
- **Report**: every difference with its place (`Users / Log in`). Scripts
  are in `[scripts]`, which spec v1 did not have and now does
  ([Q33](../open-questions.md#q33)).

Two public collections of Adyen (57 and 190 requests) were imported by hand,
and all their requests resolve and are sent to bench-server. They are not in
the repo.

**Secrets** ([Q32](../open-questions.md#q32)), in
`kerux_core::new_collection`:

- The credentials of every auth, `Authorization` headers and Postman's
  `secret` variables become secrets of the collection, with the variables
  they use. The values go to the keychain. Without one, or with
  `--no-keychain`, the report names the environment variable to set.
- Text that may be a secret by its name (a `Cookie` header, a `password`
  field, an `apiKey` variable) stops the import, with nothing written, until
  `--possible-secrets move` or `keep` says what to do.
- The value of a secret is also replaced by `{{name}}` in the rest of the
  files, if it has 8 characters or more with letters and digits. In scripts
  and descriptions that is only text, and the report says where.
- **Not found**: a credential that is only in a JSON body or in a script.

**Decisions not in the design.**

- **The folder must be new or empty** (`.git` does not count): other `.toml`
  files in it would become requests. `collection.toml` is written last.
- **An auth Kerux does not have becomes `none`**, not `inherit`, so that the
  request does not go out with other credentials.
- **`/:id` becomes a variable of the request**, or its value when that is
  another variable. It is `path_id` when `id` is already a variable.
- **Names that Kerux does not allow are changed**: `base url` is `base_url`.
  Dynamic variables (`{{$guid}}`) are sent as text.
- **A GET loses its body** unless the collection has
  `disableBodyPruning`, because Postman does not send it.
- **Left out**: saved responses, the descriptions of params and headers,
  disabled variables and scripts. Files are not copied.
- v2.0 is refused, with a message to export it as v2.1. Postman environments
  are not imported: the report lists the variables that nothing defines.

**Measured** on Windows: `cli-overhead` 0.1 ms per request; `kerux.exe` is
7.0 MiB (6.3 at milestone 14).

Tests: `cargo test --workspace`, clippy, fmt, `deny`, `arch-check` green on
Windows. Not run on WSL: CI covers Ubuntu. The CLI's tests do not touch the
real keychain; keeping the values is tested with a keychain in memory.
