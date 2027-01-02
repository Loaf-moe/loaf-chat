//! Voice channels: a call room is listed with the speaker and the people
//! in its call under it; opening it shows those people in the pane and
//! joins the call, which the call section by the profile card shows;
//! quitting leaves it.

use alloc::rc::Rc;
use core::cell::RefCell;
use core::time::Duration;

use gpui::{TestAppContext, VisualTestContext, px, size};
use loaf_core::calls::CallError;
use loaf_core::fakes::FakeConnection;
use loaf_core::ports::media_engine::{MediaEnd, MediaEvent};
use loaf_core::test_support::{
    CallDevice, CallHomeserver, RoomListAnswer, SyncedEvent, SyncedRoom, TokenService, mount_call_backend,
    mount_hierarchy, mount_messages, start_token_service,
};
use loaf_desktop::{QUIT_KEYSTROKE, install_quit, messages};
use serde_json::{Value, json};

use crate::support::{
    Homeserver, Ports, banner, bounds, click, error_banner, icon_button, is_shown, list_row, open_app, pane_header,
    person, scroll_to_end, sign_in, text, wait_for, wait_until, wait_until_gone,
};

/// The space the voice channels are in.
const LOAF: &str = "!loaf:example.org";
/// The joined voice channel in Loaf.
const HANGOUT: &str = "!hangout:example.org";
/// The voice room on Home.
const LOUNGE: &str = "!lounge:example.org";

/// The account's homeserver.
const SERVER: &str = "example.org";
/// How long a call's error shows.
const ERROR_SHOWS: Duration = Duration::from_secs(5);

/// The people the tests put in calls: user id and display name.
const PEOPLE: [(&str, &str); 3] = [
    ("@adalind:example.org", "Adalind"),
    ("@myra:example.org", "Myra"),
    ("@juniper:example.org", "Juniper"),
];

/// `user`'s device, which joined a call `ago_ms` milliseconds ago on a
/// membership that lasts an hour.
fn device(user: &str, ago_ms: u64) -> CallDevice<'_> {
    CallDevice::joined_ago(user, "DEVICE", ago_ms)
}

/// The hangout with Adalind and then Myra in its call.
fn hangout() -> SyncedRoom {
    SyncedRoom::voice(HANGOUT, "hangout").with_members(&PEOPLE).in_call(&[
        device("@adalind:example.org", 2_000),
        device("@myra:example.org", 1_000),
    ])
}

