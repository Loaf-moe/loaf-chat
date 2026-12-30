//! Fetching an image a message shows.

use crate::session::{Refusal, Unreachable};

use super::rows::PixelSize;

/// Which picture of an image to fetch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageWanted {
    /// One to show at about this size: the server's thumbnail of an
    /// unencrypted image, the sender's thumbnail of an encrypted one, or
    /// its file when it has none.
    Preview(PixelSize),
    /// The file itself.
    Full,
}

/// Why an image couldn't be fetched.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum MediaError {
    /// The server gave no Matrix answer.
    #[error(transparent)]
    CouldntReach(Unreachable),
    /// The server refused, with its answer kept whole.
    #[error("the server refused: {} ({})", .0.code, .0.message)]
    Refused(Refusal),
    /// The file arrived, but its key or hash doesn't match it.
    #[error("the image couldn't be decrypted: {message}")]
    Undecryptable {
        /// matrix-sdk's own text.
        message: String,
    },
    /// matrix-sdk failed on this device; this is its own text.
    #[error("{message}")]
    Sdk {
        /// matrix-sdk's own text.
        message: String,
    },
}
