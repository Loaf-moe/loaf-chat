//! The account's sync for as long as it is signed in: started and stopped by
//! the session, restarted when it ends on its own, and the state it reports.

use alloc::sync::{Arc, Weak};
use core::fmt::Display;
use core::ops::ControlFlow;
use core::time::Duration;
use std::sync::{Mutex, MutexGuard, PoisonError};

use eyeball::SharedObservable;
use tokio::sync::Mutex as AsyncMutex;
use tokio::task::JoinHandle;
use tokio::time::sleep;

use super::sdk::{AccountSync, SlidingSyncCheck, SyncChange, SyncRun};
use super::sync::{Observed, RequiredFeature, SyncState, SyncStates};
use crate::core::CoreRuntime;
use crate::retry::next_retry;
use crate::session::{MatrixClient, UserId};

/// The sync couldn't be set up on the account's store.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("couldn't set up sync: {message}")]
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

/// The signed-in account's sync and the state it reports.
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

impl RoomsService {
    /// The sync for `client`, signed in as `user`, not yet started. Reads
    /// whether a sync has finished on this device before, and starts
    /// following the sync's changes.
    ///
    /// # Errors
    ///
    /// The store wouldn't give the sync what it keeps there.
    pub(crate) async fn new(
        client: &MatrixClient,
        user: &UserId,
        runtime: &Arc<CoreRuntime>,
    ) -> Result<Arc<Self>, SyncSetupError> {
        let sync = AccountSync::new(client).await?;
        let finished_before = sync.is_first_sync_finished().await?;
        let server = user.server_name().to_owned();
        let arrived = sync.arrived();
        let observed = Observed {
            finished_before,
            expected: sync.expected(arrived),
            arrived,
            running: true,
        };
        let service = Arc::new(Self {
            runtime: Arc::clone(runtime),
            state: SharedObservable::new(SyncState::after(&observed, &server)),
            sync,
            server,
            support: Mutex::new(Support::Unchecked),
            finished_before: AsyncMutex::new(finished_before),
            control: AsyncMutex::new(Control::default()),
            watcher: Mutex::new(None),
        });
        let weak = Arc::downgrade(&service);
        let watcher = runtime.spawn(service.sync.watch(move |change| {
            let weak = Weak::clone(&weak);
            async move {
                let Some(service) = weak.upgrade() else {
                    return ControlFlow::Break(());
                };
                service.follow(change).await;
                ControlFlow::Continue(())
            }
        }));
        *lock(&service.watcher) = Some(watcher);
        Ok(service)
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
        self.publish().await;
    }

    /// Stops syncing and waits until it has stopped, so the store can close.
    /// A stop asked for isn't reported as the server being out of reach.
    pub(crate) async fn stop(&self) {
        let mut control = self.control.lock().await;
        control.wanted = false;
        control.restart_delay = None;
        for task in [control.checking.take(), control.restarting.take()]
            .into_iter()
            .flatten()
        {
            task.abort();
        }
        self.sync.stop().await;
        self.publish().await;
    }

    /// Starts the sync if the server has sliding sync, asking it first when
    /// that isn't known.
    async fn start_if_supported(self: &Arc<Self>, control: &mut Control) {
        let support = *lock(&self.support);
        match support {
            Support::Supported => self.sync.start().await,
            Support::Unsupported => {}
            Support::Unchecked | Support::Unanswered => match self.sync.cached_sliding_sync().await {
                Some(has_sliding_sync) => {
                    self.set_support(has_sliding_sync);
                    if has_sliding_sync {
                        self.sync.start().await;
                    }
                }
                None if control.checking.is_none() => {
                    let check = check_sliding_sync(Arc::downgrade(self), self.sync.sliding_sync_check());
                    control.checking = Some(self.runtime.spawn(check));
                }
                None => {}
            },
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

    /// The server answered whether it has sliding sync: records it, and
    /// starts the sync if it has and the session still wants it.
    async fn finish_sliding_sync_check(&self, has_sliding_sync: bool) {
        let mut control = self.control.lock().await;
        control.checking = None;
        self.set_support(has_sliding_sync);
        if has_sliding_sync && control.wanted {
            self.sync.start().await;
        }
        self.publish().await;
    }

    /// Acts on one change to the sync: a sync that ended on its own is
    /// restarted after a wait, an answer resets that wait, and every change
    /// publishes the state it leads to.
    async fn follow(self: &Arc<Self>, change: SyncChange) {
        match change {
            SyncChange::Run(SyncRun::Ended { cause }) => {
                tracing::warn!(?cause, "the sync stopped on its own; restarting it");
                self.schedule_restart().await;
            }
            SyncChange::Synced => self.control.lock().await.restart_delay = None,
            SyncChange::Run(_) | SyncChange::Counted => {}
        }
        self.publish().await;
    }

    /// Restarts the sync after the next doubling wait, unless a restart is
    /// already due or the session stopped it.
    async fn schedule_restart(self: &Arc<Self>) {
        let mut control = self.control.lock().await;
        if !control.wanted || control.restarting.is_some() {
            return;
        }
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
        if control.wanted && matches!(self.sync.run(), SyncRun::Ended { cause: _ }) {
            self.sync.start().await;
        }
        self.publish().await;
    }

    /// Derives the state from what the sync reports now and publishes it.
    /// The first time it is `Ready` on this device, keeps that with the
    /// store, so later starts are `Ready` at once.
    async fn publish(&self) {
        let mut finished_before = self.finished_before.lock().await;
        let support = *lock(&self.support);
        let state = if support == Support::Unsupported {
            SyncState::Unsupported {
                server: self.server.clone(),
                feature: RequiredFeature::SimplifiedSlidingSync,
            }
        } else {
            let arrived = self.sync.arrived();
            let observed = Observed {
                finished_before: *finished_before,
                expected: self.sync.expected(arrived),
                arrived,
                running: !self.sync.run().is_down() && support != Support::Unanswered,
            };
            let state = SyncState::after(&observed, &self.server);
            if state.finishes_first_sync(&observed) {
                match self.sync.mark_first_sync_finished().await {
                    Ok(()) => *finished_before = true,
                    Err(error) => tracing::warn!(%error, "couldn't keep that the first sync finished"),
                }
            }
            state
        };
        self.state.set_if_not_eq(state);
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
                *lock(&service.support) = Support::Unanswered;
                service.publish().await;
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
