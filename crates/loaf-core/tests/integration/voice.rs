//! Voice channels: call rooms in a space and on Home, and the people in
//! their calls.

use alloc::sync::Arc;

use loaf_core::core::Core;
use loaf_core::ports::secret_store::SecretStore as _;
use loaf_core::rooms::{Channel, ChannelKind, ConversationKind, DirectRow, RoomId, Rooms, SpaceRow};
use loaf_core::test_support::{HierarchyAnswer, RoomListAnswer, SyncedRoom, mount_hierarchy, mount_sliding_sync};
use serde_json::json;

use crate::lists::{rooms, wait_for_rows, wait_until_ready};
use crate::support::{MockHomeserver, SESSION_KEY, TestDevice, launch_signed_in, quit};

/// The space every test opens.
const LOAF: &str = "!loaf:example.org";

/// An account in the Loaf space, with voice and text channels in it and
/// on Home.
struct Fixture {
    homeserver: MockHomeserver,
    device: TestDevice,
    core: Arc<Core>,
    /// What sliding sync answers.
    answer: RoomListAnswer,
    /// What sliding sync holds now.
    synced: Vec<SyncedRoom>,
    /// Loaf's hierarchy.
    hierarchy: HierarchyAnswer,
}

/// What Loaf's hierarchy lists: a joined voice channel, a voice channel
/// the account isn't in, and a joined text channel.
fn loaf_children() -> Vec<SyncedRoom> {
    vec![
        SyncedRoom::voice("!hangout:example.org", "hangout"),
        SyncedRoom::voice("!stage:example.org", "stage"),
        SyncedRoom::room("!general:example.org", "general"),
    ]
}

/// What sliding sync sends: Loaf and its joined channels, and on Home a
/// voice room and a call room that is a direct message.
fn synced_rooms() -> Vec<SyncedRoom> {
    vec![
        SyncedRoom::space(LOAF, "Loaf").with_children(&[
            "!hangout:example.org",
            "!stage:example.org",
            "!general:example.org",
        ]),
        SyncedRoom::voice("!hangout:example.org", "hangout"),
        SyncedRoom::room("!general:example.org", "general"),
        SyncedRoom::voice("!lounge:example.org", "lounge"),
        SyncedRoom::voice("!adalind:example.org", "")
            .direct_with(&["@adalind:example.org"])
            .with_heroes(&[("@adalind:example.org", "Adalind")]),
    ]
}

/// Signs in to an account holding `synced` and waits for the first sync.
async fn account_holding(synced: Vec<SyncedRoom>, children: &[SyncedRoom]) -> Fixture {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    let total = u32::try_from(synced.len()).unwrap();
    let answer = mount_sliding_sync(&homeserver.mock, &synced, total).await;
    let hierarchy = mount_hierarchy(&homeserver.mock, LOAF, children).await;
    let core = launch_signed_in(&homeserver, &device).await;
    wait_until_ready(&rooms(&core).sync()).await;
    Fixture {
        homeserver,
        device,
        core,
        answer,
        synced,
        hierarchy,
    }
}

/// Signs in to the account of [`synced_rooms`].
async fn synced_account() -> Fixture {
    account_holding(synced_rooms(), &loaf_children()).await
}

impl Fixture {
    /// The signed-in account's rooms.
    fn rooms(&self) -> Rooms {
        rooms(&self.core)
    }
}

/// The room id `!{name}:example.org`.
fn id(name: &str) -> RoomId {
    RoomId::try_from(format!("!{name}:example.org")).unwrap()
}

/// A voice channel named `name` with nobody in its call.
fn voice(name: &str, joined: bool) -> Channel {
    Channel {
        id: id(name),
        name: name.to_owned(),
        joined,
        kind: ChannelKind::Voice { in_call: Vec::new() },
    }
}

/// A joined text channel named `name`.
fn text(name: &str) -> Channel {
    Channel {
        id: id(name),
        name: name.to_owned(),
        joined: true,
        kind: ChannelKind::Text,
    }
}

/// Loaf's rows with nobody in a call.
fn quiet_rows() -> Vec<SpaceRow> {
    vec![
        SpaceRow::Channel(voice("hangout", true)),
        SpaceRow::Channel(voice("stage", false)),
        SpaceRow::Channel(text("general")),
    ]
}

#[tokio::test]
async fn a_call_room_in_a_space_is_a_voice_channel() {
    let fixture = synced_account().await;

    wait_for_rows(&mut fixture.rooms().space(&id("loaf")), &quiet_rows()).await;
}

#[tokio::test]
async fn a_call_room_on_home_is_a_voice_channel() {
    let fixture = synced_account().await;

    wait_for_rows(&mut fixture.rooms().home_rooms(), &[voice("lounge", true)]).await;
}

#[tokio::test]
async fn a_call_room_that_is_direct_is_a_conversation() {
    let fixture = synced_account().await;
    let rooms = fixture.rooms();

    wait_for_rows(
        &mut rooms.direct_messages(),
        &[DirectRow::Conversation {
            room: id("adalind"),
            name: "Adalind".to_owned(),
            kind: ConversationKind::Person,
        }],
    )
    .await;
    wait_for_rows(&mut rooms.home_rooms(), &[voice("lounge", true)]).await;
}

#[tokio::test]
async fn a_voice_channel_is_voice_after_a_restart_offline() {
    let fixture = synced_account().await;
    wait_for_rows(&mut fixture.rooms().space(&id("loaf")), &quiet_rows()).await;
    quit(fixture.core).await;

    // Point the stored session at a port nothing listens on.
    let mut stored = fixture.device.stored_session().await.unwrap();
    stored["homeserver"] = json!("http://127.0.0.1:1/");
    fixture
        .device
        .secrets
        .set(SESSION_KEY, &stored.to_string())
        .await
        .unwrap();

    let core = fixture.device.launch().await;
    assert_eq!(rooms(&core).space(&id("loaf")).rows(), quiet_rows());
}
