//! The rail's spaces, a space's rows and Home's two lists, as they sync.

use alloc::sync::Arc;
use core::fmt::Debug;
use core::time::Duration;

use eyeball_im::VectorDiff;
use loaf_core::core::Core;
use loaf_core::ports::secret_store::SecretStore as _;
use loaf_core::rooms::{
    Channel, ChannelKind, ConversationKind, DirectRow, LiveList, RoomId, Rooms, Space, SpaceRow, SyncState, SyncStates,
};
use loaf_core::session::UserId;
use loaf_core::test_support::{
    HierarchyAnswer, RoomListAnswer, SyncedRoom, kept_space_rows, mount_hierarchy, mount_sliding_sync,
    refuse_kept_values,
};
use serde_json::json;
use tokio::time::timeout;

use crate::support::{
    MockHomeserver, SESSION_KEY, TestDevice, account, empty_ok, hold_hierarchy, launch_signed_in, quit, wait_until,
};

/// The test account's spaces, rooms and direct messages, and the
/// hierarchies its spaces answer with.
struct Fixture {
    homeserver: MockHomeserver,
    device: TestDevice,
    core: Arc<Core>,
    /// What sliding sync answers.
    answer: RoomListAnswer,
    /// What sliding sync holds now.
    synced: Vec<SyncedRoom>,
    /// Loaf's hierarchy.
    loaf: HierarchyAnswer,
    /// Projects' hierarchy.
    projects: HierarchyAnswer,
}

/// Loaf's channels, as its hierarchy lists them: two joined channels and
/// the Projects category.
fn loaf_children() -> Vec<SyncedRoom> {
    vec![
        SyncedRoom::room("!welcome:example.org", "welcome"),
        SyncedRoom::room("!general:example.org", "general"),
        SyncedRoom::space("!projects:example.org", "Projects"),
    ]
}

/// Projects' channels: a joined one, one the account isn't in, and the
/// nested Archive.
fn projects_children() -> Vec<SyncedRoom> {
    vec![
        SyncedRoom::room("!plans:example.org", "plans"),
        SyncedRoom::room("!infra:example.org", "infra"),
        SyncedRoom::space("!archive:example.org", "Archive"),
    ]
}

/// Everything sliding sync sends for the account: three top-level spaces,
/// Loaf with its categories, two direct rooms with Bob, one with Carol, a
/// group chat, and two rooms outside every space. `infra` isn't joined, so
/// it isn't synced.
fn synced_rooms() -> Vec<SyncedRoom> {
    vec![
        SyncedRoom::space("!family:example.org", "Family"),
        SyncedRoom::space("!games:example.org", "Games"),
        SyncedRoom::space("!loaf:example.org", "Loaf").with_children(&[
            "!welcome:example.org",
            "!general:example.org",
            "!projects:example.org",
        ]),
        SyncedRoom::space("!projects:example.org", "Projects").with_children(&[
            "!plans:example.org",
            "!infra:example.org",
            "!archive:example.org",
        ]),
        SyncedRoom::space("!archive:example.org", "Archive").with_children(&["!old:example.org"]),
        SyncedRoom::room("!welcome:example.org", "welcome"),
        SyncedRoom::room("!general:example.org", "general"),
        SyncedRoom::room("!plans:example.org", "plans"),
        SyncedRoom::room("!old:example.org", "old"),
        SyncedRoom::room("!bob-work:example.org", "Bob work")
            .direct_with(&["@bob:example.org"])
            .with_heroes(&[("@bob:example.org", "Bob")])
            .active_at(5),
        SyncedRoom::room("!carol:example.org", "")
            .direct_with(&["@carol:example.org"])
            .with_heroes(&[("@carol:example.org", "Carol")])
            .active_at(4),
        SyncedRoom::room("!bob:example.org", "")
            .direct_with(&["@bob:example.org"])
            .with_heroes(&[("@bob:example.org", "Bob")])
            .active_at(3),
        SyncedRoom::room("!group:example.org", "")
            .with_heroes(&[("@dave:example.org", "Dave"), ("@erin:example.org", "Erin")])
            .active_at(2),
        SyncedRoom::room("!gus:example.org", "").with_heroes(&[("@gus:example.org", "Gus")]),
        SyncedRoom::room("!kitchen:example.org", "kitchen"),
        SyncedRoom::room("!books:example.org", "books"),
    ]
}

