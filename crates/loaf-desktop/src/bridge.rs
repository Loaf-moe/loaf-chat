//! The only code that calls the core. Core's futures run on its own runtime
//! and any executor can await them, so views await them on GPUI's.

use alloc::sync::Arc;
use core::pin::pin;

use futures_util::FutureExt as _;
use futures_util::future::{Either, select};
use gpui::{App, AppContext as _, Context, Entity, EventEmitter, Global, Task};
use loaf_core::calls::{CallStatus, Calls};
use loaf_core::core::{Core, CoreConfig, StartError};
use loaf_core::ports::secret_store::SecretStoreError;
use loaf_core::rooms::{LiveList, Profile, RoomId, Rooms, SyncState, VectorDiff};
use loaf_core::session::{Account, SessionState};
use loaf_core::timeline::{QueueError, Timeline, TimelineRow, TimelineState, Unsent};

use crate::ui::message_list::ListChange;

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
    pub fn observe_session(&self, cx: &mut App) -> Entity<ObservedSession> {
        let mut states = self.core.session().state();
        Latest::follow(states.get(), async move || states.next().await, cx)
    }

    /// The sync state of `rooms` as an entity, updated as the core publishes
    /// it. Stops following once the account is signed out.
    ///
    /// # Errors
    ///
    /// [`Ended`] when the account has already been signed out.
    pub fn observe_sync(rooms: &Rooms, cx: &mut App) -> Result<Entity<ObservedSync>, Ended> {
        let mut states = rooms.sync()?;
        Ok(Latest::follow(states.get(), async move || states.next().await, cx))
    }

    /// `list` as an entity holding its rows, updated with each batch of
    /// changes. Holds the list, so the core keeps it current, until the
    /// entity is dropped or the list ends.
    pub fn observe_rows<T>(mut list: LiveList<T>, cx: &mut App) -> Entity<ObservedRows<T>>
    where
        T: Clone + Send + Sync + 'static,
    {
        let rows = list.rows().to_vec();
        cx.new(|cx| ObservedRows {
            rows,
            // A batch of changes is applied to the list, then its rows are
            // read whole.
            _listen: keep_current(
                cx,
                async move || {
                    list.next().await?;
                    Some(list.rows().to_vec())
                },
                |observed: &mut ObservedRows<T>, rows| observed.rows = rows,
            ),
        })
    }

    /// `timeline` as an entity holding its load state and its rows, each
    /// converted to an `R` once, as it arrives. Each batch of changes to
    /// the rows is emitted as a [`TimelineChange`] once the rows hold
    /// it, and observers are notified of each new load state. Rows and a
    /// state that are both waiting arrive rows first, as the core
    /// publishes a page. Holds the timeline, so the core keeps it
    /// current, until the entity is dropped.
    pub fn observe_timeline<R>(timeline: Timeline, cx: &mut App) -> Entity<ObservedTimeline<R>>
    where
        R: for<'row> From<&'row TimelineRow> + 'static,
    {
        let mut list = timeline.rows();
        let mut states = timeline.states();
        let rows = list.rows().iter().map(R::from).collect();
        let state = states.get();
        cx.new(|cx| ObservedTimeline {
            timeline,
            rows,
            state,
            _listen: cx.spawn(async move |observed, cx| {
                loop {
                    let arrived = match select(pin!(list.next()), pin!(states.next())).await {
                        Either::Left((batch, _)) => batch.map(Either::Left),
                        Either::Right((state, _)) => state.map(Either::Right),
                    };
                    let Some(arrived) = arrived else {
                        break;
                    };
                    let updated = observed.update(cx, |observed: &mut ObservedTimeline<R>, cx| match arrived {
                        Either::Left(batch) => {
                            let changes = TimelineChange::apply(batch, &mut observed.rows).unwrap_or_else(|| {
                                // A kind of change the core doesn't
                                // send: the rows are taken whole.
                                observed.rows = list.rows().iter().map(R::from).collect();
                                TimelineChange(vec![ListChange::Reset {
                                    count: observed.rows.len(),
                                }])
                            });
                            cx.emit(changes);
                        }
                        Either::Right(state) => {
                            observed.state = state;
                            cx.notify();
                        }
                    });
                    if updated.is_err() {
                        break;
                    }
                }
            }),
        })
    }

    /// The profile of `account` as an entity, updated as the core publishes
    /// it. Stops following once the account is signed out.
    ///
    /// # Errors
    ///
    /// [`Ended`] when the account has already been signed out.
    pub fn observe_profile(account: &Account, cx: &mut App) -> Result<Entity<ObservedProfile>, Ended> {
        let mut profiles = account.profile()?;
        Ok(Latest::follow(profiles.get(), async move || profiles.next().await, cx))
    }

    /// The call of the account whose rooms are `rooms` as an entity, updated
    /// as the core publishes it. Stops following once the account is signed
    /// out.
    pub fn observe_call(rooms: &Rooms, cx: &mut App) -> Entity<ObservedCall> {
        let calls = rooms.calls();
        let mut statuses = calls.status();
        // The status now is ready at once; none is ready only for an
        // account already signed out, which is in no call.
        let status = statuses.next().now_or_never().flatten().unwrap_or(CallStatus::None);
        cx.new(|cx| ObservedCall {
            calls,
            status,
            _listen: keep_current(
                cx,
                async move || statuses.next().await,
                |observed: &mut ObservedCall, status| observed.status = status,
            ),
        })
    }

    /// Leaves the call the signed-in account is in or is joining; see
    /// [`Calls::leave`] for when the future resolves. It resolves at once
    /// when there is no call to leave.
    pub fn leave_call(&self) -> impl Future<Output = ()> + Send + use<> {
        let left = match self.core.session().state().get() {
            SessionState::SignedIn(account) => Some(account.rooms().calls().leave()),
            SessionState::SignedOut(_) => None,
        };
        async move {
            if let Some(left) = left {
                left.await;
            }
        }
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
pub type ObservedSession = Latest<SessionState>;
/// An account's latest sync state.
pub type ObservedSync = Latest<SyncState>;
/// The account's latest profile.
pub type ObservedProfile = Latest<Profile>;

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

/// Spawns the task that keeps `observed` current: it awaits each value `next`
/// yields, hands it to `apply` and notifies its observers. Ends when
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
    cx.spawn(async move |observed, cx| {
        while let Some(value) = next().await {
            let updated = observed.update(cx, |observed, cx| {
                apply(observed, value);
                cx.notify();
            });
            if updated.is_err() {
                break;
            }
        }
    })
}

