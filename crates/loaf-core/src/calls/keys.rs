//! Media keys: what each sender in an encrypted call encrypts its frames
//! with, sent to the call's devices as `io.element.call.encryption_keys`.
//!
//! The content is the one matrix-js-sdk 45.4.0 (which Element Call 0.30.2
//! pins) sends devices whose membership is a state event, in
//! `ToDeviceKeyTransport.ts`: `room_id`, `member_id`, `media_key` (`index`
//! and `key`, base64), and `member.claimed_device_id`; with `keys` and
//! `member.id`, the older names of `media_key` and `member_id`, beside
//! them for clients that read those.

use core::{fmt, mem};

use matrix_sdk::ruma::RoomId as SdkRoomId;
use matrix_sdk::ruma::serde::Base64;
use matrix_sdk::ruma::serde::base64::Standard;
use serde::Deserialize;
use serde_json::{Value, json};

use super::identity::MediaIdentity;
use crate::rooms::RoomId;
use crate::session::UserId;

/// The to-device event type media keys arrive as.
pub(crate) const MEDIA_KEY_EVENT: &str = "io.element.call.encryption_keys";

/// One sender's key for one call.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct MediaKey {
    /// The room whose call the key is for.
    pub room: RoomId,
    /// Who sent it.
    pub sender: UserId,
    /// The id of the sender's device that encrypts with it.
    pub device: String,
    /// That device's identity on the backend.
    pub identity: MediaIdentity,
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
    media_key: Option<IndexedKey>,
    /// The key and its index, under the name older clients send it by.
    keys: Option<IndexedKey>,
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
        let key = content.media_key.or(content.keys)?;
        Some(Self {
            room: RoomId::try_from(content.room_id).ok()?,
            sender: sender.clone(),
            identity: MediaIdentity::new(sender, &content.member.claimed_device_id),
            device: content.member.claimed_device_id,
            index: key.index,
            key: key.key.into_inner(),
        })
    }

    /// The key at `index` that the device `device` of `sender` encrypts
    /// with in `room`'s call.
    pub(crate) fn of_device(room: &RoomId, sender: &UserId, device: &str, index: u8, key: Vec<u8>) -> Self {
        Self {
            room: room.clone(),
            sender: sender.clone(),
            device: device.to_owned(),
            identity: MediaIdentity::new(sender, device),
            index,
            key,
        }
    }

    /// The content of the event that carries this key to another device.
    pub(crate) fn content(&self) -> Value {
        let media_key = json!({ "index": self.index, "key": padded_base64(&self.key) });
        json!({
            "room_id": self.room.as_str(),
            "member_id": self.identity.as_str(),
            "media_key": media_key,
            "keys": media_key,
            "member": { "claimed_device_id": self.device, "id": self.identity.as_str() },
        })
    }

    /// Whether the key is for the call of `room`.
    pub(crate) fn is_for(&self, room: &SdkRoomId) -> bool {
        self.room.as_str() == room.as_str()
    }
}

impl fmt::Debug for MediaKey {
    /// Everything but the key itself, which is a secret.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MediaKey")
            .field("room", &self.room)
            .field("identity", &self.identity)
            .field("index", &self.index)
            .finish_non_exhaustive()
    }
}

/// The media keys a call's senders have sent this device.
#[derive(Default)]
pub(crate) struct KeyRing {
    /// The latest key at each index of each device, kept until the call
    /// ends. One from a joined member's device that isn't in the call waits
    /// here: sync may bring its membership after the key, and a device that
    /// left and is back may not send its key again.
    kept: Vec<MediaKey>,
    /// The latest key at each index of each device that wasn't in the call
    /// when it came, until its sender is known to be in the room. Keys
    /// already in `kept` stay until then.
    unchecked: Vec<MediaKey>,
}

impl KeyRing {
    /// Keeps `key` in place of its device's last one at that index.
    pub(crate) fn keep(&mut self, key: MediaKey) {
        put_key(&mut self.kept, key);
    }

    /// Holds `key`, in place of its device's last unchecked one at that
    /// index, until its sender is judged.
    pub(crate) fn hold_unchecked(&mut self, key: MediaKey) {
        put_key(&mut self.unchecked, key);
    }

    /// Keeps the unchecked keys of `sender`, who is in the room.
    pub(crate) fn trust_sender(&mut self, sender: &UserId) {
        self.trust(|key| key.sender == *sender);
    }

    /// Keeps the unchecked keys of the devices that are in the call, as
    /// `is_in_call` says: that takes being in the room.
    pub(crate) fn trust_devices(&mut self, is_in_call: impl Fn(&MediaIdentity) -> bool) {
        self.trust(|key| is_in_call(&key.identity));
    }

