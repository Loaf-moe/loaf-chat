//! The one place in `rooms` that touches matrix-sdk and matrix-sdk-ui: the
//! account's sync service and its all-rooms list, whether the server has
//! sliding sync, the values kept with the store, and converting the SDK's
//! states and errors into the core's own.

use core::ops::ControlFlow;

use futures_util::pin_mut;
use matrix_sdk::ruma::api::FeatureFlag;
use matrix_sdk::{Client, HttpError, StoreError};
use matrix_sdk_ui::room_list_service::{self, RoomList, RoomListLoadingState};
use matrix_sdk_ui::sync_service::{self, State, SyncService};
use tokio::select;

use super::service::SyncSetupError;
use crate::session::MatrixClient;

/// The store's custom value that says a sync has finished on this device.
/// Sign-out deletes the store, and the value with it.
const FIRST_SYNC_FINISHED: &[u8] = b"loaf.first_sync_finished";

/// The account's sync: matrix-sdk-ui's sync service in offline mode, and the
/// all-rooms list its room list keeps.
pub(crate) struct AccountSync {
    /// The signed-in client the sync runs on.
    client: Client,
    /// Runs the room list's sync and the encryption sync, and resumes them
    /// by itself once the server answers again after a drop.
    service: SyncService,
    /// The room list's list of every room on the account.
    all_rooms: RoomList,
}

/// What the sync service is doing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum SyncRun {
    /// Not started, or stopped on request.
    Stopped,
    /// Syncing.
    Running,
    /// The server stopped answering; the service is waiting for it to answer
    /// again, and resumes by itself when it does.
    Offline,
    /// The sync stopped without being asked to, and stays stopped until it
    /// is started again.
    Ended {
        /// What stopped it; `None` when it ended without an error.
        cause: Option<String>,
    },
}

impl SyncRun {
    /// Whether the sync is down without having been asked to stop.
    pub(crate) const fn is_down(&self) -> bool {
        matches!(self, Self::Offline | Self::Ended { cause: _ })
    }
}

impl From<State> for SyncRun {
    fn from(state: State) -> Self {
        match state {
            State::Idle => Self::Stopped,
            State::Running => Self::Running,
            State::Offline => Self::Offline,
            State::Terminated => Self::Ended { cause: None },
            State::Error(error) => Self::Ended {
                cause: Some(error.to_string()),
            },
        }
    }
}

/// Something about the sync that changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum SyncChange {
    /// The sync service is doing something else now.
    Run(SyncRun),
    /// The room list answered a sync request: the sync works.
    Synced,
    /// The server's count of rooms, or the rooms the client holds, changed.
    Counted,
}

impl AccountSync {
    /// The sync for `client`, not yet started.
    ///
    /// # Errors
    ///
    /// The store wouldn't give the sync what it keeps there.
    pub(crate) async fn new(client: &MatrixClient) -> Result<Self, SyncSetupError> {
        let client = client.sdk().clone();
        let service = SyncService::builder(client.clone()).with_offline_mode().build().await?;
        let all_rooms = service.room_list_service().all_rooms().await?;
        Ok(Self {
            client,
            service,
            all_rooms,
        })
    }

    /// Starts syncing; does nothing while it runs or waits to resume.
    pub(crate) async fn start(&self) {
        self.service.start().await;
    }

    /// Stops syncing and waits until both syncs have stopped.
    pub(crate) async fn stop(&self) {
        self.service.stop().await;
    }

    /// What the sync service is doing now.
    pub(crate) fn run(&self) -> SyncRun {
        self.service.state().get().into()
    }

    /// The rooms the client holds: every room the all-rooms list has brought
    /// in, on this start or an earlier one.
    pub(crate) fn arrived(&self) -> u32 {
        u32::try_from(self.client.rooms().len()).unwrap_or(u32::MAX)
    }

