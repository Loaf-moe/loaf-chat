//! How far a room's messages have loaded, and why a load failed.

use eyeball::{SharedObservable, Subscriber};

use crate::session::{Refusal, Unreachable};

/// How far a room's messages have loaded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TimelineState {
    /// The room's newest messages: the ones it opens on.
    pub newest: Load,
    /// The messages before the oldest one held.
    pub older: OlderLoad,
}

impl TimelineState {
    /// A timeline that has just been opened.
    pub(crate) const fn opening() -> Self {
        Self {
            newest: Load::Loading,
            older: OlderLoad::More,
        }
    }
}

/// Whether the room's newest messages have loaded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Load {
    /// Loading; nothing to show yet.
    Loading,
    /// Loaded: the rows are the room's newest messages, or it has none.
    Loaded,
    /// The last try failed; another follows by itself.
    Failed(LoadError),
}

/// Whether the messages before the oldest one held have loaded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OlderLoad {
    /// There may be more, and none is being loaded.
    More,
    /// A page of them is loading.
    Loading,
    /// The last try at a page failed; another follows by itself.
    Failed(LoadError),
    /// The oldest row is the room's first event.
    Start,
}

/// Why a room's messages didn't load.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum LoadError {
    /// The server gave no Matrix answer.
    #[error(transparent)]
    CouldntReach(#[from] Unreachable),
    /// The server's answer, kept whole.
    #[error("messages refused: {0}")]
    Refused(Refusal),
    /// matrix-sdk failed on this device; `message` is its own text.
    #[error("couldn't load messages: {message}")]
    Sdk {
        /// The SDK's own text.
        message: String,
    },
}

/// A timeline's load state now and as it changes.
pub struct TimelineStates {
    /// The state, as the timeline publishes it.
    states: Subscriber<TimelineState>,
}

impl TimelineStates {
    /// The states `states` publishes.
    pub(crate) const fn new(states: Subscriber<TimelineState>) -> Self {
        Self { states }
    }

    /// States whose [`Self::next`] is `None` at once, for a timeline
    /// whose account has signed out. [`Self::get`] reads a timeline just
    /// opened.
    pub(crate) fn ended() -> Self {
        Self::new(SharedObservable::new(TimelineState::opening()).subscribe_reset())
    }

    /// The state now.
    #[must_use]
    pub fn get(&self) -> TimelineState {
        self.states.get()
    }

    /// The current state at once on the first call; each later call waits
    /// for a change. `None` once the timeline has ended.
    pub async fn next(&mut self) -> Option<TimelineState> {
        self.states.next().await
    }
}
