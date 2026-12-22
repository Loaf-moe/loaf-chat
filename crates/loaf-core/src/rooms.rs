//! The account's spaces, channels and conversations, as lists that stay
//! current while sync runs.

/// Every way the sync and the lists can fail.
mod error;
/// A list's rows now and each change to them.
mod live_list;
/// A room's id, held as ruma's own.
mod room_id;
/// A space's rows, direct rooms grouped by person, and names that stand in.
mod rows;
/// With `room_id`, the only places in `rooms` that touch matrix-sdk's types.
mod sdk;
/// The signed-in account's sync, started and stopped by the session.
mod service;
/// The sync state the apps show and how it is derived.
mod sync;

pub use error::{SyncFailure, SyncSetupError};
pub use eyeball_im::VectorDiff;
pub(crate) use live_list::reconcile;
pub use live_list::{Keyed, LiveList};
pub use room_id::{InvalidRoomId, RoomId};
pub(crate) use rows::name_or_local_part;
pub(crate) use sdk::RecentRooms;
#[cfg(any(test, feature = "test-support"))]
pub(crate) use sdk::kept_space_rows;
pub(crate) use service::{AbortOnDrop, RoomsService};
pub use sync::{Progress, Reachability, RequiredFeature, SyncState, SyncStates};

use alloc::sync::Arc;
use core::fmt;

use serde::{Deserialize, Serialize};

use crate::session::{DeviceId, Ended, Session, UserId};
use crate::timeline::Timeline;

/// The signed-in account's rooms and their sync. Once the account has been
/// signed out, its calls say so and everything it handed out has ended.
/// Every list comes as inserts, removes and sets, so a row that appears is
/// one insert and a row that goes is one remove.
#[derive(Clone)]
pub struct Rooms {
    /// Holds the signed-in account's sync.
    session: Arc<Session>,
    /// Which sign-in this is.
    device: DeviceId,
}

impl Rooms {
    /// The rooms of the sign-in that made `device`.
    pub(crate) const fn new(session: Arc<Session>, device: DeviceId) -> Self {
        Self { session, device }
    }

    /// The sync state now and as it changes; its first `next()` yields the
    /// current state at once, and `next()` is `None` once the account has
    /// been signed out.
    ///
    /// # Errors
    ///
    /// [`Ended`] when the account has already been signed out.
    pub fn sync(&self) -> Result<SyncStates, Ended> {
        Ok(self.session.rooms_of(&self.device)?.states())
    }

    /// The top-level spaces the account has joined, in the order the
    /// account gives them (MSC3230), then by id: the rail.
    ///
    /// # Errors
    ///
    /// [`Ended`] when the account has already been signed out.
    pub fn spaces(&self) -> Result<LiveList<Space>, Ended> {
        Ok(self.session.rooms_of(&self.device)?.spaces())
    }

    /// The rows of the space `id`: its own channels, then each category
    /// with its channels, joined or not. Holds the rows it showed last at
    /// once, offline too, and the server's once they arrive; asks the
    /// server for the space's hierarchy, and keeps the rows current, only
    /// while the list is held. An empty list that has ended when `id`
    /// isn't a space the account has joined.
    ///
    /// # Errors
    ///
    /// [`Ended`] when the account has already been signed out.
    pub fn space(&self, id: &RoomId) -> Result<LiveList<SpaceRow>, Ended> {
        Ok(self.session.rooms_of(&self.device)?.space(id))
    }

    /// Home's direct messages, most recent first: a person's only room, a
    /// person with several rooms over each of them, and group chats.
    ///
    /// # Errors
    ///
    /// [`Ended`] when the account has already been signed out.
    pub fn direct_messages(&self) -> Result<LiveList<DirectRow>, Ended> {
        Ok(self.session.rooms_of(&self.device)?.direct_messages())
    }

    /// Home's named rooms, by name: the joined rooms that are no direct
    /// message and inside none of the account's joined spaces.
    ///
    /// # Errors
    ///
    /// [`Ended`] when the account has already been signed out.
    pub fn home_rooms(&self) -> Result<LiveList<Channel>, Ended> {
        Ok(self.session.rooms_of(&self.device)?.home_rooms())
    }

