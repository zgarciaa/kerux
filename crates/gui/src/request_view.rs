//! The request view, the content of a tab: the request editor (method, URL,
//! Send / Cancel, the params and headers) over the response pane.
//!
//! The editor holds the whole request and edits it through
//! `kerux_core::view::editor`: typing in the URL fills the params table, and
//! editing the table writes the URL again. `{{variables}}` are marked in
//! every input, those that do not resolve in red.
//!
//! Send hands the request to the `HttpClient` (the engine thread in the app)
//! and awaits its handle in a foreground task, so the UI thread never waits
//! on the network. Cancel aborts it. The body is indexed on the background
//! executor and shown in the response viewer.

use std::sync::Arc;
use std::time::Duration;

use gpui_kit::component::{
    ActiveTheme as _, Icon, IconName, IndexPath, Sizable as _, Theme,
    button::{Button, ButtonVariants as _},
    checkbox::Checkbox,
    input::{Input, InputEvent, InputState, Position, TextDecoration},
    select::{Select, SelectState},
    tab::{Tab, TabBar},
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, AppContext as _, AsyncApp, Context, DragMoveEvent, Entity, EventEmitter, FocusHandle,
    Focusable, HighlightStyle, InteractiveElement as _, IntoElement, ParentElement as _, Render,
    ScrollStrategy, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Task,
    UnderlineStyle, UniformListScrollHandle, WeakEntity, Window, div, px, relative, uniform_list,
};
use kerux_core::app::Draft;
use kerux_core::model::{Method, Request};
use kerux_core::view::editor::{self, Edit, Resolvable, Rows, editor_url};
use kerux_core::view::json::{Formatter, Layout, LineIndex, Step};
use kerux_core::{Canceller, HttpClient, HttpError, PreparedRequest, Response};

