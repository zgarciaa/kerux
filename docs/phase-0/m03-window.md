# Phase 0, milestone 3 — GPUI window

[Phase 0](README.md) · Proposed · Labels: `area:gui`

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

_Pending._
