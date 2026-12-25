//! A call's media connections: one to each backend its people are on,
//! following who comes and goes, with the people's keys handed over.

use alloc::collections::BTreeSet;
use alloc::sync::Arc;
use core::future::pending;
use core::mem;
use core::pin::pin;

use futures_util::future::{BoxFuture, join_all, select_all};
use futures_util::stream::FuturesUnordered;
use futures_util::{FutureExt as _, StreamExt as _};
use tokio::select;

use super::backends::{Backend, backends_to_connect, host_with_port};
use super::keys::MediaKey;
use super::sdk::{CallRoom, MediaKeys, OtherMember, RoomChanges, Standing};
use super::{CallConnection, CallError};
use crate::ports::media_engine::{MediaConnection, MediaEncryption, MediaEnd, MediaEngine, MediaError, MediaEvent};
use crate::session::UserId;

/// The connections of one call.
pub(crate) struct Connections {
    /// Makes each connection.
    connector: Connector,
    /// The homeserver's own backend, connected to while nobody else is in
    /// the call.
    own: Backend,
    /// Everyone else in the call, who joined first first.
    others: Vec<OtherMember>,
    /// The latest key at each index of each device, kept until the call
    /// ends. One from a joined member's device that isn't in the call waits
    /// here: sync may bring its membership after the key, and a device that
    /// left and is back may not send its key again.
    keys: Vec<MediaKey>,
    /// The latest key at each index of each device that wasn't in the call
    /// when it came, until its sender is known to be in the room. It takes
    /// the place of none in `keys` before.
    unchecked: Vec<MediaKey>,
    /// Finds out how the senders of the `unchecked` keys stand in the room.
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
}

/// Connects this device to a call's backends.
struct Connector {
    /// The voice channel.
    room: CallRoom,
    /// Carries the media.
    media: Arc<dyn MediaEngine>,
    /// How the call's media is encrypted.
    encryption: MediaEncryption,
}

/// A backend the call needs, and how far the connection to it is.
struct Link {
    /// The backend.
    backend: Backend,
    /// The identities of the people on it.
    people: BTreeSet<String>,
    /// How far the connection is.
    state: LinkState,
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
}

impl Connections {
    /// Starts connecting to the backend of everyone in `room`'s call, or to
    /// `own` when nobody else is in it, with media carried by `media`. The
    /// tries go on while [`Self::settle`], [`Self::run_while`] or
    /// [`Self::step`] is awaited.
    ///
    /// # Errors
    ///
    /// The store couldn't read who is in the call.
    pub(crate) async fn open(
        room: CallRoom,
        media: Arc<dyn MediaEngine>,
        own: Backend,
        encryption: MediaEncryption,
    ) -> Result<Self, CallError> {
        // Watched before it is read, so no change after is missed.
        let changes = room.changes();
        let received_keys = room.media_keys(encryption);
        let others = room.other_members().await?;
        let mut connections = Self {
            connector: Connector {
                room,
                media,
                encryption,
            },
            own,
            others: Vec::new(),
            keys: Vec::new(),
            unchecked: Vec::new(),
            sender_checks: FuturesUnordered::new(),
            links: Vec::new(),
            closing: FuturesUnordered::new(),
            changes,
            is_outdated: false,
            received_keys,
        };
        connections.follow(others);
        Ok(connections)
    }

