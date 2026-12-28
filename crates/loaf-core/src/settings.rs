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

/// Whether the app's transitions move or jump.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Motion {
    /// Transitions move.
    Full,
    /// Transitions jump.
    Reduced,
    /// The same as the system's.
    System,
}

/// Whether a message that is only a link shows what its page offers. The
/// app fetches the page itself, so the site sees the reader's address.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkPreviews {
    On,
    Off,
}

/// Whether the app shows the tools for looking inside it, such as a
/// message's source.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DevMode {
    On,
    Off,
}

/// The app's settings. Each is `None` until picked; the app shows its
/// platform's default.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AppSettings {
    /// Light or dark.
    pub appearance: Option<Appearance>,
    /// Whether transitions move.
    pub motion: Option<Motion>,
    /// Whether link-only messages show what their page offers.
    pub link_previews: Option<LinkPreviews>,
    /// Whether the tools for looking inside the app show.
    pub dev_mode: Option<DevMode>,
}

impl AppSettings {
    /// Whether link-only messages show what their page offers: on until
    /// picked.
    #[must_use]
    pub fn link_previews(&self) -> LinkPreviews {
        self.link_previews.unwrap_or(LinkPreviews::On)
    }

    /// Whether the tools for looking inside the app show: off until picked.
    #[must_use]
    pub fn dev_mode(&self) -> DevMode {
        self.dev_mode.unwrap_or(DevMode::Off)
    }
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

    /// Keeps `appearance`, then shows it. See [`Self::change`].
    ///
    /// # Errors
    ///
    /// [`SettingsError::Store`] when the store won't keep it; the settings
    /// stay as they were.
    pub async fn set_appearance(&self, appearance: Appearance) -> Result<(), SettingsError> {
        self.change(move |settings| settings.appearance = Some(appearance))
            .await
    }

    /// Keeps `motion`, then shows it. See [`Self::change`].
    ///
    /// # Errors
    ///
    /// [`SettingsError::Store`] when the store won't keep it; the settings
    /// stay as they were.
    pub async fn set_motion(&self, motion: Motion) -> Result<(), SettingsError> {
        self.change(move |settings| settings.motion = Some(motion)).await
    }

    /// Keeps `link_previews`, then shows it. See [`Self::change`].
    ///
    /// # Errors
    ///
    /// [`SettingsError::Store`] when the store won't keep it; the settings
    /// stay as they were.
    pub async fn set_link_previews(&self, link_previews: LinkPreviews) -> Result<(), SettingsError> {
        self.change(move |settings| settings.link_previews = Some(link_previews))
            .await
    }

    /// Keeps `dev_mode`, then shows it. See [`Self::change`].
    ///
    /// # Errors
    ///
    /// [`SettingsError::Store`] when the store won't keep it; the settings
    /// stay as they were.
    pub async fn set_dev_mode(&self, dev_mode: DevMode) -> Result<(), SettingsError> {
        self.change(move |settings| settings.dev_mode = Some(dev_mode)).await
    }

    /// Keeps the settings as `edit` changes them, then shows them. A change
    /// once started is kept and shown even if the caller stops waiting, so
    /// what is shown is what is kept.
    async fn change(&self, edit: impl FnOnce(&mut AppSettings) + Send + 'static) -> Result<(), SettingsError> {
        let store = Arc::clone(&self.store);
        let current = self.current.clone();
        let load_error = Arc::clone(&self.load_error);
        let one_at_a_time = Arc::clone(&self.one_at_a_time);
        self.runtime
            .run_to_end(async move {
                let _changing = one_at_a_time.lock().await;
                let mut settings = current.get();
                edit(&mut settings);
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
