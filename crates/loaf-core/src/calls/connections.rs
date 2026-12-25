//! A call's media connections: one to each backend its people are on,
//! following who comes and goes, with the people's keys handed over.

use alloc::collections::BTreeSet;
use alloc::sync::Arc;
use core::mem;
use core::pin::pin;

use futures_util::future::{BoxFuture, OptionFuture, join_all, select_all};
use futures_util::stream::FuturesUnordered;
use futures_util::{FutureExt as _, StreamExt as _};
use tokio::select;
use tokio::sync::{Notify, broadcast, watch};

use super::backends::{Backend, backends_to_connect, host_with_port};
use super::devices::DeviceFallback;
use super::keys::MediaKey;
use super::own_key::{Distributed, OwnKey, OwnKeys, Recipient};
use super::sdk::{CallRoom, MediaKeys, OtherMember, RoomChanges, Standing};
use super::voices::voices_of;
use super::{AudioSettings, CallConnection, CallError, NotHeard, Voice};
use crate::ports::media_engine::{
    MediaConnection, MediaEnd, MediaEngine, MediaError, MediaEvent, MediaVoice, MicrophoneError,
};
use crate::session::UserId;

/// The connections of one call.
pub(crate) struct Connections {
    /// Makes each connection.
    connector: Connector,
    /// The homeserver's own backend, where this device sends its media.
    own: Backend,
    /// The account's audio, as the call takes it.
    audio: CallAudio,
    /// The audio settings the call runs on.
    settings: AudioSettings,
    /// How far sending the microphone is.
    microphone: Microphone,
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
}

