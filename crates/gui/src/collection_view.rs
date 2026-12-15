//! The sidebar's collection panel: the open collection as a tree, or a way
//! to open one.
//!
//! The tree's state is `kerux_core::view::tree`; this view draws its visible
//! rows in a virtualized list. Collections load through `Storage` on the
//! background executor, and a [`Watcher`] reloads the open one when its
//! files change on disk.

use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gpui_kit::component::{
    ActiveTheme as _, Icon, IconName, Sizable as _,
    button::{Button, ButtonVariants as _},
    menu::{DropdownMenu as _, PopupMenuItem},
    tooltip::Tooltip,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable,
    FontWeight, InteractiveElement as _, IntoElement, ParentElement as _, PathPromptOptions,
    Render, ScrollStrategy, SharedString, StatefulInteractiveElement as _, Styled as _, Task,
    UniformListScrollHandle, Window, div, px, uniform_list,
};
use kerux_core::model::Collection;
use kerux_core::view::tree::{Move, NodeKind, Tree};
use kerux_core::{OpenError, Storage};
use kerux_storage::Watcher;

use crate::signal::Signal;
use crate::store::Store;
use crate::{OpenSelected, SelectChild, SelectNext, SelectParent, SelectPrevious, bench, theme};

/// Key context of the tree, for key bindings.
pub(crate) const KEY_CONTEXT: &str = "CollectionTree";

/// How long the files must stay still before the collection reloads: a
/// `git checkout` is one reload, and a change shows well within 1 s.
const DEBOUNCE: Duration = Duration::from_millis(150);

/// Jumps the bench's `scroll-tree` takes to reach the last row, one per
/// frame.
const BENCH_SCROLL_STEPS: usize = 20;

/// What the panel tells the shell.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum CollectionEvent {
    /// The collection in `folder` was opened, or loaded again after a change
    /// on disk (`reloaded`).
    Loaded { folder: String, reloaded: bool },
    /// A collection did not open, or the open one did not reload: why.
    Failed(String),
    /// Show the request at `path` in a tab; `focus` its editor.
    OpenRequest { path: String, focus: bool },
}

/// Why a collection is being loaded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Load {
    /// The user, or a bench op, opened it.
    Open,
    /// The last collection, at start.
    Reopen,
    /// Its files changed on disk.
    Reload,
}

/// The last collection, read on a thread of its own from the start of the
/// process, while GPUI starts its platform and opens the window: the
/// collection shows with the first frames instead of after them.
pub(crate) struct Preload {
    folder: String,
    result: Arc<(Mutex<Option<Opening>>, Signal)>,
}

/// What opening a collection gave.
type Opening = Result<Collection, OpenError>;

impl Preload {
    pub(crate) fn start(storage: Arc<dyn Storage>, folder: String) -> Self {
        let result = Arc::new((Mutex::new(None), Signal::default()));
        let done = result.clone();
        let path = PathBuf::from(&folder);
        let started = std::thread::Builder::new()
            .name("kerux-preload".into())
            .spawn(move || {
                let loaded = storage.open(&path);
                *done.0.lock().unwrap() = Some(loaded);
                done.1.raise();
            });
        if let Err(err) = started {
            let message = format!("cannot start a thread: {err}");
            *result.0.lock().unwrap() = Some(Err(OpenError::Io {
                path: PathBuf::from(&folder),
                message,
            }));
        }
        Preload { folder, result }
    }

    async fn wait(self) -> Result<Collection, OpenError> {
        loop {
            if let Some(result) = self.result.0.lock().unwrap().take() {
                return result;
            }
            self.result.1.wait().await;
        }
    }
}

/// The collection on screen.
struct Opened {
    folder: String,
    collection: Collection,
    tree: Tree,
    /// `None` when the folder cannot be watched (the notice said why).
    _watcher: Option<Watcher>,
    /// Reloads when the watcher calls.
    _reloads: Task<()>,
}

