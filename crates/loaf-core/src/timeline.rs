//! A room's messages, as rows ready to draw that stay current.

/// The rows, and how days and runs are worked out.
mod rows;
/// The only place in `timeline` that touches matrix-sdk's types.
mod sdk;

pub use rows::{
    Date, Emote, EventId, Message, MessageContent, Notice, RowKey, RunPlace, Sender, Text, TimelineRow, Timestamp,
    Unknown,
};
pub(crate) use sdk::JoinedRoom;

use alloc::sync::{Arc, Weak};
use core::fmt;
use std::sync::{Mutex, MutexGuard, PoisonError};

use eyeball_im::ObservableVector;

use crate::rooms::{AbortOnDrop, LiveList, reconcile};
use rows::rows_of;
use sdk::LiveTimeline;

/// A room's messages, kept current for as long as this is held. Dropping
/// it stops the work and ends every list it handed out; so does signing
/// out.
pub struct Timeline {
    /// What the task that follows the room keeps; gone once the task is.
    shared: Weak<Shared>,
    /// The task that follows the room; `None` for a timeline that has
    /// ended.
    task: Option<AbortOnDrop>,
}

/// What a timeline's task keeps current.
#[derive(Default)]
struct Shared {
    /// The room's rows, oldest first.
    rows: Mutex<ObservableVector<TimelineRow>>,
}

impl Timeline {
    /// A timeline with no rows, whose lists have ended.
    pub(crate) const fn ended() -> Self {
        Self {
            shared: Weak::new(),
            task: None,
        }
    }

    /// A timeline of `room` and the work that keeps it current, for the
    /// caller to run in a task and hand back with [`Self::holding`].
    pub(crate) fn following(room: JoinedRoom) -> (Self, impl Future<Output = ()> + Send + 'static) {
        let shared = Arc::new(Shared::default());
        let timeline = Self {
            shared: Arc::downgrade(&shared),
            task: None,
        };
        (timeline, follow(room, shared))
    }

    /// The same timeline, stopping `task` when it is dropped.
    pub(crate) fn holding(self, task: AbortOnDrop) -> Self {
        Self {
            shared: self.shared,
            task: Some(task),
        }
    }

    /// The room's rows, oldest first: each day that has messages, then
    /// its messages and emotes. The list ends when this timeline is
    /// dropped or the account signs out.
    #[must_use]
    pub fn rows(&self) -> LiveList<TimelineRow> {
        self.shared
            .upgrade()
            .map_or_else(LiveList::ended, |shared| LiveList::from(&*lock(&shared.rows)))
    }
}

// Shows whether the timeline still follows its room.
impl fmt::Debug for Timeline {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Timeline")
            .field("following", &self.task.is_some())
            .finish_non_exhaustive()
    }
}

/// Keeps `shared` showing `room`'s messages until the room's timeline
/// ends. Dropping this drops the rows, which ends their lists.
async fn follow(room: JoinedRoom, shared: Arc<Shared>) {
    let timeline = match LiveTimeline::build(&room).await {
        Ok(timeline) => timeline,
        Err(error) => {
            tracing::warn!(%error, "couldn't open a room's timeline");
            return;
        }
    };
    timeline
        .follow(|items| reconcile(&mut lock(&shared.rows), rows_of(&items)))
        .await;
}

/// Locks `mutex`, whether or not a holder panicked.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
