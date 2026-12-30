//! This device's membership in a call at the homeserver: sent, kept from
//! running out, and taken back, with the delayed leave that takes it back
//! should the app die.

use core::time::Duration;

use futures_util::FutureExt as _;
use futures_util::future::BoxFuture;
use tokio::time::{Instant, Interval, MissedTickBehavior, interval};

use super::CallError;
use super::backends::Backend;
use super::run::CallRun;

/// How long a call membership lasts unless it is extended.
pub(crate) const MEMBERSHIP_LIFETIME: Duration = Duration::from_hours(4);

/// How long before it runs out a membership is extended: time to try again
/// while the homeserver can't be reached.
const EXTENSION_MARGIN: Duration = Duration::from_mins(10);

/// How long after it is scheduled, or put off again, a delayed leave is
/// sent.
pub(crate) const LEAVE_DELAY: Duration = Duration::from_secs(8);

/// How often the delayed leave is put off while in the call.
const LEAVE_RESTART: Duration = Duration::from_secs(5);

/// A leave the homeserver sends by itself once its delay runs out
/// (MSC4140).
pub(crate) struct DelayedLeave {
    /// The homeserver's id for it.
    pub delay_id: String,
}

/// Why a delayed leave couldn't be put off or cancelled.
#[derive(Debug, thiserror::Error)]
pub(crate) enum DelayError {
    /// The homeserver holds it no more: it has sent it.
    #[error("the homeserver has already sent the delayed leave")]
    Sent,
    /// The homeserver couldn't be reached or refused.
    #[error(transparent)]
    Failed(#[from] CallError),
}

/// What a homeserver is asked about this device's membership in one call.
/// Each request is given up on after the SDK's short retry.
pub(crate) trait MembershipRequests: Clone + Send + Sync + 'static {
    /// Puts this device in the call for everyone to see, on `backend`, for
    /// [`MEMBERSHIP_LIFETIME`]. Takes the place of any membership this
    /// device has there.
    ///
    /// # Errors
    ///
    /// [`CallError::MembershipRefused`] when the homeserver refuses it;
    /// otherwise it couldn't be reached.
    fn send_membership(&self, backend: &Backend) -> impl Future<Output = Result<(), CallError>> + Send;

    /// Makes this device's membership on `backend` last `lifetimes` times
    /// [`MEMBERSHIP_LIFETIME`] from when the device joined.
    ///
    /// # Errors
    ///
    /// As [`Self::send_membership`].
    fn extend_membership(
        &self,
        backend: &Backend,
        lifetimes: u32,
    ) -> impl Future<Output = Result<(), CallError>> + Send;

    /// Takes this device out of the call for everyone to see.
    ///
    /// # Errors
    ///
    /// The homeserver couldn't be reached or refused.
    fn take_membership_back(&self) -> impl Future<Output = Result<(), CallError>> + Send;

    /// Schedules this device's leave [`LEAVE_DELAY`] from now (MSC4140).
    /// `None` when the homeserver has no delayed events (logged).
    ///
    /// # Errors
    ///
    /// The homeserver couldn't be reached, or was still failing or limiting
    /// the rate of requests on the last try. It may hold the leave all the
    /// same.
    fn schedule_leave(&self) -> impl Future<Output = Result<Option<DelayedLeave>, CallError>> + Send;

    /// Puts `leave` off until [`LEAVE_DELAY`] from now.
    ///
    /// # Errors
    ///
    /// The homeserver holds it no more, couldn't be reached or refused.
    fn restart_leave(&self, leave: &DelayedLeave) -> impl Future<Output = Result<(), DelayError>> + Send;

    /// Cancels `leave`; one the homeserver has already sent needs none.
    ///
    /// # Errors
    ///
    /// The homeserver couldn't be reached or refused.
    fn cancel_leave(&self, leave: &DelayedLeave) -> impl Future<Output = Result<(), CallError>> + Send;
}

