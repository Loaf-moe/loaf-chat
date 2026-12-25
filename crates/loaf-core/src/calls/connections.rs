//! A call's media connections: one to each backend its people are on,
//! following who comes and goes, with the people's keys handed over.

use alloc::collections::BTreeSet;
use alloc::sync::Arc;
use core::future::pending;
use core::mem;
use core::pin::pin;

use futures_util::future::{BoxFuture, OptionFuture, join_all};
use futures_util::stream::FuturesUnordered;
use futures_util::{FutureExt as _, StreamExt as _};
use tokio::select;
use tokio::sync::mpsc::UnboundedReceiver;
use tokio::sync::{Notify, broadcast, watch};

use super::backends::{Backend, backends_to_connect};
use super::devices::DeviceFallback;
use super::identity::MediaIdentity;
use super::keys::{KeyRing, MediaKey};
use super::link::{BackendConnection, Connector, Link, LinkChange, advance_first};
use super::own_key::{Distributed, OwnKey, OwnKeys, Recipient};
use super::pictures::pictures_of;
use super::sdk::{CallRoom, MediaKeys, OtherMember, RoomChanges, Standing};
use super::voices::voices_of;
use super::{
    CallConnection, CallError, CallSettings, CameraState, NotHeard, NotSeen, NotShared, PersonVolume, PersonVolumes,
    Picture, ShareFailure, SharePhase, ShareState, Voice,
};
use crate::ports::media_engine::{
    CameraUnsent, MediaEncryption, MediaEngine, MediaEvent, MediaPicture, MediaVoice, MicrophoneError,
};
use crate::session::UserId;

/// The connections of one call.
pub(crate) struct Connections {
    /// Makes each connection.
    connector: Connector,
    /// The homeserver's own backend, where this device sends its media.
    own: Backend,
    /// What the call takes from the account: its audio, and where its
    /// camera's failures are reported.
    context: CallContext,
    /// The call settings the call runs on.
    settings: CallSettings,
    /// How far sending the microphone is.
    microphone: Microphone,
    /// How far sending the camera is.
    camera: Outgoing,
    /// Why the camera last couldn't be started or stopped being sent,
    /// until it is started again.
    unseen: Option<NotSeen>,
    /// How far sending the screen share is.
    share: Outgoing,
    /// Why the share last couldn't be started or stopped being sent,
    /// until one is started again.
    unshared: Option<ShareFailure>,
    /// The people whose screen share isn't heard as sent, and how loud it
    /// is heard.
    share_volumes: PersonVolumes,
    /// What the account asks of the call.
    commands: UnboundedReceiver<CallCommand>,
    /// Everyone else in the call, who joined first first.
    others: Vec<OtherMember>,
    /// The keys the call's senders have sent.
    keys: KeyRing,
    /// Finds out how the senders of the unchecked keys stand in the room.
    sender_checks: FuturesUnordered<BoxFuture<'static, (UserId, Standing)>>,
    /// A link to each backend the call needs, in the order its people
    /// joined. Never empty.
    links: Vec<Link>,
    /// The connections being dropped.
    closing: FuturesUnordered<BoxFuture<'static, ()>>,
    /// Says when the room has changed.
    changes: RoomChanges,
    /// Whether the room has changed since `others` was read.
    is_outdated: bool,
    /// Receives the call's keys.
    received_keys: MediaKeys,
    /// This device's key, in an encrypted call.
    own_key: Option<KeyInUse>,
}

/// This device's media key and how far handing it out is.
struct KeyInUse {
    /// The keys made in this call, and who has the newest.
    keys: OwnKeys,
    /// The key this device encrypts with.
    in_use: OwnKey,
    /// The key on its way to the call's devices, if one is.
    sending: KeySending,
    /// Whether the first key is out. The microphone is published from then
    /// on, so that nobody gets media before its key.
    first: FirstKey,
}

/// Whether a key is on its way to the call's devices.
enum KeySending {
    /// None is.
    Idle,
    /// One is.
    Underway {
        /// Resolves when this device is to encrypt with the key.
        send: BoxFuture<'static, Distributed>,
        /// What the call's devices take once the key is out.
        then: AfterSend,
    },
}

/// What the call's devices take once the key on its way is out.
#[derive(Clone, Copy, PartialEq, Eq)]
enum AfterSend {
    /// Nothing: they are who the key was sent for.
    Nothing,
    /// A key of their own: they changed meanwhile.
    DistributeAgain,
}

/// How far the first key of a call is.
#[derive(Clone, Copy, PartialEq, Eq)]
enum FirstKey {
    /// It is yet to be sent, or on its way.
    Waiting,
    /// It was sent, or nobody was there to send it to.
    Out,
}

impl KeyInUse {
    /// The key of a call just joined, sent to nobody yet.
    fn new() -> Self {
        let keys = OwnKeys::new();
        Self {
            in_use: keys.newest().clone(),
            keys,
            sending: KeySending::Idle,
            first: FirstKey::Waiting,
        }
    }

    /// Resolves when the key on its way is to be used; never while none is.
    async fn distributed(&mut self) -> Distributed {
        match &mut self.sending {
            KeySending::Underway { send, then: _ } => send.await,
            KeySending::Idle => pending().await,
        }
    }
}

