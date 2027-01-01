//! The one place in `rooms` that touches matrix-sdk and matrix-sdk-ui: the
//! account's sync service and its all-rooms list, its spaces and their
//! hierarchies, Home's rooms, whether the server has sliding sync, the
//! rows kept with the store, and converting the SDK's states, rows and
//! errors into the core's own. A room's id alone is converted in `room_id`.

mod calls;

use alloc::borrow::Cow;
use alloc::collections::{BTreeMap, BTreeSet, VecDeque};
use alloc::sync::Arc;
use core::ops::ControlFlow;
use core::pin::Pin;
use core::slice;
use core::time::Duration;
use std::collections::{HashMap, HashSet};

use eyeball_im::{Vector, VectorDiff, VectorSubscriberBatchedStream};
use futures_util::stream::SelectAll;
use futures_util::{Stream, StreamExt as _, pin_mut, stream};
use matrix_sdk::deserialized_responses::{RawSyncOrStrippedState, SyncOrStrippedState};
use matrix_sdk::ruma::api::FeatureFlag;
use matrix_sdk::ruma::events::SyncStateEvent;
use matrix_sdk::ruma::events::space::child::SpaceChildEventContent;
use matrix_sdk::ruma::room::RoomType;
use matrix_sdk::ruma::serde::Raw;
use matrix_sdk::ruma::{OwnedEventId, OwnedRoomId, RoomId as SdkRoomId};
use matrix_sdk::sync::{JoinedRoomUpdate, RoomUpdates, State as StateUpdates};
use matrix_sdk::{Client, HttpError, RoomHeroWithProfile, RoomState, StoreError};
use matrix_sdk_ui::room_list_service::{
    self, RoomList, RoomListDynamicEntriesController, RoomListItem, RoomListLoadingState, RoomListService,
};
use matrix_sdk_ui::spaces::room_list::SpaceRoomListPaginationState;
use matrix_sdk_ui::spaces::{SpaceFilter, SpaceRoom, SpaceRoomList, SpaceService};
use matrix_sdk_ui::sync_service::{self, State, SyncService};
use serde::Deserialize;
use tokio::select;
use tokio::sync::Mutex;
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::watch;
use tokio::time::{sleep, timeout};

use self::calls::ListedCalls;
use super::error::{HierarchyError, HierarchyFailure, SyncFailure, SyncSetupError};
use super::rows::{Child, DirectRoom, Person, SpaceTree, given_name, room_name};
use super::{Channel, ChannelKind, RoomId, Space, SpaceRow};
use crate::ports::web_pages::WebPages;
use crate::retry::next_retry;
use crate::session::{MatrixClient, Refusal, Unreachable, UserId};
use crate::timeline::JoinedRoom;

/// The store's custom value that says a sync has finished on this device.
/// Sign-out deletes the store, and the value with it.
const FIRST_SYNC_FINISHED: &[u8] = b"loaf.first_sync_finished";

/// The start of the store's custom value that keeps a space's last rows,
/// followed by the space's id: `loaf.space_rows.!abc:example.org`.
const SPACE_ROWS_PREFIX: &str = "loaf.space_rows.";

/// How long a stop waits before it tells the room list's sync to stop
/// again.
const STOP_RESEND: Duration = Duration::from_millis(100);

/// The longest a stop waits for the sync to stop before the store closes
/// anyway.
const STOP_TIMEOUT: Duration = Duration::from_secs(5);

/// How many of Home's rooms the room list hands out: all of them.
const EVERY_ROOM: usize = usize::MAX;

/// The account's sync: matrix-sdk-ui's sync service in offline mode, and the
/// all-rooms list its room list keeps.
pub(crate) struct AccountSync {
    /// The signed-in client the sync runs on.
    client: MatrixClient,
    /// Runs the room list's sync and the encryption sync, and resumes them
    /// by itself once the server answers again after a drop.
    service: SyncService,
    /// The room list's list of every room on the account.
    all_rooms: RoomList,
    /// The account's joined spaces and the rooms inside them.
    spaces: Arc<SpaceService>,
    /// The rooms opened last, which sync brings every event of.
    recent_rooms: Arc<RecentRooms>,
    /// Fetches the GIFs of `moe.loaf.gif` messages.
    web: Arc<dyn WebPages>,
}

/// How many rooms sync brings every event of: the ones opened last.
const SUBSCRIBED_ROOMS: usize = 5;

/// The rooms an account opened last, newest first, which sync brings
/// every event of.
#[derive(Default)]
pub(crate) struct RecentRooms(Mutex<VecDeque<OwnedRoomId>>);

impl RecentRooms {
    /// Puts `room` first and asks `room_list` to sync every event of the
    /// [`SUBSCRIBED_ROOMS`] opened last. Rooms opened at once are asked
    /// for one after the other, so what sync is asked for last holds
    /// every one of them.
    pub(crate) async fn open(&self, room: &SdkRoomId, room_list: &RoomListService) {
        let mut rooms = self.0.lock().await;
        rooms.retain(|opened| opened != room);
        rooms.push_front(room.to_owned());
        rooms.truncate(SUBSCRIBED_ROOMS);
        let subscribed: Vec<&SdkRoomId> = rooms.iter().map(AsRef::as_ref).collect();
        room_list.set_room_subscriptions(&subscribed).await;
    }
}

/// What the sync service is doing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum SyncStatus {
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
        cause: Option<SyncFailure>,
    },
}

impl SyncStatus {
    /// Whether the sync is down without having been asked to stop.
    pub(crate) const fn is_down(&self) -> bool {
        matches!(self, Self::Offline | Self::Ended { cause: _ })
    }

    /// Whether the sync has halted: it runs again only once started. A
    /// stop that outlasts [`STOP_TIMEOUT`] leaves the SDK's supervisor
    /// running after it, reading `Running`, so a start then does nothing;
    /// its `Stopped` comes only later, and the service starts it again if
    /// it is still wanted.
    pub(crate) const fn is_halted(&self) -> bool {
        matches!(self, Self::Stopped | Self::Ended { cause: _ })
    }
}

impl From<State> for SyncStatus {
    fn from(state: State) -> Self {
        match state {
            State::Idle => Self::Stopped,
            State::Running => Self::Running,
            State::Offline => Self::Offline,
            State::Terminated => Self::Ended { cause: None },
            State::Error(error) => Self::Ended {
                cause: Some(SyncFailure::from(&*error)),
            },
        }
    }
}

/// Something about the sync that changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum SyncChange {
    /// The sync service is doing something else now.
    Status(SyncStatus),
    /// The room list answered a sync request: the sync works.
    Synced,
    /// The server's count of rooms, or the rooms the client holds, changed.
    Counted,
    /// Sync brought an `m.room.member` event for the account itself that
    /// it hadn't brought before: the account's profile may have changed.
    OwnMember,
}

impl AccountSync {
    /// The sync for `client`, not yet started, whose rooms' GIF links
    /// `web` fetches.
    ///
    /// # Errors
    ///
    /// See [`SyncSetupError`].
    pub(crate) async fn new(client: &MatrixClient, web: Arc<dyn WebPages>) -> Result<Self, SyncSetupError> {
        let sdk = client.sdk().clone();
        let service = SyncService::builder(sdk.clone()).with_offline_mode().build().await?;
        // Sends the messages an earlier run left unsent.
        sdk.send_queue().respawn_tasks_for_rooms_with_unsent_requests().await;
        let all_rooms = service.room_list_service().all_rooms().await?;
        let spaces = Arc::new(SpaceService::new(sdk).await);
        Ok(Self {
            client: client.clone(),
            service,
            all_rooms,
            spaces,
            recent_rooms: Arc::default(),
            web,
        })
    }

