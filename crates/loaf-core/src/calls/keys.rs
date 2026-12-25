//! Media keys: what each sender in an encrypted call encrypts its frames
//! with, sent to the call's devices as `io.element.call.encryption_keys`.

use matrix_sdk::ruma::RoomId as SdkRoomId;
use matrix_sdk::ruma::serde::Base64;
use serde::Deserialize;
use serde_json::Value;

use crate::rooms::RoomId;
use crate::session::UserId;

/// The to-device event type media keys arrive as.
pub(crate) const MEDIA_KEY_EVENT: &str = "io.element.call.encryption_keys";

/// One sender's key for one call.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct MediaKey {
    /// The room whose call the key is for.
    pub room: RoomId,
    /// Who sent it.
    pub sender: UserId,
    /// The sender's identity on the backend: `{user_id}:{device_id}`.
    pub identity: String,
    /// Which of the sender's keys this is.
    pub index: u8,
    /// The key itself.
    pub key: Vec<u8>,
}

/// The content of a media key event.
#[derive(Deserialize)]
struct KeyContent {
    /// The room whose call the key is for.
    room_id: String,
    /// Which of the sender's devices encrypts with it.
    member: KeyMember,
    /// The key and its index.
    keys: IndexedKey,
}

/// The device a media key belongs to.
#[derive(Deserialize)]
struct KeyMember {
    /// The device's id, as the sender claims it.
    claimed_device_id: String,
}

/// A key and where it sits in the sender's key ring.
#[derive(Deserialize)]
struct IndexedKey {
    /// 0 to 255.
    index: u8,
    /// The key, base64.
    key: Base64,
}

impl MediaKey {
    /// Reads the key in `content`, the content of a media key event that
    /// `sender` sent. `None` for content that isn't a key: a field
    /// missing, an empty device id, an index past 255, a key that isn't base64.
    pub(crate) fn read(sender: &UserId, content: &Value) -> Option<Self> {
        let content = KeyContent::deserialize(content).ok()?;
        if content.member.claimed_device_id.is_empty() {
            return None;
        }
        Some(Self {
            room: RoomId::try_from(content.room_id).ok()?,
            sender: sender.clone(),
            identity: format!("{}:{}", sender.as_str(), content.member.claimed_device_id),
            index: content.keys.index,
            key: content.keys.key.into_inner(),
        })
    }

    /// Whether the key is for the call of `room`.
    pub(crate) fn is_for(&self, room: &SdkRoomId) -> bool {
        self.room.as_str() == room.as_str()
    }
}

#[cfg(test)]
mod unit_tests {
    use serde_json::json;

    use super::*;

    fn sender() -> UserId {
        UserId::try_from("@a:x.example").unwrap()
    }

    fn content(index: u64, key: &str) -> Value {
        json!({
            "room_id": "!v:x.example",
            "member": { "claimed_device_id": "DEV" },
            "keys": { "index": index, "key": key },
        })
    }

    #[test]
    fn a_key_is_read_for_its_senders_device() {
        let key = MediaKey::read(&sender(), &content(3, "AAECAw")).unwrap();
        assert_eq!(key.room.as_str(), "!v:x.example");
        assert_eq!(key.identity, "@a:x.example:DEV");
        assert_eq!(key.index, 3);
        assert_eq!(key.key, [0, 1, 2, 3]);
    }

    #[test]
    fn an_index_past_255_is_no_key() {
        assert!(MediaKey::read(&sender(), &content(256, "AAECAw")).is_none());
    }

    #[test]
    fn a_key_that_isnt_base64_is_no_key() {
        assert!(MediaKey::read(&sender(), &content(0, "not base64!")).is_none());
    }

    #[test]
    fn a_key_with_no_claimed_device_is_no_key() {
        let mut content = content(0, "AAECAw");
        content["member"] = json!({});
        assert!(MediaKey::read(&sender(), &content).is_none());
        content["member"] = json!({ "claimed_device_id": "" });
        assert!(MediaKey::read(&sender(), &content).is_none());
    }
}