pub(crate) struct CollectionView {
    storage: Arc<dyn Storage>,
    store: Entity<Store>,
    focus_handle: FocusHandle,
    scroll: UniformListScrollHandle,
    open: Option<Opened>,
    /// The folder being opened, while it loads.
    opening: Option<String>,
    /// The load in progress; replacing it drops the one before.
    load: Option<Task<()>>,
    /// A bench `open` waits for its load.
    bench_open: bool,
    /// Jumps left of a bench `scroll-tree`.
    bench_scroll_left: usize,
}

impl EventEmitter<CollectionEvent> for CollectionView {}

impl CollectionView {
    pub(crate) fn new(
        storage: Arc<dyn Storage>,
        store: Entity<Store>,
        cx: &mut Context<Self>,
    ) -> Self {
        CollectionView {
            storage,
            store,
            focus_handle: cx.focus_handle(),
            scroll: UniformListScrollHandle::new(),
            open: None,
            opening: None,
            load: None,
            bench_open: false,
            bench_scroll_left: 0,
        }
    }

    /// The open collection.
    pub(crate) fn collection(&self) -> Option<&Collection> {
        self.open.as_ref().map(|open| &open.collection)
    }

    /// The folder of the open collection.
    pub(crate) fn folder(&self) -> Option<&str> {
        self.open.as_ref().map(|open| open.folder.as_str())
    }

    #[cfg(test)]
    pub(crate) fn tree(&self) -> Option<&Tree> {
        self.open.as_ref().map(|open| &open.tree)
    }

    /// Opens the collection in `folder`. The one open stays until it loads.
    pub(crate) fn open(&mut self, folder: String, cx: &mut Context<Self>) {
        self.load(folder, Load::Open, cx);
    }

    /// Opens the last collection, at start, from `preload` if it read that
    /// folder.
    pub(crate) fn reopen(
        &mut self,
        folder: String,
        preload: Option<Preload>,
        cx: &mut Context<Self>,
    ) {
        match preload.filter(|preload| preload.folder == folder) {
            Some(preload) => {
                self.opening = Some(folder.clone());
                self.load = Some(cx.spawn(async move |this, cx| {
                    let result = preload.wait().await;
                    let _ =
                        this.update(cx, |this, cx| this.loaded(folder, Load::Reopen, result, cx));
                }));
                cx.notify();
            }
            None => self.load(folder, Load::Reopen, cx),
        }
    }

