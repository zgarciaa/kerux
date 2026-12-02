# Phase 0, milestone 3 — GPUI window

[Phase 0](README.md) · Done 2026-12-02 · Labels: `area:gui`

## Goal

A GPUI window built with gpui-component: a method selector, a URL input, a
Send button and an empty response pane. Done when:

- `cargo run -p kerux-gui` opens the window on Windows and on WSLg,
  both with Wayland and with X11 (`WAYLAND_DISPLAY` unset).
- A GPUI test (`TestAppContext`) types a URL, clicks Send and asserts that
  the `Send` action fired with that method and URL.
- `gpui` and `gpui-component` are pinned to exact git revs in `Cargo.toml`;
  `Cargo.lock` is committed.
- `docs/gpui-notes.md` exists with what was learned (setup, the rev, the
  actions and focus model, anything that took more than an hour).

## Design

- One `Root` view from gpui-component and its default theme (themes come in
  Phase 2).
- Actions declared with GPUI's `actions!`, so the later keymap and command
  palette reuse them.
- On WSLg, record which GPU path GPUI takes (Vulkan through Mesa's `dzn`, or
  a software rasterizer): it changes every Linux number of
  [milestone 4](m04-measurement.md) ([Q4](../open-questions.md#q4)).

## Results

Done on 2026-12-02, in one session.

**First CI run with GPUI** ([46934123703](https://github.com/zgarciaa/kerux/actions/runs/46934123703),
push of `1185617`, cold cache): `check (windows-latest)` 15 min 24 s,
`check (ubuntu-latest)` 8 min 29 s, `deny` 48 s, all green. The Ubuntu job's
system packages (from m02, untested until now) are enough to build GPUI.
`CI macOS` did not run (manual only, below).

**Checked**, on Windows 11 (Rust 1.100.0) and WSL Ubuntu (Rust 1.100.1):

- `cargo run -p kerux-gui` opens the window on Windows, on WSLg with Wayland
  and on WSLg with X11 (`WAYLAND_DISPLAY` unset); screenshots of the three
  were reviewed. GET is preselected and the URL input has focus.
- `cargo test -p kerux-gui`: two GPUI tests pass on both. One types a URL,
  sets the method to POST, clicks Send (found by its debug selector) and
  asserts one `SendRequested { method: "POST", url }`. The other sends with
  Enter in the URL input and with the send key (`ctrl-enter`, `cmd-enter` on
  macOS) and asserts exactly one event each.
- `cargo fmt --all --check`, `cargo clippy --workspace --all-targets
  --locked -- -D warnings`, `cargo xtask arch-check` and `cargo deny check`
  pass on Windows.
- **GPU path on WSLg: lavapipe**, Mesa's software Vulkan, on both Wayland
  and X11; there is no `dzn` driver installed and the GL path fails. Details
  and how it was read in [GPUI notes](../gpui-notes.md#platforms). Every
  WSLg number of milestone 4 is a software-rendering number.

**What was built.** `kerux-gui` is now a library plus the binary.
`RequestView` holds a gpui-component `Select` with the seven methods, an
`Input` for the URL, a primary `Button` and an empty response pane, inside
the `Root` that `gpui_kit::open_window` adds. `actions!(kerux, [Send])`
declares the action; the view handles it and emits `SendRequested { method,
url }` (URL trimmed), which milestone 5 hands to the engine. Enter in the URL
input and `ctrl-enter` / `cmd-enter` (bound in the `RequestView` key context)
also send.

**Decisions and deviations from the design:**

- **Pinned to an exact crates.io version, not git revs** (owner,
  2026-12-02). Upstream changed since the roadmap: gpui-component is
  published weekly from the GPUI Kit repo and takes GPUI from `gpui-pre`,
  crates.io snapshots of Zed's GPUI published by gpui-component's maintainer;
  Zed's own `gpui` crate stopped at 0.2.2 and Zed's git would clash with
  gpui-component. The workspace depends on `gpui-kit = "=0.12.0"` alone,
  which pins `gpui-pre =0.3.15` (snapshot of `zed@a36d485`); `Cargo.lock` is
  committed. The hard rule in `CLAUDE.md` and the roadmap were reworded to
  "exact version"; `allow-git` stays empty. The reasoning is in the
  [GPUI notes](../gpui-notes.md#why-cratesio-and-not-git-revs).
- `rust-version` 1.85 → 1.92: GPUI's tree needs it (`oo7` 0.6 needs 1.92).
  The lock had been resolved for 1.85, which picked a `time` and a
  `zbus_xml` with open advisories (RUSTSEC-2026-0009, -0194, -0195) and a
  yanked `pin-project-lite`; those three were updated by name.
- `deny.toml` allows `0BSD` and `CC0-1.0` (permissive) and MPL-2.0 only for
  `cbindgen`, `dwrote` and `option-ext`, by name, so another MPL crate fails
  the check.
- The methods are a `const` list in `kerux-gui`, not a type in `core`: the
  window is throwaway, and the request model comes to `core` with the
  `HttpClient` trait in milestone 5. `kerux-gui` still has no path
  dependency on another crate.
- The Send button dispatches the action on the view's own focus handle
  (deferred), not on the focused element, so it works when nothing has focus;
  see the [GPUI notes](../gpui-notes.md#actions-and-focus).
- On WSLg Wayland the window has no title bar (no server-side decorations,
  and GPUI draws none). Left for Phase 2, which rebuilds the window.

**Open:**

- **CI cost.** A cold push to `main` now bills about 42 minutes (Windows
  16 at 2×, Ubuntu 9, `deny` 1; jobs round up to the minute), against 2,000
  free minutes a month, so some 45 cold pushes. Runs with a warm
  `rust-cache` (same `Cargo.lock`) should be much shorter; not measured yet.
  A macOS run at a similar 10–15 minutes would bill 100–150, which is why it
  is manual.
- macOS: untested. `CI macOS` now runs by hand only (owner, 2026-12-02):
  started once to close milestone 2's macOS criterion and check this
  milestone, and again before Gate 1; on every push and PR once the repo is
  public (Q19).

**Duration:** one session (2026-12-02), most of it in first builds (about
13 minutes on Windows, 28 in WSL for the build and the tests).