/// This device's membership in one call, asked of `H`.
pub(crate) struct Membership<H> {
    /// The call's homeserver.
    homeserver: H,
    /// Tells a later call in the room how long this one's delayed leave
    /// may still come.
    run: CallRun,
    /// The membership others may see; `None` until it is being sent.
    sent: Option<SentMembership>,
    /// The leave the homeserver sends by itself.
    leave: ScheduledLeave,
    /// Ticks each time the delayed leave is to be put off.
    restarts: Interval,
}

/// A membership the homeserver has, or was being sent.
struct SentMembership {
    /// When it was sent.
    since: Instant,
    /// How many times [`MEMBERSHIP_LIFETIME`] it lasts.
    lifetimes: u32,
}

/// How this device's delayed leave stands at the homeserver.
enum ScheduledLeave {
    /// There is none: it wasn't asked for, or the homeserver has no delayed
    /// events.
    None,
    /// It is being scheduled. The request is kept here, so it goes to its
    /// end and its answer's id isn't lost, whatever stops waiting for it.
    Scheduling(BoxFuture<'static, Result<Option<DelayedLeave>, CallError>>),
    /// The homeserver holds it.
    Held(DelayedLeave),
    /// The homeserver sent it while this device was in the call, and the
    /// membership and a new one are yet to follow.
    Sent,
    /// The homeserver sent it, the membership has followed, and a new one is
    /// yet to be scheduled.
    Missing,
}

impl SentMembership {
    /// A membership sent now, for one lifetime.
    fn new() -> Self {
        Self {
            since: Instant::now(),
            lifetimes: 1,
        }
    }

    /// Whether it runs out within [`EXTENSION_MARGIN`].
    fn is_running_out(&self) -> bool {
        let lasts = MEMBERSHIP_LIFETIME.saturating_mul(self.lifetimes);
        self.since.elapsed() >= lasts.saturating_sub(EXTENSION_MARGIN)
    }
}

impl<H: MembershipRequests> Membership<H> {
    /// No membership yet in the call `homeserver` is asked about, which
    /// `run` runs.
    ///
    /// # Requires
    ///
    /// A tokio runtime is current; it panics without one.
    pub(crate) fn new(homeserver: H, run: CallRun) -> Self {
        let mut restarts = interval(LEAVE_RESTART);
        restarts.set_missed_tick_behavior(MissedTickBehavior::Delay);
        Self {
            homeserver,
            run,
            sent: None,
            leave: ScheduledLeave::None,
            restarts,
        }
    }

    /// Schedules the delayed leave, then shows this device in the call, on
    /// `backend`. In this order, a homeserver without delayed events that
    /// takes the delayed leave for one to send now has it put right by the
    /// membership.
    ///
    /// # Errors
    ///
    /// The delayed leave got no usable answer, or the membership wasn't
    /// taken.
    pub(crate) async fn announce(&mut self, backend: &Backend) -> Result<(), CallError> {
        self.start_scheduling();
        self.finish_scheduling().await?;
        self.sent = Some(SentMembership::new());
        self.homeserver.send_membership(backend).await
    }

    /// Keeps this device in the call, on `backend`, until the homeserver
    /// refuses its membership, and returns that refusal: puts the delayed
    /// leave off every [`LEAVE_RESTART`], sends the membership and a new
    /// delayed leave when the homeserver has sent the old one, and extends
    /// the membership before it runs out. What fails any other way is logged
    /// and tried again [`LEAVE_RESTART`] later.
    pub(crate) async fn keep(&mut self, backend: &Backend) -> CallError {
        loop {
            self.restarts.tick().await;
            if let Err(refused) = self.keep_once(backend).await {
                return refused;
            }
        }
    }

    /// Does once what [`Self::keep`] does every [`LEAVE_RESTART`].
    ///
    /// # Errors
    ///
    /// The homeserver refused the membership.
    async fn keep_once(&mut self, backend: &Backend) -> Result<(), CallError> {
        self.put_leave_off().await;
        self.send_again_if_left(backend).await?;
        self.schedule_if_missing().await;
        self.extend_if_running_out(backend).await
    }

