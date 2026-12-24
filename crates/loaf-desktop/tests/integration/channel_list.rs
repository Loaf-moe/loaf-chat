//! After sign-in: the first sync, then the rail, the channel column and the
//! profile card, following what the account's sync brings in.

use gpui::{
    Modifiers, MouseButton, MouseDownEvent, MouseUpEvent, Pixels, PlatformInput, Point, ScrollDelta, ScrollEvent,
    TestAppContext, VisualTestContext, point, px,
};
use loaf_core::rooms::{RequiredFeature, SyncState};
use loaf_core::session::Ended;
use loaf_core::test_support::{RoomListAnswer, SyncedRoom, mount_hierarchy};
use loaf_desktop::Bridge;
use loaf_desktop::messages;

use crate::support::{
    DisplayNameAnswer, Homeserver, Ports, banner, bounds, button, click, error_banner, heading, icon_button, is_shown,
    list_row, list_section, open_app, pane_header, sign_in, text, wait_for, wait_until, wait_until_gone,
};

/// A room outside every space, named `name`.
fn room(name: &str) -> SyncedRoom {
    SyncedRoom::room(&format!("!{name}:example.org"), name)
}

#[gpui::test]
fn observed_rows_follow_their_list(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let two = [room("kitchen"), room("books")];
    let (server, answer) = ports.block_on(async {
        let server = Homeserver::new().await;
        let answer = server.mount_synced_account(&two, 2).await;
        (server, answer)
    });
    let cx = open_app(cx, &ports, server.address());
    let account = sign_in(cx, &ports, &server);

    let rows = cx.update(|_, cx| Bridge::observe_rows(account.rooms().home_rooms().unwrap(), cx));
    wait_until(cx, |cx| rows.read_with(cx, |rows, _| rows.rows().len()) == 2);
    answer.set(&[room("kitchen"), room("books"), room("garden")], 3);
    wait_until(cx, |cx| rows.read_with(cx, |rows, _| rows.rows().len()) == 3);
}

#[gpui::test]
fn an_account_that_signed_out_has_no_models(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let server = ports.block_on(async {
        let server = Homeserver::new().await;
        server.mount_synced_account(&[room("kitchen")], 1).await;
        server
    });
    let cx = open_app(cx, &ports, server.address());
    let account = sign_in(cx, &ports, &server);

    ports.block_on(account.sign_out());
    cx.update(|_, cx| {
        assert_eq!(Bridge::observe_sync(&account.rooms(), cx).err(), Some(Ended));
        assert_eq!(Bridge::observe_profile(&account, cx).err(), Some(Ended));
    });
}

/// The server name of the account the mock homeserver signs in.
const SERVER: &str = "example.org";

/// The label of the first sync's heading.
fn rising() -> String {
    heading(&format!("{} {}", messages::YOUR_LOAF_IS, messages::RISING))
}

/// The label of the banner for a server that stopped answering.
fn cant_reach_banner() -> String {
    banner(&messages::cant_reach(SERVER), messages::TRYING_AGAIN)
}

/// Three rooms outside every space.
fn three_rooms() -> [SyncedRoom; 3] {
    [room("kitchen"), room("books"), room("garden")]
}

/// A server that syncs `rooms` of `total`, with the app open on it.
fn open_on_synced_server<'app>(
    cx: &'app mut TestAppContext,
    ports: &Ports,
    rooms: &[SyncedRoom],
    total: u32,
) -> (&'app mut VisualTestContext, Homeserver, RoomListAnswer) {
    let (server, answer) = ports.block_on(async {
        let server = Homeserver::new().await;
        let answer = server.mount_synced_account(rooms, total).await;
        (server, answer)
    });
    let cx = open_app(cx, ports, server.address());
    (cx, server, answer)
}

