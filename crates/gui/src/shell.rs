//! The window: title bar, sidebar, and the open requests as tabs.
//!
//! The shell owns the tabs (`kerux_core::view::tabs`), the dividers and the
//! theme, and tells the [`Store`] what to keep for the next run. A tab that
//! shows a request of the collection is linked to its file: when the
//! collection loads again, the tab follows the file, or keeps its edits and
//! says why.

use std::collections::BTreeMap;
use std::sync::Arc;

use gpui_kit::component::{
    ActiveTheme as _, Icon, IconName, Selectable as _, Sizable as _, TitleBar,
    button::{Button, ButtonVariants as _},
    menu::DropdownMenu as _,
    tab::{Tab, TabBar},
    tooltip::Tooltip,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    Anchor, App, AppContext as _, Context, DragMoveEvent, Entity, FocusHandle, Focusable,
    FontWeight, InteractiveElement as _, IntoElement, ParentElement as _, Render, ScrollHandle,
    SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, px,
    relative,
};
use kerux_core::app::{Draft, FONT_SIZES, Settings, ThemeChoice};
use kerux_core::model::{Item, Request, Variables};
use kerux_core::vars::Scope;
use kerux_core::view::auth::EditorPlace;
use kerux_core::view::editor;
use kerux_core::view::tabs::{DiskFlag, Linked, Tabs, draft_title};
use kerux_core::{CookieJar, SendPlace};

use crate::auth_editor::SetSecret;
use crate::collection_view::{CollectionEvent, CollectionView, Edit, Edited, Preload, Services};
use crate::environment_picker::EnvironmentPicker;
use crate::request_view::NotRecorded;
use crate::sender::Sender;
use crate::split::{DragSidebar, Layout, sidebar_handle};
use crate::store::{Loaded, SaveFailed, Store};
use crate::{
    Cancel, CloseTab, DarkTheme, FocusUrl, LargerText, LightTheme, NewRequest, NewTab,
    OpenCollection, RequestView, SaveRequest, Send, SmallerText, SwitchEnvironment, SystemTheme,
    bench, theme,
};

/// Key context of the window, for key bindings.
pub(crate) const KEY_CONTEXT: &str = "Shell";

/// What the sidebar shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Panel {
    Collection,
    History,
}

/// An open request, with what ties it to the window.
struct OpenTab {
    view: Entity<RequestView>,
    /// The request of the collection it shows; `None` for a draft.
    linked: Option<Linked>,
    /// Its title and the saved state follow the method and the URL, and a
    /// secret given in it goes to the keychain. A history that fails is told
    /// once.
    _subscriptions: [Subscription; 3],
}

/// The window's content.
pub struct Shell {
    focus_handle: FocusHandle,
    sender: Sender,
    /// The cookies of each collection opened, by its `id`, for the session
    /// (Q20).
    cookies: BTreeMap<String, CookieJar>,
    /// Where requests are sent from with no collection open.
    no_collection: SendPlace,
    store: Entity<Store>,
    layout: Entity<Layout>,
    collection_view: Entity<CollectionView>,
    environments: Entity<EnvironmentPicker>,
    /// The collection folder the tabs' links are paths of.
    links_folder: Option<String>,
    tabs: Tabs<OpenTab>,
    tab_scroll: ScrollHandle,
    panel: Panel,
    /// A problem to tell the user about, until it is dismissed.
    notice: Option<SharedString>,
    /// The last reason a request was not recorded, already told.
    not_recorded: Option<String>,
    _subscriptions: Vec<Subscription>,
}

impl Shell {
    pub(crate) fn new(
        sender: Sender,
        services: Services,
        loaded: Loaded,
        preload: Option<Preload>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let notice = loaded.error.clone().map(SharedString::from);
        let store = Store::new(loaded, cx);
        let state = store.read(cx).state().clone();
        let layout = cx.new(|_| Layout::new(&state));
        let collection_view = cx.new(|cx| CollectionView::new(services, store.clone(), cx));

        let environments = cx.new(|cx| EnvironmentPicker::new(collection_view.clone(), cx));

        let open = state
            .tabs
            .iter()
            .map(|draft| {
                // Links are paths in the last collection.
                let linked = draft
                    .request
                    .as_deref()
                    .filter(|_| state.last_collection.is_some())
                    .map(Linked::restored);
                let name = linked.as_ref().map_or("", |linked| linked.name.as_str());
                let request = draft.to_request(name);
                open_tab(sender.clone(), &layout, request, linked, window, cx)
            })
            .collect();
        let tabs = Tabs::restore(open, state.active_tab)
            .unwrap_or_else(|| Tabs::new(blank_tab(sender.clone(), &layout, window, cx)));

        let subscriptions = vec![
            cx.observe_window_appearance(window, |this, window, cx| this.apply_theme(window, cx)),
            cx.observe(&layout, |this, _, cx| this.changed(cx)),
            cx.subscribe(&store, |this, _, SaveFailed(why), cx| {
                this.notice = Some(why.clone().into());
                cx.notify();
            }),
            cx.subscribe_in(&collection_view, window, Self::on_collection),
        ];
        bench::reopening(state.last_collection.is_some());
        if let Some(folder) = state.last_collection.clone() {
            collection_view.update(cx, |view, cx| view.reopen(folder, preload, cx));
        }
        let this = Self {
            focus_handle: cx.focus_handle(),
            sender,
            cookies: BTreeMap::new(),
            no_collection: SendPlace::default(),
            store,
            layout,
            collection_view,
            environments,
            links_folder: state.last_collection.clone(),
            tabs,
            tab_scroll: ScrollHandle::new(),
            panel: Panel::Collection,
            notice,
            not_recorded: None,
            _subscriptions: subscriptions,
        };
        this.apply_theme(window, cx);
        this.focus_active(window, cx);
        this
    }

    /// The request of the active tab.
    pub(crate) fn active(&self) -> &Entity<RequestView> {
        &self.tabs.active().view
    }

    /// The sidebar's collection panel.
    pub(crate) fn collection_view(&self) -> &Entity<CollectionView> {
        &self.collection_view
    }

