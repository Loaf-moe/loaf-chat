//! The account's sync for as long as it is signed in: started and stopped by
//! the session, restarted when it ends on its own, the state it reports,
//! and the lists it keeps current.

use alloc::sync::{Arc, Weak};
use core::fmt::Display;
use core::ops::ControlFlow;
use core::time::Duration;
use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, PoisonError};

use eyeball::SharedObservable;
use eyeball_im::ObservableVector;
use futures_util::{StreamExt as _, stream};
use tokio::sync::Mutex as AsyncMutex;
use tokio::task::{AbortHandle, JoinHandle};
use tokio::time::sleep;

use super::live_list::{LiveList, reconcile};
use super::rows::{group_by_person, sort_by_name};
use super::sdk::{AccountSync, SlidingSyncCheck, Spaces, StoredValues, SyncChange, SyncStatus};
use super::sync::{Reachability, RequiredFeature, SyncReport, SyncState, SyncStates};
use super::{Channel, DirectRow, Keyed, Profile, Profiles, RoomId, Space, SpaceRow};
use crate::core::CoreRuntime;
use crate::retry::next_retry;
use crate::session::{MatrixClient, UserId};

/// A list the service keeps current, shared with the task that does.
type SharedList<T> = Arc<Mutex<ObservableVector<T>>>;

/// The sync couldn't be set up on the account's store.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("couldn't set up sync on the account's store: {message}")]
pub(crate) struct SyncSetupError {
    /// What failed, in the SDK's words.
    message: String,
}

impl SyncSetupError {
    /// The setup failed with `error`.
    pub(crate) fn new(error: &impl Display) -> Self {
        Self {
            message: error.to_string(),
        }
    }
}

/// A space's hierarchy couldn't be loaded.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("couldn't load the hierarchy of {space}: {message}")]
pub(crate) struct HierarchyError {
    /// The space whose hierarchy was asked for.
    space: String,
    /// What failed, in the SDK's words.
    message: String,
}

impl HierarchyError {
    /// Loading `space`'s hierarchy failed with `error`.
    pub(crate) fn new(space: &str, error: &impl Display) -> Self {
        Self {
            space: space.to_owned(),
            message: error.to_string(),
        }
    }
}

/// The signed-in account's sync, the state it reports and the lists it
/// keeps current.
pub(crate) struct RoomsService {
    /// Where the service's own tasks run.
    runtime: Arc<CoreRuntime>,
    /// The SDK's sync.
    sync: AccountSync,
    /// The account's server name, which every state names.
    server: String,
    /// The state the apps observe.
    state: SharedObservable<SyncState>,
    /// Whether the server has sliding sync, as far as is known.
    support: Mutex<Support>,
    /// Whether a sync has finished on this device. Held while a state is
    /// derived and published, so states go out one at a time and in order.
    finished_before: AsyncMutex<bool>,
    /// Starting, stopping and restarting, one at a time.
    control: AsyncMutex<Control>,
    /// Follows the sync's changes for as long as the service lives.
    watcher: Mutex<Option<JoinHandle<()>>>,
    /// The rail's top-level spaces.
    spaces: SharedList<Space>,
    /// Home's direct messages.
    direct_messages: SharedList<DirectRow>,
    /// Home's named rooms.
    home_rooms: SharedList<Channel>,
    /// The rows each space showed last, kept with the store.
    space_rows: SpaceRows,
    /// The tasks keeping the lists current, stopped with the service.
    tasks: Mutex<Vec<AbortHandle>>,
    /// The tasks that run once to an end (profile asks, the warm-up),
    /// stopped with the sync so none runs on a closed store.
    one_shots: Mutex<Vec<AbortHandle>>,
    /// Whether every top-level space's rows are still to be kept.
    warm_up: Arc<Mutex<WarmUp>>,
    /// The account's profile, as last known.
    profile: SharedObservable<Profile>,
    /// Asks the server for the profile, one ask at a time.
    profile_asker: ProfileAsker,
}