/// Signs in to an account holding [`synced_rooms`] and waits for the
/// first sync to finish.
async fn synced_account() -> Fixture {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    let synced = synced_rooms();
    let total = u32::try_from(synced.len()).unwrap();
    let answer = mount_sliding_sync(&homeserver.mock, &synced, total).await;
    let loaf = mount_hierarchy(&homeserver.mock, "!loaf:example.org", &loaf_children()).await;
    let projects = mount_hierarchy(&homeserver.mock, "!projects:example.org", &projects_children()).await;
    mount_hierarchy(
        &homeserver.mock,
        "!archive:example.org",
        &[SyncedRoom::room("!old:example.org", "old")],
    )
    .await;
    for space in ["!family:example.org", "!games:example.org"] {
        mount_hierarchy(&homeserver.mock, space, &[]).await;
    }
    let core = launch_signed_in(&homeserver, &device).await;
    wait_until_ready(&mut rooms(&core).sync().unwrap()).await;
    Fixture {
        homeserver,
        device,
        core,
        answer,
        synced,
        loaf,
        projects,
    }
}

impl Fixture {
    /// Sliding sync answers with what it holds now, changed by `change`.
    fn sync(&mut self, change: impl FnOnce(&mut Vec<SyncedRoom>)) {
        change(&mut self.synced);
        let total = u32::try_from(self.synced.len()).unwrap();
        self.answer.set(&self.synced, total);
    }

    /// The signed-in account's rooms.
    fn rooms(&self) -> Rooms {
        rooms(&self.core)
    }
}

/// The signed-in account's rooms.
pub fn rooms(core: &Core) -> Rooms {
    account(core).unwrap().rooms()
}

/// Waits until `states` reports `Ready`, failing the test after five
/// seconds or if the states end first.
pub async fn wait_until_ready(states: &mut SyncStates) {
    timeout(Duration::from_secs(5), async {
        loop {
            match states.next().await {
                Some(SyncState::Ready { reachable: _ }) => return,
                Some(_) => {}
                None => panic!("the sync states ended before it was ready"),
            }
        }
    })
    .await
    .unwrap_or_else(|_| panic!("the sync never became ready: {:?}", states.get()));
}

/// The room id `!{name}:example.org`.
fn id(name: &str) -> RoomId {
    RoomId::try_from(format!("!{name}:example.org")).unwrap()
}

fn user(name: &str) -> UserId {
    UserId::try_from(format!("@{name}:example.org").as_str()).unwrap()
}

fn space(name: &str, shown: &str) -> Space {
    Space {
        id: id(name),
        name: shown.to_owned(),
    }
}

fn channel(name: &str, joined: bool) -> Channel {
    Channel {
        id: id(name),
        name: name.to_owned(),
        kind: ChannelKind::Text { joined },
    }
}

fn channel_row(name: &str, joined: bool) -> SpaceRow {
    SpaceRow::Channel(channel(name, joined))
}

fn category_row(name: &str, path: &[&str]) -> SpaceRow {
    SpaceRow::Category {
        id: id(name),
        path: path.iter().map(|&part| part.to_owned()).collect(),
        joined: true,
    }
}

fn conversation(room: &str, name: &str, kind: ConversationKind) -> DirectRow {
    DirectRow::Conversation {
        room: id(room),
        name: name.to_owned(),
        kind,
    }
}

/// The rail as synced: the user has given no order, so by id.
fn synced_spaces() -> Vec<Space> {
    vec![
        space("family", "Family"),
        space("games", "Games"),
        space("loaf", "Loaf"),
    ]
}

