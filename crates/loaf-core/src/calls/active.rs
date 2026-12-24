//! The account's call while it is signed in: joining, leaving, and the one
//! task each call runs in from its join until the homeserver has its leave.

use alloc::sync::Arc;
use core::convert::Infallible;
use core::future::pending;
use core::pin::pin;
use core::time::Duration;
use std::sync::{Mutex, MutexGuard, PoisonError};

use futures_util::future::{join, join_all};
use tokio::select;
use tokio::sync::watch;
use tokio::time::{Instant, sleep_until};

use super::backends::{Backend, backends_to_connect, host_with_port};
use super::sdk::{CallRoom, DelayedLeave, LEAVE_DELAY};
use super::{Call, CallConnection, CallError, CallStatus, CallStatuses};
use crate::core::CoreRuntime;
use crate::ports::media_engine::{MediaConnection, MediaEngine, MediaError};
use crate::rooms::RoomId;
use crate::session::MatrixClient;

/// The signed-in account's call: the one it is in, and joining and
/// leaving. Dropping it leaves the call.
pub(crate) struct CallsService {
    /// Where each call's task runs.
    runtime: Arc<CoreRuntime>,
    /// The account's client.
    client: MatrixClient,
    /// Carries each call's media.
    media: Arc<dyn MediaEngine>,
    /// The status the apps observe.
    status: watch::Sender<CallStatus>,
    /// The calls whose tasks may still run.
    calls: Mutex<RunningCalls>,
}

/// The calls whose tasks may still run.
#[derive(Default)]
struct RunningCalls {
    /// The call joined last, until it is left.
    joined: Option<JoinedCall>,
    /// The calls left that a call joined in the same room may have to wait
    /// for.
    leaving: Vec<LeavingCall>,
}

/// A call the account hasn't left.
struct JoinedCall {
    /// Keeps the call's task in the call.
    hold: Hold,
    /// The call, once `hold` is let go of.
    leaving: LeavingCall,
}

/// A call the account has left.
struct LeavingCall {
    /// The room whose call it is.
    room: RoomId,
    /// The end of the call's task.
    end: CallEnd,
}

impl RunningCalls {
    /// Tells the task of the joined call, if any, to leave it.
    fn leave(&mut self) {
        self.leaving.retain(|call| !call.end.is_settled());
        if let Some(JoinedCall { hold, leaving }) = self.joined.take() {
            drop(hold);
            self.leaving.push(leaving);
        }
    }

    /// The ends of the calls being left in `room`.
    fn ends_in(&self, room: &RoomId) -> Vec<CallEnd> {
        self.leaving
            .iter()
            .filter(|call| call.room == *room)
            .map(|call| call.end.clone())
            .collect()
    }
}

/// A call's running task, as the task holds it: dropping it ends the task
/// for every [`CallEnd`] made with it. It carries the time by which the
/// homeserver has sent any delayed leave it may still hold.
struct CallRun(watch::Sender<Option<Instant>>);

/// Says when a call's task has ended, and when the call can no longer be
/// taken out of its room by the homeserver.
#[derive(Clone)]
struct CallEnd(watch::Receiver<Option<Instant>>);

impl CallRun {
    /// A running task with no delayed leave, and what says when it ends.
    fn new() -> (Self, CallEnd) {
        let (run, end) = watch::channel(None);
        (Self(run), CallEnd(end))
    }

    /// Records that the homeserver may send a delayed leave until `delay`
    /// from now.
    fn expect_leave_within(&self, delay: Duration) {
        self.0.send_replace(Instant::now().checked_add(delay));
    }

    /// Records that the homeserver holds no delayed leave.
    fn expect_no_leave(&self) {
        self.0.send_replace(None);
    }
}

impl CallEnd {
    /// Whether the task has ended and any delayed leave it left has been
    /// sent.
    fn is_settled(&self) -> bool {
        self.0.has_changed().is_err() && self.0.borrow().is_none_or(|sent_by| sent_by <= Instant::now())
    }

    /// Resolves once the task has ended.
    async fn wait(&mut self) {
        while self.0.changed().await.is_ok() {}
    }

    /// Resolves once the task has ended and any delayed leave it left has
    /// been sent.
    async fn wait_until_settled(&mut self) {
        self.wait().await;
        let sent_by = *self.0.borrow();
        if let Some(sent_by) = sent_by {
            sleep_until(sent_by).await;
        }
    }
}

