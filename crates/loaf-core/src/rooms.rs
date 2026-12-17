//! The account's spaces, channels and conversations, as lists that stay
//! current while sync runs.

/// A list's rows now and each change to them.
mod live_list;
/// The account's own profile, as the profile card shows it.
mod profile;
/// A space's rows, direct rooms grouped by person, and names that stand in.
mod rows;
/// The only place in `rooms` that touches matrix-sdk's types.
mod sdk;
/// The signed-in account's sync, started and stopped by the session.
mod service;
/// The sync state the apps show and how it is derived.
mod sync;

pub use live_list::{Keyed, LiveList};
pub use profile::{Profile, Profiles};
#[cfg(any(test, feature = "test-support"))]
pub(crate) use sdk::{break_sync_setup, kept_space_rows};
pub(crate) use service::{RoomsService, SyncSetupError};
pub use sync::{Progress, Reachability, RequiredFeature, SyncState, SyncStates};

use alloc::sync::Arc;
use core::fmt;

use serde::{Deserialize, Serialize};

use crate::session::{DeviceId, Session, UserId};

/// The signed-in account's rooms and their sync. Once the account has been
/// signed out, everything it hands out has ended. Every list comes as
/// inserts, removes and sets, so a row that appears is one insert and a row
/// that goes is one remove.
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
    /// current state at once. Once the account has been signed out, `next()`
    /// is `None`.
    #[must_use]
    pub fn sync(&self) -> SyncStates {
        self.session
            .rooms_of(&self.device)
            .map_or_else(SyncStates::ended, |rooms| rooms.states())
    }

    /// The top-level spaces the account has joined, in the order the
    /// account gives them (MSC3230), then by id: the rail.
    #[must_use]
    pub fn spaces(&self) -> LiveList<Space> {
        self.session
            .rooms_of(&self.device)
            .map_or_else(LiveList::ended, |rooms| rooms.spaces())
    }

    /// The rows of the space `id`: its own channels, then each category
    /// with its channels, joined or not. Holds the rows it showed last at
    /// once, offline too, and the server's once they arrive; asks the
    /// server for the space's hierarchy, and keeps the rows current, only
    /// while the list is held. An empty list that has ended when `id`
    /// isn't a space the account has joined.
    #[must_use]
    pub fn space(&self, id: &RoomId) -> LiveList<SpaceRow> {
        self.session
            .rooms_of(&self.device)
            .map_or_else(LiveList::ended, |rooms| rooms.space(id))
    }

    /// Home's direct messages, most recent first: a person's only room, a
    /// person with several rooms over each of them, and group chats.
    #[must_use]
    pub fn direct_messages(&self) -> LiveList<DirectRow> {
        self.session
            .rooms_of(&self.device)
            .map_or_else(LiveList::ended, |rooms| rooms.direct_messages())
    }

    /// Home's named rooms, by name: the joined rooms that are no direct
    /// message and inside none of the account's joined spaces.
    #[must_use]
    pub fn home_rooms(&self) -> LiveList<Channel> {
        self.session
            .rooms_of(&self.device)
            .map_or_else(LiveList::ended, |rooms| rooms.home_rooms())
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

/// A Matrix room id such as `!abc:example.org`: a `!` and the room's
/// opaque name. Rooms and spaces both have one.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct RoomId(String);

impl RoomId {
    /// The id as Matrix writes it: `!abc:example.org`.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<&str> for RoomId {
    type Error = InvalidRoomId;

    /// Reads a room id; whitespace around it is ignored.
    fn try_from(text: &str) -> Result<Self, InvalidRoomId> {
        let id = text.trim();
        let rest = id.strip_prefix('!').ok_or(InvalidRoomId::MissingBang)?;
        if rest.is_empty() {
            return Err(InvalidRoomId::Empty);
        }
        if rest.chars().any(char::is_whitespace) {
            return Err(InvalidRoomId::HasSpaces);
        }
        Ok(Self(id.to_owned()))
    }
}

impl TryFrom<String> for RoomId {
    type Error = InvalidRoomId;

    /// Reads a room id, as from `&str`.
    fn try_from(text: String) -> Result<Self, InvalidRoomId> {
        Self::try_from(text.as_str())
    }
}

impl From<RoomId> for String {
    /// The id as Matrix writes it.
    fn from(room: RoomId) -> Self {
        room.0
    }
}

/// Why text isn't a room id like `!abc:example.org`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum InvalidRoomId {
    /// It doesn't start with `!`, as an alias or a name doesn't.
    #[error("a room id starts with !")]
    MissingBang,
    /// Nothing after the `!`.
    #[error("a room id has a name after the !")]
    Empty,
    /// Whitespace somewhere inside it.
    #[error("a room id has no spaces")]
    HasSpaces,
}

/// A space: a room that lists rooms and other spaces.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConversationKind {
    /// A direct room with one person.
    Person,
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

impl Keyed for DirectRow {
    /// The room, or the person a label is for.
    type Key = Result<RoomId, UserId>;

    fn key(&self) -> Self::Key {
        match self {
            Self::Conversation { room, name: _, kind: _ } | Self::Nested { room, name: _ } => Ok(room.clone()),
            Self::Person { user, name: _ } => Err(user.clone()),
        }
    }
}

#[cfg(test)]
mod unit_tests {
    use super::*;

    #[test]
    fn a_room_id_needs_its_bang_and_a_name() {
        assert_eq!(RoomId::try_from(" !a:x ").unwrap().as_str(), "!a:x");
        // Room version 12 ids carry no server.
        assert_eq!(RoomId::try_from("!31hneApxJ_1o").unwrap().as_str(), "!31hneApxJ_1o");
        for (text, why) in [
            ("a:x", InvalidRoomId::MissingBang),
            ("", InvalidRoomId::MissingBang),
            ("!", InvalidRoomId::Empty),
            ("!a b:x", InvalidRoomId::HasSpaces),
        ] {
            assert_eq!(RoomId::try_from(text), Err(why), "{text:?}");
        }
    }
}
