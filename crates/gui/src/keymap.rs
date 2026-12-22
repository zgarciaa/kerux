//! The key bindings: the fixed table of Phase 2
//! ([docs/phase-2/README.md](../../../docs/phase-2/README.md#keybindings)).
//! A row lands with the milestone that has its action.

use gpui_kit::{App, KeyBinding};

use crate::{
    Cancel, CancelRename, CloseTab, ConfirmRename, DeleteSelected, FocusUrl, NewRequest,
    OpenSelected, RenameSelected, SaveRequest, SelectChild, SelectNext, SelectParent,
    SelectPrevious, Send, SwitchEnvironment, collection_view, request_view, shell,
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
pub(crate) const NEW_REQUEST: &str = secondary!("n");
pub(crate) const SAVE: &str = secondary!("s");
pub(crate) const FOCUS_URL: &str = secondary!("l");
pub(crate) const SWITCH_ENVIRONMENT: &str = secondary!("e");
/// Delete in the tree: the Delete key, and Cmd+Backspace on macOS, whose
/// laptops have no Delete key.
pub(crate) const DELETE: &str = if cfg!(target_os = "macos") {
    "cmd-backspace"
} else {
    "delete"
};

pub(crate) fn bind(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new(SEND, Send, Some(request_view::KEY_CONTEXT)),
        KeyBinding::new("escape", Cancel, Some(request_view::KEY_CONTEXT)),
        // From the tree too: they are the active tab's.
        KeyBinding::new(SEND, Send, Some(shell::KEY_CONTEXT)),
        KeyBinding::new("escape", Cancel, Some(shell::KEY_CONTEXT)),
        KeyBinding::new(CLOSE_TAB, CloseTab, Some(shell::KEY_CONTEXT)),
        // Moving in the tree, as in any list.
        KeyBinding::new("up", SelectPrevious, Some(collection_view::KEY_CONTEXT)),
        KeyBinding::new("down", SelectNext, Some(collection_view::KEY_CONTEXT)),
        KeyBinding::new("left", SelectParent, Some(collection_view::KEY_CONTEXT)),
        KeyBinding::new("right", SelectChild, Some(collection_view::KEY_CONTEXT)),
        KeyBinding::new("enter", OpenSelected, Some(collection_view::KEY_CONTEXT)),
        KeyBinding::new(NEW_REQUEST, NewRequest, Some(shell::KEY_CONTEXT)),
        KeyBinding::new(SAVE, SaveRequest, Some(shell::KEY_CONTEXT)),
        KeyBinding::new(FOCUS_URL, FocusUrl, Some(shell::KEY_CONTEXT)),
        KeyBinding::new(
            SWITCH_ENVIRONMENT,
            SwitchEnvironment,
            Some(shell::KEY_CONTEXT),
        ),
        KeyBinding::new("f2", RenameSelected, Some(collection_view::KEY_CONTEXT)),
        KeyBinding::new(DELETE, DeleteSelected, Some(collection_view::KEY_CONTEXT)),
        // The name being edited in a row: the input's own Enter and Esc
        // pass the keys on to these.
        KeyBinding::new(
            "enter",
            ConfirmRename,
            Some(collection_view::RENAME_CONTEXT),
        ),
        KeyBinding::new(
            "escape",
            CancelRename,
            Some(collection_view::RENAME_CONTEXT),
        ),
    ]);
}
