//! The request view, the content of a tab: the request editor (method, URL,
//! Send / Cancel, the params, headers, body and auth) over the response pane.
//!
//! The editor holds the whole request and edits it through
//! `kerux_core::view::editor`: typing in the URL fills the params table, and
//! editing the table writes the URL again. `{{variables}}` are marked in
//! every input, those that do not resolve in red. The Body section is in
//! [`body`], the Auth section in [`crate::auth_editor`].
//!
//! Send resolves the request on the background executor, where its secrets
//! are read, hands it to the `HttpClient` (the engine thread in the app) and
//! awaits its handle in a foreground task, so the UI thread never waits on
//! the keychain or the network. Cancel aborts it. What was sent goes in the
//! history, whatever came of it. The response's asserts are checked and its
//! body is indexed on the background executor; [`response`] shows them.

mod body;
mod response;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::SystemTime;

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
    ScrollStrategy, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription,
    UnderlineStyle, UniformListScrollHandle, WeakEntity, Window, div, px, relative,
};
use kerux_core::app::Draft;
use kerux_core::asserts;
use kerux_core::history::Entry;
use kerux_core::model::{Method, Request};
use kerux_core::view::auth::{EditorPlace, Kind as AuthKind};
use kerux_core::view::editor::{self, Edit, Resolvable, Rows, editor_url};
use kerux_core::view::json::{Formatter, Layout, LineIndex, Step};
use kerux_core::{Canceller, HttpError, NotSent, Response, SendPlace};

use crate::auth_editor::{AuthChanged, AuthEditor, Owner, SetSecret};
use crate::response_viewer::{BENCH_SCROLL_STEPS, Viewer};
use crate::sender::Sender;
use crate::split::{DragEditor, Layout as SplitLayout, editor_handle};
use crate::{Cancel, Send, bench};

pub(crate) use response::ResponseTab;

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

/// Emitted when a request could not be added to the history: why.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct NotRecorded(pub(crate) String);

/// Where the view's request is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RequestState {
    /// Nothing sent yet.
    Idle,
    /// Being resolved, or sent; the response has not arrived.
    Sending,
    /// A response arrived; it is in the viewer.
    Received,
    /// Nothing was sent: a variable or a secret has no value.
    NotSent(SharedString),
    /// The request was sent and no response came.
    Failed(SharedString),
    Cancelled,
}

impl RequestState {
    /// A short name, for the bench acks.
    pub fn name(&self) -> &'static str {
        match self {
            RequestState::Idle => "idle",
            RequestState::Sending => "sending",
            RequestState::Received => "received",
            RequestState::NotSent(_) => "not-sent",
            RequestState::Failed(_) => "failed",
            RequestState::Cancelled => "cancelled",
        }
    }
}

/// The request being sent. Dropping it cancels the request; the task that
/// awaits it goes on, to put it in the history.
struct InFlight {
    /// Tells it from the ones sent before by the same view.
    id: u64,
    /// `None` while its variables are resolved: nothing was sent yet.
    canceller: Option<Canceller>,
}

impl Drop for InFlight {
    fn drop(&mut self) {
        if let Some(canceller) = &self.canceller {
            canceller.cancel();
        }
    }
}

/// The section shown under the URL.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Section {
    Params,
    Headers,
    Body,
    Auth,
}

impl Section {
    const ALL: [Section; 4] = [
        Section::Params,
        Section::Headers,
        Section::Body,
        Section::Auth,
    ];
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
    /// What the editor shows, whole: what it does not edit yet
    /// (asserts) comes from the file and goes back to it.
    request: Request,
    method: Entity<SelectState<Vec<SharedString>>>,
    url: Entity<InputState>,
    section: Section,
    params: Vec<RowInputs>,
    headers: Vec<RowInputs>,
    /// The fields of a form body.
    form: Vec<RowInputs>,
    /// The parts of a multipart body.
    parts: Vec<RowInputs>,
    body: body::BodyEditor,
    /// Made the first time the Auth section shows.
    auth: Option<(Entity<AuthEditor>, [Subscription; 2])>,
    /// The variables that resolve where the request is, for highlighting,
    /// and the auth it inherits.
    place: Arc<EditorPlace>,
    /// What sending takes from the collection.
    send_place: SendPlace,
    sender: Sender,
    split: Entity<SplitLayout>,
    state: RequestState,
    in_flight: Option<InFlight>,
    /// Requests sent so far.
    sends: u64,
    viewer: Option<Viewer>,
    response_tab: ResponseTab,
    _subscriptions: Vec<Subscription>,
}

