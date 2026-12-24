//! The account's call while it is signed in: joining, leaving, and the one
//! task each call runs in from its join until the homeserver has its leave.

use alloc::sync::Arc;
use core::convert::Infallible;
use core::future::pending;
use std::sync::{Mutex, MutexGuard, PoisonError};

use futures_util::future::join_all;
use tokio::select;
use tokio::sync::watch;

use super::backends::{Backend, backends_to_connect, host_with_port};
use super::sdk::{CallRoom, DelayedLeave};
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
    /// The calls left whose leave the homeserver may not have yet.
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
    /// Released once the call's task has ended.
    ended: Released,
}

impl RunningCalls {
    /// Tells the task of the joined call, if any, to leave it.
    fn leave(&mut self) {
        self.leaving.retain(|call| !call.ended.is_released());
        if let Some(JoinedCall { hold, leaving }) = self.joined.take() {
            drop(hold);
            self.leaving.push(leaving);
        }
    }

    /// The ends of the calls being left in `room`.
    fn ends_in(&self, room: &RoomId) -> Vec<Released> {
        self.leaving
            .iter()
            .filter(|call| call.room == *room)
            .map(|call| call.ended.clone())
            .collect()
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
        let (running, ended) = Hold::new();
        let task = CallTask {
            room,
            media: Arc::clone(&self.media),
            report: CallReport {
                call,
                status: self.status.clone(),
                released,
            },
            earlier: calls.ends_in(id),
            _running: running,
        };
        self.runtime.spawn(task.run());
        calls.joined = Some(JoinedCall {
            hold,
            leaving: LeavingCall {
                room: id.clone(),
                ended,
            },
        });
    }

    /// Leaves the call the account is in or is joining: its status is
    /// [`CallStatus::None`] when this returns. The future resolves once the
    /// homeserver has answered the leave of every call left so far, or
    /// can't be reached.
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
        let ends: Vec<Released> = calls.leaving.iter().map(|call| call.ended.clone()).collect();
        async move {
            for mut ended in ends {
                ended.wait().await;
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
    earlier: Vec<Released>,
    /// Let go of when the task ends.
    _running: Hold,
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
    /// by itself, then gives back what it held.
    async fn run(mut self) {
        let mut held = Held::default();
        let mut released = self.report.released.clone();
        let ended = select! {
            biased;
            () = released.wait() => None,
            Err(error) = self.stay(&mut held) => Some(error),
        };
        held.disconnect().await;
        held.withdraw(&self.room).await;
        if let Some(error) = ended {
            self.report.end(error);
        }
    }

    /// Joins the call, recording in `held` what it takes, and stays in it.
    ///
    /// # Errors
    ///
    /// The step of the join that failed.
    async fn stay(&mut self, held: &mut Held) -> Result<Infallible, CallError> {
        let own = self.room.own_backend().await?;
        let encrypted = self.room.is_encrypted().await?;
        self.report.set_encrypted(encrypted);
        for backend in backends_to_connect(&own, self.room.other_backends().await?) {
            held.connections.push(self.connect(&backend, encrypted).await?);
        }
        for earlier in &mut self.earlier {
            earlier.wait().await;
        }
        held.announce(&self.room, &own).await?;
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
    /// Shows this device in `room`'s call, on `own`, and has the homeserver
    /// take it out again should the app die.
    ///
    /// The leave is scheduled first: a homeserver without delayed events
    /// can take it for a leave to send now, which the membership after it
    /// puts right.
    ///
    /// # Errors
    ///
    /// The membership wasn't taken.
    async fn announce(&mut self, room: &CallRoom, own: &Backend) -> Result<(), CallError> {
        self.announced = true;
        self.delayed_leave = room.schedule_leave().await;
        room.send_membership(own).await
    }

    /// Drops every connection.
    async fn disconnect(&mut self) {
        join_all(self.connections.drain(..).map(MediaConnection::disconnect)).await;
    }

    /// Takes this device out of `room`'s call for everyone to see, if it
    /// may be in it. The delayed leave is cancelled once that worked;
    /// otherwise (logged) it is left to be sent.
    async fn withdraw(self, room: &CallRoom) {
        if !self.announced {
            return;
        }
        if let Err(error) = room.take_membership_back().await {
            tracing::warn!(%error, "couldn't take the call membership back");
            return;
        }
        if let Some(leave) = self.delayed_leave
            && let Err(error) = room.cancel_leave(leave).await
        {
            tracing::warn!(%error, "couldn't cancel the delayed leave");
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