#[gpui::test]
fn signing_in_shows_the_first_sync_page(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let rooms = three_rooms();
    let (cx, server, _answer) = open_on_synced_server(cx, &ports, &rooms, 3);
    let held = ports.block_on(server.hold_room_list(&rooms, 3));
    sign_in(cx, &ports, &server);

    wait_for(cx, &rising());
    assert!(is_shown(cx, &text(&messages::connecting_to(SERVER))));
    assert!(is_shown(cx, "progress 0"));
    assert!(is_shown(cx, &button(messages::SIGN_OUT)));
    assert!(is_shown(cx, "title-bar-row"));
    held.release();
}

#[gpui::test]
fn the_count_follows_the_rooms(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let rooms = three_rooms();
    let (cx, server, answer) = open_on_synced_server(cx, &ports, &rooms[..1], 3);
    sign_in(cx, &ports, &server);

    wait_for(cx, &text(&messages::rooms_arrived(1, 3)));
    assert!(is_shown(cx, "progress 33"));
    answer.set(&rooms, 3);
    wait_for(cx, "space-rail");
    assert!(!is_shown(cx, &rising()));
}

#[gpui::test]
fn a_server_that_drops_shows_the_warning_banner(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let rooms = three_rooms();
    let (cx, server, _answer) = open_on_synced_server(cx, &ports, &rooms[..1], 3);
    sign_in(cx, &ports, &server);
    wait_for(cx, &text(&messages::rooms_arrived(1, 3)));

    let banner = cant_reach_banner();
    let outage = ports.block_on(server.take_down());
    wait_for(cx, &banner);
    assert!(is_shown(cx, "progress 33"));
    assert!(is_shown(cx, &text(&messages::rooms_arrived(1, 3))));
    drop(outage);
    wait_until(cx, |cx| !is_shown(cx, &banner));
    assert!(is_shown(cx, "progress 33"));
}

#[gpui::test]
fn an_unsupported_server_says_which_feature(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let server = ports.block_on(async {
        let server = Homeserver::new().await;
        server.mount_password_flow().await;
        server.mount_password_login("alice", "pw").await;
        server.mount_logout().await;
        server
    });
    let cx = open_app(cx, &ports, server.address());
    sign_in(cx, &ports, &server);

    wait_for(
        cx,
        &error_banner(
            &messages::cant_sync_with(SERVER),
            &messages::lacks_feature(SERVER, RequiredFeature::SimplifiedSlidingSync),
        ),
    );
    assert!(is_shown(cx, &button(messages::SIGN_OUT)));
    assert!(!is_shown(cx, &rising()));
    assert!(!is_shown(cx, "progress 0"));
}

#[gpui::test]
fn sign_out_on_the_first_sync_page_returns_to_sign_in(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let rooms = three_rooms();
    let (cx, server, _answer) = open_on_synced_server(cx, &ports, &rooms[..1], 3);
    sign_in(cx, &ports, &server);
    wait_for(cx, &text(&messages::rooms_arrived(1, 3)));

    click(cx, &button(messages::SIGN_OUT));
    wait_for(cx, &button(messages::USE_A_PASSWORD));
    assert!(!is_shown(cx, &rising()));
}

#[gpui::test]
fn signing_in_again_after_signing_out_on_the_first_sync_page_starts_afresh(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let rooms = three_rooms();
    let (cx, server, answer) = open_on_synced_server(cx, &ports, &rooms[..1], 3);
    sign_in(cx, &ports, &server);
    wait_for(cx, &text(&messages::rooms_arrived(1, 3)));
    click(cx, &button(messages::SIGN_OUT));
    wait_for(cx, &button(messages::USE_A_PASSWORD));

    answer.set(&rooms[..2], 3);
    sign_in(cx, &ports, &server);
    wait_for(cx, &text(&messages::rooms_arrived(2, 3)));
    assert!(is_shown(cx, &rising()));
    assert!(is_shown(cx, &button(messages::SIGN_OUT)));
    assert!(!is_shown(cx, &text(&messages::rooms_arrived(1, 3))));
    // The new page's sign-out works: it isn't the old page's, already spent.
    click(cx, &button(messages::SIGN_OUT));
    wait_for(cx, &button(messages::USE_A_PASSWORD));
}

