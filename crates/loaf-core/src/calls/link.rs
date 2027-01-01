//! A call's link to one backend: making the connection, how far it is, and
//! what happens to it.

use alloc::collections::BTreeSet;
use alloc::sync::Arc;
use core::future::pending;

use futures_util::FutureExt as _;
use futures_util::future::{BoxFuture, select_all};

use super::backends::{Backend, host_with_port};
use super::identity::MediaIdentity;
use super::keys::MediaKey;
use super::sdk::CallRoom;
use super::{CallError, PlayedVolume};
use crate::ports::media_engine::{
    MediaConnection, MediaEncryption, MediaEnd, MediaEngine, MediaError, MediaEvent, MediaPicture, MediaVoice,
};

/// Connects this device to a call's backends.
pub(crate) struct Connector {
    /// The voice channel.
    pub room: CallRoom,
    /// Carries the media.
    pub media: Arc<dyn MediaEngine>,
    /// How the call's media is encrypted.
    pub encryption: MediaEncryption,
}

/// A backend the call needs, and how far the connection to it is.
pub(crate) struct Link {
    /// The backend.
    backend: Backend,
    /// The identities of the people on it.
    people: BTreeSet<MediaIdentity>,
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
        attempt: BoxFuture<'static, Result<BackendConnection, CallError>>,
        /// The failure of the try before it, while someone it left unheard
        /// is still on the backend.
        last_failure: Option<LinkFailure>,
    },
    /// It is up.
    Up(BackendConnection),
    /// It couldn't be made, for anyone on the backend.
    Failed(CallError),
}

/// A try to connect to a backend that failed.
struct LinkFailure {
    /// Why.
    error: CallError,
    /// The identities of the people it left unheard; never empty.
    unheard: BTreeSet<MediaIdentity>,
}

impl LinkFailure {
    /// The failure `error` of a try that left `unheard` unheard, now that
    /// `people` are on the backend; `None` when none of those are.
    fn still_among(
        people: &BTreeSet<MediaIdentity>,
        error: CallError,
        unheard: &BTreeSet<MediaIdentity>,
    ) -> Option<Self> {
        let unheard: BTreeSet<MediaIdentity> = unheard.intersection(people).cloned().collect();
        (!unheard.is_empty()).then_some(Self { error, unheard })
    }
}

/// What a change of a link did to its connection.
pub(crate) enum LinkChange {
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
pub(crate) struct BackendConnection {
    /// The connection.
    connection: Box<dyn MediaConnection>,
    /// The host of the `LiveKit` server it is to.
    host: String,
    /// How it is.
    health: ConnectionHealth,
    /// How everyone on it sounds, as it reported last.
    voices: Vec<MediaVoice>,
    /// The pictures it carries, as it reported last.
    pictures: Vec<MediaPicture>,
    /// Whether this device can't play its sound, while the engine tries
    /// again.
    playback_lost: bool,
}

/// How a connection that was made is.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ConnectionHealth {
    /// It is up.
    Up,
    /// It dropped and is being made again.
    Reconnecting,
}

impl Connector {
    /// Starts connecting to `backend` with a token of its own. It fails
    /// when no token is given or the backend can't be connected to.
    fn start(&self, backend: &Backend) -> BoxFuture<'static, Result<BackendConnection, CallError>> {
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
            Ok(BackendConnection::new(connection, &token.url))
        }
        .boxed()
    }
}

