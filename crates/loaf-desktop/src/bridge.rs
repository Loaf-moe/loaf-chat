//! The only code that calls the core. Core's futures run on its own runtime
//! and any executor can await them, so views await them on GPUI's.

use alloc::sync::Arc;

use gpui::{App, AppContext as _, Context, Entity, Global, Task};
use loaf_core::core::{Core, CoreConfig, StartError};
use loaf_core::ports::secret_store::SecretStoreError;
use loaf_core::rooms::{LiveList, Rooms, SyncState};
use loaf_core::session::{Account, Ended, Profile, SessionState};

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
        Latest::follow(states.get(), async move || states.next().await, cx)
    }

    /// The sync state of `rooms` as an entity, updated as the core publishes
    /// it. Stops following once the account is signed out.
    ///
    /// # Errors
    ///
    /// [`Ended`] when the account has already been signed out.
    pub fn sync_model(rooms: &Rooms, cx: &mut App) -> Result<Entity<SyncModel>, Ended> {
        let mut states = rooms.sync()?;
        Ok(Latest::follow(states.get(), async move || states.next().await, cx))
    }

    /// `list` as an entity holding its rows, updated with each batch of
    /// changes. Holds the list, so the core keeps it current, until the
    /// entity is dropped or the list ends.
    pub fn list_model<T>(mut list: LiveList<T>, cx: &mut App) -> Entity<ListModel<T>>
    where
        T: Clone + Send + Sync + 'static,
    {
        let rows = list.rows().to_vec();
        cx.new(|cx| ListModel {
            rows,
            // A batch of changes is applied to the list, then its rows are
            // read whole.
            _listen: keep_current(
                cx,
                async move || {
                    list.next().await?;
                    Some(list.rows().to_vec())
                },
                |model: &mut ListModel<T>, rows| model.rows = rows,
            ),
        })
    }

    /// The profile of `account` as an entity, updated as the core publishes
    /// it. Stops following once the account is signed out.
    ///
    /// # Errors
    ///
    /// [`Ended`] when the account has already been signed out.
    pub fn profile_model(account: &Account, cx: &mut App) -> Result<Entity<ProfileModel>, Ended> {
        let mut profiles = account.profile()?;
        Ok(Latest::follow(profiles.get(), async move || profiles.next().await, cx))
    }

    /// The core; views await its calls on GPUI's background executor.
    #[must_use]
    pub const fn core(&self) -> &Arc<Core> {
        &self.core
    }
}

/// The value the core published last, for views to observe.
pub struct Latest<T> {
    /// What the core last published.
    value: T,
    /// Applies the core's values to this entity.
    _listen: Task<()>,
}

/// The session's latest state.
pub type SessionModel = Latest<SessionState>;
/// An account's latest sync state.
pub type SyncModel = Latest<SyncState>;
/// The account's latest profile.
pub type ProfileModel = Latest<Profile>;

impl<T: 'static> Latest<T> {
    /// An entity holding `first`, then each value `next` yields, until it
    /// yields `None` or the entity is dropped.
    fn follow(first: T, next: impl AsyncFnMut() -> Option<T> + 'static, cx: &mut App) -> Entity<Self> {
        cx.new(|cx| Self {
            value: first,
            _listen: keep_current(cx, next, |latest: &mut Self, value| latest.value = value),
        })
    }
}

impl Latest<SessionState> {
    /// What the core last published.
    #[must_use]
    pub const fn state(&self) -> &SessionState {
        &self.value
    }
}

impl Latest<SyncState> {
    /// What the core last published.
    #[must_use]
    pub const fn state(&self) -> &SyncState {
        &self.value
    }

    /// Whether the sync is ready: a sync has finished on this device.
    #[must_use]
    pub const fn is_ready(&self) -> bool {
        matches!(self.value, SyncState::Ready { reachable: _ })
    }
}

impl Latest<Profile> {
    /// What the core last published.
    #[must_use]
    pub const fn profile(&self) -> &Profile {
        &self.value
    }
}

/// Spawns the task that keeps `model` current: it awaits each value `next`
/// yields, hands it to `apply` and notifies the model's observers. Ends when
/// `next` yields `None` or the entity is dropped.
fn keep_current<M, V>(
    cx: &mut Context<M>,
    mut next: impl AsyncFnMut() -> Option<V> + 'static,
    apply: impl Fn(&mut M, V) + 'static,
) -> Task<()>
where
    M: 'static,
    V: 'static,
{
    cx.spawn(async move |model, cx| {
        while let Some(value) = next().await {
            let updated = model.update(cx, |model, cx| {
                apply(model, value);
                cx.notify();
            });
            if updated.is_err() {
                break;
            }
        }
    })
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