use crate::response_viewer::{BENCH_SCROLL_STEPS, Viewer};
use crate::split::{DragEditor, Layout as SplitLayout, editor_handle};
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
    /// A response arrived; its body is in the viewer.
    Received {
        status: u16,
        bytes: usize,
        elapsed: Duration,
        /// The body was cut at the client's cap.
        truncated: bool,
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

    fn finished(result: &Result<Response, HttpError>) -> Self {
        match result {
            Ok(response) => RequestState::Received {
                status: response.status,
                bytes: response.body.len(),
                elapsed: response.timings.total,
                truncated: response.truncated,
            },
            Err(err) if err.is_cancelled() => RequestState::Cancelled,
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
                truncated,
            } => {
                let cut = if *truncated {
                    " (truncated at the 100 MiB cap)"
                } else {
                    ""
                };
                format!("{status} · {bytes} bytes{cut} · {} ms", elapsed.as_millis()).into()
            }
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

/// The inputs of one row of a key / value table.
struct RowInputs {
    name: Entity<InputState>,
    value: Entity<InputState>,
    _subscriptions: [Subscription; 2],
}

/// A row of a table being dragged to another place; it draws itself under
/// the pointer.
#[derive(Clone, Debug)]
struct DraggedRow {
    rows: Rows,
    index: usize,
    label: SharedString,
}

impl Render for DraggedRow {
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
            .child(self.label.clone())
    }
}

/// One request: the bar with method, URL and Send, the params and headers,
/// and the response pane.
pub struct RequestView {
    focus_handle: FocusHandle,
    /// What the editor shows, whole: what it does not edit yet (body, auth)
    /// comes from the file and goes back to it.
    request: Request,
    method: Entity<SelectState<Vec<SharedString>>>,
    url: Entity<InputState>,
    /// The table shown under the URL.
    section: Rows,
    params: Vec<RowInputs>,
    headers: Vec<RowInputs>,
    /// The variables that resolve where the request is, for highlighting.
    resolvable: Arc<Resolvable>,
    client: Arc<dyn HttpClient>,
    split: Entity<SplitLayout>,
    state: RequestState,
    in_flight: Option<InFlight>,
    viewer: Option<Viewer>,
    _subscriptions: Vec<Subscription>,
}

impl RequestView {
    /// A view that edits `request`.
    pub(crate) fn new(
        client: Arc<dyn HttpClient>,
        split: Entity<SplitLayout>,
        request: Request,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (items, selected) = method_items(request.method.as_str());
        let method = cx.new(|cx| SelectState::new(items, Some(selected), window, cx));
        let url = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("https://example.com")
                .default_value(editor_url(&request))
        });
        // Enter in the URL input sends, as in a browser's address bar. The
        // input also reports the send key (ctrl/cmd-enter) as a secondary
        // `PressEnter`; that one is left to the key binding, or Send would
        // fire twice.
        let on_url = cx.subscribe_in(&url, window, |this, url, event, window, cx| match event {
            InputEvent::PressEnter {
                secondary: false, ..
            } => dispatch_send(&this.focus_handle, window, cx),
            InputEvent::Change => {
                let text = url.read(cx).value().to_string();
                editor::apply(&mut this.request, Edit::Url(text));
                this.highlight(url, cx);
                this.sync_rows(Rows::Params, window, cx);
                cx.notify();
            }
            _ => {}
        });
        // Observed rather than subscribed: a method set from code emits no
        // event.
        let on_method = cx.observe(&method, |this, select, cx| {
            let chosen = select.read(cx).selected_value().cloned();
            if let Some(method) = chosen.and_then(|m| Method::try_from(m.to_string()).ok())
                && method != this.request.method
            {
                editor::apply(&mut this.request, Edit::Method(method));
                cx.notify();
            }
        });
        // The marks hold the theme's colors: a new theme marks again.
        let on_theme = cx.observe_global::<Theme>(|this, cx| this.highlight_all(cx));

        let mut this = Self {
            focus_handle: cx.focus_handle(),
            request,
            method,
            url,
            section: Rows::Params,
            params: Vec::new(),
            headers: Vec::new(),
            resolvable: Arc::default(),
            client,
            split,
            state: RequestState::Idle,
            in_flight: None,
            viewer: None,
            _subscriptions: vec![on_url, on_method, on_theme],
        };
        this.sync_rows(Rows::Params, window, cx);
        this.sync_rows(Rows::Headers, window, cx);
        this
    }

    /// Where the request is.
    pub fn state(&self) -> &RequestState {
        &self.state
    }

    /// The request the editor shows.
    pub fn request(&self) -> &Request {
        &self.request
    }

    /// The selected method.
    pub fn method(&self) -> &str {
        self.request.method.as_str()
    }

    /// The URL as typed.
    pub(crate) fn url(&self, cx: &App) -> SharedString {
        self.url.read(cx).value()
    }

    /// What the app keeps of the request for the next run.
    pub(crate) fn draft(&self) -> Draft {
        Draft::of(&self.request)
    }

    /// Shows `request` instead of what the editor had: the file it shows
    /// was read again.
    pub(crate) fn set_request(
        &mut self,
        request: Request,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (items, selected) = method_items(request.method.as_str());
        self.method.update(cx, |select, cx| {
            select.set_items(items, window, cx);
            select.set_selected_index(Some(selected), window, cx);
        });
        self.request = request;
        let url = editor_url(&self.request);
        self.url
            .update(cx, |input, cx| input.set_value(url, window, cx));
        self.highlight(&self.url.clone(), cx);
        self.sync_rows(Rows::Params, window, cx);
        self.sync_rows(Rows::Headers, window, cx);
        cx.notify();
    }

    /// The variables that resolve where the request is changed: the
    /// collection loaded.
    pub(crate) fn set_resolvable(&mut self, resolvable: Arc<Resolvable>, cx: &mut Context<Self>) {
        if self.resolvable == resolvable {
            return;
        }
        self.resolvable = resolvable;
        self.highlight_all(cx);
    }

    /// Marks the variables in every input again.
    fn highlight_all(&mut self, cx: &mut Context<Self>) {
        let mut inputs = vec![self.url.clone()];
        for row in self.params.iter().chain(&self.headers) {
            inputs.push(row.name.clone());
            inputs.push(row.value.clone());
        }
        for input in &inputs {
            self.highlight(input, cx);
        }
        cx.notify();
    }

    /// Marks the variables in `input`: those that resolve and those that do
    /// not.
    fn highlight(&self, input: &Entity<InputState>, cx: &mut App) {
        let theme = cx.theme();
        let resolved = HighlightStyle {
            color: Some(theme.cyan),
            ..HighlightStyle::default()
        };
        let unresolved = HighlightStyle {
            color: Some(theme.red),
            underline: Some(UnderlineStyle {
                thickness: px(1.),
                color: Some(theme.red),
                wavy: true,
            }),
            ..HighlightStyle::default()
        };
        let text = input.read(cx).value();
        let decorations = self
            .resolvable
            .spans(&text)
            .into_iter()
            .map(|span| {
                let style = if span.resolved { resolved } else { unresolved };
                TextDecoration::new(span.range, style)
            })
            .collect();
        input.update(cx, |input, cx| input.set_decorations(decorations, cx));
    }

    /// The inputs of a table follow its rows: one pair per row, each showing
    /// its row's name and value.
    fn sync_rows(&mut self, rows: Rows, window: &mut Window, cx: &mut Context<Self>) {
        let wanted = rows.of(&self.request).len();
        let mut inputs = std::mem::take(self.inputs_mut(rows));
        inputs.truncate(wanted);
        while inputs.len() < wanted {
            inputs.push(self.row_inputs(rows, window, cx));
        }
        for (index, row) in rows.of(&self.request).iter().enumerate() {
            let pairs = [
                (&inputs[index].name, &row.name),
                (&inputs[index].value, &row.value),
            ];
            for (input, text) in pairs {
                if input.read(cx).value().as_ref() != text.as_str() {
                    let text = text.clone();
                    input.update(cx, |input, cx| input.set_value(text, window, cx));
                }
                self.highlight(input, cx);
            }
        }
        *self.inputs_mut(rows) = inputs;
    }

    fn inputs(&self, rows: Rows) -> &Vec<RowInputs> {
        match rows {
            Rows::Params => &self.params,
            Rows::Headers => &self.headers,
        }
    }

    fn inputs_mut(&mut self, rows: Rows) -> &mut Vec<RowInputs> {
        match rows {
            Rows::Params => &mut self.params,
            Rows::Headers => &mut self.headers,
        }
    }

    /// A name and a value input for a new row of `rows`. Typing in them
    /// edits the row they are at when the text changes.
    fn row_inputs(&self, rows: Rows, window: &mut Window, cx: &mut Context<Self>) -> RowInputs {
        let name = cx.new(|cx| InputState::new(window, cx).placeholder("Name"));
        let value = cx.new(|cx| InputState::new(window, cx).placeholder("Value"));
        let mut watch = |input: &Entity<InputState>, is_name: bool| {
            cx.subscribe_in(input, window, move |this, input, event, window, cx| {
                if !matches!(event, InputEvent::Change) {
                    return;
                }
                let Some(index) = this.inputs(rows).iter().position(|row| {
                    if is_name {
                        row.name == *input
                    } else {
                        row.value == *input
                    }
                }) else {
                    return;
                };
                let text = input.read(cx).value().to_string();
                let edit = if is_name {
                    Edit::Name(rows, index, text)
                } else {
                    Edit::Value(rows, index, text)
                };
                this.edit(edit, window, cx);
                this.highlight(input, cx);
            })
        };
        let subscriptions = [watch(&name, true), watch(&value, false)];
        RowInputs {
            name,
            value,
            _subscriptions: subscriptions,
        }
    }

    /// Applies a table edit, and shows the URL again when it changed it.
    fn edit(&mut self, edit: Edit, window: &mut Window, cx: &mut Context<Self>) {
        let structural = match &edit {
            Edit::Add(rows) | Edit::Remove(rows, _) | Edit::Move { rows, .. } => Some(*rows),
            _ => None,
        };
        // The inputs move with their rows, so the one being typed in keeps
        // the focus.
        match &edit {
            Edit::Move { rows, from, to }
                if *from < self.inputs(*rows).len() && *to < self.inputs(*rows).len() =>
            {
                let inputs = self.inputs_mut(*rows);
                let row = inputs.remove(*from);
                inputs.insert(*to, row);
            }
            Edit::Remove(rows, index) if *index < self.inputs(*rows).len() => {
                self.inputs_mut(*rows).remove(*index);
            }
            _ => {}
        }
        if editor::apply(&mut self.request, edit) {
            let url = editor_url(&self.request);
            self.url
                .update(cx, |input, cx| input.set_value(url, window, cx));
            self.highlight(&self.url.clone(), cx);
        }
        if let Some(rows) = structural {
            self.sync_rows(rows, window, cx);
        }
        cx.notify();
    }

    /// Adds an empty row to `rows` and puts the focus on its name.
    fn add_row(&mut self, rows: Rows, window: &mut Window, cx: &mut Context<Self>) {
        self.edit(Edit::Add(rows), window, cx);
        if let Some(row) = self.inputs(rows).last() {
            row.name.update(cx, |input, cx| input.focus(window, cx));
        }
    }

    /// Puts the focus on the URL. A restored one has the cursor at its
    /// start; it goes to the end.
    pub(crate) fn focus_url(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.url.update(cx, |url, cx| {
            if url.cursor_position() == Position::default() {
                url.set_cursor_position(Position::new(0, u32::MAX), window, cx);
            } else {
                url.focus(window, cx);
            }
        });
    }

    pub(crate) fn url_focus(&self, cx: &App) -> FocusHandle {
        self.url.focus_handle(cx)
    }

    /// The URL input, for tests.
    #[cfg(test)]
    pub(crate) fn url_input(&self) -> &Entity<InputState> {
        &self.url
    }

    /// The name or value input of a row, for tests.
    #[cfg(test)]
    pub(crate) fn row_input(
        &self,
        rows: Rows,
        index: usize,
        name: bool,
    ) -> Option<Entity<InputState>> {
        let row = self.inputs(rows).get(index)?;
        Some(if name {
            row.name.clone()
        } else {
            row.value.clone()
        })
    }

    /// The method selector's state.
    pub fn method_select(&self) -> &Entity<SelectState<Vec<SharedString>>> {
        &self.method
    }

    /// The tabs under the URL and the table of the one selected.
    fn render_sections(&self, cx: &Context<Self>) -> impl IntoElement {
        let count = |rows: Rows| {
            rows.of(&self.request)
                .iter()
                .filter(|row| !row.name.is_empty() || !row.value.is_empty())
                .count()
        };
        let label = |name: &str, rows: Rows| match count(rows) {
            0 => name.to_owned(),
            n => format!("{name} ({n})"),
        };
        let tabs = TabBar::new("sections")
            .underline()
            .small()
            .selected_index(match self.section {
                Rows::Params => 0,
                Rows::Headers => 1,
            })
            .on_click(cx.listener(|this, index: &usize, _, cx| {
                this.section = if *index == 0 {
                    Rows::Params
                } else {
                    Rows::Headers
                };
                cx.notify();
            }))
            .child(
                Tab::new()
                    .label(label("Params", Rows::Params))
                    .prefix(div().debug_selector(|| "section-params".into())),
            )
            .child(
                Tab::new()
                    .label(label("Headers", Rows::Headers))
                    .prefix(div().debug_selector(|| "section-headers".into())),
            );
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .child(tabs)
            .child(
                div()
                    .id("rows")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .pt_2()
                    .child(self.render_rows(self.section, cx)),
            )
    }

    /// A key / value table: a row per param or header, with its toggle, a
    /// handle to drag it to another place and a button to delete it.
    fn render_rows(&self, rows: Rows, cx: &Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (what, noun) = match rows {
            Rows::Params => ("param", "params"),
            Rows::Headers => ("header", "headers"),
        };
        let mut table = div().flex().flex_col().gap_1();
        for (index, (row, inputs)) in rows
            .of(&self.request)
            .iter()
            .zip(self.inputs(rows))
            .enumerate()
        {
            let id = |name: &str| format!("{noun}-{name}-{index}");
            let dragged = DraggedRow {
                rows,
                index,
                label: if row.name.is_empty() {
                    format!("New {what}").into()
                } else {
                    row.name.clone().into()
                },
            };
            let handle = div()
                .id(SharedString::from(id("drag")))
                .debug_selector({
                    let id = id("drag");
                    move || id.clone()
                })
                .flex_none()
                .cursor_grab()
                .text_color(theme.muted_foreground)
                .child(Icon::new(IconName::EllipsisVertical).small())
                .on_drag(dragged, |dragged, _, _, cx| cx.new(|_| dragged.clone()));
            let enabled = row.enabled;
            let toggle = div()
                .debug_selector({
                    let id = id("enabled");
                    move || id.clone()
                })
                .flex_none()
                .child(
                    Checkbox::new(SharedString::from(id("checkbox")))
                        .checked(enabled)
                        .accessibility_label(format!("Send this {what}"))
                        .on_click(cx.listener(move |this, checked: &bool, window, cx| {
                            this.edit(Edit::Enabled(rows, index, *checked), window, cx);
                        })),
                );
            let delete = div()
                .debug_selector({
                    let id = id("delete");
                    move || id.clone()
                })
                .flex_none()
                .child(
                    Button::new(SharedString::from(id("delete-button")))
                        .ghost()
                        .xsmall()
                        .icon(IconName::Close)
                        .accessibility_label(format!("Delete this {what}"))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.edit(Edit::Remove(rows, index), window, cx);
                        })),
                );
            let field = |input: &Entity<InputState>, name: String| {
                div()
                    .debug_selector(move || name.clone())
                    .flex_1()
                    .min_w_0()
                    .child(Input::new(input).small())
            };
            table = table.child(
                div()
                    .id(SharedString::from(id("row")))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .border_t_2()
                    .border_color(gpui_kit::transparent_black())
                    .when(!enabled, |row| row.opacity(0.6))
                    .drag_over::<DraggedRow>(move |style, dragged, _, cx| {
                        if dragged.rows == rows && dragged.index != index {
                            style.border_color(cx.theme().drag_border)
                        } else {
                            style
                        }
                    })
                    .on_drop(cx.listener(move |this, dragged: &DraggedRow, window, cx| {
                        if dragged.rows == rows {
                            let edit = Edit::Move {
                                rows,
                                from: dragged.index,
                                to: index,
                            };
                            this.edit(edit, window, cx);
                        }
                    }))
                    .child(handle)
                    .child(toggle)
                    .child(field(&inputs.name, id("name")))
                    .child(field(&inputs.value, id("value")))
                    .child(delete),
            );
        }
        let add = div().debug_selector(move || format!("add-{what}")).child(
            Button::new(SharedString::from(format!("add-{what}")))
                .ghost()
                .small()
                .icon(IconName::Plus)
                .label(format!("Add {what}"))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.add_row(rows, window, cx);
                })),
        );
        table.child(div().flex().pt_1().child(add))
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
            method: self.method().to_owned().into(),
            url: self.url.read(cx).value().trim().to_string().into(),
        };
        cx.emit(request.clone());

        if let Some(in_flight) = self.in_flight.take() {
            in_flight.canceller.cancel();
        }
        // The previous response goes, and its memory with it.
        self.viewer = None;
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
                this.state = RequestState::finished(&result);
                if let Ok(response) = result {
                    this.show_body(response.body, cx);
                }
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
    pub(crate) fn cancel(&mut self, cx: &mut Context<Self>) -> bool {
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

    /// Opens the viewer on `body` and starts indexing it in the background.
    fn show_body(&mut self, body: Vec<u8>, cx: &mut Context<Self>) {
        // Moving the Vec into the Arc moves its buffer, not its bytes.
        let body = Arc::new(body);
        let format = cx.spawn({
            let body = body.clone();
            async move |this, cx| format_body(this, body, cx).await
        });
        self.viewer = Some(Viewer {
            body,
            index: LineIndex::pretty_in_progress(),
            scroll: UniformListScrollHandle::new(),
            first_lines_shown: false,
            bench_scroll_left: 0,
            _format: format,
        });
    }

    /// Closes the response: its body and index are dropped.
    fn close_response(&mut self, cx: &mut Context<Self>) {
        if self.viewer.take().is_some() {
            self.state = RequestState::Idle;
        }
        cx.notify();
    }

    /// Bench op `send <url>`: puts `url` in the bar and sends it.
    pub(crate) fn bench_send(&mut self, url: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.url
            .update(cx, |input, cx| input.set_value(url.to_owned(), window, cx));
        editor::apply(&mut self.request, Edit::Url(url.to_owned()));
        self.sync_rows(Rows::Params, window, cx);
        self.send(cx);
    }

    /// Bench op `cancel`. A frame follows even when nothing was in flight,
    /// so the op is always acked.
    pub(crate) fn bench_cancel(&mut self, cx: &mut Context<Self>) {
        if !self.cancel(cx) {
            cx.notify();
        }
    }

    /// Bench op `scroll-end`: starts the jumps to the last line (see
    /// `render`). Without lines to scroll it is acked after the next frame.
    pub(crate) fn bench_scroll_end(&mut self, cx: &mut Context<Self>) {
        match self.viewer.as_mut().filter(|viewer| viewer.len() > 0) {
            Some(viewer) => viewer.bench_scroll_left = BENCH_SCROLL_STEPS,
            None => bench::ack_after_next_frame_with("scroll-end", "line=none".into()),
        }
        cx.notify();
    }

    /// Bench op `close`.
    pub(crate) fn bench_close(&mut self, cx: &mut Context<Self>) {
        self.close_response(cx);
    }

    /// One jump of a bench `scroll-end`, applied in the frame being drawn.
    fn bench_scroll_step(&mut self, window: &mut Window) {
        let Some(viewer) = self.viewer.as_mut() else {
            return;
        };
        if viewer.bench_scroll_left == 0 {
            return;
        }
        let last = viewer.len().saturating_sub(1);
        let step = BENCH_SCROLL_STEPS - viewer.bench_scroll_left + 1;
        viewer.bench_scroll_left -= 1;
        if viewer.bench_scroll_left == 0 {
            viewer.scroll.scroll_to_item(last, ScrollStrategy::Bottom);
            bench::ack_after_next_frame_with("scroll-end", format!("line={last}"));
        } else {
            let target = last * step / BENCH_SCROLL_STEPS;
            viewer.scroll.scroll_to_item(target, ScrollStrategy::Top);
            window.request_animation_frame();
        }
    }
}

