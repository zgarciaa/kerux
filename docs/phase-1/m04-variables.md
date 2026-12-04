# Phase 1, milestone 4 — Variables and inheritance

[Phase 1](README.md) · Done 2026-12-03 · Labels: `area:core` `good first issue`

## Goal

`{{name}}` interpolation with inheritance collection → folder → request and
the active environment. Done when table-driven tests cover:

- Precedence, highest first: CLI `--var` > request > folder (innermost
  first) > environment > collection ([Q10](../open-questions.md#q10)).
- Interpolation in the URL, params, headers, body (every type) and auth
  fields.
- A variable whose value uses another variable; a cycle is an error naming
  the cycle (no stack overflow).
- An unresolved variable is an error that lists every missing name and where
  it is used; `--allow-unresolved` (CLI) leaves it as text.
- Escaping: `\{{x}}` stays literal.
- Secrets resolve through `SecretRef` (stubbed here, real in
  [milestone 11](m11-secrets.md)) and are never copied into error messages.

## Design

- A `Scope` chain built once per run; resolution is a pure function in
  `core`, so the GUI's highlighting of unresolved variables (Phase 2) reuses
  it.
- The environment sits below request and folder values, so a request can
  override a `base_url` the environment sets, and above the collection's
  defaults (Postman's order between those two).

## Results

Done on 2026-12-03, in one session.

**What was built.** `kerux_core::vars` (`crates/core/src/vars/`):

- `Scope`: the chain of `[variables]` tables, highest first. `Scope::new`
  takes the collection, the active environment's file stem (an unknown one
  is an error listing the known ones) and the `--var` values;
  `Scope::for_request(path)` adds the request and its folders (innermost
  first) and returns the request. `get(name)` gives the binding and its
  `Source`, which the GUI can show.
- `parse`: a template's pieces (text, variable) with their byte ranges, in
  linear time.
- `Resolver`: resolves one request's strings, each variable once and each
  secret read once (a cache), then `finish()` reports every missing name;
  `resolve_request` does both. It produces a `ResolvedRequest` (URL,
  enabled params and headers, body, the request's own auth) for
  [milestone 7](m07-http-requests.md) to turn into a `PreparedRequest`;
  `Resolver::auth` resolves a folder's or the collection's auth for
  [milestone 9](m09-http-auth.md)'s inheritance.
- `Text`: a resolved string that remembers whether a secret went into it
  (or it is a credential field); `Debug` and `Display` print `***` then.
- `SecretStore` with `SecretKey` (collection id, environment or none, name)
  and `SecretError::missing`, which names the reference and the
  environment variable to set; `NoSecrets` stands in until
  [milestone 11](m11-secrets.md). `env_var_name` gives
  `KERUX_SECRET_<NAME>` as the spec defines it.
- `Collection::request_with_folders(path)`: a request and its folders,
  outermost first.

**Changes from the design.**

- Escapes are not in the goal's detail, so the spec now says: exactly one
  backslash before `{{` is dropped and the braces are text; two or more are
  sent as written and the variable is resolved, so a JSON `\\` before a
  variable keeps working. Spec v1 is unreleased, so `version` stays 1.
- Nesting is limited to 64 levels (`MAX_DEPTH`, in the spec): resolution
  recurses, and a deep chain would otherwise overflow the stack (1 MiB on
  Windows' main thread). A deeper chain is an error naming its outermost
  variable.
- A secret's value is used as is (`{{` in a token is not read), and
  variables in disabled params, fields and parts are not resolved, so a
  missing one in them is no error. Both are in the spec.
- Every string that is sent is resolved: also param, header, field and part
  names, file paths and `content_type`. The spec lists them.
- Auth inheritance is left to [milestone 9](m09-http-auth.md), whose goal
  it is: `ResolvedRequest::auth` can be `Inherit`.
- `examples/basic/admin/send-note.toml` now has a request variable that
  uses a folder variable, and an escape in its body.

**Criteria.**

- Precedence: a test builds every combination of the six places that can
  define a name (`--var`, request, two folders, environment, collection)
  and checks the highest wins: done.
- Interpolation in the URL, params, headers, every body type and every auth
  type: done (table of the six bodies; auth table).
- Nested variables, and cycles named as `a → b → a` (self, two and three
  variables): done. A 60-level chain where each variable uses the next
  twice resolves at once (the cache); 64 levels resolve, 65 and 100,000
  are an error, not a stack overflow.
- Every missing name listed with where it is used (URL, header, body, auth
  field, another variable's value); `OnUnresolved::Keep` (the CLI's
  `--allow-unresolved`) leaves `{{name}}`: done.
- `\{{x}}` stays literal; the parser's table covers escapes, invalid names
  and extra braces: done.
- Secrets resolve through `SecretStore` with the environment's or the
  collection's key, are never printed by `Debug` or errors (also when a
  secret is inside another variable), and a missing secret's error names
  the reference: done.
- `crates/storage/tests/variables.rs` builds `examples/basic` and resolves
  its nine requests in both environments, checks the folder variable,
  nested variable, escape and secrets, and that `--var` wins.
- Tests: 17 new in `core` (46 in all), 3 in `storage`. Workspace tests,
  clippy, fmt, `cargo deny check` and `arch-check` green on Windows. No new
  dependency.
- Budget: no binary calls `vars` yet, so nothing measured changes; the CLI
  overhead is measured from [milestone 14](m14-cli-run.md).
