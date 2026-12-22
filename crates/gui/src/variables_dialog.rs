//! The dialog that edits variables: those of every environment, with the
//! list of environments beside them, or those of one folder or the
//! collection.
//!
//! What is typed is kept in `kerux_core::view::variables::Drafts` until
//! Save, which writes every environment that was edited. The dialog closes
//! once they are saved; when one is not (a conflict, a keychain that
//! refuses), it says why and keeps what was typed. The value of a secret is
//! never shown: its input is masked and starts empty.

use std::collections::BTreeSet;
use std::rc::Rc;

use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, IconName, Sizable as _, WindowExt as _,
    button::{Button, ButtonVariant, ButtonVariants as _},
    checkbox::Checkbox,
    dialog::{DialogButtonProps, DialogFooter},
    input::{Input, InputEvent, InputState},
    tooltip::Tooltip,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _,
    Render, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, WeakEntity,
    Window, div, px,
};
use kerux_core::VariablesPlace;
use kerux_core::model::Sensitive;
use kerux_core::view::environments::choices;
use kerux_core::view::variables::{Draft, Drafts, Edit as RowEdit, Row};

use crate::collection_view::{CollectionEvent, CollectionView, Edit, Edited};

/// The inputs of one variable.
struct RowInputs {
    name: Entity<InputState>,
    value: Entity<InputState>,
    _subscriptions: [Subscription; 2],
}

pub(crate) struct VariablesDialog {
    collection: WeakEntity<CollectionView>,
    drafts: Drafts,
    /// The name of the environment on show.
    name: Entity<InputState>,
    /// The variables on show.
    rows: Vec<RowInputs>,
    /// What is being saved; the dialog closes when nothing is left.
    saving: BTreeSet<VariablesPlace>,
    error: Option<SharedString>,
    _subscriptions: [Subscription; 2],
}

impl VariablesDialog {
    /// Opens the dialog over the window of `cx`'s collection.
    pub(crate) fn open(
        title: SharedString,
        drafts: Drafts,
        window: &mut Window,
        cx: &mut Context<CollectionView>,
    ) -> Entity<Self> {
        let collection = cx.entity();
        let this = cx.new(|cx| Self::new(&collection, drafts, window, cx));
        let shown = this.clone();
        window.open_dialog(cx, move |dialog, _, _| {
            let save = {
                let this = shown.clone();
                Rc::new(move |window: &mut Window, cx: &mut gpui_kit::App| {
                    this.update(cx, |this, cx| this.save(window, cx));
                })
            };
            let on_ok = save.clone();
            dialog
                .title(title.clone())
                .w(px(780.))
                // A click outside would lose what was typed.
                .overlay_closable(false)
                .child(
                    div()
                        .debug_selector(|| "variables-dialog".into())
                        .child(shown.clone()),
                )
                // The dialog closes itself once everything is saved.
                .on_ok(move |_, window, cx| {
                    on_ok(window, cx);
                    false
                })
                .footer(
                    DialogFooter::new()
                        .child(
                            div().debug_selector(|| "cancel-variables".into()).child(
                                Button::new("cancel-variables")
                                    .label("Cancel")
                                    .on_click(|_, window, cx| window.close_dialog(cx)),
                            ),
                        )
                        .child(
                            div().debug_selector(|| "save-variables".into()).child(
                                Button::new("save-variables")
                                    .primary()
                                    .label("Save")
                                    .on_click(move |_, window, cx| save(window, cx)),
                            ),
                        ),
                )
        });
        this
    }

