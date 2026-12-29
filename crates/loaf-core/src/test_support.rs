//! Test helpers the core's tests and the apps' tests share, behind the
//! `test-support` feature.

use alloc::collections::VecDeque;
use alloc::sync::Arc;
use core::future::ready;
use core::hash::{Hash as _, Hasher as _};
use core::mem;
use core::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use core::time::Duration;
use std::hash::DefaultHasher;
use std::io;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use matrix_sdk::deserialized_responses::EncryptionInfo;
use matrix_sdk::ruma::events::AnyToDeviceEvent;
use matrix_sdk::ruma::serde::base64::Standard;
use matrix_sdk::ruma::serde::{Base64, Raw};
use matrix_sdk::ruma::{OwnedDeviceId, UserId as SdkUserId, owned_user_id};
use matrix_sdk::test_utils::mocks::MatrixMockServer;
use matrix_sdk::{Client, StoreError};

use crate::calls::CallError;
use crate::rooms::{RoomId, SpaceRow};
use crate::session::{Account, Ended, Seam};
use serde_json::{Map, Value, json};
use tokio::sync::Notify;
use wiremock::matchers::{body_partial_json, method, path, path_regex};
use wiremock::{Match as _, Mock, MockBuilder, MockServer, Request, Respond, ResponseTemplate};

/// Where clients send Simplified Sliding Sync (MSC4186) requests.
pub const SLIDING_SYNC_PATH: &str = "/_matrix/client/unstable/org.matrix.simplified_msc3575/sync";

/// The sliding sync connection matrix-sdk-ui's room list runs on.
const ROOM_LIST_CONNECTION: &str = "room-list";

/// The sliding sync connection matrix-sdk-ui's encryption sync runs on.
const ENCRYPTION_CONNECTION: &str = "encryption";

/// The account every synced room's events come from, and the account the
/// tests sign in as.
const SENDER: &str = "@alice:example.org";

/// The type of a call member event, under MSC3401's name.
const CALL_MEMBER: &str = "org.matrix.msc3401.call.member";

/// The token service of the backend a synced call's devices are on.
const SERVICE_URL: &str = "https://livekit.example.org";

/// The query parameter that makes a state event a delayed one (MSC4140).
const DELAY_PARAM: &str = "org.matrix.msc4140.delay";

/// How long a stalled answer takes: longer than any test waits.
const STALL: Duration = Duration::from_secs(60);

/// The token a synced room gives for the events before its `timeline`.
const OLDER_EVENTS: &str = "older";

/// The server every room id and user id in the tests names, which joins
/// and hierarchy answers send as the way to reach a room.
const VIA: &str = "example.org";

/// A room as the mock homeserver's sliding sync sends it.
#[derive(Debug, Clone)]
pub struct SyncedRoom {
    /// The room's id, such as `!alpha:example.org`.
    id: String,
    /// The room's `m.room.name`; empty for a room with none.
    name: String,
    /// The room's type in its `m.room.create` event; `None` for a room
    /// with none.
    room_type: Option<&'static str>,
    /// The rooms a space lists as its children, in its `m.space.child`
    /// events.
    children: Vec<String>,
    /// The rooms a space has stopped listing: their `m.space.child` events
    /// have no `via`.
    removed_children: Vec<String>,
    /// The users `m.direct` names the room a direct message with.
    direct_with: Vec<String>,
    /// The people the server picks to name the room: user id and display
    /// name.
    heroes: Vec<(String, String)>,
    /// The account's own `m.room.member` event in the room; `None` sends
    /// none, which the client reads as joined.
    own_member: Option<OwnMember>,
    /// The account's MSC3230 `order` for a top-level space; `None` sends no
    /// `m.space_order`.
    space_order: Option<String>,
    /// The server's recency stamp: the higher, the more recent.
    bump_stamp: u32,
    /// The people in the room besides the account: user id and display
    /// name, each sent as a joined `m.room.member` event.
    members: Vec<(String, String)>,
    /// The events the room's `timeline` carries, oldest first.
    events: Vec<SyncedEvent>,
    /// Whether the sync says events came between the ones the client
    /// has and the ones `timeline` carries.
    limited: bool,
    /// The room's call member events (MSC3401), one per device that is in
    /// its call or has left it.
    call_members: Vec<Value>,
    /// Whether the room is encrypted: it has an `m.room.encryption` event.
    encrypted: bool,
    /// The member counts the server sends; `None` sends the account, when
    /// it hasn't left, and the room's people as joined, nobody as invited.
    member_counts: Option<MemberCounts>,
}

/// How many members a room has, as the server counts them.
#[derive(Debug, Clone, Copy)]
struct MemberCounts {
    /// The members who have joined, the account among them.
    joined: usize,
    /// The members who are invited.
    invited: usize,
}

/// A device in a room's call.
#[derive(Debug, Clone, Copy)]
pub struct CallDevice<'names> {
    /// Whose device it is.
    pub user: &'names str,
    /// The device's id.
    pub device: &'names str,
    /// When it joined, in milliseconds after the Unix epoch.
    pub joined_ms: u64,
    /// How long after joining its membership runs out, in milliseconds.
    pub expires_ms: u64,
}

impl<'names> CallDevice<'names> {
    /// `user`'s device `device`, in a call since `ago_ms` milliseconds ago
    /// on a membership that lasts an hour.
    #[must_use]
    pub fn joined_ago(user: &'names str, device: &'names str, ago_ms: u64) -> Self {
        Self {
            user,
            device,
            joined_ms: now_ms().saturating_sub(ago_ms),
            expires_ms: 3_600_000,
        }
    }
}

/// Now, in milliseconds after the Unix epoch; 0 on a clock that reads
/// before it.
#[must_use]
pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| u64::try_from(since.as_millis()).unwrap_or(u64::MAX))
}

/// An event in a room, as the mock homeserver sends it in a sync's
/// `timeline` and in a page of `/messages`.
#[derive(Debug, Clone)]
pub struct SyncedEvent(Value);

impl SyncedEvent {
    /// An `m.room.message` of `msgtype` saying `body`, with the event id
    /// `id`, from `sender`, sent `sent_ms` milliseconds after the Unix
    /// epoch.
    #[must_use]
    pub fn message(id: &str, sender: &str, sent_ms: u64, msgtype: &str, body: &str) -> Self {
        Self(json!({
            "type": "m.room.message",
            "event_id": id,
            "sender": sender,
            "origin_server_ts": sent_ms,
            "content": { "msgtype": msgtype, "body": body },
        }))
    }

    /// `event` as written: any event, whole.
    #[must_use]
    pub const fn raw(event: Value) -> Self {
        Self(event)
    }

    /// The event as the server sends it.
    #[must_use]
    pub fn to_json(&self) -> Value {
        self.0.clone()
    }
}

/// The account's own membership event in a room.
#[derive(Debug, Clone)]
struct OwnMember {
    /// `join` or `leave`.
    membership: &'static str,
    /// The display name the event carries; `None` carries none.
    display_name: Option<String>,
}

impl SyncedRoom {
    /// A joined room named `name`; an empty `name` is a room with none.
    #[must_use]
    pub fn room(id: &str, name: &str) -> Self {
        Self {
            id: id.to_owned(),
            name: name.to_owned(),
            room_type: None,
            children: Vec::new(),
            removed_children: Vec::new(),
            direct_with: Vec::new(),
            heroes: Vec::new(),
            own_member: None,
            space_order: None,
            bump_stamp: 1,
            members: Vec::new(),
            events: Vec::new(),
            limited: false,
            call_members: Vec::new(),
            encrypted: false,
            member_counts: None,
        }
    }

    /// A joined space named `name`.
    #[must_use]
    pub fn space(id: &str, name: &str) -> Self {
        Self {
            room_type: Some("m.space"),
            ..Self::room(id, name)
        }
    }

    /// A joined voice channel named `name`: a call room (MSC3417).
    #[must_use]
    pub fn voice(id: &str, name: &str) -> Self {
        Self {
            room_type: Some("org.matrix.msc3417.call"),
            ..Self::room(id, name)
        }
    }

    /// The room's id.
    #[must_use]
    pub fn id(&self) -> &str {
        &self.id
    }

    /// The space lists `children`, by room id, as its own.
    #[must_use]
    pub fn with_children(mut self, children: &[&str]) -> Self {
        self.children = children.iter().map(|&child| child.to_owned()).collect();
        self
    }

    /// The space has stopped listing `children`, by room id, as Matrix
    /// removes a child: an `m.space.child` event with no `via`.
    #[must_use]
    pub fn without_children(mut self, children: &[&str]) -> Self {
        self.removed_children = children.iter().map(|&child| child.to_owned()).collect();
        self
    }