    /// Asks the OS for a folder and opens it.
    pub(crate) fn prompt_open(&mut self, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Open collection".into()),
        });
        cx.spawn(async move |this, cx| {
            let folder = match paths.await {
                Ok(Ok(Some(paths))) => paths.into_iter().next(),
                Ok(Ok(None)) | Err(_) => None,
                Ok(Err(err)) => {
                    let _ = this.update(cx, |_, cx| {
                        cx.emit(CollectionEvent::Failed(format!(
                            "cannot show the folder dialog: {err}"
                        )));
                    });
                    None
                }
            };
            let Some(folder) = folder else { return };
            let _ = this.update(cx, |this, cx| match folder.into_os_string().into_string() {
                Ok(folder) => this.open(folder, cx),
                Err(folder) => cx.emit(CollectionEvent::Failed(format!(
                    "{}: Kerux opens folders whose path is valid Unicode",
                    PathBuf::from(folder).display()
                ))),
            });
        })
        .detach();
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        if let Some(open) = &self.open {
            self.load(open.folder.clone(), Load::Reload, cx);
        }
    }

    fn load(&mut self, folder: String, why: Load, cx: &mut Context<Self>) {
        if why != Load::Reload {
            self.opening = Some(folder.clone());
        }
        let storage = self.storage.clone();
        self.load = Some(cx.spawn(async move |this, cx| {
            let path = PathBuf::from(&folder);
            let result = cx
                .background_spawn(async move { storage.open(&path) })
                .await;
            let _ = this.update(cx, |this, cx| this.loaded(folder, why, result, cx));
        }));
        cx.notify();
    }

    fn loaded(
        &mut self,
        folder: String,
        why: Load,
        result: Result<Collection, OpenError>,
        cx: &mut Context<Self>,
    ) {
        self.load = None;
        self.opening = None;
        let collection = match result {
            Ok(collection) => collection,
            Err(err) => {
                let why_not = match why {
                    Load::Reload => format!("The collection did not reload: {err}"),
                    Load::Open | Load::Reopen => err.to_string(),
                };
                self.bench_loaded(why, None);
                cx.emit(CollectionEvent::Failed(why_not));
                cx.notify();
                return;
            }
        };
        let requests = match &mut self.open {
            Some(open) if why == Load::Reload && open.folder == folder => {
                open.tree.reload(&collection);
                open.collection = collection;
                open.tree.request_count()
            }
            _ => {
                let tree = Tree::new(&collection);
                let requests = tree.request_count();
                let (watcher, reloads) = self.watch(&folder, cx);
                self.open = Some(Opened {
                    folder: folder.clone(),
                    collection,
                    tree,
                    _watcher: watcher,
                    _reloads: reloads,
                });
                self.scroll = UniformListScrollHandle::new();
                requests
            }
        };
        self.bench_loaded(why, Some(requests));
        cx.emit(CollectionEvent::Loaded {
            folder,
            reloaded: why == Load::Reload,
        });
        cx.notify();
    }

    /// Watches `folder`, and the task that reloads when it changes.
    fn watch(&self, folder: &str, cx: &mut Context<Self>) -> (Option<Watcher>, Task<()>) {
        let signal = Arc::new(Signal::default());
        let raise = signal.clone();
        let watcher = match Watcher::new(Path::new(folder), DEBOUNCE, move || raise.raise()) {
            Ok(watcher) => Some(watcher),
            Err(err) => {
                cx.emit(CollectionEvent::Failed(format!(
                    "Changes made outside Kerux will not show: {err}"
                )));
                None
            }
        };
        let reloads = cx.spawn(async move |this, cx| {
            loop {
                signal.wait().await;
                if this.update(cx, |this, cx| this.reload(cx)).is_err() {
                    break;
                }
            }
        });
        (watcher, reloads)
    }

    fn bench_loaded(&mut self, why: Load, requests: Option<usize>) {
        if why == Load::Reopen {
            bench::reopened_loaded(requests);
        }
        if why != Load::Reload && std::mem::take(&mut self.bench_open) {
            let requests = requests.unwrap_or(0);
            bench::ack_after_next_frame_with("open", format!("requests={requests}"));
        }
    }

    /// Bench op `open <folder>`: acked after the frame that shows it.
    pub(crate) fn bench_open(&mut self, folder: &str, cx: &mut Context<Self>) {
        self.bench_open = true;
        self.open(folder.to_owned(), cx);
    }

    /// Bench op `scroll-tree`: expands every folder and starts the jumps to
    /// the last row (see `render`).
    pub(crate) fn bench_scroll_tree(&mut self, cx: &mut Context<Self>) {
        match self.open.as_mut().filter(|open| !open.tree.is_empty()) {
            Some(open) => {
                open.tree.expand_all();
                self.bench_scroll_left = BENCH_SCROLL_STEPS;
            }
            None => bench::ack_after_next_frame_with("scroll-tree", "rows=0".into()),
        }
        cx.notify();
    }

    /// One jump of a bench `scroll-tree`, applied in the frame being drawn.
    fn bench_scroll_step(&mut self, window: &mut Window) {
        let Some(open) = &self.open else { return };
        if self.bench_scroll_left == 0 {
            return;
        }
        let rows = open.tree.len();
        let last = rows.saturating_sub(1);
        let step = BENCH_SCROLL_STEPS - self.bench_scroll_left + 1;
        self.bench_scroll_left -= 1;
        if self.bench_scroll_left == 0 {
            self.scroll.scroll_to_item(last, ScrollStrategy::Bottom);
            bench::ack_after_next_frame_with("scroll-tree", format!("rows={rows}"));
        } else {
            let target = last * step / BENCH_SCROLL_STEPS;
            self.scroll.scroll_to_item(target, ScrollStrategy::Top);
            window.request_animation_frame();
        }
    }

    /// A click on the row of `path`: selects it; a folder opens or closes, a
    /// request shows in a tab.
    fn click(&mut self, path: &str, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus_handle, cx);
        let Some(open) = &mut self.open else { return };
        open.tree.select(path);
        self.activate(false, cx);
    }

    /// What Enter or a click does to the selected entry.
    fn activate(&mut self, focus: bool, cx: &mut Context<Self>) {
        let Some(open) = &mut self.open else { return };
        let Some(node) = open.tree.selected() else {
            return;
        };
        let path = node.path.clone();
        match node.kind {
            NodeKind::Folder => {
                open.tree.toggle(&path);
            }
            NodeKind::Request { .. } => cx.emit(CollectionEvent::OpenRequest { path, focus }),
            NodeKind::Broken { .. } => {}
        }
        cx.notify();
    }

    fn move_selection(&mut self, to: Move, cx: &mut Context<Self>) {
        let Some(open) = &mut self.open else { return };
        if let Some(row) = open.tree.move_selection(to) {
            self.scroll.scroll_to_item(row, ScrollStrategy::Nearest);
        }
        cx.notify();
    }

    fn render_rows(&self, range: Range<usize>, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let Some(open) = &self.open else {
            return Vec::new();
        };
        let theme = cx.theme();
        let height = theme.font_size * 1.8;
        range
            .filter_map(|index| open.tree.row(index).map(|row| (index, row)))
            .map(|(index, row)| {
                let node = row.node;
                let path = node.path.clone();
                let selector = format!("tree-{}", node.path);
                let name = div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .text_ellipsis()
                    .child(node.name.clone());
                let item = div()
                    .id(("tree-row", index))
                    .debug_selector(move || selector)
                    .h(height)
                    .flex()
                    .items_center()
                    .gap_1()
                    .pl(px(8. + 14. * node.depth as f32))
                    .pr_2()
                    .whitespace_nowrap()
                    .overflow_hidden()
                    .cursor_pointer()
                    .when(!row.selected, |this| {
                        this.hover(|this| this.bg(theme.list_hover))
                    })
                    .when(row.selected, |this| {
                        this.bg(theme.sidebar_accent)
                            .text_color(theme.sidebar_accent_foreground)
                    })
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.click(&path, window, cx)),
                    );
                match &node.kind {
                    NodeKind::Folder => {
                        let chevron = if row.expanded {
                            IconName::ChevronDown
                        } else {
                            IconName::ChevronRight
                        };
                        item.child(Icon::new(chevron).xsmall()).child(name)
                    }
                    NodeKind::Request { method } => item
                        .child(
                            div()
                                .w(px(48.))
                                .flex_none()
                                .overflow_hidden()
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme::method_color(method, cx))
                                .child(method.clone()),
                        )
                        .child(name),
                    NodeKind::Broken { error, .. } => {
                        let full: SharedString = error.to_string().into();
                        item.text_color(theme.danger)
                            .child(Icon::new(IconName::TriangleAlert).xsmall())
                            .child(div().flex_none().child(node.name.clone()))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .text_ellipsis()
                                    .text_xs()
                                    .child(error.message.clone()),
                            )
                            .tooltip(move |window, cx| Tooltip::new(full.clone()).build(window, cx))
                    }
                }
                .into_any_element()
            })
            .collect()
    }

    fn render_menu(&self, cx: &Context<Self>) -> impl IntoElement {
        let this = cx.entity().downgrade();
        let recent = self.store.read(cx).state().recent_collections.clone();
        div().debug_selector(|| "collection-menu".into()).child(
            Button::new("collection-menu")
                .ghost()
                .xsmall()
                .icon(IconName::FolderOpen)
                .accessibility_label("Open a collection")
                .tooltip("Open a collection")
                .dropdown_menu(move |menu, _, _| {
                    let open = this.clone();
                    let mut menu = menu.item(PopupMenuItem::new("Open folder…").on_click(
                        move |_, _, cx| {
                            let _ = open.update(cx, |this, cx| this.prompt_open(cx));
                        },
                    ));
                    if !recent.is_empty() {
                        menu = menu.separator().label("Recent");
                    }
                    for folder in &recent {
                        let open = this.clone();
                        let target = folder.clone();
                        menu = menu.item(PopupMenuItem::new(folder.clone()).on_click(
                            move |_, _, cx| {
                                let _ = open.update(cx, |this, cx| this.open(target.clone(), cx));
                            },
                        ));
                    }
                    menu
                }),
        )
    }

    fn render_empty(&self, cx: &Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let recent = &self.store.read(cx).state().recent_collections;
        let message = match &self.opening {
            Some(folder) => format!("Opening {}…", folder_name(folder)),
            None => "No collection open.".to_owned(),
        };
        div()
            .flex()
            .flex_col()
            .gap_2()
            .px_4()
            .py_2()
            .child(div().text_color(theme.muted_foreground).child(message))
            .child(
                div().debug_selector(|| "open-collection".into()).child(
                    Button::new("open-collection")
                        .small()
                        .label("Open collection…")
                        .on_click(cx.listener(|this, _, _, cx| this.prompt_open(cx))),
                ),
            )
            .when(!recent.is_empty(), |this| {
                this.child(
                    div()
                        .pt_2()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child("Recent"),
                )
                .children(recent.iter().enumerate().map(|(index, folder)| {
                    let target = folder.clone();
                    let full: SharedString = folder.clone().into();
                    div()
                        .id(("recent", index))
                        .debug_selector(move || format!("recent-{index}"))
                        .overflow_hidden()
                        .text_ellipsis()
                        .whitespace_nowrap()
                        .cursor_pointer()
                        .text_color(theme.link)
                        .hover(|this| this.underline())
                        .child(folder_name(folder))
                        .tooltip(move |window, cx| Tooltip::new(full.clone()).build(window, cx))
                        .on_click(cx.listener(move |this, _, _, cx| this.open(target.clone(), cx)))
                }))
            })
    }
}