/// Something held for as long as this is kept: dropping it releases every
/// [`Released`] made with it.
struct Hold {
    /// Dropped with the hold, which is what its receivers wait for.
    _held: watch::Sender<()>,
}

/// Says when the [`Hold`] it was made with is let go of.
#[derive(Clone)]
struct Released(watch::Receiver<()>);

impl Hold {
    /// A hold, and what says when it is let go of.
    fn new() -> (Self, Released) {
        let (held, released) = watch::channel(());
        (Self { _held: held }, Released(released))
    }
}

impl Released {
    /// Whether the hold has been let go of.
    fn is_released(&self) -> bool {
        self.0.has_changed().is_err()
    }

    /// Resolves once the hold has been let go of.
    async fn wait(&mut self) {
        while self.0.changed().await.is_ok() {}
    }
}

impl CallsService {
    /// The calls of the account signed in on `client`, in none yet, with
    /// their media carried by `media`.
    pub(crate) fn new(client: &MatrixClient, media: Arc<dyn MediaEngine>, runtime: Arc<CoreRuntime>) -> Self {
        Self {
            runtime,
            client: client.clone(),
            media,
            status: watch::Sender::new(CallStatus::None),
            calls: Mutex::default(),
        }
    }

    /// The call's status now and as it changes.
    pub(crate) fn statuses(&self) -> CallStatuses {
        CallStatuses::new(self.status.subscribe())
    }

    /// Leaves any call the account is in, then starts joining the call of
    /// the voice channel `id` in a task of its own; changes nothing when
    /// that is the call it is in or joining. A room that isn't a voice
    /// channel the account has joined ends at once with
    /// [`CallError::NotAVoiceChannel`].
    pub(crate) fn join(&self, id: &RoomId) {
        let mut calls = self.running();
        if matches!(&*self.status.borrow(), CallStatus::Active(call) if call.room == *id) {
            return;
        }
        calls.leave();
        let Some(room) = CallRoom::find(&self.client, id) else {
            self.status.send_replace(CallStatus::Ended {
                room: id.clone(),
                error: CallError::NotAVoiceChannel,
            });
            return;
        };
        let call = Call::joining(id.clone(), room.is_known_encrypted());
        self.status.send_replace(CallStatus::Active(call.clone()));
        let (hold, released) = Hold::new();
        let (run, end) = CallRun::new();
        let task = CallTask {
            room,
            media: Arc::clone(&self.media),
            report: CallReport {
                call,
                status: self.status.clone(),
                released,
            },
            earlier: calls.ends_in(id),
            run,
        };
        self.runtime.spawn(task.run());
        calls.joined = Some(JoinedCall {
            hold,
            leaving: LeavingCall { room: id.clone(), end },
        });
    }

    /// Leaves the call the account is in or is joining: its status is
    /// [`CallStatus::None`] when this returns. The future resolves once the
    /// homeserver has answered the leave of every call left so far, or
    /// can't be reached; a delayed leave it still holds is not waited for.
    pub(crate) fn leave(&self) -> impl Future<Output = ()> + Send + use<> {
        let mut calls = self.running();
        calls.leave();
        self.status.send_if_modified(|status| {
            let is_active = matches!(status, CallStatus::Active(_));
            if is_active {
                *status = CallStatus::None;
            }
            is_active
        });
        let ends: Vec<CallEnd> = calls.leaving.iter().map(|call| call.end.clone()).collect();
        async move {
            for mut end in ends {
                end.wait().await;
            }
        }
    }

    /// The calls whose tasks may still run. A poisoned lock only means a
    /// panic elsewhere; each value is assigned whole, so it stays
    /// consistent.
    fn running(&self) -> MutexGuard<'_, RunningCalls> {
        self.calls.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Reports one call's status for as long as the account holds the call, so
/// a call that was left never overwrites what came after it.
struct CallReport {
    /// The call as last reported.
    call: Call,
    /// The status the apps observe.
    status: watch::Sender<CallStatus>,
    /// Released once the account has left the call.
    released: Released,
}

impl CallReport {
    /// Reports whether the call's media is encrypted.
    fn set_encrypted(&mut self, encrypted: bool) {
        self.call.encrypted = encrypted;
        self.publish(CallStatus::Active(self.call.clone()));
    }

    /// Reports how far along the connection is.
    fn set_connection(&mut self, connection: CallConnection) {
        self.call.connection = connection;
        self.publish(CallStatus::Active(self.call.clone()));
    }

