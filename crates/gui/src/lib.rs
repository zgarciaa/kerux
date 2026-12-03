//! `kerux-gui`: the desktop app.
//!
//! Phase 0 window (milestone 3): a method selector, a URL input, a Send button
//! and a response pane. Milestone 5 wires Send to the engine thread
//! (`kerux_http::HttpEngine`) and adds Cancel; milestone 6 shows the body in
//! a virtualized viewer. The window is throwaway;
//! Phase 2 rebuilds it. What stays is the shape: actions declared with
//! `actions!`, so the keymap and the command palette reuse them, and the
//! engine behind `kerux_core::HttpClient`.

pub mod bench;
mod request_view;
mod response_viewer;

pub use request_view::{METHODS, RequestState, RequestView, SendRequested};

use std::sync::Arc;

use gpui_kit::{
    App, AppContext as _, Bounds, KeyBinding, TitlebarOptions, WindowBounds, WindowOptions,
    actions, px, size,
};

actions!(
    kerux,
    [
        /// Send the request in the focused request view.
        Send,
        /// Cancel the request in flight in the focused request view.
        Cancel
    ]
);

/// Key that sends the request. GPUI's static `KeyBinding::new` does not
/// resolve the `secondary-` alias, so the platform is chosen here.
const SEND_KEY: &str = if cfg!(target_os = "macos") {
    "cmd-enter"
} else {
    "ctrl-enter"
};

/// Initializes GPUI Kit and Kerux's key bindings. Call once, before opening
/// a window; tests call it too.
pub fn init(cx: &mut App) {
    gpui_kit::init(cx);
    cx.bind_keys([KeyBinding::new(
        SEND_KEY,
        Send,
        Some(request_view::KEY_CONTEXT),
    )]);
}

/// Runs the app: one window with a request view. Returns when the app quits.
pub fn run() {
    bench::mark_main_start();
    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(|cx| {
            init(cx);
            let engine = kerux_http::HttpEngine::start(bench::engine_flavor())
                .expect("failed to start the engine thread");
            let client: Arc<dyn kerux_core::HttpClient> = Arc::new(engine);
            // Windows and Linux keep the app alive with no windows open.
            cx.on_window_closed(|cx, _| {
                if cx.windows().is_empty() {
                    cx.quit();
                }
            })
            .detach();

            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                    None,
                    size(px(960.), px(640.)),
                    cx,
                ))),
                titlebar: Some(TitlebarOptions {
                    title: Some("Kerux".into()),
                    ..Default::default()
                }),
                ..Default::default()
            };
            let (window, view) = gpui_kit::open_window(options, cx, |window, cx| {
                cx.new(|cx| RequestView::new(client, window, cx))
            })
            .expect("failed to open the main window");
            cx.activate(true);
            if bench::enabled() {
                bench::start(window, view, cx);
            }
        });
}
