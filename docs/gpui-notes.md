# GPUI notes

What was learned using GPUI and gpui-component in Kerux: setup, the pinned
versions, the models that are not obvious from the API, and anything that took
more than an hour. Each version bump is its own commit and adds a section
under *Bumps*.

## Pinned versions

| Crate | Version | Source |
|---|---|---|
| `gpui-kit` | `=0.12.0` (2026-11-30) | crates.io |
| `gpui-component`, `gpui-base`, `gpui-kit-assets` | `0.12.0` | crates.io, through `gpui-kit` |
| `gpui-pre` (GPUI) | `=0.3.15` (2026-11-30) | crates.io, through `gpui-kit`; snapshot of `zed@a36d485` |

Pinned since Phase 0 milestone 3 (2026-12-02). `Cargo.toml` names only
`gpui-kit`, with an exact `=` version; `gpui-kit` pins its `gpui-pre`
snapshot with `=`, and `Cargo.lock` (committed) fixes everything else.

### Why crates.io and not git revs

The roadmap planned GPUI and gpui-component from git at exact revs. By
December 2026 upstream no longer works that way:

- gpui-component lives in the **GPUI Kit** repo (`longbridge/gpui-kit`,
  formerly `longbridge/gpui-component`) and is published weekly to crates.io.
- It does not take GPUI from Zed's git. It depends on `gpui-pre`, weekly
  crates.io snapshots of Zed's GPUI crates (`gpui-pre`, `gpui-pre-platform`,
  `gpui-pre-windows`, …) published by gpui-component's maintainer, each
  pinned with `=` by the matching gpui-kit release.
- Zed's own `gpui` crate on crates.io stopped at 0.2.2 (October 2025). A
  `gpui` from Zed's git would be a second, incompatible GPUI next to the one
  gpui-component uses.

So the pin is an exact crates.io version (owner's decision, 2026-12-02):
`gpui-kit = "=0.12.0"`. It keeps what the git rev was for: a reproducible
build, and a bump that is a deliberate commit. `deny.toml`'s `allow-git`
stays empty. Note that `gpui-pre` is republished by one person, not by Zed;
its description names the Zed commit it was cut from.

`gpui-kit` also offers **GPUI Fast** (`longbridge/gpui-fast`), Longbridge's
own GPUI fork, behind a feature. Kerux uses the default backend, upstream
GPUI through `gpui-pre`; GPUI Fast is not in the build.

### Features

`gpui-kit` with `default-features = false` and `gpui-pre`, `component`,
`assets`, `x11`: the defaults minus `web-threads`, which only matters for
wasm32. Wayland is always on in GPUI's Linux platform; `x11` adds the X11
backend. `kerux-gui`'s dev-dependency adds `test-support`. `tree-sitter`
(Phase 2 milestone 7) gives the code editor its highlighting, with the JSON
grammar; XML comes from `tree-sitter-xml`, registered by `kerux-gui`.

## Setup

- `kerux-gui` depends on `gpui-kit` only. Everything is under one path:
  GPUI is `gpui_kit::*` (re-exported), components are
  `gpui_kit::component::*`, icons are `gpui_kit::assets::Assets`.
- Start-up: `gpui_kit::application().with_assets(Assets).run(|cx| ...)`,
  then `gpui_kit::init(cx)` before anything else (Kerux wraps it in
  `kerux_gui::init`, which also binds keys), then
  `gpui_kit::open_window(options, cx, |window, cx| view)`. `open_window`
  wraps the view in a `Root` itself, so the builder returns the content view,
  not a `Root`. Without `with_assets` the icons render blank.
- GPUI does not quit when the last window closes on Windows and Linux;
  `cx.on_window_closed` quits when `cx.windows()` is empty.
- Release builds on Windows set `windows_subsystem = "windows"` so no console
  opens behind the window.
- MSRV: GPUI's tree needs Rust 1.92 (`oo7` 0.6; `notify` 9 needs 1.91), so
  the workspace `rust-version` went from 1.85 to 1.92.
- The dependency tree: about 850 packages in `Cargo.lock` across all targets,
  about 364 normal dependencies on Windows and 505 on Linux. No OpenSSL:
  GPUI's HTTP client is not in the build.
- `cargo deny` needed `0BSD` (`enum-iterator`), `CC0-1.0` (`notify`,
  `tiny-keccak`) and MPL-2.0 for three crates by name (`cbindgen`, `dwrote`,
  `option-ext`). With MSRV 1.85 the resolver had picked old `time` and
  `zbus_xml` with open advisories; after raising `rust-version` they were
  updated (`cargo update -p time -p zbus_xml -p pin-project-lite`).

## Actions and focus

- Actions come from `actions!(kerux, [Send])`: unit structs, so the keymap
  and the command palette can name them. The view handles one with
  `.on_action(cx.listener(Self::on_send))` on an element that has a
  `key_context` and `track_focus`.
- An action dispatched with `window.dispatch_action` starts at the focused
  element and bubbles up. With nothing focused it starts at the window root
  and never reaches the view's handler. A button that sends must not rely on
  focus: Kerux calls `focus_handle.dispatch_action(&Send, window, cx)` on the
  view's own focus handle, which dispatches on that element's node.
- That call runs the handler synchronously. From inside an update of the same
  view (an `InputEvent` subscription, a `cx.listener`) it would update the
  view twice; it is wrapped in `window.defer`.
- `KeyBinding::new` parses keystrokes with explicit modifiers only; the
  `secondary-` alias (cmd on macOS, ctrl elsewhere) is resolved only by
  `KeyBinding::load`. Kerux picks `cmd-enter` or `ctrl-enter` with
  `cfg!(target_os = "macos")`.
- gpui-component's `InputState` emits `InputEvent::PressEnter { secondary,
  shift }`. Ctrl-Enter inside the URL input emits `PressEnter { secondary:
  true }` *and* matches the `Send` key binding, so the subscription only
  sends on a plain Enter; otherwise Send fires twice.
- `InputState::focus(window, cx)` focuses an input; the URL input gets focus
  when the view opens.

## Tests

- `#[gpui_kit::test]` with a `TestAppContext`; `cx.add_window_view` returns a
  `VisualTestContext` for a window whose root is
  `gpui_kit::component::Root::new(view, window, cx)`.