    /// `m.direct` names the room a direct message with `users`.
    #[must_use]
    pub fn direct_with(mut self, users: &[&str]) -> Self {
        self.direct_with = users.iter().map(|&user| user.to_owned()).collect();
        self
    }

    /// The server names the room with `heroes`: user id and display name.
    #[must_use]
    pub fn with_heroes(mut self, heroes: &[(&str, &str)]) -> Self {
        self.heroes = heroes
            .iter()
            .map(|&(user, name)| (user.to_owned(), name.to_owned()))
            .collect();
        self
    }

    /// The server counts `joined` members as joined, the account among
    /// them, and `invited` as invited.
    #[must_use]
    pub const fn with_member_counts(mut self, joined: usize, invited: usize) -> Self {
        self.member_counts = Some(MemberCounts { joined, invited });
        self
    }

    /// The account has left the room: its own member event says `leave`.
    #[must_use]
    pub fn left(mut self) -> Self {
        self.own_member = Some(OwnMember {
            membership: "leave",
            display_name: None,
        });
        self
    }

    /// The room carries the account's own member event, joined with
    /// `display_name`, as a name change reaches every joined room.
    #[must_use]
    pub fn with_own_name(mut self, display_name: &str) -> Self {
        self.own_member = Some(OwnMember {
            membership: "join",
            display_name: Some(display_name.to_owned()),
        });
        self
    }

    /// The account orders this top-level space by `order` (MSC3230).
    #[must_use]
    pub fn with_space_order(mut self, order: &str) -> Self {
        self.space_order = Some(order.to_owned());
        self
    }

    /// The server's recency stamp for the room; the higher, the more recent.
    /// Rooms start at 1.
    #[must_use]
    pub const fn active_at(mut self, bump_stamp: u32) -> Self {
        self.bump_stamp = bump_stamp;
        self
    }

    /// The people in the room besides the account, as user id and display
    /// name: each is sent as a joined `m.room.member` event.
    #[must_use]
    pub fn with_members(mut self, members: &[(&str, &str)]) -> Self {
        self.members = members
            .iter()
            .map(|(user, name)| ((*user).to_owned(), (*name).to_owned()))
            .collect();
        self
    }

    /// The events the room's `timeline` carries, oldest first.
    #[must_use]
    pub fn with_events(mut self, events: &[SyncedEvent]) -> Self {
        self.events = events.to_vec();
        self
    }

    /// The sync says events came between the ones the client has and
    /// the ones the room's `timeline` carries, as a server does after
    /// the client was away for more events than a sync holds.
    #[must_use]
    pub const fn limited(mut self) -> Self {
        self.limited = true;
        self
    }

    /// The room is encrypted.
    #[must_use]
    pub const fn encrypted(mut self) -> Self {
        self.encrypted = true;
        self
    }

    /// `devices` are in the room's call: each holds a call membership
    /// (MSC4143, with MSC3401's member event) for the room's call, on the
    /// call backend [`SERVICE_URL`] names.
    #[must_use]
    pub fn in_call(self, devices: &[CallDevice<'_>]) -> Self {
        self.in_call_on(SERVICE_URL, devices)
    }

    /// `devices` are in the room's call, as [`Self::in_call`] puts them
    /// there, on the call backend whose token service is at `service_url`.
    #[must_use]
    pub fn in_call_on(mut self, service_url: &str, devices: &[CallDevice<'_>]) -> Self {
        self.call_members.extend(
            devices
                .iter()
                .map(|device| call_member_event(&self.id, Some(service_url), device)),
        );
        self
    }

    /// `device` is in the room's call, as [`Self::in_call`] puts it there,
    /// with a membership that names no call backend.
    #[must_use]
    pub fn in_call_on_nothing(mut self, device: &CallDevice<'_>) -> Self {
        self.call_members.push(call_member_event(&self.id, None, device));
        self
    }

    /// `user`'s `device` has left the room's call: its call member event
    /// is empty.
    #[must_use]
    pub fn left_call(mut self, user: &str, device: &str) -> Self {
        let state_key = call_member_key(user, device);
        self.call_members
            .retain(|event| event.get("state_key") != Some(&json!(state_key)));
        self.call_members
            .push(sent_state_event(&self.id, CALL_MEMBER, &state_key, &json!({}), user, 0));
        self
    }

    /// The room's state events, as `required_state` carries them.
    fn state_events(&self) -> Vec<Value> {
        let mut create = json!({ "room_version": "11" });
        if let (Some(room_type), Some(content)) = (self.room_type, create.as_object_mut()) {
            content.insert("type".to_owned(), json!(room_type));
        }
        let mut events = vec![state_event(&self.id, "m.room.create", "", &create)];
        if !self.name.is_empty() {
            events.push(state_event(&self.id, "m.room.name", "", &json!({ "name": self.name })));
        }
        if self.encrypted {
            let content = json!({ "algorithm": "m.megolm.v1.aes-sha2" });
            events.push(state_event(&self.id, "m.room.encryption", "", &content));
        }
        for child in &self.children {
            events.push(state_event(&self.id, "m.space.child", child, &json!({ "via": [VIA] })));
        }
        for child in &self.removed_children {
            events.push(state_event(&self.id, "m.space.child", child, &json!({})));
        }
        if let Some(member) = &self.own_member {
            let mut content = json!({ "membership": member.membership });
            if let (Some(name), Some(content)) = (&member.display_name, content.as_object_mut()) {
                content.insert("displayname".to_owned(), json!(name));
            }
            events.push(state_event(&self.id, "m.room.member", SENDER, &content));
        }
        for (user, name) in &self.members {
            let content = json!({ "membership": "join", "displayname": name });
            let mut member = state_event(&self.id, "m.room.member", user, &content);
            if let Some(fields) = member.as_object_mut() {
                fields.insert("sender".to_owned(), json!(user));
            }
            events.push(member);
        }
        events.extend(self.call_members.iter().cloned());
        events
    }

    /// The member counts the server sends: the ones set, or the account,
    /// when it hasn't left, and the room's people as joined.
    fn member_counts(&self) -> MemberCounts {
        let left = self.own_member.as_ref().is_some_and(|own| own.membership == "leave");
        let people = self.heroes.len().max(self.members.len());
        self.member_counts.unwrap_or(MemberCounts {
            joined: people.saturating_add(usize::from(!left)),
            invited: 0,
        })
    }

    /// The room as a sliding sync response's `rooms` entry.
    fn to_json(&self) -> Value {
        let counts = self.member_counts();
        let mut room = json!({
            "name": self.name,
            "initial": true,
            "required_state": self.state_events(),
            "timeline": self.events.iter().map(SyncedEvent::to_json).collect::<Vec<_>>(),
            "prev_batch": OLDER_EVENTS,
            "limited": self.limited,
            "bump_stamp": self.bump_stamp,
            "joined_count": counts.joined,
            "invited_count": counts.invited,
        });
        if !self.heroes.is_empty()
            && let Some(fields) = room.as_object_mut()
        {
            let heroes: Vec<Value> = self
                .heroes
                .iter()
                .map(|(user, name)| json!({ "user_id": user, "displayname": name }))
                .collect();
            fields.insert("heroes".to_owned(), json!(heroes));
        }
        room
    }

    /// The room as a space hierarchy answer lists it.
    fn to_summary(&self) -> Value {
        let mut summary = json!({
            "room_id": self.id,
            "num_joined_members": 1_u32,
            "world_readable": false,
            "guest_can_join": false,
            "join_rule": "public",
            "children_state": [],
        });
        if let Some(fields) = summary.as_object_mut() {
            if !self.name.is_empty() {
                fields.insert("name".to_owned(), json!(self.name));
            }
            if let Some(room_type) = self.room_type {
                fields.insert("room_type".to_owned(), json!(room_type));
            }
        }
        summary
    }
}

/// The state key of `user`'s `device`'s call member event.
fn call_member_key(user: &str, device: &str) -> String {
    format!("_{user}_{device}_m.call")
}

/// The call member event that puts `device` in `room`'s call on the backend
/// at `service_url`, or on none, sent by its user when it joined.
fn call_member_event(room: &str, service_url: Option<&str>, device: &CallDevice<'_>) -> Value {
    let backends: Vec<Value> = service_url
        .iter()
        .map(|url| json!({ "type": "livekit", "livekit_alias": room, "livekit_service_url": url }))
        .collect();
    let content = json!({
        "application": "m.call",
        "call_id": "",
        "scope": "m.room",
        "device_id": device.device,
        "expires": device.expires_ms,
        "focus_active": { "type": "livekit", "focus_selection": "oldest_membership" },
        "foci_preferred": backends,
    });
    let state_key = call_member_key(device.user, device.device);
    sent_state_event(room, CALL_MEMBER, &state_key, &content, device.user, device.joined_ms)
}

/// A state event in `room`, sent by the account. Its id is a hash of the
/// room, the type, the state key and the content, so a changed event is a
/// new event and an unchanged one keeps its id.
fn state_event(room: &str, kind: &str, state_key: &str, content: &Value) -> Value {
    sent_state_event(room, kind, state_key, content, SENDER, 0)
}

/// A state event in `room`, sent by `sender` at `sent_ms` milliseconds
/// after the Unix epoch, with its id as [`state_event`] makes it.
fn sent_state_event(room: &str, kind: &str, state_key: &str, content: &Value, sender: &str, sent_ms: u64) -> Value {
    let mut hasher = DefaultHasher::new();
    (room, kind, state_key, content.to_string()).hash(&mut hasher);
    json!({
        "type": kind,
        "state_key": state_key,
        "event_id": format!("${:016x}", hasher.finish()),
        "content": content,
        "sender": sender,
        "origin_server_ts": sent_ms,
    })
}

/// The room list's sliding sync answer: `rooms`, with `total` as the
/// server's count of the account's rooms, and the account data they carry:
/// `m.direct` for the direct rooms and each space's `m.space_order`.
#[must_use]
pub fn room_list_answer(rooms: &[SyncedRoom], total: u32) -> ResponseTemplate {
    room_list_answer_counting(rooms, Some(total))
}

/// The room list's sliding sync answer: `rooms`, with `total` as the
/// server's count of the account's rooms, or no count and no list at all
/// when it is `None`, and the account data they carry.
fn room_list_answer_counting(rooms: &[SyncedRoom], total: Option<u32>) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(room_list_body(rooms, total))
}

/// The body of the room list's sliding sync answer when nothing has
/// changed since the last one: the count of rooms and no room.
fn unchanged_room_list_body(total: Option<u32>) -> Value {
    json!({ "pos": "0", "lists": counted_lists(total), "rooms": {} })
}

/// An answer's `lists`: the one list counting `total` rooms, or none.
fn counted_lists(total: Option<u32>) -> Value {
    total.map_or_else(|| json!({}), |total| json!({ "all_rooms": { "count": total } }))
}

/// The body of [`room_list_answer_counting`].
fn room_list_body(rooms: &[SyncedRoom], total: Option<u32>) -> Value {
    let mut direct: Map<String, Value> = Map::new();
    for room in rooms {
        for user in &room.direct_with {
            if let Value::Array(rooms) = direct.entry(user.clone()).or_insert_with(|| json!([])) {
                rooms.push(json!(room.id));
            }
        }
    }
    let space_orders: Map<String, Value> = rooms
        .iter()
        .filter_map(|room| {
            let order = room.space_order.as_ref()?;
            let event = json!({ "type": "org.matrix.msc3230.space_order", "content": { "order": order } });
            Some((room.id.clone(), json!([event])))
        })
        .collect();
    let synced: Map<String, Value> = rooms.iter().map(|room| (room.id.clone(), room.to_json())).collect();
    json!({
        "pos": "0",
        "lists": counted_lists(total),
        "rooms": synced,
        "extensions": {
            "account_data": {
                "global": [{ "type": "m.direct", "content": direct }],
                "rooms": space_orders,
            },
        },
    })
}

/// The room list's sliding sync requests, for a test to answer.
#[must_use]
pub fn room_list_sync() -> MockBuilder {
    sliding_sync_on(ROOM_LIST_CONNECTION)
}

/// The sliding sync requests on `connection`.
fn sliding_sync_on(connection: &str) -> MockBuilder {
    Mock::given(method("POST"))
        .and(path(SLIDING_SYNC_PATH))
        .and(body_partial_json(json!({ "conn_id": connection })))
}

/// What the mock homeserver answers the room list's sync with, which a test
/// changes while the sync runs. As a server does, it sends the rooms to a
/// sync that is starting and after each change, until a request shows
/// the client has that answer, and no room to the requests after it.
#[derive(Clone)]
pub struct RoomListAnswer {
    /// The rooms now, and how far the client has synced.
    answer: Arc<Mutex<RoomList>>,
    /// Whether the answer counts the account's rooms.
    counted: bool,
}

/// How long the mock homeserver holds a sync request it has nothing new
/// for: short, so a test's change is sent soon after.
const UNCHANGED_SYNC_HOLD: Duration = Duration::from_millis(50);

/// The rooms a [`RoomListAnswer`] holds.
struct RoomList {
    /// The answer's body when it carries the rooms.
    rooms: Value,
    /// The answer's body when it carries none.
    unchanged: Value,
    /// The `pos` the next answer gives.
    next_pos: u64,
    /// The `pos` of the last answer that carried the rooms.
    rooms_pos: Option<u64>,
}

impl RoomList {
    /// `rooms`, not yet sent, counting `total` rooms or none.
    fn new(rooms: &[SyncedRoom], total: Option<u32>) -> Self {
        Self {
            rooms: room_list_body(rooms, total),
            unchanged: unchanged_room_list_body(total),
            next_pos: 1,
            rooms_pos: None,
        }
    }

