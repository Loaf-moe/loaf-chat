//! The only code that calls the core. Core's futures run on its own runtime
//! and any executor can await them, so views await them on GPUI's.

use alloc::sync::Arc;

use gpui::{App, AppContext as _, Entity, Global, Task};
use loaf_core::core::{Core, CoreConfig, StartError};
use loaf_core::ports::secret_store::SecretStoreError;
use loaf_core::rooms::{LiveList, Profile, Rooms, SyncState};
use loaf_core::session::{Account, SessionState};

/// The running core.
pub struct Bridge {
    /// The core; every command goes through it.
    core: Arc<Core>,
}

impl Global for Bridge {}

/// The core couldn't be started.
#[derive(Debug, thiserror::Error)]
pub enum BridgeError {
    /// The Keychain couldn't be opened.
    #[error("couldn't open the keychain: {0}")]
    Keychain(#[from] SecretStoreError),
    /// The core couldn't start.
    #[error(transparent)]
    Core(#[from] StartError),
}

impl Bridge {
    /// Starts the core, resolving once the stored session, if any, is restored.
    ///
    /// # Errors
    ///
    /// [`BridgeError::Core`] when the core can't start.
    pub async fn start(config: CoreConfig) -> Result<Self, BridgeError> {
        Ok(Self {
            core: Core::start(config).await?,
        })
    }

    /// The session's state as an entity, updated as the core publishes it.
    pub fn session_model(&self, cx: &mut App) -> Entity<SessionModel> {
        let mut states = self.core.session().state();
        let state = states.get();
        cx.new(|cx| {
            let listen = cx.spawn(async move |model, cx| {
                while let Some(state) = states.next().await {
                    let updated = model.update(cx, |model: &mut SessionModel, cx| {
                        model.state = state;
                        cx.notify();
                    });
                    if updated.is_err() {
                        break;
                    }
                }
            });
            SessionModel { state, _listen: listen }
        })
    }

    /// The sync state of `rooms` as an entity, updated as the core publishes
    /// it. Stops following once the account is signed out.
    pub fn sync_model(rooms: &Rooms, cx: &mut App) -> Entity<SyncModel> {
        let mut states = rooms.sync();
        let state = states.get();
        cx.new(|cx| {
            let listen = cx.spawn(async move |model, cx| {
                while let Some(state) = states.next().await {
                    let updated = model.update(cx, |model: &mut SyncModel, cx| {
                        model.state = state;
                        cx.notify();
                    });
                    if updated.is_err() {
                        break;
                    }
                }
            });
            SyncModel { state, _listen: listen }
        })
    }

    /// `list` as an entity holding its rows, updated with each batch of
    /// changes. Holds the list, so the core keeps it current, until the
    /// entity is dropped or the list ends.
    pub fn list_model<T>(mut list: LiveList<T>, cx: &mut App) -> Entity<ListModel<T>>
    where
        T: Clone + Send + Sync + 'static,
    {
        let rows = list.rows().to_vec();
        cx.new(|cx| {
            let listen = cx.spawn(async move |model, cx| {
                while list.next().await.is_some() {
                    let rows = list.rows().to_vec();
                    let updated = model.update(cx, |model: &mut ListModel<T>, cx| {
                        model.rows = rows;
                        cx.notify();
                    });
                    if updated.is_err() {
                        break;
                    }
                }
            });
            ListModel { rows, _listen: listen }
        })
    }

    /// The profile of `account` as an entity, updated as the core publishes
    /// it. Stops following once the account is signed out.
    pub fn profile_model(account: &Account, cx: &mut App) -> Entity<ProfileModel> {
        let mut profiles = account.profile();
        let profile = profiles.get();
        cx.new(|cx| {
            let listen = cx.spawn(async move |model, cx| {
                while let Some(profile) = profiles.next().await {
                    let updated = model.update(cx, |model: &mut ProfileModel, cx| {
                        model.profile = profile;
                        cx.notify();
                    });
                    if updated.is_err() {
                        break;
                    }
                }
            });
            ProfileModel {
                profile,
                _listen: listen,
            }
        })
    }

    /// The core; views await its calls on GPUI's background executor.
    #[must_use]
    pub const fn core(&self) -> &Arc<Core> {
        &self.core
    }
}

/// The session's latest state, for views to observe.
pub struct SessionModel {
    /// What the core last published.
    state: SessionState,
    /// Applies the core's states to this entity.
    _listen: Task<()>,
}

impl SessionModel {
    /// What the core last published.
    #[must_use]
    pub const fn state(&self) -> &SessionState {
        &self.state
    }
}

/// An account's latest sync state, for views to observe.
pub struct SyncModel {
    /// What the core last published.
    state: SyncState,
    /// Applies the core's states to this entity.
    _listen: Task<()>,
}

impl SyncModel {
    /// What the core last published.
    #[must_use]
    pub const fn state(&self) -> &SyncState {
        &self.state
    }

    /// Whether the sync is ready: a sync has finished on this device.
    #[must_use]
    pub const fn is_ready(&self) -> bool {
        matches!(self.state, SyncState::Ready { reachable: _ })
    }
}

/// A live list's rows, for views to observe.
pub struct ListModel<T> {
    /// The rows after the latest batch of changes.
    rows: Vec<T>,
    /// Holds the list and applies its changes to this entity.
    _listen: Task<()>,
}

impl<T> ListModel<T> {
    /// The rows after the latest batch of changes.
    #[must_use]
    pub fn rows(&self) -> &[T] {
        &self.rows
    }
}

/// The account's latest profile, for views to observe.
pub struct ProfileModel {
    /// What the core last published.
    profile: Profile,
    /// Applies the core's profiles to this entity.
    _listen: Task<()>,
}

impl ProfileModel {
    /// What the core last published.
    #[must_use]
    pub const fn profile(&self) -> &Profile {
        &self.profile
    }
}