/// Asks the server for the account's profile and keeps what it answers.
#[derive(Clone)]
struct ProfileAsker {
    /// Who asks.
    client: MatrixClient,
    /// Where the profile is kept.
    stored: StoredValues,
    /// What is published.
    profile: SharedObservable<Profile>,
    /// Held for the whole of an ask, so asks answer in the order sent.
    one_at_a_time: Arc<AsyncMutex<()>>,
}

impl ProfileAsker {
    /// Asks as `client`, keeping the answer in `stored` and publishing it
    /// to `profile`.
    fn new(client: MatrixClient, stored: StoredValues, profile: SharedObservable<Profile>) -> Self {
        Self {
            client,
            stored,
            profile,
            one_at_a_time: Arc::default(),
        }
    }

    /// Asks the server for the display name and, when it differs from the
    /// one known, keeps it with the store and publishes it. A blank name
    /// reads as none. A failed ask is logged and changes nothing.
    async fn ask(self) {
        let _one_at_a_time = self.one_at_a_time.lock().await;
        let display_name = match self.client.display_name().await {
            Ok(name) => name.filter(|name| !name.trim().is_empty()),
            Err(error) => {
                tracing::warn!(%error, "couldn't ask the server for the account's display name");
                return;
            }
        };
        if self.profile.get().display_name != display_name {
            self.keep(display_name.as_deref()).await;
            self.publish(display_name);
        }
    }

    /// Keeps `display_name` with the store, logging a store that won't take
    /// it.
    async fn keep(&self, display_name: Option<&str>) {
        if let Err(error) = self.stored.keep_display_name(display_name).await {
            tracing::warn!(%error, "couldn't keep the account's display name");
        }
    }

    /// Publishes `display_name` as the account's profile.
    fn publish(&self, display_name: Option<String>) {
        self.profile.set(Profile { display_name });
    }
}

/// The rows each space showed last: in memory, so a space's list shows
/// them at once, and with the store, so they are there on the next start.
#[derive(Clone)]
struct SpaceRows {
    /// The rows, by space.
    rows: Arc<Mutex<HashMap<RoomId, Vec<SpaceRow>>>>,
    /// Where they are kept.
    stored: StoredValues,
}

impl SpaceRows {
    /// The rows kept for every joined space in `sync`'s store.
    async fn load(sync: &AccountSync) -> Self {
        let stored = sync.stored_values();
        let rows = stream::iter(sync.joined_space_ids())
            .filter_map(|space| {
                let store = &stored;
                async move { store.space_rows(&space).await.map(|rows| (space, rows)) }
            })
            .collect()
            .await;
        Self {
            rows: Arc::new(Mutex::new(rows)),
            stored,
        }
    }

    /// Whether rows are kept for `space`.
    fn has_rows(&self, space: &RoomId) -> bool {
        lock(&self.rows).contains_key(space)
    }

    /// Whether `rows` are the rows `space` showed last.
    fn is_shown(&self, space: &RoomId, rows: &[SpaceRow]) -> bool {
        lock(&self.rows)
            .get(space)
            .is_some_and(|shown| shown.as_slice() == rows)
    }

    /// The rows `space` showed last; none when it hasn't shown any.
    fn rows_of(&self, space: &RoomId) -> Vec<SpaceRow> {
        lock(&self.rows).get(space).cloned().unwrap_or_default()
    }

    /// Keeps `rows` as what `space` shows, with the store and then in
    /// memory, when they differ from what it showed last. A store that
    /// won't take them is logged and memory left as it was, so the same
    /// rows are written again next time.
    async fn keep(&self, space: &RoomId, rows: &[SpaceRow]) {
        if self.is_shown(space, rows) {
            return;
        }
        match self.stored.keep_space_rows(space, rows).await {
            Ok(()) => {
                lock(&self.rows).insert(space.clone(), rows.to_vec());
            }
            Err(error) => tracing::warn!(%error, space = space.as_str(), "couldn't keep a space's rows"),
        }
    }
}

/// Stops a task when dropped.
struct AbortOnDrop(AbortHandle);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Where the warm-up that keeps every top-level space's rows stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WarmUp {
    /// To run the next time the sync is ready and the server answers.
    Due,
    /// Running.
    Running,
    /// Ran to its end on this start.
    Done,
}