    /// The answer to a request that synced as far as `pos`: the rooms
    /// unless the client already has them.
    fn answer(&mut self, pos: Option<u64>) -> ResponseTemplate {
        let has_rooms = pos.zip(self.rooms_pos).is_some_and(|(pos, rooms)| pos >= rooms);
        let mut body = if has_rooms {
            self.unchanged.clone()
        } else {
            self.rooms_pos = Some(self.next_pos);
            self.rooms.clone()
        };
        if let Some(fields) = body.as_object_mut() {
            fields.insert("pos".to_owned(), json!(self.next_pos.to_string()));
        }
        self.next_pos = self.next_pos.saturating_add(1);
        let answer = ResponseTemplate::new(200).set_body_json(body);
        if has_rooms {
            // A server holds a request it has nothing new for.
            answer.set_delay(UNCHANGED_SYNC_HOLD)
        } else {
            answer
        }
    }
}

impl RoomListAnswer {
    /// Answers with `rooms` from the next request on, counting `total`
    /// rooms when the answer was mounted with a count.
    pub fn set(&self, rooms: &[SyncedRoom], total: u32) {
        let mut answer = self.answer.lock().unwrap_or_else(PoisonError::into_inner);
        let next_pos = answer.next_pos;
        *answer = RoomList::new(rooms, self.counted.then_some(total));
        answer.next_pos = next_pos;
    }
}

impl Respond for RoomListAnswer {
    fn respond(&self, request: &Request) -> ResponseTemplate {
        let pos = request
            .url
            .query_pairs()
            .find_map(|(name, value)| (name == "pos").then(|| value.parse().ok()).flatten());
        self.answer.lock().unwrap_or_else(PoisonError::into_inner).answer(pos)
    }
}

/// Mounts `/versions` with Simplified Sliding Sync (MSC4186) on, an empty
/// answer to the encryption sync, and an answer to the room list's sync
/// holding `rooms`, counting `total` rooms. A request with something new
/// to send is answered at once, and any other after a short hold. This
/// `/versions` takes precedence over one mounted without the feature.
/// Returns the room list's answer, for the test to change.
///
/// wiremock 0.6.5 sorts its mocks by priority in place, after which a
/// scoped mock's guard removes the wrong one; answers here change through
/// [`RoomListAnswer`], and no mock is scoped.
pub async fn mount_sliding_sync(server: &MatrixMockServer, rooms: &[SyncedRoom], total: u32) -> RoomListAnswer {
    mount_sliding_sync_counting(server, rooms, Some(total)).await
}

/// Mounts sliding sync as [`mount_sliding_sync`] does, with an answer to
/// the room list's sync that holds `rooms` and no count of them at all:
/// no `all_rooms` list, as a server may send.
pub async fn mount_sliding_sync_without_count(server: &MatrixMockServer, rooms: &[SyncedRoom]) -> RoomListAnswer {
    mount_sliding_sync_counting(server, rooms, None).await
}

/// Mounts sliding sync, its room list's answer counting `total` rooms, or
/// none when it is `None`.
async fn mount_sliding_sync_counting(
    server: &MatrixMockServer,
    rooms: &[SyncedRoom],
    total: Option<u32>,
) -> RoomListAnswer {
    server
        .mock_versions()
        .with_simplified_sliding_sync()
        .ok()
        .with_priority(2)
        .mount()
        .await;
    sliding_sync_on(ENCRYPTION_CONNECTION)
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({ "pos": "0" }))
                .set_delay(UNCHANGED_SYNC_HOLD),
        )
        .mount(server.server())
        .await;
    let answer = RoomListAnswer {
        answer: Arc::new(Mutex::new(RoomList::new(rooms, total))),
        counted: total.is_some(),
    };
    room_list_sync()
        .respond_with(answer.clone())
        .mount(server.server())
        .await;
    answer
}

/// A to-device event, as sync delivers it.
#[derive(Debug, Clone)]
pub struct SyncedToDevice(Value);