/// The hangout with `devices` in its call, on the call backend whose token
/// service is `tokens`.
fn hangout_on(tokens: &TokenService, devices: &[CallDevice<'_>]) -> SyncedRoom {
    SyncedRoom::voice(HANGOUT, "hangout")
        .with_members(&PEOPLE)
        .in_call_on(&tokens.url(), devices)
}

/// What the account holds: Loaf with the hangout, the text channel
/// general holding one message, and a stage it isn't in; and the lounge,
/// a voice room on Home with nobody in its call.
fn synced_rooms(hangout: SyncedRoom) -> Vec<SyncedRoom> {
    vec![
        SyncedRoom::space(LOAF, "Loaf").with_children(&[HANGOUT, "!general:example.org", "!stage:example.org"]),
        hangout,
        SyncedRoom::room("!general:example.org", "general").with_events(&[SyncedEvent::message(
            "$1",
            "@adalind:example.org",
            1_797_000_000_000,
            "m.text",
            "morning",
        )]),
        SyncedRoom::voice(LOUNGE, "lounge"),
    ]
}

/// What Loaf's hierarchy lists; the account isn't in the stage, which
/// sync doesn't bring.
fn loaf_children() -> Vec<SyncedRoom> {
    vec![
        SyncedRoom::voice(HANGOUT, "hangout"),
        SyncedRoom::room("!general:example.org", "general"),
        SyncedRoom::voice("!stage:example.org", "stage"),
    ]
}

/// The app signed in to the account of [`synced_rooms`].
struct Voice {
    /// What sync answers.
    synced: RoomListAnswer,
    /// What the homeserver was asked about calls.
    calls: CallHomeserver,
    /// The token service of the homeserver's call backend.
    tokens: TokenService,
    /// The homeserver, which answers for as long as this is held.
    server: Homeserver,
}

impl Voice {
    /// Signs in to an account whose hangout is `hangout` and waits for the
    /// rail.
    fn open<'app>(
        cx: &'app mut TestAppContext,
        ports: &Ports,
        hangout: SyncedRoom,
    ) -> (&'app mut VisualTestContext, Self) {
        let tokens = ports.block_on(start_token_service());
        Self::open_with(cx, ports, hangout, tokens)
    }

    /// Signs in to an account whose hangout has Adalind and Myra in its
    /// call, on the homeserver's own call backend, and waits for the rail.
    fn open_joinable<'app>(cx: &'app mut TestAppContext, ports: &Ports) -> (&'app mut VisualTestContext, Self) {
        let tokens = ports.block_on(start_token_service());
        let people = [
            device("@adalind:example.org", 2_000),
            device("@myra:example.org", 1_000),
        ];
        let hangout = hangout_on(&tokens, &people);
        Self::open_with(cx, ports, hangout, tokens)
    }

    /// Signs in to an account whose hangout is `hangout`, on a homeserver
    /// whose call backend's token service is `tokens`, and waits for the
    /// rail.
    fn open_with<'app>(
        cx: &'app mut TestAppContext,
        ports: &Ports,
        hangout: SyncedRoom,
        tokens: TokenService,
    ) -> (&'app mut VisualTestContext, Self) {
        let rooms = synced_rooms(hangout);
        let (server, synced, calls) = ports.block_on(async {
            let server = Homeserver::new().await;
            let total = u32::try_from(rooms.len()).unwrap();
            let synced = server.mount_synced_account(&rooms, total).await;
            mount_hierarchy(&server.mock, LOAF, &loaf_children()).await;
            server.mount_display_name("Alice").await;
            mount_messages(&server.mock, "!general:example.org", &[], None).await;
            let calls = mount_call_backend(&server.mock, &tokens.url()).await;
            (server, synced, calls)
        });
        let cx = open_app(cx, ports, server.address());
        sign_in(cx, ports, &server);
        wait_for(cx, "rail-item Loaf");
        let voice = Self {
            synced,
            calls,
            tokens,
            server,
        };
        (cx, voice)
    }

    /// Sync answers with the hangout as `hangout`.
    fn sync_hangout(&self, hangout: SyncedRoom) {
        let rooms = synced_rooms(hangout);
        self.synced.set(&rooms, u32::try_from(rooms.len()).unwrap());
    }
}

/// Opens Loaf and waits for the hangout's row.
fn open_loaf(cx: &mut VisualTestContext) {
    click(cx, "rail-item Loaf");
    wait_for(cx, &list_row("hangout"));
}

/// Picks the row named `name` in the column.
fn pick(cx: &mut VisualTestContext, name: &str) {
    wait_for(cx, &list_row(name));
    click(cx, &list_row(name));
}

#[gpui::test]
fn a_voice_channel_lists_the_people_in_its_call(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, _voice) = Voice::open(cx, &ports, hangout());
    open_loaf(cx);

    wait_for(cx, &list_row("Myra"));
    let channel = bounds(cx, &format!("{} text", list_row("hangout")));
    let adalind = bounds(cx, &format!("{} text", list_row("Adalind")));
    let myra = bounds(cx, &format!("{} text", list_row("Myra")));
    assert!(channel.top() < adalind.top() && adalind.top() < myra.top());
    assert!(adalind.left() > channel.left() && myra.left() == adalind.left());
    assert!(myra.top() < bounds(cx, &list_row("general")).top());
}

#[gpui::test]
fn picking_a_voice_channel_shows_the_people_in_the_pane(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, _voice) = Voice::open(cx, &ports, hangout());
    open_loaf(cx);

    pick(cx, "hangout");
    wait_for(cx, &person("Myra"));
    assert!(is_shown(cx, &pane_header("hangout")));
    assert!(is_shown(cx, &person("Adalind")));
    assert!(bounds(cx, &person("Adalind")).left() < bounds(cx, &person("Myra")).left());
    assert!(!is_shown(cx, &text(messages::NO_MESSAGES_YET)));
    assert!(!is_shown(cx, &text(messages::PICK_A_CHANNEL)));
}

#[gpui::test]
fn a_voice_channel_with_nobody_says_so(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, _voice) = Voice::open(cx, &ports, hangout());

    pick(cx, "lounge");
    wait_for(cx, &text(messages::NOBODY_IN_CALL));
    assert!(is_shown(cx, &pane_header("lounge")));
}