/// Loaf's rows: its own channels, then Projects with its channels, then
/// Projects / Archive with its own.
fn loaf_rows() -> Vec<SpaceRow> {
    vec![
        channel_row("welcome", true),
        channel_row("general", true),
        category_row("projects", &["Projects"]),
        channel_row("plans", true),
        channel_row("infra", false),
        category_row("archive", &["Projects", "Archive"]),
        channel_row("old", true),
    ]
}

/// Home's direct messages, most recent first: Bob's two rooms under his
/// name, Carol, the group chat, then Gus, whose room `m.direct` doesn't
/// name.
fn synced_direct_rows() -> Vec<DirectRow> {
    vec![
        DirectRow::Person {
            user: user("bob"),
            name: "Bob".to_owned(),
        },
        DirectRow::Nested {
            room: id("bob-work"),
            name: Some("Bob work".to_owned()),
        },
        DirectRow::Nested {
            room: id("bob"),
            name: None,
        },
        conversation("carol", "Carol", ConversationKind::Person { user: user("carol") }),
        conversation("group", "Dave, Erin", ConversationKind::Group),
        conversation("gus", "Gus", ConversationKind::Person { user: user("gus") }),
    ]
}

/// Home's rooms, by name.
fn synced_home_rooms() -> Vec<Channel> {
    vec![channel("books", true), channel("kitchen", true)]
}

/// Waits until `list` holds `wanted`, failing the test after five seconds
/// or if the list ends first.
pub async fn wait_for_rows<T>(list: &mut LiveList<T>, wanted: &[T])
where
    T: Clone + Debug + PartialEq + Send + Sync + 'static,
{
    let reached = timeout(Duration::from_secs(5), async {
        while list.rows() != wanted {
            assert!(list.next().await.is_some(), "the list ended at {:?}", list.rows());
        }
    })
    .await;
    assert!(
        reached.is_ok(),
        "the list never held {wanted:?}; it holds {:?}",
        list.rows()
    );
}

/// The next batch of `list`, failing the test after five seconds.
pub async fn next_batch<T>(list: &mut LiveList<T>) -> Vec<VectorDiff<T>>
where
    T: Clone + Send + Sync + 'static,
{
    timeout(Duration::from_secs(5), list.next())
        .await
        .expect("no change arrived")
        .expect("the list ended")
}

/// Waits until `list` ends, failing the test after five seconds.
pub async fn wait_for_end<T>(list: &mut LiveList<T>)
where
    T: Clone + Send + Sync + 'static,
{
    timeout(Duration::from_secs(5), async { while list.next().await.is_some() {} })
        .await
        .expect("the list never ended");
}

#[tokio::test]
async fn the_lists_show_what_synced() {
    let fixture = synced_account().await;
    let rooms = fixture.rooms();

    wait_for_rows(&mut rooms.spaces().unwrap(), &synced_spaces()).await;
    wait_for_rows(&mut rooms.space(&id("loaf")).unwrap(), &loaf_rows()).await;
    wait_for_rows(&mut rooms.direct_messages().unwrap(), &synced_direct_rows()).await;
    wait_for_rows(&mut rooms.home_rooms().unwrap(), &synced_home_rooms()).await;
}

#[tokio::test]
async fn the_rail_follows_the_users_space_order() {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    let synced = [
        SyncedRoom::space("!a:example.org", "A"),
        SyncedRoom::space("!b:example.org", "B").with_space_order("1"),
        SyncedRoom::space("!c:example.org", "C").with_space_order("2"),
    ];
    mount_sliding_sync(&homeserver.mock, &synced, 3).await;
    let core = launch_signed_in(&homeserver, &device).await;

    wait_for_rows(
        &mut rooms(&core).spaces().unwrap(),
        &[space("b", "B"), space("c", "C"), space("a", "A")],
    )
    .await;
}