/// Indexes `body` a chunk at a time on the background executor, adding the
/// lines to the view's viewer after each chunk so the first ones show while
/// the rest is still being indexed. A body that is not JSON is indexed as
/// raw lines instead. Stops if the viewer is closed or replaced.
async fn format_body(this: WeakEntity<RequestView>, body: Arc<Vec<u8>>, cx: &mut AsyncApp) {
    let mut formatter = Formatter::new();
    loop {
        let (next, lines, step) = cx
            .background_spawn({
                let body = body.clone();
                async move {
                    let mut lines = Vec::new();
                    let step = formatter.step(&body, &mut lines);
                    (formatter, lines, step)
                }
            })
            .await;
        formatter = next;
        let raw = match step {
            Step::Invalid(_) => {
                let body = body.clone();
                Some(
                    cx.background_spawn(async move { LineIndex::raw(&body) })
                        .await,
                )
            }
            Step::More | Step::Done => None,
        };
        let more = this.update(cx, |this, cx| {
            let Some(viewer) = this
                .viewer
                .as_mut()
                .filter(|viewer| Arc::ptr_eq(&viewer.body, &body))
            else {
                return false;
            };
            viewer.index.extend(&lines);
            let more = match raw {
                Some(raw) => {
                    viewer.index = raw;
                    false
                }
                None if step == Step::More => true,
                None => {
                    viewer.index.complete();
                    false
                }
            };
            if !viewer.first_lines_shown && (viewer.len() > 0 || !more) {
                viewer.first_lines_shown = true;
                bench::ack_after_next_frame_with("first-lines", format!("lines={}", viewer.len()));
            }
            if !more {
                let layout = match viewer.index.layout() {
                    Layout::Pretty => "pretty",
                    Layout::Raw => "raw",
                };
                bench::ack_after_next_frame_with(
                    "formatted",
                    format!("lines={} layout={layout}", viewer.len()),
                );
            }
            cx.notify();
            more
        });
        if !matches!(more, Ok(true)) {
            break;
        }
    }
}