    fn on_collection(
        &mut self,
        _: &Entity<CollectionView>,
        event: &CollectionEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            CollectionEvent::Loaded { folder, reloaded } => {
                if !reloaded {
                    self.store.update(cx, |store, cx| {
                        store.update(|_, state| state.opened(folder), cx);
                    });
                }
                if self.links_folder.as_ref() != Some(folder) {
                    self.unlink_tabs(window, cx);
                    self.links_folder = Some(folder.clone());
                }
                self.reload_tabs(window, cx);
            }
            CollectionEvent::Failed(why) => {
                // The tabs of a collection that did not reopen are drafts.
                if self.collection_view.read(cx).folder().is_none() {
                    for tab in self.tabs.items_mut() {
                        tab.linked = None;
                    }
                    self.links_folder = None;
                    self.changed(cx);
                }
                self.notice = Some(why.clone().into());
                cx.notify();
            }
            CollectionEvent::OpenRequest { path, focus } => {
                self.open_request(path, *focus, window, cx);
            }
            CollectionEvent::Edited(edited) => self.on_edited(edited, window, cx),
            CollectionEvent::EnvironmentChosen => self.update_places(window, cx),
        }
    }

    /// An edit of the tree is done: the tabs of its requests follow it.
    fn on_edited(&mut self, edited: &Edited, window: &mut Window, cx: &mut Context<Self>) {
        match edited {
            Edited::Moved { from, to, before } => {
                if let Some(after) = self.collection_view.read(cx).collection() {
                    for tab in self.tabs.items_mut() {
                        if let Some(linked) = &mut tab.linked {
                            linked.moved(from, to, before, after);
                        }
                    }
                }
            }
            // Its tabs without edits close; the others become drafts.
            Edited::Deleted { path } => {
                for index in (0..self.tabs.items().len()).rev() {
                    let tab = &self.tabs.items()[index];
                    let Some(linked) = tab.linked.as_ref().filter(|linked| linked.is_in(path))
                    else {
                        continue;
                    };
                    if linked.is_edited(tab.view.read(cx).request()) {
                        self.tabs.items_mut()[index].linked = None;
                    } else {
                        self.close_tab(index, window, cx);
                    }
                }
            }
            Edited::Saved { path, sent } => self.saved(path, sent, window, cx),
            Edited::NewRequest { .. }
            | Edited::Variables(_)
            | Edited::NewEnvironment(_)
            | Edited::Other => {}
        }
        self.reload_tabs(window, cx);
        match edited {
            Edited::NewRequest {
                path,
                from_tab: true,
            } => self.link_active(path, window, cx),
            Edited::NewRequest { path, .. } => self.open_request(path, true, window, cx),
            _ => {}
        }
    }

    /// The request at `path` was saved as its tab sent it: the tab shows the
    /// file, which has a secret's name where a credential was typed.
    fn saved(&mut self, path: &str, sent: &Request, window: &mut Window, cx: &mut Context<Self>) {
        let mut replace = None;
        if let Some(Item::Request(entry)) = self
            .collection_view
            .read(cx)
            .collection()
            .and_then(|collection| collection.item(path))
        {
            for tab in self.tabs.items_mut() {
                if let Some(linked) = tab.linked.as_mut().filter(|linked| linked.path == path) {
                    let shown = linked.saved_as(sent, entry, tab.view.read(cx).request());
                    replace = shown.map(|request| (tab.view.clone(), request));
                }
            }
        }
        if let Some((view, request)) = replace {
            view.update(cx, |view, cx| view.set_request(request, window, cx));
        }
    }

    /// The active tab's request was saved as a new one at `path`: the tab
    /// shows it from now on.
    fn link_active(&mut self, path: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Item::Request(entry)) = self
            .collection_view
            .read(cx)
            .collection()
            .and_then(|collection| collection.item(path))
        else {
            return;
        };
        let index = self.tabs.active_index();
        let tab = &mut self.tabs.items_mut()[index];
        if tab.linked.is_some() {
            return;
        }
        let linked = Linked::new(path, entry);
        let request = entry.request.clone();
        tab.linked = Some(linked);
        let view = tab.view.clone();
        view.update(cx, |view, cx| view.set_request(request, window, cx));
        self.update_places(window, cx);
        self.changed(cx);
    }

    /// Mod+S: saves the active tab's request to its file. An unsaved tab is
    /// saved as a new request of the collection, after asking its name.
    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let tab = self.tabs.active();
        let request = editor::for_saving(tab.view.read(cx).request().clone());
        let open = self.collection_view.read(cx).folder().map(str::to_owned);
        match &tab.linked {
            Some(linked) => {
                if open.is_none() || open != self.links_folder || linked.saved().is_none() {
                    return;
                }
                if !linked.is_edited(&request) {
                    return;
                }
                let edit = Edit::Save {
                    path: linked.path.clone(),
                    // The tree renames requests; the tab may not know yet.
                    request: Box::new(Request {
                        name: linked.name.clone(),
                        ..request
                    }),
                };
                self.collection_view
                    .update(cx, |view, cx| view.edit(edit, cx));
            }
            None => {
                let asked = self
                    .collection_view
                    .update(cx, |view, cx| view.save_new(request, window, cx));
                if !asked {
                    self.notice = Some("Open a collection to save this request in it.".into());
                    cx.notify();
                }
            }
        }
    }

    /// Mod+N: a request in the collection, or a tab without one.
    fn new_request(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let made = self
            .collection_view
            .update(cx, |view, cx| view.new_request(window, cx));
        if !made {
            self.new_tab(window, cx);
        }
    }

    /// Another collection opened: the tabs of the one before that have no
    /// edits close, and the others become drafts.
    fn unlink_tabs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for index in (0..self.tabs.items().len()).rev() {
            let tab = &self.tabs.items()[index];
            let Some(linked) = &tab.linked else { continue };
            if linked.is_edited(tab.view.read(cx).request()) {
                self.tabs.items_mut()[index].linked = None;
            } else {
                self.close_tab(index, window, cx);
            }
        }
    }

    /// The collection loaded: each linked tab follows its file, or keeps its
    /// edits and is flagged.
    fn reload_tabs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut replace = Vec::new();
        if let Some(collection) = self.collection_view.read(cx).collection() {
            for tab in self.tabs.items_mut() {
                let Some(linked) = &mut tab.linked else {
                    continue;
                };
                if let Some(request) = linked.reload(collection, tab.view.read(cx).request()) {
                    replace.push((tab.view.clone(), request));
                }
            }
        }
        for (view, request) in replace {
            view.update(cx, |view, cx| view.set_request(request, window, cx));
        }
        self.update_places(window, cx);
        self.changed(cx);
    }

    /// Tells each tab the collection's folder, which picked files are
    /// relative to, and which variables resolve where its request is with the
    /// active environment, and the auth it inherits: in its folders for a
    /// linked tab, at the collection's top level for the others. What
    /// sending needs of the collection goes with them.
    fn update_places(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let cli = Variables::default();
        let mut updates = Vec::new();
        let cookies = self
            .collection_view
            .read(cx)
            .collection()
            .map(|collection| collection.file.id.to_string())
            .map(|id| self.cookies.entry(id).or_default().clone())
            .unwrap_or_default();
        {
            let collection =
                self.collection_view.read(cx).collection().filter(|_| {
                    self.collection_view.read(cx).folder() == self.links_folder.as_deref()
                });
            let scoped = collection.and_then(|collection| {
                let environment = self.collection_view.read(cx).environment(cx);
                Some((Scope::new(collection, environment, &cli).ok()?, collection))
            });
            let top = Arc::new(
                scoped
                    .as_ref()
                    .map(|(scope, collection)| EditorPlace::new(scope, collection))
                    .unwrap_or_default(),
            );
            for tab in self.tabs.items() {
                let place = match (&scoped, &tab.linked) {
                    (Some((scope, collection)), Some(linked)) => scope
                        .for_request(&linked.path)
                        .map(|(scope, _)| Arc::new(EditorPlace::new(&scope, collection)))
                        .unwrap_or_else(|| top.clone()),
                    _ => top.clone(),
                };
                let send_place = match collection {
                    Some(collection) => SendPlace::new(
                        collection,
                        tab.linked.as_ref().map(|linked| linked.path.as_str()),
                        self.collection_view.read(cx).chosen_environment(cx),
                        cookies.clone(),
                    ),
                    None => self.no_collection.clone(),
                };
                updates.push((tab.view.clone(), place, send_place));
            }
        }
        let root = self
            .collection_view
            .read(cx)
            .folder()
            .map(std::path::PathBuf::from);
        for (view, place, send_place) in updates {
            view.update(cx, |view, cx| {
                view.set_send_place(send_place);
                view.set_place(place, window, cx);
                view.set_root(root.clone());
            });
        }
    }

    /// Shows the request at `path` of the collection: in its tab if it has
    /// one, else in a new tab, or in the active one if that is blank.
    /// `focus` puts the focus on its URL; otherwise it stays where it is.
    pub(crate) fn open_request(
        &mut self,
        path: &str,
        focus: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let open = self.tabs.items().iter().position(|tab| {
            tab.linked
                .as_ref()
                .is_some_and(|linked| linked.path == path)
        });
        let focused = window.focused(cx);
        if let Some(index) = open {
            self.tabs.activate(index);
        } else {
            let Some(Item::Request(entry)) = self
                .collection_view
                .read(cx)
                .collection()
                .and_then(|collection| collection.item(path))
            else {
                return;
            };
            let linked = Linked::new(path, entry);
            let request = entry.request.clone();
            let tab = open_tab(
                self.sender.clone(),
                &self.layout,
                request,
                Some(linked),
                window,
                cx,
            );
            let active = self.tabs.active();
            let blank = active.linked.is_none() && active.view.read(cx).url(cx).is_empty();
            if blank {
                let index = self.tabs.active_index();
                if let Some(closed) = self.tabs.replace(index, tab) {
                    closed.view.update(cx, |view, cx| view.cancel(cx));
                }
            } else {
                self.tabs.open(tab);
            }
        }
        self.update_places(window, cx);
        self.switched(window, cx);
        if !focus && let Some(focused) = focused {
            window.focus(&focused, cx);
        }
    }

    fn focus_active(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.active()
            .clone()
            .update(cx, |view, cx| view.focus_url(window, cx));
    }

    /// The tabs or the dividers changed: draws them and keeps them.
    fn changed(&mut self, cx: &mut Context<Self>) {
        let drafts = self
            .tabs
            .items()
            .iter()
            .map(|tab| Draft {
                request: tab.linked.as_ref().map(|linked| linked.path.clone()),
                ..tab.view.read(cx).draft()
            })
            .collect();
        let active = self.tabs.active_index();
        let (sidebar_width, editor_ratio) = {
            let layout = self.layout.read(cx);
            (layout.sidebar_width, layout.editor_ratio)
        };
        self.store.update(cx, |store, cx| {
            store.update(
                |_, state| {
                    state.tabs = drafts;
                    state.active_tab = active;
                    state.sidebar_width = sidebar_width;
                    state.editor_ratio = editor_ratio;
                },
                cx,
            );
        });
        cx.notify();
    }

    /// The active tab changed: shows it, with the focus on its URL.
    fn switched(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.tab_scroll.scroll_to_item(self.tabs.active_index());
        self.focus_active(window, cx);
        self.changed(cx);
    }

    pub(crate) fn new_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let tab = blank_tab(self.sender.clone(), &self.layout, window, cx);
        self.tabs.open(tab);
        self.update_places(window, cx);
        self.switched(window, cx);
    }

    pub(crate) fn activate_tab(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.tabs.activate(index) {
            self.switched(window, cx);
        }
    }

    /// Closes a tab. Its request in flight is cancelled with it.
    fn close_tab(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let blank = || blank_tab(self.sender.clone(), &self.layout, window, cx);
        if let Some(closed) = self.tabs.close(index, blank) {
            closed.view.update(cx, |view, cx| view.cancel(cx));
            self.switched(window, cx);
        }
    }

    pub(crate) fn show_panel(&mut self, panel: Panel, cx: &mut Context<Self>) {
        self.panel = panel;
        cx.notify();
    }

    fn apply_theme(&self, window: &Window, cx: &mut Context<Self>) {
        let settings = self.store.read(cx).settings().clone();
        theme::apply(&settings, window.appearance(), cx);
    }

    /// Changes the settings, applies them and saves them.
    pub(crate) fn change_settings(
        &mut self,
        change: impl FnOnce(&mut Settings),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.store.update(cx, |store, cx| {
            store.update(|settings, _| change(settings), cx);
        });
        self.apply_theme(window, cx);
    }

    fn change_font_size(&mut self, by: i16, window: &mut Window, cx: &mut Context<Self>) {
        self.change_settings(
            |settings| {
                settings.font_size = settings
                    .effective_font_size()
                    .saturating_add_signed(by)
                    .clamp(*FONT_SIZES.start(), *FONT_SIZES.end());
            },
            window,
            cx,
        );
    }

    fn render_title_bar(&self, cx: &Context<Self>) -> impl IntoElement {
        let context = self.focus_handle.clone();
        let theme = self.store.read(cx).settings().theme;
        TitleBar::new()
            .child(div().font_weight(FontWeight::SEMIBOLD).child("Kerux"))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .pr_2()
                    .child(self.environments.clone())
                    .child(
                        Button::new("settings")
                            .ghost()
                            .small()
                            .icon(IconName::Settings)
                            .accessibility_label("Settings")
                            .tooltip("Settings")
                            .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
                                let of = |choice| theme == choice;
                                menu.action_context(context.clone())
                                    .label("Theme")
                                    .menu_with_check(
                                        "System",
                                        of(ThemeChoice::System),
                                        Box::new(SystemTheme),
                                    )
                                    .menu_with_check(
                                        "Light",
                                        of(ThemeChoice::Light),
                                        Box::new(LightTheme),
                                    )
                                    .menu_with_check(
                                        "Dark",
                                        of(ThemeChoice::Dark),
                                        Box::new(DarkTheme),
                                    )
                                    .separator()
                                    .menu("Larger text", Box::new(LargerText))
                                    .menu("Smaller text", Box::new(SmallerText))
                            }),
                    ),
            )
    }

    fn render_notice(&self, why: &SharedString, cx: &Context<Self>) -> impl IntoElement {
        div()
            .debug_selector(|| "notice".into())
            .flex()
            .flex_none()
            .items_center()
            .justify_between()
            .gap_2()
            .px_3()
            .py_1()
            .bg(cx.theme().danger)
            .text_color(cx.theme().danger_foreground)
            .child(div().flex_1().min_w_0().child(why.clone()))
            .child(
                Button::new("dismiss-notice")
                    .small()
                    .label("Dismiss")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.notice = None;
                        cx.notify();
                    })),
            )
    }

    fn render_sidebar(&self, cx: &Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let button = |id: &'static str, label: &'static str, panel| {
            div().debug_selector(move || id.into()).child(
                Button::new(id)
                    .ghost()
                    .small()
                    .label(label)
                    .selected(self.panel == panel)
                    .on_click(cx.listener(move |this, _, _, cx| this.show_panel(panel, cx))),
            )
        };
        let panel = match self.panel {
            Panel::Collection => self.collection_view.clone().into_any_element(),
            Panel::History => div()
                .px_4()
                .py_2()
                .text_color(theme.muted_foreground)
                .child("The history is empty.")
                .into_any_element(),
        };
        div()
            .flex()
            .flex_col()
            .flex_none()
            .h_full()
            .w(px(self.layout.read(cx).sidebar_width))
            .bg(theme.sidebar)
            .text_color(theme.sidebar_foreground)
            .child(
                div()
                    .flex()
                    .flex_none()
                    .gap_1()
                    .p_2()
                    .child(button("panel-collection", "Collection", Panel::Collection))
                    .child(button("panel-history", "History", Panel::History)),
            )
            .child(panel)
    }

    fn render_tab(&self, index: usize, cx: &Context<Self>) -> Tab {
        let tab = &self.tabs.items()[index];
        let draft = tab.view.read(cx).draft();
        let title = match (&tab.linked, draft_title(&draft.url)) {
            (Some(linked), _) => linked.name.clone(),
            (None, title) if title.is_empty() => "New request".to_owned(),
            (None, title) => title,
        };
        let edited = tab
            .linked
            .as_ref()
            .is_some_and(|linked| linked.is_edited(tab.view.read(cx).request()));
        let flag = tab.linked.as_ref().and_then(Linked::flag).map(|flag| {
            let why: SharedString = match flag {
                DiskFlag::Changed => "The file changed on disk; your edits are kept.".into(),
                DiskFlag::Removed => "The file is no longer on disk.".into(),
                DiskFlag::Broken(why) => format!("The file no longer loads: {why}").into(),
            };
            div()
                .id(("tab-flag", index))
                .debug_selector(move || format!("tab-flag-{index}"))
                .text_color(cx.theme().warning)
                .child(Icon::new(IconName::TriangleAlert).xsmall())
                .tooltip(move |window, cx| Tooltip::new(why.clone()).build(window, cx))
        });
        let suffix = div()
            .flex()
            .items_center()
            .children(flag)
            .when(edited, |this| {
                this.child(
                    div()
                        .debug_selector(move || format!("tab-edited-{index}"))
                        .px_1()
                        .text_color(cx.theme().muted_foreground)
                        .child("•"),
                )
            });
        Tab::new()
            .label(title)
            .prefix(
                div()
                    .debug_selector(move || format!("tab-{index}"))
                    .pl_3()
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme::method_color(&draft.method, cx))
                    .child(draft.method),
            )
            .suffix(
                suffix.child(
                    div()
                        .debug_selector(move || format!("close-tab-{index}"))
                        .pr_1()
                        .child(
                            Button::new(("close-tab", index))
                                .ghost()
                                .xsmall()
                                .icon(IconName::Close)
                                .accessibility_label("Close tab")
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    // Not a click on the tab too.
                                    cx.stop_propagation();
                                    this.close_tab(index, window, cx);
                                })),
                        ),
                ),
            )
    }

    fn render_tabs(&self, cx: &Context<Self>) -> impl IntoElement {
        TabBar::new("tabs")
            .track_scroll(&self.tab_scroll)
            .max_width(px(240.))
            .selected_index(self.tabs.active_index())
            .on_click(cx.listener(|this, index: &usize, window, cx| {
                this.activate_tab(*index, window, cx);
            }))
            .children((0..self.tabs.items().len()).map(|index| self.render_tab(index, cx)))
            .suffix(
                div().debug_selector(|| "new-tab".into()).px_1().child(
                    Button::new("new-tab")
                        .ghost()
                        .small()
                        .icon(IconName::Plus)
                        .accessibility_label("New tab")
                        .tooltip("New tab")
                        .on_click(cx.listener(|this, _, window, cx| this.new_tab(window, cx))),
                ),
            )
    }
}

/// A tab that shows `request`, linked to its file or not.
fn open_tab(
    sender: Sender,
    layout: &Entity<Layout>,
    request: Request,
    linked: Option<Linked>,
    window: &mut Window,
    cx: &mut Context<Shell>,
) -> OpenTab {
    let view = cx.new(|cx| RequestView::new(sender, layout.clone(), request, window, cx));
    OpenTab {
        _subscriptions: [
            cx.observe(&view, |this, _, cx| this.changed(cx)),
            cx.subscribe(&view, |this, _, secret: &SetSecret, cx| {
                let edit = Edit::SetSecret(secret.clone());
                this.collection_view
                    .update(cx, |view, cx| view.edit(edit, cx));
            }),
            cx.subscribe(&view, |this, _, NotRecorded(why), cx| {
                // Once: every request would fail the same way.
                if this.not_recorded.as_ref() != Some(why) {
                    this.not_recorded = Some(why.clone());
                    this.notice = Some(format!("The request is not in the history: {why}").into());
                    cx.notify();
                }
            }),
        ],
        linked,
        view,
    }
}

/// A tab with an empty request, in no collection.
fn blank_tab(
    sender: Sender,
    layout: &Entity<Layout>,
    window: &mut Window,
    cx: &mut Context<Shell>,
) -> OpenTab {
    let request = Draft::default().to_request("");
    open_tab(sender, layout, request, None, window, cx)
}

impl Focusable for Shell {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for Shell {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        bench::frame_begin();
        let sidebar_width = self.layout.read(cx).sidebar_width;
        let body = div()
            .relative()
            .flex()
            .flex_1()
            .min_h_0()
            .on_drag_move(
                cx.listener(|this, event: &DragMoveEvent<DragSidebar>, _, cx| {
                    let width = event.event.position.x - event.bounds.left();
                    this.layout
                        .update(cx, |layout, cx| layout.drag_sidebar(width.as_f32(), cx));
                }),
            )
            .child(self.render_sidebar(cx))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .child(self.render_tabs(cx))
                    .child(div().flex_1().min_h_0().child(self.active().clone())),
            )
            .child(sidebar_handle(cx).left(px(sidebar_width)));

