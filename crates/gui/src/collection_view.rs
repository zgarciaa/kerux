//! The sidebar's collection panel: the open collection as a tree, or a way
//! to open one.
//!
//! The tree's state is `kerux_core::view::tree`; this view draws its visible
//! rows in a virtualized list. Collections load through `Storage` on the
//! background executor, and a [`Watcher`] reloads the open one when its
//! files change on disk.
//!
//! Editing the tree (Phase 2, milestone 5): new requests and folders, rename,
//! move by drag and drop, delete. Each is a `kerux_core::commands` command,
//! run on the background executor one after the other on a copy of the
//! collection; this view adds the prompts and the drag feedback. A command
//! that fails (a file changed on disk: a conflict) shows why, and the
//! collection loads again from disk.
//!
//! The auth of a folder and of the collection is set in a dialog, from
//! their menus (milestone 8), and so are their variables; the environments
//! have a dialog of their own, and one of them is active (milestone 9).

use std::cell::Cell;
use std::collections::VecDeque;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gpui_kit::component::{
    ActiveTheme as _, Icon, IconName, Sizable as _, WindowExt as _,
    button::{Button, ButtonVariant, ButtonVariants as _},
    dialog::{DialogButtonProps, DialogFooter},
    input::{Input, InputEvent, InputState},
    menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenu, PopupMenuItem},
    tooltip::Tooltip,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, ClickEvent, Context, DragMoveEvent, Entity, EventEmitter,
    FocusHandle, Focusable, FontWeight, InteractiveElement as _, IntoElement, MouseButton,
    ParentElement as _, PathPromptOptions, Pixels, Point, Render, ScrollStrategy, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Task, UniformListScrollHandle,
    WeakEntity, Window, div, px, uniform_list,
};
use kerux_core::commands::{CommandError, Commands, VariablesPlace};
use kerux_core::model::{Auth, Collection, EntryKind, Item, Request, Variable, Variables};
use kerux_core::vars::{Keychain, Scope};
use kerux_core::view::auth::EditorPlace;
use kerux_core::view::environments;
use kerux_core::view::tree::{Destination, Move, NodeKind, Place, Tree};
use kerux_core::view::variables::{Drafts, Save};
use kerux_core::{OpenError, Storage, Trash};
use kerux_storage::Watcher;

use crate::auth_editor::{AuthEditor, Owner, SetSecret};
use crate::signal::Signal;
use crate::store::Store;
use crate::variables_dialog::VariablesDialog;
use crate::{
    CancelRename, ConfirmRename, DeleteSelected, OpenSelected, RenameSelected, SelectChild,
    SelectNext, SelectParent, SelectPrevious, bench, theme,
};

/// Key context of the tree, for key bindings.
pub(crate) const KEY_CONTEXT: &str = "CollectionTree";

/// Key context of the name being edited in the tree.
pub(crate) const RENAME_CONTEXT: &str = "TreeRename";

/// How long the files must stay still before the collection reloads: a
/// `git checkout` is one reload, and a change shows well within 1 s.
const DEBOUNCE: Duration = Duration::from_millis(150);

/// Jumps the bench's `scroll-tree` takes to reach the last row, one per
/// frame.
const BENCH_SCROLL_STEPS: usize = 20;

/// What the panel tells the shell.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum CollectionEvent {
    /// The collection in `folder` was opened, or loaded again after a change
    /// on disk (`reloaded`).
    Loaded { folder: String, reloaded: bool },
    /// A collection did not open, the open one did not reload, or an edit
    /// failed: why.
    Failed(String),
    /// Show the request at `path` in a tab; `focus` its editor.
    OpenRequest { path: String, focus: bool },
    /// An edit of the tree is done; the collection has it.
    Edited(Edited),
    /// Another environment is active, or none.
    EnvironmentChosen,
}

/// A done edit, for the tabs that show its requests.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Edited {
    /// A new request, at `path`; `from_tab` when it is the active tab's
    /// request, saved.
    NewRequest { path: String, from_tab: bool },
    /// The request at `path` was saved from its tab, which showed `sent`.
    Saved { path: String, sent: Box<Request> },
    /// The variables at this place were saved.
    Variables(VariablesPlace),
    /// A new environment, by its file stem.
    NewEnvironment(String),
    /// A new folder, a reorder, an auth, a secret or a deleted environment:
    /// no tab changes.
    Other,
    /// The request or folder at `from` is now at `to`; `before`: the
    /// collection before the edit.
    Moved {
        from: String,
        to: String,
        before: Box<Collection>,
    },
    /// The request or folder at `path` is gone.
    Deleted { path: String },
}