/// The media of a call that is going on.
pub(crate) trait CallMedia {
    /// Waits for the next thing to happen to the call's media and takes it
    /// in: someone came or went, a key arrived, or a connection changed.
    /// Nothing is lost when this stops being awaited.
    ///
    /// # Errors
    ///
    /// A connection that was up ended, or the account isn't in the room any
    /// more.
    fn step(&mut self) -> impl Future<Output = Result<(), CallError>> + Send;

    /// How the call's media stands.
    fn health(&self) -> MediaHealth;

    /// How everyone in the call sounds, as the connections reported last:
    /// this account first, then who joined first first.
    fn voices(&self) -> Vec<Voice>;

    /// The pictures the people in the call send, as the connections
    /// reported last: this account's first, then who joined first first.
    fn pictures(&self) -> Vec<Picture>;
}

/// How a call's media stands.
pub(crate) struct MediaHealth {
    /// Whether every connection that was made is up, or one is being made
    /// again.
    pub connection: CallConnection,
    /// Why each backend with people on it that can't be connected can't, then
    /// why each person whose membership names no backend that reads is on
    /// none.
    pub unheard: Vec<CallError>,
    /// Why this device isn't heard.
    pub unsent: Vec<NotHeard>,
    /// This device's camera.
    pub camera: CameraState,
    /// Why the camera last couldn't be started or stopped being sent,
    /// until it is started again.
    pub unseen: Option<NotSeen>,
    /// This device's screen share.
    pub share: ShareState,
    /// Why the share last couldn't be started or stopped being sent,
    /// until one is started again.
    pub unshared: Option<ShareFailure>,
    /// How loud each person's screen share is heard.
    pub share_volumes: PersonVolumes,
}

/// Something the account asks of the call it is in.
#[derive(Debug)]
pub(crate) enum CallCommand {
    /// To turn this device's camera on.
    TurnCameraOn,
    /// To turn this device's camera off.
    TurnCameraOff,
    /// To share this device's screen.
    ShareScreen,
    /// To ask the person again what to share.
    ShareSomethingElse,
    /// To stop sharing this device's screen.
    StopSharing,
    /// To play `person`'s screen share at `volume`.
    SetShareVolume {
        /// Whose screen share.
        person: UserId,
        /// How loud it is heard.
        volume: PersonVolume,
    },
}

/// What a call takes of the account: its call settings, and where the
/// call reports its devices.
#[derive(Clone)]
pub(crate) struct CallContext {
    /// The call settings, now and as they change.
    pub settings: watch::Receiver<CallSettings>,
    /// Notified each time the microphone may be publishable again.
    pub microphone_retries: Arc<Notify>,
    /// Where a device that falls back is reported.
    pub fallbacks: broadcast::Sender<DeviceFallback>,
    /// Where a camera that couldn't be started or stopped being sent is
    /// reported.
    pub camera_failures: broadcast::Sender<NotSeen>,
    /// Where a screen share that couldn't be started or stopped being sent
    /// is reported.
    pub share_failures: broadcast::Sender<ShareFailure>,
}

/// How far sending this device's microphone is.
enum Microphone {
    /// The own backend isn't connected.
    Unpublished,
    /// The own connection was asked to publish it.
    Publishing,
    /// It is published.
    Sent,
    /// It couldn't be published.
    NotSent(NotHeard),
}

/// How far sending this device's camera, or its screen share, is.
enum Outgoing {
    /// It is off.
    Off {
        /// Why it last couldn't be started or stopped being sent; `None`
        /// when it was never on, or was turned off.
        unseen: Option<NotSeen>,
    },
    /// It was turned on, and the own connection is yet to be asked to
    /// start it: the connection isn't up, or the first key isn't sent.
    Waiting,
    /// The own connection was asked to start it.
    Starting,
    /// It is captured and sent.
    On,
}

impl Outgoing {
    /// Turns it off. Whether the own connection was asked to start it, and
    /// so is to be asked to stop it.
    fn turn_off(&mut self) -> bool {
        matches!(mem::replace(self, Self::Off), Self::Starting | Self::On)
    }
}

impl From<&Outgoing> for SharePhase {
    /// How far a share is when it fails: one that isn't sent yet is
    /// starting.
    fn from(share: &Outgoing) -> Self {
        match share {
            Outgoing::On => Self::Running,
            Outgoing::Off | Outgoing::Waiting | Outgoing::Starting => Self::Starting,
        }
    }
}

impl From<&Outgoing> for ShareState {
    /// What a call shows of a share that is this far.
    fn from(share: &Outgoing) -> Self {
        match share {
            Outgoing::Off => Self::Off,
            Outgoing::Waiting | Outgoing::Starting => Self::Starting,
            Outgoing::On => Self::On,
        }
    }
}

impl From<&Outgoing> for CameraState {
    /// What a call shows of a camera that is this far.
    fn from(camera: &Outgoing) -> Self {
        match camera {
            Outgoing::Off => Self::Off,
            Outgoing::Waiting | Outgoing::Starting => Self::Starting,
            Outgoing::On => Self::On,
        }
    }
}