impl WarmUp {
    /// Moves a due warm-up to running; returns whether it was due.
    fn begin(&mut self) -> bool {
        let is_due = *self == Self::Due;
        if is_due {
            *self = Self::Running;
        }
        is_due
    }

    /// Makes a running warm-up due again, for a stop that cut it short.
    fn cut_short(&mut self) {
        if *self == Self::Running {
            *self = Self::Due;
        }
    }
}

/// Whether the server has sliding sync, as far as is known.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Support {
    /// Not asked yet.
    Unchecked,
    /// Asked, and the server didn't answer; asking again.
    Unanswered,
    /// It has.
    Supported,
    /// It hasn't, so nothing syncs.
    Unsupported,
}

/// What starting and stopping decide on.
#[derive(Default)]
struct Control {
    /// The session wants the sync running: started and not stopped since.
    wanted: bool,
    /// Asks the server whether it has sliding sync, until it answers.
    checking: Option<JoinHandle<()>>,
    /// Waits out [`Self::restart_delay`], then restarts the sync.
    restarting: Option<JoinHandle<()>>,
    /// The wait before the last restart; `None` once the sync has answered
    /// since, so the next restart comes after the shortest wait.
    restart_delay: Option<Duration>,
}

impl Control {
    /// Records that the session no longer wants the sync, so the next
    /// restart comes after the shortest wait, and stops the check and the
    /// restart under way.
    fn stop(&mut self) {
        self.wanted = false;
        self.restart_delay = None;
        for task in [self.checking.take(), self.restarting.take()].into_iter().flatten() {
            task.abort();
        }
    }
}

impl RoomsService {
    /// The sync for `client`, signed in as `user`, not yet started. Reads
    /// whether a sync has finished on this device before (a store that
    /// won't say reads as not), and starts following the sync's changes.
    ///
    /// # Errors
    ///
    /// matrix-sdk-ui's sync service couldn't be built on the store.
    pub(crate) async fn new(
        client: &MatrixClient,
        user: &UserId,
        runtime: &Arc<CoreRuntime>,
    ) -> Result<Arc<Self>, SyncSetupError> {
        let sync = AccountSync::new(client).await?;
        let finished_before = has_finished_before(&sync).await;
        let server = user.server_name().to_owned();
        let space_rows = SpaceRows::load(&sync).await;
        let stored = sync.stored_values();
        let profile = SharedObservable::new(Profile {
            display_name: stored.display_name().await,
        });
        let arrived = sync.room_count();
        let report = SyncReport {
            finished_before,
            expected: sync.server_room_count(arrived),
            arrived,
            running: true,
        };
        let service = Arc::new(Self {
            runtime: Arc::clone(runtime),
            state: SharedObservable::new(SyncState::after(&report, &server)),
            sync,
            server,
            support: Mutex::new(Support::Unchecked),
            finished_before: AsyncMutex::new(finished_before),
            control: AsyncMutex::new(Control::default()),
            watcher: Mutex::new(None),
            spaces: SharedList::default(),
            direct_messages: SharedList::default(),
            home_rooms: SharedList::default(),
            space_rows,
            tasks: Mutex::new(Vec::new()),
            one_shots: Mutex::new(Vec::new()),
            warm_up: Arc::new(Mutex::new(WarmUp::Due)),
            profile_asker: ProfileAsker::new(client.clone(), stored, profile.clone()),
            profile,
        });
        service.watch_sync();
        service.follow_lists();
        Ok(service)
    }

    /// Starts the task that acts on each change to the sync, for as long as
    /// the service lives.
    fn watch_sync(self: &Arc<Self>) {
        let weak = Arc::downgrade(self);
        let watcher = self.runtime.spawn(self.sync.watch(move |change| {
            let weak = Weak::clone(&weak);
            async move {
                let Some(service) = weak.upgrade() else {
                    return ControlFlow::Break(());
                };
                service.apply_change(change).await;
                ControlFlow::Continue(())
            }
        }));
        *lock(&self.watcher) = Some(watcher);
    }