    /// The server's count of the account's rooms; `None` until its first
    /// answer. A server that answers without a count counts as `arrived`,
    /// so nothing waits for a number that never comes.
    pub(crate) fn expected(&self, arrived: u32) -> Option<u32> {
        match self.all_rooms.loading_state().get() {
            RoomListLoadingState::NotLoaded => None,
            RoomListLoadingState::Loaded {
                maximum_number_of_rooms,
            } => Some(maximum_number_of_rooms.unwrap_or(arrived)),
        }
    }

    /// Calls `on_change` with each change to the sync, until it breaks or
    /// the sync is gone. Holds the client, not the service, so it can run in
    /// a task of its own.
    pub(crate) fn watch<F, Fut>(&self, mut on_change: F) -> impl Future<Output = ()> + Send + 'static
    where
        F: FnMut(SyncChange) -> Fut + Send + 'static,
        Fut: Future<Output = ControlFlow<()>> + Send,
    {
        let client = self.client.clone();
        let mut runs = self.service.state();
        let mut room_list_states = self.service.room_list_service().state();
        let mut loading = self.all_rooms.loading_state();
        async move {
            let (_rooms, room_changes) = client.rooms_stream();
            pin_mut!(room_changes);
            loop {
                let change = select! {
                    Some(state) = runs.next() => SyncChange::Run(state.into()),
                    Some(state) = room_list_states.next() => {
                        if state != room_list_service::State::Running {
                            continue;
                        }
                        SyncChange::Synced
                    }
                    Some(_) = loading.next() => SyncChange::Counted,
                    Some(_) = futures_util::StreamExt::next(&mut room_changes) => SyncChange::Counted,
                    else => return,
                };
                if on_change(change).await.is_break() {
                    return;
                }
            }
        }
    }

    /// Whether the server has Simplified Sliding Sync, as it last said;
    /// `None` when it hasn't said yet on this device.
    pub(crate) async fn cached_sliding_sync(&self) -> Option<bool> {
        match self.client.supported_versions_cached().await {
            Ok(Some(versions)) => Some(versions.features.contains(&FeatureFlag::Msc4186)),
            Ok(None) => None,
            Err(error) => {
                tracing::warn!(%error, "couldn't read the server's versions from the store");
                None
            }
        }
    }

    /// What asks the server whether it has sliding sync, for a task that
    /// outlives a call.
    pub(crate) fn sliding_sync_check(&self) -> SlidingSyncCheck {
        SlidingSyncCheck(self.client.clone())
    }

    /// Whether a sync has finished on this device before.
    ///
    /// # Errors
    ///
    /// The store couldn't be read.
    pub(crate) async fn is_first_sync_finished(&self) -> Result<bool, SyncSetupError> {
        let value = self.client.state_store().get_custom_value(FIRST_SYNC_FINISHED).await?;
        Ok(value.is_some())
    }

    /// Keeps with the store that a sync has finished on this device.
    ///
    /// # Errors
    ///
    /// The store wouldn't take it.
    pub(crate) async fn mark_first_sync_finished(&self) -> Result<(), StoreError> {
        self.client
            .state_store()
            .set_custom_value(FIRST_SYNC_FINISHED, vec![1])
            .await
            .map(|_previous| ())
    }
}

/// Asks the server whether it has sliding sync.
pub(crate) struct SlidingSyncCheck(Client);

impl SlidingSyncCheck {
    /// Whether the server's `/versions` lists Simplified Sliding Sync
    /// (MSC4186), from the cache when it holds an answer.
    ///
    /// # Errors
    ///
    /// The server didn't answer.
    pub(crate) async fn has_sliding_sync(&self) -> Result<bool, HttpError> {
        let versions = self.0.supported_versions().await?;
        Ok(versions.features.contains(&FeatureFlag::Msc4186))
    }
}

impl From<sync_service::Error> for SyncSetupError {
    fn from(error: sync_service::Error) -> Self {
        Self::new(&error)
    }
}

impl From<room_list_service::Error> for SyncSetupError {
    fn from(error: room_list_service::Error) -> Self {
        Self::new(&error)
    }
}

impl From<StoreError> for SyncSetupError {
    fn from(error: StoreError) -> Self {
        Self::new(&error)
    }
}