impl Connections {
    /// Starts connecting to `own` and to the backend of everyone in
    /// `room`'s call, with media carried by `media`, the account's audio
    /// taken from `context` and what the account asks of the call from
    /// `commands`. The tries go on while
    /// [`Self::wait_until_connected`], [`Self::run_while`] or [`Self::step`]
    /// is awaited.
    ///
    /// # Errors
    ///
    /// The store couldn't read who is in the call.
    pub(crate) async fn open(
        room: CallRoom,
        media: Arc<dyn MediaEngine>,
        own: Backend,
        encryption: MediaEncryption,
        mut context: CallContext,
        commands: UnboundedReceiver<CallCommand>,
    ) -> Result<Self, CallError> {
        // Watched before it is read, so no change after is missed.
        let changes = room.changes();
        let received_keys = room.media_keys(encryption);
        let others = room.other_members().await?;
        let settings = context.settings.borrow_and_update().clone();
        let mut connections = Self {
            connector: Connector {
                room,
                media,
                encryption,
            },
            own,
            context,
            settings,
            microphone: Microphone::Unpublished,
            camera: Outgoing::Off,
            unseen: None,
            share: Outgoing::Off,
            unshared: None,
            share_volumes: PersonVolumes::default(),
            commands,
            others: Vec::new(),
            keys: KeyRing::default(),
            sender_checks: FuturesUnordered::new(),
            links: Vec::new(),
            closing: FuturesUnordered::new(),
            changes,
            is_outdated: false,
            received_keys,
            own_key: (encryption == MediaEncryption::PerSender).then(KeyInUse::new),
        };
        let is_alone = others.is_empty();
        connections.follow(others);
        if is_alone {
            // Nobody is there to send the first key to.
            connections.distribute_key();
        }
        Ok(connections)
    }

    /// Waits until a backend is connected. The tries for the others go on
    /// after.
    ///
    /// # Errors
    ///
    /// Every backend failed, with the first one's error; or the account
    /// isn't in the room any more.
    pub(crate) async fn wait_until_connected(&mut self) -> Result<(), CallError> {
        loop {
            if self.links.iter().any(|link| link.connection().is_some()) {
                return Ok(());
            }
            if !self.links.iter().any(Link::is_connecting) {
                return self.links.iter().find_map(Link::error).cloned().map_or(Ok(()), Err);
            }
            self.step().await?;
        }
    }

    /// Runs `work` to its end with the connections kept going meanwhile.
    ///
    /// # Errors
    ///
    /// A connection that was up ended, or the account isn't in the room any
    /// more; `work` is dropped.
    pub(crate) async fn run_while<T>(&mut self, work: impl Future<Output = T>) -> Result<T, CallError> {
        let mut work = pin!(work);
        loop {
            select! {
                done = &mut work => return Ok(done),
                stepped = self.step() => stepped?,
            }
        }
    }

    /// Waits for the next thing to happen to the call's media and takes it
    /// in: someone came or went, a key arrived, or a connection changed.
    /// Nothing is lost when this stops being awaited.
    ///
    /// # Errors
    ///
    /// A connection that was up ended, or the account isn't in the room any
    /// more.
    pub(crate) async fn step(&mut self) -> Result<(), CallError> {
        if self.is_outdated {
            return self.read_room().await;
        }
        select! {
            () = self.changes.next() => self.is_outdated = true,
            key = self.received_keys.next() => self.take_key(key),
            advanced = advance_first(&mut self.links) => match advanced? {
                (index, LinkChange::CameUp) => {
                    self.hand_keys_to(index);
                    self.set_volumes();
                    if self.own_index() == Some(index) {
                        self.set_own_key();
                        self.microphone = Microphone::Unpublished;
                        self.publish_microphone();
                        self.start_camera();
                        self.start_share();
                    }
                }
                (index, LinkChange::Reported(event)) => self.take_event(index, event),
                (index, LinkChange::Other) => {
                    if self.own_index() == Some(index) {
                        self.stop_waiting_camera();
                        self.stop_waiting_share();
                    }
                }
            },
            Ok(()) = self.context.settings.changed() => self.apply_settings(),
            Ok(()) = self.context.microphone_retries.changed() => self.retry_microphone(),
            Some(command) = self.commands.recv() => self.take_command(command),
            Some((sender, standing)) = self.sender_checks.next() => self.settle_keys_of(&sender, &standing),
            Some(()) = self.closing.next() => {}
            Some(distributed) = OptionFuture::from(self.own_key.as_mut().map(SentKey::distributed)) => {
                self.use_key(&distributed);
            }
        }
        Ok(())
    }

    /// How the call's media stands.
    pub(crate) fn health(&self) -> MediaHealth {
        let mut connected = self.links.iter().filter_map(Link::connected);
        MediaHealth {
            connection: if connected.any(|connected| connected.is_reconnecting) {
                CallConnection::Reconnecting
            } else {
                CallConnection::Connected
            },
            unheard: self
                .links
                .iter()
                .filter(|link| !link.people.is_empty())
                .filter_map(Link::error)
                .cloned()
                .collect(),
            unsent: self.unsent(),
            camera: CameraState::from(&self.camera),
            unseen: self.unseen.clone(),
            share: ShareState::from(&self.share),
            unshared: self.unshared.clone(),
            share_volumes: self.share_volumes.clone(),
        }
    }

