# Open questions

Ambiguities and contradictions found while turning the proposal into phases,
and how each was settled. A new question gets the next number, a *Proposed*
answer and the milestone it blocks; until the owner answers, the docs follow
the proposed answer and say so. Answered questions move to
[*Answered*](#answered) with their answer and date, so the links to them keep
working.

## Open

The next question is Q38.

### Q28

**Timeout and redirect settings per request.** Phase 1 milestone 7 asks
for a timeout and for redirects "followed up to a limit by default,
configurable per request", but spec v1 has no field for either. *Proposed
(2026-12-04, followed by milestone 7):* they are not in the collection
file in spec v1. `PreparedRequest` carries `SendOptions` (timeout,
redirects) that the caller sets: the CLI from flags, the GUI from its
settings, when those land. Defaults: a 30 s timeout over the whole
exchange (redirects and the body included), and redirects followed up to
10 (reqwest's and Postman's default; one more is an error). A request-level
setting in the file waits for spec v2 and for users asking. Blocks: nothing
(milestone 7 is built on this answer; changing the defaults is one line).

### Q35

**What the URL in the editor means, and where its query goes.** Phase 2
milestone 6 keeps the URL and the params table in step, "keeping
encoding", but a request keeps two kinds of query: `query` params, literal
text that is encoded once when sent, and a query written by hand in `url`,
sent as written. The editor shows one URL. *Proposed (2026-12-15, followed
by milestone 6):* the URL reads as a browser or curl would read it, so it
means what it would mean there: `url`, then the enabled params, with spaces
and non-ASCII letters shown as they are, `%XX` a byte and `+` a space. The
characters that would split a param or change it are shown escaped (`%`
before two hex digits, `&`, `#`, `+`, and `=` in a name); `{{name}}` is
never touched. Typing in the URL makes its whole query params, the part
written by hand in `url` too; the disabled params keep their places. A pair
params cannot hold, a `{{name}}` alone that may stand for several, keeps
the query in `url`. So a request opened and saved without typing in its URL
keeps its file as it was, and one whose URL was typed in sends the same
request but for how reserved characters are encoded (`,` becomes `%2C`).
`+` read as a literal plus was the alternative: then `?q=a+b` pasted from a
browser would send `a%2Bb`, which a server reads as `a+b` and not `a b`.
Blocks: nothing (milestone 6 is built on this answer; the rules are in
`kerux_core::view::query`).

## Answered

### Q1

**Final name.** *Answered 2026-12-02:* **Kerux** (Greek κῆρυξ, "herald": it
carries the message and comes back with the answer). Checked 2026-12-02: the
crate `kerux` is free on crates.io; no Ubuntu package has the name; no
software product or HTTP tool uses it (the largest GitHub repo with that name
is an AI agent runtime with 70 stars); `kerux.dev` is free (`kerux.com` is
taken); no double meanings in Spanish, English or Portuguese. Crates are
`kerux-<crate>`; the CLI binary is `kerux` (the name is the command), the
desktop binary `kerux-gui`; environment variables start with `KERUX_`. The
GitHub user and org `kerux` are taken, so the repo is `zgarciaa/kerux`.

### Q2

**"100% Rust" is not literal.** *Answered 2026-12-01:* the claim is "native
Rust app, no webview, no Electron". QuickJS-NG, bundled SQLite and rustls'
crypto backend are C / assembly and that is accepted; Boa stays as the
pure-Rust script option.

### Q3

**Can Phase 1 start before Gate 1 closes?** *Answered 2026-12-01:* yes, once
Phase 0 milestones 5 (`HttpClient`) and 7 (format spec v1) are done. Only
Phase 2 waits for Gate 1.

### Q4

**Platforms for the measurements.** *Answered 2026-12-01:* Gate 1 is measured
on Windows and on WSLg (Wayland and X11), with the GPU path recorded in every
Linux result. macOS builds and runs the tests in CI only. Native Linux and
macOS are measured before v0.1 if hardware is available; otherwise the README
says which platforms the published numbers come from.

### Q5

**"1 collection open" — which collection?** The idle budget (≤ 60 MB) has no
size for the open collection. *Answered 2026-12-01:* a generated collection of
500 requests in 3 folder levels, plus `examples/basic` for reference.

### Q6

**What "cold start" means.** A true cold start (empty OS file cache) cannot be
reproduced in a loop without flushing caches. *Answered 2026-12-01:* "cold" =
a new process, OS file cache warm, no instance running; median of 20 launches;
measured from process creation to the first frame after which the URL input
takes keys.

### Q7

**How typing latency is measured.** "Key → frame < 16 ms" can be measured
inside the app (key event → present of the frame that shows it) or end to end
with a camera / OS input hooks. *Answered 2026-12-01:* in-app, p95 over 200
injected keystrokes with a 1 MB body; OS input latency is outside it.

### Q8

**How the overhead vs curl is measured.** "Same local request, 1,000
repetitions" does not say whether process startup counts or whether
connections are reused. One `curl` per request pays process startup 1,000
times; the CLI pays it once. *Answered 2026-12-01:* both sides reuse one
connection and pay startup once (one `curl` invocation with the URL 1,000
times, against a collection of 1,000 requests); overhead = mean per request
difference.

### Q9

**What "without freezing the UI" means.** *Answered 2026-12-01:* the longest
frame stays < 16 ms (the same threshold as the typing target) while a request
runs, a 10 MB response loads, and the viewer scrolls or folds.

### Q10

**Variable precedence with environments.** *Answered 2026-12-01:* CLI `--var`
> request > folder (innermost first) > environment > collection.

### Q11

**Secrets in CI.** *Answered 2026-12-01:* resolution chain keychain →
environment variable `KERUX_SECRET_<NAME>` (or a mapping in the environment
file) → error naming the reference.

### Q12

**Order of requests inside a folder.** With one file per request, the order
can come from file names (sorted) or from an explicit field. An explicit field
in every request file makes one reorder touch several files; sorted file names
force numbers into names. *Answered 2026-12-01:* each folder's metadata file
(`folder.<ext>`, and the collection's root file for the top level) holds an
`order` list of file names; reordering rewrites only that file, a one-line
diff. Files missing from the list (added by hand or by a merge) go after the
listed ones in file-name order, and names in the list with no file are dropped
on the next save.

### Q13

**Where asserts and auth inheritance live.** Phase 1 has declarative asserts
(status, header, JSONPath) and Phase 3 adds JS tests, but the proposal does
not say whether asserts are part of the request file, nor whether auth can be
inherited from a folder or the collection (Postman's "inherit"). *Answered
2026-12-01:* asserts are a section of the request file; auth has `inherit`
(default) and `none` besides the types.

### Q14

**Timing breakdown.** The viewer is to show "timings", but reqwest exposes no
DNS / connect / TLS phases. Getting them needs a custom hyper connector.
*Answered 2026-12-01:* v0.1 shows total and time to first byte; the breakdown
is a later milestone if users ask for it.

### Q15

**Importer crates and OpenAPI placement.** The decisions table names
`parse_postman_collection`, `curl-parser` and `openapiv3`; their maintenance
has not been checked, and `openapiv3` covers OpenAPI 3.0, not 3.1. Also, the
decisions table lists OpenAPI among the importers, while the phases put
"collections from OpenAPI" in Phase 5. *Answered 2026-12-01:* check each crate
at the start of its milestone and write own types when one is unmaintained;
OpenAPI stays in Phase 5.

### Q16

**Phase 1 has no gate in the proposal.** Phases 0 and 2 have gates; Phase 1
only lists work. *Answered 2026-12-01:* the exit criteria in the [Phase 1
README](phase-1/README.md#exit-criteria).

### Q17

**Gate 2 is not measurable as written.** "v0.1 is used by people outside the
project" has no number or time window. *Answered 2026-12-01:* at least 5
outside people use it for 2 weeks, and their feedback (issues or a short form)
is summarized in the gate's results before Phases 3 and 4 are ordered. This
also needs the repo public, see [Q19](#q19).

### Q18

**Release cadence vs phase length.** The risks table says "releases every 4 to
6 weeks", but Phase 2 lasts 8–10 weeks before v0.1. *Answered 2026-12-01:* the
cadence applies from v0.1 on; before v0.1 there are no releases.

### Q19

**When the repo goes public, and CI cost.** The project is open source, but
the owner's repos start private. On a private repo, macOS runner minutes count
10×. Code signing for Windows and macOS needs certificates. *Answered
2026-12-01:* private until Gate 1; public before v0.1 (Gate 2 needs it, and
public repos get free Actions minutes); v0.1 unsigned, with that stated in the
README.

### Q20

**Local state vs collection files.** The active environment, the cookie jar
and open tabs could be stored in the collection (and committed) or as local
app state. Cookie persistence between requests is not in the proposal.
*Answered 2026-12-01:* all local app state, never in the collection; a cookie
jar per collection, kept in memory for the session in v0.1.

### Q21

**Delete: trash or permanent?** *Answered 2026-12-01:* the OS trash (`trash`
crate) in the GUI; permanent in `core` commands used by tests and the CLI.
*Amended 2026-12-15:* the `trash` crate is unmaintained since 5.4.2, so
`kerux-storage` has its own `OsTrash` behind the GUI's `os-trash` feature
(Phase 2 [milestone 5](phase-2/m05-tree-edit.md)): the Recycle Bin, the
macOS Trash, and the freedesktop.org trash, with no new package.

### Q22

**Size caps.** Neither the viewer nor the history has a size limit in the
proposal. *Answered 2026-12-01:* the viewer keeps up to 100 MB of body (more
is truncated and saved to a temp file on request); the history keeps bodies up
to 1 MB per entry.

### Q23

**`pm.expect` in Phase 3.** Postman's `pm.expect` is Chai. Bundling Chai adds
memory and startup to every script run; writing a subset is work and
incompatibility. *Answered 2026-12-01:* our own small JS prelude with the Chai
BDD chains Postman collections use most (`to.equal`, `eql`, `include`,
`have.property`, `be.a` / `an`, `above` / `below`, `ok`, `true` / `false`,
`null` / `undefined`, `lengthOf`, `not`, plus `pm.response.to.have.status` /
`header` / `jsonBody`), precompiled to QuickJS bytecode once at build time.
The compatibility table lists what is covered. Bundling Chai is the fallback
only if Phase 3 m2 measures it within budget and users ask for the missing
chains.

### Q24

**Plugin mechanism.** Phase 5 says "plugin system" without a mechanism.
*Answered 2026-12-01:* external processes speaking JSON-RPC over stdio (the
LSP model): a plugin is any executable with a manifest declaring what it
provides (importer, exporter, auth type, theme). It costs nothing in the
binary or at idle (a plugin starts on first use and stops when idle), is
isolated by the OS process boundary, and can be written in any language. WASM
components (wasmtime) were the alternative; they were set aside because the
runtime would add several MB to the binary and to RSS against the < 40 MB / ≤
60 MB budget. Plugins run only after the user enables them; nothing is fetched
from the network.

### Q25

**cURL dialects.** "Copy as cURL" in browsers on Windows produces `cmd` (`^`
escapes) and PowerShell variants, besides bash. *Answered 2026-12-01:* import
bash and `cmd` in Phase 1; PowerShell export only if asked.

### Q26

**Estimates vs milestone count.** *Answered 2026-12-01:* each Phase 0
milestone records its real duration in *Results*; Phases 1 and 2 are
re-estimated at Gate 1 (Phase 0 milestone 8).

### Q27

**Automatic screenshots.** Brizna reviews its looks with `cargo xtask
screenshot`; GPUI may not offer offscreen capture at the pinned rev. *Answered
2026-12-01:* `cargo xtask screenshot` drives the real window with `bench:` ops
into each state of the checklist (theme, scale, screen) and captures the
window through the OS: `PrintWindow` / Windows.Graphics.Capture on Windows,
`grim` on WSLg Wayland and `xwd` on X11. Output goes to `target/screenshots/`
for review; macOS stays a manual checklist until a Mac is available.

### Q29

**A header set by hand next to an auth.** Spec v1 does not say what is sent
when a request sets an `Authorization` header (or a header named like its
API key) and also has, or inherits, an auth. *Answered 2026-12-05 (Phase 1
milestone 9):* the header written by hand is sent and the auth adds none,
whatever the case of the name, as a `Content-Type` header overrides a
body's default. An API key in the query is always appended: repeated query
params are valid.

### Q30

**Does `kerux run` write to the history?** Phase 1 milestone 12 says every
request sent is recorded, but a CLI run of a large collection would push
the user's own requests out of a 1,000-entry history, and a CI runner has no
use for one. *Answered 2026-12-07 (Phase 1 milestone 14):* no; only the GUI
records.

### Q31

**Variables in asserts.** Spec v1 replaced `{{name}}` "in any string value"
but its list left asserts out. *Answered 2026-12-07 (Phase 1 milestone 13):*
they are replaced in every string of an assert: the header name, the
JSONPath and the expected values. They are resolved with the rest of the
request, so a name no scope defines is an error before anything is sent.

### Q32

**Credentials in an imported request.** A `curl` command or a Postman
collection carries tokens, passwords and cookies as text, and secrets never
touch collection files. *Answered 2026-12-07 (Phase 1
milestone 16):* the importer returns them in the request, in memory, so
that a pasted command can be sent at once. Whatever saves an imported
request first moves each auth credential to a secret variable (the value to
the keychain, `{{name}}` in the file). A `Cookie` header, or another header
that may hold a key, cannot be told apart for certain: the user is asked.
Phase 1 milestone 18 (the first importer that writes files) and Phase 2
milestone 13 follow it.

### Q33

**Where scripts are kept before Phase 3.** Phase 1 milestone 18 keeps the
scripts of a Postman collection "in the form spec v1 sets aside for Phase
3", but spec v1 set none aside. *Answered 2026-12-07 (Phase 1 milestone
18):* a `[scripts]` table with `pre_request` and `tests`, in the collection,
folder and request files. It is added to spec v1, with no new `version`,
because nothing has been released. Kerux keeps the scripts and does not run
them until Phase 3; `kerux run` warns about them. TOML comments and separate
`.js` files were the alternatives: the first would have to be parsed back,
and the second would be left behind when a request is renamed or moved.

### Q34

**What an unsaved tab keeps across a restart.** Phase 2 milestone 3 restores
the open tabs, and an unsaved request can have a credential typed in it.
*Answered 2026-12-08 (Phase 2 milestone 3):* the method and the URL as typed,
without the text that may be a secret. The `user:password@` of a URL is
dropped, and a param of the query or the fragment whose name may be a
secret's (`api_key`, `token`; the names the Postman import asks about, Q32)
keeps its name and loses its value. What is only variables stays:
`{{name}}` is a reference. The name is a guess: `?key=color` comes back
empty, and a key in `?x=…` is kept. The tabs go in `state.toml` in the config
folder, which on Unix only its owner can read. Dropping the whole query would
lose filters and pages, and keeping no unsaved tab would lose work. When
milestones 6 to 8 add the rest of an unsaved request, headers and form fields
follow the same rule and an auth keeps only its `{{name}}` references, never
a literal credential. A free-text body (JSON, XML) has no names to go by: the
milestone that adds it settles it here first.

### Q36

**Where a credential typed in the app goes.** Phase 2 milestone 8 saves a
token, password or key typed as text as a secret reference, with the value
in the keychain. It does not say which file declares the secret, or under
what name. *Answered 2026-12-21 (Phase 2 milestone 8):* it becomes a
secret of the **collection**, shared by every environment, named after its
field (`token`, `password`, or the API key's header or param:
`x_api_key`). A name that something in the collection defines or uses, or
that the keychain already has with another value, gets `_2`, `_3`, …: no
secret is ever replaced by typing in an auth. To change the value of a
declared secret, the credential that uses it has "Set value…". An auth that
was not touched is saved as its file has it, a literal written there by hand
included (the warning of the spec stays). The active environment was the
alternative: a token often differs between environments, but there is no
active environment until milestone 9, and a request would then not resolve
in the others. Milestone 9 can offer the choice.

### Q37

**What happens to an environment's file and secrets when it is renamed,
duplicated or deleted.** The keychain entry of a secret has the file stem of
its environment (`<id>/ci/api_token`), and `kerux run --env` takes the stem.
The spec does not say if a rename moves the file. *Answered
2026-12-22 (Phase 2 [milestone 9](phase-2/m09-environments.md)):*

- **Rename** changes `name` and keeps the file. Moving it would break
  `--env ci` in a pipeline, and everybody else's copy of the secrets, which
  are in keychains that Kerux cannot reach.
- **Duplicate** copies the declarations and not the values. An environment
  made from another points to another server, and a token copied in silence
  would be sent there; without a value, sending says which one is missing.
- **Delete** moves the file to the OS trash (Q21) and leaves the values in
  the keychain, so that a restore, or another branch that still has the
  file, finds them. The dialog says so. The same goes for a secret removed
  from a table.
- Renaming a **secret** in a table takes its value to the new name; the old
  entry stays, for the branches that use it.