- `cx.simulate_input("...")` types into the focused element;
  `cx.simulate_keystrokes("enter")` presses keys.
- To click an element: mark it with `.debug_selector(|| "send-button".into())`
  and read its bounds with `cx.debug_bounds("send-button")` after a draw,
  then `cx.simulate_click(bounds.center(), Modifiers::default())`.
  Debug selectors are only recorded with `debug_assertions`, so these tests
  do not work in release.
- Events from the view (`cx.emit(SendRequested { .. })`) are observed with
  `cx.subscribe(&view, ...)` collecting into an `Rc<RefCell<Vec<_>>>`;
  `cx.run_until_parked()` flushes deferred work.
- `SelectState::set_selected_index(Some(IndexPath::default().row(n)), ..)`
  sets the method selector from a test.
- The test platform needs no display: the GPUI tests run headless on every
  CI runner.

## Building

- The first debug build of the GUI on Windows took about 13 minutes (8
  threads, 16 GB). Linking the test binaries in parallel ran the machine out
  of memory (`rustc-LLVM ERROR: out of memory`, and a confusing
  `found staticlib rust_i18n_macro` error from the half-written output);
  `-j 4` builds fine.
- WSL: build with `CARGO_TARGET_DIR` in the Linux home
  (`~/.cache/kerux-target`) so Windows and Linux builds do not share
  `target/`. System packages: those of CI's Ubuntu job (from Zed's
  `script/linux`). From the repo on `/mnt/c`, with 7 GB and `-j 4`: about
  15 minutes for the first debug build, 13 more for the test build.

## Platforms

Debug builds, 2026-12-02. Memory figures are not measurements (debug build,
read once a few seconds after start); the budget is measured on release
builds in milestone 4.

- **Windows 11**: the window opens with the default light theme and the
  system title bar (`TitlebarOptions` with a title). About 100 MB working
  set.
- **WSLg, Wayland** (`WAYLAND_DISPLAY=wayland-0`): the window opens and
  renders, but has **no title bar**: WSLg's compositor offers no server-side
  decorations and GPUI draws none of its own, so the window cannot be moved
  or closed with the mouse. Phase 2 needs client-side decorations
  (gpui-component has a `TitleBar`). About 240 MB RSS.
- **WSLg, X11** (`WAYLAND_DISPLAY` unset): opens with the X server's title
  bar. About 225 MB RSS.