impl SyncedToDevice {
    /// The key `sender`'s `device` encrypts its media with in `room`'s
    /// call, at `index` of its key ring, sent in the clear.
    #[must_use]
    pub fn call_key(sender: &str, device: &str, room: &str, index: u8, key: &[u8]) -> Self {
        Self(json!({
            "type": "io.element.call.encryption_keys",
            "sender": sender,
            "content": {
                "room_id": room,
                "member": { "claimed_device_id": device },
                "keys": { "index": index, "key": Base64::<Standard, _>::new(key).encode() },
            },
        }))
    }

    /// An event from `sender` of the type media keys have, that holds none.
    #[must_use]
    pub fn empty_call_key(sender: &str) -> Self {
        Self(json!({
            "type": "io.element.call.encryption_keys",
            "sender": sender,
            "content": {},
        }))
    }
}

/// The to-device events the mock homeserver has for this device, each
/// delivered in one sync answer.
#[derive(Clone, Default)]
pub struct ToDeviceAnswer {
    /// The events not delivered yet, oldest first.
    waiting: Arc<Mutex<VecDeque<SyncedToDevice>>>,
    /// How many sync requests have been answered.
    answered: Arc<AtomicUsize>,
}

impl ToDeviceAnswer {
    /// Delivers `event` after those already sent.
    pub fn send(&self, event: SyncedToDevice) {
        self.waiting
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push_back(event);
    }

    /// How many sync requests have been answered, with events or none.
    #[must_use]
    pub fn answered(&self) -> usize {
        self.answered.load(Ordering::SeqCst)
    }
}

impl Respond for ToDeviceAnswer {
    fn respond(&self, _request: &Request) -> ResponseTemplate {
        self.answered.fetch_add(1, Ordering::SeqCst);
        let waiting = mem::take(&mut *self.waiting.lock().unwrap_or_else(PoisonError::into_inner));
        let events: Vec<Value> = waiting.into_iter().map(|event| event.0).collect();
        let is_empty = events.is_empty();
        let answer = ResponseTemplate::new(200).set_body_json(json!({
            "pos": "0",
            "extensions": { "to_device": { "next_batch": "0", "events": events } },
        }));
        if is_empty {
            answer.set_delay(UNCHANGED_SYNC_HOLD)
        } else {
            answer
        }
    }
}

/// Mounts an answer to the encryption sync that delivers the to-device
/// events a test sends. It takes precedence over the empty one
/// [`mount_sliding_sync`] mounts.
pub async fn mount_to_device(server: &MatrixMockServer) -> ToDeviceAnswer {
    let answer = ToDeviceAnswer::default();
    sliding_sync_on(ENCRYPTION_CONNECTION)
        .respond_with(answer.clone())
        .with_priority(1)
        .mount(server.server())
        .await;
    answer
}

/// What the mock homeserver answers a space's hierarchy with, which a test
/// changes while the client runs.
#[derive(Clone)]
pub struct HierarchyAnswer {
    /// The answer every request gets now.
    answer: Arc<Mutex<ResponseTemplate>>,
    /// How many requests have been answered.
    answered: Arc<AtomicUsize>,
}

impl HierarchyAnswer {
    /// Answers every later request with `children` as the space's own.
    pub fn set(&self, space: &str, children: &[SyncedRoom]) {
        *self.answer.lock().unwrap_or_else(PoisonError::into_inner) = hierarchy_answer(space, children);
    }

    /// Refuses every later request with `M_FORBIDDEN`, as a server does for
    /// a space it won't describe.
    pub fn refuse(&self) {
        *self.answer.lock().unwrap_or_else(PoisonError::into_inner) = ResponseTemplate::new(403)
            .set_body_json(json!({ "errcode": "M_FORBIDDEN", "error": "You may not view this space" }));
    }

    /// How many requests the server has answered.
    #[must_use]
    pub fn answered(&self) -> usize {
        self.answered.load(Ordering::SeqCst)
    }
}

impl Respond for HierarchyAnswer {
    fn respond(&self, _request: &Request) -> ResponseTemplate {
        let answer = self.answer.lock().unwrap_or_else(PoisonError::into_inner).clone();
        self.answered.fetch_add(1, Ordering::SeqCst);
        answer
    }
}

/// The hierarchy answer for `space` holding `children`: the space first,
/// with an `m.space.child` event per child in the order given, then each
/// child.
#[must_use]
pub fn hierarchy_answer(space: &str, children: &[SyncedRoom]) -> ResponseTemplate {
    let children_state: Vec<Value> = children
        .iter()
        .zip(0_u32..)
        .map(|(child, sent_at)| {
            json!({
                "type": "m.space.child",
                "state_key": child.id,
                "content": { "via": [VIA] },
                "sender": SENDER,
                "origin_server_ts": sent_at,
            })
        })
        .collect();
    let mut rooms = vec![json!({
        "room_id": space,
        "num_joined_members": 1_u32,
        "world_readable": false,
        "guest_can_join": false,
        "join_rule": "public",
        "room_type": "m.space",
        "children_state": children_state,
    })];
    rooms.extend(children.iter().map(SyncedRoom::to_summary));
    ResponseTemplate::new(200).set_body_json(json!({ "rooms": rooms }))
}

/// Mounts the space hierarchy answer for `space`: its direct children,
/// joined or not, in the order given. Returns the answer, for the test to
/// change or refuse later.
pub async fn mount_hierarchy(server: &MatrixMockServer, space: &str, children: &[SyncedRoom]) -> HierarchyAnswer {
    let answer = HierarchyAnswer {
        answer: Arc::new(Mutex::new(hierarchy_answer(space, children))),
        answered: Arc::new(AtomicUsize::new(0)),
    };
    Mock::given(method("GET"))
        .and(path_regex(format!(
            "^/_matrix/client/v1/rooms/{}/hierarchy$",
            room_id_pattern(space)
        )))
        .respond_with(answer.clone())
        .mount(server.server())
        .await;
    answer
}

/// What the mock homeserver answers a room's `/members` with, which a test
/// changes while the client runs.
#[derive(Clone)]
pub struct MembersAnswer {
    /// The room whose members it lists.
    room: String,
    /// The answer every request gets now.
    answer: Arc<Mutex<ResponseTemplate>>,
    /// How many requests have been answered.
    answered: Arc<AtomicUsize>,
}

impl MembersAnswer {
    /// Answers every later request with `members`: user id and display
    /// name, each joined.
    pub fn set(&self, members: &[(&str, &str)]) {
        *self.answer.lock().unwrap_or_else(PoisonError::into_inner) = members_answer(&self.room, members);
    }

    /// Refuses every later request with `M_FORBIDDEN`.
    pub fn refuse(&self) {
        *self.answer.lock().unwrap_or_else(PoisonError::into_inner) = ResponseTemplate::new(403)
            .set_body_json(json!({ "errcode": "M_FORBIDDEN", "error": "You may not list this room's members" }));
    }

    /// How many requests the server has answered.
    #[must_use]
    pub fn answered(&self) -> usize {
        self.answered.load(Ordering::SeqCst)
    }
}

impl Respond for MembersAnswer {
    fn respond(&self, _request: &Request) -> ResponseTemplate {
        let answer = self.answer.lock().unwrap_or_else(PoisonError::into_inner).clone();
        self.answered.fetch_add(1, Ordering::SeqCst);
        answer
    }
}

/// The `/members` answer for `room` listing `members`: user id and display
/// name, each joined.
#[must_use]
pub fn members_answer(room: &str, members: &[(&str, &str)]) -> ResponseTemplate {
    let chunk: Vec<Value> = members
        .iter()
        .map(|(user, name)| {
            let content = json!({ "membership": "join", "displayname": name });
            let mut member = sent_state_event(room, "m.room.member", user, &content, user, 0);
            if let Some(fields) = member.as_object_mut() {
                fields.insert("room_id".to_owned(), json!(room));
            }
            member
        })
        .collect();
    ResponseTemplate::new(200).set_body_json(json!({ "chunk": chunk }))
}

/// Every request for the members of `room`.
#[must_use]
pub fn members_requests(room: &str) -> MockBuilder {
    Mock::given(method("GET")).and(path_regex(format!(
        "^/_matrix/client/v3/rooms/{}/members$",
        room_id_pattern(room)
    )))
}

/// Mounts the `/members` answer for `room` listing `members`. Returns the
/// answer, for the test to change or refuse later.
pub async fn mount_members(server: &MatrixMockServer, room: &str, members: &[(&str, &str)]) -> MembersAnswer {
    let answer = MembersAnswer {
        room: room.to_owned(),
        answer: Arc::new(Mutex::new(members_answer(room, members))),
        answered: Arc::new(AtomicUsize::new(0)),
    };
    members_requests(room)
        .respond_with(answer.clone())
        .mount(server.server())
        .await;
    answer
}

