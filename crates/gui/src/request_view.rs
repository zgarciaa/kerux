//! The request view: method, URL, Send / Cancel, and the response pane.
//!
//! Send hands the request to the `HttpClient` (the engine thread in the app)
//! and awaits its handle in a foreground task, so the UI thread never waits
//! on the network. Cancel aborts it.

use std::sync::Arc;
use std::time::Duration;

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
    Subscription, Task, Window, div,
};
use kerux_core::{Canceller, HttpClient, HttpError, PreparedRequest, Response};

use crate::{Cancel, Send, bench};

/// Key context of the request view, for key bindings.
pub(crate) const KEY_CONTEXT: &str = "RequestView";

/// The methods the selector offers, in menu order. The first is the default.
pub const METHODS: [&str; 7] = ["GET", "POST", "PUT", "PATCH", "DELETE", "HEAD", "OPTIONS"];

/// Emitted when the `Send` action runs in a request view, just before the
/// request goes to the client.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SendRequested {
    pub method: SharedString,
    pub url: SharedString,
}

/// Where the view's request is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RequestState {
    /// Nothing sent yet.
    Idle,
    /// Sent; the response has not arrived.
    Sending,
    /// A response arrived. Only its summary is kept until the viewer
    /// (milestone 6).
    Received {
        status: u16,
        bytes: usize,
        elapsed: Duration,
    },
    /// The request failed.
    Failed(SharedString),
    Cancelled,
}

impl RequestState {
    /// A short name, for the bench acks.
    pub fn name(&self) -> &'static str {
        match self {
            RequestState::Idle => "idle",
            RequestState::Sending => "sending",
            RequestState::Received { .. } => "received",
            RequestState::Failed(_) => "failed",
            RequestState::Cancelled => "cancelled",
        }
    }

    fn finished(result: Result<Response, HttpError>) -> Self {
        match result {
            Ok(response) => RequestState::Received {
                status: response.status,
                bytes: response.body.len(),
                elapsed: response.elapsed,
            },
            Err(HttpError::Cancelled) => RequestState::Cancelled,
            Err(err) => RequestState::Failed(err.to_string().into()),
        }
    }

    /// What the response pane says.
    fn message(&self) -> SharedString {
        match self {
            RequestState::Idle => "Send a request to see the response here.".into(),
            RequestState::Sending => "Sending…".into(),
            RequestState::Received {
                status,
                bytes,
                elapsed,
            } => format!("{status} · {bytes} bytes · {} ms", elapsed.as_millis()).into(),
            RequestState::Failed(why) => why.clone(),
            RequestState::Cancelled => "Cancelled.".into(),
        }
    }
}

/// The request being sent: the task that awaits it and its canceller.
struct InFlight {
    canceller: Canceller,
    _task: Task<()>,
}

/// One request: the bar with method, URL and Send, and the response pane.
pub struct RequestView {
    focus_handle: FocusHandle,
    method: Entity<SelectState<Vec<&'static str>>>,
    url: Entity<InputState>,
    client: Arc<dyn HttpClient>,
    state: RequestState,
    in_flight: Option<InFlight>,
    _subscriptions: Vec<Subscription>,
}

impl RequestView {
    pub fn new(client: Arc<dyn HttpClient>, window: &mut Window, cx: &mut Context<Self>) -> Self {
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
            client,
            state: RequestState::Idle,
            in_flight: None,
            _subscriptions: vec![on_enter],
        }
    }

    /// Where the request is.
    pub fn state(&self) -> &RequestState {
        &self.state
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
        self.send(cx);
    }

    fn on_cancel(&mut self, _: &Cancel, _: &mut Window, cx: &mut Context<Self>) {
        self.cancel(cx);
    }

    /// Sends the method and URL in the bar. A request still in flight is
    /// cancelled first.
    fn send(&mut self, cx: &mut Context<Self>) {
        let request = SendRequested {
            method: self.method(cx).into(),
            url: self.url.read(cx).value().trim().to_string().into(),
        };
        cx.emit(request.clone());

        if let Some(in_flight) = self.in_flight.take() {
            in_flight.canceller.cancel();
        }
        let handle = self.client.send(PreparedRequest::new(
            request.method.to_string(),
            request.url.to_string(),
        ));
        let canceller = handle.canceller();
        let task = cx.spawn(async move |this, cx| {
            let result = handle.await;
            // Gone if the view was closed meanwhile.
            let _ = this.update(cx, |this, cx| {
                this.in_flight = None;
                this.state = RequestState::finished(result);
                cx.notify();
            });
        });
        self.in_flight = Some(InFlight {
            canceller,
            _task: task,
        });
        self.state = RequestState::Sending;
        cx.notify();
    }

    /// Cancels the request in flight, if any. The view shows it at once,
    /// without waiting for the engine. Returns whether there was one.
    fn cancel(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(in_flight) = self.in_flight.take() else {
            return false;
        };
        // Dropping the task would cancel too, but only when the executor
        // gets to it; this aborts the engine's task now.
        in_flight.canceller.cancel();
        self.state = RequestState::Cancelled;
        cx.notify();
        true
    }

    /// Bench op `send <url>`: puts `url` in the bar and sends it.
    pub(crate) fn bench_send(&mut self, url: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.url
            .update(cx, |input, cx| input.set_value(url.to_owned(), window, cx));
        self.send(cx);
    }

    /// Bench op `cancel`. A frame follows even when nothing was in flight,
    /// so the op is always acked.
    pub(crate) fn bench_cancel(&mut self, cx: &mut Context<Self>) {
        if !self.cancel(cx) {
            cx.notify();
        }
    }
}