    /// Waits until a backend is connected. The tries for the others go on
    /// after.
    ///
    /// # Errors
    ///
    /// Every backend failed, with the first one's error; or the account
    /// isn't in the room any more.
    pub(crate) async fn settle(&mut self) -> Result<(), CallError> {
        loop {
            if self.links.iter().any(|link| link.connected().is_some()) {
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
            advanced = advance_first(&mut self.links) => {
                if let (index, LinkChange::CameUp) = advanced? {
                    self.hand_keys_to(index);
                }
            }
            Some((sender, standing)) = self.sender_checks.next() => self.settle_keys_of(&sender, &standing),
            Some(()) = self.closing.next() => {}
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
                .chain(self.others.iter().filter_map(|member| member.backend.as_ref().err()))
                .cloned()
                .collect(),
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
    /// changed.
    fn follow(&mut self, others: Vec<OtherMember>) {
        let before = mem::replace(&mut self.others, others);
        // Being in the call takes being in the room.
        let others = &self.others;
        keep_trusted(&mut self.unchecked, &mut self.keys, |key| {
            others.iter().any(|member| member.identity == key.identity)
        });
        for key in &self.keys {
            if self.is_in_call(&key.identity) && !before.iter().any(|member| member.identity == key.identity) {
                self.hand_over(key);
            }
        }
        let needed = backends_to_connect(&self.own, self.others.iter().map(|member| member.backend.clone().ok()));
        let mut links = mem::take(&mut self.links);
        for backend in needed {
            let people = self.people_on(&backend);
            let known = links.iter().position(|link| link.backend.is_same_as(&backend));
            let link = match known.map(|index| links.remove(index)) {
                Some(link) => link.with_people(people, &self.connector),
                None => Link::new(backend, people, &self.connector),
            };
            self.links.push(link);
        }
        self.closing.extend(links.into_iter().filter_map(Link::disconnect));
    }

    /// The identities of the people on `backend`.
    fn people_on(&self, backend: &Backend) -> BTreeSet<String> {
        self.others
            .iter()
            .filter(|member| member.backend.as_ref().is_ok_and(|theirs| theirs.is_same_as(backend)))
            .map(|member| member.identity.clone())
            .collect()
    }

    /// Keeps `key` and hands it over when its device is in the call. When
    /// it isn't, the key is kept once its sender is known to be in the room.
    fn take_key(&mut self, key: MediaKey) {
        if self.is_in_call(&key.identity) {
            self.hand_over(&key);
            replace_key(&mut self.keys, key);
        } else {
            tracing::info!(
                identity = key.identity,
                "holding a media key from a device not in the call"
            );
            let room = self.connector.room.clone();
            let sender = key.sender.clone();
            let check = async move {
                let standing = room.standing_of(&sender).await;
                (sender, standing)
            };
            self.sender_checks.push(check.boxed());
            replace_key(&mut self.unchecked, key);
        }
    }

    /// Keeps the unchecked keys of `sender` when their `standing` is that of
    /// a joined member, and drops them otherwise. The keys already kept are
    /// dropped only when they are known not to be in the room, and only
    /// those of devices that aren't in the call.
    fn settle_keys_of(&mut self, sender: &UserId, standing: &Standing) {
        match standing {
            Standing::Joined => keep_trusted(&mut self.unchecked, &mut self.keys, |key| key.sender == *sender),
            Standing::NotJoined => {
                tracing::info!(
                    sender = sender.as_str(),
                    "dropping the media keys of someone not in the room"
                );
                self.unchecked.retain(|key| key.sender != *sender);
                let others = &self.others;
                self.keys
                    .retain(|key| key.sender != *sender || others.iter().any(|member| member.identity == key.identity));
            }
            Standing::Unreadable => {
                tracing::warn!(
                    sender = sender.as_str(),
                    "dropping the new media keys of someone who may not be in the room"
                );
                self.unchecked.retain(|key| key.sender != *sender);
            }
        }
    }

    /// Sets `key` on every connection that is up: an older client sends its
    /// media to the oldest member's backend, whichever its own is.
    fn hand_over(&self, key: &MediaKey) {
        for connected in self.links.iter().filter_map(Link::connected) {
            connected.set_key(key);
        }
    }

    /// Sets the key of everyone in the call on the connection of the link
    /// at `index`, if it is up.
    fn hand_keys_to(&self, index: usize) {
        if let Some(connected) = self.links.get(index).and_then(Link::connected) {
            for key in self.keys.iter().filter(|key| self.is_in_call(&key.identity)) {
                connected.set_key(key);
            }
        }
    }

    /// Whether the device `identity` is in the call.
    fn is_in_call(&self, identity: &str) -> bool {
        self.others.iter().any(|member| member.identity == identity)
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
        let encryption = self.encryption;
        async move {
            tracing::debug!(service = backend.host(), "asking for a call token");
            let token = room.request_token(&backend).await?;
            tracing::debug!(host = host_with_port(&token.url), "connecting to the call backend");
            let connection = media
                .connect(&token.url, &token.jwt, encryption)
                .await
                .map_err(|error| CallError::from_media(error, &token.url))?;
            tracing::debug!(host = host_with_port(&token.url), "connected to the call backend");
            Ok(Connected {
                connection,
                host: host_with_port(&token.url),
                is_reconnecting: false,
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
                    Ok(LinkChange::CameUp)
                }
                Err(error) => {
                    tracing::warn!(%error, backend = self.backend.service_url(), "couldn't connect to a call backend");
                    self.state = LinkState::Failed(error);
                    Ok(LinkChange::Other)
                }
            },
            LinkState::Up(connected) => connected.advance().await.map(|()| LinkChange::Other),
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
    /// Waits for the next event of the connection and takes it in.
    ///
    /// # Errors
    ///
    /// The connection ended.
    async fn advance(&mut self) -> Result<(), CallError> {
        match self.connection.next_event().await {
            Some(MediaEvent::Reconnecting) => self.is_reconnecting = true,
            Some(MediaEvent::Reconnected) => self.is_reconnecting = false,
            Some(MediaEvent::Ended(end)) => return Err(CallError::from_media_end(end, &self.host)),
            None => return Err(CallError::from_media_end(MediaEnd::Unreachable, &self.host)),
        }
        Ok(())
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

impl CallError {
    /// The `LiveKit` server at `url` couldn't be connected to, for the reason
    /// `error`.
    fn from_media(error: MediaError, url: &str) -> Self {
        match error {
            MediaError::Unreachable => Self::BackendUnreachable {
                host: host_with_port(url),
            },
            MediaError::NoAudioOutput { message } => Self::NoAudioOutput { text: message },
            MediaError::Other { message } => Self::BackendFailed {
                host: host_with_port(url),
                text: message,
            },
        }
    }

    /// The connection to the `LiveKit` server at `host` ended with `end`.
    fn from_media_end(end: MediaEnd, host: &str) -> Self {
        match end {
            MediaEnd::Unreachable => Self::BackendUnreachable { host: host.to_owned() },
            MediaEnd::Removed => Self::Removed { host: host.to_owned() },
            MediaEnd::Closed => Self::CallClosed { host: host.to_owned() },
            MediaEnd::JoinedElsewhere => Self::JoinedElsewhere { host: host.to_owned() },
            MediaEnd::Other { message } => Self::BackendFailed {
                host: host.to_owned(),
                text: message,
            },
        }
    }
}
