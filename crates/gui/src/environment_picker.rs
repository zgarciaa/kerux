//! The environment selector in the title bar: a button that says which
//! environment is active, and its menu, which Mod+E opens too.
//!
//! The list is `kerux_core::view::environments`; the choice is kept by the
//! [`CollectionView`] in the app's state.

use gpui_kit::component::{
    Icon, IconName, Sizable as _,
    button::{Button, ButtonVariants as _},
    menu::{PopupMenu, PopupMenuItem},
    popover::Popover,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    Anchor, Context, DismissEvent, Entity, Focusable as _, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, Styled as _, Subscription, Window, div, px,
};
use kerux_core::view::environments::{Choice, Current, choices, current};

use crate::collection_view::CollectionView;

pub(crate) struct EnvironmentPicker {
    collection: Entity<CollectionView>,
    /// The menu while it is open, and what closes it.
    menu: Option<(Entity<PopupMenu>, Subscription)>,
    _changes: Subscription,
}

impl EnvironmentPicker {
    pub(crate) fn new(collection: Entity<CollectionView>, cx: &mut Context<Self>) -> Self {
        EnvironmentPicker {
            _changes: cx.observe(&collection, |_, _, cx| cx.notify()),
            collection,
            menu: None,
        }
    }

    #[cfg(test)]
    pub(crate) fn is_open(&self) -> bool {
        self.menu.is_some()
    }

    /// Opens the menu, or closes it.
    pub(crate) fn toggle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.set_open(self.menu.is_none(), window, cx);
    }

    fn set_open(&mut self, open: bool, window: &mut Window, cx: &mut Context<Self>) {
        if open == self.menu.is_some() {
            return;
        }
        self.menu = if open { self.build(window, cx) } else { None };
        cx.notify();
    }

    fn build(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<(Entity<PopupMenu>, Subscription)> {
        let view = self.collection.read(cx);
        let active = view.environment(cx).map(str::to_owned);
        let choices = choices(view.collection()?);
        let choose = |label: SharedString, stem: Option<String>| {
            let collection = self.collection.downgrade();
            PopupMenuItem::new(label)
                .checked(active == stem)
                .on_click(move |_, _, cx| {
                    let _ = collection.update(cx, |collection, cx| {
                        collection.choose_environment(stem.as_deref(), cx);
                    });
                })
        };
        let mut items = vec![choose("No environment".into(), None)];
        for Choice { stem, label, error } in choices {
            items.push(match error {
                None => choose(label.into(), Some(stem)),
                Some(_) => PopupMenuItem::new(format!("{label} (does not load)")).disabled(true),
            });
        }
        let edit = {
            let collection = self.collection.downgrade();
            PopupMenuItem::new("Edit environments…").on_click(move |_, window, cx| {
                let _ = collection.update(cx, |collection, cx| {
                    collection.edit_environments(window, cx);
                });
            })
        };
        let menu = PopupMenu::build(window, cx, |menu, _, _| {
            let menu = menu.scrollable(true).max_h(px(420.));
            items
                .into_iter()
                .fold(menu, PopupMenu::item)
                .separator()
                .item(edit)
        });
        let dismissed = cx.subscribe_in(&menu, window, |this, _, _: &DismissEvent, window, cx| {
            this.set_open(false, window, cx);
        });
        Some((menu, dismissed))
    }
}

impl Render for EnvironmentPicker {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let view = self.collection.read(cx);
        // Without a collection there is nothing to choose from.
        let Some(collection) = view.collection() else {
            return div();
        };
        let (label, tooltip, missing) = match current(collection, view.chosen_environment(cx)) {
            Current::None => ("No environment".to_owned(), None, false),
            Current::Active(label) => (label, None, false),
            Current::Unavailable { stem, why } => (stem, Some(why), true),
        };
        let tooltip = tooltip.unwrap_or_else(|| "The active environment".to_owned());
        let button = Button::new("environment")
            .ghost()
            .small()
            .when(missing, |button| {
                button.icon(Icon::new(IconName::TriangleAlert))
            })
            .label(label.clone())
            .accessibility_label(format!("Environment: {label}"))
            .dropdown_caret(true)
            .tooltip(tooltip);
        let this = cx.entity().downgrade();
        let popover = Popover::new("environment-menu")
            .appearance(false)
            .overlay_closable(false)
            .anchor(Anchor::TopRight)
            .trigger(button)
            .open(self.menu.is_some())
            .on_open_change(move |open, window, cx| {
                let _ = this.update(cx, |this, cx| this.set_open(*open, window, cx));
            })
            .when_some(self.menu.as_ref(), |popover, (menu, _)| {
                let shown = menu.clone();
                popover
                    .track_focus(&menu.focus_handle(cx))
                    .content(move |_, _, _| shown.clone())
            });
        div()
            .debug_selector(|| "environment".into())
            .max_w(px(260.))
            .child(popover)
    }
}