/// A change to the tree: one `core` command.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Edit {
    /// A request named `name`; with what `request` has, when it is an
    /// unsaved tab being saved.
    NewRequest {
        dir: String,
        name: String,
        request: Option<Box<Request>>,
    },
    /// The request at `path` saved as it is in its tab.
    Save {
        path: String,
        request: Box<Request>,
    },
    NewFolder {
        dir: String,
        name: String,
    },
    Rename {
        path: String,
        name: String,
    },
    Move {
        path: String,
        to: Destination,
    },
    Delete {
        path: String,
    },
    /// The auth of the folder `dir` (`""`: of the collection), which was
    /// `was` when its editor opened.
    Auth {
        dir: String,
        was: Auth,
        auth: Auth,
    },
    /// The value of a secret, in the keychain.
    SetSecret(SetSecret),
    /// The variables of an environment, a folder or the collection.
    Variables(Box<Save>),
    /// An environment named `name`, with the variables of `from` if given.
    NewEnvironment {
        name: String,
        from: Option<String>,
    },
    DeleteEnvironment {
        stem: String,
    },
}

impl Edit {
    /// Runs the command on `collection`. Returns the path of the entry it
    /// made, renamed or moved, as the tree knows it (no `/` at the end); the
    /// file stem of a new environment.
    fn run(
        &self,
        commands: Commands<'_>,
        keychain: &dyn Keychain,
        collection: &mut Collection,
    ) -> Result<Option<String>, CommandError> {
        let path = match self {
            Edit::NewRequest { dir, name, request } => {
                let request = match request {
                    Some(request) => Request {
                        name: name.clone(),
                        ..(**request).clone()
                    },
                    None => Request::new(name.clone()),
                };
                commands.create_edited_request(collection, dir, request, keychain)
            }
            Edit::Save { path, request } => {
                return commands
                    .save_edited_request(collection, path, (**request).clone(), keychain)
                    .map(|()| None);
            }
            Edit::NewFolder { dir, name } => commands.create_folder(collection, dir, name, None),
            Edit::Rename { path, name } => commands.rename(collection, path, name),
            Edit::Move { path, to } => commands.move_to(collection, path, &to.dir, to.index),
            Edit::Delete { path } => return commands.delete(collection, path).map(|()| None),
            Edit::Auth { dir, was, auth } => {
                return commands
                    .save_auth(collection, dir, was, auth.clone(), keychain)
                    .map(|()| None);
            }
            Edit::SetSecret(secret) => {
                return commands
                    .set_secret(
                        collection,
                        secret.environment.as_deref(),
                        &secret.name,
                        &secret.value,
                        keychain,
                    )
                    .map(|()| None);
            }
            Edit::Variables(save) => {
                let Save { place, was, edited } = &**save;
                return commands
                    .save_variables(collection, place, was, edited, keychain)
                    .map(|()| None);
            }
            Edit::NewEnvironment { name, from } => {
                commands.create_environment(collection, name, from.as_deref())
            }
            Edit::DeleteEnvironment { stem } => {
                return commands.delete_environment(collection, stem).map(|()| None);
            }
        }?;
        Ok(Some(path.trim_end_matches('/').to_owned()))
    }
}

/// What a dialog's button and its Enter do: `false` keeps it open.
type Submit = Rc<dyn Fn(&mut Window, &mut App) -> bool>;

/// A tree entry being dragged; it draws itself under the pointer.
#[derive(Clone, Debug)]
struct DraggedEntry {
    path: String,
    name: SharedString,
}

impl Render for DraggedEntry {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        div()
            .px_2()
            .py_1()
            .rounded_md()
            .border_1()
            .border_color(theme.border)
            .bg(theme.popover)
            .text_color(theme.popover_foreground)
            .child(self.name.clone())
    }
}

/// Where the dragged entry would go if dropped now, as the tree shows it.
#[derive(Clone, Debug, PartialEq)]
struct DropHint {
    /// The row under the pointer; `None` below the last row.
    target: Option<String>,
    place: Place,
    to: Destination,
}