    /// Every device in the call with whose it is: this one first, then who
    /// joined first first.
    fn devices(&self) -> Vec<(UserId, String)> {
        let others = self
            .others
            .iter()
            .map(|member| (member.user.clone(), member.identity.clone()));
        [self.connector.room.own_identity()].into_iter().chain(others).collect()
    }

    /// The pictures the people in the call send, as the connections
    /// reported last: this account's first, then who joined first first.
    pub(crate) fn pictures(&self) -> Vec<Picture> {
        let (_, own_identity) = self.connector.room.own_identity();
        let per_connection: Vec<Vec<MediaPicture>> = self
            .links
            .iter()
            .filter_map(Link::connected)
            .map(|connected| connected.pictures.clone())
            .collect();
        pictures_of(&self.devices(), &per_connection, &own_identity)
    }

    /// How everyone in the call sounds, as the connections reported last:
    /// this account first, then who joined first first.
    pub(crate) fn voices(&self) -> Vec<Voice> {
        let people = self.devices();
        let reported: Vec<MediaVoice> = self
            .links
            .iter()
            .filter_map(Link::connected)
            .flat_map(|connected| connected.voices.iter().cloned())
            .collect();
        voices_of(&people, &reported)
    }

    /// Has every connection that is up play everyone in the call at the
    /// playback volume times their own, and their screen share at the
    /// playback volume times the share's. Each connection is told of
    /// everyone: an older client sends its media to the oldest member's
    /// backend, whichever its own is.
    fn set_volumes(&self) {
        for connection in self.links.iter().filter_map(Link::connection) {
            for member in &self.others {
                let volume = self.settings.played_volume_of(&member.user);
                connection.set_volume(&member.identity, volume);
                let share = self.share_volumes.of(&member.user);
                connection.set_share_volume(&member.identity, self.settings.playback_volume.played_with(share));
            }
        }
    }

    /// Does what the account asked of the call.
    fn take_command(&mut self, command: CallCommand) {
        match command {
            CallCommand::TurnCameraOn => self.turn_camera_on(),
            CallCommand::TurnCameraOff => self.turn_camera_off(),
            CallCommand::ShareScreen => self.share_screen(),
            CallCommand::ShareSomethingElse => self.share_something_else(),
            CallCommand::StopSharing => self.stop_sharing(),
            CallCommand::SetShareVolume { person, volume } => {
                self.share_volumes.set(&person, volume);
                self.set_volumes();
            }
        }
    }

    /// Turns the camera on: the own connection is asked to start it, now
    /// or once it can be. While the own backend can't be connected the
    /// camera stays off, for that reason.
    fn turn_camera_on(&mut self) {
        if !matches!(self.camera, Outgoing::Off) {
            return;
        }
        if let Some(error) = self.own_failure() {
            return self.fail_camera(NotSeen::Backend(error));
        }
        self.unseen = None;
        self.camera = Outgoing::Waiting;
        self.start_camera();
    }

    /// Turns off a camera that waits for the own connection when that
    /// connection couldn't be made, for that reason.
    fn stop_waiting_camera(&mut self) {
        if !matches!(self.camera, Outgoing::Waiting) {
            return;
        }
        if let Some(error) = self.own_link().and_then(Link::last_error).cloned() {
            self.fail_camera(NotSeen::Backend(error));
        }
    }

    /// Turns the camera off because of `why`, and reports it.
    fn fail_camera(&mut self, why: NotSeen) {
        tracing::warn!(error = %why, "the camera isn't sent");
        self.camera = Outgoing::Off;
        self.unseen = Some(why.clone());
        // Nobody may be listening.
        drop(self.context.camera_failures.send(why));
    }

    /// Asks the own connection, when it is up, to start a camera that
    /// waits for it. In an encrypted call it waits for the first key to be
    /// sent, as the microphone does.
    fn start_camera(&mut self) {
        if !matches!(self.camera, Outgoing::Waiting) || self.own_key.as_ref().is_some_and(|own| !own.is_out) {
            return;
        }
        if let Some(connected) = self.own_connected_mut() {
            connected.connection.start_camera();
            self.camera = Outgoing::Starting;
        }
    }

    /// Turns the camera off: the own connection stops one it was asked to
    /// start.
    fn turn_camera_off(&mut self) {
        if self.camera.turn_off()
            && let Some(connected) = self.own_connected_mut()
        {
            connection.stop_camera();
        }
    }

    /// Why the own backend can't be asked for anything now: it isn't
    /// connected, and its last connection failed.
    fn own_failure(&self) -> Option<CallError> {
        let own = self.own_link().filter(|link| link.connected().is_none())?;
        own.last_error.clone()
    }

    /// Shares the screen: the own connection is asked to start the share,
    /// now or once it can be. While the own backend can't be connected
    /// nothing is shared, for that reason.
    fn share_screen(&mut self) {
        if !matches!(self.share, Outgoing::Off) {
            return;
        }
        if let Some(error) = self.own_failure() {
            return self.fail_share(NotShared::Backend(error));
        }
        self.unshared = None;
        self.share = Outgoing::Waiting;
        self.start_share();
    }

