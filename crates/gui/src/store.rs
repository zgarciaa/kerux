//! The app's settings and window state while it runs, and their files.
//!
//! Views change them through [`Store::update`]; a change is written on the
//! background executor once nothing else changed for [`SAVE_DELAY`], and
//! what is left when the app quits. The entity is kept by a global, so it
//! outlives the window.

use std::time::Duration;

use gpui_kit::{App, AppContext as _, Context, Entity, EventEmitter, Global, Task};
use kerux_core::app::{Settings, State};
use kerux_storage::{AppFileError, AppFiles};

/// Long enough for a drag or a word typed to be one write.
const SAVE_DELAY: Duration = Duration::from_millis(400);

/// The settings could not be saved.
pub(crate) struct SaveFailed(pub(crate) String);

/// What [`Store::load`] read, before the app starts.
pub(crate) struct Loaded {
    files: Option<AppFiles>,
    settings: Settings,
    state: State,
    /// Why the settings could not be read.
    pub(crate) error: Option<String>,
}

pub(crate) struct Store {
    /// `None`: nothing is kept.
    files: Option<AppFiles>,
    settings: Settings,
    state: State,
    saved_settings: Settings,
    saved_state: State,
    /// The write that is waiting.
    save: Option<Task<()>>,
}

struct StoreGlobal(#[allow(dead_code, reason = "keeps the entity alive")] Entity<Store>);

impl Global for StoreGlobal {}

impl EventEmitter<SaveFailed> for Store {}

impl Loaded {
    /// The collection to reopen.
    pub(crate) fn last_collection(&self) -> Option<&str> {
        self.state.last_collection.as_deref()
    }
}

impl Store {
    /// Reads the files. It waits for the disk, so it runs before there is a
    /// window: the first frame needs the theme. Settings that cannot be read
    /// are the defaults and an error to show; a state that cannot be read
    /// starts over.
    pub(crate) fn load(files: Option<AppFiles>) -> Loaded {
        let Some(files) = files else {
            return Loaded {
                files: None,
                settings: Settings::default(),
                state: State::default(),
                error: None,
            };
        };
        let (settings, error) = match files.load_settings() {
            Ok(settings) => (settings, None),
            Err(err) => (Settings::default(), Some(err.to_string())),
        };
        Loaded {
            settings,
            state: files.load_state().unwrap_or_default(),
            error,
            files: Some(files),
        }
    }

    pub(crate) fn new(loaded: Loaded, cx: &mut App) -> Entity<Self> {
        let store = cx.new(|cx: &mut Context<Self>| {
            cx.on_app_quit(|this, cx| {
                // Within GPUI's shutdown timeout, like any quit handler.
                let write = this.pending_write();
                cx.background_spawn(async move {
                    if let Some(write) = write {
                        let _ = write();
                    }
                })
            })
            .detach();
            Store {
                files: loaded.files,
                saved_settings: loaded.settings.clone(),
                saved_state: loaded.state.clone(),
                settings: loaded.settings,
                state: loaded.state,
                save: None,
            }
        });
        cx.set_global(StoreGlobal(store.clone()));
        store
    }

    pub(crate) fn settings(&self) -> &Settings {
        &self.settings
    }

    pub(crate) fn state(&self) -> &State {
        &self.state
    }

    /// Changes the settings or the state, and saves them if they differ.
    pub(crate) fn update(
        &mut self,
        change: impl FnOnce(&mut Settings, &mut State),
        cx: &mut Context<Self>,
    ) {
        let before = (self.settings.clone(), self.state.clone());
        change(&mut self.settings, &mut self.state);
        if before == (self.settings.clone(), self.state.clone()) {
            return;
        }
        cx.notify();
        // Replacing the task drops a write that had not started.
        self.save = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SAVE_DELAY).await;
            let Ok(Some(write)) = this.update(cx, |this, _| this.pending_write()) else {
                return;
            };
            if let Err(err) = cx.background_spawn(async move { write() }).await {
                let _ = this.update(cx, |_, cx| cx.emit(SaveFailed(err.to_string())));
            }
        }));
    }

    /// Writes what is not saved yet. The caller runs it off the UI thread.
    fn pending_write(
        &mut self,
    ) -> Option<impl FnOnce() -> Result<(), AppFileError> + Send + use<>> {
        let files = self.files.clone()?;
        let settings = (self.settings != self.saved_settings).then(|| self.settings.clone());
        let state = (self.state != self.saved_state).then(|| self.state.clone());
        if settings.is_none() && state.is_none() {
            return None;
        }
        self.saved_settings = self.settings.clone();
        self.saved_state = self.state.clone();
        Some(move || {
            let state = state.map_or(Ok(()), |state| files.save_state(&state));
            let settings = settings.map_or(Ok(()), |settings| files.save_settings(&settings));
            settings.and(state)
        })
    }
}