    /// Starts syncing; does nothing while it runs or waits to resume.
    pub(crate) async fn start(&self) {
        self.service.start().await;
    }

    /// Stops syncing and waits until both syncs have stopped, for at most
    /// [`STOP_TIMEOUT`]; past it, logs and returns so the store can close
    /// and a sign-out go on. A stop that comes just after a start can reach
    /// a sync before its loop listens, and be lost (matrix-sdk-ui's
    /// `SyncService::spawn_supervisor_task` sends it once); the stop is sent
    /// to the room list again every
    /// [`STOP_RESEND`] until the service has stopped. The encryption sync's
    /// stop can't be sent again, which the bound covers.
    pub(crate) async fn stop(&self) {
        if timeout(STOP_TIMEOUT, self.stop_until_stopped()).await.is_err() {
            tracing::warn!(?STOP_TIMEOUT, "the sync didn't stop in time; going on without it");
        }
    }

    /// Stops syncing, sending the room list's stop again until the service
    /// has stopped.
    async fn stop_until_stopped(&self) {
        let stopping = self.service.stop();
        pin_mut!(stopping);
        let room_list = self.service.room_list_service();
        loop {
            select! {
                () = &mut stopping => return,
                () = sleep(STOP_RESEND) => {
                    if let Err(error) = room_list.stop_sync() {
                        tracing::debug!(%error, "the room list's sync wasn't running to stop");
                    }
                }
            }
        }
    }

    /// What the sync service is doing now.
    pub(crate) fn status(&self) -> SyncStatus {
        self.service.state().get().into()
    }

    /// How many rooms the client holds: every room the all-rooms list has
    /// brought in, on this start or an earlier one.
    pub(crate) fn room_count(&self) -> u32 {
        u32::try_from(self.client.sdk().rooms().len()).unwrap_or(u32::MAX)
    }

    /// The server's count of the account's rooms; `None` until its first
    /// answer. A server that answers without a count counts as
    /// [`Self::room_count`], so nothing waits for a number that never
    /// comes.
    pub(crate) fn server_room_count(&self) -> Option<u32> {
        match self.all_rooms.loading_state().get() {
            RoomListLoadingState::NotLoaded => None,
            RoomListLoadingState::Loaded {
                maximum_number_of_rooms,
            } => Some(maximum_number_of_rooms.unwrap_or_else(|| self.room_count())),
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
        let client = self.client.sdk().clone();
        let mut statuses = self.service.state();
        let mut room_list_states = self.service.room_list_service().state();
        let mut loading = self.all_rooms.loading_state();
        let mut room_updates = client.subscribe_to_all_room_updates();
        async move {
            let (_rooms, room_changes) = client.rooms_stream();
            pin_mut!(room_changes);
            let mut own_members = OwnMemberEvents::default();
            loop {
                let change = select! {
                    Some(state) = statuses.next() => Some(SyncChange::Status(state.into())),
                    Some(state) = room_list_states.next() => {
                        (state == room_list_service::State::Running).then_some(SyncChange::Synced)
                    }
                    Some(_) = loading.next() => Some(SyncChange::Counted),
                    Some(_) = room_changes.next() => Some(SyncChange::Counted),
                    update = room_updates.recv() => match own_members.record_update(&client, update) {
                        ControlFlow::Continue(may_be_new) => may_be_new.then_some(SyncChange::OwnMember),
                        ControlFlow::Break(()) => return,
                    },
                    else => return,
                };
                let Some(change) = change else { continue };
                if on_change(change).await.is_break() {
                    return;
                }
            }
        }
    }

    /// Whether the server has Simplified Sliding Sync, as it last said;
    /// `None` when it hasn't said yet on this device.
    pub(crate) async fn cached_sliding_sync(&self) -> Option<bool> {
        match self.client.sdk().supported_versions_cached().await {
            Ok(Some(versions)) => Some(versions.features.contains(&FeatureFlag::Msc4186)),
            Ok(None) => None,
            Err(error) => {
                tracing::warn!(%error, "couldn't read the server's versions from the store");
                None
            }
        }
    }

    /// What asks the server whether it has sliding sync, taking the answer
    /// the store holds when it holds one, for a task that outlives a call.
    pub(crate) fn sliding_sync_check(&self) -> SlidingSyncCheck {
        SlidingSyncCheck::Cached(self.client.sdk().clone())
    }

    /// What asks the server afresh whether it has sliding sync, for a
    /// server that said it has none, in a task that outlives a call.
    pub(crate) fn sliding_sync_recheck(&self) -> SlidingSyncCheck {
        SlidingSyncCheck::Fresh(self.client.sdk().clone())
    }

    /// Whether a sync has finished on this device before.
    ///
    /// # Errors
    ///
    /// The store couldn't be read.
    pub(crate) async fn is_first_sync_finished(&self) -> Result<bool, StoreError> {
        Ok(self.client.kept_value(FIRST_SYNC_FINISHED).await?.is_some())
    }

    /// Keeps with the store that a sync has finished on this device.
    ///
    /// # Errors
    ///
    /// The store wouldn't take it.
    pub(crate) async fn mark_first_sync_finished(&self) -> Result<(), StoreError> {
        self.client.keep_value(FIRST_SYNC_FINISHED, Some(vec![1])).await
    }
}

impl AccountSync {
    /// The account's spaces, for tasks that outlive a call.
    pub(crate) fn spaces(&self) -> Spaces {
        Spaces {
            service: Arc::clone(&self.spaces),
            client: self.client.sdk().clone(),
        }
    }

    /// The rows the core keeps with the store, for tasks that outlive a
    /// call.
    pub(crate) fn stored_rows(&self) -> StoredRows {
        StoredRows(self.client.clone())
    }

    /// Whether `space` is a space the account has joined.
    pub(crate) fn is_joined_space(&self, space: &RoomId) -> bool {
        self.client
            .sdk()
            .get_room(space.sdk())
            .is_some_and(|room| room.is_space() && room.state() == RoomState::Joined)
    }

    /// `room`, when it is a room the account has joined.
    pub(crate) fn joined_room(&self, room: &RoomId) -> Option<JoinedRoom> {
        let room = self
            .client
            .sdk()
            .get_room(room.sdk())
            .filter(|room| room.state() == RoomState::Joined)?;
        Some(JoinedRoom::new(
            room,
            self.service.room_list_service(),
            Arc::clone(&self.recent_rooms),
            Arc::clone(&self.web),
        ))
    }

    /// Every space the account has joined, top-level or not.
    pub(crate) fn joined_space_ids(&self) -> Vec<RoomId> {
        self.client
            .sdk()
            .joined_space_rooms()
            .iter()
            .map(|room| RoomId::from(room.room_id()))
            .collect()
    }