/// Dispatches `Send` on the request view's element, so it reaches `on_send`
/// even when nothing inside the view has focus. Deferred, because the handler
/// updates the view and the caller may be updating it already.
fn dispatch_send(focus_handle: &FocusHandle, window: &mut Window, cx: &mut App) {
    dispatch(focus_handle, Send, window, cx);
}

/// The same for any action of the view (`Cancel`).
fn dispatch(
    focus_handle: &FocusHandle,
    action: impl gpui_kit::Action,
    window: &mut Window,
    cx: &mut App,
) {
    let focus_handle = focus_handle.clone();
    window.defer(cx, move |window, cx| {
        focus_handle.dispatch_action(&action, window, cx);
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
        let focus_handle = self.focus_handle.clone();
        // While a request is in flight the button cancels it.
        let button = if self.in_flight.is_some() {
            div().debug_selector(|| "cancel-button".into()).child(
                Button::new("cancel")
                    .label("Cancel")
                    .on_click(move |_, window, cx| dispatch(&focus_handle, Cancel, window, cx)),
            )
        } else {
            div().debug_selector(|| "send-button".into()).child(
                Button::new("send")
                    .primary()
                    .label("Send")
                    .on_click(move |_, window, cx| dispatch_send(&focus_handle, window, cx)),
            )
        };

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
            .child(button);

        let response = div()
            .flex()
            .flex_1()
            .items_center()
            .justify_center()
            .border_1()
            .border_color(theme.border)
            .rounded(theme.radius)
            .text_color(theme.muted_foreground)
            .child(self.state.message());

        div()
            .id("request-view")
            .key_context(KEY_CONTEXT)
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::on_send))
            .on_action(cx.listener(Self::on_cancel))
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
                this.child(bench::frame_end(
                    self.url.focus_handle(cx),
                    self.state.name(),
                ))
            })
    }
}

#[cfg(test)]
mod tests {
    use std::future::poll_fn;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::task::{Poll, Waker};
    use std::{cell::RefCell, rc::Rc};

    use gpui_kit::component::{IndexPath, Root};
    use gpui_kit::{Entity, Modifiers, TestAppContext, VisualTestContext};
    use kerux_core::RequestHandle;

    use super::*;

    /// One request sent to the fake client: its result is set by the test.
    #[derive(Default)]
    struct Pending {
        result: Mutex<Option<Result<Response, HttpError>>>,
        waker: Mutex<Option<Waker>>,
        aborted: AtomicBool,
    }

    /// An `HttpClient` whose requests wait until the test resolves them.
    #[derive(Default)]
    struct FakeClient {
        sent: Mutex<Vec<(PreparedRequest, Arc<Pending>)>>,
    }

    impl FakeClient {
        fn sent(&self) -> usize {
            self.sent.lock().unwrap().len()
        }

        fn request(&self, i: usize) -> PreparedRequest {
            self.sent.lock().unwrap()[i].0.clone()
        }

        fn aborted(&self, i: usize) -> bool {
            self.sent.lock().unwrap()[i]
                .1
                .aborted
                .load(Ordering::SeqCst)
        }

        fn resolve(&self, i: usize, result: Result<Response, HttpError>) {
            let pending = self.sent.lock().unwrap()[i].1.clone();
            *pending.result.lock().unwrap() = Some(result);
            if let Some(waker) = pending.waker.lock().unwrap().take() {
                waker.wake();
            }
        }
    }

