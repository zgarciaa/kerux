//! The Body section of the request view: the kind selector, a code editor
//! per text kind (JSON, XML, text) with Tree-sitter highlighting, the form
//! and multipart tables (in the view's `render_rows`) and the file body.
//!
//! Each kind keeps its content while the selector switches between them
//! (`kerux_core::view::body::switch`); only the selected one is saved. A
//! JSON body is checked on the background executor once typing pauses, and
//! "Format JSON" runs there too: the UI thread never parses a body.

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Duration;

use gpui_kit::component::{
    ActiveTheme as _, IconName, IndexPath, Sizable as _,
    button::{Button, ButtonVariants as _},
    input::{Editor, EditorState, Input, InputEvent, InputState},
    select::{Select, SelectState},
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _,
    PathPromptOptions, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription,
    Task, Window, div, relative,
};
use kerux_core::view::body::{self, JsonProblem, Kept, Kind};
use kerux_core::view::editor::{Edit, Rows};

use super::RequestView;

/// How long typing pauses before a JSON body is checked.
const CHECK_DELAY: Duration = Duration::from_millis(300);

/// What the Body section holds besides the request.
pub(super) struct BodyEditor {
    kind: Entity<SelectState<Vec<SharedString>>>,
    /// The bodies of the kinds not selected.
    kept: Kept,
    /// One per text kind shown so far, each with the content of its kind.
    editors: HashMap<Kind, Entity<EditorState>>,
    /// The path of a `file` body.
    path: Entity<InputState>,
    /// Why the JSON body is not JSON, when it is not.
    problem: Option<JsonProblem>,
    check: Option<Task<()>>,
    format: Option<Task<()>>,
    /// The collection folder, which picked files are relative to.
    root: Option<PathBuf>,
    _subscriptions: Vec<Subscription>,
}

/// The kinds the selector offers, in its order, and the row of `kind`.
fn kind_items(kind: Kind) -> (Vec<SharedString>, IndexPath) {
    let items = Kind::ALL.iter().map(|kind| kind.label().into()).collect();
    let row = Kind::ALL.iter().position(|k| *k == kind).unwrap_or(0);
    (items, IndexPath::default().row(row))
}

impl BodyEditor {
    pub(super) fn new(kind: Kind, window: &mut Window, cx: &mut Context<RequestView>) -> Self {
        let (items, selected) = kind_items(kind);
        let select = cx.new(|cx| SelectState::new(items, Some(selected), window, cx));
        // Observed rather than subscribed: a kind set from code emits no
        // event.
        let on_kind = cx.observe_in(&select, window, |this, select, window, cx| {
            let label = select.read(cx).selected_value().cloned();
            let Some(kind) = Kind::ALL
                .into_iter()
                .find(|kind| label.as_ref().is_some_and(|label| label == kind.label()))
            else {
                return;
            };
            this.switch_body(kind, window, cx);
        });
        let path = cx.new(|cx| InputState::new(window, cx).placeholder("files/data.bin"));
        let on_path = cx.subscribe_in(&path, window, |this, path, event, window, cx| {
            if matches!(event, InputEvent::Change) {
                let text = path.read(cx).value().to_string();
                this.edit(Edit::Path(text), window, cx);
                this.highlight(path, cx);
            }
        });
        BodyEditor {
            kind: select,
            kept: Kept::default(),
            editors: HashMap::new(),
            path,
            problem: None,
            check: None,
            format: None,
            root: None,
            _subscriptions: vec![on_kind, on_path],
        }
    }

    pub(super) fn path_input(&self) -> &Entity<InputState> {
        &self.path
    }

    pub(super) fn set_root(&mut self, root: Option<PathBuf>) {
        self.root = root;
    }

    /// Drops the bodies kept for the other kinds: the request was saved or
    /// read again.
    pub(super) fn forget_kept(&mut self) {
        self.kept = Kept::default();
    }
}

impl RequestView {
    /// The kind of the request's body.
    pub(crate) fn body_kind(&self) -> Kind {
        Kind::of(self.request.body.as_ref())
    }

    /// Switches the body to `kind`, keeping the one it had.
    pub(crate) fn switch_body(&mut self, kind: Kind, window: &mut Window, cx: &mut Context<Self>) {
        if body::switch(&mut self.request, &mut self.body.kept, kind) {
            self.sync_body(window, cx);
            cx.notify();
        }
    }