    /// Starts the tasks that keep the rail's spaces and Home's two lists
    /// current, for as long as the service lives.
    fn follow_lists(&self) {
        let spaces = Arc::clone(&self.spaces);
        self.spawn(self.sync.spaces().follow_top_level(move |rows| {
            reconcile(&mut lock(&spaces), rows);
        }));
        let direct_messages = Arc::clone(&self.direct_messages);
        let home_rooms = Arc::clone(&self.home_rooms);
        self.spawn(self.sync.follow_home(move |direct, mut named| {
            reconcile(&mut lock(&direct_messages), group_by_person(&direct));
            sort_by_name(&mut named);
            reconcile(&mut lock(&home_rooms), named);
        }));
    }

    /// Runs `work` in a task the service stops when it goes.
    fn spawn(&self, work: impl Future<Output = ()> + Send + 'static) -> AbortHandle {
        let task = self.runtime.spawn(work).abort_handle();
        add_task(&mut lock(&self.tasks), task.clone());
        task
    }

    /// Runs `work`, which ends by itself, in a task [`Self::stop`] stops.
    fn spawn_one_shot(&self, work: impl Future<Output = ()> + Send + 'static) {
        let task = self.runtime.spawn(work).abort_handle();
        add_task(&mut lock(&self.one_shots), task);
    }

    /// The top-level joined spaces, in the account's order.
    pub(crate) fn spaces(&self) -> LiveList<Space> {
        list_of(&self.spaces)
    }

    /// Home's direct messages, most recent first, a person's several rooms
    /// grouped under them.
    pub(crate) fn direct_messages(&self) -> LiveList<DirectRow> {
        list_of(&self.direct_messages)
    }

    /// Home's named rooms, by name.
    pub(crate) fn home_rooms(&self) -> LiveList<Channel> {
        list_of(&self.home_rooms)
    }

    /// The rows of `space`: the rows it showed last at once, then the
    /// server's once its hierarchy has loaded, kept current while the list
    /// is held. An empty list that has ended when `space` isn't a space the
    /// account has joined.
    pub(crate) fn space(&self, space: &RoomId) -> LiveList<SpaceRow> {
        if !self.sync.is_joined_space(space) {
            return LiveList::ended();
        }
        let rows = shared_list(self.space_rows.rows_of(space));
        let list = list_of(&rows);
        let task = self.follow_space(space, rows);
        list.holding(AbortOnDrop(task))
    }

    /// Keeps `rows` showing the rows of `space` in a task the service
    /// stops when it goes, keeping each with the store before it shows.
    fn follow_space(&self, space: &RoomId, rows: SharedList<SpaceRow>) -> AbortHandle {
        let space_rows = self.space_rows.clone();
        let id = space.clone();
        self.spawn(self.sync.spaces().follow_tree(space.clone(), move |tree| {
            let shown = tree.rows();
            let rows = Arc::clone(&rows);
            let space_rows = space_rows.clone();
            let id = id.clone();
            async move {
                // Kept before it shows, so rows on screen are rows a later
                // start has.
                space_rows.keep(&id, &shown).await;
                reconcile(&mut lock(&rows), shown);
            }
        }))
    }

    /// Starts the warm-up in a task when it is due: once per start of the
    /// service, and again after a stop cut it short. The warm-up loads the
    /// rows of every top-level space that has none kept and keeps them, so
    /// each shows at once the first time it is opened, offline too. A
    /// space whose hierarchy fails is logged and skipped.
    fn start_warm_up(&self) {
        if !lock(&self.warm_up).begin() {
            return;
        }
        let spaces = self.sync.spaces();
        let space_rows = self.space_rows.clone();
        let warm_up = Arc::clone(&self.warm_up);
        self.spawn_one_shot(async move {
            keep_rows_of_every_space(spaces, space_rows).await;
            *lock(&warm_up) = WarmUp::Done;
        });
    }

    /// The account's profile now and as it changes.
    pub(crate) fn profiles(&self) -> Profiles {
        Profiles::new(self.profile.subscribe_reset())
    }