    /// Takes this device out of the call for everyone to see, if it may be
    /// in it, then cancels the delayed leave. One that isn't cancelled
    /// (logged) is left to be sent.
    pub(crate) async fn withdraw(mut self) {
        // The delayed leave may have been put off until just now.
        self.run.renew_expected_leave(LEAVE_DELAY);
        if self.take_sent_membership_back().await.is_err() {
            return;
        }
        if let Err(error) = self.finish_scheduling().await {
            tracing::warn!(%error, "the homeserver may hold a delayed leave of this call");
        }
        self.cancel_held_leave().await;
    }

    /// Takes the membership back when one was sent.
    ///
    /// # Errors
    ///
    /// The homeserver didn't take it back (logged).
    async fn take_sent_membership_back(&mut self) -> Result<(), CallError> {
        if self.sent.is_none() {
            return Ok(());
        }
        let taken = self.homeserver.take_membership_back().await;
        if let Err(error) = &taken {
            tracing::warn!(%error, "couldn't take the call membership back");
        }
        taken
    }

    /// Cancels the delayed leave the homeserver holds, if it holds one. One
    /// that isn't cancelled (logged) is left to be sent.
    async fn cancel_held_leave(&mut self) {
        let ScheduledLeave::Held(leave) = &self.leave else {
            return;
        };
        match self.homeserver.cancel_leave(leave).await {
            Ok(()) => self.run.expect_no_leave(),
            Err(error) => tracing::warn!(%error, "couldn't cancel the delayed leave"),
        }
    }

    /// Starts scheduling a delayed leave, which [`Self::finish_scheduling`]
    /// carries on.
    fn start_scheduling(&mut self) {
        self.run.expect_leave_within(LEAVE_DELAY);
        let homeserver = self.homeserver.clone();
        self.leave = ScheduledLeave::Scheduling(async move { homeserver.schedule_leave().await }.boxed());
    }

    /// Waits for the answer to the delayed leave being scheduled, if one
    /// is.
    ///
    /// # Errors
    ///
    /// The homeserver gave no usable answer. It may hold the leave all the
    /// same.
    async fn finish_scheduling(&mut self) -> Result<(), CallError> {
        let ScheduledLeave::Scheduling(scheduling) = &mut self.leave else {
            return Ok(());
        };
        let scheduled = scheduling.await;
        self.leave = ScheduledLeave::None;
        self.restarts.reset();
        if matches!(scheduled, Ok(None)) {
            self.run.expect_no_leave();
        } else {
            self.run.expect_leave_within(LEAVE_DELAY);
        }
        if let Some(leave) = scheduled? {
            self.leave = ScheduledLeave::Held(leave);
        }
        Ok(())
    }

    /// Puts the delayed leave the homeserver holds, if any, off again.
    async fn put_leave_off(&mut self) {
        let ScheduledLeave::Held(leave) = &self.leave else {
            return;
        };
        match self.homeserver.restart_leave(leave).await {
            Ok(()) => {}
            Err(DelayError::Sent) => {
                tracing::info!("the homeserver took this device out of the call; joining again");
                self.run.expect_no_leave();
                self.leave = ScheduledLeave::Sent;
            }
            Err(DelayError::Failed(error)) => tracing::warn!(%error, "couldn't put the delayed leave off"),
        }
    }

    /// Sends the membership again when the homeserver has sent the delayed
    /// leave.
    ///
    /// # Errors
    ///
    /// The homeserver refused it. Any other failure is logged.
    async fn send_again_if_left(&mut self, backend: &Backend) -> Result<(), CallError> {
        if !matches!(self.leave, ScheduledLeave::Sent) {
            return Ok(());
        }
        match self.homeserver.send_membership(backend).await {
            Ok(()) => {
                self.sent = Some(SentMembership::new());
                self.leave = ScheduledLeave::Missing;
            }
            Err(error) => pass_refusal(error, "couldn't send the call membership again")?,
        }
        Ok(())
    }