    /// Calls `publish` with Home's rooms now and after each change: the
    /// joined rooms that are no space and inside none of the account's
    /// joined spaces, in the SDK's order, most recent first. The direct
    /// messages and rooms without a name come as [`DirectRoom`]s, the rest
    /// as named [`Channel`]s. Rooms whose state hasn't arrived yet are left
    /// out until it has. Each named voice room holds the people in its
    /// call; a person the store has no name for gets one from the room's
    /// members, loaded only while `held` counts someone holding Home's
    /// rooms. Runs until the service stops it.
    pub(crate) fn follow_home<F>(
        &self,
        mut held: watch::Receiver<usize>,
        mut publish: F,
    ) -> impl Future<Output = ()> + Send + 'static
    where
        F: FnMut(Vec<DirectRoom>, Vec<Channel>) + Send + 'static,
    {
        let room_list = self.service.room_list_service();
        let spaces = Arc::clone(&self.spaces);
        let mut calls = ListedCalls::new(self.client.sdk().clone());
        async move {
            let all_rooms = match room_list.all_rooms().await {
                Ok(all_rooms) => all_rooms,
                Err(error) => {
                    tracing::warn!(%error, "couldn't follow Home's rooms");
                    return;
                }
            };
            let (entries, controller) = all_rooms.entries_with_dynamic_adapters(EVERY_ROOM);
            pin_mut!(entries);
            let (filters, mut graph_changes) = spaces.subscribe_to_space_filters().await;
            let mut filter = HomeFilter::new(controller, descendants(&filters));
            let mut rooms: Vector<HomeRoom> = Vector::new();
            loop {
                // Only a held list has names on screen to load.
                if *held.borrow() > 0 {
                    calls.load_missing_names();
                }
                select! {
                    Some(batch) = entries.next() => {
                        let adds = has_new_rooms(&rooms, &batch);
                        apply_batch(&mut rooms, batch).await;
                        // A room joined in the same sync as a space that
                        // lists it passes the filter before the space
                        // service has caught up; the filter is set from the
                        // client's rooms now, and its own batch follows
                        // this one, so the room never shows.
                        if adds && filter.update(descendants(&spaces.space_filters().await)) {
                            continue;
                        }
                    }
                    Some(_) = graph_changes.next() => {
                        // The service clears its filters and fills them
                        // again under its lock; reading under that lock
                        // sees both halves at once.
                        let (filters, _) = spaces.subscribe_to_space_filters().await;
                        filter.update(descendants(&filters));
                        continue;
                    }
                    Some(()) = calls.changed() => {}
                    Ok(()) = held.changed() => continue,
                    else => return,
                }
                let (direct, mut named) = split_home_rooms(&rooms);
                calls.show(&mut named).await;
                publish(direct, named);
            }
        }
    }
}

/// The filter that keeps Home's list to the rooms on Home, and the rooms in
/// spaces it leaves out.
struct HomeFilter {
    /// Sets the room list's filter.
    controller: RoomListDynamicEntriesController,
    /// The rooms any joined space lists, as the filter leaves them out,
    /// shared with the filter.
    in_spaces: Arc<HashSet<OwnedRoomId>>,
}

impl HomeFilter {
    /// Sets `controller`'s filter to leave out `in_spaces`.
    fn new(controller: RoomListDynamicEntriesController, in_spaces: HashSet<OwnedRoomId>) -> Self {
        let in_spaces = Arc::new(in_spaces);
        controller.set_filter(Box::new(is_on_home(Arc::clone(&in_spaces))));
        Self { controller, in_spaces }
    }

    /// Sets the filter to leave out `in_spaces` when they differ from the
    /// rooms it leaves out now; returns whether it did.
    fn update(&mut self, in_spaces: HashSet<OwnedRoomId>) -> bool {
        if in_spaces == *self.in_spaces {
            return false;
        }
        self.in_spaces = Arc::new(in_spaces);
        self.controller
            .set_filter(Box::new(is_on_home(Arc::clone(&self.in_spaces))));
        true
    }
}

/// Applies each diff of `batch` to `rooms`, in order, reading from the
/// room list only the rooms the batch brings.
async fn apply_batch(rooms: &mut Vector<HomeRoom>, batch: Vec<VectorDiff<RoomListItem>>) {
    for diff in batch {
        home_diff(diff).await.apply(rooms);
    }
}

/// `diff` with each room it brings read as one of Home's rooms.
async fn home_diff(diff: VectorDiff<RoomListItem>) -> VectorDiff<HomeRoom> {
    match diff {
        VectorDiff::Append { values } => VectorDiff::Append {
            values: home_rooms(values).await,
        },
        VectorDiff::Reset { values } => VectorDiff::Reset {
            values: home_rooms(values).await,
        },
        VectorDiff::PushFront { value } => VectorDiff::PushFront {
            value: home_room(&value).await,
        },
        VectorDiff::PushBack { value } => VectorDiff::PushBack {
            value: home_room(&value).await,
        },
        VectorDiff::Insert { index, value } => VectorDiff::Insert {
            index,
            value: home_room(&value).await,
        },
        VectorDiff::Set { index, value } => VectorDiff::Set {
            index,
            value: home_room(&value).await,
        },
        VectorDiff::Clear => VectorDiff::Clear,
        VectorDiff::PopFront => VectorDiff::PopFront,
        VectorDiff::PopBack => VectorDiff::PopBack,
        VectorDiff::Remove { index } => VectorDiff::Remove { index },
        VectorDiff::Truncate { length } => VectorDiff::Truncate { length },
    }
}

/// Each of `rooms` read as one of Home's rooms, in their order.
async fn home_rooms(rooms: Vector<RoomListItem>) -> Vector<HomeRoom> {
    stream::iter(rooms)
        .then(|room| async move { home_room(&room).await })
        .collect()
        .await
}

/// The account's joined spaces, from matrix-sdk-ui's space service.
#[derive(Clone)]
pub(crate) struct Spaces {
    /// Follows the joined spaces and what they contain.
    service: Arc<SpaceService>,
    /// The client whose spaces they are.
    client: Client,
}

/// A space's hierarchy lists: the space's own and one per space inside it,
/// as deep as they go, each loaded to its end.
#[derive(Default)]
struct SpaceLists {
    /// Each space's list, by the space's id.
    lists: BTreeMap<OwnedRoomId, SpaceRoomList>,
    /// The spaces inside whose hierarchy failed, shown without children.
    failed: BTreeSet<OwnedRoomId>,
    /// Yields each time any of the lists changes.
    changes: SelectAll<Pin<Box<dyn Stream<Item = ()> + Send>>>,
}

impl SpaceLists {
    /// Every space in the tree, its hierarchy loaded or failed.
    fn spaces(&self) -> HashSet<OwnedRoomId> {
        self.lists.keys().chain(&self.failed).cloned().collect()
    }

    /// Whether `space`'s hierarchy has been tried already: loaded, or failed.
    fn has_tried(&self, space: &OwnedRoomId) -> bool {
        self.lists.contains_key(space) || self.failed.contains(space)
    }

    /// Makes [`Self::changes`] yield on each later change to `list`.
    async fn watch_changes_of(&mut self, list: &SpaceRoomList) {
        let (_, changes) = list.subscribe_to_room_updates().await;
        self.changes.push(changes.map(|_| ()).boxed());
    }