    /// Asks the server for the account's profile in a task of its own.
    fn ask_profile(&self) {
        self.spawn_one_shot(self.profile_asker.clone().ask());
    }

    /// Starts the sync and asks for the profile it may have missed.
    async fn start_sync(&self) {
        self.sync.start().await;
        self.ask_profile();
    }

    /// The sync state now and as it changes.
    pub(crate) fn states(&self) -> SyncStates {
        SyncStates::new(self.state.subscribe_reset())
    }

    /// Starts syncing; does nothing when already running or when the server
    /// is unsupported. The first start reads whether the server has sliding
    /// sync from the store; without an answer there, it asks the server in
    /// a task of its own, retrying with a doubling wait, and starts once it
    /// knows.
    pub(crate) async fn start(self: &Arc<Self>) {
        let mut control = self.control.lock().await;
        control.wanted = true;
        self.start_if_supported(&mut control).await;
        self.publish(&control).await;
    }

    /// Stops syncing and waits until it has stopped, so the store can close.
    /// Stops the profile asks and the warm-up too, which runs again on the
    /// next start if this cut it short; the lists' own tasks keep going.
    /// A stop asked for isn't reported as the server being out of reach.
    pub(crate) async fn stop(&self) {
        let mut control = self.control.lock().await;
        control.stop();
        self.stop_one_shots();
        self.sync.stop().await;
        self.publish(&control).await;
    }

    /// Stops the profile asks and the warm-up, which is due again if this
    /// cut it short.
    fn stop_one_shots(&self) {
        for task in lock(&self.one_shots).drain(..) {
            task.abort();
        }
        lock(&self.warm_up).cut_short();
    }

    /// Starts the sync if the server has sliding sync, asking it first when
    /// that isn't known.
    async fn start_if_supported(self: &Arc<Self>, control: &mut Control) {
        let support = *lock(&self.support);
        match support {
            Support::Supported => self.start_sync().await,
            Support::Unsupported => {}
            Support::Unchecked | Support::Unanswered => self.check_support(control).await,
        }
    }

    /// Reads whether the server has sliding sync from the store, records
    /// it and starts the sync if it has. Without an answer there, asks the
    /// server in a task of its own, unless one is asking already.
    async fn check_support(self: &Arc<Self>, control: &mut Control) {
        match self.sync.cached_sliding_sync().await {
            Some(has_sliding_sync) => {
                self.set_support(has_sliding_sync);
                if has_sliding_sync {
                    self.start_sync().await;
                }
            }
            None if control.checking.is_none() => {
                let check = check_sliding_sync(Arc::downgrade(self), self.sync.sliding_sync_check());
                control.checking = Some(self.runtime.spawn(check));
            }
            None => {}
        }
    }

    /// Records whether the server has sliding sync.
    fn set_support(&self, has_sliding_sync: bool) {
        *lock(&self.support) = if has_sliding_sync {
            Support::Supported
        } else {
            Support::Unsupported
        };
    }

    /// Records that the server didn't answer whether it has sliding sync,
    /// and publishes the state that leads to.
    async fn mark_unanswered(&self) {
        *lock(&self.support) = Support::Unanswered;
        self.publish(&*self.control.lock().await).await;
    }

    /// The server answered whether it has sliding sync: records it, and
    /// starts the sync if it has and the session still wants it.
    async fn finish_sliding_sync_check(&self, has_sliding_sync: bool) {
        let mut control = self.control.lock().await;
        control.checking = None;
        self.set_support(has_sliding_sync);
        if has_sliding_sync && control.wanted {
            self.start_sync().await;
        }
        self.publish(&control).await;
    }

    /// Acts on one change to the sync: a sync that halted while the session
    /// wants it is restarted after a wait, an answer resets that wait, and
    /// every change publishes the state it leads to.
    async fn apply_change(self: &Arc<Self>, change: SyncChange) {
        match change {
            SyncChange::Status(status) if status.is_halted() => self.schedule_restart(&status).await,
            SyncChange::Synced => self.control.lock().await.restart_delay = None,
            SyncChange::OwnMember => self.ask_profile(),
            SyncChange::Status(_) | SyncChange::Counted => {}
        }
        self.publish(&*self.control.lock().await).await;
    }

