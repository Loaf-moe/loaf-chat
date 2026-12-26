//! Voice channels: call rooms in a space and on Home, and the people in
//! their calls.

use alloc::sync::Arc;

use core::time::Duration;
use loaf_core::core::Core;
use loaf_core::ports::secret_store::SecretStore as _;

use eyeball_im::VectorDiff;
use loaf_core::rooms::{Channel, ChannelKind, ConversationKind, DirectRow, Participant, RoomId, Rooms, SpaceRow};
use loaf_core::session::UserId;
use loaf_core::test_support::{
    CallDevice, HeldResponse, MembersAnswer, RoomListAnswer, SyncedRoom, kept_space_rows, members_answer,
    members_requests, mount_hierarchy, mount_members, mount_sliding_sync, now_ms,
};
use serde_json::json;
use tokio::time::sleep;

use crate::lists::{next_batch, rooms, wait_for_end, wait_for_rows, wait_until_ready};
use crate::support::{MockHomeserver, SESSION_KEY, TestDevice, account, empty_ok, launch_signed_in, quit, wait_until};

/// The voice channel the tests put calls in.
const HANGOUT: &str = "!hangout:example.org";

/// The voice room on Home.
const LOUNGE: &str = "!lounge:example.org";

/// The space every test opens.
const LOAF: &str = "!loaf:example.org";

/// An account in the Loaf space, with voice and text channels in it and
/// on Home.
struct Fixture {
    /// The server, which answers for as long as the fixture lives.
    _homeserver: MockHomeserver,
    device: TestDevice,
    core: Arc<Core>,
    /// What sliding sync answers.
    answer: RoomListAnswer,
    /// What sliding sync holds now.
    synced: Vec<SyncedRoom>,
    /// The hangout's members, as `/members` lists them.
    members: MembersAnswer,
    /// The lounge's members, as `/members` lists them.
    lounge_members: MembersAnswer,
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
    mount_hierarchy(&homeserver.mock, LOAF, children).await;
    for (category, listed) in categories {
        mount_hierarchy(&homeserver.mock, category, listed).await;
    }
    let members = mount_members(&homeserver.mock, HANGOUT, &PEOPLE).await;
    let lounge_members = mount_members(&homeserver.mock, LOUNGE, &PEOPLE).await;
    let core = launch_signed_in(&homeserver, &device).await;
    wait_until_ready(&mut rooms(&core).sync().unwrap()).await;
    Fixture {
        _homeserver: homeserver,
        device,
        core,
        answer,
        synced,
        members,
        lounge_members,
    }
}

/// The people the tests put in calls: user id and display name.
const PEOPLE: [(&str, &str); 3] = [
    ("@adalind:example.org", "Adalind"),
    ("@myra:example.org", "Myra"),
    ("@juniper:example.org", "Juniper"),
];

/// The hangout with Adalind and then Myra in its call, and everyone's
/// member event synced.
fn busy_hangout() -> SyncedRoom {
    SyncedRoom::voice("!hangout:example.org", "hangout")
        .with_members(&PEOPLE)
        .in_call(&[
            CallDevice::joined_ago("@myra:example.org", "MYRA", 1_000),
            CallDevice::joined_ago("@adalind:example.org", "ADALIND", 2_000),
        ])
}

/// The hangout with Adalind and then Myra in its call, and only Adalind's
/// member event synced: the store has no name for Myra.
fn hangout_with_a_stranger() -> SyncedRoom {
    SyncedRoom::voice(HANGOUT, "hangout")
        .with_members(&PEOPLE[..1])
        .in_call(&[
            CallDevice::joined_ago("@adalind:example.org", "ADALIND", 2_000),
            CallDevice::joined_ago("@myra:example.org", "MYRA", 1_000),
        ])
}