    /// Schedules a new delayed leave when the membership has none to go
    /// with it.
    async fn schedule_if_missing(&mut self) {
        if !matches!(self.leave, ScheduledLeave::Missing) {
            return;
        }
        self.start_scheduling();
        if let Err(error) = self.finish_scheduling().await {
            tracing::warn!(%error, "couldn't schedule the delayed leave again");
            self.leave = ScheduledLeave::Missing;
        }
    }

    /// Extends the membership by a lifetime when it is about to run out.
    ///
    /// # Errors
    ///
    /// The homeserver refused it. Any other failure is logged.
    async fn extend_if_running_out(&mut self, backend: &Backend) -> Result<(), CallError> {
        let Some(sent) = self.sent.as_mut().filter(|sent| sent.is_running_out()) else {
            return Ok(());
        };
        let lifetimes = sent.lifetimes.saturating_add(1);
        match self.homeserver.extend_membership(backend, lifetimes).await {
            Ok(()) => sent.lifetimes = lifetimes,
            Err(error) => pass_refusal(error, "couldn't extend the call membership")?,
        }
        Ok(())
    }
}

/// Passes `error`, from sending the membership, on when the homeserver
/// refused it, and logs any other as `failure`.
///
/// # Errors
///
/// `error`, when it is [`CallError::MembershipRefused`].
fn pass_refusal(error: CallError, failure: &str) -> Result<(), CallError> {
    if matches!(
        error,
        CallError::MembershipRefused {
            server: _,
            code: _,
            text: _,
        }
    ) {
        return Err(error);
    }
    tracing::warn!(%error, "{failure}");
    Ok(())
}

#[cfg(test)]
mod unit_tests {
    use alloc::sync::Arc;
    use core::future::ready;
    use std::sync::{Mutex, MutexGuard};

    use futures_util::future::join;
    use tokio::sync::Semaphore;
    use tokio::time::{sleep, timeout};

    use super::*;
    use crate::calls::run::CallEnd;

    /// A homeserver that takes every request at once and records it.
    #[derive(Clone)]
    struct FakeHomeserver {
        /// What it was asked, and how it answers.
        traffic: Arc<Mutex<Traffic>>,
        /// A permit answers one request to schedule a leave; closed, they
        /// are all answered.
        schedules: Arc<Semaphore>,
    }

    /// What a [`FakeHomeserver`] was asked, and how it answers.
    struct Traffic {
        /// When the homeserver was made.
        start: Instant,
        /// Each request, by how many seconds after `start` it came.
        requests: Vec<(u64, Asked)>,
        /// How many delayed leaves it was asked for.
        scheduled: usize,
        /// The delayed leaves it holds.
        held: Vec<String>,
        /// Whether it has delayed events.
        has_delayed_events: bool,
        /// The requests it fails, once each, and what with.
        failures: Vec<(Asked, CallError)>,
    }

    /// A request a [`FakeHomeserver`] was sent.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Asked {
        /// Send the membership.
        Send,
        /// Make the membership last this many lifetimes.
        Extend(u32),
        /// Take the membership back.
        TakeBack,
        /// Schedule a delayed leave.
        Schedule,
        /// Put a delayed leave off.
        Restart,
        /// Cancel a delayed leave.
        Cancel,
    }

    impl FakeHomeserver {
        /// A homeserver with delayed events that was asked nothing yet.
        fn new() -> Self {
            let schedules = Semaphore::new(0);
            schedules.close();
            Self {
                traffic: Arc::new(Mutex::new(Traffic {
                    start: Instant::now(),
                    requests: Vec::new(),
                    scheduled: 0,
                    held: Vec::new(),
                    has_delayed_events: true,
                    failures: Vec::new(),
                })),
                schedules: Arc::new(schedules),
            }
        }

        fn traffic(&self) -> MutexGuard<'_, Traffic> {
            self.traffic.lock().unwrap()
        }

