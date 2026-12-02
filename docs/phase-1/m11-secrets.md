# Phase 1, milestone 11 — Secrets in the keychain

[Phase 1](README.md) · Proposed · Labels: `area:storage` `area:core`

## Goal

Secret values live in the OS keychain; collection files hold references
only. Done when:

- Set / get / delete through `keyring` pass with its mock credential store
  (unit tests) and with the real store on Windows (test marked `#[ignore]`,
  run by hand).
- A test writes a collection whose variables include secrets and asserts that
  no secret value appears in any file written.
- Resolution chain keychain → environment variable
  `KERUX_SECRET_<NAME>` (or a mapping in the environment file) →
  error ([Q11](../open-questions.md#q11)); the CLI resolves secrets this way
  on the Linux runner, which has no secret service.
- A missing secret is an error naming the reference, never the value of
  another secret.

## Design

- Keychain entries are keyed by collection id + environment + variable name;
  the collection id is a UUID stored in the collection's root file, so two
  clones of the same repo share entries on one machine.

## Results

_Pending._
