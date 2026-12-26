//! The app's own settings, kept on the device apart from any account.

use alloc::sync::Arc;
use std::sync::{Mutex, PoisonError};

use eyeball::{SharedObservable, Subscriber};
use tokio::sync::Mutex as AsyncMutex;

use crate::core::CoreRuntime;
use crate::ports::settings_store::{SettingsStore, SettingsStoreError};

/// Whether the app is light or dark.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Appearance {
    Light,
    Dark,
    /// The same as the system's.
    System,
}

/// The app's settings.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AppSettings {
    /// `None` until one is picked; the app shows its platform's default.
    pub appearance: Option<Appearance>,
}

/// A setting couldn't be changed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SettingsError {
    /// The store wouldn't keep it; the setting is as it was.
    #[error(transparent)]
    Store(#[from] SettingsStoreError),
}

/// The app's settings now and as they change, and changing them.
pub struct Settings {
    /// What the store's calls run on.
    runtime: Arc<CoreRuntime>,
    /// Where they're kept.
    store: Arc<dyn SettingsStore>,
    /// The settings as kept.
    current: SharedObservable<AppSettings>,
    /// Why the kept settings couldn't be read at start, until a change is
    /// kept in their place.
    load_error: Arc<Mutex<Option<SettingsStoreError>>>,
    /// Held for a whole change, so changes are kept in the order made.
    one_at_a_time: Arc<AsyncMutex<()>>,
}

impl Settings {
    /// The settings `store` keeps; none when it can't read them, with why.
    /// Runs on `runtime`.
    pub(crate) async fn load(runtime: Arc<CoreRuntime>, store: Arc<dyn SettingsStore>) -> Self {
        let (settings, load_error) = match store.read().await {
            Ok(settings) => (settings.unwrap_or_default(), None),
            Err(error) => {
                tracing::warn!(%error, "starting from default settings");
                (AppSettings::default(), Some(error))
            }
        };
        Self {
            runtime,
            store,
            current: SharedObservable::new(settings),
            load_error: Arc::new(Mutex::new(load_error)),
            one_at_a_time: Arc::new(AsyncMutex::new(())),
        }
    }

    /// The settings now.
    #[must_use]
    pub fn get(&self) -> AppSettings {
        self.current.get()
    }

    /// The settings now and as they change; its first `next()` yields the
    /// current settings at once.
    #[must_use]
    pub fn changes(&self) -> SettingsChanges {
        SettingsChanges {
            settings: self.current.subscribe_reset(),
        }
    }

    /// Why the kept settings couldn't be read at start; `None` once a
    /// change is kept in their place.
    #[must_use]
    pub fn load_error(&self) -> Option<SettingsStoreError> {
        self.load_error.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// Keeps `appearance`, then shows it. A change once started is kept and
    /// shown even if the caller stops waiting, so what is shown is what is
    /// kept.
    ///
    /// # Errors
    ///
    /// [`SettingsError::Store`] when the store won't keep it; the settings
    /// stay as they were.
    pub async fn set_appearance(&self, appearance: Appearance) -> Result<(), SettingsError> {
        let settings = AppSettings {
            appearance: Some(appearance),
        };
        let store = Arc::clone(&self.store);
        let current = self.current.clone();
        let load_error = Arc::clone(&self.load_error);
        let one_at_a_time = Arc::clone(&self.one_at_a_time);
        self.runtime
            .run_to_end(async move {
                let _changing = one_at_a_time.lock().await;
                store.write(&settings).await?;
                *load_error.lock().unwrap_or_else(PoisonError::into_inner) = None;
                current.set(settings);
                Ok(())
            })
            .await
    }
}

/// The app's settings as they change.
pub struct SettingsChanges {
    /// The settings, as `Settings` publishes them.
    settings: Subscriber<AppSettings>,
}

impl SettingsChanges {
    /// The settings now.
    #[must_use]
    pub fn get(&self) -> AppSettings {
        self.settings.get()
    }

    /// The current settings at once on the first call; each later call
    /// waits for a change. `None` once the settings are gone.
    pub async fn next(&mut self) -> Option<AppSettings> {
        self.settings.next().await
    }
}