    /// The Body section follows the request: the selector shows its kind,
    /// and the editor, table or path input of that kind its content. An
    /// input whose text is already right is left alone, so the cursor of the
    /// one being typed in stays.
    pub(super) fn sync_body(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let kind = self.body_kind();
        let (items, selected) = kind_items(kind);
        let shown = self.body.kind.read(cx).selected_index(cx);
        if shown != Some(selected) {
            self.body.kind.update(cx, |select, cx| {
                select.set_items(items, window, cx);
                select.set_selected_index(Some(selected), window, cx);
            });
        }
        match kind {
            Kind::Json | Kind::Xml | Kind::Text => {
                let content = body::content(self.request.body.as_ref())
                    .unwrap_or_default()
                    .to_owned();
                let editor = self.text_editor(kind, window, cx);
                if *editor.read(cx).text() != content {
                    editor.update(cx, |editor, cx| editor.set_value(content, window, cx));
                }
                self.check_json_later(cx);
            }
            Kind::File => {
                if let Some(kerux_core::model::Body::File { path, .. }) = &self.request.body
                    && self.body.path.read(cx).value().as_ref() != path.as_str()
                {
                    let path = path.clone();
                    self.body
                        .path
                        .update(cx, |input, cx| input.set_value(path, window, cx));
                }
                let input = self.body.path.clone();
                self.highlight(&input, cx);
            }
            Kind::Form => self.sync_rows(Rows::Form, window, cx),
            Kind::Multipart => self.sync_rows(Rows::Parts, window, cx),
            Kind::None => {}
        }
        if kind != Kind::Json {
            self.body.problem = None;
            self.body.check = None;
        }
    }

