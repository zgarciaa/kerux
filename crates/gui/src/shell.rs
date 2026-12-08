//! The window: title bar, sidebar, and the open requests as tabs.
//!
//! The shell owns the tabs (`kerux_core::view::tabs`), the dividers and the
//! theme, and tells the [`Store`] what to keep for the next run.

use std::sync::Arc;

use gpui_kit::component::{
    ActiveTheme as _, IconName, Selectable as _, Sizable as _, TitleBar,
    button::{Button, ButtonVariants as _},
    menu::DropdownMenu as _,
    tab::{Tab, TabBar},
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    Anchor, App, AppContext as _, Context, DragMoveEvent, Entity, FocusHandle, Focusable,
    FontWeight, InteractiveElement as _, IntoElement, ParentElement as _, Render, ScrollHandle,
    SharedString, Styled as _, Subscription, Window, div, px, relative,
};
use kerux_core::HttpClient;
use kerux_core::app::{Draft, FONT_SIZES, Settings, ThemeChoice};
use kerux_core::view::tabs::{Tabs, draft_title};

use crate::split::{DragSidebar, Layout, sidebar_handle};
use crate::store::{Loaded, SaveFailed, Store};
use crate::{
    CloseTab, DarkTheme, LargerText, LightTheme, NewTab, RequestView, SmallerText, SystemTheme,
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
    /// Its title and the saved state follow the method and the URL.
    _changed: Subscription,
}

/// The window's content.
pub struct Shell {
    focus_handle: FocusHandle,
    client: Arc<dyn HttpClient>,
    store: Entity<Store>,
    layout: Entity<Layout>,
    tabs: Tabs<OpenTab>,
    tab_scroll: ScrollHandle,
    panel: Panel,
    /// A problem to tell the user about, until it is dismissed.
    notice: Option<SharedString>,
    _subscriptions: Vec<Subscription>,
}

impl Shell {
    pub(crate) fn new(
        client: Arc<dyn HttpClient>,
        loaded: Loaded,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let notice = loaded.error.clone().map(SharedString::from);
        let store = Store::new(loaded, cx);
        let state = store.read(cx).state().clone();
        let layout = cx.new(|_| Layout::new(&state));

        let open = state
            .tabs
            .iter()
            .map(|draft| open_tab(client.clone(), &layout, draft, window, cx))
            .collect();
        let tabs = Tabs::restore(open, state.active_tab).unwrap_or_else(|| {
            Tabs::new(open_tab(
                client.clone(),
                &layout,
                &Draft::default(),
                window,
                cx,
            ))
        });

        let subscriptions = vec![
            cx.observe_window_appearance(window, |this, window, cx| this.apply_theme(window, cx)),
            cx.observe(&layout, |this, _, cx| this.changed(cx)),
            cx.subscribe(&store, |this, _, SaveFailed(why), cx| {
                this.notice = Some(why.clone().into());
                cx.notify();
            }),
        ];
        let this = Self {
            focus_handle: cx.focus_handle(),
            client,
            store,
            layout,
            tabs,
            tab_scroll: ScrollHandle::new(),
            panel: Panel::Collection,
            notice,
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
            .map(|tab| tab.view.read(cx).draft(cx))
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
        let tab = open_tab(
            self.client.clone(),
            &self.layout,
            &Draft::default(),
            window,
            cx,
        );
        self.tabs.open(tab);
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
        let blank = || {
            open_tab(
                self.client.clone(),
                &self.layout,
                &Draft::default(),
                window,
                cx,
            )
        };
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
                div().pr_2().child(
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
                                .menu_with_check("Dark", of(ThemeChoice::Dark), Box::new(DarkTheme))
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
        let empty = match self.panel {
            Panel::Collection => "No collection open.",
            Panel::History => "The history is empty.",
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
            .child(
                div()
                    .px_4()
                    .py_2()
                    .text_color(theme.muted_foreground)
                    .child(empty),
            )
    }

    fn render_tab(&self, index: usize, cx: &Context<Self>) -> Tab {
        let draft = self.tabs.items()[index].view.read(cx).draft(cx);
        let title = match draft_title(&draft.url) {
            title if title.is_empty() => "New request".to_owned(),
            title => title,
        };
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

/// A tab with `draft` in it.
fn open_tab(
    client: Arc<dyn HttpClient>,
    layout: &Entity<Layout>,
    draft: &Draft,
    window: &mut Window,
    cx: &mut Context<Shell>,
) -> OpenTab {
    let view = cx.new(|cx| RequestView::new(client, layout.clone(), draft, window, cx));
    OpenTab {
        _changed: cx.observe(&view, |this, _, cx| this.changed(cx)),
        view,
    }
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

    use gpui_kit::component::Root;
    use gpui_kit::{
        Modifiers, MouseButton, Pixels, Point, TestAppContext, VisualTestContext, point,
    };
    use kerux_core::app::State;
    use kerux_core::{PreparedRequest, RequestHandle};
    use kerux_storage::AppFiles;

    use super::*;
    use crate::keymap;

    /// The shell's tests send nothing.
    struct NoClient;

    impl HttpClient for NoClient {
        fn send(&self, _: PreparedRequest) -> RequestHandle {
            unreachable!("nothing is sent")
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
        cx.update(crate::init);
        let loaded = Store::load(Some(AppFiles::new(dir)));
        let mut shell = None;
        let (_root, cx) = cx.add_window_view(|window, cx| {
            let view = cx.new(|cx| Shell::new(Arc::new(NoClient), loaded, window, cx));
            shell = Some(view.clone());
            Root::new(view, window, cx)
        });
        cx.run_until_parked();
        (shell.unwrap(), cx)
    }

    fn center(selector: &'static str, cx: &mut VisualTestContext) -> Point<Pixels> {
        cx.debug_bounds(selector)
            .unwrap_or_else(|| panic!("{selector} was not rendered"))
            .center()
    }

    fn click(selector: &'static str, cx: &mut VisualTestContext) {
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
                .map(|tab| tab.view.read(cx).draft(cx).url)
                .collect();
            (urls, shell.tabs.active_index())
        })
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
    fn the_sidebar_switches_panels(cx: &mut TestAppContext) {
        let (shell, cx) = open(&scratch("panels"), cx);
        click("panel-history", cx);
        assert_eq!(cx.update(|_, cx| shell.read(cx).panel), Panel::History);
        click("panel-collection", cx);
        assert_eq!(cx.update(|_, cx| shell.read(cx).panel), Panel::Collection);
    }
}