/// What a call takes of the account's audio.
#[derive(Clone)]
pub(crate) struct CallAudio {
    /// The audio settings, now and as they change.
    pub settings: watch::Receiver<AudioSettings>,
    /// Notified each time the microphone may be publishable again.
    pub microphone_retries: Arc<Notify>,
    /// Where a device that falls back is reported.
    pub fallbacks: broadcast::Sender<DeviceFallback>,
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

/// Connects this device to a call's backends.
struct Connector {
    /// The voice channel.
    room: CallRoom,
    /// Carries the media.
    media: Arc<dyn MediaEngine>,
    /// Whether the call's media is encrypted.
    encrypted: bool,
}

/// A backend the call needs, and how far the connection to it is.
struct Link {
    /// The backend.
    backend: Backend,
    /// The identities of the people on it.
    people: BTreeSet<String>,
    /// How far the connection is.
    state: LinkState,
    /// Why the connection couldn't be made last, until it is up.
    last_error: Option<CallError>,
}

/// How far the connection to a backend is.
enum LinkState {
    /// It is being made.
    Connecting {
        /// The try under way.
        attempt: BoxFuture<'static, Result<Connected, CallError>>,
        /// The failure of the try before it, while someone it left unheard
        /// is still on the backend.
        last_failure: Option<LinkFailure>,
    },
    /// It is up.
    Up(Connected),
    /// It couldn't be made, for anyone on the backend.
    Failed(CallError),
}

/// A try to connect to a backend that failed.
struct LinkFailure {
    /// Why.
    error: CallError,
    /// The identities of the people it left unheard; never empty.
    unheard: BTreeSet<String>,
}

impl LinkFailure {
    /// The failure `error` of a try that left `unheard` unheard, now that
    /// `people` are on the backend; `None` when none of those are.
    fn still_among(people: &BTreeSet<String>, error: CallError, unheard: &BTreeSet<String>) -> Option<Self> {
        let unheard: BTreeSet<String> = unheard.intersection(people).cloned().collect();
        (!unheard.is_empty()).then_some(Self { error, unheard })
    }
}

/// What a change of a link did to its connection.
enum LinkChange {
    /// The connection was made, and has no keys yet.
    CameUp,
    /// The connection reported something the call takes in.
    Reported {
        /// What it reported.
        event: MediaEvent,
        /// The host of the `LiveKit` server the connection is to.
        host: String,
    },
    /// Anything else, which leaves its keys as they are.
    Other,
}

/// A connection that was made.
struct Connected {
    /// The connection.
    connection: Box<dyn MediaConnection>,
    /// The host of the `LiveKit` server it is to.
    host: String,
    /// Whether it dropped and is being made again.
    is_reconnecting: bool,
    /// How everyone on it sounds, as it reported last.
    voices: Vec<MediaVoice>,
}

impl Connections {
    /// Starts connecting to `own` and to the backend of everyone in
    /// `room`'s call, with media carried by `media` and the account's audio
    /// taken from `audio`. The tries go on while [`Self::settle`],
    /// [`Self::run_while`] or [`Self::step`] is awaited.
    ///
    /// # Errors
    ///
    /// The store couldn't read who is in the call.
    pub(crate) async fn open(
        room: CallRoom,
        media: Arc<dyn MediaEngine>,
        own: Backend,
        encrypted: bool,
        mut audio: CallAudio,
    ) -> Result<Self, CallError> {
        // Watched before it is read, so no change after is missed.
        let changes = room.changes();
        let received_keys = room.media_keys(encryption);
        let others = room.other_members().await?;
        let settings = audio.settings.borrow_and_update().clone();
        let mut connections = Self {
            connector: Connector {
                room,
                media,
                encryption,
            },
            own,
            audio,
            settings,
            microphone: Microphone::Unpublished,
            others: Vec::new(),
            keys: KeyRing::default(),
            sender_checks: FuturesUnordered::new(),
            links: Vec::new(),
            closing: FuturesUnordered::new(),
            changes,
            is_outdated: false,
            received_keys,
            own_key: encrypted.then(KeyInUse::new),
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
                    }
                }
                (index, LinkChange::Reported { event, host }) => self.take_event(index, event, &host),
                (_, LinkChange::Other) => {}
            },
            Ok(()) = self.audio.settings.changed() => self.apply_settings(),
            () = self.audio.microphone_retries.notified() => self.retry_microphone(),
            Some((sender, standing)) = self.sender_checks.next() => self.settle_keys_of(&sender, &standing),
            Some(()) = self.closing.next() => {}
            Some(distributed) = OptionFuture::from(self.own_key.as_mut().map(KeyInUse::distributed)) => {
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
        }
    }

    /// How everyone in the call sounds, as the connections reported last:
    /// this account first, then who joined first first.
    pub(crate) fn voices(&self) -> Vec<Voice> {
        let others = self
            .others
            .iter()
            .map(|member| (member.user.clone(), member.identity.clone()));
        let people: Vec<(UserId, String)> = [self.connector.room.own_identity()].into_iter().chain(others).collect();
        let reported: Vec<MediaVoice> = self
            .links
            .iter()
            .filter_map(Link::connected)
            .flat_map(|connected| connected.voices.iter().cloned())
            .collect();
        voices_of(&people, &reported)
    }

    /// Has every connection that is up play everyone in the call at the
    /// playback volume times their own. Each connection is told of
    /// everyone: an older client sends its media to the oldest member's
    /// backend, whichever its own is.
    fn set_volumes(&self) {
        for connected in self.links.iter().filter_map(Link::connected) {
            for member in &self.others {
                let volume = self.settings.played_volume_of(&member.user);
                connected.connection.set_volume(&member.identity, volume);
            }
        }
    }

    /// Why this device isn't heard: its own backend can't be connected,
    /// its microphone couldn't be published there, or its key didn't reach
    /// someone.
    fn unsent(&self) -> Vec<NotHeard> {
        // Also while the own backend is tried again: nothing is sent yet.
        let own_failure = self
            .own_link()
            .and_then(|link| link.last_error.clone())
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
    }

    /// Sets the key this device encrypts with on the own connection, when
    /// it is up.
    fn set_own_key(&self) {
        if let Some(own) = &self.own_key
            && let Some(connected) = self.own_link().and_then(Link::connected)
        {
            connected.set_key(&self.connector.room.own_media_key(&own.in_use));
        }
    }

    /// Where the link to the own backend is among the links.
    fn own_index(&self) -> Option<usize> {
        self.links.iter().position(|link| link.backend.is_same_as(&self.own))
    }

    /// The link to the own backend.
    fn own_link(&self) -> Option<&Link> {
        self.links.iter().find(|link| link.backend.is_same_as(&self.own))
    }

    /// Asks the own connection, when it is up, to publish the microphone,
    /// muted as the settings say right now: a mute not taken in yet counts,
    /// so the microphone is never live for a moment. In an encrypted call
    /// it waits for the first key to be sent.
    fn publish_microphone(&mut self) {
        if self.own_key.as_ref().is_some_and(|own| own.first == FirstKey::Waiting) {
            return;
        }
        let muted = self.audio.settings.borrow().muted;
        // What the track is published as is what a later mute is compared
        // with.
        self.settings.muted = muted;
        let own = &self.own;
        let connected = self
            .links
            .iter_mut()
            .find(|link| link.backend.is_same_as(own))
            .and_then(Link::connected_mut);
        if let Some(connected) = connected {
            connected.connection.publish_microphone(muted);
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

    /// Takes in the account's audio settings as they are now: a changed
    /// mute reaches the own connection, and a changed input publishes a
    /// microphone that had none to capture from.
    fn apply_settings(&mut self) {
        let settings = self.audio.settings.borrow_and_update().clone();
        let before = mem::replace(&mut self.settings, settings);
        if before.muted != self.settings.muted
            && let Some(connected) = self.own_link().and_then(Link::connected)
        {
            connected.connection.set_muted(self.settings.muted);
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
            MediaEvent::DeviceFellBack { direction, gone, now } => {
                // Nobody may be listening.
                drop(self.audio.fallbacks.send(DeviceFallback { direction, gone, now }));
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
            | MediaEvent::Voices(_) => {}
        }
    }

    /// Gives up on every try under way and stops taking keys at once, and
    /// disconnects every connection, all together, once the returned future
    /// is polled. It resolves when the engine has closed them all.
    pub(crate) fn disconnect(self) -> BoxFuture<'static, ()> {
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

/// Puts `key` in `keys` in place of its device's last one at that index.
fn replace_key(keys: &mut Vec<MediaKey>, key: MediaKey) {
    keys.retain(|kept| (&kept.identity, kept.index) != (&key.identity, key.index));
    keys.push(key);
}

/// Moves the keys of `unchecked` that are `trusted` to `keys`.
fn keep_trusted(unchecked: &mut Vec<MediaKey>, keys: &mut Vec<MediaKey>, trusted: impl Fn(&MediaKey) -> bool) {
    let (kept, waiting): (Vec<_>, Vec<_>) = mem::take(unchecked).into_iter().partition(trusted);
    *unchecked = waiting;
    for key in kept {
        replace_key(keys, key);
    }
}

impl Connector {
    /// Starts connecting to `backend` with a token of its own. It fails
    /// when no token is given or the backend can't be connected to.
    fn start(&self, backend: &Backend) -> BoxFuture<'static, Result<Connected, CallError>> {
        let room = self.room.clone();
        let media = Arc::clone(&self.media);
        let backend = backend.clone();
        let encrypted = self.encrypted;
        async move {
            tracing::debug!(service = backend.host(), "asking for a call token");
            let token = room.request_token(&backend).await?;
            tracing::debug!(host = host_with_port(&token.url), "connecting to the call backend");
            let connection = media
                .connect(&token.url, &token.jwt, encrypted)
                .await
                .map_err(|error| CallError::from_media(error, &token.url))?;
            tracing::debug!(host = host_with_port(&token.url), "connected to the call backend");
            Ok(Connected {
                connection,
                host: host_with_port(&token.url),
                is_reconnecting: false,
                voices: Vec::new(),
            })
        }
        .boxed()
    }
}

impl Link {
    /// A link to `backend`, with `people` on it, whose connection
    /// `connector` starts making.
    fn new(backend: Backend, people: BTreeSet<String>, connector: &Connector) -> Self {
        let attempt = connector.start(&backend);
        Self {
            backend,
            people,
            state: LinkState::Connecting {
                attempt,
                last_failure: None,
            },
            last_error: None,
        }
    }

    /// The link with `people` on it from here on. One that failed is tried
    /// again by `connector` when they aren't who they were.
    fn with_people(self, people: BTreeSet<String>, connector: &Connector) -> Self {
        let state = match self.state {
            LinkState::Failed(error) if people != self.people => LinkState::Connecting {
                attempt: connector.start(&self.backend),
                last_failure: LinkFailure::still_among(&people, error, &self.people),
            },
            LinkState::Connecting { attempt, last_failure } => LinkState::Connecting {
                attempt,
                last_failure: last_failure
                    .and_then(|LinkFailure { error, unheard }| LinkFailure::still_among(&people, error, &unheard)),
            },
            state @ (LinkState::Up(_) | LinkState::Failed(_)) => state,
        };
        Self {
            backend: self.backend,
            people,
            state,
            last_error: self.last_error,
        }
    }

    /// Waits for the next change of the connection and takes it in; never
    /// resolves for one that failed. Nothing is lost when this stops being
    /// awaited.
    ///
    /// # Errors
    ///
    /// The connection was up and ended.
    async fn advance(&mut self) -> Result<LinkChange, CallError> {
        match &mut self.state {
            LinkState::Connecting {
                attempt,
                last_failure: _,
            } => match attempt.await {
                Ok(connected) => {
                    self.state = LinkState::Up(connected);
                    self.last_error = None;
                    Ok(LinkChange::CameUp)
                }
                Err(error) => {
                    tracing::warn!(%error, backend = self.backend.service_url(), "couldn't connect to a call backend");
                    self.last_error = Some(error.clone());
                    self.state = LinkState::Failed(error);
                    Ok(LinkChange::Other)
                }
            },
            LinkState::Up(connected) => Ok(match connected.advance().await? {
                Some(event) => LinkChange::Reported {
                    event,
                    host: connected.host.clone(),
                },
                None => LinkChange::Other,
            }),
            LinkState::Failed(_) => pending().await,
        }
    }

    /// Whether the connection is being made.
    const fn is_connecting(&self) -> bool {
        matches!(
            self.state,
            LinkState::Connecting {
                attempt: _,
                last_failure: _,
            }
        )
    }

    /// The connection, when it is up.
    const fn connected(&self) -> Option<&Connected> {
        match &self.state {
            LinkState::Up(connected) => Some(connected),
            LinkState::Connecting {
                attempt: _,
                last_failure: _,
            }
            | LinkState::Failed(_) => None,
        }
    }

    /// The connection, when it is up, to ask something of.
    const fn connected_mut(&mut self) -> Option<&mut Connected> {
        match &mut self.state {
            LinkState::Up(connected) => Some(connected),
            LinkState::Connecting {
                attempt: _,
                last_failure: _,
            }
            | LinkState::Failed(_) => None,
        }
    }

    /// Why the backend can't be connected to; while it is tried again, why
    /// it couldn't be for people who are still on it.
    const fn error(&self) -> Option<&CallError> {
        match &self.state {
            LinkState::Failed(error) => Some(error),
            LinkState::Connecting {
                attempt: _,
                last_failure: Some(failure),
            } => Some(&failure.error),
            LinkState::Connecting {
                attempt: _,
                last_failure: None,
            }
            | LinkState::Up(_) => None,
        }
    }

    /// Disconnects the connection, once the returned future is awaited;
    /// `None` when it isn't up. A try under way is given up on.
    fn disconnect(self) -> Option<BoxFuture<'static, ()>> {
        match self.state {
            LinkState::Up(connected) => Some(connected.connection.disconnect()),
            LinkState::Connecting {
                attempt: _,
                last_failure: _,
            }
            | LinkState::Failed(_) => None,
        }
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
            Some(MediaEvent::Ended(end)) => return Err(CallError::from_media_end(end, &self.host)),
            Some(
                event @ (MediaEvent::MicrophoneSent
                | MediaEvent::MicrophoneNotSent(_)
                | MediaEvent::DeviceFellBack {
                    direction: _,
                    gone: _,
                    now: _,
                }
                | MediaEvent::InputsChanged),
            ) => return Ok(Some(event)),
            None => return Err(CallError::from_media_end(MediaEnd::Unreachable, &self.host)),
        }
        Ok(None)
    }

    /// Sets `key` on the connection.
    fn set_key(&self, key: &MediaKey) {
        self.connection.set_key(&key.identity, key.index, key.key.clone());
    }
}