#[gpui::test]
fn a_stored_session_that_synced_opens_the_shell_at_once(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let server = ports.block_on(async {
        let server = Homeserver::new().await;
        server.mount_synced_account(&three_rooms(), 3).await;
        server
    });
    ports.store_synced_session(&server);

    let cx = open_app(cx, &ports, server.address());
    assert!(is_shown(cx, "space-rail"));
    assert!(!is_shown(cx, &rising()));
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

/// Everything sliding sync sends for the account: the spaces Family, Games
/// and Loaf, Loaf's categories and channels, two direct rooms with Bob, one
/// with Carol, a group chat, and two rooms outside every space. `infra`
/// isn't joined, so it isn't synced.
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
        room("kitchen"),
        room("books"),
    ]
}

/// The app open on the shell, signed in to an account holding
/// [`synced_rooms`], whose display name is "Alice".
struct Shell {
    /// The mock homeserver.
    server: Homeserver,
    /// What sliding sync answers.
    answer: RoomListAnswer,
    /// What the server answers alice's display name with.
    name: DisplayNameAnswer,
}

impl Shell {
    /// Signs in and waits for the shell with its spaces on the rail.
    fn open<'app>(cx: &'app mut TestAppContext, ports: &Ports) -> (&'app mut VisualTestContext, Self) {
        Self::open_with(cx, ports, &[])
    }

    /// Signs in to an account that also holds `more`, and waits for the
    /// shell with its spaces on the rail.
    fn open_with<'app>(
        cx: &'app mut TestAppContext,
        ports: &Ports,
        more: &[SyncedRoom],
    ) -> (&'app mut VisualTestContext, Self) {
        let mut synced = synced_rooms();
        synced.extend_from_slice(more);
        let (server, answer, name) = ports.block_on(async {
            let server = Homeserver::new().await;
            let total = u32::try_from(synced.len()).unwrap();
            let answer = server.mount_synced_account(&synced, total).await;
            mount_hierarchy(&server.mock, "!loaf:example.org", &loaf_children()).await;
            mount_hierarchy(&server.mock, "!projects:example.org", &projects_children()).await;
            mount_hierarchy(
                &server.mock,
                "!archive:example.org",
                &[SyncedRoom::room("!old:example.org", "old")],
            )
            .await;
            for space in ["!family:example.org", "!games:example.org"] {
                mount_hierarchy(&server.mock, space, &[]).await;
            }
            let name = server.mount_display_name("Alice").await;
            (server, answer, name)
        });
        let cx = open_app(cx, ports, server.address());
        sign_in(cx, ports, &server);
        // The rail's spaces come in after the shell shows.
        for space in ["Family", "Games", "Loaf"] {
            wait_for(cx, &format!("rail-item {space}"));
        }
        (cx, Self { server, answer, name })
    }

    /// Sliding sync answers with [`synced_rooms`] and `more`.
    fn sync_with(&self, more: &[SyncedRoom]) {
        let mut synced = synced_rooms();
        synced.extend_from_slice(more);
        self.answer.set(&synced, u32::try_from(synced.len()).unwrap());
    }
}

/// Asserts the elements labelled `labels` are drawn top to bottom.
fn assert_in_order(cx: &mut VisualTestContext, labels: &[&str]) {
    let tops: Vec<Pixels> = labels.iter().map(|label| bounds(cx, label).top()).collect();
    assert!(
        tops.windows(2).all(|pair| pair.first() < pair.get(1)),
        "{labels:?} at {tops:?}"
    );
}