    /// Creates `space`'s hierarchy list, watches it for changes, loads it
    /// to its end and keeps it; returns the spaces it lists. The list's
    /// changes are watched from before it loads, whether or not it loads.
    ///
    /// # Errors
    ///
    /// The hierarchy call for `space` failed. The list isn't kept; its
    /// changes are still watched, as part of [`Self::changes`].
    async fn load(&mut self, spaces: &SpaceService, space: &OwnedRoomId) -> Result<Vec<OwnedRoomId>, HierarchyError> {
        let list = spaces.space_room_list(space.clone()).await;
        // Subscribed before it loads, so no change after is missed.
        self.watch_changes_of(&list).await;
        load_to_end(&list).await.map_err(|error| HierarchyError {
            space: RoomId::from(&**space),
            cause: HierarchyFailure::from(&error),
        })?;
        let child_spaces = child_spaces(&list).await.collect();
        self.lists.insert(space.clone(), list);
        Ok(child_spaces)
    }

    /// Logs `error` and keeps `space`, a space inside, as one shown without
    /// children.
    fn mark_failed(&mut self, space: OwnedRoomId, error: &HierarchyError) {
        tracing::warn!(%error, "showing a category without its channels");
        self.failed.insert(space);
    }
}

/// The children each joined space lists in its synced state, by space.
type SpaceChildren = HashMap<OwnedRoomId, BTreeSet<OwnedRoomId>>;

impl Spaces {
    /// Calls `publish` with the top-level joined spaces now and after each
    /// change, in the account's own order (MSC3230), then by id. Runs until
    /// the space service is gone.
    pub(crate) fn follow_top_level<F>(&self, mut publish: F) -> impl Future<Output = ()> + Send + 'static
    where
        F: FnMut(Vec<Space>) + Send + 'static,
    {
        let spaces = Arc::clone(&self.service);
        async move {
            let (now, mut changes) = spaces.subscribe_to_top_level_joined_spaces().await;
            publish(spaces_of(&now));
            while changes.next().await.is_some() {
                // The service clears its list and fills it again under its
                // lock; reading under that lock sees both halves at once.
                let (now, _) = spaces.subscribe_to_top_level_joined_spaces().await;
                publish(spaces_of(&now));
            }
        }
    }

    /// The ids of the top-level joined spaces, worked out from the
    /// client's rooms now: the space service's own list catches up with a
    /// sync only after it.
    pub(crate) async fn top_level_ids(&self) -> Vec<RoomId> {
        self.service
            .top_level_joined_spaces()
            .await
            .iter()
            .map(|space| RoomId::from(&*space.room_id))
            .collect()
    }

    /// The children of `space` and of every space inside it, asking the
    /// server's hierarchy for each; a space inside whose call fails has no
    /// children.
    ///
    /// # Errors
    ///
    /// The hierarchy call for `space` itself failed.
    pub(crate) async fn load_tree(&self, space: &RoomId) -> Result<SpaceTree, HierarchyError> {
        let root = space.sdk().to_owned();
        let lists = load_space_lists(&self.service, &root).await?;
        Ok(space_tree(&root, &lists.lists).await)
    }