/// Mounts the answer to every request for `room`'s whole state: `events`.
pub async fn mount_room_state(server: &MatrixMockServer, room: &str, events: &[SyncedEvent]) {
    let state: Vec<Value> = events.iter().map(|event| event.0.clone()).collect();
    Mock::given(method("GET"))
        .and(path_regex(format!(
            "^/_matrix/client/v3/rooms/{}/state$",
            room_id_pattern(room)
        )))
        .respond_with(ResponseTemplate::new(200).set_body_json(state))
        .mount(server.server())
        .await;
}

/// Mounts `answer` to every request for the event `id` of `room`.
pub async fn mount_event(server: &MatrixMockServer, room: &str, id: &str, answer: ResponseTemplate) {
    Mock::given(method("GET"))
        .and(path_regex(event_path(room, id)))
        .respond_with(answer)
        .mount(server.server())
        .await;
}

/// How many requests for the event `id` of `room` the mock homeserver
/// has had.
pub async fn event_requests(server: &MatrixMockServer, room: &str, id: &str) -> usize {
    let (get, wanted) = (method("GET"), path_regex(event_path(room, id)));
    server
        .server()
        .received_requests()
        .await
        .unwrap_or_default()
        .iter()
        .filter(|request| get.matches(request) && wanted.matches(request))
        .count()
}

/// The path of a request for the event `id` of `room`.
fn event_path(room: &str, id: &str) -> String {
    let id = id.replace('$', "(?:\\$|%24)");
    format!("^/_matrix/client/v3/rooms/{}/event/{id}$", room_id_pattern(room))
}

/// What the mock homeserver answers a room's `/messages` with, which a
/// test changes while the client runs.
#[derive(Clone)]
pub struct MessagesAnswer {
    /// The room the events are in.
    room: String,
    /// The answer every request gets now.
    answer: Arc<Mutex<ResponseTemplate>>,
    /// How many requests have been answered.
    answered: Arc<AtomicUsize>,
}

impl MessagesAnswer {
    /// Answers every later request with `events`, oldest first, and `end`
    /// as the token for the page before them; `None` says the room starts
    /// here.
    pub fn set(&self, events: &[SyncedEvent], end: Option<&str>) {
        *self.answer.lock().unwrap_or_else(PoisonError::into_inner) = messages_answer(&self.room, events, end);
    }

    /// Refuses every later request with `errcode` and `error`.
    pub fn refuse(&self, errcode: &str, error: &str) {
        *self.answer.lock().unwrap_or_else(PoisonError::into_inner) =
            ResponseTemplate::new(403).set_body_json(json!({ "errcode": errcode, "error": error }));
    }

    /// Answers every later request with the bare HTTP status `status`,
    /// as a proxy in front of a stopped homeserver does.
    pub fn fail_with_status(&self, status: u16) {
        *self.answer.lock().unwrap_or_else(PoisonError::into_inner) = ResponseTemplate::new(status);
    }

    /// How many requests the server has answered.
    #[must_use]
    pub fn answered(&self) -> usize {
        self.answered.load(Ordering::SeqCst)
    }
}

impl Respond for MessagesAnswer {
    fn respond(&self, _request: &Request) -> ResponseTemplate {
        let answer = self.answer.lock().unwrap_or_else(PoisonError::into_inner).clone();
        self.answered.fetch_add(1, Ordering::SeqCst);
        answer
    }
}

/// A page of `room`'s `/messages` going backwards: `events`, given oldest
/// first and sent newest first, and `end` as the token for the page before
/// them.
#[must_use]
pub fn messages_answer(room: &str, events: &[SyncedEvent], end: Option<&str>) -> ResponseTemplate {
    let chunk: Vec<Value> = events
        .iter()
        .rev()
        .map(|event| {
            let mut event = event.to_json();
            if let Some(fields) = event.as_object_mut() {
                fields.insert("room_id".to_owned(), json!(room));
            }
            event
        })
        .collect();
    let mut body = json!({ "start": OLDER_EVENTS, "chunk": chunk });
    if let (Some(end), Some(fields)) = (end, body.as_object_mut()) {
        fields.insert("end".to_owned(), json!(end));
    }
    ResponseTemplate::new(200).set_body_json(body)
}

/// The requests for a page of `room`'s `/messages`.
#[must_use]
pub fn messages_requests(room: &str) -> MockBuilder {
    Mock::given(method("GET")).and(path_regex(format!(
        "^/_matrix/client/v3/rooms/{}/messages$",
        room_id_pattern(room)
    )))
}

/// Mounts the answer to `room`'s `/messages`: `events`, oldest first, and
/// `end` as the token for the page before them (`None` says the room
/// starts here). Returns the answer, for the test to change or refuse.
pub async fn mount_messages(
    server: &MatrixMockServer,
    room: &str,
    events: &[SyncedEvent],
    end: Option<&str>,
) -> MessagesAnswer {
    let answer = MessagesAnswer {
        room: room.to_owned(),
        answer: Arc::new(Mutex::new(messages_answer(room, events, end))),
        answered: Arc::new(AtomicUsize::new(0)),
    };
    messages_requests(room)
        .respond_with(answer.clone())
        .mount(server.server())
        .await;
    answer
}

/// What the mock homeserver answers a message sent into a room with,
/// which a test changes while the client runs.
#[derive(Clone)]
pub struct SendAnswer {
    /// The answer every request gets now.
    answer: Arc<Mutex<ResponseTemplate>>,
    /// The content of each message the server was sent, oldest first.
    contents: Arc<Mutex<Vec<Value>>>,
}

impl SendAnswer {
    /// Accepts every later message as the event `event_id`.
    pub fn accept(&self, event_id: &str) {
        self.set(ResponseTemplate::new(200).set_body_json(json!({ "event_id": event_id })));
    }

    /// Refuses every later message with `errcode` and `error`.
    pub fn refuse(&self, errcode: &str, error: &str) {
        self.set(ResponseTemplate::new(403).set_body_json(json!({ "errcode": errcode, "error": error })));
    }

    /// Answers every later message with the bare HTTP status `status`,
    /// as a proxy in front of a stopped homeserver does.
    pub fn fail_with_status(&self, status: u16) {
        self.set(ResponseTemplate::new(status));
    }

    /// The `body` of each message the server was sent, oldest first, a
    /// message sent again included each time.
    #[must_use]
    pub fn bodies(&self) -> Vec<String> {
        self.contents()
            .iter()
            .map(|content| {
                content
                    .get("body")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned()
            })
            .collect()
    }

    /// The content of each message the server was sent, oldest first, a
    /// message sent again included each time.
    #[must_use]
    pub fn contents(&self) -> Vec<Value> {
        self.contents.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// Answers every later message with `answer`.
    fn set(&self, answer: ResponseTemplate) {
        *self.answer.lock().unwrap_or_else(PoisonError::into_inner) = answer;
    }
}

impl Respond for SendAnswer {
    fn respond(&self, request: &Request) -> ResponseTemplate {
        let content = request.body_json::<Value>().unwrap_or_default();
        self.contents
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(content);
        self.answer.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }
}

/// The requests that send a message into `room`.
#[must_use]
pub fn send_requests(room: &str) -> MockBuilder {
    Mock::given(method("PUT")).and(path_regex(format!(
        "^/_matrix/client/v3/rooms/{}/send/m\\.room\\.message/",
        room_id_pattern(room)
    )))
}

/// Mounts the answer to messages sent into `room`, accepting each as the
/// event `event_id`. Returns the answer, for the test to change.
pub async fn mount_sends(server: &MatrixMockServer, room: &str, event_id: &str) -> SendAnswer {
    let answer = SendAnswer {
        answer: Arc::new(Mutex::new(ResponseTemplate::new(200))),
        contents: Arc::default(),
    };
    answer.accept(event_id);
    send_requests(room)
        .respond_with(answer.clone())
        .mount(server.server())
        .await;
    answer
}

/// The homeserver's side of joining calls: what it was asked, and how it
/// answers.
#[derive(Clone, Default)]
pub struct CallHomeserver {
    /// What it was asked so far and how it answers from here on.
    traffic: Arc<Mutex<CallTraffic>>,
}

/// What a [`CallHomeserver`] was asked, and how it answers.
#[derive(Default)]
struct CallTraffic {
    /// Each call member event sent: its room, and its content.
    memberships: Vec<(String, Value)>,
    /// How many delayed leaves were scheduled.
    scheduled: usize,
    /// How many delayed leaves were cancelled.
    cancelled: usize,
    /// How many times a delayed leave was put off.
    restarted: usize,
    /// How many of the first delayed leaves the homeserver no longer holds.
    forgotten: usize,
    /// Whether delayed events are unknown to the homeserver.
    lacks_delayed_events: bool,
    /// Whether an event that joins is taken and never answered.
    stalls_joins: bool,
    /// Whether the next event that leaves is answered with a 500.
    fails_next_leave: bool,
    /// The `livekit_service_url` it advertises; `None` when it has no call
    /// backend.
    service_url: Option<String>,
    /// What an event that joins is refused with; `None` while they are
    /// accepted.
    join_refusal: Option<ResponseTemplate>,
}

impl CallHomeserver {
    /// Answers every later question for call backends with none (MSC4143).
    pub fn advertise_nothing(&self) {
        self.traffic().service_url = None;
    }

