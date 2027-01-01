//! An event's source: its JSON as the server sent it.

/// An event as the server sent it, and the latest edit of it, each as
/// pretty-printed JSON. An encrypted event shows decrypted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EventSource {
    /// The event that made the row.
    pub original: String,
    /// The latest edit of it, when it was edited.
    pub latest_edit: Option<String>,
}

/// Why an event's source isn't shown.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SourceError {
    /// The timeline was dropped, or the account signed out.
    #[error("the room's timeline has ended")]
    Ended,
    /// The server took the account's event, but hasn't sent its copy back
    /// yet.
    #[error("the server hasn't sent its copy of the event back yet")]
    NotEchoed,
    /// The room's timeline doesn't hold the event any more.
    #[error("the room's timeline no longer holds the event")]
    NotInTimeline,
    /// The timeline holds the event without the server's copy of it: it
    /// was deleted.
    #[error("the server's copy of the event isn't held; it was deleted")]
    NotHeld,
}