- **GPU path on WSLg: software.** GPUI renders through wgpu (Vulkan and GL
  backends on Linux; it logs the adapter it picks with `log::info!`, which
  Kerux does not print yet: there is no logger). Read from
  `/proc/<pid>/maps` instead: the process maps `libvulkan_lvp.so`
  (**lavapipe**, Mesa's CPU Vulkan driver) and no `dzn` or `d3d12` driver.
  Ubuntu's `mesa-vulkan-drivers` here ships no `dzn` ICD
  (`/usr/share/vulkan/icd.d` has asahi, gfxstream, intel, intel_hasvk, lvp,
  nouveau, radeon, virtio), and the GL path fails (`MESA: error: ZINK:
  failed to choose pdev`; on X11 `DRI3 error: Could not get DRI3 device`).
  Every WSLg number in milestone 4 is therefore with software rendering,
  which also explains the higher RSS (Q4).

## Frame timing

Learned in milestone 4, for the bench mode (`crates/gui/src/bench.rs`).

- A frame is `Window::draw` (render the roots, layout, prepaint, paint,
  then focus bookkeeping) followed by `Window::present`, both inside one
  `handle.update(..)` in the platform's request-frame callback. GPUI times
  it only with `ZED_MEASUREMENTS=1` (an `eprintln!` per frame) or behind the
  `profiler` feature (`frame_duration_snapshot()`); neither fits a release
  measurement.
- No public hook runs at the start or end of every frame.
  `Window::on_next_frame` runs before the next draw, but registering one
  every frame keeps the window drawing forever (it counts as frame demand).
- What works: a view's `render` runs at the start of every draw (nothing in
  Kerux uses `.cached()`, so `Root` renders its child every frame), and a
  `deferred(canvas(..)).priority(usize::MAX)` paints after everything else,
  overlays included. A zero-size, absolutely positioned canvas does not
  change the layout.
- Effects queued during paint (`cx.defer`) run when that `update` ends,
  that is after the present: the hook used for `first_frame_ms`.
- With nothing happening, the window still draws about twice a second: the
  URL input's cursor blinks (26 frames in 30 s on Windows, 63 on WSLg).

## Async bridge

Learned in milestone 5 (`crates/gui/src/request_view.rs`,
`crates/http/src/lib.rs`).

- Zed's `gpui_tokio` is not among the published `gpui-pre` crates, so it is
  not available at this pin. No bridge crate is needed either: a tokio
  `JoinHandle` is an ordinary future whose waker is whatever polls it, so a
  GPUI foreground task can await it directly while the task runs on the
  engine thread's runtime. `kerux-core`'s `RequestHandle` wraps it (with
  `std` types only) and the view awaits it in `cx.spawn`.
- `Context::spawn(async move |this: WeakEntity<T>, cx: &mut AsyncApp| ..)`
  takes an async closure; `this.update(cx, |this, cx| ..)` fails once the
  view is gone, which is ignored.
- The view keeps the `Task` it spawned. Dropping a GPUI `Task` cancels its
  future, but the future is only dropped when the executor next runs it, so
  Cancel also calls the request's `Canceller` to abort the tokio task at
  once, and sets the state itself instead of waiting for the result.
- Clearing the stored `Task` from inside that task's own `update` (when the
  response arrives) is fine: the future completes in the same poll.
- `InputState::set_value(text, window, cx)` (from `gpui-base`) sets the URL
  input from code; the bench's `send <url>` op uses it.

## Response viewer

Learned in milestone 6 (`crates/gui/src/response_viewer.rs`,
`crates/gui/src/request_view.rs`).

- `uniform_list(id, count, cx.processor(|this, range, window, cx| ..))`
  asks for the elements of the visible `range` only and measures one item
  to size them all, so every line must have the same height (the viewer
  sets `h(mono_font_size * 1.5)`). `.track_scroll(&UniformListScrollHandle)`
  gives programmatic scrolling. With 960k items the list costs nothing
  beyond the ~30 visible lines.