    /// Drops the keys of `sender`, who isn't in the room, but for those kept
    /// from devices that are in the call, as `is_in_call` says.
    pub(crate) fn drop_sender(&mut self, sender: &UserId, is_in_call: impl Fn(&MediaIdentity) -> bool) {
        self.drop_unchecked_of(sender);
        self.kept
            .retain(|key| key.sender != *sender || is_in_call(&key.identity));
    }

    /// Drops the unchecked keys of `sender`.
    pub(crate) fn drop_unchecked_of(&mut self, sender: &UserId) {
        self.unchecked.retain(|key| key.sender != *sender);
    }

    /// The keys kept from the devices `is_wanted` picks.
    pub(crate) fn keys_of(&self, is_wanted: impl Fn(&MediaIdentity) -> bool) -> impl Iterator<Item = &MediaKey> {
        self.kept.iter().filter(move |key| is_wanted(&key.identity))
    }

    /// Keeps the unchecked keys `is_trusted` picks.
    fn trust(&mut self, is_trusted: impl Fn(&MediaKey) -> bool) {
        let (trusted, waiting): (Vec<_>, Vec<_>) = mem::take(&mut self.unchecked).into_iter().partition(is_trusted);
        self.unchecked = waiting;
        for key in trusted {
            self.keep(key);
        }
    }
}

/// Puts `key` in `keys` in place of its device's last one at that index.
fn put_key(keys: &mut Vec<MediaKey>, key: MediaKey) {
    keys.retain(|known| (&known.identity, known.index) != (&key.identity, key.index));
    keys.push(key);
}

/// `bytes` in base64 with its padding, as matrix-js-sdk writes a key.
fn padded_base64(bytes: &[u8]) -> String {
    let mut encoded = Base64::<Standard, _>::new(bytes).encode();
    while !encoded.len().is_multiple_of(4) {
        encoded.push('=');
    }
    encoded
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
        assert_eq!(key.identity.as_str(), "@a:x.example:DEV");
        assert_eq!(key.index, 3);
        assert_eq!(key.key, [0, 1, 2, 3]);
    }

    #[test]
    fn a_printed_key_says_whose_it_is_and_not_what_it_is() {
        let key = MediaKey::read(&sender(), &content(3, "+vv8/Q")).unwrap();
        assert_eq!(key.key, [250, 251, 252, 253]);

        let printed = format!("{key:?}");
        assert!(printed.contains("@a:x.example:DEV"), "{printed}");
        assert!(!printed.contains("250"), "{printed}");
    }

    #[test]
    fn a_new_key_at_the_same_index_takes_the_last_ones_place() {
        let mut ring = KeyRing::default();
        for (index, key) in [(0, "AAAA"), (1, "AQEB"), (0, "AgIC")] {
            ring.keep(MediaKey::read(&sender(), &content(index, key)).unwrap());
        }

        let kept: Vec<_> = ring
            .keys_of(|_| true)
            .map(|key| (key.index, key.key.as_slice()))
            .collect();
        assert_eq!(kept, [(1, [1; 3].as_slice()), (0, [2; 3].as_slice())]);
    }

    #[test]
    fn a_sent_key_reads_back_as_itself() {
        let room = RoomId::try_from("!v:x.example").unwrap();
        let key = MediaKey::of_device(&room, &sender(), "DEV", 7, vec![9; 32]);

        assert_eq!(MediaKey::read(&sender(), &key.content()), Some(key));
    }

    #[test]
    fn a_sent_key_has_the_fields_older_clients_read() {
        let room = RoomId::try_from("!v:x.example").unwrap();
        let sent = MediaKey::of_device(&room, &sender(), "DEV", 7, vec![0, 1, 2, 3]).content();

        assert_eq!(sent["keys"], json!({ "index": 7_u8, "key": "AAECAw==" }));
        assert_eq!(sent["media_key"], sent["keys"]);
        assert_eq!(sent["member"]["claimed_device_id"], "DEV");
        assert_eq!(sent["member_id"], "@a:x.example:DEV");
    }

    #[test]
    fn a_key_under_its_newer_name_alone_is_read() {
        let content = json!({
            "room_id": "!v:x.example",
            "member_id": "@a:x.example:DEV",
            "member": { "claimed_device_id": "DEV" },
            "media_key": { "index": 2_u8, "key": "AAECAw" },
        });

        let key = MediaKey::read(&sender(), &content).unwrap();

        assert_eq!((key.index, key.key), (2, vec![0, 1, 2, 3]));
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
