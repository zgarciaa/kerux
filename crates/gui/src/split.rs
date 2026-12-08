//! The two dividers of the window: sidebar | tab, and request editor over
//! response.
//!
//! Not gpui-component's resizable panels: those keep pixels and settle on a
//! second frame, and what is restored here is the editor's share of the tab,
//! whatever the window's size.

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::{
    App, AppContext as _, Context, CursorStyle, Div, Empty, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, Stateful, StatefulInteractiveElement as _, Styled as _, Window,
    div, px,
};
use kerux_core::app::{EDITOR_RATIOS, SIDEBAR_WIDTHS, State};

/// How wide the area that takes the pointer is, centered on the line.
const HIT: f32 = 8.;

/// Where the dividers are. One for the window: every tab has the same split.
pub(crate) struct Layout {
    pub(crate) sidebar_width: f32,
    pub(crate) editor_ratio: f32,
}

impl Layout {
    pub(crate) fn new(state: &State) -> Self {
        Layout {
            sidebar_width: state.sidebar_width,
            editor_ratio: state.editor_ratio,
        }
    }

    /// Puts the sidebar's edge at `width`, or as near as it can be.
    pub(crate) fn drag_sidebar(&mut self, width: f32, cx: &mut Context<Self>) {
        // Whole pixels: the state file says `240.0`, not `240.33334`.
        let width = width.round();
        self.sidebar_width = width.clamp(*SIDEBAR_WIDTHS.start(), *SIDEBAR_WIDTHS.end());
        cx.notify();
    }

    /// Gives the editor `ratio` of the tab's height, or as near as it can.
    pub(crate) fn drag_editor(&mut self, ratio: f32, cx: &mut Context<Self>) {
        let ratio = (ratio * 1000.).round() / 1000.;
        self.editor_ratio = ratio.clamp(*EDITOR_RATIOS.start(), *EDITOR_RATIOS.end());
        cx.notify();
    }
}

/// What is dragged: the sidebar's edge. Nothing is drawn under the pointer.
pub(crate) struct DragSidebar;

/// What is dragged: the line between the editor and the response.
pub(crate) struct DragEditor;

impl Render for DragSidebar {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Empty
    }
}

impl Render for DragEditor {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Empty
    }
}

/// The sidebar's divider. The caller places its `left` at the edge, and adds
/// it after the panels so that it is over them.
pub(crate) fn sidebar_handle(cx: &App) -> Stateful<Div> {
    let line = div().mx_auto().w(px(1.)).h_full().bg(cx.theme().border);
    handle("sidebar-handle", CursorStyle::ResizeLeftRight, line, cx)
        .top_0()
        .bottom_0()
        .w(px(HIT))
        .ml(px(-HIT / 2.))
        .on_drag(DragSidebar, |_, _, _, cx| cx.new(|_| DragSidebar))
}

/// The editor's divider, placed by its `top`.
pub(crate) fn editor_handle(cx: &App) -> Stateful<Div> {
    let line = div().my_auto().h(px(1.)).w_full().bg(cx.theme().border);
    handle("editor-handle", CursorStyle::ResizeUpDown, line, cx)
        .flex()
        .flex_col()
        .left_0()
        .right_0()
        .h(px(HIT))
        .mt(px(-HIT / 2.))
        .on_drag(DragEditor, |_, _, _, cx| cx.new(|_| DragEditor))
}

fn handle(id: &'static str, cursor: CursorStyle, line: Div, cx: &App) -> Stateful<Div> {
    let active = cx.theme().drag_border;
    div()
        .id(id)
        .debug_selector(move || id.into())
        .absolute()
        .occlude()
        .cursor(cursor)
        .group(id)
        .child(line.group_hover(id, move |line| line.bg(active)))
}