        /// Records `asked`, and fails it when a test said so.
        fn take(&self, asked: Asked) -> Result<(), CallError> {
            let mut traffic = self.traffic();
            let at = traffic.start.elapsed().as_secs();
            traffic.requests.push((at, asked));
            let Some(index) = traffic.failures.iter().position(|(failing, _)| *failing == asked) else {
                return Ok(());
            };
            Err(traffic.failures.remove(index).1)
        }

        /// Fails the next request like `asked` with `error`.
        fn fail_next(&self, asked: Asked, error: CallError) {
            self.traffic().failures.push((asked, error));
        }

        /// When each request like `asked` came, in seconds.
        fn times_of(&self, asked: Asked) -> Vec<u64> {
            let traffic = self.traffic();
            let times = traffic.requests.iter().filter(|(_, request)| *request == asked);
            times.map(|(at, _)| *at).collect()
        }
    }

    impl MembershipRequests for FakeHomeserver {
        fn send_membership(&self, _backend: &Backend) -> impl Future<Output = Result<(), CallError>> {
            ready(self.take(Asked::Send))
        }

        fn extend_membership(&self, _backend: &Backend, lifetimes: u32) -> impl Future<Output = Result<(), CallError>> {
            ready(self.take(Asked::Extend(lifetimes)))
        }

        fn take_membership_back(&self) -> impl Future<Output = Result<(), CallError>> {
            ready(self.take(Asked::TakeBack))
        }

        async fn schedule_leave(&self) -> Result<Option<DelayedLeave>, CallError> {
            let taken = self.take(Asked::Schedule);
            if let Ok(permit) = self.schedules.acquire().await {
                permit.forget();
            }
            taken?;
            let mut traffic = self.traffic();
            if !traffic.has_delayed_events {
                return Ok(None);
            }
            traffic.scheduled = traffic.scheduled.saturating_add(1);
            let delay_id = traffic.scheduled.to_string();
            traffic.held.push(delay_id.clone());
            Ok(Some(DelayedLeave { delay_id }))
        }

        fn restart_leave(&self, leave: &DelayedLeave) -> impl Future<Output = Result<(), DelayError>> {
            let taken = self.take(Asked::Restart).map_err(DelayError::from);
            let is_held = self.traffic().held.contains(&leave.delay_id);
            ready(taken.and(if is_held { Ok(()) } else { Err(DelayError::Sent) }))
        }

        fn cancel_leave(&self, leave: &DelayedLeave) -> impl Future<Output = Result<(), CallError>> {
            let taken = self.take(Asked::Cancel);
            if taken.is_ok() {
                self.traffic().held.retain(|held| *held != leave.delay_id);
            }
            ready(taken)
        }
    }

    /// The homeserver gave no answer.
    fn unreachable() -> CallError {
        CallError::HomeserverUnreachable { server: "x".to_owned() }
    }

    /// The homeserver refused the membership.
    fn refused() -> CallError {
        CallError::MembershipRefused {
            server: "x".to_owned(),
            code: "M_FORBIDDEN".to_owned(),
            text: "not in the room".to_owned(),
        }
    }

    /// The backend the membership names.
    fn backend() -> Backend {
        Backend::try_from("https://livekit.example.org").unwrap()
    }

    /// This device's membership at `homeserver`, just announced, and the
    /// end of its call.
    async fn announced_on(homeserver: &FakeHomeserver) -> (Membership<FakeHomeserver>, CallEnd) {
        let (run, end) = CallRun::new();
        let mut membership = Membership::new(homeserver.clone(), run);
        membership.announce(&backend()).await.unwrap();
        (membership, end)
    }

    /// Keeps `membership` for `time`.
    async fn keep_for(membership: &mut Membership<FakeHomeserver>, time: Duration) {
        timeout(time, membership.keep(&backend())).await.unwrap_err();
    }

    #[tokio::test(start_paused = true)]
    async fn the_scheduled_leave_is_put_off_while_in_the_call() {
        let homeserver = FakeHomeserver::new();
        let (mut membership, _end) = announced_on(&homeserver).await;

        keep_for(&mut membership, Duration::from_secs(16)).await;

        assert_eq!(homeserver.times_of(Asked::Restart), [5, 10, 15]);
        assert_eq!(homeserver.times_of(Asked::Send), [0]);
        assert_eq!(homeserver.times_of(Asked::Schedule), [0]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_leave_the_homeserver_already_sent_is_undone() {
        let homeserver = FakeHomeserver::new();
        let (mut membership, _end) = announced_on(&homeserver).await;
        homeserver.traffic().held.clear();

        keep_for(&mut membership, Duration::from_secs(11)).await;

        assert_eq!(homeserver.times_of(Asked::Send), [0, 5]);
        assert_eq!(homeserver.times_of(Asked::Schedule), [0, 5]);
        // The new one is put off from there on.
        assert_eq!(homeserver.times_of(Asked::Restart), [5, 10]);
        assert_eq!(homeserver.traffic().held, ["2"]);
    }

    #[tokio::test(start_paused = true)]
    async fn what_fails_to_undo_a_sent_leave_is_tried_again() {
        for (failure, sends, schedules) in [
            (Asked::Send, [0, 5, 10].as_slice(), [0, 10].as_slice()),
            (Asked::Schedule, &[0, 5], &[0, 5, 10]),
        ] {
            let homeserver = FakeHomeserver::new();
            let (mut membership, _end) = announced_on(&homeserver).await;
            homeserver.traffic().held.clear();
            homeserver.fail_next(failure, unreachable());

            keep_for(&mut membership, Duration::from_secs(16)).await;

            assert_eq!(homeserver.times_of(Asked::Send), sends, "{failure:?}");
            assert_eq!(homeserver.times_of(Asked::Schedule), schedules, "{failure:?}");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_leave_that_couldnt_be_put_off_is_put_off_next_time() {
        let homeserver = FakeHomeserver::new();
        let (mut membership, _end) = announced_on(&homeserver).await;
        homeserver.fail_next(Asked::Restart, unreachable());

        keep_for(&mut membership, Duration::from_secs(11)).await;

        assert_eq!(homeserver.times_of(Asked::Restart), [5, 10]);
        assert_eq!(homeserver.times_of(Asked::Send), [0]);
    }

    #[tokio::test(start_paused = true)]
    async fn the_membership_is_sent_again_before_it_runs_out() {
        let homeserver = FakeHomeserver::new();
        let (mut membership, _end) = announced_on(&homeserver).await;
        // One that fails is tried again in time.
        homeserver.fail_next(Asked::Extend(2), unreachable());

        keep_for(&mut membership, MEMBERSHIP_LIFETIME * 2).await;

        let twice = homeserver.times_of(Asked::Extend(2));
        assert_eq!(twice.len(), 2);
        assert!(twice[1] < 14_400, "sent at {twice:?}");
        let thrice = homeserver.times_of(Asked::Extend(3));
        assert_eq!(thrice.len(), 1);
        assert!((14_400..28_800).contains(&thrice[0]), "sent at {thrice:?}");
    }

    #[tokio::test(start_paused = true)]
    async fn a_membership_refused_after_a_sent_leave_ends_the_call() {
        let homeserver = FakeHomeserver::new();
        let (mut membership, _end) = announced_on(&homeserver).await;
        homeserver.traffic().held.clear();
        homeserver.fail_next(Asked::Send, refused());

        let kept = timeout(Duration::from_secs(6), membership.keep(&backend())).await;

        let error: CallError = kept.unwrap();
        assert_eq!(error, refused());
        // No delayed leave follows a membership that wasn't taken.
        assert_eq!(homeserver.times_of(Asked::Schedule), [0]);
    }

    #[tokio::test(start_paused = true)]
    async fn an_extension_refused_ends_the_call() {
        let homeserver = FakeHomeserver::new();
        let (mut membership, _end) = announced_on(&homeserver).await;
        homeserver.fail_next(Asked::Extend(2), refused());

        let kept = timeout(MEMBERSHIP_LIFETIME, membership.keep(&backend())).await;

        let error: CallError = kept.unwrap();
        assert_eq!(error, refused());
    }

    #[tokio::test(start_paused = true)]
    async fn a_membership_without_a_delayed_leave_is_still_extended() {
        let homeserver = FakeHomeserver::new();
        homeserver.traffic().has_delayed_events = false;
        let (mut membership, _end) = announced_on(&homeserver).await;

        keep_for(&mut membership, MEMBERSHIP_LIFETIME).await;

        assert_eq!(homeserver.times_of(Asked::Extend(2)).len(), 1);
        assert_eq!(homeserver.times_of(Asked::Restart), Vec::<u64>::new());
    }

    #[tokio::test(start_paused = true)]
    async fn leaving_while_a_new_delayed_leave_is_scheduled_cancels_it() {
        let mut homeserver = FakeHomeserver::new();
        let (mut membership, mut end) = announced_on(&homeserver).await;
        homeserver.traffic().held.clear();
        homeserver.schedules = Arc::new(Semaphore::new(0));
        membership.homeserver = homeserver.clone();
        keep_for(&mut membership, Duration::from_secs(6)).await;
        assert_eq!(homeserver.times_of(Asked::Schedule), [0, 5]);

        homeserver.schedules.add_permits(1);
        membership.withdraw().await;

        assert_eq!(homeserver.times_of(Asked::TakeBack), [6]);
        assert_eq!(homeserver.times_of(Asked::Cancel), [6]);
        assert_eq!(homeserver.traffic().held, Vec::<String>::new());
        let left = Instant::now();
        end.wait_until_settled().await;
        assert_eq!(left.elapsed(), Duration::ZERO);
    }

    #[tokio::test(start_paused = true)]
    async fn a_schedule_that_fails_after_leaving_may_still_have_been_taken() {
        let mut homeserver = FakeHomeserver::new();
        homeserver.schedules = Arc::new(Semaphore::new(0));
        homeserver.fail_next(Asked::Schedule, unreachable());
        let (run, mut end) = CallRun::new();
        let mut membership = Membership::new(homeserver.clone(), run);
        timeout(Duration::from_secs(1), membership.announce(&backend()))
            .await
            .unwrap_err();

        let answer_late = async {
            sleep(Duration::from_secs(3)).await;
            homeserver.schedules.add_permits(1);
        };
        join(membership.withdraw(), answer_late).await;

        let failed = Instant::now();
        end.wait_until_settled().await;
        assert_eq!(failed.elapsed(), LEAVE_DELAY);
    }

    #[tokio::test(start_paused = true)]
    async fn a_membership_that_isnt_taken_back_keeps_its_delayed_leave() {
        let homeserver = FakeHomeserver::new();
        let (membership, mut end) = announced_on(&homeserver).await;
        homeserver.fail_next(Asked::TakeBack, unreachable());

        membership.withdraw().await;

        assert_eq!(homeserver.times_of(Asked::TakeBack), [0]);
        assert_eq!(homeserver.times_of(Asked::Cancel), Vec::<u64>::new());
        assert_eq!(homeserver.traffic().held, ["1"]);
        let left = Instant::now();
        end.wait_until_settled().await;
        assert_eq!(left.elapsed(), LEAVE_DELAY);
    }

    #[tokio::test(start_paused = true)]
    async fn an_uncancelled_leave_may_come_until_its_last_delay_is_over() {
        let homeserver = FakeHomeserver::new();
        let (mut membership, mut end) = announced_on(&homeserver).await;
        keep_for(&mut membership, Duration::from_secs(16)).await;
        homeserver.fail_next(Asked::Cancel, unreachable());

        membership.withdraw().await;

        let left = Instant::now();
        end.wait_until_settled().await;
        assert_eq!(left.elapsed(), LEAVE_DELAY);
    }
}
