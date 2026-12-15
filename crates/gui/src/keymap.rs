//! The key bindings: the fixed table of Phase 2
//! ([docs/phase-2/README.md](../../../docs/phase-2/README.md#keybindings)).
//! A row lands with the milestone that has its action.

use gpui_kit::{App, KeyBinding};

use crate::{
    CloseTab, OpenSelected, SelectChild, SelectNext, SelectParent, SelectPrevious, Send,
    collection_view, request_view, shell,
};

/// GPUI's static `KeyBinding::new` does not resolve the `secondary-` alias,
/// so the platform is chosen here.
macro_rules! secondary {
    ($key:literal) => {
        if cfg!(target_os = "macos") {
            concat!("cmd-", $key)
        } else {
            concat!("ctrl-", $key)
        }
    };
}

pub(crate) const SEND: &str = secondary!("enter");
pub(crate) const CLOSE_TAB: &str = secondary!("w");

pub(crate) fn bind(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new(SEND, Send, Some(request_view::KEY_CONTEXT)),
        KeyBinding::new(CLOSE_TAB, CloseTab, Some(shell::KEY_CONTEXT)),
        // Moving in the tree, as in any list.
        KeyBinding::new("up", SelectPrevious, Some(collection_view::KEY_CONTEXT)),
        KeyBinding::new("down", SelectNext, Some(collection_view::KEY_CONTEXT)),
        KeyBinding::new("left", SelectParent, Some(collection_view::KEY_CONTEXT)),
        KeyBinding::new("right", SelectChild, Some(collection_view::KEY_CONTEXT)),
        KeyBinding::new("enter", OpenSelected, Some(collection_view::KEY_CONTEXT)),
    ]);
}
