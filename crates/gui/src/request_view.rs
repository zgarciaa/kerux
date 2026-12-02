//! The request view: method, URL, Send, and the response pane.

use gpui_kit::component::{
    ActiveTheme as _, IndexPath,
    button::{Button, ButtonVariants as _},
    input::{Input, InputEvent, InputState},
    select::{Select, SelectState},
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, SharedString, Styled as _,
    Subscription, Window, div,
};

use crate::{Send, bench};

/// Key context of the request view, for key bindings.
pub(crate) const KEY_CONTEXT: &str = "RequestView";

/// The methods the selector offers, in menu order. The first is the default.
pub const METHODS: [&str; 7] = ["GET", "POST", "PUT", "PATCH", "DELETE", "HEAD", "OPTIONS"];

/// Emitted when the `Send` action runs in a request view. Milestone 5 hands
/// it to the engine thread.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SendRequested {
    pub method: SharedString,
    pub url: SharedString,
}

/// One request: the bar with method, URL and Send, and the response pane.
pub struct RequestView {
    focus_handle: FocusHandle,
    method: Entity<SelectState<Vec<&'static str>>>,
    url: Entity<InputState>,
    _subscriptions: Vec<Subscription>,
}

impl RequestView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let method =
            cx.new(|cx| SelectState::new(METHODS.to_vec(), Some(IndexPath::default()), window, cx));
        let url = cx.new(|cx| InputState::new(window, cx).placeholder("https://example.com"));
        // Enter in the URL input sends, as in a browser's address bar. The
        // input also reports the send key (ctrl/cmd-enter) as a secondary
        // `PressEnter`; that one is left to the key binding, or Send would
        // fire twice.
        let on_enter = cx.subscribe_in(&url, window, |this, _, event, window, cx| {
            if let InputEvent::PressEnter {
                secondary: false, ..
            } = event
            {
                dispatch_send(&this.focus_handle, window, cx);
            }
        });
        url.update(cx, |url, cx| url.focus(window, cx));

        Self {
            focus_handle: cx.focus_handle(),
            method,
            url,
            _subscriptions: vec![on_enter],
        }
    }

    /// The selected method.
    pub fn method(&self, cx: &App) -> &'static str {
        self.method
            .read(cx)
            .selected_value()
            .copied()
            .unwrap_or(METHODS[0])
    }

    /// The method selector's state.
    pub fn method_select(&self) -> &Entity<SelectState<Vec<&'static str>>> {
        &self.method
    }

    fn on_send(&mut self, _: &Send, _: &mut Window, cx: &mut Context<Self>) {
        let request = SendRequested {
            method: self.method(cx).into(),
            url: self.url.read(cx).value().trim().to_string().into(),
        };
        cx.emit(request);
    }
}

/// Dispatches `Send` on the request view's element, so it reaches `on_send`
/// even when nothing inside the view has focus. Deferred, because the handler
/// updates the view and the caller may be updating it already.
fn dispatch_send(focus_handle: &FocusHandle, window: &mut Window, cx: &mut App) {
    let focus_handle = focus_handle.clone();
    window.defer(cx, move |window, cx| {
        focus_handle.dispatch_action(&Send, window, cx);
    });
}

impl EventEmitter<SendRequested> for RequestView {}

impl Focusable for RequestView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for RequestView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        bench::frame_begin();
        let theme = cx.theme();
        let send = Button::new("send").primary().label("Send").on_click({
            let focus_handle = self.focus_handle.clone();
            move |_, window, cx| dispatch_send(&focus_handle, window, cx)
        });

        let bar = div()
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .child(
                div()
                    .w_32()
                    .flex_none()
                    .child(Select::new(&self.method).accessibility_label("Method")),
            )
            .child(div().flex_1().child(Input::new(&self.url)))
            .child(div().debug_selector(|| "send-button".into()).child(send));

        let response = div()
            .flex()
            .flex_1()
            .items_center()
            .justify_center()
            .border_1()
            .border_color(theme.border)
            .rounded(theme.radius)
            .text_color(theme.muted_foreground)
            .child("Send a request to see the response here.");

        div()
            .id("request-view")
            .key_context(KEY_CONTEXT)
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::on_send))
            .flex()
            .flex_col()
            .size_full()
            .p_3()
            .gap_3()
            .bg(theme.background)
            .text_color(theme.foreground)
            .child(bar)
            .child(response)
            .when(bench::enabled(), |this| {
                this.child(bench::frame_end(self.url.focus_handle(cx)))
            })
    }
}

#[cfg(test)]
mod tests {
    use std::{cell::RefCell, rc::Rc};

    use gpui_kit::component::{IndexPath, Root};
    use gpui_kit::{Entity, Modifiers, TestAppContext, VisualTestContext};

    use super::*;

    /// Opens a request view in a test window and records what it sends.
    fn open(
        cx: &mut TestAppContext,
    ) -> (
        Entity<RequestView>,
        Rc<RefCell<Vec<SendRequested>>>,
        &mut VisualTestContext,
    ) {
        cx.update(crate::init);
        let mut view = None;
        let (_root, cx) = cx.add_window_view(|window, cx| {
            let request = cx.new(|cx| RequestView::new(window, cx));
            view = Some(request.clone());
            Root::new(request, window, cx)
        });
        let view = view.unwrap();
        let sent = Rc::new(RefCell::new(Vec::new()));
        cx.update(|_, cx| {
            let sent = sent.clone();
            cx.subscribe(&view, move |_, event: &SendRequested, _| {
                sent.borrow_mut().push(event.clone());
            })
            .detach();
        });
        cx.run_until_parked();
        (view, sent, cx)
    }

    fn select_method(view: &Entity<RequestView>, method: &str, cx: &mut VisualTestContext) {
        let row = METHODS.iter().position(|m| *m == method).unwrap();
        cx.update(|window, cx| {
            let select = view.read(cx).method_select().clone();
            select.update(cx, |select, cx| {
                select.set_selected_index(Some(IndexPath::default().row(row)), window, cx);
            });
        });
    }

    #[gpui_kit::test]
    fn clicking_send_fires_send_with_method_and_url(cx: &mut TestAppContext) {
        let (view, sent, cx) = open(cx);
        select_method(&view, "POST", cx);

        // The URL input has focus when the view opens.
        cx.simulate_input("https://example.com/items?page=2");
        let send = cx
            .debug_bounds("send-button")
            .expect("the Send button was not rendered");
        cx.simulate_click(send.center(), Modifiers::default());
        cx.run_until_parked();

        assert_eq!(
            *sent.borrow(),
            [SendRequested {
                method: "POST".into(),
                url: "https://example.com/items?page=2".into(),
            }]
        );
    }

    #[gpui_kit::test]
    fn enter_and_the_send_key_fire_send(cx: &mut TestAppContext) {
        let (_view, sent, cx) = open(cx);

        cx.simulate_input("  http://localhost:8080/health ");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        cx.simulate_keystrokes(crate::SEND_KEY);
        cx.run_until_parked();

        let expected = SendRequested {
            method: "GET".into(),
            url: "http://localhost:8080/health".into(),
        };
        assert_eq!(*sent.borrow(), [expected.clone(), expected]);
    }
}