impl RequestView {
    /// A view that edits `request`.
    pub(crate) fn new(
        sender: Sender,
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

        let body = body::BodyEditor::new(
            kerux_core::view::body::Kind::of(request.body.as_ref()),
            window,
            cx,
        );
        let mut this = Self {
            focus_handle: cx.focus_handle(),
            request,
            method,
            url,
            section: Section::Params,
            params: Vec::new(),
            headers: Vec::new(),
            form: Vec::new(),
            parts: Vec::new(),
            body,
            auth: None,
            place: Arc::default(),
            send_place: SendPlace::default(),
            sender,
            split,
            state: RequestState::Idle,
            in_flight: None,
            sends: 0,
            viewer: None,
            response_tab: ResponseTab::Body,
            _subscriptions: vec![on_url, on_method, on_theme],
        };
        this.sync_rows(Rows::Params, window, cx);
        this.sync_rows(Rows::Headers, window, cx);
        this.sync_body(window, cx);
        this
    }

    /// Where the request is.
    pub fn state(&self) -> &RequestState {
        &self.state
    }

    /// Whether a request went to the client and has not ended, for tests.
    #[cfg(test)]
    pub(crate) fn is_sent(&self) -> bool {
        let in_flight = self.in_flight.as_ref();
        in_flight.is_some_and(|sent| sent.canceller.is_some())
    }

    /// The response on screen, for tests.
    #[cfg(test)]
    pub(crate) fn response(&self) -> Option<&Response> {
        self.viewer.as_ref().map(|viewer| &*viewer.response)
    }

    /// The tab of the response pane, for tests.
    #[cfg(test)]
    pub(crate) fn response_tab(&self) -> ResponseTab {
        self.response_tab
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
    /// was read again, or saved. The bodies kept for the other kinds go.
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
        self.body.forget_kept();
        self.sync_body(window, cx);
        if let Some((editor, _)) = &self.auth {
            let auth = &self.request.auth;
            editor.update(cx, |editor, cx| editor.set_auth(auth, window, cx));
        }
        cx.notify();
    }

    /// The variables that resolve where the request is, or the auth it
    /// inherits, changed: the collection loaded.
    pub(crate) fn set_place(
        &mut self,
        place: Arc<EditorPlace>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.place == place {
            return;
        }
        self.place = place.clone();
        self.highlight_all(cx);
        if let Some((editor, _)) = &self.auth {
            editor.update(cx, |editor, cx| editor.set_place(place, window, cx));
        }
    }

    /// The Auth section, made on its first frame.
    fn show_auth(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.section != Section::Auth || self.auth.is_some() {
            return;
        }
        let (auth, place) = (self.request.auth.clone(), self.place.clone());
        let editor = cx.new(|cx| AuthEditor::new(Owner::Request, auth, place, window, cx));
        let subscriptions = [
            cx.subscribe(&editor, |this, editor, _: &AuthChanged, cx| {
                let auth = editor.read(cx).auth().clone();
                editor::apply(&mut this.request, Edit::Auth(auth));
                cx.notify();
            }),
            cx.subscribe(&editor, |_, _, secret: &SetSecret, cx| {
                cx.emit(secret.clone());
            }),
        ];
        self.auth = Some((editor, subscriptions));
    }

    /// The Auth section's editor, once it showed, for tests.
    #[cfg(test)]
    pub(crate) fn auth_editor(&self) -> Option<&Entity<AuthEditor>> {
        self.auth.as_ref().map(|(editor, _)| editor)
    }

    /// The collection folder, which picked files are written relative to;
    /// `None` without a collection.
    pub(crate) fn set_root(&mut self, root: Option<PathBuf>) {
        self.body.set_root(root);
    }

    /// What the request is sent with: its folders, the active environment
    /// and the cookies.
    pub(crate) fn set_send_place(&mut self, place: SendPlace) {
        self.send_place = place;
    }