/// [`synced_rooms`] with `room` in place of the room of its id.
fn rooms_with(room: SyncedRoom) -> Vec<SyncedRoom> {
    let mut synced = synced_rooms();
    synced.retain(|other| other.id() != room.id());
    synced.push(room);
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
    /// Sliding sync answers with `room` in place of the room of its id.
    fn sync_room(&mut self, room: SyncedRoom) {
        self.synced.retain(|synced| synced.id() != room.id());
        self.synced.push(room);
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
        kind: if joined {
            ChannelKind::Voice { in_call: Vec::new() }
        } else {
            ChannelKind::UnjoinedVoice
        },
    }
}

/// A joined text channel named `name`.
fn text(name: &str) -> Channel {
    Channel {
        id: id(name),
        name: name.to_owned(),
        kind: ChannelKind::Text { joined: true },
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

    wait_for_rows(&mut fixture.rooms().space(&id("loaf")).unwrap(), &quiet_rows()).await;
}

#[tokio::test]
async fn a_call_room_on_home_is_a_voice_channel() {
    let fixture = synced_account().await;

    wait_for_rows(&mut fixture.rooms().home_rooms().unwrap(), &[voice("lounge", true)]).await;
}

#[tokio::test]
async fn a_call_room_that_is_direct_is_a_conversation() {
    let fixture = synced_account().await;
    let rooms = fixture.rooms();

    wait_for_rows(
        &mut rooms.direct_messages().unwrap(),
        &[DirectRow::Conversation {
            room: id("adalind"),
            name: "Adalind".to_owned(),
            kind: ConversationKind::Person {
                user: UserId::try_from("@adalind:example.org").unwrap(),
            },
        }],
    )
    .await;
    wait_for_rows(&mut rooms.home_rooms().unwrap(), &[voice("lounge", true)]).await;
}

#[tokio::test]
async fn a_voice_channel_is_voice_after_a_restart_offline() {
    let fixture = synced_account().await;
    wait_for_rows(&mut fixture.rooms().space(&id("loaf")).unwrap(), &quiet_rows()).await;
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
    assert_eq!(rooms(&core).space(&id("loaf")).unwrap().rows(), quiet_rows());
}

#[tokio::test]
async fn people_in_a_call_are_on_the_channel_oldest_first() {
    let fixture = account_holding(rooms_with(busy_hangout()), &loaf_children()).await;

    wait_for_rows(
        &mut fixture.rooms().space(&id("loaf")).unwrap(),
        &rows_with(vec![participant("adalind", "Adalind"), participant("myra", "Myra")]),
    )
    .await;
}

#[tokio::test]
async fn a_person_joining_a_call_arrives_as_an_update() {
    let mut fixture = account_holding(rooms_with(busy_hangout()), &loaf_children()).await;
    let mut rows = fixture.rooms().space(&id("loaf")).unwrap();
    wait_for_rows(
        &mut rows,
        &rows_with(vec![participant("adalind", "Adalind"), participant("myra", "Myra")]),
    )
    .await;

    fixture.sync_room(busy_hangout().in_call(&[CallDevice::joined_ago("@juniper:example.org", "JUNIPER", 0)]));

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
    let mut rows = fixture.rooms().space(&id("loaf")).unwrap();
    wait_for_rows(
        &mut rows,
        &rows_with(vec![participant("adalind", "Adalind"), participant("myra", "Myra")]),
    )
    .await;

    fixture.sync_room(busy_hangout().left_call("@adalind:example.org", "ADALIND"));

    wait_for_rows(&mut rows, &rows_with(vec![participant("myra", "Myra")])).await;
}

#[tokio::test]
async fn a_person_on_two_devices_is_on_the_channel_once() {
    let hangout = busy_hangout().in_call(&[CallDevice::joined_ago("@adalind:example.org", "PHONE", 0)]);
    let fixture = account_holding(rooms_with(hangout), &loaf_children()).await;

    wait_for_rows(
        &mut fixture.rooms().space(&id("loaf")).unwrap(),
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
    wait_for_rows(&mut fixture.rooms().space(&id("loaf")).unwrap(), &wanted).await;
}

#[tokio::test]
async fn kept_rows_hold_nobody() {
    let fixture = account_holding(rooms_with(busy_hangout()), &loaf_children()).await;
    wait_for_rows(
        &mut fixture.rooms().space(&id("loaf")).unwrap(),
        &rows_with(vec![participant("adalind", "Adalind"), participant("myra", "Myra")]),
    )
    .await;

    let kept = kept_space_rows(&account(&fixture.core).unwrap(), &id("loaf")).await;
    assert_eq!(kept, Ok(Some(quiet_rows())));
}

/// Fails unless `members` has been asked for `times` times, and still has
/// 300 ms later: a load starts after the rows that want it are published.
async fn assert_asked_and_no_more(members: &MembersAnswer, times: usize) {
    assert_eq!(members.answered(), times);
    sleep(Duration::from_millis(300)).await;
    assert_eq!(members.answered(), times);
}

/// Loaf's rows with Adalind and then a second person in the hangout.
fn rows_with_adalind_and(local: &str, name: &str) -> Vec<SpaceRow> {
    rows_with(vec![participant("adalind", "Adalind"), participant(local, name)])
}

#[tokio::test]
async fn a_person_sync_named_asks_the_server_nothing() {
    let fixture = account_holding(rooms_with(busy_hangout()), &loaf_children()).await;

    wait_for_rows(
        &mut fixture.rooms().space(&id("loaf")).unwrap(),
        &rows_with_adalind_and("myra", "Myra"),
    )
    .await;
    assert_asked_and_no_more(&fixture.members, 0).await;
}

#[tokio::test]
async fn a_person_the_store_lacks_shows_their_local_part_then_their_name() {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    let synced = rooms_with(hangout_with_a_stranger());
    mount_sliding_sync(&homeserver.mock, &synced, u32::try_from(synced.len()).unwrap()).await;
    mount_hierarchy(&homeserver.mock, LOAF, &loaf_children()).await;
    let (held, responder) = HeldResponse::new(members_answer(HANGOUT, &PEOPLE));
    members_requests(HANGOUT)
        .respond_with(responder)
        .mount(homeserver.mock.server())
        .await;
    let core = launch_signed_in(&homeserver, &device).await;
    wait_until_ready(&mut rooms(&core).sync().unwrap()).await;
    let mut rows = rooms(&core).space(&id("loaf")).unwrap();

    held.wait_for_request().await;
    wait_for_rows(&mut rows, &rows_with_adalind_and("myra", "myra")).await;

    held.release();
    wait_for_rows(&mut rows, &rows_with_adalind_and("myra", "Myra")).await;
}

#[tokio::test]
async fn a_rooms_members_load_once() {
    let mut fixture = account_holding(rooms_with(hangout_with_a_stranger()), &loaf_children()).await;
    let mut rows = fixture.rooms().space(&id("loaf")).unwrap();
    wait_for_rows(&mut rows, &rows_with_adalind_and("myra", "Myra")).await;

    // Juniper's member event never synced either; the loaded list has her.
    fixture.sync_room(hangout_with_a_stranger().in_call(&[CallDevice::joined_ago(
        "@juniper:example.org",
        "JUNIPER",
        0,
    )]));

    wait_for_rows(
        &mut rows,
        &rows_with(vec![
            participant("adalind", "Adalind"),
            participant("myra", "Myra"),
            participant("juniper", "Juniper"),
        ]),
    )
    .await;
    assert_asked_and_no_more(&fixture.members, 1).await;
}

#[tokio::test]
async fn members_that_wont_load_leave_the_local_part_and_are_asked_again() {
    let mut fixture = account_holding(rooms_with(SyncedRoom::voice(HANGOUT, "hangout")), &loaf_children()).await;
    fixture.members.refuse();
    let mut rows = fixture.rooms().space(&id("loaf")).unwrap();
    wait_for_rows(&mut rows, &quiet_rows()).await;

    fixture.sync_room(hangout_with_a_stranger());
    wait_for_rows(&mut rows, &rows_with_adalind_and("myra", "myra")).await;
    wait_until(async || fixture.members.answered() == 1).await;
    assert_eq!(rows.rows(), rows_with_adalind_and("myra", "myra"));

    fixture.members.set(&PEOPLE);
    fixture.sync_room(hangout_with_a_stranger().in_call(&[CallDevice::joined_ago(
        "@juniper:example.org",
        "JUNIPER",
        0,
    )]));
    wait_for_rows(
        &mut rows,
        &rows_with(vec![
            participant("adalind", "Adalind"),
            participant("myra", "Myra"),
            participant("juniper", "Juniper"),
        ]),
    )
    .await;
    assert_asked_and_no_more(&fixture.members, 2).await;
}

#[tokio::test]
async fn a_person_changing_their_name_changes_the_row() {
    let mut fixture = account_holding(rooms_with(busy_hangout()), &loaf_children()).await;
    let mut rows = fixture.rooms().space(&id("loaf")).unwrap();
    wait_for_rows(&mut rows, &rows_with_adalind_and("myra", "Myra")).await;

    let renamed = [PEOPLE[0], ("@myra:example.org", "Myra the Second"), PEOPLE[2]];
    fixture.sync_room(SyncedRoom::voice(HANGOUT, "hangout").with_members(&renamed).in_call(&[
        CallDevice::joined_ago("@myra:example.org", "MYRA", 1_000),
        CallDevice::joined_ago("@adalind:example.org", "ADALIND", 2_000),
    ]));

    wait_for_rows(&mut rows, &rows_with_adalind_and("myra", "Myra the Second")).await;
    assert_asked_and_no_more(&fixture.members, 0).await;
}

#[tokio::test]
async fn signing_out_while_members_load_ends_the_list() {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    let synced = rooms_with(hangout_with_a_stranger());
    mount_sliding_sync(&homeserver.mock, &synced, u32::try_from(synced.len()).unwrap()).await;
    mount_hierarchy(&homeserver.mock, LOAF, &loaf_children()).await;
    let (held, responder) = HeldResponse::new(members_answer(HANGOUT, &PEOPLE));
    members_requests(HANGOUT)
        .respond_with(responder)
        .mount(homeserver.mock.server())
        .await;
    homeserver.mount_logout(empty_ok(), 1).await;
    let core = launch_signed_in(&homeserver, &device).await;
    wait_until_ready(&mut rooms(&core).sync().unwrap()).await;
    let alice = account(&core).unwrap();
    let mut rows = alice.rooms().space(&id("loaf")).unwrap();
    held.wait_for_request().await;

    // The held answer holds the mock server's every answer, the sign-out's
    // too, so it is let go once the sign-out is under way.
    let signing_out = tokio::spawn(async move { alice.sign_out().await });
    held.release();
    signing_out.await.unwrap();

    wait_for_end(&mut rows).await;
}

/// A membership of `user`'s `device` that starts now and runs out after
/// `lasts_ms`.
fn brief_membership<'ids>(user: &'ids str, device: &'ids str, lasts_ms: u64) -> CallDevice<'ids> {
    CallDevice {
        user,
        device,
        joined_ms: now_ms(),
        expires_ms: lasts_ms,
    }
}

#[tokio::test]
async fn a_membership_that_runs_out_leaves_with_no_sync() {
    let mut fixture = synced_account().await;
    let mut rows = fixture.rooms().space(&id("loaf")).unwrap();
    wait_for_rows(&mut rows, &quiet_rows()).await;

    // Stamped once the list is up, so the membership outlasts its arrival.
    fixture.sync_room(SyncedRoom::voice(HANGOUT, "hangout").with_members(&PEOPLE).in_call(&[
        CallDevice::joined_ago("@adalind:example.org", "ADALIND", 2_000),
        brief_membership("@myra:example.org", "MYRA", 2_000),
    ]));
    wait_for_rows(&mut rows, &rows_with_adalind_and("myra", "Myra")).await;

    wait_for_rows(&mut rows, &rows_with(vec![participant("adalind", "Adalind")])).await;
}

#[tokio::test]
async fn members_that_wont_load_arent_asked_for_again_when_a_membership_runs_out() {
    let mut fixture = synced_account().await;
    fixture.members.refuse();
    let mut rows = fixture.rooms().space(&id("loaf")).unwrap();
    wait_for_rows(&mut rows, &quiet_rows()).await;

    fixture.sync_room(
        SyncedRoom::voice(HANGOUT, "hangout")
            .with_members(&PEOPLE[..1])
            .in_call(&[
                CallDevice::joined_ago("@adalind:example.org", "ADALIND", 2_000),
                CallDevice::joined_ago("@myra:example.org", "MYRA", 1_000),
                brief_membership("@juniper:example.org", "JUNIPER", 2_000),
            ]),
    );
    wait_for_rows(
        &mut rows,
        &rows_with(vec![
            participant("adalind", "Adalind"),
            participant("myra", "myra"),
            participant("juniper", "juniper"),
        ]),
    )
    .await;
    wait_until(async || fixture.members.answered() == 1).await;

    wait_for_rows(&mut rows, &rows_with_adalind_and("myra", "myra")).await;
    assert_asked_and_no_more(&fixture.members, 1).await;
}

/// The lounge with Adalind and then Myra in its call, and only Adalind's
/// member event synced: the store has no name for Myra.
fn lounge_with_a_stranger() -> SyncedRoom {
    SyncedRoom::voice(LOUNGE, "lounge")
        .with_members(&PEOPLE[..1])
        .in_call(&[
            CallDevice::joined_ago("@adalind:example.org", "ADALIND", 2_000),
            CallDevice::joined_ago("@myra:example.org", "MYRA", 1_000),
        ])
}

/// Home's rooms with Adalind and then a second person in the lounge.
fn lounge_with_adalind_and(local: &str, name: &str) -> [Channel; 1] {
    [Channel {
        kind: ChannelKind::Voice {
            in_call: vec![participant("adalind", "Adalind"), participant(local, name)],
        },
        ..voice("lounge", true)
    }]
}

#[tokio::test]
async fn people_in_a_home_voice_rooms_call_are_on_the_channel() {
    let lounge = SyncedRoom::voice(LOUNGE, "lounge").with_members(&PEOPLE).in_call(&[
        CallDevice::joined_ago("@myra:example.org", "MYRA", 1_000),
        CallDevice::joined_ago("@adalind:example.org", "ADALIND", 2_000),
    ]);
    let fixture = account_holding(rooms_with(lounge), &loaf_children()).await;

    wait_for_rows(
        &mut fixture.rooms().home_rooms().unwrap(),
        &lounge_with_adalind_and("myra", "Myra"),
    )
    .await;
}

#[tokio::test]
async fn a_home_voice_room_asks_for_no_members_until_its_list_is_held() {
    let fixture = account_holding(rooms_with(lounge_with_a_stranger()), &loaf_children()).await;
    // Loaf's rows come from the same sync as the lounge's call.
    wait_for_rows(&mut fixture.rooms().space(&id("loaf")).unwrap(), &quiet_rows()).await;
    sleep(Duration::from_millis(300)).await;
    assert_eq!(fixture.lounge_members.answered(), 0);

    let mut home = fixture.rooms().home_rooms().unwrap();

    wait_for_rows(&mut home, &lounge_with_adalind_and("myra", "Myra")).await;
    assert_asked_and_no_more(&fixture.lounge_members, 1).await;
}

#[tokio::test]
async fn dropping_homes_rooms_stops_the_member_loads() {
    let mut fixture = synced_account().await;
    let mut home = fixture.rooms().home_rooms().unwrap();
    wait_for_rows(&mut home, &[voice("lounge", true)]).await;
    drop(home);

    // One sync brings a stranger to the lounge and people to the hangout,
    // so Loaf's rows say when it has arrived.
    fixture.sync_room(lounge_with_a_stranger());
    fixture.sync_room(busy_hangout());
    wait_for_rows(
        &mut fixture.rooms().space(&id("loaf")).unwrap(),
        &rows_with_adalind_and("myra", "Myra"),
    )
    .await;
    sleep(Duration::from_millis(300)).await;

    assert_eq!(fixture.lounge_members.answered(), 0);
}