    /// Calls `publish` with the children of `space` and of every space
    /// inside it, once all have loaded, and again whenever any of them
    /// changes. Loads them again from the server when the children any of
    /// those spaces lists in sync change. A failed hierarchy call for
    /// `space` itself is logged, publishes nothing, and is tried again
    /// after a doubling wait from [`next_retry`] (1 s up to 60 s), or
    /// sooner on such a change. Runs until the space service is gone.
    pub(crate) fn follow_tree<F, Fut>(&self, space: &RoomId, publish: F) -> impl Future<Output = ()> + Send + 'static
    where
        F: FnMut(SpaceTree) -> Fut + Send + 'static,
        Fut: Future<Output = ()> + Send,
    {
        let spaces = Arc::clone(&self.service);
        let client = self.client.clone();
        let root = space.sdk().to_owned();
        async move {
            // The space service's filters change whenever a joined space's
            // children do, so they say when to look.
            let (_, graph_changes) = spaces.subscribe_to_space_filters().await;
            SpaceTreeWatcher {
                tree: HashSet::from([root.clone()]),
                spaces,
                calls: ListedCalls::new(client.clone()),
                client,
                root,
                graph_changes,
                publish,
                retry: None,
            }
            .run()
            .await;
        }
    }
}

/// The spaces among `rooms`, in their order.
fn spaces_of(rooms: &Vector<SpaceRoom>) -> Vec<Space> {
    rooms.iter().map(Space::from).collect()
}

/// Watches one space's tree for [`Spaces::follow_tree`].
struct SpaceTreeWatcher<F> {
    /// The space service the hierarchy lists come from.
    spaces: Arc<SpaceService>,
    /// The client whose synced state says what each space lists.
    client: Client,
    /// The space followed.
    root: OwnedRoomId,
    /// The calls of the tree's voice channels.
    calls: ListedCalls,
    /// Yields whenever a joined space's children change.
    graph_changes: VectorSubscriberBatchedStream<SpaceFilter>,
    /// Takes each tree.
    publish: F,
    /// The spaces in the tree as last loaded; only the root before any
    /// load.
    tree: HashSet<OwnedRoomId>,
    /// The wait before the last retry of a failed load; `None` once one
    /// has loaded.
    retry: Option<Duration>,
}

impl<F, Fut> SpaceTreeWatcher<F>
where
    F: FnMut(SpaceTree) -> Fut + Send + 'static,
    Fut: Future<Output = ()> + Send,
{
    /// Loads the tree and publishes it until a space in it lists other
    /// children, or waits to retry a failed load, then loads it again;
    /// until the space service is gone.
    async fn run(mut self) {
        loop {
            // Read before loading, so a change made while it loads is seen
            // after.
            let before = space_children(&self.client).await;
            let next = match load_space_lists(&self.spaces, &self.root).await {
                Ok(loaded) => self.publish_until_children_change(loaded, &before).await,
                Err(error) => self.wait_to_retry(&error, &before).await,
            };
            if next.is_break() {
                return;
            }
        }
    }

    /// Publishes the tree `loaded` holds now and on each change to its
    /// lists, until a space in it lists other children in sync than
    /// `before`. Breaks once none of them can change any more, which a
    /// tree with a voice room in it never reaches: the list's holder
    /// stops it.
    async fn publish_until_children_change(
        &mut self,
        mut loaded: SpaceLists,
        before: &SpaceChildren,
    ) -> ControlFlow<()> {
        self.retry = None;
        self.tree = loaded.spaces();
        self.publish_tree(&loaded.lists).await;
        loop {
            select! {
                Some(()) = loaded.changes.next() => self.publish_tree(&loaded.lists).await,
                Some(()) = self.calls.changed() => self.publish_tree(&loaded.lists).await,
                Some(_) = self.graph_changes.next() => {
                    if has_changes_within(&self.tree, before, &space_children(&self.client).await) {
                        return ControlFlow::Continue(());
                    }
                }
                else => return ControlFlow::Break(()),
            }
        }
    }

    /// Publishes the tree `lists` hold now, with the people in the call
    /// of each of its voice channels, and starts loading the members of a
    /// room whose people the store can't all name.
    async fn publish_tree(&mut self, lists: &BTreeMap<OwnedRoomId, SpaceRoomList>) {
        let mut tree = space_tree(&self.root, lists).await;
        self.calls.show(tree.channels_mut()).await;
        (self.publish)(tree).await;
        self.calls.load_missing_names();
    }

    /// Logs `error` and waits the next doubling wait, or less when a space
    /// in the tree lists other children in sync than `before`. Breaks once
    /// the space service is gone.
    async fn wait_to_retry(&mut self, error: &HierarchyError, before: &SpaceChildren) -> ControlFlow<()> {
        let wait = next_retry(self.retry);
        self.retry = Some(wait);
        tracing::warn!(%error, ?wait, "keeping the space's rows as they were; trying again");
        let deadline = sleep(wait);
        pin_mut!(deadline);
        loop {
            select! {
                () = &mut deadline => return ControlFlow::Continue(()),
                change = self.graph_changes.next() => {
                    if change.is_none() {
                        return ControlFlow::Break(());
                    }
                    if has_changes_within(&self.tree, before, &space_children(&self.client).await) {
                        return ControlFlow::Continue(());
                    }
                }
            }
        }
    }
}

/// The children each joined space of `client` lists in its synced
/// `m.space.child` state. A child event whose content has no `via` removes
/// the child, as Matrix specifies, and doesn't read as one.
async fn space_children(client: &Client) -> SpaceChildren {
    stream::iter(client.joined_space_rooms())
        .then(|space| async move { (space.room_id().to_owned(), children_listed_by(&space).await) })
        .collect()
        .await
}

/// The children `space` lists in its synced `m.space.child` state; none,
/// logged, when that state couldn't be read.
async fn children_listed_by(space: &matrix_sdk::Room) -> BTreeSet<OwnedRoomId> {
    match space.get_state_events_static::<SpaceChildEventContent>().await {
        Ok(events) => events.iter().filter_map(listed_child).collect(),
        Err(error) => {
            tracing::warn!(%error, space = %space.room_id(), "couldn't read a space's children");
            BTreeSet::new()
        }
    }
}

/// The child an `m.space.child` event lists; `None` for one that is
/// redacted or doesn't read.
fn listed_child(event: &RawSyncOrStrippedState<SpaceChildEventContent>) -> Option<OwnedRoomId> {
    match event.deserialize() {
        Ok(SyncOrStrippedState::Sync(SyncStateEvent::Original(event))) => Some(event.state_key),
        Ok(SyncOrStrippedState::Stripped(event)) => Some(event.state_key),
        Ok(SyncOrStrippedState::Sync(SyncStateEvent::Redacted(_))) | Err(_) => None,
    }
}

/// Whether any space in `tree` lists other children in `after` than in
/// `before`.
fn has_changes_within(tree: &HashSet<OwnedRoomId>, before: &SpaceChildren, after: &SpaceChildren) -> bool {
    tree.iter().any(|space| before.get(space) != after.get(space))
}

/// Creates the hierarchy list of `root` and of every space inside it,
/// loading each to its end, the space's own first. A space inside whose
/// hierarchy fails is logged and left without children.
///
/// # Errors
///
/// The hierarchy call for `root` itself failed.
async fn load_space_lists(spaces: &SpaceService, root: &OwnedRoomId) -> Result<SpaceLists, HierarchyError> {
    let mut loaded = SpaceLists::default();
    let mut waiting = VecDeque::from([root.clone()]);
    while let Some(space) = waiting.pop_front() {
        if loaded.has_tried(&space) {
            continue;
        }
        match loaded.load(spaces, &space).await {
            Ok(child_spaces) => waiting.extend(child_spaces),
            Err(error) if space == *root => return Err(error),
            Err(error) => loaded.mark_failed(space, &error),
        }
    }
    Ok(loaded)
}

/// The spaces `list` holds now, leaving out those the account is only
/// invited to.
async fn child_spaces(list: &SpaceRoomList) -> impl Iterator<Item = OwnedRoomId> + use<> {
    list.rooms()
        .await
        .into_iter()
        .filter(|child| is_space(child) && !is_invite(child))
        .map(|child| child.room_id)
}

/// Asks for `list`'s pages until the server says there are no more.
async fn load_to_end(list: &SpaceRoomList) -> Result<(), matrix_sdk::Error> {
    loop {
        list.paginate().await?;
        if list.pagination_state() == (SpaceRoomListPaginationState::Idle { end_reached: true }) {
            return Ok(());
        }
    }
}

/// The tree of what `root` lists, each space among them carrying what it
/// lists in turn as `lists` hold them. A room or space the account is only
/// invited to is left out, and so is a space already above on the path, so a
/// space that contains itself ends. A blank name becomes the room's id.
async fn space_tree(root: &OwnedRoomId, lists: &BTreeMap<OwnedRoomId, SpaceRoomList>) -> SpaceTree {
    let children = listed_rooms(lists).await;
    tree_of(root, &children, slice::from_ref(root))
}

/// What each of `lists` holds now, by its space.
async fn listed_rooms(lists: &BTreeMap<OwnedRoomId, SpaceRoomList>) -> BTreeMap<OwnedRoomId, Vec<SpaceRoom>> {
    stream::iter(lists)
        .then(|(space, list)| async move { (space.clone(), list.rooms().await) })
        .collect()
        .await
}

/// The tree under `space`, from each space's `children`; `path` holds the
/// spaces from the root down to `space`.
fn tree_of(space: &OwnedRoomId, children: &BTreeMap<OwnedRoomId, Vec<SpaceRoom>>, path: &[OwnedRoomId]) -> SpaceTree {
    let listed = children.get(space).into_iter().flatten();
    SpaceTree {
        children: listed
            .filter(|room| !is_invite(room))
            .filter(|room| !is_space_on(path, room))
            .map(|room| child_of(room, children, path))
            .collect(),
    }
}

/// Whether `room` is a space.
fn is_space(room: &SpaceRoom) -> bool {
    room.room_type == Some(RoomType::Space)
}

/// Whether the account is only invited to `room`.
fn is_invite(room: &SpaceRoom) -> bool {
    room.state == Some(RoomState::Invited)
}

/// Whether the account is in `room`.
fn is_joined(room: &SpaceRoom) -> bool {
    room.state == Some(RoomState::Joined)
}

/// Whether `room` is a space already on `path`, so a space that contains
/// itself ends.
fn is_space_on(path: &[OwnedRoomId], room: &SpaceRoom) -> bool {
    is_space(room) && path.contains(&room.room_id)
}

/// `room` as a space's child: a space with its own tree, or a channel.
fn child_of(room: &SpaceRoom, children: &BTreeMap<OwnedRoomId, Vec<SpaceRoom>>, path: &[OwnedRoomId]) -> Child {
    if is_space(room) {
        Child::Space {
            space: Space::from(room),
            joined: is_joined(room),
            tree: subtree_of(room, children, path),
        }
    } else {
        Child::Channel(Channel::from(room))
    }
}

/// The tree under the space `room`, which `path` leads to; `None` until its
/// list has loaded.
fn subtree_of(
    room: &SpaceRoom,
    children: &BTreeMap<OwnedRoomId, Vec<SpaceRoom>>,
    path: &[OwnedRoomId],
) -> Option<SpaceTree> {
    children
        .contains_key(&room.room_id)
        .then(|| tree_of(&room.room_id, children, &path_through(path, room)))
}

/// `path` with the space `room` added at its end.
fn path_through(path: &[OwnedRoomId], room: &SpaceRoom) -> Vec<OwnedRoomId> {
    path.iter().chain([&room.room_id]).cloned().collect()
}

/// Every room the joined spaces behind `filters` list, as deep as they go.
fn descendants<'filters>(filters: impl IntoIterator<Item = &'filters SpaceFilter>) -> HashSet<OwnedRoomId> {
    filters
        .into_iter()
        .flat_map(|filter| filter.descendants.iter().cloned())
        .collect()
}