/// The last name of `folder`'s path, for a short label.
fn folder_name(folder: &str) -> String {
    Path::new(folder).file_name().map_or_else(
        || folder.to_owned(),
        |name| name.to_string_lossy().into_owned(),
    )
}

impl Focusable for CollectionView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for CollectionView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.bench_scroll_step(window);
        let base = div()
            .id("collection")
            .key_context(KEY_CONTEXT)
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(|this, _: &SelectPrevious, _, cx| {
                this.move_selection(Move::Up, cx);
            }))
            .on_action(cx.listener(|this, _: &SelectNext, _, cx| {
                this.move_selection(Move::Down, cx);
            }))
            .on_action(cx.listener(|this, _: &SelectParent, _, cx| {
                this.move_selection(Move::Left, cx);
            }))
            .on_action(cx.listener(|this, _: &SelectChild, _, cx| {
                this.move_selection(Move::Right, cx);
            }))
            .on_action(cx.listener(|this, _: &OpenSelected, _, cx| this.activate(true, cx)))
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0();
        let Some(open) = &self.open else {
            return base.child(self.render_empty(cx));
        };
        let theme = cx.theme();
        let name = open.collection.file.name.clone();
        let rows = open.tree.len();
        base.child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap_1()
                .pl_3()
                .pr_2()
                .pb_1()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .text_ellipsis()
                        .whitespace_nowrap()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(name),
                )
                .when_some(self.opening.as_ref(), |this, folder| {
                    this.child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(format!("Opening {}…", folder_name(folder))),
                    )
                })
                .child(self.render_menu(cx)),
        )
        .child(
            uniform_list(
                "tree-rows",
                rows,
                cx.processor(|this, range, _, cx| this.render_rows(range, cx)),
            )
            .track_scroll(&self.scroll)
            .flex_1()
            .min_h_0(),
        )
    }
}
