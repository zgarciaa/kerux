# Phase 1, milestone 17 — Export to cURL

[Phase 1](README.md) · Done 2026-12-07 · Labels: `area:import` `good first issue`

## Goal

A request becomes a `curl` command. Done when:

- Round trip: `import(export(r)) == r` for every request in `examples/`.
- Quoting is correct for bash (single quotes, embedded quotes); there is no
  PowerShell form unless users ask for one ([Q25](../open-questions.md#q25)).
- Variables can be left as `{{name}}` or resolved; secrets are `***` unless
  explicitly included.

## Results

Done 2026-12-07, in one session. `kerux_import::curl::export` gives the
command of a request in its `Scope`. No new dependency. Nothing calls it
yet: the GUI does in [Phase 2 milestone 13](../phase-2/m13-import-export.md).

**Criteria.**

- **Round trip**: every request in `examples/` comes back the same in what
  it sends. A command has no place for the name, description, variables,
  asserts and disabled entries; `inherit` comes back as the auth it
  inherits, and an API key as its header or query param.
- **Quoting**: `'…'`, with `'''` for a quote. Text with control characters
  is `$'…'`, because a tab or a CR does not survive being pasted in a
  terminal; so is text with both `!` and a line break (history expansion in
  older versions of bash).
- **Variables and secrets**: `Names::Keep` or `Names::Resolve`, and
  `Secrets::Hide` or `Secrets::Include`. Hidden secrets are not read, so
  the keychain is not touched. A credential written as text in an auth is
  hidden too; one in a header written by hand is not, as in the history.
- **Against curl**: `tests/against_curl.rs` runs 10 exported commands with
  bash and compares what arrives with what Kerux sends. Unix only: Git's
  bash on Windows changes arguments that look like paths.

**Decisions not in the design.**

- **No `-L`**, although Kerux follows redirects: curl would repeat a `-X`
  method and send an API key header to another host, which Kerux does not.
- **What curl cannot send is an error**, not a command that sends something
  else: a part with `=` in its name, a multipart body without parts, a NUL,
  a header that is not valid.
- **Files have their full path when variables are resolved**, so that the
  command runs from any folder. With `{{name}}` kept they are relative, as
  in the collection.
- **The URL is encoded as Kerux's URL parser does** (`é`, spaces), because
  curl sends the path as given or refuses it. `-g` is added when `[` or `{`
  are left in it.
- A name that no scope defines is an error when resolving; asserts are not
  looked at.

**Known difference**: with a `Content-Type: multipart/mixed` header written
by hand, curl writes `attachment` instead of `form-data` in each part.

Tests: `cargo test --workspace`, clippy, fmt, `deny`, `arch-check` green on
Windows; the crate's tests and clippy on WSL too. No measurements: no
binary uses the crate.