    fn new(
        collection: &Entity<CollectionView>,
        drafts: Drafts,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let name = cx.new(|cx| InputState::new(window, cx).placeholder("Environment name"));
        let subscriptions = [
            cx.subscribe_in(collection, window, Self::on_collection),
            cx.subscribe(&name, |this, name, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change)
                    && let Some(draft) = this.drafts.selected_mut()
                {
                    draft.name = name.read(cx).value().to_string();
                    cx.notify();
                }
            }),
        ];
        let mut this = VariablesDialog {
            collection: collection.downgrade(),
            drafts,
            name,
            rows: Vec::new(),
            saving: BTreeSet::new(),
            error: None,
            _subscriptions: subscriptions,
        };
        this.sync(window, cx);
        this
    }

    fn on_collection(
        &mut self,
        view: &Entity<CollectionView>,
        event: &CollectionEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let CollectionEvent::Failed(why) = event {
            self.saving.clear();
            self.error = Some(why.clone().into());
        }
        {
            let Some(collection) = view.read(cx).collection() else {
                return;
            };
            if let CollectionEvent::Edited(Edited::Variables(place)) = event {
                self.drafts.saved(collection, place);
            }
            self.drafts.reload(collection);
        }
        match event {
            CollectionEvent::Edited(Edited::NewEnvironment(stem)) => {
                self.drafts
                    .select(VariablesPlace::Environment(stem.clone()));
            }
            CollectionEvent::Edited(Edited::Variables(place))
                if self.saving.remove(place) && self.saving.is_empty() =>
            {
                window.close_dialog(cx);
            }
            _ => {}
        }
        self.sync(window, cx);
    }

    /// Saves every draft with edits, or shows the one that cannot be saved.
    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.saving.is_empty() {
            return;
        }
        self.error = None;
        match self.drafts.to_save() {
            Ok(saves) if saves.is_empty() => window.close_dialog(cx),
            Ok(saves) => {
                self.saving = saves.iter().map(|save| save.place.clone()).collect();
                let _ = self.collection.update(cx, |view, cx| {
                    for save in saves {
                        view.edit(Edit::Variables(Box::new(save)), cx);
                    }
                });
            }
            Err(place) => {
                self.drafts.select(place);
                self.sync(window, cx);
            }
        }
        cx.notify();
    }

    fn select(&mut self, place: VariablesPlace, window: &mut Window, cx: &mut Context<Self>) {
        self.drafts.select(place);
        self.sync(window, cx);
    }

    fn row(&self, index: usize) -> Option<&Row> {
        self.drafts.selected()?.1.table.rows().get(index)
    }

    /// The inputs follow the draft on show. One whose text is already right
    /// is left alone, so the cursor of the one being typed in stays.
    fn sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (name, rows) = match self.drafts.selected() {
            Some((_, draft)) => (draft.name.clone(), draft.table.rows().to_vec()),
            None => Default::default(),
        };
        self.name.update(cx, |input, cx| {
            if input.value().as_ref() != name.as_str() {
                input.set_value(name, window, cx);
            }
        });
        self.rows.truncate(rows.len());
        while self.rows.len() < rows.len() {
            let row = Self::row_inputs(window, cx);
            self.rows.push(row);
        }
        for (row, inputs) in rows.iter().zip(&self.rows) {
            inputs.name.update(cx, |input, cx| {
                if input.value().as_ref() != row.name.as_str() {
                    input.set_value(row.name.clone(), window, cx);
                }
            });
            inputs.value.update(cx, |input, cx| {
                // Before the text, which must not show for a frame.
                input.set_masked(row.secret, window, cx);
                input.set_placeholder(row.placeholder(), window, cx);
                if input.value().as_ref() != row.value.expose() {
                    input.set_value(row.value.expose().to_owned(), window, cx);
                }
            });
        }
        cx.notify();
    }

    fn row_inputs(window: &mut Window, cx: &mut Context<Self>) -> RowInputs {
        let name = cx.new(|cx| InputState::new(window, cx).placeholder("Name"));
        let value = cx.new(|cx| InputState::new(window, cx));
        let subscriptions = [
            cx.subscribe(&name, |this, input, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change)
                    && let Some(index) = this.rows.iter().position(|row| row.name == input)
                {
                    let name = input.read(cx).value().to_string();
                    this.apply(RowEdit::Name(index, name), cx);
                }
            }),
            cx.subscribe(&value, |this, input, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change)
                    && let Some(index) = this.rows.iter().position(|row| row.value == input)
                {
                    let value = Sensitive::new(input.read(cx).value().to_string());
                    this.apply(RowEdit::Value(index, value), cx);
                }
            }),
        ];
        RowInputs {
            name,
            value,
            _subscriptions: subscriptions,
        }
    }

    fn apply(&mut self, edit: RowEdit, cx: &mut Context<Self>) {
        if let Some(draft) = self.drafts.selected_mut() {
            draft.table.apply(edit);
            cx.notify();
        }
    }

    fn add_row(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.apply(RowEdit::Add, cx);
        self.sync(window, cx);
        if let Some(row) = self.rows.last() {
            row.name.update(cx, |input, cx| input.focus(window, cx));
        }
    }

    fn remove_row(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        // The inputs move with their rows.
        if index < self.rows.len() {
            self.rows.remove(index);
        }
        self.apply(RowEdit::Remove(index), cx);
        self.sync(window, cx);
    }

    fn set_secret(
        &mut self,
        index: usize,
        secret: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.apply(RowEdit::Secret(index, secret), cx);
        self.sync(window, cx);
    }

    /// Asks for the name of a new environment, a copy of `from` if given.
    fn new_environment(
        &mut self,
        from: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.error = None;
        let _ = self.collection.update(cx, |view, cx| {
            view.prompt_environment(from.as_deref(), window, cx);
        });
    }

    /// Asks before deleting the environment `stem`, named `name`.
    fn confirm_delete(
        &mut self,
        stem: String,
        name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.error = None;
        let title: SharedString = format!("Delete the environment “{name}”?").into();
        let collection = self.collection.clone();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let (stem, collection) = (stem.clone(), collection.clone());
            alert
                .title(title.clone())
                .description(
                    "Its file goes to the trash, where you can restore it. The values of its \
                     secrets stay in this computer's keychain.",
                )
                .button_props(
                    DialogButtonProps::default()
                        .ok_text("Delete")
                        .ok_variant(ButtonVariant::Danger)
                        .show_cancel(true),
                )
                .on_ok(move |_, _, cx| {
                    let edit = Edit::DeleteEnvironment { stem: stem.clone() };
                    let _ = collection.update(cx, |view, cx| view.edit(edit, cx));
                    true
                })
        });
    }

    /// The inputs of the row at `index`, for tests.
    #[cfg(test)]
    pub(crate) fn value_input(&self, index: usize) -> &Entity<InputState> {
        &self.rows[index].value
    }

    /// The environments, with a mark on those with edits.
    fn render_list(&self, cx: &Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let choices = self
            .collection
            .upgrade()
            .and_then(|view| view.read(cx).collection().map(choices))
            .unwrap_or_default();
        let selected = self.drafts.selected().map(|(place, _)| place);
        let rows = choices.into_iter().enumerate().map(|(index, choice)| {
            let place = VariablesPlace::Environment(choice.stem.clone());
            let is_selected = selected == Some(&place);
            let edited = self.drafts.is_edited(&place);
            div()
                .id(("environment", index))
                .debug_selector(move || format!("environment-{}", choice.stem))
                .flex()
                .items_center()
                .gap_1()
                .px_2()
                .py_1()
                .rounded_md()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .text_ellipsis()
                        .whitespace_nowrap()
                        .child(choice.label),
                )
                .when(edited, |row| {
                    row.child(div().text_color(theme.muted_foreground).child("•"))
                })
                .map(|row| match choice.error {
                    Some(why) => row
                        .text_color(theme.danger)
                        .tooltip(move |window, cx| Tooltip::new(why.clone()).build(window, cx)),
                    None => row
                        .cursor_pointer()
                        .when(is_selected, |row| {
                            row.bg(theme.accent).text_color(theme.accent_foreground)
                        })
                        .when(!is_selected, |row| {
                            row.hover(|row| row.bg(theme.list_hover))
                        })
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.select(place.clone(), window, cx);
                        })),
                })
        });
        div()
            .w(px(190.))
            .flex_none()
            .flex()
            .flex_col()
            .gap_1()
            .pr_3()
            .border_r_1()
            .border_color(theme.border)
            .children(rows)
            .child(
                div().flex().child(
                    div().debug_selector(|| "new-environment".into()).child(
                        Button::new("new-environment")
                            .ghost()
                            .small()
                            .icon(IconName::Plus)
                            .label("New environment")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.new_environment(None, window, cx);
                            })),
                    ),
                ),
            )
    }

    /// The name of the environment `stem`, and what can be done with it.
    fn render_environment(
        &self,
        stem: &str,
        draft: &Draft,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let edited = draft.is_edited();
        let from = stem.to_owned();
        let (stem, name) = (stem.to_owned(), draft.name.clone());
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .debug_selector(|| "environment-name".into())
                            .flex_1()
                            .min_w_0()
                            .child(
                                Input::new(&self.name)
                                    .small()
                                    .aria_label("Environment name"),
                            ),
                    )
                    .child(
                        div()
                            .debug_selector(|| "duplicate-environment".into())
                            .child(
                                Button::new("duplicate-environment")
                                    .small()
                                    .label("Duplicate…")
                                    .disabled(edited)
                                    .tooltip(if edited {
                                        "Save the changes first: the copy is of what is saved"
                                    } else {
                                        "A new environment with these variables"
                                    })
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.new_environment(Some(from.clone()), window, cx);
                                    })),
                            ),
                    )
                    .child(
                        div().debug_selector(|| "delete-environment".into()).child(
                            Button::new("delete-environment")
                                .small()
                                .label("Delete…")
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.confirm_delete(stem.clone(), &name, window, cx);
                                })),
                        ),
                    ),
            )
            .when(draft.name_is_empty(), |this| {
                this.child(problem("An environment needs a name.".into(), cx))
            })
    }

    fn render_row(
        &self,
        index: usize,
        inputs: &RowInputs,
        secrets: bool,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let row = self.row(index);
        let secret = row.is_some_and(|row| row.secret);
        let why = self
            .drafts
            .selected()
            .and_then(|(_, draft)| draft.table.problem(index));
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .debug_selector(move || format!("variable-name-{index}"))
                            .w(px(180.))
                            .flex_none()
                            .child(Input::new(&inputs.name).small().aria_label("Name")),
                    )
                    .child(
                        div()
                            .debug_selector(move || format!("variable-value-{index}"))
                            .flex_1()
                            .min_w_0()
                            .child(Input::new(&inputs.value).small().aria_label("Value")),
                    )
                    .when(secrets, |this| {
                        this.child(
                            div()
                                .debug_selector(move || format!("variable-secret-{index}"))
                                .flex_none()
                                .child(
                                    Checkbox::new(("variable-secret", index))
                                        .label("Secret")
                                        .checked(secret)
                                        .on_click(cx.listener(
                                            move |this, checked: &bool, window, cx| {
                                                this.set_secret(index, *checked, window, cx);
                                            },
                                        )),
                                ),
                        )
                    })
                    .child(
                        div()
                            .debug_selector(move || format!("variable-delete-{index}"))
                            .flex_none()
                            .child(
                                Button::new(("variable-delete", index))
                                    .ghost()
                                    .xsmall()
                                    .icon(IconName::Close)
                                    .accessibility_label("Delete this variable")
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.remove_row(index, window, cx);
                                    })),
                            ),
                    ),
            )
            .children(why.map(|why| {
                div()
                    .debug_selector(move || format!("variable-problem-{index}"))
                    .child(problem(why.to_string().into(), cx))
            }))
    }

    /// The variables on show.
    fn render_table(
        &self,
        place: &VariablesPlace,
        draft: &Draft,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let theme = cx.theme();
        let secrets = place.has_secrets();
        let rows = self
            .rows
            .iter()
            .enumerate()
            .map(|(index, inputs)| self.render_row(index, inputs, secrets, cx));
        div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap_2()
            .when_some(environment(place), |this, stem| {
                this.child(self.render_environment(stem, draft, cx))
            })
            .when(draft.changed_on_disk(), |this| {
                this.child(
                    div()
                        .debug_selector(|| "variables-changed".into())
                        .text_sm()
                        .text_color(theme.warning)
                        .child(
                            "The file changed on disk since you started. Saving puts these \
                             variables in place of the ones it has now.",
                        ),
                )
            })
            .children(rows)
            .child(
                div().flex().child(
                    div().debug_selector(|| "add-variable".into()).child(
                        Button::new("add-variable")
                            .ghost()
                            .small()
                            .icon(IconName::Plus)
                            .label("Add variable")
                            .on_click(cx.listener(|this, _, window, cx| this.add_row(window, cx))),
                    ),
                ),
            )
            .child(
                div()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child(if secrets {
                        "The value of a secret is kept in this computer's keychain; the file only \
                         says that the variable is one."
                    } else {
                        "A folder has no secrets: they go in the collection or an environment."
                    }),
            )
    }
}

/// The file stem of an environment.
fn environment(place: &VariablesPlace) -> Option<&str> {
    match place {
        VariablesPlace::Environment(stem) => Some(stem),
        _ => None,
    }
}

/// Why something typed cannot be saved.
fn problem(why: SharedString, cx: &Context<VariablesDialog>) -> impl IntoElement {
    div().text_sm().text_color(cx.theme().danger).child(why)
}

impl Render for VariablesDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let content = match self.drafts.selected() {
            Some((place, draft)) => self.render_table(place, draft, cx).into_any_element(),
            None => div()
                .flex_1()
                .text_color(cx.theme().muted_foreground)
                .child(
                    "An environment gives variables other values: the address of a local server, \
                     or of the one in production. There are none yet.",
                )
                .into_any_element(),
        };
        div()
            .flex()
            .flex_col()
            .gap_2()
            .children(self.error.clone().map(|why| {
                div()
                    .debug_selector(|| "variables-error".into())
                    .child(problem(why, cx))
            }))
            .child(
                div()
                    .flex()
                    .gap_3()
                    .when(self.drafts.lists_environments(), |this| {
                        this.child(self.render_list(cx))
                    })
                    .child(content),
            )
    }
}