/// Scrolls the list whose first row is labelled `first` to its end, where
/// the one labelled `last` is drawn and scrolling further doesn't move it.
/// The rows come in batches, and each one moves the end down.
#[track_caller]
fn scroll_to_end(cx: &mut VisualTestContext, first: &str, last: &str) {
    let position = bounds(cx, first).center();
    wait_until(cx, |cx| {
        scroll_down(cx, position);
        if !is_shown(cx, last) {
            return false;
        }
        let before = bounds(cx, last);
        scroll_down(cx, position);
        is_shown(cx, last) && bounds(cx, last) == before
    });
}

/// Scrolls what is under `position` down, further than any list here is
/// long.
fn scroll_down(cx: &mut VisualTestContext, position: Point<Pixels>) {
    cx.simulate_event(ScrollEvent {
        position,
        delta: ScrollDelta::Pixels(point(px(0.0), px(-100_000.0))),
        ..ScrollEvent::default()
    });
    cx.run_until_parked();
}

/// Forty rooms outside every space, `room00` to `room39`.
fn forty_rooms() -> Vec<SyncedRoom> {
    (0_u32..40).map(|number| room(&format!("room{number:02}"))).collect()
}

/// Picks Loaf on the rail and waits for its last channel.
fn open_loaf(cx: &mut VisualTestContext) {
    click(cx, "rail-item Loaf");
    wait_for(cx, "list-row old");
}

#[gpui::test]
fn the_app_opens_on_home(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, _shell) = Shell::open(cx, &ports);

    wait_for(cx, &list_section(messages::ROOMS));
    assert!(is_shown(cx, "rail-item Home current"));
    assert!(is_shown(cx, &heading(messages::HOME)));
    assert!(is_shown(cx, &list_section(messages::DIRECT_MESSAGES)));
    assert!(is_shown(cx, &text(messages::PICK_A_CONVERSATION)));
    for space in ["Family", "Games", "Loaf"] {
        assert!(is_shown(cx, &format!("rail-item {space}")));
        assert!(!is_shown(cx, &format!("rail-item {space} current")));
    }
    assert!(is_shown(cx, "title-bar-row"));
    assert!(is_shown(cx, "inset-panel"));
}

#[gpui::test]
fn home_lists_people_and_rooms(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, _shell) = Shell::open(cx, &ports);

    wait_for(cx, "list-row kitchen");
    let unnamed = list_row(messages::DIRECT_MESSAGE);
    assert_in_order(
        cx,
        &[
            &list_section(messages::DIRECT_MESSAGES),
            "list-row Bob",
            "list-row Bob work",
            &unnamed,
            "list-row Carol",
            "list-row Dave, Erin",
            &list_section(messages::ROOMS),
            "list-row books",
            "list-row kitchen",
        ],
    );
    // Bob's rooms are nested: their names line up under his, past his avatar.
    let bob = bounds(cx, "list-row Bob text").left();
    assert_eq!(bounds(cx, &format!("{unnamed} text")).left(), bob);
    assert_eq!(bounds(cx, "list-row Bob work text").left(), bob);
    assert!(bob > bounds(cx, "list-row Bob").left());
    // His name is a label, not something to pick.
    click(cx, "list-row Bob");
    cx.run_until_parked();
    assert!(!is_shown(cx, "list-row Bob selected"));
}

#[gpui::test]
fn picking_a_space_shows_its_channels(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, _shell) = Shell::open(cx, &ports);

    open_loaf(cx);
    assert!(is_shown(cx, "rail-item Loaf current"));
    assert!(!is_shown(cx, "rail-item Home current"));
    assert!(is_shown(cx, "heading Loaf"));
    assert!(is_shown(cx, &text(messages::PICK_A_CHANNEL)));
    assert!(!is_shown(cx, &list_section(messages::DIRECT_MESSAGES)));
    assert_in_order(
        cx,
        &[
            "list-row welcome",
            "list-row general",
            "list-section Projects",
            "list-row plans",
            "list-row infra",
            "list-section Projects / Archive",
            "list-row old",
        ],
    );
}