#[tokio::test]
async fn a_room_m_direct_doesnt_name_is_a_persons_while_they_are_its_one_other_member() {
    let mut fixture = synced_account().await;
    let rooms = fixture.rooms();
    let mut direct = rooms.direct_messages().unwrap();
    wait_for_rows(&mut direct, &synced_direct_rows()).await;

    // Hana is invited and hasn't joined; Ivo has left, and still names his
    // room.
    fixture.sync(|synced| {
        synced.extend([
            SyncedRoom::room("!hana:example.org", "")
                .with_heroes(&[("@hana:example.org", "Hana")])
                .with_member_counts(1, 1)
                .active_at(9),
            SyncedRoom::room("!ivo:example.org", "")
                .with_heroes(&[("@ivo:example.org", "Ivo")])
                .with_member_counts(1, 0)
                .active_at(8),
        ]);
    });
    let mut wanted = vec![
        conversation("hana", "Hana", ConversationKind::Person { user: user("hana") }),
        conversation("ivo", "Ivo", ConversationKind::Group),
    ];
    wanted.extend(synced_direct_rows());
    wait_for_rows(&mut direct, &wanted).await;
}

#[tokio::test]
async fn a_room_joined_while_subscribed_arrives_as_an_insert() {
    let mut fixture = synced_account().await;
    let rooms = fixture.rooms();
    let mut spaces = rooms.spaces().unwrap();
    let mut loaf = rooms.space(&id("loaf")).unwrap();
    let mut direct = rooms.direct_messages().unwrap();
    let mut home = rooms.home_rooms().unwrap();
    wait_for_rows(&mut spaces, &synced_spaces()).await;
    wait_for_rows(&mut loaf, &loaf_rows()).await;
    wait_for_rows(&mut direct, &synced_direct_rows()).await;
    wait_for_rows(&mut home, &synced_home_rooms()).await;

    // Loaf lists a channel the account isn't in.
    let mut children = loaf_children();
    children.insert(2, SyncedRoom::room("!news:example.org", "news"));
    fixture.loaf.set("!loaf:example.org", &children);
    fixture.sync(|synced| {
        synced[2] = SyncedRoom::space("!loaf:example.org", "Loaf").with_children(&[
            "!welcome:example.org",
            "!general:example.org",
            "!news:example.org",
            "!projects:example.org",
        ]);
    });
    assert_eq!(
        next_batch(&mut loaf).await,
        [VectorDiff::Insert {
            index: 2,
            value: channel_row("news", false),
        }]
    );

    fixture.sync(|synced| {
        synced.extend([
            SyncedRoom::space("!newspace:example.org", "Newspace"),
            SyncedRoom::room("!cafe:example.org", "cafe"),
            SyncedRoom::room("!frank:example.org", "")
                .direct_with(&["@frank:example.org"])
                .with_heroes(&[("@frank:example.org", "Frank")])
                .active_at(9),
        ]);
    });
    assert_eq!(
        next_batch(&mut spaces).await,
        [VectorDiff::Insert {
            index: 3,
            value: space("newspace", "Newspace"),
        }]
    );
    assert_eq!(
        next_batch(&mut direct).await,
        [VectorDiff::Insert {
            index: 0,
            value: conversation("frank", "Frank", ConversationKind::Person { user: user("frank") }),
        }]
    );
    assert_eq!(
        next_batch(&mut home).await,
        [VectorDiff::Insert {
            index: 1,
            value: channel("cafe", true),
        }]
    );
}