/// Waits for the first of `links` to change, takes the change in, and
/// returns the link's index and what changed. Nothing is lost when this stops
/// being awaited.
///
/// # Errors
///
/// A connection that was up ended.
///
/// # Requires
///
/// `links` has at least one link; it panics with none.
async fn advance_first(links: &mut [Link]) -> Result<(usize, LinkChange), CallError> {
    let (advanced, index, _) = select_all(links.iter_mut().map(|link| link.advance().boxed())).await;
    advanced.map(|change| (index, change))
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

    /// The connection to the `LiveKit` server at `host` ended with `end`.
    fn from_media_end(end: MediaEnd, host: &str) -> Self {
        match end {
            MediaEnd::Unreachable => Self::BackendUnreachable { host: host.to_owned() },
            MediaEnd::Removed => Self::Removed,
            MediaEnd::Closed => Self::CallClosed,
            MediaEnd::Other(text) => Self::Other {
                code: host.to_owned(),
                text,
            },
            unheard: self
                .links
                .iter()
                .filter(|link| link.has_people())
                .filter_map(Link::error)
                .chain(self.others.iter().filter_map(|member| member.backend.as_ref().err()))
                .cloned()
                .collect(),
        }
    }
}

/// Whether the device `identity` is one of `members`.
fn includes(members: &[OtherMember], identity: &MediaIdentity) -> bool {
    members.iter().any(|member| member.identity == *identity)
}
