//! `kerux-gui`: the desktop app.
//!
//! One window, the [`Shell`]: a sidebar with the collection tree (Phase 2,
//! milestone 4) and the open requests as tabs, each a [`RequestView`] with
//! the request over its response (milestone 3).
//! Commands are actions declared with `actions!`, so the keymap, the menus
//! and the command palette name the same ones; requests go to the engine
//! thread behind `kerux_core::HttpClient`.

mod auth_editor;
pub mod bench;
mod collection_view;
mod environment_picker;
mod keymap;
mod request_view;
mod response_viewer;
mod sender;
mod shell;
mod signal;
mod split;
mod store;
mod theme;
mod variables_dialog;

pub use request_view::{METHODS, RequestState, RequestView, SendRequested};
pub use shell::Shell;

use std::sync::Arc;

use collection_view::{Preload, Services};
use gpui_kit::component::TitleBar;
use gpui_kit::{
    App, AppContext as _, Bounds, TitlebarOptions, WindowBounds, WindowDecorations, WindowOptions,
    actions, px, size,
};
use kerux_storage::{AppFiles, FolderStorage, OsKeychain, OsTrash, config_dir, history_path};
use sender::{Recorder, Sender};
use store::Store;

actions!(
    kerux,
    [
        /// Send the request in the focused request view, or the active tab's.
        Send,
        /// Cancel the request in flight in the focused request view, or the
        /// active tab's.
        Cancel,
        /// Open a tab with an empty request.
        NewTab,
        /// Close the active tab.
        CloseTab,
        /// Follow the light or dark setting of the OS.
        SystemTheme,
        /// Use the light theme.
        LightTheme,
        /// Use the dark theme.
        DarkTheme,
        /// Make the text one pixel larger.
        LargerText,
        /// Make the text one pixel smaller.
        SmallerText,
        /// Choose a collection folder and open it.
        OpenCollection,
        /// Select the row above in the collection tree.
        SelectPrevious,
        /// Select the row below in the collection tree.
        SelectNext,
        /// Collapse the selected folder, or select the folder it is in.
        SelectParent,
        /// Expand the selected folder, or select its first entry.
        SelectChild,
        /// Open the selected request, or expand or collapse the selected folder.
        OpenSelected,
        /// Make a request in the collection, in the selected folder; a new
        /// tab when no collection is open.
        NewRequest,
        /// Edit the name of the selected request or folder in the tree.
        RenameSelected,
        /// Keep the name being edited in the tree.
        ConfirmRename,
        /// Drop the name being edited in the tree.
        CancelRename,
        /// Delete the selected request or folder, after asking.
        DeleteSelected,
        /// Save the active tab's request to its file; an unsaved one goes in
        /// the collection, after asking its name.
        SaveRequest,
        /// Put the focus on the active tab's URL.
        FocusUrl,
        /// Open or close the menu of the collection's environments.
        SwitchEnvironment
    ]
);

/// Initializes GPUI Kit, the themes and the key bindings. Call once, before
/// opening a window; tests call it too.
pub fn init(cx: &mut App) {
    gpui_kit::init(cx);
    register_languages();
    theme::install(cx);
    keymap::bind(cx);
}

/// Adds XML to the languages the code editor highlights; JSON and plain
/// text come with gpui-component.
fn register_languages() {
    use gpui_kit::component::highlighter::{GrammarConfig, LanguageRegistry};
    let registry = LanguageRegistry::singleton();
    if registry.language("xml").is_some() {
        return;
    }
    registry.register(
        "xml",
        &GrammarConfig::new(
            "xml",
            tree_sitter::Language::new(tree_sitter_xml::LANGUAGE_XML),
            Vec::new(),
            tree_sitter_xml::XML_HIGHLIGHT_QUERY,
            "",
            "",
        ),
    );
}

/// Runs the app: one window with the shell. Returns when the app quits.
pub fn run() {
    bench::mark_main_start();
    // Bench mode never reads or changes the user's files.
    let (dir, history) = if bench::enabled() {
        let dir = bench::data_dir();
        let history = dir.as_ref().map(|dir| dir.join("history.db"));
        (dir, history)
    } else {
        (config_dir(), history_path())
    };
    let loaded = Store::load(dir.map(|dir| AppFiles::new(&dir)));
    let storage: Arc<dyn kerux_core::Storage> = Arc::new(FolderStorage);
    // Read while GPUI starts, which takes far longer.
    let preload = loaded
        .last_collection()
        .map(|folder| Preload::start(storage.clone(), folder.to_owned()));
    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(move |cx| {
            init(cx);
            let engine = kerux_http::HttpEngine::start(bench::engine_flavor())
                .expect("failed to start the engine thread");
            // Opened on first use: a secret saved or read.
            let keychain: Arc<dyn kerux_core::vars::Keychain> = Arc::new(OsKeychain::new());
            let sender = Sender::new(Arc::new(engine), keychain.clone(), Recorder::at(history));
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
                    ..TitleBar::title_bar_options()
                }),
                window_min_size: Some(size(px(640.), px(400.))),
                // Linux: the shell draws the title bar, which some Wayland
                // compositors do not.
                window_decorations: Some(WindowDecorations::Client),
                ..TitleBar::window_options()
            };
            let (window, shell) = gpui_kit::open_window(options, cx, |window, cx| {
                cx.new(|cx| {
                    Shell::new(
                        sender,
                        Services {
                            storage,
                            trash: Arc::new(OsTrash),
                            keychain,
                        },
                        loaded,
                        preload,
                        window,
                        cx,
                    )
                })
            })
            .expect("failed to open the main window");
            cx.activate(true);
            if bench::enabled() {
                bench::start(window, shell, cx);
            }
        });
}