/// Whether `batch` brings a room that `rooms`, the list before it, doesn't
/// hold. A room a message moves comes as a remove and an insert of a room
/// already held, and isn't new. A batch that brings no row at all is
/// answered without looking at `rooms`.
fn has_new_rooms(rooms: &Vector<HomeRoom>, batch: &[VectorDiff<RoomListItem>]) -> bool {
    if !batch.iter().any(brings_rows) {
        return false;
    }
    let held: HashSet<&SdkRoomId> = rooms.iter().map(|room| room.id().sdk()).collect();
    has_new_rows(batch, |room| held.contains(room.room_id()))
}

/// Whether `diff` puts rows into a list, as an insert, a push, an append
/// or a reset does.
const fn brings_rows<T>(diff: &VectorDiff<T>) -> bool {
    matches!(
        diff,
        VectorDiff::Append { values: _ }
            | VectorDiff::Reset { values: _ }
            | VectorDiff::PushFront { value: _ }
            | VectorDiff::PushBack { value: _ }
            | VectorDiff::Insert { index: _, value: _ }
    )
}

/// Whether `batch` brings a row for which `is_held` is false.
fn has_new_rows<T>(batch: &[VectorDiff<T>], is_held: impl Fn(&T) -> bool) -> bool
where
    T: Clone,
{
    batch.iter().any(|diff| match diff {
        VectorDiff::Append { values } | VectorDiff::Reset { values } => values.iter().any(|row| !is_held(row)),
        VectorDiff::PushFront { value } | VectorDiff::PushBack { value } | VectorDiff::Insert { index: _, value } => {
            !is_held(value)
        }
        VectorDiff::Clear
        | VectorDiff::PopFront
        | VectorDiff::PopBack
        | VectorDiff::Set { index: _, value: _ }
        | VectorDiff::Remove { index: _ }
        | VectorDiff::Truncate { length: _ } => false,
    })
}

/// Whether a room is on Home: its state has arrived, the account is in it,
/// it is no space, and no joined space lists it. Reads the room's own state
/// each time: the room list's cached copy is taken when sync first creates
/// the room, before its state is applied (matrix-sdk-base's
/// `BaseStateStore::get_or_create_room`), so a new space would pass as a
/// room for a moment.
fn is_on_home(in_spaces: Arc<HashSet<OwnedRoomId>>) -> impl Fn(&RoomListItem) -> bool + Send + Sync + 'static {
    move |room| {
        room.is_state_partially_or_fully_synced()
            && room.state() == RoomState::Joined
            && !room.is_space()
            && !in_spaces.contains(room.room_id())
    }
}

/// One of Home's rooms, as read from the room list.
#[derive(Clone)]
enum HomeRoom {
    /// A direct message, or a room without a name.
    Direct(DirectRoom),
    /// A named room that is no direct message.
    Named(Channel),
}

impl HomeRoom {
    /// The room.
    const fn id(&self) -> &RoomId {
        match self {
            Self::Direct(room) => room.id(),
            Self::Named(room) => &room.id,
        }
    }
}

/// `room` as one of Home's rooms: a named room when it has a name that
/// shows and is no direct message, a direct room otherwise.
async fn home_room(room: &matrix_sdk::Room) -> HomeRoom {
    let id = RoomId::from(room.room_id());
    let direct_targets = direct_targets(room);
    match shown_name(room) {
        Some(name) if direct_targets.is_empty() => HomeRoom::Named(Channel {
            id,
            name,
            kind: ChannelKind::joined(room.room_type().as_ref()),
        }),
        name => HomeRoom::Direct(direct_room(room, id, name, &direct_targets).await),
    }
}

/// `rooms`' direct rooms and named rooms, each in their order.
fn split_home_rooms(rooms: &Vector<HomeRoom>) -> (Vec<DirectRoom>, Vec<Channel>) {
    rooms
        .iter()
        .cloned()
        .fold((Vec::new(), Vec::new()), |(mut direct, mut named), room| {
            match room {
                HomeRoom::Direct(room) => direct.push(room),
                HomeRoom::Named(room) => named.push(room),
            }
            (direct, named)
        })
}

/// `room`'s own name; `None` when it has none that shows.
fn shown_name(room: &matrix_sdk::Room) -> Option<String> {
    room.name().filter(|name| given_name(name).is_some())
}

/// The users `room` is a direct message with; none when it is no direct
/// message.
fn direct_targets(room: &matrix_sdk::Room) -> Vec<UserId> {
    room.direct_targets()
        .iter()
        .filter_map(|target| target.as_user_id().map(UserId::from))
        .collect()
}

/// `room` as one of Home's direct rooms, direct with `direct_targets`,
/// holding the people the server picks to name it, the account itself
/// left out, and as many members as the SDK counts joined or invited.
async fn direct_room(
    room: &matrix_sdk::Room,
    id: RoomId,
    name: Option<String>,
    direct_targets: &[UserId],
) -> DirectRoom {
    let own_user = room.own_user_id();
    let people = room
        .heroes()
        .await
        .into_iter()
        .filter(|hero| hero.user_id != own_user)
        .map(Person::from)
        .collect();
    DirectRoom::new(id, name, people, direct_targets, room.active_members_count())
}

impl From<RoomHeroWithProfile> for Person {
    /// One of the people the SDK picks to name a room.
    fn from(hero: RoomHeroWithProfile) -> Self {
        Self {
            user: UserId::from(&*hero.user_id),
            name: hero.display_name,
        }
    }
}

impl From<&SpaceRoom> for Space {
    /// The space, named by its own name or, when it has none that shows,
    /// its id.
    fn from(space: &SpaceRoom) -> Self {
        let id = RoomId::from(&*space.room_id);
        Self {
            name: room_name(&id, space.name.as_deref()),
            id,
        }
    }
}

impl From<&SpaceRoom> for Channel {
    /// The room a space lists, named by its own name or, when it has none
    /// that shows, its id.
    fn from(room: &SpaceRoom) -> Self {
        let id = RoomId::from(&*room.room_id);
        Self {
            name: room_name(&id, room.name.as_deref()),
            id,
            kind: ChannelKind::from(room),
        }
    }
}

impl ChannelKind {
    /// The kind of a room of `room_type` the account is in: a call room
    /// (MSC3417) is a voice channel, with nobody in its call yet; every
    /// other room is a text channel.
    fn joined(room_type: Option<&RoomType>) -> Self {
        match room_type {
            Some(RoomType::Call) => Self::Voice { in_call: Vec::new() },
            _ => Self::Text { joined: true },
        }
    }
}

impl From<&SpaceRoom> for ChannelKind {
    /// The kind of a room a space lists: [`Self::joined`]'s when the
    /// account is in it; otherwise a call room (MSC3417) is an unjoined
    /// voice channel and every other room an unjoined text channel.
    fn from(room: &SpaceRoom) -> Self {
        let room_type = room.room_type.as_ref();
        match room_type {
            _ if is_joined(room) => Self::joined(room_type),
            Some(RoomType::Call) => Self::UnjoinedVoice,
            _ => Self::Text { joined: false },
        }
    }
}