#[tokio::test]
async fn a_room_left_while_subscribed_leaves_as_a_remove() {
    let mut fixture = synced_account().await;
    let rooms = fixture.rooms();
    let mut spaces = rooms.spaces().unwrap();
    let mut loaf = rooms.space(&id("loaf")).unwrap();
    let mut direct = rooms.direct_messages().unwrap();
    let mut home = rooms.home_rooms().unwrap();
    wait_for_rows(&mut spaces, &synced_spaces()).await;
    wait_for_rows(&mut loaf, &loaf_rows()).await;
    wait_for_rows(&mut direct, &synced_direct_rows()).await;
    wait_for_rows(&mut home, &synced_home_rooms()).await;

    fixture.sync(|synced| {
        for room in synced.iter_mut() {
            if ["!family:example.org", "!carol:example.org", "!kitchen:example.org"].contains(&room.id()) {
                *room = room.clone().left();
            }
        }
    });
    assert_eq!(next_batch(&mut spaces).await, [VectorDiff::Remove { index: 0 }]);
    assert_eq!(next_batch(&mut direct).await, [VectorDiff::Remove { index: 3 }]);
    assert_eq!(next_batch(&mut home).await, [VectorDiff::Remove { index: 1 }]);

    // Loaf stops listing general.
    let mut children = loaf_children();
    children.remove(1);
    fixture.loaf.set("!loaf:example.org", &children);
    fixture.sync(|synced| {
        synced[2] = SyncedRoom::space("!loaf:example.org", "Loaf")
            .with_children(&["!welcome:example.org", "!projects:example.org"])
            .without_children(&["!general:example.org"]);
    });
    assert_eq!(next_batch(&mut loaf).await, [VectorDiff::Remove { index: 1 }]);
}

#[tokio::test]
async fn a_change_elsewhere_sends_no_reset_or_clear() {
    let mut fixture = synced_account().await;
    let rooms = fixture.rooms();
    let mut direct = rooms.direct_messages().unwrap();
    let mut home = rooms.home_rooms().unwrap();
    wait_for_rows(&mut direct, &synced_direct_rows()).await;
    wait_for_rows(&mut home, &synced_home_rooms()).await;

    // A space joined now lists a room and a conversation that were on Home.
    mount_hierarchy(&fixture.homeserver.mock, "!club:example.org", &[]).await;
    fixture.sync(|synced| {
        synced.push(
            SyncedRoom::space("!club:example.org", "Club")
                .with_children(&["!kitchen:example.org", "!carol:example.org"]),
        );
    });
    assert_eq!(next_batch(&mut direct).await, [VectorDiff::Remove { index: 3 }]);
    assert_eq!(next_batch(&mut home).await, [VectorDiff::Remove { index: 1 }]);
}

#[tokio::test]
async fn a_room_joined_with_its_space_never_shows_on_home() {
    let mut fixture = synced_account().await;
    let rooms = fixture.rooms();
    let mut direct = rooms.direct_messages().unwrap();
    let mut home = rooms.home_rooms().unwrap();
    wait_for_rows(&mut direct, &synced_direct_rows()).await;
    wait_for_rows(&mut home, &synced_home_rooms()).await;

    // One answer joins a space and the room and conversation inside it.
    mount_hierarchy(&fixture.homeserver.mock, "!club:example.org", &[]).await;
    fixture.sync(|synced| {
        synced.extend([
            SyncedRoom::space("!club:example.org", "Club").with_children(&["!lounge:example.org", "!dana:example.org"]),
            SyncedRoom::room("!lounge:example.org", "lounge"),
            SyncedRoom::room("!dana:example.org", "")
                .direct_with(&["@dana:example.org"])
                .with_heroes(&[("@dana:example.org", "Dana")])
                .active_at(9),
        ]);
    });
    let mut spaces = rooms.spaces().unwrap();
    let mut with_club = synced_spaces();
    with_club.insert(0, space("club", "Club"));
    wait_for_rows(&mut spaces, &with_club).await;

    // A later answer brings a room on Home; every change before it has
    // reached the lists by the time it shows.
    fixture.sync(|synced| synced.push(SyncedRoom::room("!attic:example.org", "attic")));
    let mut home_diffs = Vec::new();
    timeout(Duration::from_secs(5), async {
        while !home.rows().contains(&channel("attic", true)) {
            home_diffs.extend(home.next().await.unwrap());
        }
    })
    .await
    .expect("attic never reached Home");
    let mut direct_diffs = Vec::new();
    while let Some(Some(batch)) = futures_util::FutureExt::now_or_never(direct.next()) {
        direct_diffs.extend(batch);
    }
    // Home's one insert is attic.
    assert_eq!(inserts(&home_diffs), 1, "{home_diffs:?}");
    assert_eq!(inserts(&direct_diffs), 0, "{direct_diffs:?}");
}