- `UniformListScrollHandle::scroll_to_item(ix, ScrollStrategy)` is deferred
  to the list's next layout; called from the view's `render` it applies in
  the same frame. `window.request_animation_frame()` from `render` asks for
  one more frame (the bench's stepped scroll uses both).
- `StyledText::new(text).with_highlights(iter of (Range, HighlightStyle))`
  colors byte ranges of one line; the ranges must fall on character
  boundaries (debug-asserted). The monospace font is
  `theme.mono_font_family` / `theme.mono_font_size`, set on a parent div and
  inherited by the list.
- `cx.background_spawn(future)` (the `AppContext` trait, also on
  `AsyncApp`) runs a `Send` future on GPUI's background executor; awaiting
  it from a `cx.spawn` task brings the result back to the main thread. The
  viewer moves its `Formatter` into each background step and back out, so
  no lock is needed. In GPUI tests `run_until_parked` runs background tasks
  too.
- `gpui_kit::component::button::Button` has `.ghost()` for a quiet button;
  `cx.listener(|this, _, window, cx| ..)` works as its `on_click`.
- A window capture for reviews (Q27) works on Windows with `PrintWindow`
  and `PW_RENDERFULLCONTENT` (2): it captures the Direct3D content of the
  Kerux window even when it is behind other windows. Copying the screen
  region instead captures whatever covers the window, and
  `SetForegroundWindow` from another process is refused by Windows' focus
  rules.

## Shell and themes

Learned in Phase 2 milestone 3 (`crates/gui/src/theme.rs`, `shell.rs`,
`split.rs`).

- `ThemeConfig` is a gpui-component theme. Setting `Theme::light_theme` and
  `dark_theme` to ours makes `Theme::change(mode)` load them, and every
  color not given is derived from the others. Its base colors (`red`,
  `green`, …) are private and only come from a JSON file: they are set on
  the theme with `Theme::update`, after `change`.
- `Theme::font_size` is the window's rem size, so it scales the components
  and every length in rems. It does not set the text size of our own `div`s:
  the shell does.
- `window.observe_window_appearance` follows the OS's light / dark switch. A
  test cannot simulate it: `TestAppContext::test_window` is private.
- `TitleBar` draws the title bar on Windows and Linux. It needs
  `TitleBar::window_options()`, and `WindowDecorations::Client` on Linux.
- `ResizablePanelGroup` keeps pixels and settles on a second frame. A
  divider of our own is an absolute `div` with `on_drag`, and `on_drag_move`
  on the container, whose event has the container's bounds.
- `on_drag_move` only runs once a drag has started: the first mouse move
  after the press starts it, the next ones move the divider (tests too).
- `cx.on_app_quit` on an entity does nothing once the entity is gone, and
  closing the last window drops its views before the app quits. What has to
  be saved at the end lives in an entity that a global keeps.
- `InputState::default_value` leaves the cursor at the start;
  `set_cursor_position` moves it, and focuses the input.
- Scale for captures: on Windows a `WM_DPICHANGED` sent to the window from
  another thread of the process (it cannot be posted); on X11
  `GPUI_X11_SCALE_FACTOR`.

## Code editor

Learned in Phase 2 milestone 7 (`crates/gui/src/request_view/body.rs`).

- The code editor is `EditorState` (`InputBaseState<EditorMode>`) drawn by
  `input::Editor`; `.language("json")` picks a grammar by name from
  `highlighter::LanguageRegistry`. `"text"` is plain. A grammar that
  gpui-component does not ship is added with `LanguageRegistry::register`
  and a `GrammarConfig` (its `tree_sitter::Language` and highlight query),
  so the crate naming it depends on the same `tree-sitter`.
- It emits `InputEvent::Change` like an input. `text()` borrows its `Rope`;
  `value()` copies it into a new string every call. `set_value` applies
  at once and clears undo; `replace_all` keeps the edit undoable (Format
  JSON uses it).
- Its colors are `Theme::highlight_theme`, set from a `ThemeConfig` only
  when the config has `highlight`: without it, switching themes keeps the
  stock light one (a white editor in the dark theme). `ThemeStyle` has no
  constructor, so the style is deserialized (`gpui_kit::private::serde_json`).
  A capture such as `string.special.key` falls back to `string.special`,
  then `string`.
- Tests paste JSON into it (`write_to_clipboard` and `ctrl-v`), so it goes
  in as written whatever the editor does with typed brackets.
  `simulate_path_prompt_response` answers `cx.prompt_for_paths`.
- `Window::dispatch_keystroke` types into the focused editor (bench `type`);
  `Keystroke::parse` takes a `&'static str`.

## Memory

Read at Gate 1 ([Phase 0 milestone 8](phase-0/m08-gate.md#where-the-idle-memory-goes)),
release build, idle 30 s:

- **Windows:** of a 71 MiB working set, 45 MiB are DLL and EXE images
  (mostly shareable: system DLLs and the GPU drivers) and 14.6 MiB mapped
  sections; the private working set is about 16 MiB. On a laptop with
  hybrid graphics both the NVIDIA and the Intel D3D11 drivers end up
  loaded, although GPUI creates its device on DXGI adapter 0 only
  (`gpui-pre-windows`, `directx_devices.rs`). Hence the idle budget line
  checks private memory, not RSS.
- **WSLg (lavapipe):** about 95 of 171 MiB are the software renderer
  (`libLLVM` 57, Mesa's gallium, lvp and shared memfds). Linux counts those
  pages as private, because no other process maps them.
- iced 0.14 with wgpu, measured the same way, uses more on every GPU backend
  (79–174 MiB RSS); see the gate's results.

## For later milestones

- **Milestone 4 (done):** the WSLg GPU path is lavapipe (above). Measuring
  the hardware path would need a Mesa build with `dzn`; Ubuntu 26.04 still
  ships no `dzn` ICD. Not tried at the gate either: WSLg memory stays a
  software-rendering reading until native Linux is measured (Q4).
- **Milestone 5 (done):** the async bridge, below.
- **Logging:** GPUI reports useful facts (the GPU adapter, device loss)
  through the `log` crate. Printing them needs a logger, which is a new
  dependency to decide on.

## Bumps

None yet.
