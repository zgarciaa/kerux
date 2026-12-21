//! The auth editor: the Auth section of a request, and the dialog that sets
//! the auth of a folder or of the collection.
//!
//! The logic is in `kerux_core::view::auth`. A credential is hidden behind
//! dots unless it is only `{{variables}}`, and a button shows it. One typed
//! as text goes to the keychain when the auth is saved
//! (`kerux_core::Commands`): no file ever has it. The value of a secret that
//! is already declared is set here too, in a prompt ([`SetSecret`]).

use std::sync::Arc;

use gpui_kit::component::{
    ActiveTheme as _, IconName, IndexPath, Sizable as _, Theme, WindowExt as _,
    button::{Button, ButtonVariants as _},
    dialog::DialogFooter,
    input::{Input, InputEvent, InputState},
    select::{Select, SelectState},
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, AppContext as _, Context, Entity, EventEmitter, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, Styled as _, Subscription, Window, div, px,
};
use kerux_core::model::{ApiKeyLocation, Auth, Sensitive};
use kerux_core::view::auth::{self, EditorPlace, Field, Kept, Kind};

use crate::request_view::mark_variables;

/// The auth in the editor changed.
#[derive(Clone, Copy, Debug)]
pub(crate) struct AuthChanged;

/// A value was given for a secret that a credential uses: keep it in the
/// keychain.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SetSecret {
    /// The environment that declares it; `None`: the collection.
    pub environment: Option<String>,
    pub name: String,
    pub value: Sensitive,
}

/// What the auth is of.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Owner {
    Request,
    Folder,
    /// Has nothing to inherit from.
    Collection,
}

impl Owner {
    fn kinds(self) -> &'static [Kind] {
        match self {
            Owner::Collection => &Kind::ALL[1..],
            Owner::Request | Owner::Folder => &Kind::ALL,
        }
    }
}

/// The places of an API key, as the selector shows them.
const LOCATIONS: [(ApiKeyLocation, &str); 2] = [
    (ApiKeyLocation::Header, "Header"),
    (ApiKeyLocation::Query, "Query param"),
];

type Choice = Entity<SelectState<Vec<SharedString>>>;

pub(crate) struct AuthEditor {
    owner: Owner,
    auth: Auth,
    /// The auths of the kinds not selected.
    kept: Kept,
    kind: Choice,
    location: Choice,
    /// One per field of every kind.
    inputs: Vec<(Field, Entity<InputState>)>,
    /// The credential shows as it is.
    revealed: bool,
    place: Arc<EditorPlace>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<AuthChanged> for AuthEditor {}
impl EventEmitter<SetSecret> for AuthEditor {}

fn choice(items: Vec<SharedString>, window: &mut Window, cx: &mut Context<AuthEditor>) -> Choice {
    cx.new(|cx| SelectState::new(items, Some(IndexPath::default()), window, cx))
}

fn select_row(select: &Choice, row: usize, window: &mut Window, cx: &mut App) {
    let row = IndexPath::default().row(row);
    if select.read(cx).selected_index(cx) != Some(row) {
        select.update(cx, |select, cx| {
            select.set_selected_index(Some(row), window, cx);
        });
    }
}

impl AuthEditor {
    pub(crate) fn new(
        owner: Owner,
        auth: Auth,
        place: Arc<EditorPlace>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let kinds = owner.kinds().iter().map(|kind| kind.label().into());
        let kind = choice(kinds.collect(), window, cx);
        let locations = LOCATIONS.iter().map(|(_, label)| (*label).into());
        let location = choice(locations.collect(), window, cx);
        // Observed rather than subscribed: a row set from code emits no
        // event.
        let mut subscriptions = vec![
            cx.observe_in(&kind, window, |this, select, window, cx| {
                let label = select.read(cx).selected_value().cloned();
                let kind = Kind::ALL
                    .into_iter()
                    .find(|kind| label.as_ref().is_some_and(|label| label == kind.label()));
                if let Some(kind) = kind
                    && auth::switch(&mut this.auth, &mut this.kept, kind)
                {
                    this.changed(window, cx);
                }
            }),
            cx.observe_in(&location, window, |this, select, window, cx| {
                let label = select.read(cx).selected_value().cloned();
                let chosen = LOCATIONS
                    .iter()
                    .find(|(_, known)| label.as_ref().is_some_and(|label| label == known));
                if let (Some((chosen, _)), Auth::ApiKey { location, .. }) = (chosen, &mut this.auth)
                    && location != chosen
                {
                    *location = *chosen;
                    this.changed(window, cx);
                }
            }),
            // The marks hold the theme's colors.
            cx.observe_global_in::<Theme>(window, |this, window, cx| this.sync(window, cx)),
        ];
        let inputs = Field::ALL
            .into_iter()
            .map(|field| {
                let input = cx.new(|cx| {
                    InputState::new(window, cx)
                        .placeholder(match field {
                            Field::Name => "X-Api-Key",
                            Field::Username => "",
                            _ => "{{variable}}, or the value to keep in the keychain",
                        })
                        .masked(field.is_credential())
                });
                subscriptions.push(cx.subscribe_in(
                    &input,
                    window,
                    move |this, input, event, window, cx| {
                        if matches!(event, InputEvent::Change)
                            && field.set(&mut this.auth, &input.read(cx).value())
                        {
                            this.changed(window, cx);
                        }
                    },
                ));
                (field, input)
            })
            .collect();
        let mut this = AuthEditor {
            owner,
            auth,
            kept: Kept::default(),
            kind,
            location,
            inputs,
            revealed: false,
            place,
            _subscriptions: subscriptions,
        };
        this.sync(window, cx);
        this
    }