/// The rows `client`'s store keeps for `space`, for tests.
#[cfg(any(test, feature = "test-support"))]
pub(crate) async fn kept_space_rows(client: &MatrixClient, space: &RoomId) -> Option<Vec<SpaceRow>> {
    StoredRows(client.clone()).space_rows(space).await
}

/// The rows the core keeps with the account's store, by space. Sign-out
/// deletes the store, and them with it.
#[derive(Clone)]
pub(crate) struct StoredRows(MatrixClient);

impl StoredRows {
    /// The rows `space` showed last, as kept; `None` when none are kept or
    /// they couldn't be read.
    pub(crate) async fn space_rows(&self, space: &RoomId) -> Option<Vec<SpaceRow>> {
        match self.0.kept_value(space_rows_key(space).as_bytes()).await {
            Ok(Some(json)) => serde_json::from_slice(&json)
                .inspect_err(
                    |error| tracing::warn!(%error, space = space.as_str(), "couldn't read a space's kept rows"),
                )
                .ok(),
            Ok(None) => None,
            Err(error) => {
                tracing::warn!(%error, space = space.as_str(), "couldn't read a space's kept rows");
                None
            }
        }
    }

    /// Keeps `rows` as the rows `space` shows.
    ///
    /// # Errors
    ///
    /// The store wouldn't take them.
    pub(crate) async fn keep_space_rows(&self, space: &RoomId, rows: &[SpaceRow]) -> Result<(), StoreError> {
        let json = serde_json::to_vec(rows)?;
        self.0.keep_value(space_rows_key(space).as_bytes(), Some(json)).await
    }
}

/// The own member events sync has brought, by room, so the same event
/// brought again counts once.
#[derive(Default)]
struct OwnMemberEvents(HashMap<OwnedRoomId, OwnedEventId>);

impl OwnMemberEvents {
    /// Records the own member events one receive of the room updates
    /// brings. Continues with whether one may be new: true when it brings
    /// a new one, or when updates were missed and one of them may have
    /// been it. Breaks once the updates have closed.
    fn record_update(&mut self, client: &Client, update: Result<RoomUpdates, RecvError>) -> ControlFlow<(), bool> {
        match update {
            Ok(updates) => ControlFlow::Continue(self.record_new(client, &updates)),
            Err(RecvError::Lagged(_)) => ControlFlow::Continue(true),
            Err(RecvError::Closed) => ControlFlow::Break(()),
        }
    }

    /// Records each `m.room.member` event for the account that `updates`
    /// bring and that hasn't been seen in its room before; returns whether
    /// there was any.
    fn record_new(&mut self, client: &Client, updates: &RoomUpdates) -> bool {
        let Some(own_user) = client.user_id() else { return false };
        updates
            .joined
            .iter()
            .flat_map(|(room, update)| own_member_event_ids(update, own_user.as_str()).map(move |id| (room, id)))
            .fold(false, |any_new, (room, id)| self.record(room, id) || any_new)
    }

    /// Records `id` as the last own member event in `room`; returns whether
    /// it differs from the one recorded before.
    fn record(&mut self, room: &OwnedRoomId, id: OwnedEventId) -> bool {
        let is_new = self.0.get(room) != Some(&id);
        if is_new {
            self.0.insert(room.clone(), id);
        }
        is_new
    }
}

/// The ids of the `m.room.member` events about `own_user` that `update`
/// brings, its state's first, then its timeline's.
fn own_member_event_ids<'update>(
    update: &'update JoinedRoomUpdate,
    own_user: &'update str,
) -> impl Iterator<Item = OwnedEventId> + 'update {
    let (StateUpdates::Before(state) | StateUpdates::After(state)) = &update.state;
    state
        .iter()
        .filter_map(move |event| own_member_event_id(event, own_user))
        .chain(
            update
                .timeline
                .events
                .iter()
                .filter_map(move |event| own_member_event_id(event.raw(), own_user)),
        )
}

/// The fields of an event that say whether it is a member event, and whose.
#[derive(Deserialize)]
struct EventHead<'event> {
    /// The event's type.
    #[serde(borrow, rename = "type")]
    kind: Cow<'event, str>,
    /// Whose state it is; `None` for an event that is no state.
    #[serde(borrow, default)]
    state_key: Option<Cow<'event, str>>,
    /// The event's id; `None` where sync sends none.
    #[serde(default)]
    event_id: Option<OwnedEventId>,
}

/// The id of `event` when it is an `m.room.member` event about `own_user`,
/// read from the event in one pass.
fn own_member_event_id<T>(event: &Raw<T>, own_user: &str) -> Option<OwnedEventId> {
    let head = event.deserialize_as_unchecked::<EventHead<'_>>().ok()?;
    let is_own_member = head.kind == "m.room.member" && head.state_key.as_deref() == Some(own_user);
    is_own_member.then_some(head.event_id).flatten()
}

/// The custom value's key for `space`'s rows.
fn space_rows_key(space: &RoomId) -> String {
    format!("{SPACE_ROWS_PREFIX}{}", space.as_str())
}

/// Asks the server whether it has sliding sync.
pub(crate) enum SlidingSyncCheck {
    /// Takes the answer the store holds when it holds one.
    Cached(Client),
    /// Asks the server each time, for one whose last answer was no.
    Fresh(Client),
}

impl SlidingSyncCheck {
    /// Whether the server's `/versions` lists Simplified Sliding Sync
    /// (MSC4186). A server asked afresh that now lists it has its kept
    /// answer forgotten, so the next read asks it.
    ///
    /// # Errors
    ///
    /// The server didn't answer.
    pub(crate) async fn has_sliding_sync(&self) -> Result<bool, HttpError> {
        match self {
            Self::Cached(client) => Ok(has_msc4186(&client.supported_versions().await?.features)),
            Self::Fresh(client) => {
                let versions = client.fetch_server_versions(None).await?.as_supported_versions();
                let has_sliding_sync = has_msc4186(&versions.features);
                if has_sliding_sync && let Err(error) = client.reset_supported_versions().await {
                    tracing::warn!(%error, "couldn't forget the server's kept versions");
                }
                Ok(has_sliding_sync)
            }
        }
    }
}

/// Whether `features` list Simplified Sliding Sync (MSC4186).
fn has_msc4186(features: &BTreeSet<FeatureFlag>) -> bool {
    features.contains(&FeatureFlag::Msc4186)
}

impl From<&sync_service::Error> for SyncFailure {
    /// The part of the sync service `error` names, with its text.
    fn from(error: &sync_service::Error) -> Self {
        let message = error.to_string();
        match error {
            sync_service::Error::RoomList(_) => Self::RoomList { message },
            sync_service::Error::EncryptionSync(_) => Self::EncryptionSync { message },
            sync_service::Error::Supervisor => Self::Supervisor { message },
        }
    }
}

impl From<sync_service::Error> for SyncSetupError {
    /// The sync service wouldn't build.
    fn from(error: sync_service::Error) -> Self {
        Self::SyncService(SyncFailure::from(&error))
    }
}

impl From<room_list_service::Error> for SyncSetupError {
    /// The room list wouldn't hand out its list of every room.
    fn from(error: room_list_service::Error) -> Self {
        Self::RoomList {
            message: error.to_string(),
        }
    }
}

