//! Every way the sync and the lists can fail, as types a caller matches on.
//! Each source of a failure has its own variant, and what it said arrives
//! whole.

use super::RoomId;
use crate::session::{Refusal, Unreachable};

/// Why the sync couldn't be set up on the account's store.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SyncSetupError {
    /// matrix-sdk-ui's sync service wouldn't build on the store.
    #[error("couldn't set up sync on the account's store: {0}")]
    SyncService(#[from] SyncFailure),
    /// The room list wouldn't hand out its list of every room; `message`
    /// is matrix-sdk-ui's own text.
    #[error("couldn't set up sync on the account's store: the room list wouldn't open: {message}")]
    RoomList { message: String },
    /// The store wouldn't answer; `message` is matrix-sdk's own text.
    #[error("couldn't set up sync on the account's store: the store wouldn't answer: {message}")]
    Store { message: String },
}

/// The part of matrix-sdk-ui's sync service that failed, each with the
/// SDK's own text.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SyncFailure {
    /// The room list's sync.
    #[error("the room list's sync failed: {message}")]
    RoomList { message: String },
    /// The encryption sync.
    #[error("the encryption sync failed: {message}")]
    EncryptionSync { message: String },
    /// The task that watches over both.
    #[error("the sync's supervisor failed: {message}")]
    Supervisor { message: String },
}

/// A space's hierarchy couldn't be loaded.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("couldn't load the hierarchy of {}: {cause}", space.as_str())]
pub(crate) struct HierarchyError {
    /// The space whose hierarchy was asked for.
    pub space: RoomId,
    /// What stopped it.
    pub cause: HierarchyFailure,
}

/// Why a hierarchy call failed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub(crate) enum HierarchyFailure {
    /// The server gave no Matrix answer.
    #[error(transparent)]
    CouldntReach(#[from] Unreachable),
    /// The server's answer, kept whole.
    #[error("the server refused: {0}")]
    Refused(Refusal),
    /// matrix-sdk failed on this device; `message` is its own text.
    #[error("{message}")]
    Sdk {
        /// matrix-sdk's text for the failure.
        message: String,
    },
}