    /// Advertises the call backend at `service_url` from here on.
    pub fn advertise(&self, service_url: &str) {
        self.traffic().service_url = Some(service_url.to_owned());
    }

    /// Refuses every later event that joins a call with a 403 of the
    /// Matrix error `code` and `text`; events that leave are accepted.
    pub fn refuse_membership(&self, code: &str, text: &str) {
        self.traffic().join_refusal = Some(matrix_refusal(403, code, text));
    }

    /// Answers every later delayed event as a homeserver without them
    /// (MSC4140) does: `M_UNRECOGNIZED`.
    pub fn lack_delayed_events(&self) {
        self.traffic().lacks_delayed_events = true;
    }

    /// No longer holds any delayed leave scheduled so far, as once it has
    /// sent them: restarting or cancelling one is `M_NOT_FOUND`.
    pub fn forget_delays(&self) {
        let mut traffic = self.traffic();
        traffic.forgotten = traffic.scheduled;
    }

    /// Takes every later event that joins a call and leaves its sender
    /// waiting for the answer.
    pub fn stall_joins(&self) {
        self.traffic().stalls_joins = true;
    }

    /// Answers the next event that leaves a call with a 500; later ones
    /// are accepted.
    pub fn fail_next_leave(&self) {
        self.traffic().fails_next_leave = true;
    }

    /// The content of each call member event sent into `room`, oldest
    /// first, whatever it was answered; `{}` is a leave.
    #[must_use]
    pub fn memberships_sent(&self, room: &str) -> Vec<Value> {
        self.traffic()
            .memberships
            .iter()
            .filter(|(sent_into, _)| sent_into == room)
            .map(|(_, content)| content.clone())
            .collect()
    }

    /// How many delayed leaves the homeserver took.
    #[must_use]
    pub fn delayed_leaves_scheduled(&self) -> usize {
        self.traffic().scheduled
    }

    /// How many times a delayed leave was put off.
    #[must_use]
    pub fn delay_restarts(&self) -> usize {
        self.traffic().restarted
    }

    /// How many delayed leaves were cancelled.
    #[must_use]
    pub fn delay_cancels(&self) -> usize {
        self.traffic().cancelled
    }

    /// The traffic. A poisoned lock only means another test thread
    /// panicked; the counts are still sound.
    fn traffic(&self) -> MutexGuard<'_, CallTraffic> {
        self.traffic.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl CallTraffic {
    /// Schedules a delayed leave and answers with its id.
    fn schedule_leave(&mut self) -> ResponseTemplate {
        if self.lacks_delayed_events {
            return matrix_refusal(404, "M_UNRECOGNIZED", "Unrecognized request");
        }
        self.scheduled = self.scheduled.saturating_add(1);
        ResponseTemplate::new(200).set_body_json(json!({ "delay_id": format!("delay-{}", self.scheduled) }))
    }

    /// Records a call member event sent into `room` and answers it.
    fn take_membership(&mut self, room: String, content: Value) -> ResponseTemplate {
        let is_leave = content == json!({});
        self.memberships.push((room, content));
        if is_leave && mem::take(&mut self.fails_next_leave) {
            return ResponseTemplate::new(500);
        }
        if let Some(refusal) = self.join_refusal.as_ref().filter(|_| !is_leave) {
            return refusal.clone();
        }
        let event_id = format!("$membership-{}", self.memberships.len());
        let accepted = ResponseTemplate::new(200).set_body_json(json!({ "event_id": event_id }));
        if !is_leave && self.stalls_joins {
            accepted.set_delay(STALL)
        } else {
            accepted
        }
    }
}

/// An answer with `status` that is the Matrix error `code` and `text`.
fn matrix_refusal(status: u16, code: &str, text: &str) -> ResponseTemplate {
    ResponseTemplate::new(status).set_body_json(json!({ "errcode": code, "error": text }))
}

/// Answers which call backends the homeserver has.
struct TransportsAnswer(CallHomeserver);

impl Respond for TransportsAnswer {
    fn respond(&self, _request: &Request) -> ResponseTemplate {
        let service_url = self.0.traffic().service_url.clone();
        let transports: Vec<Value> = service_url
            .iter()
            .map(|url| json!({ "type": "livekit", "livekit_service_url": url }))
            .collect();
        ResponseTemplate::new(200).set_body_json(json!({ "rtc_transports": transports }))
    }
}

/// Answers call member events: those sent now, and those scheduled.
struct MembershipAnswer(CallHomeserver);

impl Respond for MembershipAnswer {
    fn respond(&self, request: &Request) -> ResponseTemplate {
        let is_delayed = request.url.query_pairs().any(|(name, _)| name == DELAY_PARAM);
        if is_delayed {
            return self.0.traffic().schedule_leave();
        }
        // `/_matrix/client/v3/rooms/{room}/state/…`
        let room = request
            .url
            .path_segments()
            .and_then(|mut segments| segments.nth(4))
            .unwrap_or_default()
            .replace("%21", "!")
            .replace("%3A", ":");
        let content = request.body_json().unwrap_or_default();
        self.0.traffic().take_membership(room, content)
    }
}

/// Answers the restarting and cancelling of delayed events.
struct DelayUpdateAnswer(CallHomeserver);

impl Respond for DelayUpdateAnswer {
    fn respond(&self, request: &Request) -> ResponseTemplate {
        let id = request
            .url
            .path_segments()
            .and_then(|mut segments| segments.next_back());
        let number: Option<usize> = id
            .and_then(|id| id.strip_prefix("delay-"))
            .and_then(|number| number.parse().ok());
        let mut traffic = self.0.traffic();
        if number.is_some_and(|number| number <= traffic.forgotten) {
            return matrix_refusal(404, "M_NOT_FOUND", "no such delayed event");
        }
        let body: Value = request.body_json().unwrap_or_default();
        match body.get("action").and_then(Value::as_str) {
            Some("cancel") => traffic.cancelled = traffic.cancelled.saturating_add(1),
            Some("restart") => traffic.restarted = traffic.restarted.saturating_add(1),
            _ => return matrix_refusal(400, "M_INVALID_PARAM", "no such action"),
        }
        ResponseTemplate::new(200).set_body_json(json!({}))
    }
}

/// Mounts what joining a call asks of a homeserver: it advertises
/// `service_url` as its `LiveKit` transport (MSC4143), hands out `OpenID`
/// tokens, says a room with no encryption event has none, and takes call
/// member events, sent now or delayed (MSC4140), and the restarting and
/// cancelling of the delayed ones. Returns what it was
/// asked, for the test to read and to change the answers.
pub async fn mount_call_backend(server: &MatrixMockServer, service_url: &str) -> CallHomeserver {
    let homeserver = CallHomeserver::default();
    homeserver.advertise(service_url);
    let openid_token = json!({
        "access_token": "openid-token",
        "token_type": "Bearer",
        "matrix_server_name": VIA,
        "expires_in": 3_600_u32,
    });
    let mocks = [
        Mock::given(method("GET"))
            .and(path("/_matrix/client/unstable/org.matrix.msc4143/rtc/transports"))
            .respond_with(TransportsAnswer(homeserver.clone())),
        Mock::given(method("POST"))
            .and(path_regex("^/_matrix/client/v3/user/[^/]+/openid/request_token$"))
            .respond_with(ResponseTemplate::new(200).set_body_json(openid_token)),
        Mock::given(method("GET"))
            .and(path_regex(
                "^/_matrix/client/v3/rooms/[^/]+/state/m\\.room\\.encryption/?$",
            ))
            .respond_with(matrix_refusal(404, "M_NOT_FOUND", "Event not found")),
        Mock::given(method("PUT"))
            .and(path_regex(
                "^/_matrix/client/v3/rooms/[^/]+/state/org\\.matrix\\.msc3401\\.call\\.member/",
            ))
            .respond_with(MembershipAnswer(homeserver.clone())),
        Mock::given(method("POST"))
            .and(path_regex(
                "^/_matrix/client/unstable/org\\.matrix\\.msc4140/delayed_events/[^/]+$",
            ))
            .respond_with(DelayUpdateAnswer(homeserver.clone())),
    ];
    for mock in mocks {
        mock.mount(server.server()).await;
    }
    homeserver
}

/// A call backend's token service (MSC4195), on a server of its own.
pub struct TokenService {
    /// Answers for as long as the service lives.
    server: MockServer,
    /// The body of each request it answered, oldest first.
    requests: Arc<Mutex<Vec<Value>>>,
    /// What requests are answered with; `None` while they get a token.
    scripted: Arc<Mutex<Option<ResponseTemplate>>>,
    /// Whether requests get no answer.
    dark: Arc<AtomicBool>,
}

impl TokenService {
    /// Refuses every later request with `status` and the Matrix error
    /// `code` and `text`.
    pub fn refuse(&self, status: u16, code: &str, text: &str) {
        self.answer(matrix_refusal(status, code, text));
    }