#[gpui::test]
fn picking_a_text_channel_still_shows_its_messages(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, _voice) = Voice::open(cx, &ports, hangout());
    open_loaf(cx);
    pick(cx, "hangout");
    wait_for(cx, &person("Myra"));

    pick(cx, "general");
    wait_for(cx, &text("morning"));
    assert!(!is_shown(cx, &person("Myra")));
}

#[gpui::test]
fn a_person_joining_shows_in_the_column_and_the_pane(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, voice) = Voice::open(cx, &ports, hangout());
    open_loaf(cx);
    pick(cx, "hangout");
    wait_for(cx, &person("Myra"));

    voice.sync_hangout(hangout().in_call(&[CallDevice {
        device: "LAPTOP",
        ..device("@juniper:example.org", 0)
    }]));

    wait_for(cx, &person("Juniper"));
    assert!(is_shown(cx, &list_row("Juniper")));
}

#[gpui::test]
fn a_persons_row_cant_be_picked(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, _voice) = Voice::open(cx, &ports, hangout());
    open_loaf(cx);

    pick(cx, "Adalind");
    cx.run_until_parked();
    assert!(is_shown(cx, &text(messages::PICK_A_CHANNEL)));
    assert!(!is_shown(cx, &person("Adalind")));
}

#[gpui::test]
fn an_unjoined_voice_channel_cant_be_picked(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, _voice) = Voice::open(cx, &ports, hangout());
    open_loaf(cx);

    pick(cx, "stage");
    cx.run_until_parked();
    assert!(is_shown(cx, &text(messages::PICK_A_CHANNEL)));
    assert!(is_shown(cx, &format!("{} muted", list_row("stage"))));
}

#[gpui::test]
fn leaving_the_open_voice_channel_closes_the_pane(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, voice) = Voice::open(cx, &ports, hangout());
    open_loaf(cx);
    pick(cx, "hangout");
    wait_for(cx, &person("Myra"));

    voice.sync_hangout(hangout().left());

    wait_for(cx, &text(messages::PICK_A_CHANNEL));
    assert!(!is_shown(cx, &person("Myra")));
    assert!(!is_shown(cx, &list_row("Myra")));
}

#[gpui::test]
fn twelve_people_are_all_in_the_pane(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let users: Vec<String> = (0_u32..12).map(|number| format!("@p{number:02}:example.org")).collect();
    let names: Vec<String> = (0_u32..12).map(|number| format!("Person {number:02}")).collect();
    let members: Vec<(&str, &str)> = users
        .iter()
        .map(String::as_str)
        .zip(names.iter().map(String::as_str))
        .collect();
    let devices: Vec<CallDevice<'_>> = users
        .iter()
        .zip((0_u64..12).rev())
        .map(|(user, ago)| device(user, ago.saturating_mul(1_000)))
        .collect();
    let busy = SyncedRoom::voice(HANGOUT, "hangout")
        .with_members(&members)
        .in_call(&devices);
    let (cx, _voice) = Voice::open(cx, &ports, busy);
    open_loaf(cx);

    pick(cx, "hangout");
    wait_for(cx, &person("Person 11"));
    for name in &names {
        assert!(is_shown(cx, &person(name)), "{name} isn't in the pane");
    }
    assert!(is_shown(cx, &list_row("Person 07")));
    assert!(!is_shown(cx, &list_row("Person 08")));
    assert!(is_shown(cx, &list_row(&messages::more_in_call(4))));
}

/// Runs the app until the account has joined `room`'s call: its media is
/// connected and the homeserver has its membership.
#[track_caller]
fn wait_until_in_call(cx: &mut VisualTestContext, ports: &Ports, voice: &Voice, room: &str) {
    wait_until(cx, |_| {
        connected(ports) == 1
            && voice
                .calls
                .memberships_sent(room)
                .last()
                .is_some_and(|sent| *sent != left())
    });
}

/// How many of the media connections made are up.
fn connected(ports: &Ports) -> usize {
    let is_up = |connection: &&FakeConnection| !connection.disconnected;
    ports.media.connections().iter().filter(is_up).count()
}

/// The membership of someone who has left a call.
fn left() -> Value {
    json!({})
}