    /// Stops a share that waits for the own connection when that
    /// connection couldn't be made, for that reason.
    fn stop_waiting_share(&mut self) {
        if !matches!(self.share, Outgoing::Waiting) {
            return;
        }
        if let Some(error) = self.own_link().and_then(|link| link.last_error.clone()) {
            self.fail_share(NotShared::Backend(error));
        }
    }

    /// Ends the share because of `why`, and reports it.
    fn fail_share(&mut self, why: NotShared) {
        tracing::warn!(error = %why, "the screen share isn't sent");
        let failure = ShareFailure::new(why, SharePhase::from(&self.share));
        self.share = Outgoing::Off;
        self.unshared = Some(failure.clone());
        // Nobody may be listening.
        drop(self.context.share_failures.send(failure));
    }

    /// Asks the own connection, when it is up, to start a share that waits
    /// for it. In an encrypted call it waits for the first key to be sent,
    /// as the microphone does.
    fn start_share(&mut self) {
        if !matches!(self.share, Outgoing::Waiting) || self.own_key.as_ref().is_some_and(|own| !own.is_out) {
            return;
        }
        if let Some(connected) = self.own_connected_mut() {
            connected.connection.start_share();
            self.share = Outgoing::Starting;
        }
    }

    /// Asks the person again what to share, while a share is sent.
    fn share_something_else(&mut self) {
        if matches!(self.share, Outgoing::On)
            && let Some(connected) = self.own_connected_mut()
        {
            connected.connection.pick_share_again();
        }
    }

    /// Stops sharing: the own connection stops a share it was asked to
    /// start.
    fn stop_sharing(&mut self) {
        if self.share.turn_off()
            && let Some(connected) = self.own_connected_mut()
        {
            connected.connection.stop_share();
        }
    }

    /// The connection to the own backend, when it is up, to ask something
    /// of.
    fn own_connection_mut(&mut self) -> Option<&mut BackendConnection> {
        let own = &self.own;
        self.links
            .iter_mut()
            .find(|link| link.is_to(own))
            .and_then(Link::connection_mut)
    }

    /// Every device in the call with whose it is: this one first, then who
    /// joined first first.
    fn devices(&self) -> Vec<(UserId, MediaIdentity)> {
        let others = self
            .others
            .iter()
            .map(|member| (member.user.clone(), member.identity.clone()));
        [self.connector.room.own_identity()].into_iter().chain(others).collect()
    }

    /// Why this device isn't heard: its own backend can't be connected,
    /// its microphone couldn't be published there, or its key didn't reach
    /// someone.
    fn unsent(&self) -> Vec<NotHeard> {
        // Also while the own backend is tried again: nothing is sent yet.
        let own_failure = self
            .own_link()
            .and_then(Link::last_error)
            .cloned()
            .map(NotHeard::Backend);
        let not_sent = match &self.microphone {
            Microphone::NotSent(why) => Some(why.clone()),
            Microphone::Unpublished | Microphone::Publishing | Microphone::Sent => None,
        };
        let keyless = self.own_key.iter().flat_map(|own| own.keys.unsent(&self.recipients()));
        own_failure.into_iter().chain(not_sent).chain(keyless).collect()
    }

    /// The devices this device's key goes to: everyone else in the call.
    fn recipients(&self) -> Vec<Recipient> {
        self.others.iter().map(Recipient::from).collect()
    }

    /// Sends this device's key to whoever in the call needs it, once the
    /// key on its way is out.
    fn distribute_key(&mut self) {
        let recipients = self.recipients();
        let room = self.connector.room.clone();
        let Some(own) = &mut self.own_key else { return };
        if let KeySending::Underway { send: _, then } = &mut own.sending {
            *then = AfterSend::DistributeAgain;
            return;
        }
        match own.keys.distribution_for(&recipients) {
            Some(distribution) => {
                own.sending = KeySending::Underway {
                    send: distribution.run(room).boxed(),
                    then: AfterSend::Nothing,
                };
            }
            None => own.first = FirstKey::Out,
        }
    }

    /// Takes in a key that was sent: this device encrypts with it, and
    /// publishes a microphone that waited for the first key.
    fn use_key(&mut self, distributed: &Distributed) {
        let Some(own) = &mut self.own_key else { return };
        let sent = mem::replace(&mut own.sending, KeySending::Idle);
        own.keys.take_in(distributed);
        own.first = FirstKey::Out;
        if own.in_use != distributed.distribution.key {
            own.in_use = distributed.distribution.key.clone();
            self.set_own_key();
        }
        if matches!(
            sent,
            KeySending::Underway {
                send: _,
                then: AfterSend::DistributeAgain
            }
        ) {
            self.distribute_key();
        }
        if matches!(self.microphone, Microphone::Unpublished) {
            self.publish_microphone();
        }
        self.start_camera();
        self.start_share();
    }