#[gpui::test]
fn an_unjoined_channel_is_muted_with_a_disabled_join(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, _shell) = Shell::open(cx, &ports);
    open_loaf(cx);

    assert!(is_shown(cx, "list-row infra muted"));
    assert!(!is_shown(cx, "list-row plans muted"));
    click(cx, &icon_button(&messages::join_unavailable("infra")));
    click(cx, "list-row infra");
    cx.run_until_parked();
    assert!(!is_shown(cx, "list-row infra selected"));
    assert!(is_shown(cx, "list-row infra muted"));
    assert!(is_shown(cx, &text(messages::PICK_A_CHANNEL)));
}

#[gpui::test]
fn selecting_a_row_marks_it_and_opens_its_room(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, _shell) = Shell::open(cx, &ports);
    open_loaf(cx);

    click(cx, "list-row general");
    wait_for(cx, "list-row general selected");
    assert!(!is_shown(cx, "list-row welcome selected"));
    wait_for(cx, "pane-header general");
    assert!(!is_shown(cx, &text(messages::PICK_A_CHANNEL)));
    assert!(is_shown(cx, "heading Loaf"));
}

#[gpui::test]
fn the_arrow_keys_open_nothing_until_enter(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, _shell) = Shell::open(cx, &ports);
    open_loaf(cx);

    // A section opens nothing; clicking it puts the keys in the list.
    click(cx, &list_section("Projects"));
    cx.simulate_keystrokes("down");
    wait_for(cx, "list-row welcome highlighted");
    assert!(is_shown(cx, &text(messages::PICK_A_CHANNEL)));

    cx.simulate_keystrokes("enter");
    wait_for(cx, &pane_header("welcome"));
    assert!(is_shown(cx, "list-row welcome selected"));
}

#[gpui::test]
fn switching_space_clears_the_selection(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, _shell) = Shell::open(cx, &ports);
    open_loaf(cx);
    click(cx, "list-row general");
    wait_for(cx, "list-row general selected");

    click(cx, "rail-item Home");
    wait_for(cx, &heading(messages::HOME));
    wait_for(cx, "list-row kitchen");
    open_loaf(cx);
    assert!(is_shown(cx, "list-row general"));
    assert!(!is_shown(cx, "list-row general selected"));
}

#[gpui::test]
fn the_profile_card_shows_the_name_and_id(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, _shell) = Shell::open(cx, &ports);

    wait_for(cx, "text Alice");
    assert!(is_shown(cx, "text @alice:example.org"));
    assert!(is_shown(cx, "card profile"));
    // It floats over the rail and the column, at the bottom left.
    let card = bounds(cx, "card profile");
    let rail = bounds(cx, "space-rail");
    assert!(card.left() > rail.left() && card.left() < rail.right());
    assert!(card.right() > rail.right());
    assert!(card.bottom() < rail.bottom());
}

#[gpui::test]
fn a_name_changed_elsewhere_updates_the_card(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, shell) = Shell::open(cx, &ports);
    wait_for(cx, "text Alice");

    shell.name.set("Alicia");
    shell.sync_with(&[room("garden").with_own_name("Alicia")]);
    wait_for(cx, "text Alicia");
    assert!(!is_shown(cx, "text Alice"));
}

#[gpui::test]
fn losing_the_server_shows_the_problem_banner_and_back(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, shell) = Shell::open(cx, &ports);
    let banner = cant_reach_banner();
    assert!(!is_shown(cx, &banner));

    let outage = ports.block_on(shell.server.take_down());
    wait_for(cx, &banner);
    // It sits above the profile card.
    assert!(bounds(cx, &banner).bottom() < bounds(cx, "card profile").top());
    drop(outage);
    wait_until_gone(cx, &banner);
    assert!(is_shown(cx, "card profile"));
}