/// How many of `diffs` are inserts.
fn inserts<T>(diffs: &[VectorDiff<T>]) -> usize
where
    T: Clone,
{
    diffs
        .iter()
        .filter(|diff| matches!(diff, VectorDiff::Insert { index: _, value: _ }))
        .count()
}

#[tokio::test]
async fn unjoined_rooms_come_from_the_hierarchy() {
    let fixture = synced_account().await;
    let mut loaf = fixture.rooms().space(&id("loaf")).unwrap();

    wait_for_rows(&mut loaf, &loaf_rows()).await;
    assert!(!fixture.synced.iter().any(|room| room.id() == "!infra:example.org"));
    assert!(loaf.rows().contains(&channel_row("infra", false)));
}

#[tokio::test]
async fn a_nested_category_loads_its_own_children() {
    let fixture = synced_account().await;
    let mut loaf = fixture.rooms().space(&id("loaf")).unwrap();

    wait_for_rows(&mut loaf, &loaf_rows()).await;
    let archive = loaf
        .rows()
        .iter()
        .position(|row| *row == category_row("archive", &["Projects", "Archive"]))
        .unwrap();
    assert_eq!(loaf.rows()[archive + 1], channel_row("old", true));
}

#[tokio::test]
async fn a_spaces_rows_survive_a_restart_offline() {
    let fixture = synced_account().await;
    wait_for_rows(&mut fixture.rooms().space(&id("loaf")).unwrap(), &loaf_rows()).await;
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
    assert_eq!(rooms(&core).space(&id("loaf")).unwrap().rows(), loaf_rows());
}

#[tokio::test]
async fn a_failed_hierarchy_keeps_what_was_shown() {
    let mut fixture = synced_account().await;
    wait_for_rows(&mut fixture.rooms().space(&id("loaf")).unwrap(), &loaf_rows()).await;
    quit(fixture.core).await;

    fixture.loaf.refuse();
    let refused_before = fixture.loaf.answered();
    fixture.core = fixture.device.launch().await;
    let mut loaf = fixture.rooms().space(&id("loaf")).unwrap();
    assert_eq!(loaf.rows(), loaf_rows());
    wait_until(async || fixture.loaf.answered() > refused_before).await;

    // The next change the space's list handles is the only one it shows:
    // the refusal took nothing away.
    let mut children = loaf_children();
    children.insert(2, SyncedRoom::room("!news:example.org", "news"));
    fixture.loaf.set("!loaf:example.org", &children);
    fixture.sync(|synced| {
        synced[2] = SyncedRoom::space("!loaf:example.org", "Loaf").with_children(&[
            "!welcome:example.org",
            "!general:example.org",
            "!news:example.org",
            "!projects:example.org",
        ]);
    });
    assert_eq!(
        next_batch(&mut loaf).await,
        [VectorDiff::Insert {
            index: 2,
            value: channel_row("news", false),
        }]
    );
}

#[tokio::test]
async fn a_category_that_refuses_shows_with_no_channels() {
    let fixture = synced_account().await;
    fixture.projects.refuse();
    let mut loaf = fixture.rooms().space(&id("loaf")).unwrap();

    wait_for_rows(
        &mut loaf,
        &[
            channel_row("welcome", true),
            channel_row("general", true),
            category_row("projects", &["Projects"]),
        ],
    )
    .await;
}

