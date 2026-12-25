//! A room's id, held as ruma's own, so every id the core holds is one the
//! SDK takes and every id the SDK hands out is one the core holds.

use matrix_sdk::ruma::{IdParseError, OwnedRoomId, RoomId as SdkRoomId};
use serde::{Deserialize, Serialize};

/// A Matrix room id such as `!abc:example.org`: a `!` and the room's
/// opaque name. Rooms and spaces both have one.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct RoomId(OwnedRoomId);

impl RoomId {
    /// The id as Matrix writes it: `!abc:example.org`.
    #[must_use]
    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }

    /// The id as the SDK takes it.
    pub(crate) fn sdk(&self) -> &SdkRoomId {
        &self.0
    }
}

impl TryFrom<&str> for RoomId {
    type Error = InvalidRoomId;

    /// Reads a room id by ruma's rule, as matrix-sdk builds it: it starts
    /// with `!` and holds no NUL.
    fn try_from(text: &str) -> Result<Self, InvalidRoomId> {
        Ok(Self(OwnedRoomId::try_from(text)?))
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
        room.0.into()
    }
}

impl From<&SdkRoomId> for RoomId {
    /// An id the SDK holds, which ruma has already checked.
    fn from(room: &SdkRoomId) -> Self {
        Self(room.to_owned())
    }
}

/// Why text isn't a room id like `!abc:example.org`.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum InvalidRoomId {
    /// It doesn't start with `!`, as an alias or a name doesn't.
    #[error("a room id starts with !")]
    MissingBang,
    /// A NUL character somewhere inside it.
    #[error("a room id holds no NUL character")]
    HasNul,
    /// ruma refused it by a rule with no variant here; `reason` is ruma's
    /// own text.
    #[error("that isn't a room id: {reason}")]
    Other { reason: String },
}

impl From<IdParseError> for InvalidRoomId {
    /// The rule `error` says the text breaks.
    fn from(error: IdParseError) -> Self {
        if error == IdParseError::MissingLeadingSigil {
            Self::MissingBang
        } else if error == IdParseError::InvalidCharacters {
            Self::HasNul
        } else {
            Self::Other {
                reason: error.to_string(),
            }
        }
    }
}

#[cfg(test)]
mod unit_tests {
    use super::*;

    #[test]
    fn a_room_id_is_what_ruma_takes_as_one() {
        assert_eq!(RoomId::try_from("!a:x").unwrap().as_str(), "!a:x");
        // Room version 12 ids carry no server.
        assert_eq!(RoomId::try_from("!31hneApxJ_1o").unwrap().as_str(), "!31hneApxJ_1o");
        for (text, why) in [
            ("a:x", InvalidRoomId::MissingBang),
            ("", InvalidRoomId::MissingBang),
            (" !a:x", InvalidRoomId::MissingBang),
            ("!a\0:x", InvalidRoomId::HasNul),
        ] {
            assert_eq!(RoomId::try_from(text), Err(why), "{text:?}");
        }
    }

    #[test]
    fn every_id_ruma_takes_is_a_room_id_and_back() {
        for text in ["!", "!a b:x", "!a:x ", "!31hneApxJ_1o"] {
            let sdk = <&SdkRoomId>::try_from(text).unwrap();
            let room = RoomId::try_from(text).unwrap();
            assert_eq!(RoomId::from(sdk), room, "{text:?}");
            assert_eq!(room.sdk(), sdk, "{text:?}");
        }
    }
}