/// The methods the selector offers for a request whose method is `method`:
/// [`METHODS`], and `method` after them if it is another, and its row.
fn method_items(method: &str) -> (Vec<SharedString>, IndexPath) {
    let mut items: Vec<SharedString> = METHODS.iter().map(|m| SharedString::from(*m)).collect();
    let row = match items.iter().position(|item| item.as_ref() == method) {
        Some(row) => row,
        None => {
            items.push(method.to_owned().into());
            items.len() - 1
        }
    };
    (items, IndexPath::default().row(row))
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
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.bench_scroll_step(window);
        let ratio = relative(self.split.read(cx).editor_ratio);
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

        let sections = self.render_sections(cx);
        let pane = div().flex().flex_col().flex_1().min_h_0().overflow_hidden();
        let response = match &self.viewer {
            Some(viewer) => {
                let header = div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .px_3()
                    .py_1()
                    .border_b_1()
                    .border_color(theme.border)
                    .text_color(theme.muted_foreground)
                    .child(format!("{} · {}", self.state.message(), viewer.status()))
                    .child(
                        div().debug_selector(|| "close-button".into()).child(
                            Button::new("close-response")
                                .ghost()
                                .label("Close")
                                .on_click(cx.listener(|this, _, _, cx| this.close_response(cx))),
                        ),
                    );
                let lines = uniform_list(
                    "response-lines",
                    viewer.len(),
                    cx.processor(|this, range, _, cx| {
                        this.viewer
                            .as_ref()
                            .map(|viewer| viewer.render_lines(range, cx))
                            .unwrap_or_default()
                    }),
                )
                .track_scroll(&viewer.scroll)
                .size_full();
                pane.child(header).child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .px_3()
                        .font_family(theme.mono_font_family.clone())
                        .text_size(theme.mono_font_size)
                        .child(lines),
                )
            }
            None => pane
                .items_center()
                .justify_center()
                .text_color(theme.muted_foreground)
                .child(self.state.message()),
        };

        div()
            .id("request-view")
            .key_context(KEY_CONTEXT)
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::on_send))
            .on_action(cx.listener(Self::on_cancel))
            .on_drag_move(
                cx.listener(|this, event: &DragMoveEvent<DragEditor>, _, cx| {
                    let height = event.event.position.y - event.bounds.top();
                    let ratio = height / event.bounds.size.height;
                    this.split
                        .update(cx, |split, cx| split.drag_editor(ratio, cx));
                }),
            )
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .child(
                div()
                    .flex_none()
                    .h(ratio)
                    .flex()
                    .flex_col()
                    .gap_2()
                    .overflow_hidden()
                    .p_3()
                    .child(bar)
                    .child(sections),
            )
            .child(response)
            .child(editor_handle(cx).top(ratio))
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
    use kerux_core::app::State;
    use kerux_core::{HttpErrorKind, RequestHandle, Timings};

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
            let shown = request.shown_url().to_owned();
            self.sent.lock().unwrap().push((request, pending.clone()));
            let waiting = pending.clone();
            RequestHandle::new(
                shown,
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
            let request = cx.new(|cx| {
                let split = cx.new(|_| SplitLayout::new(&State::default()));
                RequestView::new(
                    client.clone(),
                    split,
                    Draft::default().to_request(""),
                    window,
                    cx,
                )
            });
            request.update(cx, |request, cx| request.focus_url(window, cx));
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
            // As a click in its menu does, which notifies.
            select.update(cx, |select, cx| {
                select.set_selected_index(Some(IndexPath::default().row(row)), window, cx);
                cx.notify();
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
        cx.simulate_keystrokes(crate::keymap::SEND);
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
        client.resolve(0, Err(network_error("late")));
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
                body: b"{}".to_vec(),
                timings: Timings {
                    first_byte: Duration::from_millis(5),
                    total: Duration::from_millis(7),
                },
                ..Response::default()
            }),
        );
        cx.run_until_parked();
        assert_eq!(
            state(&view, cx),
            RequestState::Received {
                status: 200,
                bytes: 2,
                elapsed: Duration::from_millis(7),
                truncated: false,
            }
        );
        assert!(!client.aborted(1));
    }

    fn ok(body: &[u8]) -> Result<Response, HttpError> {
        Ok(Response {
            status: 200,
            body: body.to_vec(),
            timings: Timings {
                first_byte: Duration::from_millis(1),
                total: Duration::from_millis(1),
            },
            ..Response::default()
        })
    }

    fn network_error(why: &str) -> HttpError {
        HttpError {
            url: "http://127.0.0.1:1/".into(),
            kind: HttpErrorKind::Network(why.into()),
        }
    }

    /// The viewer's lines as text, or `None` with no viewer open.
    fn shown_lines(view: &Entity<RequestView>, cx: &mut VisualTestContext) -> Option<Vec<String>> {
        cx.update(|_, cx| {
            let viewer = view.read(cx).viewer.as_ref()?;
            Some((0..viewer.len()).map(|i| viewer.line_text(i)).collect())
        })
    }

    /// Sends a request and resolves it with `body`.
    fn receive(body: &[u8], client: &FakeClient, cx: &mut VisualTestContext) {
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        client.resolve(client.sent() - 1, ok(body));
        cx.run_until_parked();
    }

    #[gpui_kit::test]
    fn a_json_response_is_shown_formatted(cx: &mut TestAppContext) {
        let (view, _sent, client, cx) = open(cx);
        cx.simulate_input("http://localhost:8787/json/40");
        receive(br#"{"a":[1,"x"],"b":{}}"#, &client, cx);
        assert_eq!(
            shown_lines(&view, cx).expect("the viewer is open"),
            [
                "{",
                "  \"a\": [",
                "    1,",
                "    \"x\"",
                "  ],",
                "  \"b\": {}",
                "}"
            ]
        );
        let complete = cx.update(|_, cx| {
            let viewer = view.read(cx).viewer.as_ref().unwrap();
            (viewer.index.is_complete(), viewer.index.layout())
        });
        assert_eq!(complete, (true, Layout::Pretty));
        // The list renders the visible lines (the window is tall enough for
        // all seven).
        assert!(cx.debug_bounds("close-button").is_some());
    }

    #[gpui_kit::test]
    fn a_body_that_is_not_json_is_shown_as_text(cx: &mut TestAppContext) {
        let (view, _sent, client, cx) = open(cx);
        cx.simulate_input("http://localhost:8787/");
        receive(
            b"<html>
  <p>hi</p>
</html>
",
            &client,
            cx,
        );
        assert_eq!(
            shown_lines(&view, cx).unwrap(),
            ["<html>", "  <p>hi</p>", "</html>"]
        );
        let layout = cx.update(|_, cx| view.read(cx).viewer.as_ref().unwrap().index.layout());
        assert_eq!(layout, Layout::Raw);
    }

    #[gpui_kit::test]
    fn close_and_a_new_send_drop_the_response(cx: &mut TestAppContext) {
        let (view, _sent, client, cx) = open(cx);
        cx.simulate_input("http://localhost:8787/json/2");
        receive(b"[1]", &client, cx);
        let body = cx.update(|_, cx| view.read(cx).viewer.as_ref().unwrap().body.clone());
        click("close-button", cx);
        assert_eq!(shown_lines(&view, cx), None);
        assert_eq!(state(&view, cx), RequestState::Idle);
        // The view held the only other reference to the body.
        assert_eq!(Arc::strong_count(&body), 1);

        receive(b"[2]", &client, cx);
        assert_eq!(shown_lines(&view, cx).unwrap(), ["[", "  2", "]"]);
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        assert_eq!(state(&view, cx), RequestState::Sending);
        assert_eq!(shown_lines(&view, cx), None);
    }

    #[gpui_kit::test]
    fn a_failed_request_shows_its_error(cx: &mut TestAppContext) {
        let (view, _sent, client, cx) = open(cx);
        cx.simulate_input("http://localhost:1/");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        client.resolve(0, Err(network_error("connection reset")));
        cx.run_until_parked();
        assert_eq!(
            state(&view, cx),
            RequestState::Failed("http://127.0.0.1:1/: network error: connection reset".into())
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
