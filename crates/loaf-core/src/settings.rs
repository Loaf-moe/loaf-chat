//! The app's own settings, kept on the device apart from any account.

use alloc::sync::Arc;

use eyeball::{SharedObservable, Subscriber};
use tokio::sync::Mutex;

use crate::core::CoreRuntime;
use crate::ports::settings_store::{SettingsReadError, SettingsStore, SettingsWriteError};

/// Whether the app is light or dark.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Mode {
    Light,
    Dark,
    /// As the system is.
    #[default]
    System,
}

/// Whether changes on screen move or show at once.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Motion {
    /// Changes move.
    Full,
    /// Changes show at once, without movement.
    Reduced,
    /// As the system asks.
    #[default]
    System,
}

/// What the person chose for each setting; `System` until they choose.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct AppSettings {
    pub mode: Mode,
    pub motion: Motion,
}

/// The settings as chosen, and what last went wrong keeping them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SettingsState {
    /// The settings in use.
    pub chosen: AppSettings,
    /// The failure that holds: a read at start until a choice is saved, or
    /// a save until the next one works.
    pub failure: Option<SettingsFailure>,
}

/// Why the settings in use aren't the settings kept.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SettingsFailure {
    /// The kept settings couldn't be read at start; every setting follows
    /// the system.
    #[error(transparent)]
    Read(#[from] SettingsReadError),
    /// The last choice is in use but wasn't kept.
    #[error(transparent)]
    Write(#[from] SettingsWriteError),
}

/// The app's settings now and as they change, and choosing them.
pub struct Settings {
    /// What the store's calls run on.
    runtime: Arc<CoreRuntime>,
    /// Where they're kept.
    store: Arc<dyn SettingsStore>,
    /// The settings in use and the failure that holds.
    state: SharedObservable<SettingsState>,
    /// Held for a whole choice, so choices are kept in the order made.
    choosing: Arc<Mutex<()>>,
}

impl Settings {
    /// The settings `store` keeps. When it can't read them every setting
    /// follows the system, and the state says why. Runs on `runtime`.
    pub(crate) async fn read(runtime: Arc<CoreRuntime>, store: Arc<dyn SettingsStore>) -> Self {
        let state = match store.read().await {
            Ok(kept) => SettingsState {
                chosen: kept.unwrap_or_default(),
                failure: None,
            },
            Err(error) => {
                tracing::warn!(%error, "every setting follows the system");
                SettingsState {
                    chosen: AppSettings::default(),
                    failure: Some(error.into()),
                }
            }
        };
        Self {
            runtime,
            store,
            state: SharedObservable::new(state),
            choosing: Arc::new(Mutex::new(())),
        }
    }

    /// The settings and the failure that holds, now and as they change;
    /// its first `next()` yields the current state at once.
    #[must_use]
    pub fn state(&self) -> SettingsStates {
        SettingsStates {
            states: self.state.subscribe_reset(),
        }
    }

    /// Uses `mode` at once, then keeps it. See [`Self::choose`].
    pub async fn set_mode(&self, mode: Mode) {
        self.choose(move |settings| settings.mode = mode).await;
    }

    /// Uses `motion` at once, then keeps it. See [`Self::choose`].
    pub async fn set_motion(&self, motion: Motion) {
        self.choose(move |settings| settings.motion = motion).await;
    }

    /// Publishes the settings as `edit` changes them, then keeps them. A
    /// save that fails leaves the choice in use and is published as the
    /// failure; one that works clears the failure. A choice once started
    /// goes to the end even if the caller stops waiting.
    async fn choose(&self, edit: impl FnOnce(&mut AppSettings) + Send + 'static) {
        let store = Arc::clone(&self.store);
        let state = self.state.clone();
        let choosing = Arc::clone(&self.choosing);
        self.runtime
            .run_to_end(async move {
                let _choosing = choosing.lock().await;
                let mut chosen = state.get().chosen;
                edit(&mut chosen);
                state.update(|state| state.chosen = chosen);
                let failure = store.write(chosen).await.err().map(SettingsFailure::from);
                if let Some(error) = &failure {
                    tracing::warn!(%error, "the choice is in use but not kept");
                }
                // Published only where it changes, so one choice that is
                // kept is one change to follow.
                let mut kept = state.get();
                kept.failure = failure;
                state.set_if_not_eq(kept);
            })
            .await;
    }
}

/// The app's settings as they change.
pub struct SettingsStates {
    /// The states, as [`Settings`] publishes them.
    states: Subscriber<SettingsState>,
}

impl SettingsStates {
    /// The state now.
    #[must_use]
    pub fn get(&self) -> SettingsState {
        self.states.get()
    }

    /// The current state at once on the first call; each later call waits
    /// for a change. `None` once the settings are gone.
    pub async fn next(&mut self) -> Option<SettingsState> {
        self.states.next().await
    }
}