#[tokio::test]
async fn a_space_whose_hierarchy_failed_shows_its_rows_once_it_answers() {
    let mut fixture = synced_account().await;
    wait_for_rows(&mut fixture.rooms().space(&id("loaf")).unwrap(), &loaf_rows()).await;
    quit(fixture.core).await;

    fixture.loaf.refuse();
    let refused_before = fixture.loaf.answered();
    fixture.core = fixture.device.launch().await;
    let mut loaf = fixture.rooms().space(&id("loaf")).unwrap();
    wait_until(async || fixture.loaf.answered() > refused_before).await;

    // The server answers again; nothing in sync changed, and the list is
    // the one opened while it refused.
    let mut children = loaf_children();
    children.insert(2, SyncedRoom::room("!news:example.org", "news"));
    fixture.loaf.set("!loaf:example.org", &children);
    let mut fresh = loaf_rows();
    fresh.insert(2, channel_row("news", false));
    wait_for_rows(&mut loaf, &fresh).await;
}

#[tokio::test]
async fn a_warm_up_cut_short_runs_again_on_the_next_start() {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    let synced = synced_rooms();
    mount_sliding_sync(&homeserver.mock, &synced, u32::try_from(synced.len()).unwrap()).await;
    // The warm-up walks Family, Games, then Loaf; Loaf's first answer waits.
    let held = hold_hierarchy(&homeserver, "!loaf:example.org", &loaf_children()).await;
    mount_hierarchy(&homeserver.mock, "!loaf:example.org", &loaf_children()).await;
    mount_hierarchy(&homeserver.mock, "!projects:example.org", &projects_children()).await;
    mount_hierarchy(
        &homeserver.mock,
        "!archive:example.org",
        &[SyncedRoom::room("!old:example.org", "old")],
    )
    .await;
    for space in ["!family:example.org", "!games:example.org"] {
        mount_hierarchy(&homeserver.mock, space, &[]).await;
    }
    let core = launch_signed_in(&homeserver, &device).await;
    timeout(Duration::from_secs(5), held.wait_for_request())
        .await
        .expect("the warm-up never asked for Loaf's hierarchy");
    quit(core).await;
    held.release();

    let core = device.launch().await;
    let alice = account(&core).unwrap();
    wait_until(async || kept_space_rows(&alice, &id("loaf")).await == Ok(Some(loaf_rows()))).await;
}

#[tokio::test]
async fn a_room_in_a_space_is_not_on_home() {
    let fixture = synced_account().await;
    let mut home = fixture.rooms().home_rooms().unwrap();

    wait_for_rows(&mut home, &synced_home_rooms()).await;
    for inside in ["welcome", "plans", "old"] {
        assert!(!home.rows().iter().any(|room| room.id == id(inside)), "{inside}");
    }
}

#[tokio::test]
async fn a_space_that_isnt_joined_is_an_empty_ended_list() {
    let fixture = synced_account().await;

    for not_a_joined_space in ["infra", "kitchen", "nowhere"] {
        let mut list = fixture.rooms().space(&id(not_a_joined_space)).unwrap();
        assert_eq!(list.rows(), [], "{not_a_joined_space}");
        assert!(list.next().await.is_none(), "{not_a_joined_space}");
    }
}

#[tokio::test]
async fn signing_out_ends_every_list() {
    let fixture = synced_account().await;
    fixture.homeserver.mount_logout(empty_ok(), 1).await;
    let alice = account(&fixture.core).unwrap();
    let rooms = alice.rooms();
    let mut spaces = rooms.spaces().unwrap();
    let mut loaf = rooms.space(&id("loaf")).unwrap();
    let mut direct = rooms.direct_messages().unwrap();
    let mut home = rooms.home_rooms().unwrap();
    wait_for_rows(&mut loaf, &loaf_rows()).await;

    alice.sign_out().await;
    wait_for_end(&mut spaces).await;
    wait_for_end(&mut loaf).await;
    wait_for_end(&mut direct).await;
    wait_for_end(&mut home).await;
    wait_until(async || fixture.device.is_wiped().await).await;
}

