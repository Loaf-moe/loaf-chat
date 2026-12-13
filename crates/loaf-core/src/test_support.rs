//! Test helpers the core's tests and the apps' tests share, behind the
//! `test-support` feature.

use alloc::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Mutex, PoisonError};

use matrix_sdk::test_utils::mocks::MatrixMockServer;
use serde_json::{Map, Value, json};
use tokio::sync::Notify;
use wiremock::matchers::{body_partial_json, method, path};
use wiremock::{Mock, MockBuilder, Request, Respond, ResponseTemplate};

/// Where clients send Simplified Sliding Sync (MSC4186) requests.
pub const SLIDING_SYNC_PATH: &str = "/_matrix/client/unstable/org.matrix.simplified_msc3575/sync";

/// The sliding sync connection matrix-sdk-ui's room list runs on.
const ROOM_LIST_CONNECTION: &str = "room-list";

/// The sliding sync connection matrix-sdk-ui's encryption sync runs on.
const ENCRYPTION_CONNECTION: &str = "encryption";

/// The account every synced room's events come from.
const SENDER: &str = "@alice:example.org";

/// A room as the mock homeserver's sliding sync sends it.
#[derive(Debug, Clone)]
pub struct SyncedRoom {
    /// The room's id, such as `!alpha:example.org`.
    id: String,
    /// The room's name.
    name: String,
    /// Whether the room is a space.
    is_space: bool,
}

impl SyncedRoom {
    /// A joined room named `name`.
    #[must_use]
    pub fn room(id: &str, name: &str) -> Self {
        Self {
            id: id.to_owned(),
            name: name.to_owned(),
            is_space: false,
        }
    }

    /// A joined space named `name`.
    #[must_use]
    pub fn space(id: &str, name: &str) -> Self {
        Self {
            is_space: true,
            ..Self::room(id, name)
        }
    }

    /// The room as a sliding sync response's `rooms` entry.
    fn to_json(&self) -> Value {
        let mut create = json!({ "room_version": "11" });
        if self.is_space
            && let Some(content) = create.as_object_mut()
        {
            content.insert("type".to_owned(), json!("m.space"));
        }
        json!({
            "name": self.name,
            "initial": true,
            "required_state": [{
                "type": "m.room.create",
                "state_key": "",
                "content": create,
                "sender": SENDER,
                "event_id": format!("$create-{}", self.id),
                "origin_server_ts": 0,
            }],
            "timeline": [],
            "bump_stamp": 1,
        })
    }
}

/// The room list's sliding sync answer: `rooms`, with `total` as the
/// server's count of the account's rooms.
#[must_use]
pub fn room_list_answer(rooms: &[SyncedRoom], total: u32) -> ResponseTemplate {
    let rooms: Map<String, Value> = rooms.iter().map(|room| (room.id.clone(), room.to_json())).collect();
    ResponseTemplate::new(200).set_body_json(json!({
        "pos": "0",
        "lists": { "all_rooms": { "count": total } },
        "rooms": rooms,
        "extensions": {},
    }))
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
/// changes while the sync runs.
#[derive(Clone)]
pub struct RoomListAnswer(Arc<Mutex<ResponseTemplate>>);

impl RoomListAnswer {
    /// Answers every later request with `rooms`, counting `total` rooms.
    pub fn set(&self, rooms: &[SyncedRoom], total: u32) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = room_list_answer(rooms, total);
    }
}

impl Respond for RoomListAnswer {
    fn respond(&self, _request: &Request) -> ResponseTemplate {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }
}

/// Mounts `/versions` with Simplified Sliding Sync (MSC4186) on, an empty
/// answer to the encryption sync, and an answer to the room list's sync
/// holding `rooms`, counting `total` rooms. Every request is answered at
/// once. This `/versions` takes precedence over one mounted without the
/// feature. Returns the room list's answer, for the test to change.
///
/// wiremock 0.6.5 sorts its mocks by priority in place, after which a
/// scoped mock's guard removes the wrong one; answers here change through
/// [`RoomListAnswer`], and no mock is scoped.
pub async fn mount_sliding_sync(server: &MatrixMockServer, rooms: &[SyncedRoom], total: u32) -> RoomListAnswer {
    server
        .mock_versions()
        .with_simplified_sliding_sync()
        .ok()
        .with_priority(2)
        .mount()
        .await;
    sliding_sync_on(ENCRYPTION_CONNECTION)
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "pos": "0" })))
        .mount(server.server())
        .await;
    let answer = RoomListAnswer(Arc::new(Mutex::new(room_list_answer(rooms, total))));
    room_list_sync()
        .respond_with(answer.clone())
        .mount(server.server())
        .await;
    answer
}

/// An answer the test holds back: [`HeldResponse::arrived`] resolves once
/// the request reaches the server, and the server answers only after
/// [`HeldResponse::release`]. A test acts in that window knowing the
/// request is in flight, rather than guessing it from a sleep.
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