#[gpui::test]
fn opening_a_voice_row_joins_its_call(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, voice) = Voice::open_joinable(cx, &ports);
    open_loaf(cx);

    pick(cx, "hangout");
    wait_for(cx, &person("Myra"));
    wait_until_in_call(cx, &ports, &voice, HANGOUT);
    assert!(is_shown(cx, &person("Adalind")));
}

#[gpui::test]
fn enter_on_a_voice_row_joins_too(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, voice) = Voice::open_joinable(cx, &ports);
    open_loaf(cx);

    // A person's row opens nothing; clicking it puts the keys in the list.
    pick(cx, "Adalind");
    cx.simulate_keystrokes("down");
    wait_for(cx, &format!("{} highlighted", list_row("hangout")));
    assert!(is_shown(cx, &text(messages::PICK_A_CHANNEL)));
    assert_eq!(ports.media.connections().len(), 0);

    cx.simulate_keystrokes("enter");
    wait_for(cx, &person("Myra"));
    wait_until_in_call(cx, &ports, &voice, HANGOUT);
}

#[gpui::test]
fn opening_a_text_row_in_a_call_leaves_nothing(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, voice) = Voice::open_joinable(cx, &ports);
    open_loaf(cx);
    pick(cx, "hangout");
    wait_until_in_call(cx, &ports, &voice, HANGOUT);

    pick(cx, "general");
    wait_for(cx, &text("morning"));
    assert_eq!(connected(&ports), 1);
    assert_eq!(ports.media.connections().len(), 1);
    assert!(!voice.calls.memberships_sent(HANGOUT).contains(&left()));
}

#[gpui::test]
fn opening_another_voice_row_switches_calls(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, voice) = Voice::open_joinable(cx, &ports);
    pick(cx, "lounge");
    wait_until_in_call(cx, &ports, &voice, LOUNGE);

    open_loaf(cx);
    pick(cx, "hangout");
    wait_until_in_call(cx, &ports, &voice, HANGOUT);
    wait_until(cx, |_| voice.calls.memberships_sent(LOUNGE).last() == Some(&left()));
}

#[gpui::test]
fn opening_the_open_voice_row_joins_again_after_its_call_ended(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, voice) = Voice::open_joinable(cx, &ports);
    open_loaf(cx);
    pick(cx, "hangout");
    wait_until_in_call(cx, &ports, &voice, HANGOUT);

    ports.media.emit("sfu.", MediaEvent::Ended(MediaEnd::Closed));
    wait_until(cx, |_| voice.calls.memberships_sent(HANGOUT).last() == Some(&left()));

    // What redraws the column joins nothing.
    voice.sync_hangout(hangout_on(&voice.tokens, &[device("@juniper:example.org", 0)]));
    wait_for(cx, &person("Juniper"));
    cx.simulate_keystrokes("down");
    wait_for(cx, &format!("{} highlighted", list_row("general")));
    assert_eq!(ports.media.connections().len(), 1);

    pick(cx, "hangout");
    wait_until_in_call(cx, &ports, &voice, HANGOUT);
    assert_eq!(ports.media.connections().len(), 2);
}

/// What the homeserver had of the hangout's call when the app quit.
#[derive(Debug, PartialEq)]
struct AtQuit {
    /// The account's latest membership.
    membership: Option<Value>,
    /// How many delayed leaves were cancelled.
    delay_cancels: usize,
}

#[gpui::test]
fn quitting_in_a_call_leaves_it(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, voice) = Voice::open_joinable(cx, &ports);
    let quits: Rc<RefCell<Vec<AtQuit>>> = Rc::default();
    let recorded = Rc::clone(&quits);
    let calls = voice.calls.clone();
    cx.update(|_, cx| {
        install_quit(cx, move |_| {
            recorded.borrow_mut().push(AtQuit {
                membership: calls.memberships_sent(HANGOUT).last().cloned(),
                delay_cancels: calls.delay_cancels(),
            });
        });
    });
    open_loaf(cx);
    pick(cx, "hangout");
    wait_until_in_call(cx, &ports, &voice, HANGOUT);

    cx.simulate_keystrokes(QUIT_KEYSTROKE);
    wait_until(cx, |_| !quits.borrow().is_empty());
    assert_eq!(
        *quits.borrow(),
        [AtQuit {
            membership: Some(left()),
            delay_cancels: 1
        }]
    );
    assert_eq!(connected(&ports), 0);
}

/// The debug label of the call section showing the call of `channel`.
fn call_section(channel: &str) -> String {
    format!("call-section {channel}")
}