impl Link {
    /// A link to `backend`, with `people` on it, whose connection
    /// `connector` starts making.
    pub(crate) fn new(backend: Backend, people: BTreeSet<MediaIdentity>, connector: &Connector) -> Self {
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
    pub(crate) fn with_people(self, people: BTreeSet<MediaIdentity>, connector: &Connector) -> Self {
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

    /// Whether it is the link to `backend`.
    pub(crate) fn is_to(&self, backend: &Backend) -> bool {
        self.backend.is_same_as(backend)
    }

    /// Whether anyone is on the backend.
    pub(crate) fn has_people(&self) -> bool {
        !self.people.is_empty()
    }

    /// Whether the connection is being made.
    pub(crate) const fn is_connecting(&self) -> bool {
        matches!(
            self.state,
            LinkState::Connecting {
                attempt: _,
                last_failure: _,
            }
        )
    }

    /// The connection, when it is up.
    pub(crate) const fn connection(&self) -> Option<&BackendConnection> {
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
    pub(crate) const fn connection_mut(&mut self) -> Option<&mut BackendConnection> {
        match &mut self.state {
            LinkState::Up(connected) => Some(connected),
            LinkState::Connecting {
                attempt: _,
                last_failure: _,
            }
            | LinkState::Failed(_) => None,
        }
    }

    /// Why the connection couldn't be made last, until it is up: also
    /// while it is tried again.
    pub(crate) const fn last_error(&self) -> Option<&CallError> {
        self.last_error.as_ref()
    }

    /// Why the backend can't be connected to; while it is tried again, why
    /// it couldn't be for people who are still on it.
    pub(crate) const fn error(&self) -> Option<&CallError> {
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
    pub(crate) fn disconnect(self) -> Option<BoxFuture<'static, ()>> {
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

impl BackendConnection {
    /// The connection `connection` just made to the `LiveKit` server at
    /// `url`.
    fn new(connection: Box<dyn MediaConnection>, url: &str) -> Self {
        Self {
            connection,
            host: host_with_port(url),
            health: ConnectionHealth::Up,
            voices: Vec::new(),
            pictures: Vec::new(),
            playback_lost: false,
        }
    }

    /// How everyone on it sounds, as it reported last.
    pub(crate) fn voices(&self) -> &[MediaVoice] {
        &self.voices
    }

    /// The pictures it carries, as it reported last.
    pub(crate) fn pictures(&self) -> &[MediaPicture] {
        &self.pictures
    }

    /// Plays `identity` at `volume`.
    pub(crate) fn set_volume(&self, identity: &MediaIdentity, volume: PlayedVolume) {
        self.connection.set_volume(identity.as_str(), volume);
    }

    /// Plays `identity`'s screen share at `volume`.
    pub(crate) fn set_share_volume(&self, identity: &MediaIdentity, volume: PlayedVolume) {
        self.connection.set_share_volume(identity.as_str(), volume);
    }

    /// Starts capturing and sending this device's camera.
    pub(crate) fn start_camera(&mut self) {
        self.connection.start_camera();
    }

    /// Stops capturing and sending this device's camera.
    pub(crate) fn stop_camera(&mut self) {
        self.connection.stop_camera();
    }

    /// Starts capturing and sending what the person picks of this device's
    /// screen.
    pub(crate) fn start_share(&mut self) {
        self.connection.start_share();
    }

    /// Asks the person again what to share.
    pub(crate) fn pick_share_again(&mut self) {
        self.connection.pick_share_again();
    }

    /// Stops capturing and sending this device's screen share.
    pub(crate) fn stop_share(&mut self) {
        self.connection.stop_share();
    }

    /// Pauses or resumes this device's screen share.
    pub(crate) fn set_share_paused(&mut self, paused: bool) {
        self.connection.set_share_paused(paused);
    }

    /// Starts publishing this device's microphone, muted or live.
    pub(crate) fn publish_microphone(&mut self, muted: bool) {
        self.connection.publish_microphone(muted);
    }

    /// Stops or resumes sending the microphone.
    pub(crate) fn set_muted(&self, muted: bool) {
        self.connection.set_muted(muted);
    }

    /// Whether it dropped and is being made again.
    pub(crate) fn is_reconnecting(&self) -> bool {
        self.health == ConnectionHealth::Reconnecting
    }

    /// Whether this device can't play its sound.
    pub(crate) const fn playback_lost(&self) -> bool {
        self.playback_lost
    }

    /// Waits for the next event of the connection and takes it in; gives
    /// back one that is the call's to take in.
    ///
    /// # Errors
    ///
    /// The connection ended.
    async fn advance(&mut self) -> Result<Option<MediaEvent>, CallError> {
        match self.connection.next_event().await {
            Some(MediaEvent::Reconnecting) => self.health = ConnectionHealth::Reconnecting,
            Some(MediaEvent::Reconnected) => self.health = ConnectionHealth::Up,
            Some(MediaEvent::Voices(voices)) => self.voices = voices,
            Some(MediaEvent::Pictures(pictures)) => self.pictures = pictures,
            Some(MediaEvent::PlaybackLost) => self.playback_lost = true,
            Some(MediaEvent::PlaybackBack) => self.playback_lost = false,
            Some(MediaEvent::Ended(end)) => return Err(CallError::from_media_end(end, &self.host)),
            Some(
                event @ (MediaEvent::MicrophoneSent
                | MediaEvent::MicrophoneNotSent(_)
                | MediaEvent::MicrophoneInterrupted
                | MediaEvent::DeviceFellBack {
                    direction: _,
                    gone: _,
                    now: _,
                }
                | MediaEvent::DeviceReturned {
                    direction: _,
                    device: _,
                }
                | MediaEvent::InputsChanged
                | MediaEvent::CameraSent
                | MediaEvent::CameraNotSent(_)
                | MediaEvent::ShareSent
                | MediaEvent::ShareNotSent(_)
                | MediaEvent::ShareEnded
                | MediaEvent::ShareShowing(_)),
            ) => return Ok(Some(event)),
            None => return Err(CallError::from_media_end(MediaEnd::Unreachable, &self.host)),
        }
        Ok(None)
    }

    /// Sets `key` on the connection.
    pub(crate) fn set_key(&self, key: &MediaKey) {
        self.connection
            .set_key(key.identity.as_str(), key.index, key.key.clone());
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
pub(crate) async fn advance_first(links: &mut [Link]) -> Result<(usize, LinkChange), CallError> {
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
