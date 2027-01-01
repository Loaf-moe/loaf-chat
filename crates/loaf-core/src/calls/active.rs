//! The account's call while it is signed in: joining, leaving, and the one
//! task each call runs in from its join until the homeserver has its leave
//! and its media has closed.

use alloc::sync::Arc;
use core::convert::Infallible;
use core::pin::pin;
use std::sync::{Mutex, MutexGuard, PoisonError};

use futures_util::FutureExt as _;
use futures_util::future::{BoxFuture, join, ready};
use tokio::select;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::sync::{Notify, broadcast, watch};
use tokio_util::sync::{CancellationToken, DropGuard};

use super::backends::Backend;
use super::connections::{CallCommand, CallContext, CallMedia, Connections, MediaHealth};
use super::devices::{DeviceSwitch, DeviceSwitches, choose_device};
use super::membership::Membership;
use super::pictures::Pictures;
use super::run::{CallEnd, CallRun};
use super::sdk::{CallRoom, StoredSettings};
#[cfg(any(test, feature = "test-support"))]
use super::settings::KeptSettings;
use super::settings::{CallSettingsChanges, keep_settings, load_settings};
use super::voices::Voices;
use super::{
    AudioDevices, AudioDevicesError, AudioDirection, Call, CallError, CallSettings, CallStage, CallStatus,
    CallStatuses, CameraChoice, CameraFailures, Cameras, DeviceChoice, MicrophoneProcessing, NotSeen, PersonVolume,
    Picture, ScreenSharing, ShareCursor, ShareFailure, ShareFailures, ShareFrameRate, ShareQuality, ShareResolution,
    ShareSound, Voice, Volume,
};
use crate::core::CoreRuntime;
use crate::ports::media_engine::{MediaEncryption, MediaEngine};
use crate::rooms::RoomId;
use crate::session::{MatrixClient, UserId};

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
    /// The call settings the apps observe, which the store keeps.
    settings: watch::Sender<CallSettings>,
    /// Notified each time the microphone may be publishable again.
    microphone_retries: Arc<Notify>,
    /// Who in the call is speaking and who is muted, as the apps observe it.
    voices: watch::Sender<Vec<Voice>>,
    /// Who in the call sends which picture, as the apps observe it.
    pictures: watch::Sender<Vec<Picture>>,
    /// Where the calls report a device they moved to by themselves.
    switches: broadcast::Sender<DeviceSwitch>,
    /// Where the calls report a camera that couldn't be started or
    /// stopped being sent.
    camera_failures: broadcast::Sender<NotSeen>,
    /// Where the calls report a screen share that couldn't be started or
    /// stopped being sent.
    share_failures: broadcast::Sender<ShareFailure>,
    /// The calls the homeserver may still hold something of.
    calls: Mutex<RunningCalls>,
}

/// The calls the homeserver may still hold something of.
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
    /// Keeps the call's task in the call until it is dropped.
    hold: DropGuard,
    /// Takes what the account asks of the call.
    commands: UnboundedSender<CallCommand>,
    /// The call, once `hold` is dropped.
    leaving: LeavingCall,
}

/// A call the account has left.
struct LeavingCall {
    /// The room whose call it is.
    room: RoomId,
    /// When the homeserver has answered the call's leave.
    end: CallEnd,
}