    /// Sets the key this device encrypts with on the own connection, when
    /// it is up.
    fn set_own_key(&self) {
        if let Some(own) = &self.own_key
            && let Some(connection) = self.own_link().and_then(Link::connection)
        {
            connection.set_key(&self.connector.room.own_media_key(&own.in_use));
        }
    }

    /// Where the link to the own backend is among the links.
    fn own_index(&self) -> Option<usize> {
        self.links.iter().position(|link| link.is_to(&self.own))
    }

    /// The link to the own backend.
    fn own_link(&self) -> Option<&Link> {
        self.links.iter().find(|link| link.is_to(&self.own))
    }

    /// Asks the own connection, when it is up, to publish the microphone,
    /// muted as the settings say right now: a mute not taken in yet counts,
    /// so the microphone is never live for a moment. In an encrypted call
    /// it waits for the first key to be sent.
    fn publish_microphone(&mut self) {
        if self.own_key.as_ref().is_some_and(|own| own.first == FirstKey::Waiting) {
            return;
        }
        let muted = self.context.settings.borrow().muted;
        // What the track is published as is what a later mute is compared
        // with.
        self.settings.muted = muted;
        if let Some(connection) = self.own_connection_mut() {
            connection.publish_microphone(muted);
            self.microphone = Microphone::Publishing;
        }
    }

    /// Publishes the microphone again when the operating system refused it
    /// or the machine had no input it could open. A track the backend
    /// refused stays refused for the call.
    fn retry_microphone(&mut self) {
        if matches!(
            self.microphone,
            Microphone::NotSent(
                NotHeard::MicrophoneRefused | NotHeard::NoInputDevice | NotHeard::InputNotOpened { text: _ }
            )
        ) {
            self.publish_microphone();
        }
    }

    /// Takes in the account's call settings as they are now: a changed
    /// mute reaches the own connection, and a changed input publishes a
    /// microphone that had none to capture from.
    fn apply_settings(&mut self) {
        let settings = self.context.settings.borrow_and_update().clone();
        let before = mem::replace(&mut self.settings, settings);
        if before.muted != self.settings.muted
            && let Some(connection) = self.own_link().and_then(Link::connection)
        {
            connection.set_muted(self.settings.muted);
        }
        if before.input != self.settings.input {
            self.retry_microphone();
        }
        if (before.playback_volume, &before.volumes) != (self.settings.playback_volume, &self.settings.volumes) {
            self.set_volumes();
        }
    }

    /// Takes in what the connection of the link at `index`, to the
    /// `LiveKit` server at `host`, reported.
    fn take_event(&mut self, index: usize, event: MediaEvent, host: &str) {
        let is_own = self.own_index() == Some(index);
        match event {
            MediaEvent::MicrophoneSent if is_own => self.microphone = Microphone::Sent,
            MediaEvent::MicrophoneNotSent(error) if is_own => {
                let error = NotHeard::from_microphone(error, host);
                tracing::warn!(%error, "the microphone isn't sent");
                self.microphone = Microphone::NotSent(error);
            }
            MediaEvent::CameraSent if is_own && matches!(self.camera, Outgoing::Starting) => {
                self.camera = Outgoing::On;
                self.unseen = None;
            }
            MediaEvent::CameraNotSent(unsent) if is_own && matches!(self.camera, Outgoing::Starting | Outgoing::On) => {
                // The link that reported it is up.
                if let Some(connected) = self.links.get(index).and_then(Link::connected) {
                    let why = NotSeen::from_unsent(unsent, &connected.host);
                    self.fail_camera(why);
                }
            }
            MediaEvent::ShareSent if is_own && matches!(self.share, Outgoing::Starting) => {
                self.share = Outgoing::On;
                self.unshared = None;
            }
            MediaEvent::ShareNotSent(unsent) if is_own && matches!(self.share, Outgoing::Starting | Outgoing::On) => {
                // The link that reported it is up.
                if let Some(connected) = self.links.get(index).and_then(Link::connected) {
                    let why = NotShared::from_unsent(unsent, &connected.host);
                    self.fail_share(why);
                }
            }
            MediaEvent::ShareEnded if is_own => self.share = Outgoing::Off,
            MediaEvent::ShareSent if is_own && matches!(self.share, Outgoing::Off) => {
                // A share that started after it was stopped is stopped.
                if let Some(connected) = self.own_connected_mut() {
                    connected.connection.stop_share();
                }
            }
            MediaEvent::DeviceFellBack { direction, gone, now } => {
                // Nobody may be listening.
                drop(self.context.fallbacks.send(DeviceFallback { direction, gone, now }));
            }
            MediaEvent::InputsChanged => {
                if matches!(
                    self.microphone,
                    Microphone::NotSent(NotHeard::NoInputDevice | NotHeard::InputNotOpened { text: _ })
                ) {
                    self.publish_microphone();
                }
            }
            MediaEvent::MicrophoneSent
            | MediaEvent::MicrophoneNotSent(_)
            | MediaEvent::Reconnecting
            | MediaEvent::Reconnected
            | MediaEvent::Ended(_)
            | MediaEvent::Voices(_)
            | MediaEvent::CameraSent
            | MediaEvent::CameraNotSent(_)
            | MediaEvent::ShareSent
            | MediaEvent::ShareNotSent(_)
            | MediaEvent::ShareEnded
            | MediaEvent::Pictures(_) => {}
        }
    }