    /// Answers every later request with `answer`, whatever it asks.
    pub fn answer(&self, answer: ResponseTemplate) {
        *self.scripted.lock().unwrap_or_else(PoisonError::into_inner) = Some(answer);
    }

    /// Gives every later request a token again.
    pub fn accept(&self) {
        *self.scripted.lock().unwrap_or_else(PoisonError::into_inner) = None;
    }

    /// Drops the connection of every later request.
    pub fn go_dark(&self) {
        self.dark.store(true, Ordering::SeqCst);
    }

    /// How many requests came, answered or not.
    pub async fn tries(&self) -> usize {
        self.server.received_requests().await.unwrap_or_default().len()
    }

    /// Where the service is: a `livekit_service_url`.
    #[must_use]
    pub fn url(&self) -> String {
        self.server.uri()
    }

    /// The service's own host, with its port: what the core calls it.
    #[must_use]
    pub fn host(&self) -> String {
        self.server.address().to_string()
    }

    /// The host of the `LiveKit` server its tokens are for.
    #[must_use]
    pub fn sfu_host(&self) -> String {
        sfu_host_of(&self.server)
    }

    /// The body of each request it answered, oldest first.
    #[must_use]
    pub fn requests(&self) -> Vec<Value> {
        self.requests.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }
}

/// The host of the `LiveKit` server that the token service on `server` hands
/// out tokens for: each service names one of its own.
fn sfu_host_of(server: &MockServer) -> String {
    format!("sfu.{}.test", server.address().port())
}

/// Hands out tokens for the `LiveKit` server at `sfu`.
struct TokenAnswer {
    /// The `LiveKit` server's URL.
    sfu: String,
    /// The body of each request, oldest first.
    requests: Arc<Mutex<Vec<Value>>>,
    /// What requests are answered with; `None` while they get a token.
    scripted: Arc<Mutex<Option<ResponseTemplate>>>,
}

impl Respond for TokenAnswer {
    fn respond(&self, request: &Request) -> ResponseTemplate {
        self.requests
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(request.body_json().unwrap_or_default());
        let scripted = self.scripted.lock().unwrap_or_else(PoisonError::into_inner).clone();
        scripted.unwrap_or_else(|| ResponseTemplate::new(200).set_body_json(json!({ "url": self.sfu, "jwt": "jwt" })))
    }
}

/// Starts a token service that answers every request with the token `jwt`
/// for the `LiveKit` server `wss://sfu.<port>.test`, where the port is the
/// service's own, so each service names a server of its own.
pub async fn start_token_service() -> TokenService {
    let server = MockServer::start().await;
    let requests = Arc::default();
    let scripted = Arc::default();
    let answer = TokenAnswer {
        sfu: format!("wss://{}", sfu_host_of(&server)),
        requests: Arc::clone(&requests),
        scripted: Arc::clone(&scripted),
    };
    let dark = Arc::new(AtomicBool::new(false));
    let is_dark = Arc::clone(&dark);
    // Mounted first, so it is asked first.
    Mock::given(move |_: &Request| is_dark.load(Ordering::SeqCst))
        .respond_with_err(|_: &Request| io::Error::from(io::ErrorKind::ConnectionReset))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/sfu/get"))
        .respond_with(answer)
        .mount(&server)
        .await;
    TokenService {
        server,
        requests,
        scripted,
        dark,
    }
}

/// A pattern matching `room` in a request path, whether or not its `!` and
/// `:` are percent-encoded.
fn room_id_pattern(room: &str) -> String {
    room.chars()
        .map(|character| match character {
            '!' => "(?:!|%21)".to_owned(),
            ':' => "(?::|%3A|%3a)".to_owned(),
            '.' => "\\.".to_owned(),
            other => other.to_string(),
        })
        .collect()
}

/// An answer the test holds back: [`HeldResponse::arrived`] resolves once
/// the request reaches the server, and the server answers only after
/// [`HeldResponse::release`]. A test acts in that window knowing the
/// request is in flight.
pub struct HeldResponse {
    /// Signalled by the server when the request arrives.
    arrived: Arc<Notify>,
    /// Lets the server answer.
    release: Sender<()>,
}

impl HeldResponse {
    /// A held `answer`, and the responder to mount it with.
    #[must_use]
    pub fn new(answer: ResponseTemplate) -> (Self, HeldResponder) {
        let arrived = Arc::new(Notify::new());
        let (release, released) = channel();
        let responder = HeldResponder {
            answer,
            arrived: Arc::clone(&arrived),
            released: Mutex::new(released),
        };
        (Self { arrived, release }, responder)
    }

    /// Waits until the request has reached the server.
    pub async fn wait_for_request(&self) {
        self.arrived.notified().await;
    }