/// A live list's rows, for views to observe.
pub struct ObservedRows<T> {
    /// The rows after the latest batch of changes.
    rows: Vec<T>,
    /// Holds the list and applies its changes to this entity.
    _listen: Task<()>,
}

impl<T> ObservedRows<T> {
    /// The rows after the latest batch of changes.
    #[must_use]
    pub fn rows(&self) -> &[T] {
        &self.rows
    }
}

/// The account's latest profile, for views to observe.
pub struct ObservedProfile {
    /// What the core last published.
    profile: Profile,
    /// Applies the core's profiles to this entity.
    _listen: Task<()>,
}

impl ObservedProfile {
    /// What the core last published.
    #[must_use]
    pub const fn profile(&self) -> &Profile {
        &self.profile
    }
}

/// The account's call, for views to observe.
pub struct ObservedCall {
    /// Joins and leaves.
    calls: Calls,
    /// What the core last published.
    status: CallStatus,
    /// Applies the core's statuses to this entity.
    _listen: Task<()>,
}

impl ObservedCall {
    /// What the core last published.
    #[must_use]
    pub const fn status(&self) -> &CallStatus {
        &self.status
    }

    /// Joins the call of the voice channel `room`, leaving any other; see
    /// [`Calls::join`].
    pub fn join(&self, room: &RoomId) {
        self.calls.join(room);
    }

    /// Leaves the call; see [`Calls::leave`] for when the task ends.
    pub fn leave(&self, cx: &App) -> Task<()> {
        cx.background_spawn(self.calls.leave())
    }
}

/// A room's rows and how far they have loaded, for views to observe.
pub struct ObservedTimeline {
    /// The room's timeline: held so the core keeps it current.
    timeline: Timeline,
    /// The rows after the latest batch of changes.
    rows: Vec<R>,
    /// What the core last published.
    state: TimelineState,
    /// Apply the core's rows and states to this entity.
    _listen: Task<()>,
}

impl<R> ObservedTimeline<R> {
    /// The rows after the latest batch of changes, oldest first.
    #[must_use]
    pub fn rows(&self) -> &[R] {
        &self.rows
    }

    /// How far the messages have loaded.
    #[must_use]
    pub const fn state(&self) -> &TimelineState {
        &self.state
    }

    /// Asks the core for a page of older messages; see
    /// [`Timeline::load_older`] for when it does nothing.
    pub fn load_older(&self) {
        self.timeline.load_older();
    }

    /// Queues `text` to be sent into the room; see [`Timeline::send`].
    pub fn send(&self, text: &str, cx: &App) -> Task<Result<(), QueueError>> {
        cx.background_spawn(self.timeline.send(text))
    }

    /// Tries `unsent` again; see [`Timeline::send_again`].
    pub fn send_again(&self, unsent: &Unsent, cx: &App) -> Task<Result<(), QueueError>> {
        cx.background_spawn(self.timeline.send_again(unsent))
    }

    /// Takes `unsent` out of the queue; see [`Timeline::delete`].
    pub fn delete(&self, unsent: &Unsent, cx: &App) -> Task<Result<(), QueueError>> {
        cx.background_spawn(self.timeline.delete(unsent))
    }
}

