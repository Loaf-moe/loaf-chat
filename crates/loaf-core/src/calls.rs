//! The account's call: joining a voice channel's call, its status, and
//! leaving it.

/// Call backends and which of them a call's people are on.
mod backends;
/// The keys an encrypted call's senders encrypt with.
mod keys;

use crate::rooms::RoomId;

/// The call the account is in, if any.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CallStatus {
    /// The account is in no call.
    None,
    /// The account is joining or in a call.
    Active(Call),
    /// The last call ended by itself.
    Ended {
        /// The room whose call it was.
        room: RoomId,
        /// Why it ended.
        error: CallError,
    },
}

/// A call the account is joining or in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Call {
    /// The voice channel's room.
    pub room: RoomId,
    /// Whether the call's media is encrypted: the room is.
    pub encrypted: bool,
    /// How far along the connection is.
    pub connection: CallConnection,
    /// Why each backend that can't be connected now can't: the people on
    /// those aren't heard. Empty when everyone is.
    pub unheard: Vec<CallError>,
}

/// How far along a call's connection is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CallConnection {
    /// Not connected yet.
    Joining,
    /// Connected: the others are heard.
    Connected,
    /// The connection dropped and is being made again.
    Reconnecting,
}

/// Why a call couldn't be joined, or ended. `service` and `host` are host
/// names, with any port.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum CallError {
    /// The homeserver advertises no LiveKit transport (MSC4143).
    #[error("{server} advertises no call backend (MSC4143)")]
    NoBackend {
        /// The homeserver's name.
        server: String,
    },
    /// The token service answered with an error.
    #[error("{service} refused the call token: {text} ({code})")]
    TokenRefused {
        /// The token service's host.
        service: String,
        /// The Matrix `errcode`, or the HTTP status.
        code: String,
        /// The service's own text.
        text: String,
    },
    /// The homeserver refused this device's call membership.
    #[error("the homeserver refused the call membership: {text} ({code})")]
    MembershipRefused {
        /// The Matrix `errcode`, or the HTTP status.
        code: String,
        /// The homeserver's own text.
        text: String,
    },
    /// The backend removed this device from the call.
    #[error("removed from the call")]
    Removed,
    /// The backend closed the call.
    #[error("the call was closed")]
    CallClosed,
    /// The homeserver gave no answer.
    #[error("can't reach {server}")]
    HomeserverUnreachable {
        /// The homeserver's name.
        server: String,
    },
    /// The token service gave no answer.
    #[error("can't reach {service}")]
    TokenServiceUnreachable {
        /// The token service's host.
        service: String,
    },
    /// The backend gave no answer, or stopped answering.
    #[error("can't reach {host}")]
    BackendUnreachable {
        /// The backend's host.
        host: String,
    },
    /// The room is no voice channel the account has joined.
    #[error("not a voice channel the account is in")]
    NotAVoiceChannel,
    /// Anything with no variant of its own, whole.
    #[error("{text} ({code})")]
    Other {
        /// The code it came with.
        code: String,
        /// Its own text.
        text: String,
    },
}