impl From<StoreError> for SyncSetupError {
    /// The store wouldn't answer.
    fn from(error: StoreError) -> Self {
        Self::Store {
            message: error.to_string(),
        }
    }
}

impl From<&matrix_sdk::Error> for HierarchyFailure {
    /// Why a hierarchy call failed: no answer, the server's refusal, or
    /// matrix-sdk's own failure.
    fn from(error: &matrix_sdk::Error) -> Self {
        if let Ok(unreachable) = Unreachable::try_from(error) {
            return unreachable.into();
        }
        match error.as_client_api_error() {
            Some(api_error) => Self::Refused(Refusal::from(api_error)),
            None => Self::Sdk {
                message: error.to_string(),
            },
        }
    }
}

#[cfg(test)]
mod unit_tests {
    use super::*;

    #[test]
    fn a_room_moved_by_a_message_is_not_new() {
        let shown = |room: &&str| ["!a", "!b"].contains(room);
        let moved = [
            VectorDiff::Remove { index: 1 },
            VectorDiff::Insert { index: 0, value: "!b" },
        ];
        assert!(!has_new_rows(&moved, shown));
        assert!(!has_new_rows(
            &[VectorDiff::Reset {
                values: ["!b", "!a"].into()
            }],
            shown
        ));
        assert!(has_new_rows(&[VectorDiff::Insert { index: 0, value: "!c" }], shown));
        assert!(has_new_rows(&[VectorDiff::PushBack { value: "!c" }], shown));
        assert!(has_new_rows(
            &[VectorDiff::Reset {
                values: ["!a", "!c"].into()
            }],
            shown
        ));
    }

    /// The SDK's id `!{name}:x`.
    fn sdk_id(name: &str) -> OwnedRoomId {
        OwnedRoomId::try_from(format!("!{name}:x")).unwrap()
    }

    /// The room `!{id}:x` as a space lists it, named `name`.
    fn listed(id: &str, name: Option<&str>, room_type: Option<RoomType>, state: Option<RoomState>) -> SpaceRoom {
        SpaceRoom {
            room_id: sdk_id(id),
            canonical_alias: None,
            name: name.map(str::to_owned),
            display_name: String::new(),
            topic: None,
            avatar_url: None,
            room_type,
            num_joined_members: 0,
            join_rule: None,
            world_readable: None,
            guest_can_join: false,
            is_direct: None,
            children_count: 0,
            state,
            heroes: None,
            via: Vec::new(),
            suggested: false,
            is_dm: None,
        }
    }

    /// A joined room named for its id.
    fn room(id: &str) -> SpaceRoom {
        listed(id, Some(id), None, Some(RoomState::Joined))
    }

    /// A joined space named for its id.
    fn space(id: &str) -> SpaceRoom {
        listed(id, Some(id), Some(RoomType::Space), Some(RoomState::Joined))
    }

    /// The rows of `!root:x`, where each of `lists` is a space and what it
    /// lists.
    fn rows_of(lists: Vec<(&str, Vec<SpaceRoom>)>) -> Vec<SpaceRow> {
        let children = lists.into_iter().map(|(space, rooms)| (sdk_id(space), rooms)).collect();
        let root = sdk_id("root");
        tree_of(&root, &children, slice::from_ref(&root)).rows()
    }

    /// A channel row for the room `!{id}:x`.
    fn channel_row(id: &str, name: &str, joined: bool) -> SpaceRow {
        SpaceRow::Channel(Channel {
            id: RoomId::from(&*sdk_id(id)),
            name: name.to_owned(),
            kind: ChannelKind::Text { joined },
        })
    }

    /// A category row for the space `!{id}:x`.
    fn category_row(id: &str, path: &[&str], joined: bool) -> SpaceRow {
        SpaceRow::Category {
            id: RoomId::from(&*sdk_id(id)),
            path: path.iter().map(|&name| name.to_owned()).collect(),
            joined,
        }
    }

    #[test]
    fn invites_are_left_out_of_a_spaces_tree() {
        let rows = rows_of(vec![
            (
                "root",
                vec![
                    listed("secret", Some("secret"), None, Some(RoomState::Invited)),
                    listed(
                        "hidden",
                        Some("hidden"),
                        Some(RoomType::Space),
                        Some(RoomState::Invited),
                    ),
                    room("general"),
                ],
            ),
            ("hidden", vec![room("inside")]),
        ]);
        assert_eq!(rows, [channel_row("general", "general", true)]);
    }

    #[test]
    fn a_room_the_account_isnt_in_is_listed_as_not_joined() {
        let rows = rows_of(vec![(
            "root",
            vec![
                listed("open", Some("open"), None, None),
                listed("left", Some("left"), Some(RoomType::Space), Some(RoomState::Left)),
            ],
        )]);
        assert_eq!(
            rows,
            [
                channel_row("open", "open", false),
                category_row("left", &["left"], false)
            ]
        );
    }

    #[test]
    fn a_space_in_two_spaces_shows_under_both() {
        // root lists a and b, and both list c; only a space on the path
        // above is left out, so c is under each.
        let rows = rows_of(vec![
            ("root", vec![space("a"), space("b")]),
            ("a", vec![space("c")]),
            ("b", vec![space("c")]),
            ("c", vec![room("cat")]),
        ]);
        assert_eq!(
            rows,
            [
                category_row("a", &["a"], true),
                category_row("c", &["a", "c"], true),
                channel_row("cat", "cat", true),
                category_row("b", &["b"], true),
                category_row("c", &["b", "c"], true),
                channel_row("cat", "cat", true),
            ]
        );
    }

    #[test]
    fn a_space_inside_itself_ends() {
        // root lists a, a lists root and b, b lists a.
        let rows = rows_of(vec![
            ("root", vec![space("a")]),
            ("a", vec![space("root"), space("b"), room("ant")]),
            ("b", vec![space("a"), room("bee")]),
        ]);
        assert_eq!(
            rows,
            [
                category_row("a", &["a"], true),
                channel_row("ant", "ant", true),
                category_row("b", &["a", "b"], true),
                channel_row("bee", "bee", true),
            ]
        );
    }

    #[test]
    fn a_listed_room_with_no_name_that_shows_is_its_id() {
        let rows = rows_of(vec![(
            "root",
            vec![
                listed("blank", Some("\t "), None, Some(RoomState::Joined)),
                listed("zw", Some("\u{200B}"), None, Some(RoomState::Joined)),
                listed("hollow", None, Some(RoomType::Space), Some(RoomState::Joined)),
                listed(
                    "zwcat",
                    Some("\u{FEFF} "),
                    Some(RoomType::Space),
                    Some(RoomState::Joined),
                ),
            ],
        )]);
        assert_eq!(
            rows,
            [
                channel_row("blank", "!blank:x", true),
                channel_row("zw", "!zw:x", true),
                category_row("hollow", &["!hollow:x"], true),
                category_row("zwcat", &["!zwcat:x"], true),
            ]
        );
    }

    #[test]
    fn a_listed_room_named_with_an_emoji_keeps_its_name() {
        let rows = rows_of(vec![(
            "root",
            vec![listed("bread", Some("🍞"), None, Some(RoomState::Joined))],
        )]);
        assert_eq!(rows, [channel_row("bread", "🍞", true)]);
    }
}