impl<R: 'static> EventEmitter<TimelineChange> for ObservedTimeline<R> {}

/// One batch of changes to a timeline's rows, in the order they apply.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TimelineChange(Vec<ListChange>);

impl TimelineChange {
    /// The changes, in the order they apply.
    #[must_use]
    pub fn changes(&self) -> &[ListChange] {
        &self.0
    }

    /// Makes each change of `batch` to `rows`, in order, and gives them
    /// as a list's changes, rows that arrive one under the other as one
    /// change. `None` at a change that isn't an insert, a remove or a
    /// set inside `rows`, which the core doesn't send; `rows` then holds
    /// the changes before it.
    fn apply<R>(batch: Vec<VectorDiff<TimelineRow>>, rows: &mut Vec<R>) -> Option<Self>
    where
        R: for<'row> From<&'row TimelineRow>,
    {
        let mut changes: Vec<ListChange> = Vec::with_capacity(batch.len());
        for diff in batch {
            let change = apply_diff(diff, rows)?;
            match (changes.last_mut(), change) {
                (
                    Some(ListChange::Insert { index, count }),
                    ListChange::Insert {
                        index: next,
                        count: more,
                    },
                ) if index.checked_add(*count) == Some(next) => {
                    *count = count.saturating_add(more);
                }
                (_, change) => changes.push(change),
            }
        }
        Some(Self(changes))
    }
}

/// Makes the change `diff` to `rows` and gives it as a list's change;
/// `None` for a kind the core doesn't send or a place `rows` doesn't have.
fn apply_diff<R>(diff: VectorDiff<TimelineRow>, rows: &mut Vec<R>) -> Option<ListChange>
where
    R: for<'row> From<&'row TimelineRow>,
{
    if let VectorDiff::Insert { index, value } = diff {
        (index <= rows.len()).then(|| {
            rows.insert(index, R::from(&value));
            ListChange::Insert { index, count: 1 }
        })
    } else if let VectorDiff::Remove { index } = diff {
        (index < rows.len()).then(|| {
            rows.remove(index);
            ListChange::Remove { index }
        })
    } else if let VectorDiff::Set { index, value } = diff {
        let row = rows.get_mut(index)?;
        *row = R::from(&value);
        Some(ListChange::Set { index })
    } else {
        None
    }
}

#[cfg(test)]
mod unit_tests {
    use chrono::NaiveDate;

    use super::*;

    /// A core row, as a list holds it in these tests.
    #[derive(Debug, PartialEq, Eq)]
    struct Held(TimelineRow);

    impl From<&TimelineRow> for Held {
        fn from(row: &TimelineRow) -> Self {
            Self(row.clone())
        }
    }

    /// The day label's row for the `day`th of January 2026.
    fn day(day: u32) -> TimelineRow {
        TimelineRow::Day(NaiveDate::from_ymd_opt(2026, 1, day).unwrap().into())
    }

    /// `days` of January 2026 as the rows a list holds.
    fn held(days: &[u32]) -> Vec<Held> {
        days.iter().map(|&number| Held(day(number))).collect()
    }

    #[test]
    fn a_batch_changes_the_rows_in_order() {
        let mut rows = held(&[1, 2]);
        let batch = vec![
            VectorDiff::Insert {
                index: 1,
                value: day(5),
            },
            VectorDiff::Set {
                index: 0,
                value: day(7),
            },
            VectorDiff::Remove { index: 2 },
        ];

        let changes = TimelineChange::apply(batch, &mut rows);

        assert_eq!(rows, held(&[7, 5]));
        assert_eq!(
            changes,
            Some(TimelineChange(vec![
                ListChange::Insert { index: 1, count: 1 },
                ListChange::Set { index: 0 },
                ListChange::Remove { index: 2 },
            ]))
        );
    }

    #[test]
    fn rows_arriving_one_under_the_other_are_one_change() {
        let mut rows = held(&[9]);
        let insert = |index, number| VectorDiff::Insert {
            index,
            value: day(number),
        };
        let batch = vec![insert(0, 1), insert(1, 2), insert(2, 3), insert(0, 4)];

        let changes = TimelineChange::apply(batch, &mut rows);

        assert_eq!(rows, held(&[4, 1, 2, 3, 9]));
        assert_eq!(
            changes,
            Some(TimelineChange(vec![
                ListChange::Insert { index: 0, count: 3 },
                ListChange::Insert { index: 0, count: 1 },
            ]))
        );
    }

    #[test]
    fn a_change_the_core_doesnt_send_is_no_list_change() {
        let mut rows = held(&[1]);
        assert_eq!(TimelineChange::apply(vec![VectorDiff::Clear], &mut rows), None);
        assert_eq!(
            TimelineChange::apply(vec![VectorDiff::Remove { index: 4 }], &mut rows),
            None
        );
    }
}