#[gpui::test]
fn a_room_joined_while_open_appears(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, shell) = Shell::open(cx, &ports);
    wait_for(cx, "list-row kitchen");

    shell.sync_with(&[room("garden")]);
    wait_for(cx, "list-row garden");
    assert_in_order(cx, &["list-row books", "list-row garden", "list-row kitchen"]);
}

#[gpui::test]
fn the_columns_last_row_scrolls_clear_of_the_profile_card(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, _shell) = Shell::open_with(cx, &ports, &forty_rooms());
    wait_for(cx, "list-row room00");

    scroll_to_end(cx, "list-row room00", "list-row room39");
    let last = bounds(cx, "list-row room39");
    let foot = bounds(cx, "shell foot");
    assert!(last.bottom() <= foot.top(), "{last:?} under {foot:?}");
    assert!(foot.top() <= bounds(cx, "card profile").top());
}

#[gpui::test]
fn the_columns_last_row_scrolls_clear_of_the_problem_banner(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, shell) = Shell::open_with(cx, &ports, &forty_rooms());
    wait_for(cx, "list-row room00");
    let banner = cant_reach_banner();
    let _outage = ports.block_on(shell.server.take_down());
    wait_for(cx, &banner);

    scroll_to_end(cx, "list-row room00", "list-row room39");
    let last = bounds(cx, "list-row room39");
    let foot = bounds(cx, "shell foot");
    assert!(last.bottom() <= foot.top(), "{last:?} under {foot:?}");
    assert!(foot.top() <= bounds(cx, &banner).top());
}

#[gpui::test]
fn the_problem_banner_lifts_the_columns_last_row_clear(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, shell) = Shell::open_with(cx, &ports, &forty_rooms());
    wait_for(cx, "list-row room00");
    scroll_to_end(cx, "list-row room00", "list-row room39");

    // Nothing scrolls or moves the mouse once the banner shows.
    let banner = cant_reach_banner();
    let _outage = ports.block_on(shell.server.take_down());
    wait_for(cx, &banner);
    let last = bounds(cx, "list-row room39");
    let foot = bounds(cx, "shell foot");
    assert!(last.bottom() <= foot.top(), "{last:?} under {foot:?}");
}

#[gpui::test]
fn the_rails_last_space_scrolls_clear_of_the_profile_card(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let spaces: Vec<SyncedRoom> = (0_u32..30)
        .map(|number| SyncedRoom::space(&format!("!space{number:02}:example.org"), &format!("space{number:02}")))
        .collect();
    let (cx, _shell) = Shell::open_with(cx, &ports, &spaces);
    wait_for(cx, "rail-item space29");
    let home = bounds(cx, "rail-item Home");

    scroll_to_end(cx, "rail-item space00", "rail-item space29");
    let last = bounds(cx, "rail-item space29");
    let foot = bounds(cx, "shell foot");
    assert!(last.bottom() <= foot.top(), "{last:?} under {foot:?}");
    assert_eq!(bounds(cx, "rail-item Home"), home);
}

#[gpui::test]
fn leaving_the_open_space_elsewhere_goes_home(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, shell) = Shell::open(cx, &ports);
    open_loaf(cx);

    let synced: Vec<SyncedRoom> = synced_rooms()
        .into_iter()
        .map(|room| {
            if room.id() == "!loaf:example.org" {
                room.left()
            } else {
                room
            }
        })
        .collect();
    shell.answer.set(&synced, u32::try_from(synced.len()).unwrap());
    wait_until(cx, |cx| !is_shown(cx, "rail-item Loaf"));
    wait_for(cx, "rail-item Home current");
    assert!(is_shown(cx, &heading(messages::HOME)));
    assert!(is_shown(cx, &text(messages::PICK_A_CONVERSATION)));
    // The column lists Home's rows, which now hold Loaf's channels too.
    wait_for(cx, &list_section(messages::ROOMS));
    assert!(!is_shown(cx, "list-section Projects"));
}