    impl HttpClient for FakeClient {
        fn send(&self, request: PreparedRequest) -> RequestHandle {
            let pending = Arc::new(Pending::default());
            self.sent.lock().unwrap().push((request, pending.clone()));
            let waiting = pending.clone();
            RequestHandle::new(
                poll_fn(move |task| match waiting.result.lock().unwrap().take() {
                    Some(result) => Poll::Ready(result),
                    None => {
                        *waiting.waker.lock().unwrap() = Some(task.waker().clone());
                        Poll::Pending
                    }
                }),
                move || pending.aborted.store(true, Ordering::SeqCst),
            )
        }
    }

    /// The `SendRequested` events a view emitted, in order.
    type SentEvents = Rc<RefCell<Vec<SendRequested>>>;

    /// Opens a request view in a test window with a fake client, and records
    /// what it sends.
    fn open(
        cx: &mut TestAppContext,
    ) -> (
        Entity<RequestView>,
        SentEvents,
        Arc<FakeClient>,
        &mut VisualTestContext,
    ) {
        cx.update(crate::init);
        let client = Arc::new(FakeClient::default());
        let mut view = None;
        let (_root, cx) = cx.add_window_view(|window, cx| {
            let request = cx.new(|cx| RequestView::new(client.clone(), window, cx));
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
        (view, sent, client, cx)
    }

    fn state(view: &Entity<RequestView>, cx: &mut VisualTestContext) -> RequestState {
        cx.update(|_, cx| view.read(cx).state().clone())
    }

    /// Clicks the element with a debug selector.
    fn click(selector: &'static str, cx: &mut VisualTestContext) {
        let bounds = cx
            .debug_bounds(selector)
            .unwrap_or_else(|| panic!("{selector} was not rendered"));
        cx.simulate_click(bounds.center(), Modifiers::default());
        cx.run_until_parked();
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
        let (view, sent, _client, cx) = open(cx);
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
        let (_view, sent, _client, cx) = open(cx);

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

    #[gpui_kit::test]
    fn send_then_cancel_then_send_again(cx: &mut TestAppContext) {
        let (view, _sent, client, cx) = open(cx);
        assert_eq!(state(&view, cx), RequestState::Idle);

        cx.simulate_input("http://localhost:8787/hang");
        click("send-button", cx);
        assert_eq!(state(&view, cx), RequestState::Sending);
        assert_eq!(client.sent(), 1);
        assert_eq!(
            client.request(0),
            PreparedRequest::new("GET", "http://localhost:8787/hang")
        );

        // While sending, the button cancels.
        click("cancel-button", cx);
        assert_eq!(state(&view, cx), RequestState::Cancelled);
        assert!(client.aborted(0), "the client's request was not aborted");

        // A result that arrives after the cancel changes nothing.
        client.resolve(0, Err(HttpError::Network("late".into())));
        cx.run_until_parked();
        assert_eq!(state(&view, cx), RequestState::Cancelled);

        // A second Send works, and its response is shown.
        click("send-button", cx);
        assert_eq!(state(&view, cx), RequestState::Sending);
        assert_eq!(client.sent(), 2);
        client.resolve(
            1,
            Ok(Response {
                status: 200,
                headers: Vec::new(),
                body: b"{}".to_vec(),
                truncated: false,
                elapsed: Duration::from_millis(7),
            }),
        );
        cx.run_until_parked();
        assert_eq!(
            state(&view, cx),
            RequestState::Received {
                status: 200,
                bytes: 2,
                elapsed: Duration::from_millis(7),
            }
        );
        assert!(!client.aborted(1));
    }

    #[gpui_kit::test]
    fn a_failed_request_shows_its_error(cx: &mut TestAppContext) {
        let (view, _sent, client, cx) = open(cx);
        cx.simulate_input("http://localhost:1/");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        client.resolve(0, Err(HttpError::Network("connection refused".into())));
        cx.run_until_parked();
        assert_eq!(
            state(&view, cx),
            RequestState::Failed("network error: connection refused".into())
        );
    }

    #[gpui_kit::test]
    fn sending_again_cancels_the_request_in_flight(cx: &mut TestAppContext) {
        let (view, _sent, client, cx) = open(cx);
        cx.simulate_input("http://localhost:8787/hang");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        assert_eq!(client.sent(), 2);
        assert!(client.aborted(0));
        assert!(!client.aborted(1));
        assert_eq!(state(&view, cx), RequestState::Sending);
    }
}
