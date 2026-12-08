# Phase 2, milestone 3 — App shell and themes

[Phase 2](README.md) · Done 2026-12-08 · Labels: `area:gui`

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

Done 2026-12-08. WSLg was run later the same day: see below.

- The window has a title bar, a sidebar (Collection and History, both empty
  until milestones [4](m04-tree.md) and [12](m12-history.md)) and the open
  requests as tabs, each with its editor over its response.
- Closing the last tab leaves a blank one, so there is always a URL that
  takes keys.
- The menu in the title bar sets the theme (system, light, dark) and the
  text size.
- A GPUI test opens tabs, drags both dividers, starts again from the same
  folder and finds them as they were.
- The contrast test reads the theme gpui-component resolved, so it covers
  the colors the library derives as well as ours.
- A test covers which theme each OS setting gives. The switch while the app
  runs has no test: GPUI's test window does not let one simulate it.
- `cargo xtask screenshot` wrote 12 captures on Windows (three screens, two
  themes, two scales), reviewed.

**Measured on Windows 11** (release build, MiB, other apps running):

| Scenario | Budget | Milestone 2 | Now |
|---|---|---|---|
| Idle private, 30 s, no collection | ≤ 60 | 16.5 | 16.7 |
| RSS, 10 MB JSON shown | ≤ 150 | 96.2 | 95.2 |
| Longest frame, Send to formatted | < 16 ms | 4.5 ms | 3.8 ms |
| Longest frame, scrolling to the end | < 16 ms | 2.6 ms | 1.6 ms |
| GUI binary | < 40 | 25.2 | 26.6 |

**Startup is still over budget, and about 15 ms slower.** The two binaries
ran in turns, 20 launches a round (median, ms):

| | 1 | 2 | 3 | 4 | 5 | 6 | 7 |
|---|---|---|---|---|---|---|---|
| Milestone 2 | 371 | 338 | 380 | 326 | 374 | 362.5 | 370 |
| Now | 390.5 | 378.5 | 387.5 | 327.5 | 367.5 | 383 | 393 |

The machine was busier than for milestone 2's 313.5 ms, so only the
difference counts. Timestamps in a release build (median of 25 launches) say
where the time goes:

| Step | ms |
|---|---|
| Process creation to `main` | 22 |
| GPUI starts its platform (the GPU device is in it) | 206 |
| gpui-component's `init` | 3.5 |
| GPUI opens the window | 116 |
| Reading the two files, the shell and the theme | 0.7 |
| First frame: layout and paint | 8 |

Kerux's own code is under 10 ms of it. Getting below 300 ms means working on
how GPUI starts, not on the app.

**Measured on WSLg** (release build, MiB, software Vulkan; milestone 2 →
now):

| Scenario | Budget | Wayland | X11 |
|---|---|---|---|
| Idle private, 30 s, no collection | ≤ 60 | 153.6 → **154.3 (over)** | 159.3 → **160.0 (over)** |
| Idle RSS | — | 167.3 → 168.9 | 163.4 → 165.3 |
| First frame, median of 20, no collection | < 300 ms | 152.5 → 163.5 ms | 155.5 → 137 ms |
| First frame, max of 20 | — | 194 → 184 ms | 171 → 146 ms |
| RSS, 10 MB JSON shown | ≤ 150 | 193.8 → **194.6 (over)** | 190.4 → **191.5 (over)** |
| Longest frame, Send to formatted | < 16 ms | 3.2 → 3.0 ms | 3.1 → 2.9 ms |
| Longest frame, scrolling to the end | < 16 ms | 1.5 → 2.3 ms | 1.5 → 1.8 ms |
| Cancel shown | ≤ 50 ms | 20.4 ms | 15.0 ms |
| GUI binary | < 40 | 35.1 → 36.2 | 35.1 → 36.2 |

The memory over budget is the software renderer's, as in
[milestone 2](m02-measurement.md).

- **Wayland**: our title bar shows its minimize, maximize and close buttons;
  they were not clicked. A capture from Windows has a black margin where the
  window's shadow goes; whether it is black on screen was not checked.
- **X11**: there are two title bars, the system's and ours. GPUI finds no
  compositor on WSLg's X server and falls back to server-side decorations;
  ours then draws no window buttons. An X11 desktop with a compositor was not
  tried.
- **Captures**: `cargo xtask screenshot` wrote its 12 on X11 with `xwd`; three
  were reviewed. `grim` does not work on WSLg: its compositor has no
  `wlr-screencopy`.
- **Building there**: the build peaked at about 6 GB of memory. An earlier
  one, with less free, had to be stopped.

**Changes from the design.**

- **Two files.** `settings.toml` (theme, font size) is the user's: a save
  changes one value and keeps comments and unknown keys, and a file with an
  error is reported in the window and never overwritten. `state.toml` (tabs,
  dividers, last collection) is Kerux's. The last collection is state, not a
  setting; milestone 4 writes it.
- **Unsaved tabs** keep their method and URL, without the password a URL can
  carry and without the value of a param named like a secret (`api_key`):
  [Q34](../open-questions.md#q34).
- **Dividers of our own.** gpui-component's panels keep pixels and need a
  second frame to settle; the state keeps the editor's share of the tab.
- **The title bar is ours** on every platform: the system's follows the OS
  theme, not the app's, and some Wayland compositors draw none.
- **No tokens of our own yet**: gpui-component's theme has a place for every
  color the shell uses.