impl RunningCalls {
    /// Tells the task of the joined call, if any, to leave it.
    fn leave(&mut self) {
        self.leaving.retain(|call| !call.end.is_settled());
        if let Some(JoinedCall {
            hold,
            commands: _,
            leaving,
        }) = self.joined.take()
        {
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

impl CallsService {
    /// The calls of the account signed in on `client`, in none yet, with
    /// their media carried by `media`. The call settings are the ones the
    /// account's store keeps, which `media` is told of, and each change of
    /// them is kept from here on.
    pub(crate) async fn new(client: &MatrixClient, media: Arc<dyn MediaEngine>, runtime: Arc<CoreRuntime>) -> Self {
        let stored = StoredSettings::new(client);
        let settings = load_settings(&stored).await;
        media.set_microphone_volume(settings.microphone_volume);
        media.set_microphone_processing(settings.microphone_processing);
        choose_device(&*media, AudioDirection::Input, &settings.input);
        choose_device(&*media, AudioDirection::Output, &settings.output);
        media.choose_camera(&settings.camera);
        media.set_share_quality(settings.share);
        let settings = watch::Sender::new(settings);
        runtime.spawn(keep_settings(stored, settings.subscribe()));
        Self {
            runtime,
            client: client.clone(),
            media,
            status: watch::Sender::new(CallStatus::None),
            settings,
            microphone_retries: Arc::default(),
            voices: watch::Sender::new(Vec::new()),
            pictures: watch::Sender::new(Vec::new()),
            switches: DeviceSwitches::sender(),
            camera_failures: CameraFailures::sender(),
            share_failures: ShareFailures::sender(),
            calls: Mutex::default(),
        }
    }

    /// Each device switch during a call, from here on.
    pub(crate) fn device_switches(&self) -> DeviceSwitches {
        DeviceSwitches::of(&self.switches)
    }

    /// Who in the account's call is speaking and who is muted, now and as
    /// it changes.
    pub(crate) fn voices(&self) -> Voices {
        Voices::new(self.voices.subscribe())
    }

    /// The call settings now and as they change.
    pub(crate) fn settings(&self) -> CallSettingsChanges {
        CallSettingsChanges::new(self.settings.subscribe())
    }

    /// The machine's audio devices as they are now.
    ///
    /// # Errors
    ///
    /// The machine's audio couldn't be read.
    pub(crate) fn audio_devices(&self) -> Result<AudioDevices, AudioDevicesError> {
        self.media.audio_devices()
    }

    /// Mutes or unmutes this device's microphone.
    pub(crate) fn set_muted(&self, muted: bool) {
        self.change_settings(|settings| settings.muted = muted);
    }

    /// Sets how loud the microphone is sent.
    pub(crate) fn set_microphone_volume(&self, volume: Volume) {
        self.change_settings(|settings| settings.microphone_volume = volume);
        self.media.set_microphone_volume(volume);
    }

    /// Sets what the microphone's sound goes through before it is sent.
    pub(crate) fn set_microphone_processing(&self, processing: MicrophoneProcessing) {
        self.change_settings(|settings| settings.microphone_processing = processing);
        self.media.set_microphone_processing(processing);
    }

    /// Sets how loud every call is heard.
    pub(crate) fn set_playback_volume(&self, volume: Volume) {
        self.change_settings(|settings| settings.playback_volume = volume);
    }

    /// Sets how loud `person` is heard.
    pub(crate) fn set_volume_of(&self, person: &UserId, volume: PersonVolume) {
        self.change_settings(|settings| settings.volumes.set(person, volume));
    }

    /// Captures from `choice`.
    pub(crate) fn choose_input(&self, choice: DeviceChoice) {
        choose_device(&*self.media, AudioDirection::Input, &choice);
        self.change_settings(|settings| settings.input = choice);
    }

    /// Plays on `choice`.
    pub(crate) fn choose_output(&self, choice: DeviceChoice) {
        choose_device(&*self.media, AudioDirection::Output, &choice);
        self.change_settings(|settings| settings.output = choice);
    }

    /// Captures the camera from `choice`.
    pub(crate) fn choose_camera(&self, choice: CameraChoice) {
        self.media.choose_camera(&choice);
        self.change_settings(|settings| settings.camera = choice);
    }

    /// The machine's cameras as they are now.
    pub(crate) fn cameras(&self) -> Cameras {
        self.media.cameras()
    }

    /// Each camera failure of a call, from here on.
    pub(crate) fn camera_failures(&self) -> CameraFailures {
        CameraFailures::of(&self.camera_failures)
    }

    /// Who in the account's call sends which picture, now and as it
    /// changes.
    pub(crate) fn pictures(&self) -> Pictures {
        Pictures::new(self.pictures.subscribe())
    }

    /// Turns this device's camera on in the call the account is in or is
    /// joining.
    pub(crate) fn turn_camera_on(&self) {
        self.ask_call(CallCommand::TurnCameraOn);
    }

    /// Turns this device's camera off.
    pub(crate) fn turn_camera_off(&self) {
        self.ask_call(CallCommand::TurnCameraOff);
    }

    /// Shares this device's screen in the call the account is in or is
    /// joining.
    pub(crate) fn share_screen(&self) {
        self.ask_call(CallCommand::ShareScreen);
    }

    /// Asks the person again what to share.
    pub(crate) fn share_something_else(&self) {
        self.ask_call(CallCommand::ShareSomethingElse);
    }

    /// Stops sharing this device's screen.
    pub(crate) fn stop_sharing(&self) {
        self.ask_call(CallCommand::StopSharing);
    }

    /// Pauses this device's screen share.
    pub(crate) fn pause_share(&self) {
        self.ask_call(CallCommand::PauseShare);
    }

    /// Resumes this device's paused screen share.
    pub(crate) fn resume_share(&self) {
        self.ask_call(CallCommand::ResumeShare);
    }

    /// Each screen share failure of a call, from here on.
    pub(crate) fn share_failures(&self) -> ShareFailures {
        ShareFailures::of(&self.share_failures)
    }

    /// Whether this machine's screen can be shared.
    pub(crate) fn screen_sharing(&self) -> ScreenSharing {
        self.media.screen_sharing()
    }

    /// Shares at `resolution`.
    pub(crate) fn set_share_resolution(&self, resolution: ShareResolution) {
        self.change_share_quality(|quality| quality.resolution = resolution);
    }

    /// Shares at `frame_rate`.
    pub(crate) fn set_share_frame_rate(&self, frame_rate: ShareFrameRate) {
        self.change_share_quality(|quality| quality.frame_rate = frame_rate);
    }

    /// Shares with the cursor `cursor`.
    pub(crate) fn set_share_cursor(&self, cursor: ShareCursor) {
        self.change_share_quality(|quality| quality.cursor = cursor);
    }

    /// Sends a share's sound or not.
    pub(crate) fn set_share_sound(&self, sound: ShareSound) {
        self.change_share_quality(|quality| quality.sound = sound);
    }

    /// Changes how a share is sent, and tells what carries the media.
    fn change_share_quality(&self, change: impl FnOnce(&mut ShareQuality)) {
        let mut quality = self.settings.borrow().share;
        change(&mut quality);
        self.media.set_share_quality(quality);
        self.change_settings(|settings| settings.share = quality);
    }

    /// Sets how loud `person`'s screen share is heard in the call the
    /// account is in or is joining.
    pub(crate) fn set_share_volume_of(&self, person: &UserId, volume: PersonVolume) {
        self.ask_call(CallCommand::SetShareVolume {
            person: person.clone(),
            volume,
        });
    }

    /// Asks `command` of the call the account is in or is joining; nothing
    /// outside a call.
    fn ask_call(&self, command: CallCommand) {
        if let Some(call) = &self.running().joined {
            // A call that has ended takes nothing.
            drop(call.commands.send(command));
        }
    }

    /// Whether the account's store holds the call settings as they are
    /// now, for tests that quit the app.
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) async fn are_settings_kept(&self) -> bool {
        let now = KeptSettings::from(&*self.settings.borrow());
        KeptSettings::load(&StoredSettings::new(&self.client)).await == Some(now)
    }

    /// Has the call the account is in publish its microphone again, when
    /// the operating system refused it or the machine had no input.
    pub(crate) fn retry_microphone(&self) {
        self.microphone_retries.notify_one();
    }

    /// Makes `change` to the call settings, and tells whoever observes
    /// them when it changed something.
    fn change_settings(&self, change: impl FnOnce(&mut CallSettings)) {
        self.settings.send_if_modified(|settings| {
            let before = settings.clone();
            change(settings);
            *settings != before
        });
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
        self.forget_people();
        let Some(room) = CallRoom::find(&self.client, id) else {
            self.status.send_replace(CallStatus::Ended {
                room: id.clone(),
                error: CallError::NotAVoiceChannel,
                during: CallStage::Joining,
            });
            return;
        };
        let engine = CallEngine {
            engine: Arc::clone(&self.media),
            context: CallContext {
                settings: self.settings.subscribe(),
                microphone_retries: Arc::clone(&self.microphone_retries),
                switches: self.switches.clone(),
                camera_failures: self.camera_failures.clone(),
                share_failures: self.share_failures.clone(),
            },
        };
        let observed = Observed {
            status: self.status.clone(),
            voices: self.voices.clone(),
            pictures: self.pictures.clone(),
        };
        let (task, joined) = CallTask::new(room, engine, observed, calls.ends_in(id));
        self.runtime.spawn(task.run());
        calls.joined = Some(joined);
    }

    /// Leaves the call the account is in or is joining: its status is
    /// [`CallStatus::None`] when this returns. The future resolves once the
    /// homeserver has answered the leave of every call left so far, or
    /// can't be reached; a delayed leave it still holds is not waited for.
    pub(crate) fn leave(&self) -> impl Future<Output = ()> + Send + use<> {
        let mut calls = self.running();
        calls.leave();
        self.forget_people();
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

    /// Reports nobody as speaking, muted or sending a picture: the account
    /// has left its call. Called once the call's hold is let go of, so the
    /// call can't report its people after.
    fn forget_people(&self) {
        self.voices.send_if_modified(|voices| {
            let had_voices = !voices.is_empty();
            voices.clear();
            had_voices
        });
        self.pictures.send_if_modified(|pictures| {
            let had_pictures = !pictures.is_empty();
            pictures.clear();
            had_pictures
        });
    }

    /// The calls the homeserver may still hold something of. A poisoned
    /// lock only means a panic elsewhere; each value is assigned whole, so
    /// it stays consistent.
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
    /// Who is speaking and who is muted, as the apps observe it.
    voices: watch::Sender<Vec<Voice>>,
    /// Who sends which picture, as the apps observe it.
    pictures: watch::Sender<Vec<Picture>>,
    /// Cancelled once the account has left the call.
    left: CancellationToken,
}

impl CallReport {
    /// Reports `call` to `observed`, as the one the account is in, until
    /// `left` is cancelled.
    fn new(call: Call, observed: Observed, left: CancellationToken) -> Self {
        let Observed {
            status,
            voices,
            pictures,
        } = observed;
        status.send_replace(CallStatus::Active(call.clone()));
        Self {
            call,
            status,
            voices,
            pictures,
            left,
        }
    }

    /// Reports how the call's media is encrypted.
    fn set_encryption(&mut self, encryption: MediaEncryption) {
        self.call.encryption = encryption;
        self.publish(CallStatus::Active(self.call.clone()));
    }

    /// Reports how the joined call's media stands, when it isn't how it
    /// stood.
    fn set_health(&mut self, health: MediaHealth) {
        let call = &self.call;
        let stood = (
            call.connection,
            &call.unheard,
            &call.unsent,
            &call.camera,
            &call.share,
            &call.share_volumes,
            &call.playback,
        );
        let stands = (
            health.connection,
            &health.unheard,
            &health.unsent,
            &health.camera,
            &health.share,
            &health.share_volumes,
            &health.playback,
        );
        if stood == stands {
            return;
        }
        self.call.connection = health.connection;
        self.call.unheard = health.unheard;
        self.call.unsent = health.unsent;
        self.call.camera = health.camera;
        self.call.share = health.share;
        self.call.share_volumes = health.share_volumes;
        self.call.playback = health.playback;
        self.publish(CallStatus::Active(self.call.clone()));
    }

    /// Reports how everyone in the call sounds, when it is news and the
    /// account holds the call. Whether it does is checked with the voices
    /// locked, and the account lets go of the call before it forgets them.
    fn set_voices(&self, voices: Vec<Voice>) {
        self.voices.send_if_modified(|current| {
            if self.left.is_cancelled() || *current == voices {
                return false;
            }
            *current = voices;
            true
        });
    }

    /// Reports the pictures the people in the call send, when it is news
    /// and the account holds the call, as [`Self::set_voices`] does.
    fn set_pictures(&self, pictures: Vec<Picture>) {
        self.pictures.send_if_modified(|current| {
            if self.left.is_cancelled() || *current == pictures {
                return false;
            }
            *current = pictures;
            true
        });
    }

    /// Reports that the call ended by itself with `error`.
    fn end(self, error: CallError) {
        self.set_voices(Vec::new());
        self.set_pictures(Vec::new());
        self.publish(CallStatus::Ended {
            room: self.call.room.clone(),
            error,
            during: self.call.connection.into(),
        });
    }

    /// Publishes `status` when it is news and the account holds the call.
    /// Whether it does is checked with the status locked, and the account
    /// lets go of the call before it changes the status itself.
    fn publish(&self, status: CallStatus) {
        self.status.send_if_modified(|current| {
            if self.left.is_cancelled() || *current == status {
                return false;
            }
            *current = status;
            true
        });
    }
}

/// What the apps observe of the account's call.
struct Observed {
    /// The call's status.
    status: watch::Sender<CallStatus>,
    /// Who is speaking and who is muted.
    voices: watch::Sender<Vec<Voice>>,
    /// Who sends which picture.
    pictures: watch::Sender<Vec<Picture>>,
}

/// One call, from its join until the homeserver has its leave and its media
/// has closed.
struct CallTask {
    /// The voice channel.
    room: CallRoom,
    /// Carries the call's media, on the account's settings.
    media: CallEngine,
    /// What the account asks of the call.
    commands: UnboundedReceiver<CallCommand>,
    /// Reports the call's status.
    report: CallReport,
    /// The ends of this account's earlier calls in the same room, whose
    /// leaves would otherwise undo this call's membership.
    earlier: Vec<CallEnd>,
    /// Says that the homeserver is yet to answer the call's leave, and what
    /// the call leaves there.
    run: CallRun,
}

impl CallTask {
    /// The task that joins the call of `room`, with media carried by `media`,
    /// once the calls of `earlier` are over; and the call as the account
    /// holds it. Its join is reported to `observed` from here on.
    fn new(room: CallRoom, media: CallEngine, observed: Observed, earlier: Vec<CallEnd>) -> (Self, JoinedCall) {
        let left = CancellationToken::new();
        let (run, end) = CallRun::new();
        let (commands, asked) = unbounded_channel();
        let joined = JoinedCall {
            hold: left.clone().drop_guard(),
            commands,
            leaving: LeavingCall {
                room: room.id().clone(),
                end,
            },
        };
        let call = Call::joining(room.id().clone(), room.known_encryption());
        let task = Self {
            room,
            media,
            commands: asked,
            report: CallReport::new(call, observed, left),
            earlier,
            run,
        };
        (task, joined)
    }

    /// Joins the call and stays in it until the account leaves or it ends
    /// by itself, then gives back what it held. Every connection starts to
    /// close first; the end is then reported and the homeserver asked while
    /// they do, since closing one can take its engine any length of time.
    async fn run(self) {
        let Self {
            room,
            media,
            commands,
            mut report,
            earlier,
            run,
        } = self;
        let mut membership = Membership::new(room.clone(), run);
        let CallExit { error, closing } = take_part(room, media, commands, earlier, &mut membership, &mut report).await;
        let withdrawal = async move {
            match error {
                Some(error) => report.end(error),
                // The statuses end once nothing can report one.
                None => drop(report),
            }
            membership.withdraw().await;
        };
        // `closing` is polled first, so the audio stops before anything else.
        join(closing, withdrawal).await;
    }
}

/// What carries a call's media, and what the call takes of the account.
struct CallEngine {
    /// Carries the media.
    engine: Arc<dyn MediaEngine>,
    /// The account's settings and reports, as the call takes them.
    context: CallContext,
}

/// How a call's task came out of the call.
struct CallExit {
    /// What ended the call; `None` when the account left it.
    error: Option<CallError>,
    /// Closes every connection the call had, once polled.
    closing: BoxFuture<'static, ()>,
}

impl CallExit {
    /// Out of a call that had no connection yet, because of `error`.
    fn unconnected(error: Option<CallError>) -> Self {
        Self {
            error,
            closing: ready(()).boxed(),
        }
    }
}

/// Joins the call of `room` and stays in it until the account leaves, which
/// stops whichever step is running, or an error ends it: the step of the
/// join that failed, or what ended the call. `membership` is left for the
/// caller to withdraw.
async fn take_part(
    room: CallRoom,
    media: CallEngine,
    commands: UnboundedReceiver<CallCommand>,
    earlier: Vec<CallEnd>,
    membership: &mut Membership<CallRoom>,
    report: &mut CallReport,
) -> CallExit {
    let left = report.left.clone();
    let (own, mut connections) = match run_until(&left, open_connections(room, media, commands, report)).await {
        Some(Ok(opened)) => opened,
        Some(Err(error)) => return CallExit::unconnected(Some(error)),
        None => return CallExit::unconnected(None),
    };
    let stay = stay_joined(&mut connections, &own, earlier, membership, report);
    let ended = run_until(&left, stay).await;
    CallExit {
        error: ended.and_then(Result::err),
        closing: connections.disconnect(),
    }
}

/// Runs `work` until `left` is cancelled: `None` then, with `work` dropped
/// where it stood, even when both are ready.
async fn run_until<T>(left: &CancellationToken, work: impl Future<Output = T>) -> Option<T> {
    select! {
        biased;
        () = left.cancelled() => None,
        done = work => Some(done),
    }
}

/// Starts connecting to the backends the call of `room` needs, and reports
/// how it is encrypted. Returns the homeserver's own backend with the
/// connections.
///
/// # Errors
///
/// The homeserver has no backend, couldn't be reached or refused.
async fn open_connections(
    room: CallRoom,
    media: CallEngine,
    commands: UnboundedReceiver<CallCommand>,
    report: &mut CallReport,
) -> Result<(Backend, Connections), CallError> {
    let own = room.own_backend().await?;
    let encryption = room.encryption().await?;
    report.set_encryption(encryption);
    let connections = Connections::open(room, media.engine, own.clone(), encryption, media.context, commands).await?;
    Ok((own, connections))
}

/// Waits for the first of `connections` to be up and until no earlier call
/// in the room can undo this one's membership, then shows this device in the
/// call, on `own`, and stays.
///
/// # Errors
///
/// No backend could be connected to, the membership wasn't taken, then
/// or when it was sent again, a connection that was up ended, or the account
/// isn't in the room any more.
async fn stay_joined(
    connections: &mut Connections,
    own: &Backend,
    earlier: Vec<CallEnd>,
    membership: &mut Membership<CallRoom>,
    report: &mut CallReport,
) -> Result<Infallible, CallError> {
    connections.wait_until_connected().await?;
    let announce = async {
        for mut call in earlier {
            call.wait_until_settled().await;
        }
        membership.announce(own).await
    };
    connections.run_while(announce).await??;
    stay_connected(connections, membership.keep(own), report).await
}

/// Keeps `media` going, and reports how it stands, for as long as
/// `membership` is kept.
///
/// # Errors
///
/// What `membership` resolves with, once the homeserver refuses it; or what
/// ended `media`.
async fn stay_connected(
    media: &mut impl CallMedia,
    membership: impl Future<Output = CallError>,
    report: &mut CallReport,
) -> Result<Infallible, CallError> {
    let mut membership = pin!(membership);
    loop {
        report.set_health(media.health());
        report.set_voices(media.voices());
        report.set_pictures(media.pictures());
        select! {
            refused = &mut membership => return Err(refused),
            stepped = media.step() => stepped?,
        }
    }
}

#[cfg(test)]
mod unit_tests {
    use core::future::pending;
    use core::time::Duration;

    use tokio::time::Instant;

    use super::*;
    use crate::calls::{CallConnection, CameraState, PersonVolumes, Playback, ShareState};

    /// A call in `room` that was joined, and its task.
    fn joined(room: &RoomId) -> (RunningCalls, CallRun) {
        let hold = CancellationToken::new().drop_guard();
        let (run, end) = CallRun::new();
        let leaving = LeavingCall {
            room: room.clone(),
            end,
        };
        let (commands, _) = unbounded_channel();
        let calls = RunningCalls {
            joined: Some(JoinedCall {
                hold,
                commands,
                leaving,
            }),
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

    /// Media that is up, and stays so.
    struct SteadyMedia;

    impl CallMedia for SteadyMedia {
        fn step(&mut self) -> impl Future<Output = Result<(), CallError>> + Send {
            pending()
        }

        fn health(&self) -> MediaHealth {
            MediaHealth {
                connection: CallConnection::Connected,
                unheard: Vec::new(),
                unsent: Vec::new(),
                camera: CameraState::Off { unseen: None },
                share: ShareState::Off { unshared: None },
                share_volumes: PersonVolumes::none(),
                playback: Playback::Playing,
            }
        }

        fn voices(&self) -> Vec<Voice> {
            Vec::new()
        }

        fn pictures(&self) -> Vec<Picture> {
            Vec::new()
        }
    }

    #[tokio::test]
    async fn a_membership_refused_during_the_call_ends_a_call_that_was_joined() {
        let refused = CallError::MembershipRefused {
            server: "x".to_owned(),
            code: "M_FORBIDDEN".to_owned(),
            text: "not in the room".to_owned(),
        };
        let status = watch::Sender::new(CallStatus::None);
        let call = Call::joining(room("!a:x"), MediaEncryption::None);
        let observed = Observed {
            status: status.clone(),
            voices: watch::Sender::new(Vec::new()),
            pictures: watch::Sender::new(Vec::new()),
        };
        let mut report = CallReport::new(call, observed, CancellationToken::new());

        let Err(error) = stay_connected(&mut SteadyMedia, ready(refused.clone()), &mut report).await;
        report.end(error);

        assert_eq!(
            *status.borrow(),
            CallStatus::Ended {
                room: room("!a:x"),
                error: refused,
                during: CallStage::Joined,
            }
        );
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