    /// Lets the server answer.
    pub fn release(&self) {
        // A responder already dropped has nothing left to hold.
        self.release.send(()).unwrap_or_default();
    }
}

/// The server side of [`HeldResponse`], mounted on a wiremock server. While
/// it holds, it blocks wiremock's server thread, so every other request to
/// that server waits too.
pub struct HeldResponder {
    /// What the server answers once released.
    answer: ResponseTemplate,
    /// Tells the test the request arrived.
    arrived: Arc<Notify>,
    /// Waits for the test to let it answer.
    released: Mutex<Receiver<()>>,
}

impl Respond for HeldResponder {
    fn respond(&self, _request: &Request) -> ResponseTemplate {
        self.arrived.notify_one();
        // A test that already failed has dropped its end; answer anyway.
        self.released
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .recv()
            .unwrap_or_default();
        self.answer.clone()
    }
}

/// Why a test couldn't break or mend something in an account's store.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SeamError {
    /// The account has been signed out, and its store deleted.
    #[error(transparent)]
    Ended(#[from] Ended),
    /// The store wouldn't take the value that says what is broken;
    /// `message` is matrix-sdk's own text.
    #[error("the store wouldn't take it: {message}")]
    Store { message: String },
}

impl From<StoreError> for SeamError {
    fn from(error: StoreError) -> Self {
        Self::Store {
            message: error.to_string(),
        }
    }
}

/// Makes setting the sync up fail on every later start of `account`'s
/// store, as a store that is locked or out of space does.
///
/// # Errors
///
/// See [`SeamError`].
pub async fn break_sync_setup(account: &Account) -> Result<(), SeamError> {
    account.set_broken(Seam::SyncSetup, true).await
}

/// Makes `account`'s store refuse every value the core keeps with it from
/// now on (a space's rows, the display name, that a sync has finished), as
/// a store that is locked or out of space does, when `refused` is true;
/// lets it take them again when false.
///
/// # Errors
///
/// See [`SeamError`].
pub async fn refuse_kept_values(account: &Account, refused: bool) -> Result<(), SeamError> {
    account.set_broken(Seam::KeptValues, refused).await
}

/// Makes `account`'s store forget what the server said of its versions and
/// features, as a store that never held an answer: the next start asks
/// the server whether it has sliding sync.
///
/// # Errors
///
/// See [`SeamError`].
pub async fn forget_server_versions(account: &Account) -> Result<(), SeamError> {
    account.forget_server_versions().await
}

/// Makes opening a room's timeline fail on `account`'s store, as a store
/// that won't answer does, until [`mend_timelines`].
///
/// # Errors
///
/// See [`SeamError`].
pub async fn break_timelines(account: &Account) -> Result<(), SeamError> {
    account.set_broken(Seam::Timelines, true).await
}

/// Lets timelines open on `account`'s store again.
///
/// # Errors
///
/// See [`SeamError`].
pub async fn mend_timelines(account: &Account) -> Result<(), SeamError> {
    account.set_broken(Seam::Timelines, false).await
}

/// Makes sending, sending again and deleting fail on `account`'s store,
/// as a store that won't answer does, until [`mend_sends`].
///
/// # Errors
///
/// See [`SeamError`].
pub async fn break_sends(account: &Account) -> Result<(), SeamError> {
    account.set_broken(Seam::Sends, true).await
}

/// Lets the send queue work on `account`'s store again.
///
/// # Errors
///
/// See [`SeamError`].
pub async fn mend_sends(account: &Account) -> Result<(), SeamError> {
    account.set_broken(Seam::Sends, false).await
}

/// Makes reading who is in a call fail on `account`'s store, as a store
/// that won't answer does, until [`mend_call_memberships`].
///
/// # Errors
///
/// See [`SeamError`].
pub async fn break_call_memberships(account: &Account) -> Result<(), SeamError> {
    account.set_broken(Seam::CallMemberships, true).await
}

/// Lets who is in a call be read from `account`'s store again.
///
/// # Errors
///
/// See [`SeamError`].
pub async fn mend_call_memberships(account: &Account) -> Result<(), SeamError> {
    account.set_broken(Seam::CallMemberships, false).await
}

/// Makes `account` not know whether the voice channel `room` is encrypted,
/// as before sync has said, so that joining its call asks the homeserver.
///
/// # Errors
///
/// [`Ended`] once the account is signed out.
pub async fn forget_encryption(account: &Account, room: &RoomId) -> Result<(), Ended> {
    account.forget_encryption(room).await
}

/// The rows `account`'s store keeps for `space`, read from the store
/// itself; `None` when it keeps none.
///
/// # Errors
///
/// [`Ended`] once the account is signed out.
pub async fn kept_space_rows(account: &Account, space: &RoomId) -> Result<Option<Vec<SpaceRow>>, Ended> {
    account.kept_space_rows(space).await
}

/// Has `account`'s store hold `value` as its call settings, whatever it
/// is.
///
/// # Errors
///
/// The store wouldn't take it.
pub async fn keep_call_settings(account: &Account, value: Vec<u8>) -> Result<(), StoreError> {
    account.keep_call_settings(value).await
}

/// Whether `account`'s store holds its call settings as they are now,
/// which it does a moment after each change.
pub async fn are_call_settings_kept(account: &Account) -> bool {
    account.are_call_settings_kept().await
}

/// Puts the delayed leave `delay_id` of `room`'s call off once, as `account`
/// does every 5 s while in the call; returns whether the homeserver did.
///
/// # Errors
///
/// [`Ended`] once the account is signed out.
pub async fn restart_delayed_leave(account: &Account, room: &RoomId, delay_id: &str) -> Result<bool, Ended> {
    account.restart_delayed_leave(room, delay_id).await
}

/// Extends `account`'s membership in `room`'s call, on the backend at
/// `service_url`, to `lifetimes` times 4 h, as it does before one runs out.
///
/// # Errors
///
/// There is no such call, or the homeserver didn't take the membership.
pub async fn extend_call_membership(
    account: &Account,
    room: &RoomId,
    service_url: &str,
    lifetimes: u32,
) -> Result<(), CallError> {
    account.extend_call_membership(room, service_url, lifetimes).await
}

/// The device the tests sign in on.
const SIGNED_IN_DEVICE: &str = "DEVICE1";

/// Has the mock homeserver keep device keys and one-time keys and serve
/// them back, so its clients can encrypt for each other. Returns the access
/// token it knows the signed-in account by: the login must hand out this
/// one, for the homeserver to take the account's keys.
pub async fn mount_encryption(server: &MatrixMockServer) -> String {
    let user = owned_user_id!("@alice:example.org");
    let device = OwnedDeviceId::from(SIGNED_IN_DEVICE);
    // A client that is never used: building it has the homeserver know its
    // token as the account's.
    let known = server
        .client_builder_for_crypto_end_to_end(&user, &device)
        .build()
        .await;
    server.mock_crypto_endpoints_preset().await;
    known.access_token().unwrap_or_default()
}

/// The encrypted to-device events the mock homeserver was sent, oldest
/// first: who each was for, and its content.
#[derive(Clone, Default)]
pub struct SentToDevices {
    /// Who each event was for, user and device, and its content.
    sent: Arc<Mutex<Vec<(String, String, Value)>>>,
    /// How long each send waits for its answer.
    hold: Duration,
}

impl SentToDevices {
    /// The contents sent to `device` of `user`, oldest first.
    #[must_use]
    pub fn to(&self, user: &str, device: &str) -> Vec<Value> {
        let sent = self.sent.lock().unwrap_or_else(PoisonError::into_inner);
        sent.iter()
            .filter(|(to_user, to_device, _)| (to_user.as_str(), to_device.as_str()) == (user, device))
            .map(|(_, _, content)| content.clone())
            .collect()
    }

    /// How many events were sent, to anyone.
    #[must_use]
    pub fn count(&self) -> usize {
        self.sent.lock().unwrap_or_else(PoisonError::into_inner).len()
    }
}

impl Respond for SentToDevices {
    fn respond(&self, request: &Request) -> ResponseTemplate {
        let body: Value = request.body_json().unwrap_or_default();
        let messages = body.get("messages").and_then(Value::as_object);
        let mut sent = self.sent.lock().unwrap_or_else(PoisonError::into_inner);
        for (user, devices) in messages.into_iter().flatten() {
            for (device, content) in devices.as_object().into_iter().flatten() {
                sent.push((user.clone(), device.clone(), content.clone()));
            }
        }
        ResponseTemplate::new(200).set_body_json(json!({})).set_delay(self.hold)
    }
}

/// The requests that send encrypted to-device events.
fn encrypted_to_device_sends() -> MockBuilder {
    Mock::given(method("PUT")).and(path_regex(r"^/_matrix/client/.*/sendToDevice/m\.room\.encrypted/.*"))
}

/// Has the mock homeserver take the encrypted to-device events it is sent,
/// answering each after `hold`.
pub async fn mount_send_to_device(server: &MatrixMockServer, hold: Duration) -> SentToDevices {
    let sent = SentToDevices {
        sent: Arc::default(),
        hold,
    };
    encrypted_to_device_sends()
        .respond_with(sent.clone())
        .mount(server.server())
        .await;
    sent
}

/// Has the mock homeserver answer the next `times` sends of encrypted
/// to-device events with `answer`, ahead of [`mount_send_to_device`].
pub async fn mount_send_to_device_answer(server: &MatrixMockServer, answer: impl Respond + 'static, times: u64) {
    encrypted_to_device_sends()
        .respond_with(answer)
        .up_to_n_times(times)
        .with_priority(1)
        .mount(server.server())
        .await;
}

/// Someone else's device, with keys of its own on the mock homeserver,
/// that decrypts what it is sent.
pub struct EncryptedPeer {
    /// The device's client.
    client: Client,
    /// The call keys it decrypted: each event's content, oldest first.
    call_keys: Arc<Mutex<Vec<Value>>>,
    /// How many of the events sent to it were delivered.
    delivered: AtomicUsize,
}

impl EncryptedPeer {
    /// The `device` of `user`, its keys uploaded to `server`, which must
    /// have [`mount_encryption`].
    ///
    /// # Panics
    ///
    /// The homeserver doesn't take the keys.
    pub async fn new(server: &MatrixMockServer, user: &SdkUserId, device: &str) -> Self {
        let client = server
            .client_builder_for_crypto_end_to_end(user, &OwnedDeviceId::from(device))
            .build()
            .await;
        let call_keys = Arc::new(Mutex::new(Vec::new()));
        let decrypted = Arc::clone(&call_keys);
        client.add_event_handler(
            move |event: Raw<AnyToDeviceEvent>, encryption: Option<EncryptionInfo>| {
                let kind: Option<String> = event.get_field("type").ok().flatten();
                let content: Option<Value> = event.get_field("content").ok().flatten();
                if let Some(content) = content
                    && kind.as_deref() == Some("io.element.call.encryption_keys")
                    && encryption.is_some()
                {
                    decrypted.lock().unwrap_or_else(PoisonError::into_inner).push(content);
                }
                ready(())
            },
        );
        // Uploads the device's keys.
        server.mock_sync().ok_and_run(&client, |_| {}).await;
        Self {
            client,
            call_keys,
            delivered: AtomicUsize::new(0),
        }
    }

    /// Delivers those of `sent`, every encrypted event the signed-in
    /// account sent this device so far, that weren't delivered before, and
    /// returns the call keys decrypted from all of them.
    ///
    /// # Panics
    ///
    /// The peer's sync fails.
    pub async fn receive(&self, server: &MatrixMockServer, sent: &[Value]) -> Vec<Value> {
        let contents = sent
            .get(self.delivered.swap(sent.len(), Ordering::SeqCst)..)
            .unwrap_or_default();
        // The sender's device must be known for its events to be taken.
        let sender = owned_user_id!("@alice:example.org");
        self.client.update_tracked_users_for_testing([&*sender]).await;
        server.mock_sync().ok_and_run(&self.client, |_| {}).await;
        server
            .mock_sync()
            .ok_and_run(&self.client, |sync| {
                for content in contents {
                    sync.add_to_device_event(json!({
                        "type": "m.room.encrypted",
                        "sender": SENDER,
                        "content": content,
                    }));
                }
            })
            .await;
        self.call_keys.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }
}