    /// Gives up on every try under way, stops taking keys and turns the
    /// camera off at once, and disconnects every connection, all together,
    /// once the returned future is polled. It resolves when the engine has
    /// closed them all.
    pub(crate) fn disconnect(mut self) -> BoxFuture<'static, ()> {
        self.turn_camera_off();
        self.stop_sharing();
        let closing = self.links.into_iter().filter_map(Link::disconnect);
        join_all(closing.chain(self.closing)).map(drop).boxed()
    }

    /// Reads who is in the call and connects accordingly. When the store
    /// can't be read (logged) the connections stay as they are.
    ///
    /// # Errors
    ///
    /// [`CallError::LeftRoom`] when the account isn't in the room any more:
    /// it left, or was kicked or banned.
    async fn read_room(&mut self) -> Result<(), CallError> {
        if !self.connector.room.is_joined() {
            return Err(CallError::LeftRoom);
        }
        let others = self.connector.room.other_members().await;
        self.is_outdated = false;
        match others {
            Ok(others) => self.follow(others),
            Err(error) => tracing::warn!(%error, "couldn't read who is in the call"),
        }
        Ok(())
    }

    /// Connects to the backends `others` are on, drops the connections
    /// nobody is on any more, and hands over the waiting keys of those who
    /// came. A backend that failed is tried again when the people on it
    /// changed. This device's key goes out when the devices in the call
    /// aren't the ones they were.
    fn follow(&mut self, others: Vec<OtherMember>) {
        let before = mem::replace(&mut self.others, others);
        self.keys.trust_devices(|identity| includes(&self.others, identity));
        let came = |identity: &MediaIdentity| includes(&self.others, identity) && !includes(&before, identity);
        for key in self.keys.keys_of(came) {
            self.hand_over(key);
        }
        let needed = backends_to_connect(&self.own, self.others.iter().map(|member| member.backend.as_ref().ok()));
        let mut links = mem::take(&mut self.links);
        for backend in needed {
            let people = self.people_on(backend);
            let known = links.iter().position(|link| link.is_to(backend));
            let link = match known.map(|index| links.remove(index)) {
                Some(link) => link.with_people(people, &self.connector),
                None => Link::new(backend.clone(), people, &self.connector),
            };
            self.links.push(link);
        }
        self.closing.extend(links.into_iter().filter_map(Link::disconnect));
        self.set_volumes();
        if !before
            .iter()
            .map(Recipient::from)
            .eq(self.others.iter().map(Recipient::from))
        {
            self.distribute_key();
        }
    }

    /// The identities of the people on `backend`.
    fn people_on(&self, backend: &Backend) -> BTreeSet<MediaIdentity> {
        self.others
            .iter()
            .filter(|member| member.backend.as_ref().is_ok_and(|theirs| theirs.is_same_as(backend)))
            .map(|member| member.identity.clone())
            .collect()
    }

    /// Keeps `key` and hands it over when its device is in the call. When
    /// it isn't, the key is kept once its sender is known to be in the room.
    fn take_key(&mut self, key: MediaKey) {
        if includes(&self.others, &key.identity) {
            self.hand_over(&key);
            self.keys.keep(key);
        } else {
            tracing::info!(
                identity = %key.identity,
                "holding a media key from a device not in the call"
            );
            let room = self.connector.room.clone();
            let sender = key.sender.clone();
            let check = async move {
                let standing = room.standing_of(&sender).await;
                (sender, standing)
            };
            self.sender_checks.push(check.boxed());
            self.keys.hold_unchecked(key);
        }
    }

    /// Keeps the unchecked keys of `sender` when their `standing` is that of
    /// a joined member, and drops them otherwise. The keys already kept are
    /// dropped only when they are known not to be in the room, and only
    /// those of devices that aren't in the call.
    fn judge_keys_of(&mut self, sender: &UserId, standing: &Standing) {
        match standing {
            Standing::Joined => self.keys.trust_sender(sender),
            Standing::NotJoined => {
                tracing::info!(
                    sender = sender.as_str(),
                    "dropping the media keys of someone not in the room"
                );
                self.keys
                    .drop_sender(sender, |identity| includes(&self.others, identity));
            }
            Standing::Unreadable => {
                tracing::warn!(
                    sender = sender.as_str(),
                    "dropping the new media keys of someone who may not be in the room"
                );
                self.keys.drop_unchecked_of(sender);
            }
        }
    }

    /// Sets `key` on every connection that is up: an older client sends its
    /// media to the oldest member's backend, whichever its own is.
    fn hand_over(&self, key: &MediaKey) {
        for connection in self.links.iter().filter_map(Link::connection) {
            connection.set_key(key);
        }
    }

    /// Sets the key of everyone in the call on the connection of the link
    /// at `index`, if it is up.
    fn hand_keys_to(&self, index: usize) {
        if let Some(connection) = self.links.get(index).and_then(Link::connection) {
            for key in self.keys.keys_of(|identity| includes(&self.others, identity)) {
                connection.set_key(key);
            }
        }
    }
}