/// Clicks the middle of what is labelled `label` without running the app
/// between the press and the release or after them, so work already waiting
/// (an update the core has published) runs only after the click.
fn click_before_pending_work(cx: &mut VisualTestContext, label: &str) {
    let position = bounds(cx, label).center();
    cx.update(|window, cx| {
        window.dispatch_event(
            PlatformInput::MouseDown(MouseDownEvent {
                button: MouseButton::Left,
                position,
                modifiers: Modifiers::none(),
                click_count: 1,
                first_mouse: false,
            }),
            cx,
        );
        window.dispatch_event(
            PlatformInput::MouseUp(MouseUpEvent {
                button: MouseButton::Left,
                position,
                modifiers: Modifiers::none(),
                click_count: 1,
            }),
            cx,
        );
    });
}

#[gpui::test]
fn a_sync_that_finishes_while_signing_out_doesnt_open_the_shell(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let rooms = three_rooms();
    let (cx, server, answer) = open_on_synced_server(cx, &ports, &rooms[..1], 3);
    let account = sign_in(cx, &ports, &server);
    wait_for(cx, &text(&messages::rooms_arrived(1, 3)));

    // The core finishes the first sync; the window hasn't run since, so the
    // page learns of it only after "sign out" is pressed.
    answer.set(&rooms, 3);
    let mut states = account.rooms().sync().unwrap();
    ports.block_on(async { while !matches!(states.next().await.unwrap(), SyncState::Ready { reachable: _ }) {} });
    click_before_pending_work(cx, &button(messages::SIGN_OUT));
    cx.run_until_parked();
    assert!(!is_shown(cx, "space-rail"));

    wait_for(cx, &button(messages::USE_A_PASSWORD));
    assert!(!is_shown(cx, "space-rail"));
}

#[gpui::test]
fn a_sync_that_finishes_while_signing_out_keeps_the_count(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let rooms = three_rooms();
    let (cx, server, answer) = open_on_synced_server(cx, &ports, &rooms[..1], 3);
    let account = sign_in(cx, &ports, &server);
    wait_for(cx, &text(&messages::rooms_arrived(1, 3)));
    let logout = ports.block_on(server.hold_logout());

    // The page learns the sync finished only after "sign out" is pressed.
    answer.set(&rooms, 3);
    let mut states = account.rooms().sync().unwrap();
    ports.block_on(async { while !matches!(states.next().await.unwrap(), SyncState::Ready { reachable: _ }) {} });
    click_before_pending_work(cx, &button(messages::SIGN_OUT));
    cx.run_until_parked();
    ports.block_on(logout.wait_for_request());
    cx.run_until_parked();
    assert!(is_shown(cx, &rising()));
    assert!(is_shown(cx, &text(&messages::rooms_arrived(1, 3))));
    assert!(is_shown(cx, "progress 33"));
    assert!(!is_shown(cx, &text(&messages::connecting_to(SERVER))));

    logout.release();
    wait_for(cx, &button(messages::USE_A_PASSWORD));
}

#[gpui::test]
fn renaming_a_category_elsewhere_keeps_the_selection(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, shell) = Shell::open(cx, &ports);
    open_loaf(cx);
    click(cx, "list-row plans");
    wait_for(cx, "list-row plans selected");

    let synced: Vec<SyncedRoom> = synced_rooms()
        .into_iter()
        .map(|room| {
            if room.id() == "!projects:example.org" {
                SyncedRoom::space("!projects:example.org", "Plans").with_children(&[
                    "!plans:example.org",
                    "!infra:example.org",
                    "!archive:example.org",
                ])
            } else {
                room
            }
        })
        .collect();
    shell.answer.set(&synced, u32::try_from(synced.len()).unwrap());
    wait_for(cx, "list-section Plans");
    assert!(is_shown(cx, "list-row plans selected"));
}