/// The name being edited in a row.
struct Renaming {
    path: String,
    input: Entity<InputState>,
    /// A click elsewhere keeps the name.
    _blur: Subscription,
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

/// What the commands on a collection write through.
#[derive(Clone)]
pub(crate) struct Services {
    pub storage: Arc<dyn Storage>,
    pub trash: Arc<dyn Trash>,
    pub keychain: Arc<dyn Keychain>,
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
    services: Services,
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
    /// Edits waiting for the one running.
    edits: VecDeque<Edit>,
    /// The edit running on the background executor.
    editing: Option<Task<()>>,
    renaming: Option<Renaming>,
    drop_hint: Option<DropHint>,
}

impl EventEmitter<CollectionEvent> for CollectionView {}

impl CollectionView {
    pub(crate) fn new(services: Services, store: Entity<Store>, cx: &mut Context<Self>) -> Self {
        CollectionView {
            services,
            store,
            focus_handle: cx.focus_handle(),
            scroll: UniformListScrollHandle::new(),
            open: None,
            opening: None,
            load: None,
            bench_open: false,
            bench_scroll_left: 0,
            edits: VecDeque::new(),
            editing: None,
            renaming: None,
            drop_hint: None,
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

    /// The environment chosen for the open collection, by file stem. It may
    /// be gone from it.
    pub(crate) fn chosen_environment<'a>(&'a self, cx: &'a App) -> Option<&'a str> {
        self.store.read(cx).state().environment(self.folder()?)
    }

    /// The environment that variables resolve with, by file stem.
    pub(crate) fn environment<'a>(&'a self, cx: &'a App) -> Option<&'a str> {
        environments::active(self.collection()?, self.chosen_environment(cx))
    }

    /// Makes `stem` the active environment, or none. It is kept in the app's
    /// state, not in the collection (Q20).
    pub(crate) fn choose_environment(&mut self, stem: Option<&str>, cx: &mut Context<Self>) {
        let Some(folder) = self.folder().map(str::to_owned) else {
            return;
        };
        self.store.update(cx, |store, cx| {
            store.update(|_, state| state.choose_environment(&folder, stem), cx);
        });
        cx.emit(CollectionEvent::EnvironmentChosen);
        cx.notify();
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
        let storage = self.services.storage.clone();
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
                if self
                    .renaming
                    .as_ref()
                    .is_some_and(|renaming| open.tree.node(&renaming.path).is_none())
                {
                    self.renaming = None;
                }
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
                self.renaming = None;
                self.edits.clear();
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
    /// request shows in a tab. A double click edits its name.
    fn click(
        &mut self,
        path: &str,
        event: &ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if event.click_count() >= 2 {
            self.start_rename(path, window, cx);
            return;
        }
        window.focus(&self.focus_handle, cx);
        let Some(open) = &mut self.open else { return };
        open.tree.select(path);
        self.activate(false, cx);
    }

    /// Queues `edit`; edits run one at a time, each on the collection the
    /// one before it left.
    pub(crate) fn edit(&mut self, edit: Edit, cx: &mut Context<Self>) {
        self.edits.push_back(edit);
        if self.editing.is_none() {
            self.next_edit(cx);
        }
    }

    fn next_edit(&mut self, cx: &mut Context<Self>) {
        let Some(open) = &self.open else {
            self.edits.clear();
            return;
        };
        let Some(edit) = self.edits.pop_front() else {
            return;
        };
        let folder = open.folder.clone();
        let before = open.collection.clone();
        let Services {
            storage,
            trash,
            keychain,
        } = self.services.clone();
        self.editing = Some(cx.spawn(async move |this, cx| {
            let (before, after, edit, result) = cx
                .background_spawn(async move {
                    let mut after = before.clone();
                    let result =
                        edit.run(Commands::new(&*storage, &*trash), &*keychain, &mut after);
                    (before, after, edit, result)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.edited(&folder, before, after, &edit, result, cx);
            });
        }));
    }

    fn edited(
        &mut self,
        folder: &str,
        before: Collection,
        after: Collection,
        edit: &Edit,
        result: Result<Option<String>, CommandError>,
        cx: &mut Context<Self>,
    ) {
        self.editing = None;
        let Some(open) = self.open.as_mut().filter(|open| open.folder == folder) else {
            self.edits.clear();
            return;
        };
        let path = match result {
            Ok(path) => path,
            Err(err) => {
                // What a failed command did before it failed is on disk, and
                // only there.
                self.edits.clear();
                let why = match err {
                    CommandError::Conflict { path } => format!(
                        "{path} changed on disk since it was loaded: nothing was overwritten. \
                         The collection was loaded again; try once more."
                    ),
                    CommandError::Keychain { message } => match &edit {
                        Edit::Variables(save) => format!(
                            "The keychain failed, so {} was not saved: {message}.",
                            save.place.path()
                        ),
                        _ => format!(
                            "The keychain did not keep the credential, so nothing was saved: \
                             {message}. A {{{{variable}}}} in its place needs no keychain."
                        ),
                    },
                    err => format!("{err}. The collection was loaded again."),
                };
                cx.emit(CollectionEvent::Failed(why));
                self.reload(cx);
                return;
            }
        };
        let row = open.tree.selected_row();
        open.collection = after;
        open.tree.reload(&open.collection);
        let selected = match &path {
            Some(_) if matches!(edit, Edit::NewEnvironment { .. }) => None,
            Some(path) => open.tree.select(path),
            // The row after the deleted entry takes its place.
            None => row
                .map(|row| row.min(open.tree.len().saturating_sub(1)))
                .and_then(|row| open.tree.row(row).map(|row| row.node.path.clone()))
                .and_then(|path| open.tree.select(&path)),
        };
        if let Some(row) = selected {
            self.scroll.scroll_to_item(row, ScrollStrategy::Nearest);
        }
        let done = match (edit, path) {
            (Edit::NewRequest { request, .. }, Some(path)) => Edited::NewRequest {
                path,
                from_tab: request.is_some(),
            },
            (Edit::Save { path, request }, _) => Edited::Saved {
                path: path.clone(),
                sent: request.clone(),
            },
            (Edit::Rename { path: from, .. } | Edit::Move { path: from, .. }, Some(to))
                if from.trim_end_matches('/') != to =>
            {
                Edited::Moved {
                    from: from.clone(),
                    to,
                    before: Box::new(before),
                }
            }
            (Edit::Delete { path }, _) => Edited::Deleted { path: path.clone() },
            (Edit::Variables(save), _) => Edited::Variables(save.place.clone()),
            (Edit::NewEnvironment { .. }, Some(stem)) => {
                // The first one is made to be used.
                if self.environment(cx).is_none() {
                    self.choose_environment(Some(&stem), cx);
                }
                Edited::NewEnvironment(stem)
            }
            (Edit::DeleteEnvironment { stem }, _) => {
                if self.chosen_environment(cx) == Some(stem) {
                    self.choose_environment(None, cx);
                }
                Edited::Other
            }
            _ => Edited::Other,
        };
        cx.emit(CollectionEvent::Edited(done));
        cx.notify();
        self.next_edit(cx);
    }

    /// Asks for the name of a new request or folder, and makes it in the
    /// folder at `dir` (`""`: the top level).
    pub(crate) fn prompt_new(
        &mut self,
        kind: EntryKind,
        dir: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.prompt(kind, dir, None, window, cx);
    }

    /// Asks for a name and makes the request or folder; a request gets what
    /// `request` has, if given.
    fn prompt(
        &mut self,
        kind: EntryKind,
        dir: String,
        request: Option<Request>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.open.is_none() {
            return;
        }
        let (title, placeholder) = match (kind, &request) {
            (EntryKind::Request, None) => ("New request", "Request name"),
            (EntryKind::Request, Some(_)) => ("Save request", "Request name"),
            (EntryKind::Folder, _) => ("New folder", "Folder name"),
        };
        let request = request.map(Box::new);
        let make = move |name| {
            let dir = dir.clone();
            match kind {
                EntryKind::Request => Edit::NewRequest {
                    dir,
                    name,
                    request: request.clone(),
                },
                EntryKind::Folder => Edit::NewFolder { dir, name },
            }
        };
        self.prompt_name(title, placeholder, "", None, make, window, cx);
    }

    /// Asks for the name of a new environment and makes it, with the
    /// variables of the environment `from` if given.
    pub(crate) fn prompt_environment(
        &mut self,
        from: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(collection) = self.collection() else {
            return;
        };
        let from = from.and_then(|stem| collection.environments.get_key_value(stem));
        let (title, name, note) = match from {
            None => ("New environment", String::new(), None),
            Some((_, entry)) => (
                "Duplicate environment",
                format!("{} copy", entry.file.name),
                entry
                    .file
                    .variables
                    .iter()
                    .any(|(_, variable)| matches!(variable, Variable::Secret(_)))
                    .then_some(
                        "The values of its secrets are not copied: give them in the new one.",
                    ),
            ),
        };
        let from = from.map(|(stem, _)| stem.clone());
        let make = move |name| Edit::NewEnvironment {
            name,
            from: from.clone(),
        };
        self.prompt_name(title, "Environment name", &name, note, make, window, cx);
    }

    /// Asks for a name in a dialog, starting from `name`, and runs the edit
    /// that `make` makes with it. `note` goes under the input.
    #[allow(clippy::too_many_arguments, reason = "the parts of one dialog")]
    fn prompt_name(
        &mut self,
        title: &'static str,
        placeholder: &'static str,
        name: &str,
        note: Option<&'static str>,
        make: impl Fn(String) -> Edit + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(placeholder)
                .default_value(name.to_owned())
        });
        let this = cx.entity().downgrade();
        let create: Submit = {
            let input = input.clone();
            Rc::new(move |_, cx| {
                let name = input.read(cx).value().trim().to_owned();
                if name.is_empty() {
                    return false;
                }
                let edit = make(name);
                let _ = this.update(cx, |this, cx| this.edit(edit, cx));
                true
            })
        };
        let first = Cell::new(true);
        window.open_dialog(cx, move |dialog, window, cx| {
            if first.replace(false) {
                input.update(cx, |input, cx| {
                    input.focus(window, cx);
                    input.select_all(window, cx);
                });
            }
            let on_ok = create.clone();
            let on_click = create.clone();
            dialog
                .title(title)
                .w(px(380.))
                .child(
                    div()
                        .debug_selector(|| "name-input".into())
                        .child(Input::new(&input)),
                )
                .children(note.map(|note| {
                    div()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child(note)
                }))
                .on_ok(move |_, window, cx| on_ok(window, cx))
                .footer(
                    DialogFooter::new()
                        .child(
                            Button::new("cancel-new")
                                .label("Cancel")
                                .on_click(|_, window, cx| window.close_dialog(cx)),
                        )
                        .child(
                            div().debug_selector(|| "create-new".into()).child(
                                Button::new("create-new")
                                    .primary()
                                    .label("Create")
                                    .on_click(move |_, window, cx| {
                                        if on_click(window, cx) {
                                            window.close_dialog(cx);
                                        }
                                    }),
                            ),
                        ),
                )
        });
    }

    /// Mod+N: a new request in the selected folder, or in the folder of the
    /// selected request. Returns whether a collection is open to have it.
    pub(crate) fn new_request(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(open) = &self.open else {
            return false;
        };
        let dir = open.tree.new_entry_dir().to_owned();
        self.prompt_new(EntryKind::Request, dir, window, cx);
        true
    }

    /// Mod+S on an unsaved tab: asks a name and saves `request` as a new
    /// request where Mod+N would make one. Returns whether a collection is
    /// open to have it.
    pub(crate) fn save_new(
        &mut self,
        request: Request,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(open) = &self.open else {
            return false;
        };
        let dir = open.tree.new_entry_dir().to_owned();
        self.prompt(EntryKind::Request, dir, Some(request), window, cx);
        true
    }

    /// Edits the name of the entry at `path` in its row.
    fn start_rename(&mut self, path: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(open) = &mut self.open else { return };
        let Some(node) = open.tree.node(path) else {
            return;
        };
        if matches!(node.kind, NodeKind::Broken { .. }) {
            return;
        }
        let name = node.name.clone();
        if let Some(row) = open.tree.select(path) {
            self.scroll.scroll_to_item(row, ScrollStrategy::Nearest);
        }
        let input = cx.new(|cx| InputState::new(window, cx).default_value(name));
        input.update(cx, |input, cx| {
            input.focus(window, cx);
            input.select_all(window, cx);
        });
        let blur = cx.subscribe_in(&input, window, |this, _, event: &InputEvent, window, cx| {
            if matches!(event, InputEvent::Blur) {
                this.finish_rename(true, false, window, cx);
            }
        });
        self.renaming = Some(Renaming {
            path: path.to_owned(),
            input,
            _blur: blur,
        });
        cx.notify();
    }

    /// Ends the name edit: renames if `keep` and the name changed. `refocus`
    /// puts the focus back on the tree (Enter, Esc; not a click elsewhere).
    fn finish_rename(
        &mut self,
        keep: bool,
        refocus: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(renaming) = self.renaming.take() else {
            return;
        };
        let name = renaming.input.read(cx).value().trim().to_owned();
        let unchanged = self
            .open
            .as_ref()
            .and_then(|open| open.tree.node(&renaming.path))
            .is_none_or(|node| node.name == name);
        if keep && !name.is_empty() && !unchanged {
            self.edit(
                Edit::Rename {
                    path: renaming.path,
                    name,
                },
                cx,
            );
        }
        if refocus {
            window.focus(&self.focus_handle, cx);
        }
        cx.notify();
    }

    /// Asks before deleting the entry at `path` to the trash.
    fn confirm_delete(&mut self, path: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(node) = self.open.as_ref().and_then(|open| open.tree.node(path)) else {
            return;
        };
        let folder = node.is_folder()
            || matches!(
                node.kind,
                NodeKind::Broken {
                    kind: EntryKind::Folder,
                    ..
                }
            );
        let title: SharedString = if folder {
            format!("Delete the folder “{}” and everything in it?", node.name).into()
        } else {
            format!("Delete “{}”?", node.name).into()
        };
        let path = path.to_owned();
        let this = cx.entity().downgrade();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let path = path.clone();
            let this = this.clone();
            alert
                .title(title.clone())
                .description("It goes to the trash, where you can restore it.")
                .button_props(
                    DialogButtonProps::default()
                        .ok_text("Delete")
                        .ok_variant(ButtonVariant::Danger)
                        .show_cancel(true),
                )
                .on_ok(move |_, _, cx| {
                    let path = path.clone();
                    let _ = this.update(cx, |this, cx| this.edit(Edit::Delete { path }, cx));
                    true
                })
        });
    }