    /// The code editor of a text kind, made the first time it is shown.
    fn text_editor(
        &mut self,
        kind: Kind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<EditorState> {
        if let Some(editor) = self.body.editors.get(&kind) {
            return editor.clone();
        }
        let language = match kind {
            Kind::Json => "json",
            Kind::Xml => "xml",
            _ => "text",
        };
        let editor = cx.new(|cx| {
            EditorState::new(window, cx)
                .language(language)
                .line_number(true)
                .soft_wrap(false)
        });
        let on_change = cx.subscribe_in(&editor, window, move |this, editor, event, _, cx| {
            if !matches!(event, InputEvent::Change) || this.body_kind() != kind {
                return;
            }
            let text = editor.read(cx).text().to_string();
            kerux_core::view::editor::apply(&mut this.request, Edit::Content(text));
            this.check_json_later(cx);
            cx.notify();
        });
        self.body._subscriptions.push(on_change);
        self.body.editors.insert(kind, editor.clone());
        editor
    }

    /// The code editor of the body's kind, if it is a text kind.
    pub(crate) fn body_editor(&self) -> Option<&Entity<EditorState>> {
        self.body.editors.get(&self.body_kind())
    }

    /// Checks the JSON body once typing pauses, on the background executor.
    fn check_json_later(&mut self, cx: &mut Context<Self>) {
        if self.body_kind() != Kind::Json {
            return;
        }
        self.body.check = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(CHECK_DELAY).await;
            let Ok(Some(text)) = this.update(cx, |this, _| {
                body::content(this.request.body.as_ref()).map(str::to_owned)
            }) else {
                return;
            };
            let problem = cx
                .background_spawn(async move { body::check_json(&text).err() })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.body.problem != problem {
                    this.body.problem = problem;
                    cx.notify();
                }
            });
        }));
    }

    /// The JSON body's problem, once checked.
    #[cfg(test)]
    pub(crate) fn json_problem(&self) -> Option<&JsonProblem> {
        self.body.problem.as_ref()
    }

    /// The kind selector's state, for tests.
    #[cfg(test)]
    pub(crate) fn body_kind_select(&self) -> &Entity<SelectState<Vec<SharedString>>> {
        &self.body.kind
    }

    /// The file body's path input, for tests.
    #[cfg(test)]
    pub(crate) fn body_path_input(&self) -> &Entity<InputState> {
        &self.body.path
    }

    /// "Format JSON": lays the JSON body out again, on the background
    /// executor; the editor gets the result unless it was typed in
    /// meanwhile. A body that is not JSON stays, and its problem shows.
    pub(crate) fn format_json(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(text) = body::content(self.request.body.as_ref())
            .filter(|_| self.body_kind() == Kind::Json)
            .map(str::to_owned)
        else {
            return;
        };
        self.body.format = Some(cx.spawn_in(window, async move |this, cx| {
            let (text, formatted) = cx
                .background_spawn(async move {
                    let formatted = body::format_json(&text);
                    (text, formatted)
                })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                if body::content(this.request.body.as_ref()) != Some(text.as_str()) {
                    return;
                }
                match formatted {
                    Ok(formatted) if formatted != text => {
                        kerux_core::view::editor::apply(
                            &mut this.request,
                            Edit::Content(formatted.clone()),
                        );
                        this.body.problem = None;
                        // Undoable, as an edit is.
                        if let Some(editor) = this.body.editors.get(&Kind::Json) {
                            editor.update(cx, |editor, cx| {
                                editor.replace_all(formatted, window, cx);
                            });
                        }
                    }
                    Ok(_) => this.body.problem = None,
                    Err(problem) => this.body.problem = Some(problem),
                }
                cx.notify();
            });
        }));
    }

    /// Asks for a file, then writes its path, relative to the collection
    /// when inside it, as the file body's path or as the value of the part
    /// whose value input is `part`.
    pub(super) fn choose_file(
        &mut self,
        part: Option<Entity<InputState>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Choose".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else {
                return;
            };
            let Some(picked) = paths.into_iter().next() else {
                return;
            };
            let _ = this.update_in(cx, |this, window, cx| {
                let path = body::stored_path(this.body.root.as_deref(), &picked);
                match &part {
                    None => {
                        this.edit(Edit::Path(path.clone()), window, cx);
                        this.body
                            .path
                            .update(cx, |input, cx| input.set_value(path, window, cx));
                        let input = this.body.path.clone();
                        this.highlight(&input, cx);
                    }
                    Some(input) => {
                        let Some(index) = this.parts.iter().position(|row| row.value == *input)
                        else {
                            return;
                        };
                        this.edit(Edit::PartFile(index, true), window, cx);
                        this.edit(Edit::Value(Rows::Parts, index, path), window, cx);
                        this.sync_rows(Rows::Parts, window, cx);
                    }
                }
            });
        })
        .detach();
    }

    /// The kind selector, and what the kind shows under it.
    pub(super) fn render_body(&self, cx: &Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let kind = self.body_kind();
        let toolbar = div()
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .child(
                div()
                    .debug_selector(|| "body-kind".into())
                    .w_48()
                    .flex_none()
                    .child(
                        Select::new(&self.body.kind)
                            .small()
                            .accessibility_label("Body type"),
                    ),
            )
            .when(kind == Kind::Json, |bar| {
                bar.child(
                    div().debug_selector(|| "format-json".into()).child(
                        Button::new("format-json")
                            .ghost()
                            .small()
                            .label("Format JSON")
                            .on_click(
                                cx.listener(|this, _, window, cx| this.format_json(window, cx)),
                            ),
                    ),
                )
            })
            .when_some(
                self.body.problem.as_ref().filter(|_| kind == Kind::Json),
                |bar, problem| {
                    bar.child(
                        div()
                            .debug_selector(|| "json-problem".into())
                            .min_w_0()
                            .truncate()
                            .text_sm()
                            .text_color(theme.danger)
                            .child(problem.to_string()),
                    )
                },
            );
        let content = div().flex().flex_col().flex_1().min_h_0();
        let content = match kind {
            Kind::None => content
                .items_center()
                .justify_center()
                .text_color(theme.muted_foreground)
                .child("This request has no body."),
            Kind::Json | Kind::Xml | Kind::Text => match self.body.editors.get(&kind) {
                Some(editor) => content.child(
                    div()
                        .debug_selector(|| "body-editor".into())
                        .flex_1()
                        .min_h_0()
                        .child(Editor::new(editor).h(relative(1.)).aria_label("Body")),
                ),
                None => content,
            },
            Kind::Form | Kind::Multipart => content.child(
                div()
                    .id("body-rows")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(self.render_rows(
                        if kind == Kind::Form {
                            Rows::Form
                        } else {
                            Rows::Parts
                        },
                        cx,
                    )),
            ),
            Kind::File => content.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .debug_selector(|| "body-path".into())
                            .flex_1()
                            .min_w_0()
                            .child(Input::new(&self.body.path).small()),
                    )
                    .child(
                        div().debug_selector(|| "choose-body-file".into()).child(
                            Button::new("choose-body-file")
                                .small()
                                .icon(IconName::FolderOpen)
                                .label("Choose file…")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.choose_file(None, window, cx)
                                })),
                        ),
                    ),
            ),
        };
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .gap_2()
            .pt_2()
            .child(toolbar)
            .child(content)
    }
}

impl RequestView {
    /// The size of a JSON, XML or text body, for the bench.
    pub(crate) fn body_bytes(&self) -> usize {
        body::content(self.request.body.as_ref()).map_or(0, str::len)
    }

    /// Bench op `body <file>`: `text` as the JSON body, shown in the Body
    /// section with the focus in its editor; acked after the next frame.
    pub(crate) fn bench_body(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        let bytes = text.len();
        self.switch_body(Kind::Json, window, cx);
        kerux_core::view::editor::apply(&mut self.request, Edit::Content(text));
        self.sync_body(window, cx);
        self.section = super::Section::Body;
        if let Some(editor) = self.body_editor().cloned() {
            editor.update(cx, |editor, cx| editor.focus(window, cx));
        }
        crate::bench::ack_after_next_frame_with("body", format!("bytes={bytes}"));
        cx.notify();
    }
}