    pub(crate) fn auth(&self) -> &Auth {
        &self.auth
    }

    /// Shows `auth`, read or saved. Another one than the editor had drops
    /// what was kept of the other kinds, and hides the credential.
    pub(crate) fn set_auth(&mut self, auth: &Auth, window: &mut Window, cx: &mut Context<Self>) {
        self.kept = Kept::default();
        if self.auth != *auth {
            self.auth = auth.clone();
            self.revealed = false;
        }
        self.sync(window, cx);
    }

    /// The variables and the auth above changed.
    pub(crate) fn set_place(
        &mut self,
        place: Arc<EditorPlace>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.place != place {
            self.place = place;
            self.sync(window, cx);
        }
    }

    fn changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sync(window, cx);
        cx.emit(AuthChanged);
    }

    /// The selectors and inputs follow the auth. An input whose text is
    /// already right is left alone, so the cursor of the one being typed in
    /// stays.
    fn sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let kind = Kind::of(&self.auth);
        let row = self.owner.kinds().iter().position(|k| *k == kind);
        select_row(&self.kind, row.unwrap_or(0), window, cx);
        if let Auth::ApiKey { location, .. } = &self.auth {
            let row = LOCATIONS.iter().position(|(known, _)| known == location);
            select_row(&self.location, row.unwrap_or(0), window, cx);
        }
        for (field, input) in &self.inputs {
            // The other kinds' inputs hold nothing: no credential stays in
            // one that does not show.
            let text = field.get(&self.auth).unwrap_or_default();
            let masked = field.is_credential() && !self.revealed && auth::is_hidden(text);
            input.update(cx, |input, cx| {
                if input.value().as_ref() != text {
                    input.set_value(text.to_owned(), window, cx);
                }
                input.set_masked(masked, window, cx);
            });
            mark_variables(input, &self.place.resolvable, cx);
        }
        cx.notify();
    }

    fn toggle_revealed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.revealed = !self.revealed;
        self.sync(window, cx);
    }

    /// The input of `field`, for tests.
    #[cfg(test)]
    pub(crate) fn input(&self, field: Field) -> &Entity<InputState> {
        let input = self.inputs.iter().find(|(known, _)| *known == field);
        &input.expect("one input per field").1
    }

    /// The type selector's state, for tests.
    #[cfg(test)]
    pub(crate) fn kind_select(&self) -> &Choice {
        &self.kind
    }

    /// Asks for the value of the secret `name`, and tells it with a
    /// [`SetSecret`]. The value it has is not read.
    fn prompt_secret(
        &mut self,
        name: String,
        environment: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("New value")
                .masked(true)
        });
        input.update(cx, |input, cx| input.focus(window, cx));
        let this = cx.entity().downgrade();
        let title: SharedString = format!("Value of {name}").into();
        let submit = {
            let input = input.clone();
            std::rc::Rc::new(move |cx: &mut App| {
                let value = input.read(cx).value();
                if value.is_empty() {
                    return false;
                }
                let secret = SetSecret {
                    environment: environment.clone(),
                    name: name.clone(),
                    value: Sensitive::new(value.to_string()),
                };
                let _ = this.update(cx, |_, cx| cx.emit(secret));
                true
            })
        };
        window.open_dialog(cx, move |dialog, _, cx| {
            let on_ok = submit.clone();
            let on_click = submit.clone();
            dialog
                .title(title.clone())
                .w(px(420.))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(
                            div()
                                .debug_selector(|| "secret-value".into())
                                .child(Input::new(&input).mask_toggle()),
                        )
                        .child(
                            div()
                                .text_sm()
                                .text_color(cx.theme().muted_foreground)
                                .child(
                                    "Kept in this computer's keychain, in place of the value it \
                                     has. Everything that uses this secret gets the new one.",
                                ),
                        ),
                )
                .on_ok(move |_, _, cx| on_ok(cx))
                .footer(
                    DialogFooter::new()
                        .child(
                            Button::new("cancel-secret")
                                .label("Cancel")
                                .on_click(|_, window, cx| window.close_dialog(cx)),
                        )
                        .child(div().debug_selector(|| "save-secret".into()).child(
                            Button::new("save-secret").primary().label("Save").on_click(
                                move |_, window, cx| {
                                    if on_click(cx) {
                                        window.close_dialog(cx);
                                    }
                                },
                            ),
                        )),
                )
        });
    }

    /// What there is to say of an auth with no fields.
    pub(crate) fn message(&self) -> Option<String> {
        Some(match (&self.auth, self.owner) {
            (Auth::Inherit, _) => match self.place.auth.inherited() {
                Some(inherited) => inherited.to_string(),
                None => "No auth is sent: there is no collection to inherit from.".into(),
            },
            (Auth::None, Owner::Request) => {
                "No auth is sent, whatever the folder or the collection has.".into()
            }
            (Auth::None, _) => "Requests that inherit from here send no auth.".into(),
            _ => return None,
        })
    }

    fn render_field(&self, field: Field, cx: &Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let text = field.get(&self.auth).unwrap_or_default();
        let hidden = field.is_credential() && auth::is_hidden(text);
        let secret = field
            .is_credential()
            .then(|| self.place.auth.secret_in(text))
            .flatten()
            .map(|(name, environment)| (name.to_owned(), environment.map(str::to_owned)));
        let label = field.label();
        let row = div()
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .child(self.render_label(label, cx))
            .child(
                div()
                    .debug_selector(move || format!("auth-{}", label.to_lowercase()))
                    .flex_1()
                    .min_w_0()
                    .children(
                        self.inputs
                            .iter()
                            .find(|(known, _)| *known == field)
                            .map(|(_, input)| Input::new(input).small().aria_label(label)),
                    ),
            )
            .when(hidden, |row| {
                let (icon, what) = if self.revealed {
                    (IconName::EyeOff, "Hide")
                } else {
                    (IconName::Eye, "Show")
                };
                row.child(
                    div().debug_selector(|| "auth-reveal".into()).child(
                        Button::new("auth-reveal")
                            .ghost()
                            .small()
                            .icon(icon)
                            .accessibility_label(what)
                            .tooltip(what)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.toggle_revealed(window, cx);
                            })),
                    ),
                )
            })
            .when_some(secret, |row, (name, environment)| {
                row.child(
                    div().debug_selector(|| "auth-set-secret".into()).child(
                        Button::new("auth-set-secret")
                            .small()
                            .label("Set value…")
                            .tooltip("Change the secret's value in the keychain")
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.prompt_secret(name.clone(), environment.clone(), window, cx);
                            })),
                    ),
                )
            });
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(row)
            .when(hidden && !text.is_empty(), |field| {
                field.child(
                    div()
                        .debug_selector(|| "auth-note".into())
                        .pl(px(104.))
                        .text_sm()
                        .text_color(theme.muted_foreground)
                        .child(
                            "When saved, this goes to the keychain as a secret; the file gets \
                             only its {{name}}.",
                        ),
                )
            })
    }

    fn render_label(&self, label: &'static str, cx: &Context<Self>) -> impl IntoElement {
        div()
            .w(px(96.))
            .flex_none()
            .text_color(cx.theme().muted_foreground)
            .child(label)
    }
}

impl Render for AuthEditor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let kind = Kind::of(&self.auth);
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div().debug_selector(|| "auth-kind".into()).w_48().child(
                    Select::new(&self.kind)
                        .small()
                        .accessibility_label("Auth type"),
                ),
            )
            .children(self.message().map(|message| {
                div()
                    .debug_selector(|| "auth-message".into())
                    .text_color(cx.theme().muted_foreground)
                    .child(message)
            }))
            .children(
                kind.fields()
                    .iter()
                    .map(|field| self.render_field(*field, cx)),
            )
            .when(kind == Kind::ApiKey, |this| {
                this.child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .child(self.render_label("Send in", cx))
                        .child(
                            div().w_48().child(
                                Select::new(&self.location)
                                    .small()
                                    .accessibility_label("Where the key is sent"),
                            ),
                        ),
                )
            })
    }
}