    /// Reports that the call ended by itself with `error`.
    fn end(self, error: CallError) {
        let room = self.call.room.clone();
        self.publish(CallStatus::Ended { room, error });
    }

    /// Publishes `status` when it is news and the account holds the call.
    /// The hold is checked with the status locked, and the account lets go
    /// of it before it changes the status itself.
    fn publish(&self, status: CallStatus) {
        self.status.send_if_modified(|current| {
            if self.released.is_released() || *current == status {
                return false;
            }
            *current = status;
            true
        });
    }
}

/// One call, from its join until the homeserver has its leave.
struct CallTask {
    /// The voice channel.
    room: CallRoom,
    /// Carries the call's media.
    media: Arc<dyn MediaEngine>,
    /// Reports the call's status.
    report: CallReport,
    /// The ends of this account's earlier calls in the same room, whose
    /// leaves would otherwise undo this call's membership.
    earlier: Vec<CallEnd>,
    /// Says that the task runs, and what it leaves at the homeserver.
    run: CallRun,
}

/// What a call holds outside the app, to be given back when it ends.
#[derive(Default)]
struct Held {
    /// The connections that are up.
    connections: Vec<Box<dyn MediaConnection>>,
    /// Whether others may see this device in the call: its membership was
    /// sent, or was being sent.
    announced: bool,
    /// The leave the homeserver sends by itself.
    delayed_leave: Option<DelayedLeave>,
}

impl CallTask {
    /// Joins the call and stays in it until the account leaves or it ends
    /// by itself, then gives back what it held. The end is reported once
    /// every connection is down, before the homeserver is asked anything.
    async fn run(mut self) {
        let mut held = Held::default();
        let ended = self.stay(&mut held).await;
        held.disconnect().await;
        if let Err(error) = ended {
            self.report.end(error);
        }
        held.withdraw(&self.room, &self.run).await;
    }

    /// Joins the call, recording in `held` what it takes, and stays in it
    /// until the account leaves. Leaving stops whichever step is running,
    /// but for the scheduling of the delayed leave: that one finishes, with
    /// the connections already down, so there is an id to cancel it by.
    ///
    /// # Errors
    ///
    /// The step of the join that failed.
    async fn stay(&mut self, held: &mut Held) -> Result<(), CallError> {
        let mut released = self.report.released.clone();
        let own = select! {
            biased;
            () = released.wait() => return Ok(()),
            own = self.connect_backends(held) => own?,
        };
        held.schedule_leave(&self.room, &self.run, &mut released).await?;
        select! {
            biased;
            () = released.wait() => Ok(()),
            Err(error) = self.stay_announced(held, &own) => Err(error),
        }
    }

    /// Connects to every backend the call needs and waits until no earlier
    /// call in the room can undo this one's membership. Returns the
    /// homeserver's own backend.
    ///
    /// # Errors
    ///
    /// The step that failed.
    async fn connect_backends(&mut self, held: &mut Held) -> Result<Backend, CallError> {
        let own = self.room.own_backend().await?;
        let encrypted = self.room.is_encrypted().await?;
        self.report.set_encrypted(encrypted);
        for backend in backends_to_connect(&own, self.room.other_backends().await?) {
            held.connections.push(self.connect(&backend, encrypted).await?);
        }
        for earlier in &mut self.earlier {
            earlier.wait_until_settled().await;
        }
        Ok(own)
    }

    /// Shows this device in the call, on `own`, and stays.
    ///
    /// # Errors
    ///
    /// The membership wasn't taken.
    async fn stay_announced(&mut self, held: &mut Held, own: &Backend) -> Result<Infallible, CallError> {
        held.announced = true;
        self.room.send_membership(own).await?;
        self.report.set_connection(CallConnection::Connected);
        pending().await
    }