#[tokio::test]
async fn a_space_or_channel_with_no_name_that_shows_is_its_id() {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    let synced = [
        SyncedRoom::space("!blank:example.org", " \u{200B} ").with_children(&["!quiet:example.org"]),
        SyncedRoom::room("!quiet:example.org", ""),
    ];
    mount_sliding_sync(&homeserver.mock, &synced, 2).await;
    mount_hierarchy(
        &homeserver.mock,
        "!blank:example.org",
        &[
            SyncedRoom::room("!quiet:example.org", ""),
            SyncedRoom::room("!unnamed:example.org", ""),
        ],
    )
    .await;
    let core = launch_signed_in(&homeserver, &device).await;
    let rooms = rooms(&core);

    wait_for_rows(&mut rooms.spaces().unwrap(), &[space("blank", "!blank:example.org")]).await;
    let named_by_id = |name: &str, joined| {
        SpaceRow::Channel(Channel {
            id: id(name),
            name: id(name).as_str().to_owned(),
            kind: ChannelKind::Text { joined },
        })
    };
    wait_for_rows(
        &mut rooms.space(&id("blank")).unwrap(),
        &[named_by_id("quiet", true), named_by_id("unnamed", false)],
    )
    .await;
}

#[tokio::test]
async fn a_group_chat_is_named_without_the_account_itself() {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    // A server that lists the account among the room's heroes, which
    // Matrix tells it to leave out.
    let synced = [SyncedRoom::room("!group:example.org", "").with_heroes(&[
        ("@alice:example.org", "Alice"),
        ("@dave:example.org", "Dave"),
        ("@erin:example.org", "Erin"),
    ])];
    mount_sliding_sync(&homeserver.mock, &synced, 1).await;
    let core = launch_signed_in(&homeserver, &device).await;

    wait_for_rows(
        &mut rooms(&core).direct_messages().unwrap(),
        &[conversation("group", "Dave, Erin", ConversationKind::Group)],
    )
    .await;
}

#[tokio::test]
async fn rows_the_store_refuses_still_show_and_are_kept_on_the_next_change() {
    let mut fixture = synced_account().await;
    let alice = account(&fixture.core).unwrap();
    let mut loaf = fixture.rooms().space(&id("loaf")).unwrap();
    wait_for_rows(&mut loaf, &loaf_rows()).await;
    wait_until(async || kept_space_rows(&alice, &id("loaf")).await == Ok(Some(loaf_rows()))).await;

    // Loaf lists a channel the account isn't in while the store refuses.
    refuse_kept_values(&alice, true).await.unwrap();
    let mut children = loaf_children();
    children.insert(2, SyncedRoom::room("!news:example.org", "news"));
    fixture.loaf.set("!loaf:example.org", &children);
    fixture.sync(|synced| {
        synced[2] = SyncedRoom::space("!loaf:example.org", "Loaf").with_children(&[
            "!welcome:example.org",
            "!general:example.org",
            "!news:example.org",
            "!projects:example.org",
        ]);
    });
    let mut with_news = loaf_rows();
    with_news.insert(2, channel_row("news", false));
    wait_for_rows(&mut loaf, &with_news).await;
    assert_eq!(kept_space_rows(&alice, &id("loaf")).await, Ok(Some(loaf_rows())));

    // The store takes values again; the next rows the space shows are kept.
    refuse_kept_values(&alice, false).await.unwrap();
    children.insert(3, SyncedRoom::room("!press:example.org", "press"));
    fixture.loaf.set("!loaf:example.org", &children);
    fixture.sync(|synced| {
        synced[2] = SyncedRoom::space("!loaf:example.org", "Loaf").with_children(&[
            "!welcome:example.org",
            "!general:example.org",
            "!news:example.org",
            "!press:example.org",
            "!projects:example.org",
        ]);
    });
    let mut with_press = with_news;
    with_press.insert(3, channel_row("press", false));
    wait_for_rows(&mut loaf, &with_press).await;
    assert_eq!(kept_space_rows(&alice, &id("loaf")).await, Ok(Some(with_press)));
}