/// The debug label of the red banner titled `title` for `error` in the
/// hangout's call.
fn call_error_banner(title: &str, error: &CallError) -> String {
    error_banner(title, &messages::call_error("hangout", error))
}

/// The debug label of the banner for a call whose connection dropped.
fn lost_connection() -> String {
    banner(messages::LOST_CONNECTION, messages::RECONNECTING)
}

/// Opens Loaf, joins the hangout's call and waits until its media plays.
#[track_caller]
fn join_hangout(cx: &mut VisualTestContext, ports: &Ports, voice: &Voice) {
    open_loaf(cx);
    pick(cx, "hangout");
    wait_until_in_call(cx, ports, voice, HANGOUT);
    wait_for(cx, "call-section speaker");
}

#[gpui::test]
fn the_call_section_loads_then_shows_the_call(cx: &mut TestAppContext) {
    let ports = Ports::new();
    ports.media.hold_connects();
    let (cx, _voice) = Voice::open_joinable(cx, &ports);
    open_loaf(cx);
    wait_for(cx, &text("Alice"));
    let profile_name = bounds(cx, &text("Alice"));
    assert!(!is_shown(cx, &call_section("hangout")));

    pick(cx, "hangout");
    wait_for(cx, &call_section("hangout"));
    assert!(is_shown(cx, "loading-loaf"));
    assert!(is_shown(cx, &text(messages::JOINING)));
    assert!(bounds(cx, &call_section("hangout")).bottom() < profile_name.top());
    assert_eq!(bounds(cx, &text("Alice")), profile_name, "the profile stays as it was");

    ports.media.release_connects();
    wait_for(cx, "call-section speaker");
    assert!(is_shown(cx, &call_section("hangout")));
    assert!(!is_shown(cx, "loading-loaf"));
    assert!(!is_shown(cx, &text(messages::JOINING)));
}

#[gpui::test]
fn the_columns_last_row_scrolls_clear_of_the_call_section(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, voice) = Voice::open_joinable(cx, &ports);
    join_hangout(cx, &ports, &voice);

    // Too short a window for Loaf's rows above the foot.
    cx.simulate_resize(size(px(900.0), px(300.0)));
    cx.run_until_parked();
    scroll_to_end(cx, &list_row("hangout"), &list_row("stage"));
    let last = bounds(cx, &list_row("stage"));
    let section = bounds(cx, &call_section("hangout"));
    assert!(last.bottom() <= section.top(), "{last:?} under {section:?}");
}

#[gpui::test]
fn the_call_section_stays_with_a_text_channel_open(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, voice) = Voice::open_joinable(cx, &ports);
    join_hangout(cx, &ports, &voice);

    pick(cx, "general");
    wait_for(cx, &text("morning"));
    assert!(is_shown(cx, &call_section("hangout")));

    click(cx, "rail-item Home");
    wait_for(cx, &list_row("lounge"));
    assert!(is_shown(cx, &call_section("hangout")));
}

#[gpui::test]
fn the_call_section_follows_the_channels_name(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, voice) = Voice::open_joinable(cx, &ports);
    join_hangout(cx, &ports, &voice);

    voice.sync_hangout(SyncedRoom::voice(HANGOUT, "den"));
    wait_for(cx, &call_section("den"));
}

#[gpui::test]
fn an_encrypted_call_shows_the_lock(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let tokens = ports.block_on(start_token_service());
    let hangout = hangout_on(&tokens, &[device("@myra:example.org", 1_000)]).encrypted();
    let (cx, voice) = Voice::open_with(cx, &ports, hangout, tokens);
    join_hangout(cx, &ports, &voice);
    assert!(is_shown(cx, "call-section lock"));

    // The lounge's call isn't encrypted.
    click(cx, "rail-item Home");
    pick(cx, "lounge");
    wait_until_in_call(cx, &ports, &voice, LOUNGE);
    wait_for(cx, &call_section("lounge"));
    wait_for(cx, "call-section speaker");
    assert!(!is_shown(cx, "call-section lock"));
}