        div()
            .id("shell")
            .key_context(KEY_CONTEXT)
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(|this, _: &NewTab, window, cx| this.new_tab(window, cx)))
            .on_action(cx.listener(|this, _: &NewRequest, window, cx| {
                this.new_request(window, cx);
            }))
            // With the focus outside the request: in the tree.
            .on_action(cx.listener(|this, _: &Send, _, cx| {
                this.active().clone().update(cx, |view, cx| view.send(cx));
            }))
            .on_action(cx.listener(|this, _: &Cancel, _, cx| {
                let view = this.active().clone();
                if !view.update(cx, |view, cx| view.cancel(cx)) {
                    cx.propagate();
                }
            }))
            .on_action(cx.listener(|this, _: &SaveRequest, window, cx| {
                this.save(window, cx);
            }))
            .on_action(cx.listener(|this, _: &FocusUrl, window, cx| {
                this.focus_active(window, cx);
            }))
            .on_action(cx.listener(|this, _: &SwitchEnvironment, window, cx| {
                this.environments
                    .update(cx, |picker, cx| picker.toggle(window, cx));
            }))
            .on_action(cx.listener(|this, _: &OpenCollection, _, cx| {
                this.collection_view
                    .update(cx, |view, cx| view.prompt_open(cx));
            }))
            .on_action(cx.listener(|this, _: &CloseTab, window, cx| {
                this.close_tab(this.tabs.active_index(), window, cx);
            }))
            .on_action(cx.listener(|this, _: &SystemTheme, window, cx| {
                this.change_settings(|s| s.theme = ThemeChoice::System, window, cx);
            }))
            .on_action(cx.listener(|this, _: &LightTheme, window, cx| {
                this.change_settings(|s| s.theme = ThemeChoice::Light, window, cx);
            }))
            .on_action(cx.listener(|this, _: &DarkTheme, window, cx| {
                this.change_settings(|s| s.theme = ThemeChoice::Dark, window, cx);
            }))
            .on_action(cx.listener(|this, _: &LargerText, window, cx| {
                this.change_font_size(1, window, cx);
            }))
            .on_action(cx.listener(|this, _: &SmallerText, window, cx| {
                this.change_font_size(-1, window, cx);
            }))
            .flex()
            .flex_col()
            .size_full()
            .line_height(relative(1.4))
            .text_size(cx.theme().font_size)
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(self.render_title_bar(cx))
            .when_some(self.notice.clone(), |this, why| {
                this.child(self.render_notice(&why, cx))
            })
            .child(body)
            .when(bench::enabled(), |this| {
                let active = self.active().read(cx);
                this.child(bench::frame_end(
                    active.url_focus(cx),
                    active.state().name(),
                ))
            })
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};
    use std::time::{Duration, Instant};

    use gpui_kit::component::Root;
    use gpui_kit::{
        Modifiers, MouseButton, Pixels, Point, TestAppContext, VisualTestContext, point,
    };
    use kerux_core::app::State;
    use kerux_core::history::{Entry, Filter};
    use kerux_core::model::{Auth, Sensitive};
    use kerux_core::vars::{Keychain, KeychainError, SecretKey};
    use kerux_core::view::auth::{Field, Kind as AuthKind};
    use kerux_core::view::body::Kind;
    use kerux_core::view::tree::NodeKind;
    use kerux_core::{
        History as _, HttpClient, HttpErrorKind, PreparedRequest, RequestHandle, Trash,
    };
    use kerux_storage::{AppFiles, FolderStorage, SqliteHistory};

    use gpui_kit::component::input::InputState;

    use super::*;
    use crate::auth_editor::AuthEditor;
    use crate::request_view::ResponseTab;
    use crate::sender::Recorder;
    use crate::variables_dialog::VariablesDialog;
    use crate::{METHODS, RequestState, keymap};

    /// For the tests that send nothing.
    struct NoClient;

    impl HttpClient for NoClient {
        fn send(&self, _: PreparedRequest) -> RequestHandle {
            unreachable!("nothing is sent")
        }
    }

    /// The OS trash of the tests: the `trash` folder next to the config.
    struct TestTrash(PathBuf);

    impl Trash for TestTrash {
        fn remove(&self, path: &Path) -> std::io::Result<()> {
            std::fs::create_dir_all(&self.0)?;
            std::fs::rename(path, self.0.join(path.file_name().unwrap()))
        }
    }

    /// The OS keychain of the tests: `environment/name` and the value.
    #[derive(Default)]
    struct TestKeychain(std::sync::Mutex<std::collections::BTreeMap<String, Sensitive>>);

    /// A value that [`TestKeychain`] does not take.
    const REFUSED: &str = "refused";

    impl TestKeychain {
        fn entry(key: &SecretKey<'_>) -> String {
            format!("{}/{}", key.environment.unwrap_or_default(), key.name)
        }

        fn all(&self) -> Vec<(String, String)> {
            let entries = self.0.lock().unwrap();
            entries
                .iter()
                .map(|(entry, value)| (entry.clone(), value.expose().to_owned()))
                .collect()
        }
    }

    impl Keychain for TestKeychain {
        fn get(&self, key: &SecretKey<'_>) -> Result<Option<Sensitive>, KeychainError> {
            Ok(self.0.lock().unwrap().get(&Self::entry(key)).cloned())
        }

        fn set(&self, key: &SecretKey<'_>, value: &Sensitive) -> Result<(), KeychainError> {
            if value.expose() == REFUSED {
                return Err(KeychainError::new("it is locked"));
            }
            let mut entries = self.0.lock().unwrap();
            entries.insert(Self::entry(key), value.clone());
            Ok(())
        }

        fn delete(&self, key: &SecretKey<'_>) -> Result<bool, KeychainError> {
            Ok(self.0.lock().unwrap().remove(&Self::entry(key)).is_some())
        }
    }

    /// An empty config folder.
    fn scratch(test: &str) -> PathBuf {
        let dir = std::env::temp_dir()
            .join("kerux-gui-shell")
            .join(format!("{test}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Opens a window that keeps its files in `dir`, as a start of the app
    /// does.
    fn open<'a>(
        dir: &Path,
        cx: &'a mut TestAppContext,
    ) -> (Entity<Shell>, &'a mut VisualTestContext) {
        open_with(dir, Arc::new(TestKeychain::default()), cx)
    }

    fn open_with<'a>(
        dir: &Path,
        keychain: Arc<TestKeychain>,
        cx: &'a mut TestAppContext,
    ) -> (Entity<Shell>, &'a mut VisualTestContext) {
        let sender = Sender::new(Arc::new(NoClient), keychain.clone(), Recorder::default());
        open_sending(dir, sender, keychain, cx)
    }

    fn open_sending<'a>(
        dir: &Path,
        sender: Sender,
        keychain: Arc<TestKeychain>,
        cx: &'a mut TestAppContext,
    ) -> (Entity<Shell>, &'a mut VisualTestContext) {
        cx.update(crate::init);
        let loaded = Store::load(Some(AppFiles::new(dir)));
        let services = Services {
            storage: Arc::new(FolderStorage),
            trash: Arc::new(TestTrash(dir.join("trash"))),
            keychain,
        };
        let mut shell = None;
        let (_root, cx) = cx.add_window_view(|window, cx| {
            let view = cx.new(|cx| Shell::new(sender, services, loaded, None, window, cx));
            shell = Some(view.clone());
            Root::new(view, window, cx)
        });
        cx.run_until_parked();
        (shell.unwrap(), cx)
    }

    /// GPUI looks selectors up as `&'static str`; the tests build some.
    fn bounds(selector: &str, cx: &mut VisualTestContext) -> Option<gpui_kit::Bounds<Pixels>> {
        cx.debug_bounds(Box::leak(selector.to_owned().into_boxed_str()))
    }

    fn center(selector: &str, cx: &mut VisualTestContext) -> Point<Pixels> {
        bounds(selector, cx)
            .unwrap_or_else(|| panic!("{selector} was not rendered"))
            .center()
    }

    fn click(selector: &str, cx: &mut VisualTestContext) {
        let at = center(selector, cx);
        cx.simulate_click(at, Modifiers::default());
        cx.run_until_parked();
    }

    fn drag(selector: &'static str, by: Point<Pixels>, cx: &mut VisualTestContext) {
        let from = center(selector, cx);
        let none = Modifiers::default();
        cx.simulate_mouse_down(from, MouseButton::Left, none);
        // The first move starts the drag; the next ones move the divider.
        cx.simulate_mouse_move(from + by / 2., MouseButton::Left, none);
        cx.simulate_mouse_move(from + by, MouseButton::Left, none);
        cx.simulate_mouse_up(from + by, MouseButton::Left, none);
        cx.run_until_parked();
    }

    /// The URLs of the open tabs and the index of the active one.
    fn tabs(shell: &Entity<Shell>, cx: &mut VisualTestContext) -> (Vec<String>, usize) {
        cx.update(|_, cx| {
            let shell = shell.read(cx);
            let urls = shell
                .tabs
                .items()
                .iter()
                .map(|tab| tab.view.read(cx).url(cx).to_string())
                .collect();
            (urls, shell.tabs.active_index())
        })
    }

    fn write(dir: &Path, path: &str, text: &str) {
        let path = dir.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn request_file(name: &str, method: &str, url: &str) -> String {
        format!("name = \"{name}\"\nmethod = \"{method}\"\nurl = \"{url}\"\n")
    }

    /// A collection folder: `get.toml`, and `users/` with `log-in.toml` and
    /// a `bad.toml` that does not load.
    fn collection_dir(test: &str) -> PathBuf {
        let dir = scratch(&format!("{test}-api"));
        write(
            &dir,
            "collection.toml",
            "version = 1\nid = \"0b6f6a3e-5d2c-4f1e-9a7b-3c8d2e1f4a50\"\nname = \"Demo\"\n",
        );
        write(
            &dir,
            "get.toml",
            &request_file("Get items", "GET", "https://a.test/items"),
        );
        write(&dir, "users/folder.toml", "name = \"Users\"\n");
        write(
            &dir,
            "users/log-in.toml",
            &request_file("Log in", "POST", "https://a.test/login"),
        );
        write(&dir, "users/bad.toml", "name = \n");
        dir
    }

    /// Opens the collection in `dir`, as the folder dialog does.
    fn open_collection(shell: &Entity<Shell>, dir: &Path, cx: &mut VisualTestContext) {
        let folder = dir.display().to_string();
        cx.update(|_, cx| {
            let view = shell.read(cx).collection_view.clone();
            view.update(cx, |view, cx| view.open(folder, cx));
        });
        cx.run_until_parked();
    }

    /// What each tab shows: its title and whether it is edited and flagged.
    fn tab_marks(shell: &Entity<Shell>, cx: &mut VisualTestContext) -> Vec<(String, bool, bool)> {
        let count = cx.update(|_, cx| shell.read(cx).tabs.items().len());
        (0..count)
            .map(|index| {
                let name = cx.update(|_, cx| {
                    let tab = &shell.read(cx).tabs.items()[index];
                    tab.linked.as_ref().map(|linked| linked.name.clone())
                });
                (
                    name.unwrap_or_default(),
                    bounds(&format!("tab-edited-{index}"), cx).is_some(),
                    bounds(&format!("tab-flag-{index}"), cx).is_some(),
                )
            })
            .collect()
    }

    /// Lets real time pass, for the file watcher, until `done`.
    fn wait_until(
        cx: &mut VisualTestContext,
        done: impl FnMut(&mut VisualTestContext) -> bool,
    ) -> Duration {
        wait_at_most(Duration::from_secs(5), cx, done)
    }

    fn wait_at_most(
        limit: Duration,
        cx: &mut VisualTestContext,
        mut done: impl FnMut(&mut VisualTestContext) -> bool,
    ) -> Duration {
        let start = Instant::now();
        while start.elapsed() < limit {
            cx.run_until_parked();
            if done(cx) {
                return start.elapsed();
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("not done within {limit:?}");
    }

    /// Types `method` and `url` in a tab, as the user would.
    fn edit_request(
        view: &mut RequestView,
        method: &str,
        url: &str,
        window: &mut Window,
        cx: &mut Context<RequestView>,
    ) {
        let mut request = view.request().clone();
        let method = kerux_core::model::Method::try_from(method.to_owned()).unwrap();
        editor::apply(&mut request, editor::Edit::Method(method));
        editor::apply(&mut request, editor::Edit::Url(url.to_owned()));
        view.set_request(request, window, cx);
    }

    /// Lets the delayed save run.
    fn wait_for_save(cx: &mut VisualTestContext) {
        cx.executor()
            .advance_clock(std::time::Duration::from_secs(1));
        cx.run_until_parked();
    }

    #[gpui_kit::test]
    fn tabs_open_close_and_switch(cx: &mut TestAppContext) {
        let (shell, cx) = open(&scratch("tabs"), cx);
        // One blank tab, whose URL takes the keys.
        cx.simulate_input("a.test");
        click("new-tab", cx);
        cx.simulate_input("b.test");
        click("new-tab", cx);
        cx.simulate_input("c.test");
        let urls = |list: &[&str]| list.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        assert_eq!(tabs(&shell, cx), (urls(&["a.test", "b.test", "c.test"]), 2));

        // A click activates a tab and puts the focus on its URL.
        click("tab-0", cx);
        cx.simulate_input("/x");
        assert_eq!(
            tabs(&shell, cx),
            (urls(&["a.test/x", "b.test", "c.test"]), 0)
        );
        // The close button of another tab leaves the active one.
        click("close-tab-1", cx);
        assert_eq!(tabs(&shell, cx), (urls(&["a.test/x", "c.test"]), 0));
        // The key closes the active one; the last is replaced by a blank.
        cx.simulate_keystrokes(keymap::CLOSE_TAB);
        assert_eq!(tabs(&shell, cx), (urls(&["c.test"]), 0));
        cx.simulate_keystrokes(keymap::CLOSE_TAB);
        assert_eq!(tabs(&shell, cx), (urls(&[""]), 0));
        cx.simulate_input("d.test");
        assert_eq!(tabs(&shell, cx), (urls(&["d.test"]), 0));
    }

    #[gpui_kit::test]
    fn a_restart_restores_the_tabs_and_the_dividers(cx: &mut TestAppContext) {
        let dir = scratch("restart");
        let before = {
            let (shell, cx) = open(&dir, cx);
            cx.simulate_input("https://ana:pw@a.test/?q=1");
            click("new-tab", cx);
            cx.simulate_input("b.test");
            click("new-tab", cx);
            click("tab-1", cx);
            drag("sidebar-handle", point(px(60.), px(0.)), cx);
            drag("editor-handle", point(px(0.), px(100.)), cx);
            wait_for_save(cx);
            let layout = cx.update(|_, cx| {
                let layout = shell.read(cx).layout.read(cx);
                (layout.sidebar_width, layout.editor_ratio)
            });
            assert_eq!(layout.0, State::default().sidebar_width + 60.);
            assert!(layout.1 > State::default().editor_ratio + 0.05);
            (layout, cx.debug_bounds("editor-handle").unwrap())
        };

        let (shell, cx) = open(&dir, cx);
        assert_eq!(
            tabs(&shell, cx),
            // Without the password, which is not kept.
            (
                vec!["https://a.test/?q=1".into(), "b.test".into(), "".into()],
                1
            )
        );
        let layout = cx.update(|_, cx| {
            let layout = shell.read(cx).layout.read(cx);
            (layout.sidebar_width, layout.editor_ratio)
        });
        let divider = cx.debug_bounds("editor-handle").unwrap();
        assert_eq!((layout, divider), before);
        // The active tab's URL takes the keys.
        cx.simulate_input("/y");
        assert_eq!(tabs(&shell, cx).0[1], "b.test/y");
    }

    #[gpui_kit::test]
    fn settings_apply_at_once_and_are_saved(cx: &mut TestAppContext) {
        let dir = scratch("settings");
        let (_shell, cx) = open(&dir, cx);
        assert!(!cx.update(|_, cx| cx.theme().is_dark()));
        cx.dispatch_action(DarkTheme);
        cx.dispatch_action(LargerText);
        cx.run_until_parked();
        cx.update(|_, cx| {
            assert!(cx.theme().is_dark());
            assert_eq!(cx.theme().font_size, px(15.));
        });
        wait_for_save(cx);
        let saved = Settings {
            theme: ThemeChoice::Dark,
            font_size: 15,
        };
        assert_eq!(AppFiles::new(&dir).load_settings(), Ok(saved));
    }

    #[gpui_kit::test]
    fn broken_settings_show_a_notice_and_are_kept(cx: &mut TestAppContext) {
        let dir = scratch("broken");
        let file = dir.join("settings.toml");
        std::fs::write(&file, "theme = 3\n").unwrap();
        let (shell, cx) = open(&dir, cx);
        assert!(cx.debug_bounds("notice").is_some());

        shell.update(cx, |shell, cx| {
            shell.notice = None;
            cx.notify();
        });
        cx.dispatch_action(DarkTheme);
        wait_for_save(cx);
        assert!(cx.debug_bounds("notice").is_some(), "the save failed");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "theme = 3\n");
    }

    #[gpui_kit::test]
    fn a_collection_opens_and_a_click_opens_a_request(cx: &mut TestAppContext) {
        let config = scratch("tree");
        let api = collection_dir("tree");
        let (shell, cx) = open(&config, cx);
        click("open-collection", cx);
        assert!(cx.did_prompt_for_paths());
        cx.simulate_path_prompt_response(|_| Some(vec![api.clone()]));
        cx.run_until_parked();

        assert!(cx.debug_bounds("tree-get.toml").is_some());
        assert!(cx.debug_bounds("tree-users/log-in.toml").is_none());
        click("tree-users", cx);
        // The file that does not load shows, with its error.
        assert!(cx.debug_bounds("tree-users/bad.toml").is_some());
        let bad = cx.update(|_, cx| {
            let view = shell.read(cx).collection_view.read(cx);
            view.tree()
                .unwrap()
                .node("users/bad.toml")
                .unwrap()
                .kind
                .clone()
        });
        let NodeKind::Broken { error, .. } = bad else {
            panic!("{bad:?}")
        };
        assert_eq!(
            (error.path.as_str(), error.position.map(|p| p.line)),
            ("users/bad.toml", Some(1))
        );

        // The blank tab takes the first request; the next gets a tab.
        click("tree-users/log-in.toml", cx);
        assert_eq!(tabs(&shell, cx), (vec!["https://a.test/login".into()], 0));
        let method = cx.update(|_, cx| shell.read(cx).active().read(cx).method().to_owned());
        assert_eq!(method, "POST");
        click("tree-get.toml", cx);
        click("tree-users/log-in.toml", cx);
        assert_eq!(tabs(&shell, cx).1, 0);
        assert_eq!(
            tab_marks(&shell, cx),
            [
                ("Log in".into(), false, false),
                ("Get items".into(), false, false)
            ]
        );

        // The keys move in the tree, which kept the focus.
        // Rows in order on disk: `bad.toml` is above `log-in.toml`.
        cx.simulate_keystrokes("up up left up enter");
        assert_eq!(tabs(&shell, cx).1, 1);
        let expanded = cx.update(|_, cx| {
            let view = shell.read(cx).collection_view.read(cx);
            view.tree().unwrap().is_expanded("users")
        });
        assert!(!expanded);
        // Enter put the focus on the URL.
        cx.simulate_input("?page=2");
        assert_eq!(tabs(&shell, cx).0[1], "https://a.test/items?page=2");
        assert_eq!(tab_marks(&shell, cx)[1], ("Get items".into(), true, false));

        wait_for_save(cx);
        let state = AppFiles::new(&config).load_state().unwrap();
        let folder = api.display().to_string();
        assert_eq!(state.last_collection.as_ref(), Some(&folder));
        assert_eq!(state.recent_collections, [folder]);
        let links: Vec<_> = state
            .tabs
            .iter()
            .map(|tab| tab.request.as_deref())
            .collect();
        assert_eq!(links, [Some("users/log-in.toml"), Some("get.toml")]);
    }

    #[gpui_kit::test]
    fn the_last_collection_reopens_with_its_tabs(cx: &mut TestAppContext) {
        let config = scratch("reopen");
        let api = collection_dir("reopen");
        let url_with_password = "https://ana:pw@a.test/items";
        write(
            &api,
            "get.toml",
            &request_file("Get items", "GET", url_with_password),
        );
        {
            let (shell, cx) = open(&config, cx);
            open_collection(&shell, &api, cx);
            click("tree-get.toml", cx);
            click("new-tab", cx);
            cx.simulate_input("b.test");
            wait_for_save(cx);
        }

        let (shell, cx) = open(&config, cx);
        // The tab takes the whole URL from its file; the draft stays.
        assert_eq!(
            tabs(&shell, cx),
            (vec![url_with_password.into(), "b.test".into()], 1)
        );
        assert_eq!(
            tab_marks(&shell, cx),
            [
                ("Get items".into(), false, false),
                (String::new(), false, false)
            ]
        );
        assert!(cx.debug_bounds("tree-get.toml").is_some());
    }

    #[gpui_kit::test]
    fn changes_on_disk_show_up_and_edits_are_kept(cx: &mut TestAppContext) {
        let api = collection_dir("disk");
        let (shell, cx) = open(&scratch("disk"), cx);
        open_collection(&shell, &api, cx);
        click("tree-get.toml", cx);
        click("tree-users", cx);
        click("tree-users/log-in.toml", cx);
        // An edit in the second tab.
        cx.update(|window, cx| {
            let view = shell.read(cx).active().clone();
            view.update(cx, |view, cx| {
                edit_request(view, "POST", "https://a.test/login?mine", window, cx);
            });
        });

        // Files written behind the app.
        cx.executor().allow_parking();
        write(
            &api,
            "get.toml",
            &request_file("Get items", "PUT", "https://a.test/v2/items"),
        );
        write(
            &api,
            "users/log-in.toml",
            &request_file("Log in", "POST", "https://a.test/v2/login"),
        );
        write(
            &api,
            "new.toml",
            &request_file("New", "GET", "https://a.test/new"),
        );
        let took = wait_until(cx, |cx| cx.debug_bounds("tree-new.toml").is_some());
        assert!(took < Duration::from_secs(1), "{took:?}");
        assert_eq!(
            tabs(&shell, cx).0,
            ["https://a.test/v2/items", "https://a.test/login?mine"]
        );
        let method = cx.update(|_, cx| {
            shell.read(cx).tabs.items()[0]
                .view
                .read(cx)
                .method()
                .to_owned()
        });
        assert_eq!(method, "PUT");
        assert_eq!(
            tab_marks(&shell, cx),
            [
                ("Get items".into(), false, false),
                ("Log in".into(), true, true)
            ]
        );

        // A file that goes, or breaks, flags its tab.
        std::fs::remove_file(api.join("get.toml")).unwrap();
        write(&api, "users/log-in.toml", "name = \n");
        wait_until(cx, |cx| cx.debug_bounds("tree-get.toml").is_none());
        let flags = cx.update(|_, cx| {
            shell
                .read(cx)
                .tabs
                .items()
                .iter()
                .map(|tab| tab.linked.as_ref().unwrap().flag().cloned())
                .collect::<Vec<_>>()
        });
        assert_eq!(flags[0], Some(DiskFlag::Removed));
        assert!(
            matches!(&flags[1], Some(DiskFlag::Broken(why)) if why.starts_with("users/log-in.toml:1:")),
            "{flags:?}"
        );
        // The tabs keep what they showed.
        assert_eq!(
            tabs(&shell, cx).0,
            ["https://a.test/v2/items", "https://a.test/login?mine"]
        );
    }

    #[gpui_kit::test]
    fn a_folder_without_a_collection_shows_a_notice(cx: &mut TestAppContext) {
        let (shell, cx) = open(&scratch("not-a-collection"), cx);
        let empty = scratch("not-a-collection-api");
        open_collection(&shell, &empty, cx);
        assert!(cx.debug_bounds("notice").is_some());
        assert!(cx.debug_bounds("open-collection").is_some());
    }

    fn read(dir: &Path, path: &str) -> String {
        std::fs::read_to_string(dir.join(path)).unwrap_or_else(|err| panic!("{path}: {err}"))
    }

    /// The tree's rows, by path.
    fn tree_rows(shell: &Entity<Shell>, cx: &mut VisualTestContext) -> Vec<String> {
        cx.update(|_, cx| {
            let view = shell.read(cx).collection_view.read(cx);
            let tree = view.tree().unwrap();
            (0..tree.len())
                .map(|index| tree.row(index).unwrap().node.path.clone())
                .collect()
        })
    }

    /// What each tab is linked to: its path, or `None` for a draft.
    fn tab_links(shell: &Entity<Shell>, cx: &mut VisualTestContext) -> Vec<Option<String>> {
        cx.update(|_, cx| {
            shell
                .read(cx)
                .tabs
                .items()
                .iter()
                .map(|tab| tab.linked.as_ref().map(|linked| linked.path.clone()))
                .collect()
        })
    }

    fn double_click(selector: &str, cx: &mut VisualTestContext) {
        let position = center(selector, cx);
        for click_count in [1, 2] {
            cx.simulate_event(gpui_kit::MouseDownEvent {
                button: MouseButton::Left,
                position,
                modifiers: Modifiers::default(),
                click_count,
                first_mouse: false,
            });
            cx.simulate_event(gpui_kit::MouseUpEvent {
                button: MouseButton::Left,
                position,
                modifiers: Modifiers::default(),
                click_count,
            });
        }
        cx.run_until_parked();
    }

    /// Drags the row `from` and drops it at `fraction` of the height of the
    /// row `to`, or below the rows.
    fn drag_row(from: &str, to: Option<&str>, fraction: f32, cx: &mut VisualTestContext) {
        let start = center(from, cx);
        let end = match to {
            Some(to) => {
                let row = bounds(to, cx).unwrap();
                point(row.center().x, row.top() + row.size.height * fraction)
            }
            None => {
                let list = bounds("tree-drop", cx).unwrap();
                point(list.center().x, list.bottom() - px(4.))
            }
        };
        let none = Modifiers::default();
        cx.simulate_mouse_down(start, MouseButton::Left, none);
        cx.simulate_mouse_move(start + point(px(0.), px(6.)), MouseButton::Left, none);
        cx.simulate_mouse_move(end, MouseButton::Left, none);
        cx.simulate_mouse_up(end, MouseButton::Left, none);
        cx.run_until_parked();
    }

    #[gpui_kit::test]
    fn new_requests_and_folders_are_named_in_a_prompt(cx: &mut TestAppContext) {
        let api = collection_dir("new");
        let (shell, cx) = open(&scratch("new"), cx);
        open_collection(&shell, &api, cx);
        // The edits write files: the watcher calls from its thread.
        cx.executor().allow_parking();
        click("tree-users", cx);

        // Mod+N: in the selected folder; the new request opens in a tab.
        cx.simulate_keystrokes(keymap::NEW_REQUEST);
        assert!(cx.debug_bounds("name-input").is_some());
        cx.simulate_input("Find user");
        cx.simulate_keystrokes("enter");
        assert!(cx.debug_bounds("name-input").is_none());
        assert_eq!(
            read(&api, "users/find-user.toml"),
            "name = \"Find user\"\nmethod = \"GET\"\nurl = \"\"\n"
        );
        assert_eq!(tab_links(&shell, cx), [Some("users/find-user.toml".into())]);
        // The tab's URL has the focus.
        cx.simulate_input("https://a.test/users");
        assert_eq!(tabs(&shell, cx).0, ["https://a.test/users"]);

        // A folder, from a row's context menu: New request…, New folder….
        let at = center("tree-get.toml", cx);
        cx.simulate_event(gpui_kit::MouseDownEvent {
            button: MouseButton::Right,
            position: at,
            modifiers: Modifiers::default(),
            click_count: 1,
            first_mouse: false,
        });
        cx.simulate_event(gpui_kit::MouseUpEvent {
            button: MouseButton::Right,
            position: at,
            modifiers: Modifiers::default(),
            click_count: 1,
        });
        cx.run_until_parked();
        cx.simulate_keystrokes("down down enter");
        assert!(cx.debug_bounds("name-input").is_some());
        cx.simulate_input("Reports");
        click("create-new", cx);
        assert_eq!(read(&api, "reports/folder.toml"), "name = \"Reports\"\n");
        assert!(tree_rows(&shell, cx).contains(&"reports".to_owned()));

        // Nothing is made without a name, or after Esc.
        cx.simulate_keystrokes(keymap::NEW_REQUEST);
        cx.simulate_keystrokes("enter");
        assert!(cx.debug_bounds("name-input").is_some(), "still asking");
        cx.simulate_keystrokes("escape");
        assert!(cx.debug_bounds("name-input").is_none());
        let rows = tree_rows(&shell, cx).len();
        assert_eq!(rows, 6, "{:?}", tree_rows(&shell, cx));
    }

    #[gpui_kit::test]
    fn names_are_edited_in_their_row(cx: &mut TestAppContext) {
        let api = collection_dir("rename");
        let (shell, cx) = open(&scratch("rename"), cx);
        open_collection(&shell, &api, cx);
        // The edits write files: the watcher calls from its thread.
        cx.executor().allow_parking();
        click("tree-users", cx);
        click("tree-users/log-in.toml", cx);

        // F2 on the selected request; the tab follows the file.
        cx.simulate_keystrokes("f2");
        assert!(cx.debug_bounds("rename-input").is_some());
        cx.simulate_input("Sign in");
        cx.simulate_keystrokes("enter");
        assert!(cx.debug_bounds("rename-input").is_none());
        assert!(!api.join("users/log-in.toml").exists());
        assert_eq!(
            read(&api, "users/sign-in.toml"),
            request_file("Sign in", "POST", "https://a.test/login")
        );
        assert_eq!(tab_links(&shell, cx), [Some("users/sign-in.toml".into())]);
        assert_eq!(tab_marks(&shell, cx), [("Sign in".into(), false, false)]);
        // Enter went to the name, not to the tree, which has the focus and
        // the renamed request selected.
        let selected = cx.update(|_, cx| {
            let view = shell.read(cx).collection_view.read(cx);
            view.tree()
                .unwrap()
                .selected()
                .map(|node| node.path.clone())
        });
        assert_eq!(selected.as_deref(), Some("users/sign-in.toml"));
        cx.simulate_input("x");
        assert_eq!(tabs(&shell, cx).0, ["https://a.test/login"]);

        // Esc keeps the name.
        cx.simulate_keystrokes("f2");
        cx.simulate_input("Nope");
        cx.simulate_keystrokes("escape");
        assert!(cx.debug_bounds("rename-input").is_none());
        assert!(api.join("users/sign-in.toml").exists());

        // A double click on a folder; its requests' tabs follow it, edits
        // and all.
        cx.update(|window, cx| {
            let view = shell.read(cx).active().clone();
            view.update(cx, |view, cx| {
                edit_request(view, "POST", "https://a.test/login?mine", window, cx);
            });
        });
        double_click("tree-users", cx);
        assert!(cx.debug_bounds("rename-input").is_some());
        cx.simulate_input("Team");
        cx.simulate_keystrokes("enter");
        assert_eq!(read(&api, "team/folder.toml"), "name = \"Team\"\n");
        assert!(api.join("team/sign-in.toml").exists() && !api.join("users").exists());
        assert_eq!(tab_links(&shell, cx), [Some("team/sign-in.toml".into())]);
        assert_eq!(tab_marks(&shell, cx), [("Sign in".into(), true, false)]);
        assert_eq!(tabs(&shell, cx).0, ["https://a.test/login?mine"]);
    }

    #[gpui_kit::test]
    fn drag_and_drop_reorders_and_moves(cx: &mut TestAppContext) {
        let api = collection_dir("drag");
        write(
            &api,
            "post.toml",
            &request_file("Post item", "POST", "https://a.test/items"),
        );
        let (shell, cx) = open(&scratch("drag"), cx);
        open_collection(&shell, &api, cx);
        // The edits write files: the watcher calls from its thread.
        cx.executor().allow_parking();
        click("tree-get.toml", cx);
        let collection_file = read(&api, "collection.toml");
        assert_eq!(tree_rows(&shell, cx), ["get.toml", "post.toml", "users"]);

        // Within a folder: only its `order` changes.
        drag_row("tree-post.toml", Some("tree-get.toml"), 0.2, cx);
        assert_eq!(tree_rows(&shell, cx), ["post.toml", "get.toml", "users"]);
        assert_eq!(
            read(&api, "collection.toml"),
            format!(
                "{collection_file}order = [\n  \"post.toml\",\n  \"get.toml\",\n  \"users/\",\n]\n"
            )
        );
        assert_eq!(
            read(&api, "get.toml"),
            request_file("Get items", "GET", "https://a.test/items")
        );

        // Into a folder (the middle of its row); the tab follows.
        drag_row("tree-get.toml", Some("tree-users"), 0.5, cx);
        assert!(!api.join("get.toml").exists());
        assert_eq!(
            read(&api, "users/get.toml"),
            request_file("Get items", "GET", "https://a.test/items")
        );
        assert_eq!(tab_links(&shell, cx), [Some("users/get.toml".into())]);
        assert_eq!(tab_marks(&shell, cx), [("Get items".into(), false, false)]);

        // Out of it, below the last row: last at the top level.
        drag_row("tree-users/get.toml", None, 0., cx);
        assert!(api.join("get.toml").exists());
        let rows = tree_rows(&shell, cx);
        assert_eq!(
            (rows.first(), rows.last()),
            (Some(&"post.toml".into()), Some(&"get.toml".into()))
        );

        // A folder does not go into itself.
        drag_row("tree-users", Some("tree-users/log-in.toml"), 0.5, cx);
        assert!(api.join("users/log-in.toml").exists());
    }

    #[gpui_kit::test]
    fn deleting_asks_and_goes_to_the_trash(cx: &mut TestAppContext) {
        let config = scratch("delete");
        let api = collection_dir("delete");
        let (shell, cx) = open(&config, cx);
        open_collection(&shell, &api, cx);
        // The edits write files: the watcher calls from its thread.
        cx.executor().allow_parking();
        click("tree-get.toml", cx);
        click("tree-users", cx);
        click("tree-users/log-in.toml", cx);
        cx.update(|window, cx| {
            let view = shell.read(cx).active().clone();
            view.update(cx, |view, cx| {
                edit_request(view, "POST", "https://a.test/login?mine", window, cx);
            });
        });

        // Esc keeps it.
        click("tree-get.toml", cx);
        cx.simulate_keystrokes(keymap::DELETE);
        cx.simulate_keystrokes("escape");
        assert!(api.join("get.toml").exists());

        // Enter deletes it, to the trash; its tab closes.
        cx.simulate_keystrokes(keymap::DELETE);
        cx.simulate_keystrokes("enter");
        assert!(!api.join("get.toml").exists());
        assert_eq!(
            read(&config, "trash/get.toml"),
            request_file("Get items", "GET", "https://a.test/items")
        );
        assert_eq!(tab_links(&shell, cx), [Some("users/log-in.toml".into())]);

        // A folder goes whole, the broken file in it too; a tab with edits
        // stays, as a draft.
        click("tree-users", cx);
        cx.simulate_keystrokes(keymap::DELETE);
        cx.simulate_keystrokes("enter");
        assert!(!api.join("users").exists());
        assert_eq!(read(&config, "trash/users/bad.toml"), "name = \n");
        assert_eq!(tab_links(&shell, cx), [None]);
        assert_eq!(tabs(&shell, cx).0, ["https://a.test/login?mine"]);
        assert!(tree_rows(&shell, cx).is_empty());
    }

    #[gpui_kit::test]
    fn a_conflict_shows_a_notice_and_overwrites_nothing(cx: &mut TestAppContext) {
        let api = collection_dir("conflict");
        let (shell, cx) = open(&scratch("conflict"), cx);
        open_collection(&shell, &api, cx);
        // The edits write files: the watcher calls from its thread.
        cx.executor().allow_parking();
        assert!(cx.debug_bounds("notice").is_none());

        // The file changes behind the app, and a rename runs before the
        // collection reloads.
        let theirs = request_file("Get them", "PUT", "https://a.test/v2/items");
        write(&api, "get.toml", &theirs);
        cx.update(|_, cx| {
            let view = shell.read(cx).collection_view.clone();
            view.update(cx, |view, cx| {
                view.edit(
                    crate::collection_view::Edit::Rename {
                        path: "get.toml".into(),
                        name: "Fetch items".into(),
                    },
                    cx,
                );
            });
        });
        cx.run_until_parked();
        assert!(cx.debug_bounds("notice").is_some());
        let notice = cx.update(|_, cx| shell.read(cx).notice.clone().unwrap());
        assert!(notice.starts_with("get.toml changed on disk"), "{notice}");
        assert_eq!(read(&api, "get.toml"), theirs);
        assert!(!api.join("fetch-items.toml").exists());
        // The collection loaded again: the tree has their name.
        let name = cx.update(|_, cx| {
            let view = shell.read(cx).collection_view.read(cx);
            view.tree().unwrap().node("get.toml").unwrap().name.clone()
        });
        assert_eq!(name, "Get them");
    }

    #[gpui_kit::test]
    fn the_sidebar_switches_panels(cx: &mut TestAppContext) {
        let (shell, cx) = open(&scratch("panels"), cx);
        click("panel-history", cx);
        assert_eq!(cx.update(|_, cx| shell.read(cx).panel), Panel::History);
        click("panel-collection", cx);
        assert_eq!(cx.update(|_, cx| shell.read(cx).panel), Panel::Collection);
    }

    /// The request in the active tab.
    fn active_request(shell: &Entity<Shell>, cx: &mut VisualTestContext) -> Request {
        cx.update(|_, cx| shell.read(cx).active().read(cx).request().clone())
    }

    /// The active tab's URL as the editor shows it.
    fn active_url(shell: &Entity<Shell>, cx: &mut VisualTestContext) -> String {
        let (urls, active) = tabs(shell, cx);
        urls[active].clone()
    }

    /// Puts the focus on the active tab's URL, with the cursor at its end.
    fn focus_url(shell: &Entity<Shell>, cx: &mut VisualTestContext) {
        cx.update(|window, cx| {
            let view = shell.read(cx).active().clone();
            view.update(cx, |view, cx| view.focus_url(window, cx));
        });
        cx.run_until_parked();
    }

    /// Clicks the input at `selector` and types `text` at the end of it.
    fn type_in(selector: &str, text: &str, cx: &mut VisualTestContext) {
        click(selector, cx);
        cx.simulate_keystrokes("end");
        cx.simulate_input(text);
        cx.run_until_parked();
    }

    /// Drags the element at `from` onto the one at `to`.
    fn drag_onto(from: &str, to: &str, cx: &mut VisualTestContext) {
        let (start, end) = (center(from, cx), center(to, cx));
        let none = Modifiers::default();
        cx.simulate_mouse_down(start, MouseButton::Left, none);
        cx.simulate_mouse_move(start + point(px(0.), px(4.)), MouseButton::Left, none);
        cx.simulate_mouse_move(end, MouseButton::Left, none);
        cx.simulate_mouse_up(end, MouseButton::Left, none);
        cx.run_until_parked();
    }

    fn rows(request: &Request, which: editor::Rows) -> Vec<(String, String, bool)> {
        which
            .cells(request)
            .iter()
            .map(|row| (row.name.to_owned(), row.value.to_owned(), row.enabled))
            .collect()
    }

    fn row(name: &str, value: &str, enabled: bool) -> (String, String, bool) {
        (name.into(), value.into(), enabled)
    }

    #[gpui_kit::test]
    fn params_and_the_url_follow_each_other(cx: &mut TestAppContext) {
        let api = collection_dir("params");
        let (shell, cx) = open(&scratch("params"), cx);
        open_collection(&shell, &api, cx);
        click("tree-get.toml", cx);
        focus_url(&shell, cx);
        use editor::Rows::{Headers, Params};

        // The URL fills the table, decoded: `+` is a space.
        cx.simulate_input("?q=a+b&page=2");
        let request = active_request(&shell, cx);
        assert_eq!(request.url, "https://a.test/items");
        assert_eq!(
            rows(&request, Params),
            [row("q", "a b", true), row("page", "2", true)]
        );
        assert!(bounds("params-name-1", cx).is_some());

        // The table writes the URL.
        type_in("params-value-1", "0", cx);
        assert_eq!(active_url(&shell, cx), "https://a.test/items?q=a b&page=20");
        click("params-enabled-0", cx);
        assert_eq!(active_url(&shell, cx), "https://a.test/items?page=20");
        assert!(!rows(&active_request(&shell, cx), Params)[0].2);
        // A new row has the focus on its name.
        click("add-param", cx);
        cx.simulate_input("x&y");
        assert_eq!(active_url(&shell, cx), "https://a.test/items?page=20&x%26y");
        click("params-delete-1", cx);
        assert_eq!(active_url(&shell, cx), "https://a.test/items?x%26y");
        assert_eq!(
            rows(&active_request(&shell, cx), Params),
            [row("q", "a b", false), row("x&y", "", true)]
        );
        // Drag and drop reorders.
        click("params-enabled-0", cx);
        assert_eq!(active_url(&shell, cx), "https://a.test/items?q=a b&x%26y");
        drag_onto("params-drag-1", "params-drag-0", cx);
        assert_eq!(active_url(&shell, cx), "https://a.test/items?x%26y&q=a b");
        assert_eq!(
            rows(&active_request(&shell, cx), Params),
            [row("x&y", "", true), row("q", "a b", true)]
        );
        // Typing in the URL keeps the disabled rows where they are.
        click("params-enabled-0", cx);
        focus_url(&shell, cx);
        cx.simulate_input("&n=1");
        assert_eq!(
            rows(&active_request(&shell, cx), Params),
            [
                row("x&y", "", false),
                row("q", "a b", true),
                row("n", "1", true)
            ]
        );

        // Mod+L goes back to the URL from anywhere in the tab.
        click("params-name-0", cx);
        cx.simulate_keystrokes(keymap::FOCUS_URL);
        let focused = cx.update(|window, cx| {
            let url = shell.read(cx).active().read(cx).url_focus(cx);
            url.is_focused(window)
        });
        assert!(focused);

        // Headers do not touch the URL.
        click("section-headers", cx);
        assert!(bounds("params-name-0", cx).is_none());
        click("add-header", cx);
        cx.simulate_input("Accept");
        type_in("headers-value-0", "*/*", cx);
        let request = active_request(&shell, cx);
        assert_eq!(rows(&request, Headers), [row("Accept", "*/*", true)]);
        assert_eq!(active_url(&shell, cx), "https://a.test/items?q=a b&n=1");
        assert_eq!(tab_marks(&shell, cx)[0], ("Get items".into(), true, false));
    }

    /// The variables marked in an input, as text, with whether they resolve.
    /// A mark in a color the current theme does not give is a failure.
    fn marks(input: &Entity<InputState>, cx: &mut VisualTestContext) -> Vec<(String, bool)> {
        cx.update(|_, cx| {
            let input = input.read(cx);
            let text = input.value();
            let (cyan, red) = (cx.theme().cyan, cx.theme().red);
            input
                .decorations()
                .iter()
                .map(|mark| {
                    let style = &mark.style;
                    let resolved = match style.color {
                        Some(color) if color == cyan && style.underline.is_none() => true,
                        Some(color) if color == red && style.underline.is_some() => false,
                        color => panic!("{color:?} is not a mark of this theme"),
                    };
                    (text[mark.range.clone()].to_owned(), resolved)
                })
                .collect()
        })
    }

    #[gpui_kit::test]
    fn variables_are_marked_where_they_do_not_resolve(cx: &mut TestAppContext) {
        let api = collection_dir("variables");
        write(
            &api,
            "collection.toml",
            "version = 1\nid = \"0b6f6a3e-5d2c-4f1e-9a7b-3c8d2e1f4a50\"\nname = \"Demo\"\n\
             [variables]\nbase = \"https://a.test\"\ntoken = { secret = true }\n",
        );
        write(
            &api,
            "users/folder.toml",
            "name = \"Users\"\n[variables]\nuser = \"ana\"\n",
        );
        write(
            &api,
            "users/log-in.toml",
            "name = \"Log in\"\nmethod = \"POST\"\nurl = \"{{base}}/{{user}}/{{nope}}\"\n\
             headers = [{ name = \"Authorization\", value = \"Bearer {{token}}\" }]\n",
        );
        let (shell, cx) = open(&scratch("variables"), cx);
        open_collection(&shell, &api, cx);
        click("tree-users", cx);
        click("tree-users/log-in.toml", cx);
        let url = cx.update(|_, cx| shell.read(cx).active().read(cx).url_input().clone());
        assert_eq!(
            marks(&url, cx),
            [
                ("{{base}}".into(), true),
                ("{{user}}".into(), true),
                ("{{nope}}".into(), false)
            ]
        );
        let header = cx.update(|_, cx| {
            shell
                .read(cx)
                .active()
                .read(cx)
                .row_input(editor::Rows::Headers, 0, false)
        });
        // A secret resolves: whether the keychain has it is known on Send.
        let header = header.unwrap();
        assert_eq!(marks(&header, cx), [("{{token}}".into(), true)]);

        // The marks take the colors of a new theme.
        for theme in [ThemeChoice::Dark, ThemeChoice::Light] {
            cx.update(|_, cx| {
                let settings = Settings {
                    theme,
                    ..Settings::default()
                };
                crate::theme::apply(&settings, gpui_kit::WindowAppearance::Light, cx);
            });
            cx.run_until_parked();
            assert_eq!(marks(&url, cx)[2], ("{{nope}}".into(), false));
            assert_eq!(marks(&header, cx), [("{{token}}".into(), true)]);
        }

        // In a tab of no request, only the collection's variables resolve,
        // and the marks follow the typing.
        click("new-tab", cx);
        cx.simulate_input("{{base}}/{{user}}");
        let url = cx.update(|_, cx| shell.read(cx).active().read(cx).url_input().clone());
        assert_eq!(
            marks(&url, cx),
            [("{{base}}".into(), true), ("{{user}}".into(), false)]
        );
    }

    #[gpui_kit::test]
    fn the_save_key_writes_the_request_to_its_file(cx: &mut TestAppContext) {
        let api = collection_dir("save");
        let (shell, cx) = open(&scratch("save"), cx);
        open_collection(&shell, &api, cx);
        cx.executor().allow_parking();
        click("tree-get.toml", cx);
        focus_url(&shell, cx);
        cx.update(|window, cx| {
            let select = shell.read(cx).active().read(cx).method_select().clone();
            select.update(cx, |select, cx| {
                let put = METHODS.iter().position(|m| *m == "PUT").unwrap();
                let row = gpui_kit::component::IndexPath::default().row(put);
                select.set_selected_index(Some(row), window, cx);
                cx.notify();
            });
        });
        cx.simulate_input("?q=José+Pérez&tag=a%26b&flag");
        click("params-enabled-1", cx);
        click("add-param", cx);
        click("section-headers", cx);
        click("add-header", cx);
        cx.simulate_input("Accept");
        type_in("headers-value-0", "application/json", cx);
        click("add-header", cx);
        cx.simulate_input("X-Trace");
        type_in("headers-value-1", "{{trace}}", cx);
        click("headers-enabled-1", cx);
        assert_eq!(tab_marks(&shell, cx), [("Get items".into(), true, false)]);

        cx.simulate_keystrokes(keymap::SAVE);
        let golden = include_str!("../tests/golden/saved-request.toml");
        let file = api.join("get.toml");
        wait_until(cx, |_| std::fs::read_to_string(&file).unwrap() == golden);
        // Saved: nothing to save, and the file loads as the tab shows it.
        wait_until(cx, |cx| !tab_marks(&shell, cx)[0].1);
        let loaded = cx.update(|_, cx| {
            let view = shell.read(cx).collection_view.read(cx);
            view.collection()
                .unwrap()
                .request("get.toml")
                .unwrap()
                .clone()
        });
        assert_eq!(loaded, editor::for_saving(active_request(&shell, cx)));
        // The empty param row is not in the file, and the tab shows the file.
        assert_eq!(active_request(&shell, cx).query.len(), 3);
        // Saving again writes nothing.
        let modified = std::fs::metadata(&file).unwrap().modified().unwrap();
        cx.simulate_keystrokes(keymap::SAVE);
        cx.run_until_parked();
        assert_eq!(
            std::fs::metadata(&file).unwrap().modified().unwrap(),
            modified
        );
    }

    #[gpui_kit::test]
    fn an_unsaved_tab_is_saved_into_the_collection(cx: &mut TestAppContext) {
        let api = collection_dir("save-new");
        let (shell, cx) = open(&scratch("save-new"), cx);
        // No collection: nothing to save in.
        cx.simulate_input("https://a.test/search?q=1");
        cx.simulate_keystrokes(keymap::SAVE);
        assert!(bounds("notice", cx).is_some());

        open_collection(&shell, &api, cx);
        cx.executor().allow_parking();
        focus_url(&shell, cx);
        cx.simulate_keystrokes(keymap::SAVE);
        assert!(bounds("name-input", cx).is_some());
        cx.simulate_input("Search");
        click("create-new", cx);
        let file = api.join("search.toml");
        wait_until(cx, |_| file.exists());
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            "name = \"Search\"\nmethod = \"GET\"\nurl = \"https://a.test/search\"\n\
             query = [\n  { name = \"q\", value = \"1\" },\n]\n"
        );
        // The tab shows the new request.
        wait_until(cx, |cx| tab_marks(&shell, cx)[0].0 == "Search");
        assert_eq!(tab_marks(&shell, cx), [("Search".into(), false, false)]);
        let path = cx.update(|_, cx| {
            shell
                .read(cx)
                .tabs
                .active()
                .linked
                .as_ref()
                .map(|l| l.path.clone())
        });
        assert_eq!(path.as_deref(), Some("search.toml"));
    }

    /// Chooses `kind` in the active tab's body selector.
    fn select_body(shell: &Entity<Shell>, kind: Kind, cx: &mut VisualTestContext) {
        let row = Kind::ALL.iter().position(|k| *k == kind).unwrap();
        cx.update(|window, cx| {
            let select = shell.read(cx).active().read(cx).body_kind_select().clone();
            select.update(cx, |select, cx| {
                let row = gpui_kit::component::IndexPath::default().row(row);
                select.set_selected_index(Some(row), window, cx);
                cx.notify();
            });
        });
        cx.run_until_parked();
    }

    /// Pastes `text` at the end of the active tab's body editor.
    fn paste_body(shell: &Entity<Shell>, text: &str, cx: &mut VisualTestContext) {
        cx.update(|window, cx| {
            let view = shell.read(cx).active().read(cx);
            let editor = view.body_editor().expect("a code editor").clone();
            editor.update(cx, |editor, cx| {
                editor.focus(window, cx);
                let end = gpui_kit::component::input::Position::new(u32::MAX, u32::MAX);
                editor.set_cursor_position(end, window, cx);
            });
        });
        cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(text.to_owned()));
        cx.simulate_keystrokes(if cfg!(target_os = "macos") {
            "cmd-v"
        } else {
            "ctrl-v"
        });
        cx.run_until_parked();
    }

    #[gpui_kit::test]
    fn the_body_saves_its_type_and_drops_the_others(cx: &mut TestAppContext) {
        let api = collection_dir("body");
        write(&api, "files/report.csv", "a,b\n");
        let (shell, cx) = open(&scratch("body"), cx);
        open_collection(&shell, &api, cx);
        cx.executor().allow_parking();
        click("tree-get.toml", cx);
        click("section-body", cx);

        // A form, then a multipart body; the form is kept meanwhile.
        select_body(&shell, Kind::Form, cx);
        click("add-field", cx);
        cx.simulate_input("q");
        select_body(&shell, Kind::Multipart, cx);
        click("add-part", cx);
        cx.simulate_input("title");
        type_in("parts-value-0", "Weekly {{week}}", cx);
        click("add-part", cx);
        cx.simulate_input("report");
        click("parts-kind-1", cx);
        click("parts-choose-1", cx);
        cx.simulate_path_prompt_response(|_| Some(vec![api.join("files").join("report.csv")]));
        cx.run_until_parked();
        click("add-part", cx);
        assert_eq!(tab_marks(&shell, cx), [("Get items".into(), true, false)]);

        cx.simulate_keystrokes(keymap::SAVE);
        let file = api.join("get.toml");
        let golden = include_str!("../tests/golden/saved-multipart.toml");
        wait_until(cx, |_| std::fs::read_to_string(&file).unwrap() == golden);
        wait_until(cx, |cx| !tab_marks(&shell, cx)[0].1);

        // Saved: the form kept before is gone.
        select_body(&shell, Kind::Form, cx);
        assert_eq!(
            active_request(&shell, cx).body,
            Some(kerux_core::model::Body::Form { fields: vec![] })
        );

        // A JSON body, formatted, saved as a multi-line string.
        select_body(&shell, Kind::Json, cx);
        paste_body(
            &shell,
            "{\"user\":\"{{user}}\",\"roles\":[\"admin\"],\"n\":1.50}\n",
            cx,
        );
        click("format-json", cx);
        cx.simulate_keystrokes(keymap::SAVE);
        let golden = include_str!("../tests/golden/saved-json-body.toml");
        wait_until(cx, |_| std::fs::read_to_string(&file).unwrap() == golden);
        wait_until(cx, |cx| !tab_marks(&shell, cx)[0].1);
        let loaded = cx.update(|_, cx| {
            let view = shell.read(cx).collection_view.read(cx);
            view.collection()
                .unwrap()
                .request("get.toml")
                .unwrap()
                .clone()
        });
        assert_eq!(loaded, editor::for_saving(active_request(&shell, cx)));
    }

    /// The auth editor of the active tab.
    fn auth_editor(shell: &Entity<Shell>, cx: &mut VisualTestContext) -> Entity<AuthEditor> {
        cx.update(|_, cx| {
            let view = shell.read(cx).active().read(cx);
            view.auth_editor().expect("the Auth section showed").clone()
        })
    }

    /// Chooses `kind` in the editor's selector.
    fn select_auth(editor: &Entity<AuthEditor>, kind: AuthKind, cx: &mut VisualTestContext) {
        cx.update(|window, cx| {
            let select = editor.read(cx).kind_select().clone();
            select.update(cx, |select, cx| {
                select.set_selected_value(&kind.label().into(), window, cx);
                cx.notify();
            });
        });
        cx.run_until_parked();
    }

    /// Whether the input of `field` shows dots.
    fn masked(editor: &Entity<AuthEditor>, field: Field, cx: &mut VisualTestContext) -> bool {
        cx.update(|_, cx| {
            let input = editor.read(cx).input(field).read(cx);
            input.presentation().is_masked()
        })
    }

    /// Every file in `dir`, as one text.
    fn all_files(dir: &Path) -> String {
        let mut out = String::new();
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                out += &all_files(&path);
            } else {
                out += &std::fs::read_to_string(path).unwrap();
            }
        }
        out
    }

    #[gpui_kit::test]
    fn each_auth_type_saves_a_secrets_name_and_keeps_its_value(cx: &mut TestAppContext) {
        let api = collection_dir("auth");
        let config = scratch("auth");
        let keychain = Arc::new(TestKeychain::default());
        let (shell, cx) = open_with(&config, keychain.clone(), cx);
        open_collection(&shell, &api, cx);
        cx.executor().allow_parking();
        click("tree-get.toml", cx);
        click("section-auth", cx);
        let editor = auth_editor(&shell, cx);
        let start = request_file("Get items", "GET", "https://a.test/items");
        /// The kind, what is typed in which input, the credential's field
        /// and what the file gets.
        type Case<'a> = (AuthKind, &'a [(&'a str, &'a str)], Field, &'a str);
        let types: [Case; 3] = [
            (
                AuthKind::Bearer,
                &[("auth-token", "s3cr3t-1")],
                Field::Token,
                "type = \"bearer\"\ntoken = \"{{token}}\"\n",
            ),
            (
                AuthKind::Basic,
                &[("auth-username", "ada"), ("auth-password", "s3cr3t-2")],
                Field::Password,
                "type = \"basic\"\nusername = \"ada\"\npassword = \"{{password}}\"\n",
            ),
            (
                AuthKind::ApiKey,
                &[("auth-name", "X-Api-Key"), ("auth-key", "s3cr3t-3")],
                Field::Value,
                "type = \"api_key\"\nname = \"X-Api-Key\"\nvalue = \"{{x_api_key}}\"\n\
                 in = \"header\"\n",
            ),
        ];
        for (kind, typed, credential, file) in types {
            select_auth(&editor, kind, cx);
            for (selector, text) in typed {
                type_in(selector, text, cx);
            }
            // Hidden, until the button shows it.
            assert!(masked(&editor, credential, cx));
            assert!(bounds("auth-note", cx).is_some());
            click("auth-reveal", cx);
            assert!(!masked(&editor, credential, cx));
            click("auth-reveal", cx);
            assert!(masked(&editor, credential, cx));

            cx.simulate_keystrokes(keymap::SAVE);
            let expected = format!("{start}\n[auth]\n{file}");
            wait_until(cx, |_| read(&api, "get.toml") == expected);
            // The tab shows the name, which is no secret.
            wait_until(cx, |cx| {
                tab_marks(&shell, cx) == [("Get items".into(), false, false)]
            });
            assert!(!masked(&editor, credential, cx));
            assert!(bounds("auth-note", cx).is_none());
            assert!(bounds("auth-set-secret", cx).is_some());
        }
        let secret = |name: &str, value: &str| (name.to_owned(), value.to_owned());
        assert_eq!(
            keychain.all(),
            [
                secret("/password", "s3cr3t-2"),
                secret("/token", "s3cr3t-1"),
                secret("/x_api_key", "s3cr3t-3"),
            ]
        );
        let variables = "[variables]\ntoken = { secret = true }\n\
                         password = { secret = true }\nx_api_key = { secret = true }\n";
        assert!(read(&api, "collection.toml").ends_with(variables));
        // Neither the collection nor the app's own files have a value.
        type_in("auth-key", "s3cr3t-4", cx);
        wait_for_save(cx);
        let state = all_files(&config);
        assert!(state.contains("auth = { type = \"api_key\""), "{state}");
        assert!(!state.contains("s3cr3t") && !all_files(&api).contains("s3cr3t"));
    }

    #[gpui_kit::test]
    fn a_secrets_value_is_set_from_the_credential_that_uses_it(cx: &mut TestAppContext) {
        let api = collection_dir("set-secret");
        let collection = read(&api, "collection.toml") + "\n[variables]\nkey = { secret = true }\n";
        write(&api, "collection.toml", &collection);
        let keychain = Arc::new(TestKeychain::default());
        let (shell, cx) = open_with(&scratch("set-secret"), keychain.clone(), cx);
        open_collection(&shell, &api, cx);
        cx.executor().allow_parking();
        click("tree-get.toml", cx);
        click("section-auth", cx);
        let editor = auth_editor(&shell, cx);
        select_auth(&editor, AuthKind::Bearer, cx);
        type_in("auth-token", "{{other}}", cx);
        assert!(bounds("auth-set-secret", cx).is_none());
        cx.simulate_keystrokes(if cfg!(target_os = "macos") {
            "cmd-a"
        } else {
            "ctrl-a"
        });
        cx.simulate_input("{{key}}");
        click("auth-set-secret", cx);
        // Nothing typed yet: nothing to keep.
        click("save-secret", cx);
        cx.simulate_input("s3cr3t");
        click("save-secret", cx);
        wait_until(cx, |_| !keychain.all().is_empty());
        assert_eq!(keychain.all(), [("/key".to_owned(), "s3cr3t".to_owned())]);
        // It was declared: no file changes, and the request is not saved.
        assert_eq!(read(&api, "collection.toml"), collection);
        assert_eq!(tab_marks(&shell, cx), [("Get items".into(), true, false)]);
    }

    /// What the Auth section says of an auth with no fields.
    fn inherited(shell: &Entity<Shell>, cx: &mut VisualTestContext) -> String {
        let editor = auth_editor(shell, cx);
        cx.update(|_, cx| editor.read(cx).message().unwrap_or_default())
    }

    #[gpui_kit::test]
    fn folders_and_the_collection_have_an_auth_that_requests_inherit(cx: &mut TestAppContext) {
        let api = collection_dir("inherit");
        let keychain = Arc::new(TestKeychain::default());
        let (shell, cx) = open_with(&scratch("inherit"), keychain.clone(), cx);
        click("section-auth", cx);
        assert!(inherited(&shell, cx).contains("no collection"));
        open_collection(&shell, &api, cx);
        cx.executor().allow_parking();
        click("tree-users", cx);
        click("tree-users/log-in.toml", cx);
        click("section-auth", cx);
        assert_eq!(
            inherited(&shell, cx),
            "No auth is sent: the collection “Demo” has none."
        );

        // The dialog of the collection, then the folder's.
        for (dir, value, message, file, auth) in [
            (
                "",
                "s3cr3t-1",
                "Bearer token, set in the collection “Demo”.",
                "collection.toml",
                "[auth]\ntype = \"bearer\"\ntoken = \"{{token}}\"\n",
            ),
            (
                "users",
                "s3cr3t-2",
                "Bearer token, set in the folder “Users”.",
                "users/folder.toml",
                "[auth]\ntype = \"bearer\"\ntoken = \"{{token_2}}\"\n",
            ),
        ] {
            let editor = cx.update(|window, cx| {
                let view = shell.read(cx).collection_view.clone();
                view.update(cx, |view, cx| view.edit_auth(dir, window, cx))
                    .unwrap()
            });
            cx.run_until_parked();
            assert!(bounds("auth-dialog", cx).is_some());
            select_auth(&editor, AuthKind::Bearer, cx);
            type_in("auth-token", value, cx);
            click("save-auth", cx);
            wait_until(cx, |_| read(&api, file).contains(auth));
            wait_until(cx, |cx| inherited(&shell, cx) == message);
        }
        // The value of a secret, from the folder's dialog: another over it.
        cx.update(|window, cx| {
            let view = shell.read(cx).collection_view.clone();
            view.update(cx, |view, cx| view.edit_auth("users", window, cx));
        });
        cx.run_until_parked();
        click("auth-set-secret", cx);
        cx.simulate_input("s3cr3t-3");
        cx.simulate_keystrokes("enter");
        let values = || -> Vec<_> { keychain.all().into_iter().map(|(_, v)| v).collect() };
        wait_until(cx, |_| values() == ["s3cr3t-1", "s3cr3t-3"]);
        assert!(bounds("auth-dialog", cx).is_some());
        assert!(!all_files(&api).contains("s3cr3t"));
        assert_eq!(tab_marks(&shell, cx), [("Log in".into(), false, false)]);
        assert_eq!(active_request(&shell, cx).auth, Auth::Inherit);
    }

    /// [`collection_dir`] with the environments `ci` and `local`: `host` is
    /// defined only there, and `get.toml` uses it.
    fn environments_dir(test: &str) -> PathBuf {
        let api = collection_dir(test);
        for (stem, name) in [("ci", "CI"), ("local", "Local")] {
            let file = format!(
                "name = \"{name}\"\n\n[variables]\n# The server.\nhost = \"{stem}.test\"\n\
                 token = {{ secret = true }}\n"
            );
            write(&api, &format!("environments/{stem}.toml"), &file);
        }
        write(
            &api,
            "get.toml",
            &request_file("Get items", "GET", "https://{{host}}/items"),
        );
        api
    }

    fn active_environment(shell: &Entity<Shell>, cx: &mut VisualTestContext) -> Option<String> {
        cx.update(|_, cx| {
            let view = shell.read(cx).collection_view.read(cx);
            view.environment(cx).map(str::to_owned)
        })
    }

    /// Whether the variable in the active tab's URL resolves.
    fn url_resolves(shell: &Entity<Shell>, cx: &mut VisualTestContext) -> bool {
        let url = cx.update(|_, cx| shell.read(cx).active().read(cx).url_input().clone());
        marks(&url, cx).iter().all(|(_, resolved)| *resolved)
    }

    #[gpui_kit::test]
    fn the_environment_is_chosen_with_the_keys_and_remembered(cx: &mut TestAppContext) {
        let api = environments_dir("environment");
        let config = scratch("environment");
        let files = all_files(&api);
        {
            let (shell, cx) = open(&config, cx);
            assert!(bounds("environment", cx).is_none());
            open_collection(&shell, &api, cx);
            click("tree-get.toml", cx);
            focus_url(&shell, cx);
            assert!(!url_resolves(&shell, cx));

            // No environment, CI, Local.
            cx.simulate_keystrokes(keymap::SWITCH_ENVIRONMENT);
            cx.run_until_parked();
            cx.simulate_keystrokes("down down down enter");
            cx.run_until_parked();
            assert_eq!(active_environment(&shell, cx).as_deref(), Some("local"));
            assert!(url_resolves(&shell, cx));
            // The focus went back to the URL.
            cx.simulate_input("?a=1");
            assert_eq!(tabs(&shell, cx).0, ["https://{{host}}/items?a=1"]);

            // The same key closes the menu, and so does the button.
            for close in [true, false] {
                cx.simulate_keystrokes(keymap::SWITCH_ENVIRONMENT);
                cx.run_until_parked();
                let open = |cx: &mut VisualTestContext| {
                    cx.update(|_, cx| shell.read(cx).environments.read(cx).is_open())
                };
                assert!(open(cx));
                if close {
                    cx.simulate_keystrokes(keymap::SWITCH_ENVIRONMENT);
                    cx.run_until_parked();
                } else {
                    click("environment", cx);
                }
                assert!(!open(cx));
            }
            wait_for_save(cx);
        }
        // Nothing of it is in the collection.
        assert_eq!(all_files(&api), files);

        let (shell, cx) = open(&config, cx);
        assert_eq!(active_environment(&shell, cx).as_deref(), Some("local"));
        assert!(url_resolves(&shell, cx));
        // Its file goes: nothing resolves with it, and it comes back with it.
        cx.executor().allow_parking();
        let local = api.join("environments/local.toml");
        let away = config.join("local.toml");
        std::fs::rename(&local, &away).unwrap();
        wait_until(cx, |cx| active_environment(&shell, cx).is_none());
        wait_until(cx, |cx| !url_resolves(&shell, cx));
        std::fs::rename(&away, &local).unwrap();
        wait_until(cx, |cx| url_resolves(&shell, cx));
    }

    fn edit_environments(
        shell: &Entity<Shell>,
        cx: &mut VisualTestContext,
    ) -> Entity<VariablesDialog> {
        let dialog = cx.update(|window, cx| {
            let view = shell.read(cx).collection_view.clone();
            view.update(cx, |view, cx| view.edit_environments(window, cx))
        });
        cx.run_until_parked();
        dialog.unwrap()
    }

    const SELECT_ALL: &str = if cfg!(target_os = "macos") {
        "cmd-a"
    } else {
        "ctrl-a"
    };

    /// Types `text` in place of what the input has.
    fn retype(selector: &str, text: &str, cx: &mut VisualTestContext) {
        click(selector, cx);
        cx.simulate_keystrokes(SELECT_ALL);
        cx.simulate_input(text);
        cx.run_until_parked();
    }

    fn is_shown(selector: &str, cx: &mut VisualTestContext) -> bool {
        bounds(selector, cx).is_some()
    }

    #[gpui_kit::test]
    fn environments_are_edited_and_their_secrets_go_to_the_keychain(cx: &mut TestAppContext) {
        let api = environments_dir("edit-environments");
        let config = scratch("edit-environments");
        let keychain = Arc::new(TestKeychain::default());
        let (shell, cx) = open_with(&config, keychain.clone(), cx);
        open_collection(&shell, &api, cx);
        cx.executor().allow_parking();
        let dialog = edit_environments(&shell, cx);

        // CI: another name, and a value for its secret. Rows: host, token.
        retype("environment-name", "Pipeline", cx);
        type_in("variable-value-1", "s3cr3t-1", cx);
        let masked = |index: usize, cx: &mut VisualTestContext| {
            cx.update(|_, cx| {
                let input = dialog.read(cx).value_input(index).read(cx);
                input.presentation().is_masked()
            })
        };
        assert!(masked(1, cx) && !masked(0, cx));
        // Local, without saving first: a variable typed, then made a secret.
        click("environment-local", cx);
        retype("variable-value-0", "localhost", cx);
        click("add-variable", cx);
        cx.simulate_input("bad name");
        assert!(is_shown("variable-problem-2", cx));
        type_in("variable-value-2", "s3cr3t-2", cx);
        click("variable-secret-2", cx);
        assert!(masked(2, cx));
        // It cannot be saved like this, from another environment either.
        click("environment-ci", cx);
        click("save-variables", cx);
        assert!(is_shown("variable-problem-2", cx));
        retype("variable-name-2", "password", cx);
        click("save-variables", cx);
        wait_until(cx, |cx| !is_shown("variables-dialog", cx));

        assert_eq!(
            read(&api, "environments/ci.toml"),
            "name = \"Pipeline\"\n\n[variables]\n# The server.\nhost = \"ci.test\"\n\
             token = { secret = true }\n"
        );
        assert_eq!(
            read(&api, "environments/local.toml"),
            "name = \"Local\"\n\n[variables]\n# The server.\nhost = \"localhost\"\n\
             token = { secret = true }\npassword = { secret = true }\n"
        );
        let secret = |name: &str, value: &str| (name.to_owned(), value.to_owned());
        assert_eq!(
            keychain.all(),
            [
                secret("ci/token", "s3cr3t-1"),
                secret("local/password", "s3cr3t-2")
            ]
        );
        wait_for_save(cx);
        assert!(!all_files(&api).contains("s3cr3t") && !all_files(&config).contains("s3cr3t"));
    }

    #[gpui_kit::test]
    fn environments_are_created_duplicated_and_deleted(cx: &mut TestAppContext) {
        let api = collection_dir("new-environments");
        let config = scratch("new-environments");
        let (shell, cx) = open(&config, cx);
        open_collection(&shell, &api, cx);
        cx.executor().allow_parking();
        edit_environments(&shell, cx);

        // The first one is made to be used.
        click("new-environment", cx);
        cx.simulate_input("Pre prod");
        click("create-new", cx);
        wait_until(cx, |cx| is_shown("environment-pre-prod", cx));
        assert_eq!(active_environment(&shell, cx).as_deref(), Some("pre-prod"));
        click("add-variable", cx);
        cx.simulate_input("host");
        type_in("variable-value-0", "a.test", cx);
        // A copy would be of what is saved.
        click("duplicate-environment", cx);
        assert!(!is_shown("name-input", cx));
        click("save-variables", cx);
        wait_until(cx, |cx| !is_shown("variables-dialog", cx));

        edit_environments(&shell, cx);
        click("duplicate-environment", cx);
        cx.simulate_keystrokes("enter");
        wait_until(cx, |cx| is_shown("environment-pre-prod-copy", cx));
        assert_eq!(
            read(&api, "environments/pre-prod-copy.toml"),
            "name = \"Pre prod copy\"\n\n[variables]\nhost = \"a.test\"\n"
        );
        assert_eq!(active_environment(&shell, cx).as_deref(), Some("pre-prod"));

        // The active one goes to the trash: none is active.
        click("environment-pre-prod", cx);
        click("delete-environment", cx);
        cx.simulate_keystrokes("enter");
        wait_until(cx, |cx| !is_shown("environment-pre-prod", cx));
        assert!(config.join("trash/pre-prod.toml").exists());
        assert_eq!(active_environment(&shell, cx), None);
        assert!(is_shown("environment-pre-prod-copy", cx));
    }

    #[gpui_kit::test]
    fn variables_that_do_not_save_stay_in_the_dialog(cx: &mut TestAppContext) {
        let api = environments_dir("environment-conflict");
        let (shell, cx) = open(&scratch("environment-conflict"), cx);
        open_collection(&shell, &api, cx);
        cx.executor().allow_parking();
        edit_environments(&shell, cx);
        retype("variable-value-0", "mine.test", cx);
        // Changed on disk: the edit stays, and the dialog says so.
        write(
            &api,
            "environments/ci.toml",
            "name = \"CI\"\n\n[variables]\nhost = \"theirs.test\"\nextra = \"1\"\n",
        );
        wait_until(cx, |cx| is_shown("variables-changed", cx));
        click("save-variables", cx);
        wait_until(cx, |cx| !is_shown("variables-dialog", cx));
        assert_eq!(
            read(&api, "environments/ci.toml"),
            "name = \"CI\"\n\n[variables]\nhost = \"mine.test\"\ntoken = { secret = true }\n"
        );
    }

    #[gpui_kit::test]
    fn a_keychain_that_fails_keeps_what_was_typed(cx: &mut TestAppContext) {
        let api = environments_dir("environment-keychain");
        let keychain = Arc::new(TestKeychain::default());
        let (shell, cx) = open_with(&scratch("environment-keychain"), keychain.clone(), cx);
        open_collection(&shell, &api, cx);
        cx.executor().allow_parking();
        let before = all_files(&api);
        edit_environments(&shell, cx);
        retype("variable-value-0", "mine.test", cx);
        type_in("variable-value-1", REFUSED, cx);
        click("save-variables", cx);
        wait_until(cx, |cx| is_shown("variables-error", cx));
        assert!(is_shown("variables-dialog", cx));
        assert_eq!(all_files(&api), before);
        assert!(keychain.all().is_empty());

        // Both edits are still there to save.
        retype("variable-value-1", "s3cr3t", cx);
        click("save-variables", cx);
        wait_until(cx, |cx| !is_shown("variables-dialog", cx));
        assert!(read(&api, "environments/ci.toml").contains("mine.test"));
        assert_eq!(
            keychain.all(),
            [("ci/token".to_owned(), "s3cr3t".to_owned())]
        );
    }

    #[gpui_kit::test]
    fn folders_and_the_collection_have_variables(cx: &mut TestAppContext) {
        let api = collection_dir("folder-variables");
        let keychain = Arc::new(TestKeychain::default());
        let (shell, cx) = open_with(&scratch("folder-variables"), keychain.clone(), cx);
        open_collection(&shell, &api, cx);
        cx.executor().allow_parking();
        click("tree-users", cx);
        click("tree-users/log-in.toml", cx);
        focus_url(&shell, cx);
        cx.simulate_input("/{{user}}/{{key}}");
        assert!(!url_resolves(&shell, cx));
        for (dir, name, value) in [("users", "user", "ada"), ("", "key", "s3cr3t")] {
            cx.update(|window, cx| {
                let view = shell.read(cx).collection_view.clone();
                view.update(cx, |view, cx| view.edit_variables(dir, window, cx))
                    .unwrap();
            });
            cx.run_until_parked();
            assert!(!is_shown("new-environment", cx));
            click("add-variable", cx);
            cx.simulate_input(name);
            type_in("variable-value-0", value, cx);
            // Only the collection has secrets.
            assert_eq!(is_shown("variable-secret-0", cx), dir.is_empty());
            if dir.is_empty() {
                click("variable-secret-0", cx);
            }
            // Enter saves too.
            click("variable-value-0", cx);
            cx.simulate_keystrokes("enter");
            wait_until(cx, |cx| !is_shown("variables-dialog", cx));
        }
        assert_eq!(
            read(&api, "users/folder.toml"),
            "name = \"Users\"\n\n[variables]\nuser = \"ada\"\n"
        );
        assert!(read(&api, "collection.toml").ends_with("[variables]\nkey = { secret = true }\n"));
        assert_eq!(keychain.all(), [("/key".to_owned(), "s3cr3t".to_owned())]);
        // The tab with edits resolves them at once.
        assert!(url_resolves(&shell, cx));
    }

    /// A window whose requests go to the network, with what they need:
    /// bench-server's address, and the history in `<dir>/history.db`.
    fn open_online<'a>(
        dir: &Path,
        change: impl FnOnce(&mut Sender),
        cx: &'a mut TestAppContext,
    ) -> (
        Entity<Shell>,
        Arc<TestKeychain>,
        String,
        &'a mut VisualTestContext,
    ) {
        let server = xtask::server::spawn(0).unwrap();
        let engine = kerux_http::HttpEngine::start(kerux_http::Flavor::default()).unwrap();
        let keychain = Arc::new(TestKeychain::default());
        let history = Recorder::at(Some(dir.join("history.db")));
        let mut sender = Sender::new(Arc::new(engine), keychain.clone(), history);
        change(&mut sender);
        // The engine calls from its thread.
        cx.executor().allow_parking();
        let (shell, cx) = open_sending(dir, sender, keychain.clone(), cx);
        (shell, keychain, format!("http://{server}"), cx)
    }

    fn state(shell: &Entity<Shell>, cx: &mut VisualTestContext) -> RequestState {
        cx.update(|_, cx| shell.read(cx).active().read(cx).state().clone())
    }

    /// Waits for the request sent to end, and for the history to have
    /// `entries`. Returns them, the oldest first.
    fn wait_for_end(
        shell: &Entity<Shell>,
        dir: &Path,
        entries: usize,
        cx: &mut VisualTestContext,
    ) -> Vec<Entry> {
        // A refused connection takes Windows 2 s, and a name that does not
        // exist can take longer.
        wait_at_most(Duration::from_secs(40), cx, |cx| {
            state(shell, cx) != RequestState::Sending
        });
        let history = SqliteHistory::open(&dir.join("history.db"), 100).unwrap();
        let page = || history.page(&Filter::default(), None, 100).unwrap();
        wait_until(cx, |_| page().len() >= entries);
        let page = page();
        assert_eq!(page.len(), entries);
        page.iter()
            .rev()
            .map(|summary| history.entry(summary.id).unwrap().unwrap())
            .collect()
    }

    /// The body of the active tab's response.
    fn response_body(shell: &Entity<Shell>, cx: &mut VisualTestContext) -> String {
        cx.update(|_, cx| {
            let view = shell.read(cx).active().read(cx);
            String::from_utf8(view.response().expect("a response").body.clone()).unwrap()
        })
    }

    /// Types `url` in the active tab.
    fn type_url(shell: &Entity<Shell>, url: &str, cx: &mut VisualTestContext) {
        let view = cx.update(|_, cx| shell.read(cx).active().clone());
        cx.update(|window, cx| {
            view.update(cx, |view, cx| edit_request(view, "GET", url, window, cx));
        });
    }

    #[gpui_kit::test]
    fn a_request_is_sent_from_where_it_is(cx: &mut TestAppContext) {
        let api = environments_dir("send");
        let config = scratch("send");
        let (shell, keychain, server, cx) = open_online(&config, |_| {}, cx);
        write(
            &api,
            "environments/local.toml",
            &format!(
                "name = \"Local\"\n\n[variables]\nhost = \"{server}\"\n\
                 token = {{ secret = true }}\n"
            ),
        );
        write(
            &api,
            "users/folder.toml",
            "name = \"Users\"\n\n[variables]\nwho = \"ada\"\n\n\
             [auth]\ntype = \"bearer\"\ntoken = \"{{token}}\"\n",
        );
        write(
            &api,
            "users/log-in.toml",
            "name = \"Log in\"\nmethod = \"POST\"\n\
             url = \"{{host}}/respond?status=201&header=Set-Cookie:sid%3Dabc\"\n\n\
             [body]\ntype = \"json\"\ncontent = '{\"who\": \"{{who}}\"}'\n\n\
             [[asserts]]\nstatus = 201\n\n\
             [[asserts]]\njsonpath = \"$.who\"\nequals = \"bob\"\n",
        );
        keychain
            .0
            .lock()
            .unwrap()
            .insert("local/token".into(), Sensitive::new("s3cr3t-token"));
        open_collection(&shell, &api, cx);
        cx.update(|_, cx| {
            let view = shell.read(cx).collection_view.clone();
            view.update(cx, |view, cx| view.choose_environment(Some("local"), cx));
        });

        // The send key works from the tree, which keeps the focus.
        click("tree-users", cx);
        click("tree-users/log-in.toml", cx);
        cx.simulate_keystrokes(keymap::SEND);
        let entries = wait_for_end(&shell, &config, 1, cx);
        assert_eq!(state(&shell, cx), RequestState::Received);
        assert_eq!(response_body(&shell, cx), "{\"who\": \"ada\"}");
        let sent = &entries[0].request;
        assert_eq!(sent.method, "POST");
        assert!(sent.url.starts_with(&server), "{}", sent.url);
        assert!(
            sent.headers
                .contains(&("Authorization".into(), "Bearer ***".into())),
            "{:?}",
            sent.headers
        );
        assert_eq!(entries[0].result.as_ref().unwrap().status, 201);

        // Each tab shows its part.
        assert!(cx.debug_bounds("response-summary").is_some());
        assert!(cx.debug_bounds("response-lines").is_some());
        for tab in ["headers", "cookies", "timings"] {
            click(&format!("response-{tab}"), cx);
            assert!(is_shown(&format!("response-rows-{tab}"), cx), "{tab}");
            assert!(cx.debug_bounds("response-lines").is_none());
        }
        click("response-tests", cx);
        assert!(is_shown("test-passed-0", cx));
        assert!(is_shown("test-failed-1", cx));

        // An edit that is not saved is sent, with the cookie the first
        // response set; the tab chosen stays.
        type_url(&shell, "{{host}}/echo?who={{who}}", cx);
        cx.simulate_keystrokes(keymap::SEND);
        let entries = wait_for_end(&shell, &config, 2, cx);
        let echo = response_body(&shell, cx);
        for part in ["/echo?who=ada", "sid=abc", "Bearer s3cr3t-token"] {
            assert!(echo.contains(part), "{part} is not in {echo}");
        }
        let tab = cx.update(|_, cx| shell.read(cx).active().read(cx).response_tab());
        assert_eq!(tab, ResponseTab::Tests);
        // The history has none of the secret, which the server repeated.
        assert!(!format!("{entries:?}").contains("s3cr3t"));
        let kept = &entries[1].result.as_ref().unwrap().body;
        assert!(!String::from_utf8_lossy(kept).contains("s3cr3t"));
    }

    #[gpui_kit::test]
    fn a_request_without_a_response_says_why(cx: &mut TestAppContext) {
        let config = scratch("errors");
        let (shell, _, server, cx) = open_online(&config, |_| {}, cx);
        // A port nobody listens on any more.
        let closed = {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            listener.local_addr().unwrap()
        };
        let https = server.replace("http://", "https://");
        let cases = [
            (format!("http://{closed}/"), "cannot connect: "),
            (format!("{https}/"), "TLS error: "),
            (
                "http://kerux-test.invalid/".to_owned(),
                "cannot resolve host `kerux-test.invalid`: ",
            ),
        ];
        for (index, (url, expected)) in cases.iter().enumerate() {
            type_url(&shell, url, cx);
            cx.simulate_keystrokes(keymap::SEND);
            let entries = wait_for_end(&shell, &config, index + 1, cx);
            let RequestState::Failed(why) = state(&shell, cx) else {
                panic!("{url}: {:?}", state(&shell, cx));
            };
            let (at, why) = why.split_at(url.len());
            assert_eq!(at, url);
            assert!(why.starts_with(&format!(": {expected}")), "{url}: {why}");
            assert!(cx.debug_bounds("no-response").is_some());
            assert!(entries[index].result.is_err());
        }

        // Nothing goes out with a variable that has no value, so it is not
        // in the history.
        type_url(&shell, &format!("{server}/{{{{nope}}}}"), cx);
        cx.simulate_keystrokes(keymap::SEND);
        wait_for_end(&shell, &config, cases.len(), cx);
        assert_eq!(
            state(&shell, cx),
            RequestState::NotSent("unresolved variable: `nope` in the URL".into())
        );
        assert!(cx.debug_bounds("no-response").is_some());
    }

    #[gpui_kit::test]
    fn a_request_that_takes_too_long_says_so(cx: &mut TestAppContext) {
        let config = scratch("timeout");
        let limit = Duration::from_millis(200);
        let (shell, _, server, cx) =
            open_online(&config, |sender| sender.options.timeout = Some(limit), cx);
        cx.simulate_input(&format!("{server}/hang"));
        cx.simulate_keystrokes("enter");
        let entries = wait_for_end(&shell, &config, 1, cx);
        let why = HttpErrorKind::Timeout(limit).to_string();
        assert_eq!(
            state(&shell, cx),
            RequestState::Failed(format!("{server}/hang: {why}").into())
        );
        assert_eq!(entries[0].result, Err(why));
    }

    #[gpui_kit::test]
    fn esc_cancels_wherever_the_focus_is(cx: &mut TestAppContext) {
        let api = collection_dir("esc");
        let config = scratch("esc");
        let (shell, _, server, cx) = open_online(&config, |_| {}, cx);
        open_collection(&shell, &api, cx);
        click("tree-get.toml", cx);
        type_url(&shell, &format!("{server}/hang"), cx);
        let hang = |entries: usize, cx: &mut VisualTestContext| {
            cx.simulate_keystrokes(keymap::SEND);
            // Until it is on its way.
            wait_until(cx, |cx| {
                cx.update(|_, cx| shell.read(cx).active().read(cx).is_sent())
            });
            assert_eq!(state(&shell, cx), RequestState::Sending);
            cx.simulate_keystrokes("escape");
            assert_eq!(state(&shell, cx), RequestState::Cancelled);
            let entries = wait_for_end(&shell, &config, entries, cx);
            assert_eq!(entries.last().unwrap().result, Err("cancelled".into()));
        };
        // In the tree, in the URL and in the body's code editor.
        hang(1, cx);
        focus_url(&shell, cx);
        hang(2, cx);
        click("section-body", cx);
        select_body(&shell, Kind::Json, cx);
        paste_body(&shell, "{}", cx);
        hang(3, cx);
        // The keys did nothing else.
        let body = active_request(&shell, cx).body;
        assert_eq!(
            body,
            Some(kerux_core::model::Body::Json {
                content: "{}".into()
            })
        );
        // With nothing in flight, Esc leaves things as they are.
        cx.simulate_keystrokes("escape");
        assert_eq!(state(&shell, cx), RequestState::Cancelled);
    }

    #[gpui_kit::test]
    fn a_history_that_fails_is_told_once(cx: &mut TestAppContext) {
        let config = scratch("no-history");
        // A folder where the file should be.
        std::fs::create_dir_all(config.join("history.db")).unwrap();
        let (shell, _, server, cx) = open_online(&config, |_| {}, cx);
        cx.simulate_input(&format!("{server}/echo"));
        cx.simulate_keystrokes("enter");
        wait_until(cx, |cx| cx.debug_bounds("notice").is_some());
        // The response is shown all the same.
        assert_eq!(state(&shell, cx), RequestState::Received);
        shell.update(cx, |shell, cx| {
            shell.notice = None;
            cx.notify();
        });
        cx.simulate_keystrokes("enter");
        wait_until(cx, |cx| state(&shell, cx) == RequestState::Received);
        // Time for the second failure to arrive.
        for _ in 0..20 {
            std::thread::sleep(Duration::from_millis(10));
            cx.run_until_parked();
        }
        assert!(cx.debug_bounds("notice").is_none());
    }
}
