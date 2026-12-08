# Phase 1, milestone 19 — Exit round

[Phase 1](README.md) · Done 2026-12-07

## Goal

Every item of [*Exit criteria*](README.md#exit-criteria) with its
command. Results go to *Results*; Phase 1 is marked done in the roadmap's
[*Status*](../ROADMAP.md#status); `CLAUDE.md` lists the CLI commands.

## Results

Done 2026-12-07, in one session. Every criterion passes: **Phase 1 is
done**, six days after its design (estimate: 2–3 weeks).

| Criterion | Result |
|---|---|
| `kerux run examples/basic --env ci --reporter junit --output report.xml` on the three runners, report uploaded | 9 requests pass on each; artifacts `junit-<os>` |
| `perf-bench --scenario cli-overhead` < 5 ms per request | 0.10 ms on Windows, 0.13 ms on WSL |
| Every file in `examples/` loads, round-trips byte for byte and runs | `every_file_saves_back_byte_for_byte` (storage), `examples_basic_passes` (cli) |
| Tests, clippy, fmt and `arch-check` on the three runners; `deny` | green |
| Spec v1 is fully implemented | yes, after the fix below |

Runs: 47987186112 (Windows, Ubuntu, `deny`) and 47988562723 (macOS, started
by hand on the branch, one test fix later). `deny` runs once, on Ubuntu, for
every target.

**Fixed in this round.**

- **Credentials in plain text**: the spec says Kerux warns about a token,
  password or key written as a literal in an `[auth]`, and nothing did. Now
  opening and saving a collection do, and `kerux run` prints it. An empty
  value, or one with a variable in it, gives no warning.
- **The macOS CI had failed since milestone 16**: Apple's curl joins several
  `-b` with `;` and not `; `, which the test that compares with curl did not
  accept. Kerux sends `; `, as RFC 6265 says.
- **The criterion's command needed `--env ci`**, as
  [milestone 14](m14-cli-run.md) found.

Two things the spec asks of the GUI are Phase 2's: the warning about a JSON
body that is not valid, and writing credentials only as secrets
([milestone 8](../phase-2/m08-auth-tab.md)).

**Added.** `check.yml` starts bench-server and runs the collection as a
user's pipeline would. `perf-bench --scenario cli-memory` records the CLI's
peak RSS.

**Measured** (release; overhead with `--runs 10`):

| | Windows | WSL Ubuntu |
|---|---|---|
| curl, per request | 255 µs | 284 µs |
| `kerux run`, per request | 358 µs | 417 µs |
| Peak RSS of `kerux run examples/basic` | 8.8 MiB | 8.7 MiB |
| CLI binary | 7.1 MiB | not measured |
| Loading 1,000 requests | 124 ms | not measured |

`kerux-gui.exe` is 25.2 MiB (budget < 40). The GUI's memory and startup were
not measured again: it does not use what changed.
