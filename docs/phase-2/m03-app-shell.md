# Phase 2, milestone 3 — App shell and themes

[Phase 2](README.md) · Proposed · Labels: `area:gui`

## Goal

The window layout and the themes. Done when:

- Layout: sidebar (tree, history), request tabs, request editor and response
  pane in a resizable split; GPUI tests open and close tabs and check that
  the split ratio and the open tabs are restored after a restart.
- Light and dark themes as tokens; "system" follows the OS setting; a
  test checks every text / background pair of both themes against WCAG AA
  (4.5:1 for text, 3:1 for UI elements), as brizna's theme crate does.
- `cargo xtask screenshot` captures the shell in both themes at 100 % and
  150 % ([Q27](../open-questions.md#q27)): the xtask drives the window into
  each state with `bench:` ops and captures it through the OS
  (Windows Graphics Capture, `grim` on Wayland, `xwd` on X11).
- App settings in a TOML file in the platform config folder (theme, font
  size, last collection), loaded at start, saved on change.

## Design

- Tokens map onto gpui-component's theme; anything the component library
  does not expose is a token of ours.
- Window and UI state (tabs, split, last collection) are app state in the
  config folder, never in the collection.

## Results

_Pending._
