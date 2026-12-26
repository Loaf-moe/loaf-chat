//! What carries a call's media, and why it couldn't.

use async_trait::async_trait;

/// Carries a call's media: connects to a call backend and plays what the
/// people on it send.
#[async_trait]
pub trait MediaEngine: Send + Sync {
    /// Connects to the backend at `url` with `token`, subscribes to
    /// everyone's audio and plays it, decrypting it as `encryption` says.
    /// Resolves once connected, after the engine's own tries. Dropping the
    /// future before it resolves gives the connection up and leaves nothing
    /// connected: that is how a join is abandoned.
    ///
    /// # Errors
    ///
    /// [`MediaError::Unreachable`] when the backend can't be reached;
    /// [`MediaError::NoAudioOutput`] when this machine has no audio output
    /// or it can't be opened;
    /// [`MediaError::Other`] for anything else the engine reports.
    async fn connect(
        &self,
        url: &str,
        token: &str,
        encryption: MediaEncryption,
    ) -> Result<Box<dyn MediaConnection>, MediaError>;
}

/// How a call's media is encrypted between the people in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaEncryption {
    /// It isn't: the backends can hear the call.
    None,
    /// Each sender encrypts its frames with a key of its own, which
    /// [`MediaConnection::set_key`] sets.
    PerSender,
}

/// A connection to one call backend.
#[async_trait]
pub trait MediaConnection: Send + Sync {
    /// Sets the key the participant `identity` encrypts its frames with,
    /// at `index` of its key ring.
    fn set_key(&self, identity: &str, index: u8, key: Vec<u8>);
    /// What happens to the connection next; `None` once it has ended. No
    /// event is lost when the future is dropped before it resolves.
    async fn next_event(&mut self) -> Option<MediaEvent>;
    /// Stops playing the backend's audio at once, then leaves the backend,
    /// which can take any length of time.
    async fn disconnect(self: Box<Self>);
}

/// Something that happened to a connection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MediaEvent {
    /// The connection dropped and the engine is connecting again.
    Reconnecting,
    /// The connection is back.
    Reconnected,
    /// The connection is over.
    Ended(MediaEnd),
}

/// Why a connection ended by itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MediaEnd {
    /// The engine gave up reconnecting.
    Unreachable,
    /// The backend removed this device.
    Removed,
    /// The backend closed the call.
    Closed,
    /// This device joined the same call a second time, and the backend
    /// keeps the newer connection.
    JoinedElsewhere,
    /// Anything else.
    Other {
        /// The engine's own words.
        message: String,
    },
}

/// Why a connection couldn't be made.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum MediaError {
    /// The backend gave no answer.
    #[error("can't reach the call backend")]
    Unreachable,
    /// This machine has no audio output, or it couldn't be opened.
    #[error("the audio output couldn't be opened: {message}")]
    NoAudioOutput {
        /// The engine's own words.
        message: String,
    },
    /// Anything else.
    #[error("the call backend failed: {message}")]
    Other {
        /// The engine's own words.
        message: String,
    },
}