    /// Marks the variables in every input again.
    fn highlight_all(&mut self, cx: &mut Context<Self>) {
        let mut inputs = vec![self.url.clone(), self.body.path_input().clone()];
        for row in self
            .params
            .iter()
            .chain(&self.headers)
            .chain(&self.form)
            .chain(&self.parts)
        {
            inputs.push(row.name.clone());
            inputs.push(row.value.clone());
        }
        for input in &inputs {
            self.highlight(input, cx);
        }
        cx.notify();
    }

    fn highlight(&self, input: &Entity<InputState>, cx: &mut App) {
        mark_variables(input, &self.place.resolvable, cx);
    }

    /// The inputs of a table follow its rows: one pair per row, each showing
    /// its row's name and value.
    fn sync_rows(&mut self, rows: Rows, window: &mut Window, cx: &mut Context<Self>) {
        let cells: Vec<(String, String)> = rows
            .cells(&self.request)
            .iter()
            .map(|cells| (cells.name.to_owned(), cells.value.to_owned()))
            .collect();
        let mut inputs = std::mem::take(self.inputs_mut(rows));
        inputs.truncate(cells.len());
        while inputs.len() < cells.len() {
            inputs.push(self.row_inputs(rows, window, cx));
        }
        for (index, (name, value)) in cells.into_iter().enumerate() {
            let pairs = [(&inputs[index].name, name), (&inputs[index].value, value)];
            for (input, text) in pairs {
                if input.read(cx).value().as_ref() != text.as_str() {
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
            Rows::Form => &self.form,
            Rows::Parts => &self.parts,
        }
    }

    fn inputs_mut(&mut self, rows: Rows) -> &mut Vec<RowInputs> {
        match rows {
            Rows::Params => &mut self.params,
            Rows::Headers => &mut self.headers,
            Rows::Form => &mut self.form,
            Rows::Parts => &mut self.parts,
        }
    }

    /// A name and a value input for a new row of `rows`. Typing in them
    /// edits the row they are at when the text changes.
    fn row_inputs(&self, rows: Rows, window: &mut Window, cx: &mut Context<Self>) -> RowInputs {
        let name = cx.new(|cx| InputState::new(window, cx).placeholder("Name"));
        let placeholder = if rows == Rows::Parts {
            "Value, or the file's path"
        } else {
            "Value"
        };
        let value = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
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

    /// Shows `section` under the URL.
    pub(crate) fn show_section(&mut self, section: Section, cx: &mut Context<Self>) {
        self.section = section;
        cx.notify();
    }

    /// The method selector's state.
    pub fn method_select(&self) -> &Entity<SelectState<Vec<SharedString>>> {
        &self.method
    }

    /// The tabs under the URL and the section of the one selected.
    fn render_sections(&self, cx: &Context<Self>) -> impl IntoElement {
        let label = |name: &str, rows: Rows| match rows.filled(&self.request) {
            0 => name.to_owned(),
            n => format!("{name} ({n})"),
        };
        let kind = self.body_kind();
        let body = if kind == kerux_core::view::body::Kind::None {
            "Body".to_owned()
        } else {
            format!("Body ({})", kind.label())
        };
        let auth = match AuthKind::of(&self.request.auth) {
            AuthKind::Inherit => "Auth".to_owned(),
            kind => format!("Auth ({})", kind.label()),
        };
        let tabs = TabBar::new("sections")
            .underline()
            .small()
            .selected_index(
                Section::ALL
                    .iter()
                    .position(|section| *section == self.section)
                    .unwrap_or(0),
            )
            .on_click(cx.listener(|this, index: &usize, _, cx| {
                this.section = Section::ALL[*index];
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
            )
            .child(
                Tab::new()
                    .label(body)
                    .prefix(div().debug_selector(|| "section-body".into())),
            )
            .child(
                Tab::new()
                    .label(auth)
                    .prefix(div().debug_selector(|| "section-auth".into())),
            );
        let section = match self.section {
            Section::Params | Section::Headers => div()
                .id("rows")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .pt_2()
                .child(self.render_rows(
                    if self.section == Section::Params {
                        Rows::Params
                    } else {
                        Rows::Headers
                    },
                    cx,
                ))
                .into_any_element(),
            Section::Body => self.render_body(cx).into_any_element(),
            Section::Auth => div()
                .id("auth")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .pt_2()
                .children(self.auth.as_ref().map(|(editor, _)| editor.clone()))
                .into_any_element(),
        };
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .child(tabs)
            .child(section)
    }

    /// A key / value table: a row per param, header, form field or part,
    /// with its toggle, a handle to drag it to another place and a button to
    /// delete it. A part also says whether it sends text or a file, and a
    /// file part has a button to choose it.
    fn render_rows(&self, rows: Rows, cx: &Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (what, noun) = match rows {
            Rows::Params => ("param", "params"),
            Rows::Headers => ("header", "headers"),
            Rows::Form => ("field", "fields"),
            Rows::Parts => ("part", "parts"),
        };
        let mut table = div().flex().flex_col().gap_1();
        for (index, (row, inputs)) in rows
            .cells(&self.request)
            .into_iter()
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
                    row.name.to_owned().into()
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
            let file = row.file;
            // A part: text or file, and the file's picker.
            let part = (rows == Rows::Parts).then(|| {
                let value = inputs.value.clone();
                div()
                    .flex()
                    .flex_row()
                    .flex_none()
                    .items_center()
                    .gap_1()
                    .child(
                        div()
                            .debug_selector({
                                let id = id("kind");
                                move || id.clone()
                            })
                            .child(
                                Button::new(SharedString::from(id("kind-button")))
                                    .ghost()
                                    .xsmall()
                                    .label(if file { "File" } else { "Text" })
                                    .accessibility_label(if file {
                                        "Sends a file: send text instead"
                                    } else {
                                        "Sends text: send a file instead"
                                    })
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.edit(Edit::PartFile(index, !file), window, cx);
                                    })),
                            ),
                    )
                    .when(file, |part| {
                        part.child(
                            div()
                                .debug_selector({
                                    let id = id("choose");
                                    move || id.clone()
                                })
                                .child(
                                    Button::new(SharedString::from(id("choose-button")))
                                        .ghost()
                                        .xsmall()
                                        .icon(IconName::FolderOpen)
                                        .accessibility_label("Choose the file")
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.choose_file(Some(value.clone()), window, cx);
                                        })),
                                ),
                        )
                    })
            });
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
                    .children(part)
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
        // Esc with nothing to cancel is for whoever else wants it.
        if !self.cancel(cx) {
            cx.propagate();
        }
    }

    /// Sends the request in the editor, saved or not. A request still in
    /// flight is cancelled first.
    pub(crate) fn send(&mut self, cx: &mut Context<Self>) {
        cx.emit(SendRequested {
            method: self.method().to_owned().into(),
            url: self.url.read(cx).value().trim().to_string().into(),
        });
        // The previous response goes, and its memory with it.
        self.viewer = None;
        self.sends += 1;
        let id = self.sends;
        // Dropping the one before cancels it.
        self.in_flight = Some(InFlight {
            id,
            canceller: None,
        });
        self.state = RequestState::Sending;
        cx.notify();

        let sender = self.sender.clone();
        let place = self.send_place.clone();
        let request = self.request.clone();
        // Detached: a request that was cancelled, or whose tab was closed,
        // still goes in the history.
        cx.spawn(async move |this, cx| send_request(this, id, sender, place, request, cx).await)
            .detach();
    }

    /// The request `id`, unless another one was sent or it was cancelled.
    fn in_flight(&mut self, id: u64) -> Option<&mut InFlight> {
        self.in_flight.as_mut().filter(|sent| sent.id == id)
    }

    /// The request `id` ended: shows `state`. Returns false when the view
    /// does not wait for it any more.
    fn finish(&mut self, id: u64, state: RequestState, cx: &mut Context<Self>) -> bool {
        let Some(sent) = self.in_flight(id) else {
            return false;
        };
        // It ended: there is nothing to cancel.
        sent.canceller = None;
        self.in_flight = None;
        self.state = state;
        bench::ack_after_next_frame_with("ended", String::new());
        cx.notify();
        true
    }

    /// Cancels the request in flight, if any. The view shows it at once,
    /// without waiting for the engine. Returns whether there was one.
    pub(crate) fn cancel(&mut self, cx: &mut Context<Self>) -> bool {
        if self.in_flight.take().is_none() {
            return false;
        }
        self.state = RequestState::Cancelled;
        cx.notify();
        true
    }

    /// Opens the viewer on `response` and starts indexing its body in the
    /// background.
    fn show_response(&mut self, response: Arc<Response>, cx: &mut Context<Self>) {
        let format = cx.spawn({
            let response = response.clone();
            async move |this, cx| format_body(this, response, cx).await
        });
        self.viewer = Some(Viewer {
            response,
            tests: None,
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

    /// Bench op `send <url>`: puts `url` in the bar, if there is one, and
    /// sends the request.
    pub(crate) fn bench_send(&mut self, url: &str, window: &mut Window, cx: &mut Context<Self>) {
        if !url.is_empty() {
            self.url
                .update(cx, |input, cx| input.set_value(url.to_owned(), window, cx));
            editor::apply(&mut self.request, Edit::Url(url.to_owned()));
            self.sync_rows(Rows::Params, window, cx);
        }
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

/// Sends `request` for the view, which knows it as `id`: resolves it, waits
/// for its response, shows it, checks its asserts and records it.
async fn send_request(
    this: WeakEntity<RequestView>,
    id: u64,
    sender: Sender,
    place: SendPlace,
    request: Request,
    cx: &mut AsyncApp,
) {
    let prepared = cx
        .background_spawn({
            let sender = sender.clone();
            async move {
                let prepared = sender.prepare(&place, request)?;
                Ok::<_, NotSent>((prepared.clone(), prepared))
            }
        })
        .await;
    let (sending, prepared) = match prepared {
        Ok(prepared) => prepared,
        Err(why) => {
            let state = RequestState::NotSent(why.to_string().into());
            let _ = this.update(cx, |this, cx| this.finish(id, state, cx));
            return;
        }
    };
    let sent = this.update(cx, |this, _| {
        // Cancelled, sent again or closed meanwhile: it is not sent.
        let in_flight = this.in_flight(id)?;
        let sent_at = SystemTime::now();
        let handle = sender.client.send(sending);
        in_flight.canceller = Some(handle.canceller());
        Some((handle, sent_at))
    });
    let Ok(Some((handle, sent_at))) = sent else {
        return;
    };
    let result = handle.await;

    // The entry holds up to 1 MiB of the bodies, searched for secrets.
    let (result, entry, prepared) = cx
        .background_spawn(async move {
            let entry = Entry::new(&prepared, &result, sent_at);
            (result.map(Arc::new), entry, prepared)
        })
        .await;
    let response = result.as_ref().ok().cloned();
    let shown = this.update(cx, |this, cx| {
        let shown = this.finish(id, finished(&result), cx);
        if let Ok(response) = result
            && shown
        {
            this.show_response(response, cx);
        }
        shown
    });
    if let Some(response) = response
        && matches!(shown, Ok(true))
    {
        let checked = response.clone();
        let tests = cx
            .background_spawn(async move { asserts::check(&prepared, &checked) })
            .await;
        let _ = this.update(cx, |this, cx| {
            let viewer = this.viewer.as_mut();
            if let Some(viewer) = viewer.filter(|v| Arc::ptr_eq(&v.response, &response)) {
                viewer.tests = Some(tests);
                cx.notify();
            }
        });
    }
    let recorded = cx
        .background_spawn(async move { sender.history.record(entry) })
        .await;
    if let Err(why) = recorded {
        let _ = this.update(cx, |_, cx| cx.emit(NotRecorded(why.to_string())));
    }
}

/// What the view shows of a request that ended.
fn finished(result: &Result<Arc<Response>, HttpError>) -> RequestState {
    match result {
        Ok(_) => RequestState::Received,
        Err(err) if err.is_cancelled() => RequestState::Cancelled,
        Err(err) => RequestState::Failed(err.to_string().into()),
    }
}

/// Indexes the body of `response` a chunk at a time on the background
/// executor, adding the lines to the view's viewer after each chunk so the
/// first ones show while the rest is still being indexed. A body that is not JSON is indexed as
/// raw lines instead. Stops if the viewer is closed or replaced.
async fn format_body(this: WeakEntity<RequestView>, response: Arc<Response>, cx: &mut AsyncApp) {
    let mut formatter = Formatter::new();
    loop {
        let (next, lines, step) = cx
            .background_spawn({
                let response = response.clone();
                async move {
                    let mut lines = Vec::new();
                    let step = formatter.step(&response.body, &mut lines);
                    (formatter, lines, step)
                }
            })
            .await;
        formatter = next;
        let raw = match step {
            Step::Invalid(_) => {
                let response = response.clone();
                Some(
                    cx.background_spawn(async move { LineIndex::raw(&response.body) })
                        .await,
                )
            }
            Step::More | Step::Done => None,
        };
        let more = this.update(cx, |this, cx| {
            let Some(viewer) = this
                .viewer
                .as_mut()
                .filter(|viewer| Arc::ptr_eq(&viewer.response, &response))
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

/// Marks the variables in `input`: those that resolve and those that do not.
pub(crate) fn mark_variables(input: &Entity<InputState>, resolvable: &Resolvable, cx: &mut App) {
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
    let decorations = resolvable
        .spans(&text)
        .into_iter()
        .map(|span| {
            let style = if span.resolved { resolved } else { unresolved };
            TextDecoration::new(span.range, style)
        })
        .collect();
    input.update(cx, |input, cx| input.set_decorations(decorations, cx));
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
impl EventEmitter<SetSecret> for RequestView {}
impl EventEmitter<NotRecorded> for RequestView {}

impl Focusable for RequestView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for RequestView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.bench_scroll_step(window);
        self.show_auth(window, cx);
        let ratio = relative(self.split.read(cx).editor_ratio);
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
        let response = self.render_response(cx);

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
    use std::time::Duration;
    use std::{cell::RefCell, rc::Rc};

    use gpui_kit::component::{IndexPath, Root};
    use gpui_kit::{Entity, Modifiers, TestAppContext, VisualTestContext};
    use kerux_core::app::State;
    use kerux_core::view::response::Summary;
    use kerux_core::{HttpClient, HttpErrorKind, PreparedRequest, RequestHandle, Timings};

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
                    Sender::for_tests(client.clone()),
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
        let sent = client.request(0);
        assert_eq!(
            (sent.method.as_str(), sent.url.as_str()),
            ("GET", "http://localhost:8787/hang")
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
        assert_eq!(state(&view, cx), RequestState::Received);
        let summary = cx.update(|_, cx| {
            let viewer = view.read(cx).viewer.as_ref().unwrap();
            Summary::of(&viewer.response)
        });
        assert_eq!(
            (summary.status.as_str(), summary.time.as_str()),
            ("200", "7.00 ms")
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
        let response = cx.update(|_, cx| {
            let viewer = view.read(cx).viewer.as_ref().unwrap();
            viewer.response.clone()
        });
        click("close-button", cx);
        assert_eq!(shown_lines(&view, cx), None);
        assert_eq!(state(&view, cx), RequestState::Idle);
        // The view held the only other reference to it.
        assert_eq!(Arc::strong_count(&response), 1);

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
    fn a_request_cancelled_while_it_is_resolved_is_not_sent(cx: &mut TestAppContext) {
        let (view, _sent, client, cx) = open(cx);
        cx.simulate_input("http://localhost:8787/");
        cx.update(|_, cx| {
            view.update(cx, |view, cx| {
                view.send(cx);
                assert!(view.cancel(cx));
            });
        });
        cx.run_until_parked();
        assert_eq!(client.sent(), 0);
        assert_eq!(state(&view, cx), RequestState::Cancelled);
    }

    #[gpui_kit::test]
    fn dropping_the_view_cancels_its_request(cx: &mut TestAppContext) {
        cx.update(crate::init);
        let client = Arc::new(FakeClient::default());
        let (view, cx) = cx.add_window_view(|_, _| gpui_kit::Empty);
        let request = cx.update(|window, cx| {
            let split = cx.new(|_| SplitLayout::new(&State::default()));
            let mut request = Request::new("");
            request.url = "http://localhost:8787/hang".into();
            let sender = Sender::for_tests(client.clone());
            let request = cx.new(|cx| RequestView::new(sender, split, request, window, cx));
            request.update(cx, |view, cx| view.send(cx));
            request
        });
        cx.run_until_parked();
        assert_eq!((client.sent(), client.aborted(0)), (1, false));
        cx.update(|_, _| drop(request));
        cx.run_until_parked();
        assert!(client.aborted(0));
        drop(view);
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

    use kerux_core::model::{Body, Part, PartContent};
    use kerux_core::view::body::Kind;

    /// Chooses `kind` in the Body section's selector, as a click in its
    /// menu does.
    fn select_body(view: &Entity<RequestView>, kind: Kind, cx: &mut VisualTestContext) {
        let row = Kind::ALL.iter().position(|k| *k == kind).unwrap();
        cx.update(|window, cx| {
            let select = view.read(cx).body_kind_select().clone();
            select.update(cx, |select, cx| {
                select.set_selected_index(Some(IndexPath::default().row(row)), window, cx);
                cx.notify();
            });
        });
        cx.run_until_parked();
    }

    fn body(view: &Entity<RequestView>, cx: &mut VisualTestContext) -> Option<Body> {
        cx.update(|_, cx| view.read(cx).request().body.clone())
    }

    /// The text of the body's code editor.
    fn editor_text(view: &Entity<RequestView>, cx: &mut VisualTestContext) -> String {
        cx.update(|_, cx| {
            let editor = view.read(cx).body_editor().expect("a code editor").clone();
            editor.read(cx).text().to_string()
        })
    }

    /// Puts the focus in the body's code editor, at the end of its text.
    fn focus_editor(view: &Entity<RequestView>, cx: &mut VisualTestContext) {
        cx.update(|window, cx| {
            let editor = view.read(cx).body_editor().expect("a code editor").clone();
            editor.update(cx, |editor, cx| {
                editor.focus(window, cx);
                editor.set_cursor_position(Position::new(u32::MAX, u32::MAX), window, cx);
            });
        });
        cx.run_until_parked();
    }

    /// Pastes `text` into the body's code editor, which pairs no brackets
    /// or quotes as typing may.
    fn paste(view: &Entity<RequestView>, text: &str, cx: &mut VisualTestContext) {
        focus_editor(view, cx);
        cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(text.to_owned()));
        cx.simulate_keystrokes(if cfg!(target_os = "macos") {
            "cmd-v"
        } else {
            "ctrl-v"
        });
        cx.run_until_parked();
    }

    #[gpui_kit::test]
    fn switching_the_body_type_keeps_each_ones_content(cx: &mut TestAppContext) {
        let (view, _sent, _client, cx) = open(cx);
        click("section-body", cx);
        assert_eq!(body(&view, cx), None);
        assert!(cx.debug_bounds("body-editor").is_none());

        select_body(&view, Kind::Json, cx);
        assert!(cx.debug_bounds("body-editor").is_some());
        paste(&view, "{\"name\": \"{{user}}\"}", cx);
        assert_eq!(
            body(&view, cx),
            Some(Body::Json {
                content: "{\"name\": \"{{user}}\"}".into()
            })
        );

        // Text starts with the JSON's text, and is edited on its own.
        select_body(&view, Kind::Text, cx);
        assert_eq!(editor_text(&view, cx), "{\"name\": \"{{user}}\"}");
        focus_editor(&view, cx);
        cx.simulate_input(" plain");
        assert_eq!(
            body(&view, cx),
            Some(Body::Text {
                content: "{\"name\": \"{{user}}\"} plain".into(),
                content_type: None
            })
        );

        select_body(&view, Kind::Form, cx);
        click("add-field", cx);
        cx.simulate_input("a");
        cx.update(|window, cx| {
            let value = view.read(cx).row_input(Rows::Form, 0, false).unwrap();
            value.update(cx, |input, cx| input.focus(window, cx));
        });
        cx.simulate_input("1");
        assert_eq!(
            body(&view, cx),
            Some(Body::Form {
                fields: vec![kerux_core::model::Param::new("a", "1")]
            })
        );
        select_body(&view, Kind::None, cx);
        assert_eq!(body(&view, cx), None);

        // Each comes back as it was left.
        select_body(&view, Kind::Json, cx);
        assert_eq!(editor_text(&view, cx), "{\"name\": \"{{user}}\"}");
        select_body(&view, Kind::Text, cx);
        assert_eq!(editor_text(&view, cx), "{\"name\": \"{{user}}\"} plain");
        select_body(&view, Kind::Form, cx);
        let shown = cx.update(|_, cx| {
            let view = view.read(cx);
            let name = view.row_input(Rows::Form, 0, true).unwrap();
            name.read(cx).value().to_string()
        });
        assert_eq!(shown, "a");

        // Read again from its file, the request keeps nothing else.
        cx.update(|window, cx| {
            view.update(cx, |view, cx| {
                let request = view.request().clone();
                view.set_request(request, window, cx);
            });
        });
        select_body(&view, Kind::Json, cx);
        assert_eq!(editor_text(&view, cx), "");
    }

    #[gpui_kit::test]
    fn json_is_checked_and_formatted(cx: &mut TestAppContext) {
        let (view, _sent, _client, cx) = open(cx);
        click("section-body", cx);
        select_body(&view, Kind::Json, cx);
        paste(&view, "{\"a\":[1,{{n}}],\"b\" 2}", cx);
        // Checked once typing pauses.
        assert!(cx.update(|_, cx| view.read(cx).json_problem().is_none()));
        cx.executor().advance_clock(Duration::from_millis(400));
        cx.run_until_parked();
        let problem = cx.update(|_, cx| view.read(cx).json_problem().cloned());
        assert_eq!(
            problem.map(|p| (p.line, p.column)),
            Some((1, 20)),
            "the missing `:` is found"
        );
        assert!(cx.debug_bounds("json-problem").is_some());

        // Not JSON: Format leaves it.
        click("format-json", cx);
        assert_eq!(editor_text(&view, cx), "{\"a\":[1,{{n}}],\"b\" 2}");

        cx.update(|window, cx| {
            let editor = view.read(cx).body_editor().unwrap().clone();
            editor.update(cx, |editor, cx| {
                editor.replace_all("{\"a\":[1,{{n}}],\"b\":{}}", window, cx)
            });
        });
        cx.run_until_parked();
        click("format-json", cx);
        let formatted = "{\n  \"a\": [\n    1,\n    {{n}}\n  ],\n  \"b\": {}\n}";
        assert_eq!(editor_text(&view, cx), formatted);
        assert_eq!(
            body(&view, cx),
            Some(Body::Json {
                content: formatted.into()
            })
        );
        assert!(cx.debug_bounds("json-problem").is_none());
    }

    #[gpui_kit::test]
    fn picked_files_are_written_relative_to_the_collection(cx: &mut TestAppContext) {
        let (view, _sent, _client, cx) = open(cx);
        let root = std::env::temp_dir().join("kerux-picker").join("api");
        cx.update(|_, cx| {
            view.update(cx, |view, _| view.set_root(Some(root.clone())));
        });
        click("section-body", cx);

        // A file body.
        select_body(&view, Kind::File, cx);
        click("choose-body-file", cx);
        cx.simulate_path_prompt_response(|_| Some(vec![root.join("files").join("data.bin")]));
        cx.run_until_parked();
        assert_eq!(
            body(&view, cx),
            Some(Body::File {
                path: "files/data.bin".into(),
                content_type: None
            })
        );
        let shown = cx.update(|_, cx| view.read(cx).body_path_input().read(cx).value());
        assert_eq!(shown.as_ref(), "files/data.bin");

        // A multipart body: a text part, and one that sends a file.
        select_body(&view, Kind::Multipart, cx);
        click("add-part", cx);
        cx.simulate_input("title");
        click("add-part", cx);
        cx.simulate_input("report");
        click("parts-kind-1", cx);
        click("parts-choose-1", cx);
        let outside = root.parent().unwrap().join("r.csv");
        cx.simulate_path_prompt_response(|_| Some(vec![outside.clone()]));
        cx.run_until_parked();
        let part = |name: &str, content: PartContent| Part {
            name: name.into(),
            content,
            content_type: None,
            enabled: true,
        };
        assert_eq!(
            body(&view, cx),
            Some(Body::Multipart {
                parts: vec![
                    part("title", PartContent::Text(String::new())),
                    part(
                        "report",
                        PartContent::File(outside.to_string_lossy().replace('\\', "/"))
                    ),
                ]
            })
        );
        // A cancelled pick changes nothing.
        click("parts-choose-1", cx);
        cx.simulate_path_prompt_response(|_| None);
        cx.run_until_parked();
        assert_eq!(
            cx.update(|_, cx| Rows::Parts.filled(view.read(cx).request())),
            2
        );
    }
}