#[gpui::test]
fn leave_takes_the_section_away(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, voice) = Voice::open_joinable(cx, &ports);
    join_hangout(cx, &ports, &voice);

    click(cx, &icon_button(messages::LEAVE_CALL));
    wait_until(cx, |cx| !is_shown(cx, &call_section("hangout")));
    wait_until(cx, |_| connected(&ports) == 0);
    wait_until(cx, |_| voice.calls.memberships_sent(HANGOUT).last() == Some(&left()));
    assert!(is_shown(cx, "card profile"));
    assert!(is_shown(cx, &pane_header("hangout")));
}

#[gpui::test]
fn a_click_on_leave_opens_no_row_behind_the_foot(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, voice) = Voice::open_joinable(cx, &ports);
    join_hangout(cx, &ports, &voice);
    // The hangout is listed without its people until the space's hierarchy
    // has loaded; they push the general row down.
    wait_for(cx, &list_row("Myra"));

    // The window's height at which the general row lies behind the button.
    let is_behind = |cx: &mut VisualTestContext, height: f32| {
        cx.simulate_resize(size(px(900.0), px(height)));
        cx.run_until_parked();
        let leave = bounds(cx, &icon_button(messages::LEAVE_CALL)).center();
        is_shown(cx, &list_row("general")) && bounds(cx, &list_row("general")).contains(&leave)
    };
    let heights = [300.0, 316.0, 332.0, 348.0, 364.0, 380.0, 396.0];
    assert!(heights.into_iter().any(|height| is_behind(cx, height)));

    click(cx, &icon_button(messages::LEAVE_CALL));
    wait_until(cx, |cx| !is_shown(cx, &call_section("hangout")));
    cx.run_until_parked();
    assert!(is_shown(cx, &pane_header("hangout")));
    assert!(!is_shown(cx, &pane_header("general")));
}

#[gpui::test]
fn leave_works_while_joining(cx: &mut TestAppContext) {
    let ports = Ports::new();
    ports.media.hold_connects();
    let (cx, voice) = Voice::open_joinable(cx, &ports);
    open_loaf(cx);
    pick(cx, "hangout");
    wait_for(cx, &call_section("hangout"));
    ports.block_on(ports.media.wait_for_connect());

    click(cx, &icon_button(messages::LEAVE_CALL));
    wait_until(cx, |cx| !is_shown(cx, &call_section("hangout")));
    ports.media.release_connects();
    // Joining the lounge asks the homeserver and the token service first,
    // so the hangout's connect, were it still waiting, would be made by the
    // time the lounge's is.
    click(cx, "rail-item Home");
    pick(cx, "lounge");
    wait_until_in_call(cx, &ports, &voice, LOUNGE);
    assert_eq!(ports.media.connections().len(), 1, "only the lounge's");
    assert_eq!(voice.calls.memberships_sent(HANGOUT), Vec::<Value>::new());
}

#[gpui::test]
fn a_lost_connection_says_it_is_reconnecting(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, voice) = Voice::open_joinable(cx, &ports);
    join_hangout(cx, &ports, &voice);
    assert!(!is_shown(cx, &lost_connection()));

    ports.media.emit("sfu.", MediaEvent::Reconnecting);
    wait_for(cx, &lost_connection());
    let section = bounds(cx, &call_section("hangout"));
    assert!(bounds(cx, &lost_connection()).bottom() < section.top());
    assert!(is_shown(cx, "call-section speaker"));
    cx.executor().advance_clock(ERROR_SHOWS.saturating_mul(2));
    cx.run_until_parked();
    assert!(is_shown(cx, &lost_connection()), "it stays until the call is back");

    ports.media.emit("sfu.", MediaEvent::Reconnected);
    wait_until_gone(cx, &lost_connection());
    assert!(is_shown(cx, &call_section("hangout")));
}

#[gpui::test]
fn leaving_while_reconnecting_clears_the_lost_connection(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, voice) = Voice::open_joinable(cx, &ports);
    join_hangout(cx, &ports, &voice);
    ports.media.emit("sfu.", MediaEvent::Reconnecting);
    wait_for(cx, &lost_connection());

    click(cx, &icon_button(messages::LEAVE_CALL));
    wait_until_gone(cx, &lost_connection());
}