    /// Connects to `backend` with a token of its own.
    ///
    /// # Errors
    ///
    /// No token was given, or the backend couldn't be connected to.
    async fn connect(&self, backend: &Backend, encrypted: bool) -> Result<Box<dyn MediaConnection>, CallError> {
        let token = self.room.request_token(backend).await?;
        self.media
            .connect(&token.url, &token.jwt, encrypted)
            .await
            .map_err(|error| CallError::from_media(error, &token.url))
    }
}

impl Held {
    /// Has the homeserver take this device out of `room`'s call by itself
    /// should the app die, recording in `run` how long that leave may still
    /// be sent. A homeserver without delayed events schedules none. Drops
    /// every connection as soon as the account leaves, told by `released`,
    /// and still waits for the homeserver's answer.
    ///
    /// This comes before the membership: a homeserver without delayed
    /// events can take it for a leave to send now, which the membership
    /// after it puts right.
    ///
    /// # Errors
    ///
    /// The homeserver gave no usable answer. It may hold the leave all the
    /// same.
    async fn schedule_leave(
        &mut self,
        room: &CallRoom,
        run: &CallRun,
        released: &mut Released,
    ) -> Result<(), CallError> {
        let mut scheduling = pin!(room.schedule_leave());
        let scheduled = select! {
            biased;
            () = released.wait() => join(self.disconnect(), scheduling).await.1,
            scheduled = &mut scheduling => scheduled,
        };
        if !matches!(scheduled, Ok(None)) {
            run.expect_leave_within(LEAVE_DELAY);
        }
        self.delayed_leave = scheduled?;
        Ok(())
    }

    /// Drops every connection.
    async fn disconnect(&mut self) {
        join_all(self.connections.drain(..).map(MediaConnection::disconnect)).await;
    }

    /// Takes this device out of `room`'s call for everyone to see, if it
    /// may be in it. The delayed leave is cancelled once that worked, which
    /// `run` records; otherwise (logged) it is left to be sent.
    async fn withdraw(self, room: &CallRoom, run: &CallRun) {
        if self.announced
            && let Err(error) = room.take_membership_back().await
        {
            tracing::warn!(%error, "couldn't take the call membership back");
            return;
        }
        if let Some(leave) = self.delayed_leave {
            match room.cancel_leave(leave).await {
                Ok(()) => run.expect_no_leave(),
                Err(error) => tracing::warn!(%error, "couldn't cancel the delayed leave"),
            }
        }
    }
}

impl CallError {
    /// The `LiveKit` server at `url` couldn't be connected to, for the reason
    /// `error`.
    fn from_media(error: MediaError, url: &str) -> Self {
        match error {
            MediaError::Unreachable => Self::BackendUnreachable {
                host: host_with_port(url),
            },
            MediaError::NoAudioOutput { message } => Self::NoAudioOutput { text: message },
            MediaError::Other { message } => Self::Other {
                code: host_with_port(url),
                text: message,
            },
        }
    }
}

#[cfg(test)]
mod unit_tests {
    use super::*;

    /// A call in `room` that was joined, and its task.
    fn joined(room: &RoomId) -> (RunningCalls, CallRun) {
        let (hold, _) = Hold::new();
        let (run, end) = CallRun::new();
        let leaving = LeavingCall {
            room: room.clone(),
            end,
        };
        let calls = RunningCalls {
            joined: Some(JoinedCall { hold, leaving }),
            leaving: Vec::new(),
        };
        (calls, run)
    }

    /// The room id `id`.
    fn room(id: &str) -> RoomId {
        RoomId::try_from(id).unwrap()
    }

    /// How long waiting until every one of `ends` is settled takes.
    async fn time_to_settle(ends: Vec<CallEnd>) -> Duration {
        let start = Instant::now();
        for mut end in ends {
            end.wait_until_settled().await;
        }
        start.elapsed()
    }

    #[tokio::test(start_paused = true)]
    async fn only_a_rejoin_of_the_room_waits_out_a_live_delayed_leave() {
        let (mut calls, run) = joined(&room("!a:x"));
        run.expect_leave_within(Duration::from_secs(8));
        calls.leave();
        drop(run);
        let start = Instant::now();

        calls.leaving[0].end.clone().wait().await;
        assert_eq!(start.elapsed(), Duration::ZERO);
        assert_eq!(time_to_settle(calls.ends_in(&room("!b:x"))).await, Duration::ZERO);
        // Leaving another call in between keeps what the first one left.
        calls.leave();
        assert_eq!(
            time_to_settle(calls.ends_in(&room("!a:x"))).await,
            Duration::from_secs(8)
        );
        calls.leave();
        assert_eq!(calls.leaving.len(), 0);
    }

    #[tokio::test(start_paused = true)]
    async fn a_rejoin_after_a_cancelled_delayed_leave_waits_for_nothing() {
        let (mut calls, run) = joined(&room("!a:x"));
        run.expect_leave_within(Duration::from_secs(8));
        run.expect_no_leave();
        calls.leave();
        drop(run);

        assert_eq!(time_to_settle(calls.ends_in(&room("!a:x"))).await, Duration::ZERO);
    }
}
