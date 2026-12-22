//! Voice channels: call rooms in a space and on Home, and the people in
//! their calls.

use alloc::sync::Arc;

use loaf_core::core::Core;
use loaf_core::ports::secret_store::SecretStore as _;
use std::time::{SystemTime, UNIX_EPOCH};

use eyeball_im::VectorDiff;
use loaf_core::rooms::{Channel, ChannelKind, ConversationKind, DirectRow, Participant, RoomId, Rooms, SpaceRow};
use loaf_core::session::UserId;
use loaf_core::test_support::{
    CallDevice, HierarchyAnswer, RoomListAnswer, SyncedRoom, kept_space_rows, mount_hierarchy, mount_sliding_sync,
};
use serde_json::json;

use crate::lists::{next_batch, rooms, wait_for_rows, wait_until_ready};
use crate::support::{MockHomeserver, SESSION_KEY, TestDevice, account, launch_signed_in, quit};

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

/// Signs in to an account holding `synced`, in a Loaf whose hierarchy
/// lists `children`, and waits for the first sync.
async fn account_holding(synced: Vec<SyncedRoom>, children: &[SyncedRoom]) -> Fixture {
    account_with(synced, children, &[]).await
}

/// Signs in to an account holding `synced`, in a Loaf whose hierarchy
/// lists `children`, with the hierarchy of each of `categories` besides,
/// and waits for the first sync.
async fn account_with(
    synced: Vec<SyncedRoom>,
    children: &[SyncedRoom],
    categories: &[(&str, &[SyncedRoom])],
) -> Fixture {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    let total = u32::try_from(synced.len()).unwrap();
    let answer = mount_sliding_sync(&homeserver.mock, &synced, total).await;
    let hierarchy = mount_hierarchy(&homeserver.mock, LOAF, children).await;
    for (category, listed) in categories {
        mount_hierarchy(&homeserver.mock, category, listed).await;
    }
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

/// The people the tests put in calls: user id and display name.
const PEOPLE: [(&str, &str); 3] = [
    ("@adalind:example.org", "Adalind"),
    ("@myra:example.org", "Myra"),
    ("@juniper:example.org", "Juniper"),
];

/// Now, in milliseconds after the Unix epoch.
fn now_ms() -> u64 {
    u64::try_from(SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis()).unwrap()
}

/// `user`'s device `device`, in a call since `ago_ms` milliseconds ago on
/// a membership that lasts an hour.
fn device<'names>(user: &'names str, device: &'names str, ago_ms: u64) -> CallDevice<'names> {
    CallDevice {
        user,
        device,
        joined_ms: now_ms() - ago_ms,
        expires_ms: 3_600_000,
    }
}

/// The hangout with Adalind and then Myra in its call, and everyone's
/// member event synced.
fn busy_hangout() -> SyncedRoom {
    SyncedRoom::voice("!hangout:example.org", "hangout")
        .with_members(&PEOPLE)
        .in_call(&[
            device("@myra:example.org", "MYRA", 1_000),
            device("@adalind:example.org", "ADALIND", 2_000),
        ])
}

/// [`synced_rooms`] with the hangout as `hangout`.
fn rooms_with(hangout: SyncedRoom) -> Vec<SyncedRoom> {
    let mut synced = synced_rooms();
    synced.retain(|room| room.id() != hangout.id());
    synced.push(hangout);
    synced
}

/// Someone in a call: `@{local}:example.org`, shown as `name`.
fn participant(local: &str, name: &str) -> Participant {
    Participant {
        user: UserId::try_from(format!("@{local}:example.org")).unwrap(),
        name: name.to_owned(),
    }
}

/// Loaf's rows with `in_call` in the hangout.
fn rows_with(in_call: Vec<Participant>) -> Vec<SpaceRow> {
    let mut rows = quiet_rows();
    rows[0] = SpaceRow::Channel(Channel {
        kind: ChannelKind::Voice { in_call },
        ..voice("hangout", true)
    });
    rows
}

/// Signs in to the account of [`synced_rooms`].
async fn synced_account() -> Fixture {
    account_holding(synced_rooms(), &loaf_children()).await
}

impl Fixture {
    /// Sliding sync answers with the hangout as `hangout`.
    fn sync_hangout(&mut self, hangout: SyncedRoom) {
        self.synced = rooms_with(hangout);
        let total = u32::try_from(self.synced.len()).unwrap();
        self.answer.set(&self.synced, total);
    }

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

#[tokio::test]
async fn people_in_a_call_are_on_the_channel_oldest_first() {
    let fixture = account_holding(rooms_with(busy_hangout()), &loaf_children()).await;

    wait_for_rows(
        &mut fixture.rooms().space(&id("loaf")),
        &rows_with(vec![participant("adalind", "Adalind"), participant("myra", "Myra")]),
    )
    .await;
}

#[tokio::test]
async fn a_person_joining_a_call_arrives_as_an_update() {
    let mut fixture = account_holding(rooms_with(busy_hangout()), &loaf_children()).await;
    let mut rows = fixture.rooms().space(&id("loaf"));
    wait_for_rows(
        &mut rows,
        &rows_with(vec![participant("adalind", "Adalind"), participant("myra", "Myra")]),
    )
    .await;

    fixture.sync_hangout(busy_hangout().in_call(&[device("@juniper:example.org", "JUNIPER", 0)]));

    let batch = next_batch(&mut rows).await;
    assert!(
        matches!(batch.as_slice(), [VectorDiff::Set { index: 0, value: _ }]),
        "the hangout's row wasn't set alone: {batch:?}"
    );
    assert_eq!(
        rows.rows(),
        rows_with(vec![
            participant("adalind", "Adalind"),
            participant("myra", "Myra"),
            participant("juniper", "Juniper"),
        ])
    );
}

#[tokio::test]
async fn a_person_leaving_a_call_leaves_the_channel() {
    let mut fixture = account_holding(rooms_with(busy_hangout()), &loaf_children()).await;
    let mut rows = fixture.rooms().space(&id("loaf"));
    wait_for_rows(
        &mut rows,
        &rows_with(vec![participant("adalind", "Adalind"), participant("myra", "Myra")]),
    )
    .await;

    fixture.sync_hangout(busy_hangout().left_call("@adalind:example.org", "ADALIND"));

    wait_for_rows(&mut rows, &rows_with(vec![participant("myra", "Myra")])).await;
}

#[tokio::test]
async fn a_person_on_two_devices_is_on_the_channel_once() {
    let hangout = busy_hangout().in_call(&[device("@adalind:example.org", "PHONE", 0)]);
    let fixture = account_holding(rooms_with(hangout), &loaf_children()).await;

    wait_for_rows(
        &mut fixture.rooms().space(&id("loaf")),
        &rows_with(vec![participant("adalind", "Adalind"), participant("myra", "Myra")]),
    )
    .await;
}

#[tokio::test]
async fn a_room_in_two_categories_holds_its_people_twice() {
    let mut synced = rooms_with(busy_hangout());
    synced.push(SyncedRoom::space("!side:example.org", "Side").with_children(&["!hangout:example.org"]));
    let mut children = loaf_children();
    children.push(SyncedRoom::space("!side:example.org", "Side"));
    let side = [SyncedRoom::voice("!hangout:example.org", "hangout")];
    let fixture = account_with(synced, &children, &[("!side:example.org", &side)]).await;

    let mut wanted = rows_with(vec![participant("adalind", "Adalind"), participant("myra", "Myra")]);
    wanted.push(SpaceRow::Category {
        id: id("side"),
        path: vec!["Side".to_owned()],
        joined: true,
    });
    wanted.push(wanted[0].clone());
    wait_for_rows(&mut fixture.rooms().space(&id("loaf")), &wanted).await;
}

#[tokio::test]
async fn kept_rows_hold_nobody() {
    let fixture = account_holding(rooms_with(busy_hangout()), &loaf_children()).await;
    wait_for_rows(
        &mut fixture.rooms().space(&id("loaf")),
        &rows_with(vec![participant("adalind", "Adalind"), participant("myra", "Myra")]),
    )
    .await;

    let kept = kept_space_rows(&account(&fixture.core).unwrap(), &id("loaf")).await;
    assert_eq!(kept, Some(quiet_rows()));
}