#[gpui::test]
fn a_call_that_ends_with_an_error_shows_it_for_five_seconds(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, voice) = Voice::open_joinable(cx, &ports);
    join_hangout(cx, &ports, &voice);

    ports.media.emit("sfu.", MediaEvent::Ended(MediaEnd::Removed));
    let removed = CallError::Removed {
        host: voice.tokens.sfu_host(),
    };
    let ended = call_error_banner(messages::CALL_ENDED, &removed);
    wait_for(cx, &ended);
    assert!(!is_shown(cx, &call_section("hangout")));
    assert!(!is_shown(cx, &icon_button(messages::DISMISS)));

    cx.executor()
        .advance_clock(ERROR_SHOWS.saturating_sub(Duration::from_millis(1)));
    cx.run_until_parked();
    assert!(is_shown(cx, &ended));
    wait_until_gone(cx, &ended);
}

#[gpui::test]
fn being_kicked_from_the_room_ends_its_call_and_names_it(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, voice) = Voice::open_joinable(cx, &ports);
    join_hangout(cx, &ports, &voice);

    voice.sync_hangout(hangout().left());

    wait_for(cx, &call_error_banner(messages::CALL_ENDED, &CallError::LeftRoom));
    assert!(!is_shown(cx, &call_section("hangout")));
}

#[gpui::test]
fn a_join_that_fails_names_the_channel_and_the_cause(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, voice) = Voice::open_joinable(cx, &ports);
    voice.tokens.refuse(403, "M_FORBIDDEN", "Not on the list");
    open_loaf(cx);
    pick(cx, "hangout");

    let refused = refused_by(&voice.tokens);
    wait_for(cx, &call_error_banner(&messages::couldnt_join("hangout"), &refused));
    assert!(!is_shown(cx, &call_section("hangout")));
}

#[gpui::test]
fn a_membership_refused_at_the_join_is_a_failed_join(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, voice) = Voice::open_joinable(cx, &ports);
    voice.calls.refuse_membership("M_FORBIDDEN", "Not in this room");
    open_loaf(cx);
    pick(cx, "hangout");

    let refused = CallError::MembershipRefused {
        server: SERVER.to_owned(),
        code: "M_FORBIDDEN".to_owned(),
        text: "Not in this room".to_owned(),
    };
    wait_for(cx, &call_error_banner(&messages::couldnt_join("hangout"), &refused));
    assert!(!is_shown(cx, &call_section("hangout")));
}

/// The error of a call token `tokens` refused with `M_FORBIDDEN`.
fn refused_by(tokens: &TokenService) -> CallError {
    CallError::TokenRefused {
        service: tokens.host(),
        code: "M_FORBIDDEN".to_owned(),
        text: "Not on the list".to_owned(),
    }
}

#[gpui::test]
fn one_persons_backend_failing_shows_the_error_and_keeps_the_call(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (tokens, refusing) = ports.block_on(async { (start_token_service().await, start_token_service().await) });
    refusing.refuse(403, "M_FORBIDDEN", "Not on the list");
    let hangout = hangout_on(&tokens, &[device("@myra:example.org", 2_000)])
        .in_call_on(&refusing.url(), &[device("@juniper:example.org", 1_000)]);
    let (cx, voice) = Voice::open_with(cx, &ports, hangout, tokens);
    join_hangout(cx, &ports, &voice);

    let unheard = call_error_banner(messages::CANT_HEAR_EVERYONE, &refused_by(&refusing));
    wait_for(cx, &unheard);
    assert!(is_shown(cx, &call_section("hangout")));

    cx.executor().advance_clock(ERROR_SHOWS);
    wait_until_gone(cx, &unheard);
    // What changes in the call afterwards doesn't show it again.
    ports.media.emit("sfu.", MediaEvent::Reconnecting);
    wait_for(cx, &lost_connection());
    assert!(!is_shown(cx, &unheard));
    assert!(is_shown(cx, &call_section("hangout")));
}

#[gpui::test]
fn cant_reach_still_shows_while_sync_is_down(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, voice) = Voice::open_joinable(cx, &ports);
    join_hangout(cx, &ports, &voice);
    ports.media.emit("sfu.", MediaEvent::Reconnecting);
    wait_for(cx, &lost_connection());

    let cant_reach = banner(&messages::cant_reach(SERVER), messages::TRYING_AGAIN);
    let outage = ports.block_on(voice.server.take_down());
    wait_for(cx, &cant_reach);
    // Both show, the newest on top.
    assert!(bounds(cx, &cant_reach).bottom() < bounds(cx, &lost_connection()).top());

    drop(outage);
    wait_until_gone(cx, &cant_reach);
    assert!(is_shown(cx, &lost_connection()));
}