    /// Restarts the sync, which halted as `status`, after the next doubling
    /// wait, unless a restart is already due, the session stopped it, or it
    /// runs again already.
    async fn schedule_restart(self: &Arc<Self>, status: &SyncStatus) {
        let mut control = self.control.lock().await;
        if !control.wanted || control.restarting.is_some() || !self.sync.status().is_halted() {
            return;
        }
        tracing::warn!(run = ?status, "the sync halted while it was wanted; restarting it");
        let delay = next_retry(control.restart_delay);
        control.restart_delay = Some(delay);
        let weak = Arc::downgrade(self);
        control.restarting = Some(self.runtime.spawn(async move {
            sleep(delay).await;
            if let Some(service) = weak.upgrade() {
                service.restart().await;
            }
        }));
    }

    /// Starts the sync again if it is still down and the session wants it.
    async fn restart(&self) {
        let mut control = self.control.lock().await;
        control.restarting = None;
        if control.wanted && self.sync.status().is_halted() {
            self.start_sync().await;
        }
        self.publish(&control).await;
    }

    /// Derives the state from what the sync reports now and publishes it.
    /// The first time it is `Ready` on this device, keeps that with the
    /// store, so later starts are `Ready` at once. Starts the warm-up when it
    /// is due and [`is_warm_up_time`] says so. When the server comes back in
    /// reach, asks for the profile, which may have changed while it was out
    /// of reach. Takes `control` held, so no start or stop runs meanwhile.
    async fn publish(&self, control: &Control) {
        let mut finished_before = self.finished_before.lock().await;
        let support = *lock(&self.support);
        let state = if support == Support::Unsupported {
            SyncState::Unsupported {
                server: self.server.clone(),
                feature: RequiredFeature::SimplifiedSlidingSync,
            }
        } else {
            let report = self.report(*finished_before, support);
            let state = SyncState::after(&report, &self.server);
            if state.finishes_first_sync(&report) {
                self.keep_first_sync_finished(&mut finished_before).await;
            }
            state
        };
        if is_warm_up_time(control.wanted, &self.sync.status(), &state) {
            self.start_warm_up();
        }
        let is_back_in_reach = self.is_back_in_reach(&state);
        self.state.set_if_not_eq(state);
        if is_back_in_reach {
            self.ask_profile();
        }
    }

    /// What the sync reports now, with `finished_before` and the server's
    /// `support` for sliding sync as known.
    fn report(&self, finished_before: bool, support: Support) -> SyncReport {
        let arrived = self.sync.room_count();
        SyncReport {
            finished_before,
            expected: self.sync.server_room_count(arrived),
            arrived,
            running: !self.sync.status().is_down() && support != Support::Unanswered,
        }
    }

    /// Keeps with the store that a sync has finished on this device, and
    /// sets `finished_before` once the store has taken it. A store that
    /// won't take it is logged.
    async fn keep_first_sync_finished(&self, finished_before: &mut bool) {
        match self.sync.mark_first_sync_finished().await {
            Ok(()) => *finished_before = true,
            Err(error) => tracing::warn!(%error, "couldn't keep that the first sync finished"),
        }
    }

    /// Whether `state` has the server answering where the state published
    /// now doesn't.
    fn is_back_in_reach(&self, state: &SyncState) -> bool {
        is_reachable(state) && !is_reachable(&self.state.get())
    }
}

impl Drop for RoomsService {
    /// Stops the service's own tasks; the sync itself is stopped by
    /// [`RoomsService::stop`] before the service goes.
    fn drop(&mut self) {
        let control = self.control.get_mut();
        let watcher = self.watcher.get_mut().unwrap_or_else(PoisonError::into_inner).take();
        for task in [watcher, control.checking.take(), control.restarting.take()]
            .into_iter()
            .flatten()
        {
            task.abort();
        }
        for task in self
            .tasks
            .get_mut()
            .unwrap_or_else(PoisonError::into_inner)
            .drain(..)
            .chain(
                self.one_shots
                    .get_mut()
                    .unwrap_or_else(PoisonError::into_inner)
                    .drain(..),
            )
        {
            task.abort();
        }
    }
}