    /// Edits the auth of the folder at `dir`, or of the collection (`""`), in
    /// a dialog. Returns the dialog's editor.
    pub(crate) fn edit_auth(
        &mut self,
        dir: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Entity<AuthEditor>> {
        let open = self.open.as_ref()?;
        let collection = &open.collection;
        let cli = Variables::default();
        let scope = Scope::new(collection, self.environment(cx), &cli).ok()?;
        let (owner, name, was, scope) = if dir.is_empty() {
            let file = &collection.file;
            (Owner::Collection, &file.name, &file.auth, scope)
        } else {
            let Some(Item::Folder(folder)) = collection.item(dir) else {
                return None;
            };
            let scope = scope.for_folder(dir)?;
            let name = folder.file.name.as_ref().unwrap_or(&folder.dir_name);
            (Owner::Folder, name, &folder.file.auth, scope)
        };
        let place = Arc::new(EditorPlace::new(&scope, collection));
        let title: SharedString = format!("Auth of “{name}”").into();
        let (was, dir) = (was.clone(), dir.to_owned());
        let editor = cx.new(|cx| AuthEditor::new(owner, was.clone(), place, window, cx));
        cx.subscribe(&editor, |this, _, secret: &SetSecret, cx| {
            this.edit(Edit::SetSecret(secret.clone()), cx);
        })
        .detach();
        let this = cx.entity().downgrade();
        let save: Submit = {
            let editor = editor.clone();
            Rc::new(move |_, cx| {
                let auth = editor.read(cx).auth().clone();
                if auth != was {
                    let edit = Edit::Auth {
                        dir: dir.clone(),
                        was: was.clone(),
                        auth,
                    };
                    let _ = this.update(cx, |this, cx| this.edit(edit, cx));
                }
                true
            })
        };
        let shown = editor.clone();
        window.open_dialog(cx, move |dialog, _, _| {
            let on_ok = save.clone();
            let on_click = save.clone();
            dialog
                .title(title.clone())
                .w(px(560.))
                .child(
                    div()
                        .debug_selector(|| "auth-dialog".into())
                        .child(shown.clone()),
                )
                .on_ok(move |_, window, cx| on_ok(window, cx))
                .footer(
                    DialogFooter::new()
                        .child(
                            Button::new("cancel-auth")
                                .label("Cancel")
                                .on_click(|_, window, cx| window.close_dialog(cx)),
                        )
                        .child(div().debug_selector(|| "save-auth".into()).child(
                            Button::new("save-auth").primary().label("Save").on_click(
                                move |_, window, cx| {
                                    if on_click(window, cx) {
                                        window.close_dialog(cx);
                                    }
                                },
                            ),
                        )),
                )
        });
        Some(editor)
    }

    /// Edits the environments in a dialog, with the active one on show.
    /// Returns what the dialog shows.
    pub(crate) fn edit_environments(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Entity<VariablesDialog>> {
        let drafts = Drafts::environments(self.collection()?, self.environment(cx));
        Some(VariablesDialog::open(
            "Environments".into(),
            drafts,
            window,
            cx,
        ))
    }

    /// Edits the variables of the folder at `dir`, or of the collection
    /// (`""`), in a dialog. Returns what the dialog shows.
    pub(crate) fn edit_variables(
        &mut self,
        dir: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Entity<VariablesDialog>> {
        let place = if dir.is_empty() {
            VariablesPlace::Collection
        } else {
            VariablesPlace::Folder(dir.to_owned())
        };
        let drafts = Drafts::of(self.collection()?, place)?;
        let title = format!("Variables of “{}”", drafts.selected()?.1.name);
        Some(VariablesDialog::open(title.into(), drafts, window, cx))
    }

    /// The selected entry's path, for the keys that act on it.
    fn selected_path(&self) -> Option<String> {
        Some(self.open.as_ref()?.tree.selected()?.path.clone())
    }

    /// The pointer moved during a drag: where the entry would go.
    fn drag_move(&mut self, event: &DragMoveEvent<DraggedEntry>, cx: &mut Context<Self>) {
        let position = event.event.position;
        let hint = if event.bounds.contains(&position) {
            let dragged = event.drag(cx).path.clone();
            self.hint_at(&dragged, position - event.bounds.origin, cx)
        } else {
            None
        };
        if self.drop_hint != hint {
            self.drop_hint = hint;
            cx.notify();
        }
    }

    /// Where `dragged` goes when dropped at `at`, from the list's top left.
    fn hint_at(&self, dragged: &str, at: Point<Pixels>, cx: &App) -> Option<DropHint> {
        let open = self.open.as_ref()?;
        let scrolled = self.scroll.0.borrow().base_handle.offset().y;
        let rows = ((at.y - scrolled) / row_height(cx)).max(0.);
        // Truncation is the row; the rest is how far down in it.
        let index = rows as usize;
        let fraction = rows - index as f32;
        match open.tree.row(index) {
            Some(row) => {
                let place = Place::at(row.node.is_folder(), fraction);
                let to = open
                    .tree
                    .destination(dragged, Some(&row.node.path), place)?;
                Some(DropHint {
                    target: Some(row.node.path.clone()),
                    place,
                    to,
                })
            }
            None => {
                let to = open.tree.destination(dragged, None, Place::After)?;
                Some(DropHint {
                    target: None,
                    place: Place::After,
                    to,
                })
            }
        }
    }

    fn drop_entry(&mut self, entry: &DraggedEntry, cx: &mut Context<Self>) {
        if let Some(hint) = self.drop_hint.take() {
            self.edit(
                Edit::Move {
                    path: entry.path.clone(),
                    to: hint.to,
                },
                cx,
            );
        }
        cx.notify();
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
        let this = cx.entity().downgrade();
        let theme = cx.theme();
        let height = row_height(cx);
        let last = open.tree.len().saturating_sub(1);
        range
            .filter_map(|index| open.tree.row(index).map(|row| (index, row)))
            .map(|(index, row)| {
                let node = row.node;
                let path = node.path.clone();
                let selector = format!("tree-{}", node.path);
                let renaming = self
                    .renaming
                    .as_ref()
                    .filter(|renaming| renaming.path == node.path);
                let name = match renaming {
                    Some(renaming) => div()
                        .flex_1()
                        .min_w_0()
                        .key_context(RENAME_CONTEXT)
                        .debug_selector(|| "rename-input".into())
                        .on_action(cx.listener(|this, _: &ConfirmRename, window, cx| {
                            this.finish_rename(true, true, window, cx);
                        }))
                        .on_action(cx.listener(|this, _: &CancelRename, window, cx| {
                            this.finish_rename(false, true, window, cx);
                        }))
                        .child(Input::new(&renaming.input).xsmall()),
                    None => div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .text_ellipsis()
                        .child(node.name.clone()),
                };
                // Where a drop would put the dragged entry, against this row.
                let hint = self.drop_hint.as_ref().and_then(|hint| match &hint.target {
                    Some(target) if *target == node.path => Some(hint.place),
                    None if index == last => Some(Place::After),
                    _ => None,
                });
                let line = |top: bool| {
                    div()
                        .absolute()
                        .left_0()
                        .right_0()
                        .h(px(2.))
                        .bg(theme.drag_border)
                        .map(|this| if top { this.top_0() } else { this.bottom_0() })
                };
                let broken = matches!(node.kind, NodeKind::Broken { .. });
                let item = div()
                    .id(("tree-row", index))
                    .debug_selector(move || selector)
                    .relative()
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
                    .when(hint == Some(Place::Into), |this| {
                        this.bg(theme.drag_border.opacity(0.18))
                    })
                    .when(hint == Some(Place::Before), |this| this.child(line(true)))
                    .when(hint == Some(Place::After), |this| this.child(line(false)))
                    .when(renaming.is_none(), |this| {
                        let path = path.clone();
                        this.on_click(cx.listener(move |this, event, window, cx| {
                            this.click(&path, event, window, cx);
                        }))
                    })
                    .on_mouse_down(MouseButton::Right, {
                        let path = path.clone();
                        cx.listener(move |this, _, _, cx| {
                            if let Some(open) = &mut this.open {
                                open.tree.select(&path);
                                cx.notify();
                            }
                        })
                    })
                    .when(!broken && renaming.is_none(), |this| {
                        let dragged = DraggedEntry {
                            path: path.clone(),
                            name: node.name.clone().into(),
                        };
                        this.on_drag(dragged, |dragged, _, _, cx| cx.new(|_| dragged.clone()))
                    });
                let item = match &node.kind {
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
                };
                let dir = match node.kind {
                    NodeKind::Folder => node.path.clone(),
                    _ => node.parent().unwrap_or("").to_owned(),
                };
                let this = this.clone();
                item.context_menu(move |menu, _, _| row_menu(menu, &this, &path, &dir, broken))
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
                .accessibility_label("Collection menu")
                .tooltip("New request or folder, the collection's settings, open a collection")
                .dropdown_menu(move |menu, _, _| {
                    let open = this.clone();
                    let environments = this.clone();
                    let mut menu = new_entry_items(menu, &this, "")
                        .separator()
                        .item(auth_item(&this, ""))
                        .item(variables_item(&this, ""))
                        .item(
                            PopupMenuItem::new("Environments…").on_click(move |_, window, cx| {
                                let _ = environments
                                    .update(cx, |this, cx| this.edit_environments(window, cx));
                            }),
                        )
                        .separator()
                        .item(
                            PopupMenuItem::new("Open folder…").on_click(move |_, _, cx| {
                                let _ = open.update(cx, |this, cx| this.prompt_open(cx));
                            }),
                        );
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

/// The height of a row of the tree.
fn row_height(cx: &App) -> Pixels {
    cx.theme().font_size * 1.8
}

/// "New request…" and "New folder…", in the folder at `dir`.
fn new_entry_items(menu: PopupMenu, view: &WeakEntity<CollectionView>, dir: &str) -> PopupMenu {
    let item = |label: &'static str, kind: EntryKind| {
        let view = view.clone();
        let dir = dir.to_owned();
        PopupMenuItem::new(label).on_click(move |_, window, cx| {
            let _ = view.update(cx, |view, cx| {
                view.prompt_new(kind, dir.clone(), window, cx)
            });
        })
    };
    menu.item(item("New request…", EntryKind::Request))
        .item(item("New folder…", EntryKind::Folder))
}

/// "Auth…", of the folder at `dir` or of the collection (`""`).
fn auth_item(view: &WeakEntity<CollectionView>, dir: &str) -> PopupMenuItem {
    let view = view.clone();
    let dir = dir.to_owned();
    PopupMenuItem::new("Auth…").on_click(move |_, window, cx| {
        let _ = view.update(cx, |view, cx| view.edit_auth(&dir, window, cx));
    })
}

/// "Variables…", of the folder at `dir` or of the collection (`""`).
fn variables_item(view: &WeakEntity<CollectionView>, dir: &str) -> PopupMenuItem {
    let view = view.clone();
    let dir = dir.to_owned();
    PopupMenuItem::new("Variables…").on_click(move |_, window, cx| {
        let _ = view.update(cx, |view, cx| view.edit_variables(&dir, window, cx));
    })
}

/// The context menu of the row of `path`, in the folder `dir` (its own for
/// a folder).
fn row_menu(
    menu: PopupMenu,
    view: &WeakEntity<CollectionView>,
    path: &str,
    dir: &str,
    broken: bool,
) -> PopupMenu {
    let delete = {
        let view = view.clone();
        let path = path.to_owned();
        PopupMenuItem::new("Delete…").on_click(move |_, window, cx| {
            let _ = view.update(cx, |view, cx| view.confirm_delete(&path, window, cx));
        })
    };
    if broken {
        return menu.item(delete);
    }
    let rename = {
        let view = view.clone();
        let path = path.to_owned();
        PopupMenuItem::new("Rename").on_click(move |_, window, cx| {
            let _ = view.update(cx, |view, cx| view.start_rename(&path, window, cx));
        })
    };
    let menu = new_entry_items(menu, view, dir);
    let menu = if dir == path {
        menu.separator()
            .item(auth_item(view, dir))
            .item(variables_item(view, dir))
    } else {
        menu
    };
    menu.separator().item(rename).item(delete)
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
        if !cx.has_active_drag() {
            self.drop_hint = None;
        }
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
            .on_action(cx.listener(|this, _: &RenameSelected, window, cx| {
                if let Some(path) = this.selected_path() {
                    this.start_rename(&path, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &DeleteSelected, window, cx| {
                if let Some(path) = this.selected_path() {
                    this.confirm_delete(&path, window, cx);
                }
            }))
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
            div()
                .id("tree-drop")
                .debug_selector(|| "tree-drop".into())
                .flex_1()
                .min_h_0()
                .on_drag_move(
                    cx.listener(|this, event: &DragMoveEvent<DraggedEntry>, _, cx| {
                        this.drag_move(event, cx);
                    }),
                )
                .on_drop(cx.listener(|this, entry: &DraggedEntry, _, cx| {
                    this.drop_entry(entry, cx);
                }))
                .child(
                    uniform_list(
                        "tree-rows",
                        rows,
                        cx.processor(|this, range, _, cx| this.render_rows(range, cx)),
                    )
                    .track_scroll(&self.scroll)
                    .size_full(),
                ),
        )
    }
}