impl CallMedia for Connections {
    async fn step(&mut self) -> Result<(), CallError> {
        if self.is_outdated {
            return self.read_room().await;
        }
        select! {
            () = self.changes.next() => self.is_outdated = true,
            key = self.received_keys.next() => self.take_key(key),
            advanced = advance_first(&mut self.links) => match advanced? {
                (index, LinkChange::CameUp) => {
                    self.hand_keys_to(index);
                    self.set_volumes();
                    if self.own_index() == Some(index) {
                        self.set_own_key();
                        self.microphone = Microphone::Unpublished;
                        self.publish_microphone();
                        self.start_camera();
                    }
                }
                (index, LinkChange::Reported { event, host }) => self.take_event(index, event, &host),
                (index, LinkChange::Other) => {
                    if self.own_index() == Some(index) {
                        self.stop_waiting_camera();
                    }
                }
            },
            Ok(()) = self.context.settings.changed() => self.apply_settings(),
            () = self.context.microphone_retries.notified() => self.retry_microphone(),
            Some(command) = self.commands.recv() => self.take_command(command),
            Some((sender, standing)) = self.sender_checks.next() => self.judge_keys_of(&sender, &standing),
            Some(()) = self.closing.next() => {}
            Some(distributed) = OptionFuture::from(self.own_key.as_mut().map(KeyInUse::distributed)) => {
                self.use_key(&distributed);
            }
        }
        Ok(())
    }

    fn health(&self) -> MediaHealth {
        let mut connections = self.links.iter().filter_map(Link::connection);
        MediaHealth {
            connection: if connections.any(BackendConnection::is_reconnecting) {
                CallConnection::Reconnecting
            } else {
                CallConnection::Connected
            },
            unheard: self
                .links
                .iter()
                .filter(|link| link.has_people())
                .filter_map(Link::error)
                .chain(self.others.iter().filter_map(|member| member.backend.as_ref().err()))
                .cloned()
                .collect(),
            unsent: self.unsent(),
            camera: CameraState::from(&self.camera),
            share_volumes: self.share_volumes.clone(),
        }
    }

impl Connected {
    /// Waits for the next event of the connection and takes it in; gives
    /// back one that is the call's to take in.
    ///
    /// # Errors
    ///
    /// The connection ended.
    async fn advance(&mut self) -> Result<Option<MediaEvent>, CallError> {
        match self.connection.next_event().await {
            Some(MediaEvent::Reconnecting) => self.is_reconnecting = true,
            Some(MediaEvent::Reconnected) => self.is_reconnecting = false,
            Some(MediaEvent::Voices(voices)) => self.voices = voices,
            Some(MediaEvent::Pictures(pictures)) => self.pictures = pictures,
            Some(MediaEvent::Ended(end)) => return Err(CallError::from_media_end(end, &self.host)),
            Some(
                event @ (MediaEvent::MicrophoneSent
                | MediaEvent::MicrophoneNotSent(_)
                | MediaEvent::DeviceFellBack {
                    direction: _,
                    gone: _,
                    now: _,
                }
                | MediaEvent::InputsChanged
                | MediaEvent::CameraSent
                | MediaEvent::CameraNotSent(_)
                | MediaEvent::ShareSent
                | MediaEvent::ShareNotSent(_)
                | MediaEvent::ShareEnded),
            ) => return Ok(Some(event)),
            None => return Err(CallError::from_media_end(MediaEnd::Unreachable, &self.host)),
        }
        Ok(None)
    }

    fn voices(&self) -> Vec<Voice> {
        let people = self.devices();
        let reported: Vec<MediaVoice> = self
            .links
            .iter()
            .filter_map(Link::connection)
            .flat_map(|connection| connection.voices().iter().cloned())
            .collect();
        voices_of(&people, &reported)
    }
}

/// Whether the device `identity` is one of `members`.
fn includes(members: &[OtherMember], identity: &MediaIdentity) -> bool {
    members.iter().any(|member| member.identity == *identity)
}

impl NotHeard {
    /// The `LiveKit` server at `host` has no microphone of this device's,
    /// for the reason `error`.
    fn from_microphone(error: MicrophoneError, host: &str) -> Self {
        match error {
            MicrophoneError::Refused => Self::MicrophoneRefused,
            MicrophoneError::NoInputDevice => Self::NoInputDevice,
            MicrophoneError::InputNotOpened { message } => Self::InputNotOpened { text: message },
            MicrophoneError::NotTaken { message } => Self::MicrophoneNotSent {
                host: host.to_owned(),
                text: message,
            },
        }
    }
}

impl NotSeen {
    /// The `LiveKit` server at `host` has no camera of this device's, for
    /// the reason `unsent`.
    fn from_unsent(unsent: CameraUnsent, host: &str) -> Self {
        let host = host.to_owned();
        match unsent {
            CameraUnsent::Camera(error) => Self::Camera(error),
            CameraUnsent::Unreachable => Self::BackendUnreachable { host },
            CameraUnsent::NotTaken { message } => Self::CameraNotSent { host, text: message },
            CameraUnsent::NotSentAgain => Self::CameraNotSentAgain { host },
        }
    }
}