    /// The messages of `room`, kept current for as long as the timeline is
    /// held. `None` when `room` isn't a room the account has joined.
    ///
    /// # Errors
    ///
    /// [`Ended`] when the account has already been signed out.
    pub fn timeline(&self, room: &RoomId) -> Result<Option<Timeline>, Ended> {
        Ok(self.session.rooms_of(&self.device)?.timeline(room))
    }
}

// Shows the sign-in the rooms belong to.
impl fmt::Debug for Rooms {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Rooms")
            .field("device", &self.device)
            .finish_non_exhaustive()
    }
}

/// A space: a room that lists rooms and other spaces.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Space {
    /// The space's room.
    pub id: RoomId,
    /// The space's name, or what stands in for one.
    pub name: String,
}

/// A room listed by its name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Channel {
    /// The room.
    pub id: RoomId,
    /// The room's name, or what stands in for one.
    pub name: String,
    /// Whether the account is in the room; a space also lists rooms it
    /// isn't in.
    pub joined: bool,
    /// Whether people write in it or talk in it. Rows kept before channels
    /// had a kind read as text.
    #[serde(default)]
    pub kind: ChannelKind,
}

/// What a channel is for.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ChannelKind {
    /// A room people write in.
    #[default]
    Text,
    /// A room people talk in (MSC3417), with the people in its call.
    Voice {
        /// The people in the call, who joined first first. Empty for a
        /// room the account isn't in, whose call it can't see.
        in_call: Vec<Participant>,
    },
}

/// Someone in a voice channel's call.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Participant {
    /// Their account.
    pub user: UserId,
    /// Their display name in the room, or their user id's local part.
    pub name: String,
}

/// One row of a space: a category's heading or a channel.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum SpaceRow {
    /// A space inside the space, heading the channels that follow it.
    Category {
        /// The category's space.
        id: RoomId,
        /// The category's name after its parents': `["Projects", "Archive"]`.
        path: Vec<String>,
        /// Whether the account is in the category's space.
        joined: bool,
    },
    /// A room in the space or in the category above it.
    Channel(Channel),
}

/// One row of Home's direct messages.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DirectRow {
    /// A person's only direct room, or a group chat.
    Conversation {
        /// The room.
        room: RoomId,
        /// The person's name, or the group's people.
        name: String,
        /// Whether it is with one person or several.
        kind: ConversationKind,
    },
    /// The label over a person's several direct rooms.
    Person {
        /// The person.
        user: UserId,
        /// Their name, or their user id's local part.
        name: String,
    },
    /// One of those rooms.
    Nested {
        /// The room.
        room: RoomId,
        /// The room's own name; `None` when it has none.
        name: Option<String>,
    },
}

/// Whether a conversation is with one person or several.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConversationKind {
    /// A direct room with one person.
    Person {
        /// The person.
        user: UserId,
    },
    /// A room with several people, or with none named as direct.
    Group,
}

impl Keyed for Space {
    /// The space's room.
    type Key = RoomId;

    fn key(&self) -> RoomId {
        self.id.clone()
    }
}

impl Keyed for Channel {
    /// The room.
    type Key = RoomId;

    fn key(&self) -> RoomId {
        self.id.clone()
    }
}

impl Keyed for SpaceRow {
    /// The room, and its path when it is a category.
    type Key = (RoomId, Option<Vec<String>>);

    fn key(&self) -> Self::Key {
        match self {
            Self::Category { id, path, joined: _ } => (id.clone(), Some(path.clone())),
            Self::Channel(channel) => (channel.id.clone(), None),
        }
    }
}

/// What tells one row of Home's direct messages from another.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum DirectKey {
    /// A conversation's room, or one nested under a person.
    Room(RoomId),
    /// The person a label is for.
    Person(UserId),
}

impl Keyed for DirectRow {
    /// The room, or the person a label is for.
    type Key = DirectKey;

    fn key(&self) -> DirectKey {
        match self {
            Self::Conversation { room, name: _, kind: _ } | Self::Nested { room, name: _ } => {
                DirectKey::Room(room.clone())
            }
            Self::Person { user, name: _ } => DirectKey::Person(user.clone()),
        }
    }
}

#[cfg(test)]
mod unit_tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_channel_kept_without_a_kind_reads_as_text() {
        let kept = json!({ "id": "!a:x", "name": "a", "joined": true });
        let channel: Channel = serde_json::from_value(kept).unwrap();
        assert_eq!(channel.kind, ChannelKind::Text);
    }
}
