//! What became of a message the account sent, and why sending failed.

use crate::session::{Refusal, Unreachable};

use super::rows::EventId;

/// What became of a message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Delivery {
    /// The server holds it, as this event.
    Sent(EventId),
    /// It is queued or on its way.
    Sending(Unsent),
    /// It didn't go. It stays queued until it is sent again or deleted.
    Failed(Unsent, SendError),
}

/// A message of the account's that the server doesn't hold yet.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Unsent(String);

impl Unsent {
    /// The unsent message with the transaction id `transaction`.
    pub(crate) fn new(transaction: impl Into<String>) -> Self {
        Self(transaction.into())
    }

    /// The transaction id the message is queued under.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Why a message wasn't sent.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SendError {
    /// The server gave no Matrix answer.
    #[error(transparent)]
    CouldntReach(#[from] Unreachable),
    /// The server's answer, kept whole.
    #[error("message refused: {0}")]
    Refused(Refusal),
    /// matrix-sdk failed on this device; `message` is its own text.
    #[error("couldn't send the message: {message}")]
    Sdk {
        /// The SDK's own text.
        message: String,
    },
}

/// Why a message wasn't queued, sent again or deleted.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum QueueError {
    /// The timeline was dropped, or the account signed out.
    #[error("the room's timeline has ended")]
    Ended,
    /// The message was already sent or deleted.
    #[error("the message was already sent or deleted")]
    Gone,
    /// matrix-sdk failed on this device; `message` is its own text.
    #[error("the send queue failed: {message}")]
    Sdk {
        /// The SDK's own text.
        message: String,
    },
    /// The message a reply answers couldn't be read, so the reply wasn't
    /// queued; `message` is the SDK's own text.
    #[error("the message this replies to couldn't be read: {message}")]
    Replied {
        /// The SDK's own text.
        message: String,
    },
}