/// Whether a sync has finished on this device before; a store that won't
/// say is logged and reads as not.
async fn has_finished_before(sync: &AccountSync) -> bool {
    // Unread, it costs the first-sync page once more, nothing else.
    sync.is_first_sync_finished().await.unwrap_or_else(|error| {
        tracing::warn!(%error, "couldn't read whether a sync has finished here; showing the first sync");
        false
    })
}

/// Whether `state` has the server answering.
const fn is_reachable(state: &SyncState) -> bool {
    matches!(
        state,
        SyncState::Gathering {
            progress: _,
            reachable: Reachability::Reachable,
        } | SyncState::Ready {
            reachable: Reachability::Reachable
        }
    )
}

/// Whether the warm-up may start: while the session `wanted` the sync and
/// it runs and is `Ready` with the server answering. A stop publishes too,
/// as the store closes, and a stop past its bound still reads `Running`.
fn is_warm_up_time(wanted: bool, status: &SyncStatus, state: &SyncState) -> bool {
    wanted
        && *status == SyncStatus::Running
        && *state
            == (SyncState::Ready {
                reachable: Reachability::Reachable,
            })
}

/// Adds `task` to `tasks`, dropping the ones that have finished.
fn add_task(tasks: &mut Vec<AbortHandle>, task: AbortHandle) {
    tasks.retain(|running| !running.is_finished());
    tasks.push(task);
}

/// A list holding `rows`.
fn shared_list<T>(rows: Vec<T>) -> SharedList<T>
where
    T: Clone + Send + Sync + 'static,
{
    let mut list = ObservableVector::new();
    list.append(rows.into_iter().collect());
    Arc::new(Mutex::new(list))
}

/// A live list of `list`'s rows.
fn list_of<T>(list: &SharedList<T>) -> LiveList<T>
where
    T: Keyed + Clone + PartialEq + Send + Sync + 'static,
{
    LiveList::from(&*lock(list))
}

/// Loads the rows of each top-level space that has none kept and keeps
/// them, one space at a time.
async fn keep_rows_of_every_space(spaces: Spaces, space_rows: SpaceRows) {
    let top_level = spaces.top_level_ids().await.into_iter();
    for space in top_level.filter(|space| !space_rows.has_rows(space)) {
        match spaces.load_tree(&space).await {
            Ok(tree) => space_rows.keep(&space, &tree.rows()).await,
            Err(error) => tracing::warn!(%error, "couldn't load a space's rows to keep"),
        }
    }
}

/// Asks the server whether it has sliding sync until it answers, waiting
/// longer after each failure, then hands the answer to the service. While it
/// doesn't answer, the state says the server can't be reached.
async fn check_sliding_sync(weak: Weak<RoomsService>, check: SlidingSyncCheck) {
    let mut delay = None;
    loop {
        let answer = check.has_sliding_sync().await;
        let Some(service) = weak.upgrade() else { return };
        match answer {
            Ok(has_sliding_sync) => return service.finish_sliding_sync_check(has_sliding_sync).await,
            Err(error) => {
                tracing::warn!(%error, "couldn't ask the server whether it has sliding sync");
                service.mark_unanswered().await;
            }
        }
        drop(service);
        let wait = next_retry(delay);
        delay = Some(wait);
        sleep(wait).await;
    }
}

/// A poisoned lock only means a panic elsewhere; each value is assigned
/// whole, so it stays consistent.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod unit_tests {
    use super::*;

    /// Ready, with the server answering.
    const READY: SyncState = SyncState::Ready {
        reachable: Reachability::Reachable,
    };

    #[test]
    fn the_warm_up_starts_only_while_the_sync_is_wanted() {
        assert!(is_warm_up_time(true, &SyncStatus::Running, &READY));
        // A stop past its bound still reads Running as the store closes.
        assert!(!is_warm_up_time(false, &SyncStatus::Running, &READY));
    }
}
