//! Voice channels: a call room is listed with the speaker and the people
//! in its call under it; opening it shows those people in the pane and
//! joins the call, which the call section by the profile card shows;
//! quitting leaves it.

use alloc::rc::Rc;
use core::cell::RefCell;
use core::time::Duration;

use gpui::{Modifiers, MouseButton, TestAppContext, VisualTestContext, point, px, size};
use loaf_core::calls::{AudioDevices, AudioDevicesError, AudioDirection, CallError, DeviceChoice, DeviceName, Level};
use loaf_core::fakes::FakeConnection;
use loaf_core::ports::media_engine::{MediaEnd, MediaEvent, MediaVoice, MicrophoneError};
use loaf_core::test_support::{
    CallDevice, CallHomeserver, RoomListAnswer, SyncedEvent, SyncedRoom, TokenService, mount_call_backend,
    mount_hierarchy, mount_messages, start_token_service,
};
use loaf_desktop::{QUIT_KEYSTROKE, install_quit, messages};
use serde_json::{Value, json};

use crate::support::{
    Homeserver, Ports, banner, bounds, button, click, error_banner, icon_button, is_shown, list_row, open_app,
    pane_header, person, scroll_to_end, sign_in, text, wait_for, wait_until, wait_until_gone,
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
pub const ERROR_SHOWS: Duration = Duration::from_secs(5);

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
pub struct Voice {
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

    /// The host of the call backend's media server.
    pub fn sfu_host(&self) -> String {
        let address = self.tokens.url();
        format!("sfu.{}.test", address.rsplit(':').next().unwrap())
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
pub fn call_section(channel: &str) -> String {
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
pub fn join_hangout(cx: &mut VisualTestContext, ports: &Ports, voice: &Voice) {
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
fn a_click_on_the_call_section_opens_no_row_behind_the_foot(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, voice) = Voice::open_joinable(cx, &ports);
    join_hangout(cx, &ports, &voice);
    // The hangout is listed without its people until the space's hierarchy
    // has loaded; they push the general row down.
    wait_for(cx, &list_row("Myra"));

    // The call section's channel row, over the list: level with its
    // speaker, above its leave control.
    let over_channel_row = |cx: &mut VisualTestContext| {
        let level = bounds(cx, "call-section speaker").center().y;
        point(bounds(cx, &icon_button(messages::LEAVE_CALL)).center().x, level)
    };
    // The window's height at which the general row lies behind that; the
    // rows end above the section's controls.
    let is_behind = |cx: &mut VisualTestContext, height: f32| {
        cx.simulate_resize(size(px(900.0), px(height)));
        cx.run_until_parked();
        let over_row = over_channel_row(cx);
        is_shown(cx, &list_row("general")) && bounds(cx, &list_row("general")).contains(&over_row)
    };
    let heights = [300.0, 316.0, 332.0, 348.0, 364.0, 380.0, 396.0];
    let behind = heights.into_iter().find(|height| is_behind(cx, *height));
    assert!(behind.is_some_and(|height| is_behind(cx, height)));

    let over_row = over_channel_row(cx);
    cx.simulate_click(over_row, Modifiers::none());
    cx.run_until_parked();
    assert!(is_shown(cx, &call_section("hangout")));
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

/// The debug label of the notice for a call whose sound dropped out.
fn lost_playback() -> String {
    banner(messages::SOUND_DROPPED_OUT, messages::RECONNECTING)
}

/// The debug label of the notice for a microphone that dropped out.
fn dropped_microphone() -> String {
    banner(messages::MICROPHONE_DROPPED_OUT, messages::RECONNECTING)
}

#[gpui::test]
fn lost_playback_shows_a_notice_until_it_plays_again(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, voice) = Voice::open_joinable(cx, &ports);
    join_hangout(cx, &ports, &voice);
    let lost = lost_playback();
    assert!(!is_shown(cx, &lost));

    ports.media.emit("sfu.", MediaEvent::PlaybackLost);
    wait_for(cx, &lost);
    cx.executor().advance_clock(ERROR_SHOWS.saturating_mul(2));
    cx.run_until_parked();
    assert!(is_shown(cx, &lost), "it stays until the sound plays again");
    assert!(is_shown(cx, &call_section("hangout")));

    ports.media.emit("sfu.", MediaEvent::PlaybackBack);
    wait_until_gone(cx, &lost);
}

#[gpui::test]
fn leaving_while_playback_is_lost_clears_it(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, voice) = Voice::open_joinable(cx, &ports);
    join_hangout(cx, &ports, &voice);
    ports.media.emit("sfu.", MediaEvent::PlaybackLost);
    let lost = lost_playback();
    wait_for(cx, &lost);

    click(cx, &icon_button(messages::LEAVE_CALL));
    wait_until_gone(cx, &lost);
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
fn a_camera_turned_on_while_the_own_backend_is_down_says_so_each_time(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (tokens, theirs) = ports.block_on(async { (start_token_service().await, start_token_service().await) });
    tokens.refuse(403, "M_FORBIDDEN", "Not on the list");
    let down = call_error_banner(messages::CAMERA_DIDNT_START, &refused_by(&tokens));
    let hangout = hangout_on(&theirs, &[device("@myra:example.org", 2_000)]);
    let (cx, voice) = Voice::open_with(cx, &ports, hangout, tokens);
    join_hangout(cx, &ports, &voice);

    click(cx, &icon_button(messages::TURN_CAMERA_ON));
    wait_for(cx, &down);
    assert!(
        is_shown(cx, &icon_button(messages::TURN_CAMERA_ON)),
        "the camera is off"
    );
    cx.executor().advance_clock(ERROR_SHOWS);
    wait_until_gone(cx, &down);

    click(cx, &icon_button(messages::TURN_CAMERA_ON));
    wait_for(cx, &down);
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

/// The signed-in account, and what it is called on a call backend.
const ALICE: &str = "@alice:example.org";
/// The account's device on a call backend.
pub const ALICE_IDENTITY: &str = "@alice:example.org:DEVICE1";
/// Myra's device on a call backend.
pub const MYRA_IDENTITY: &str = "@myra:example.org:DEVICE";
/// Adalind's device on a call backend.
pub const ADALIND_IDENTITY: &str = "@adalind:example.org:DEVICE";

/// Signs in to an account whose hangout has Adalind, Myra and the account
/// itself in its call, and waits for the rail.
pub fn open_with_everyone<'app>(cx: &'app mut TestAppContext, ports: &Ports) -> (&'app mut VisualTestContext, Voice) {
    let tokens = ports.block_on(start_token_service());
    let members: Vec<(&str, &str)> = PEOPLE.iter().copied().chain([(ALICE, "Alice")]).collect();
    let hangout = SyncedRoom::voice(HANGOUT, "hangout").with_members(&members).in_call_on(
        &tokens.url(),
        &[
            device("@adalind:example.org", 3_000),
            device("@myra:example.org", 2_000),
            CallDevice::joined_ago(ALICE, "DEVICE1", 1_000),
        ],
    );
    let (cx, voice) = Voice::open_with(cx, ports, hangout, tokens);
    // A person's volume arrives and leaves at once: the test window draws
    // no frames for it to move in.
    cx.update(|_, cx| cx.set_reduce_motion(true));
    (cx, voice)
}

/// How the device `identity` sounds: speaking at `speaking` percent, and
/// muted or not.
pub fn sounding(identity: &str, speaking: Option<u8>, muted: bool) -> MediaVoice {
    MediaVoice {
        identity: identity.to_owned(),
        speaking: speaking.map(|percent| Level::try_from(percent).unwrap()),
        muted,
    }
}

/// A machine with the inputs named `inputs`, the first the system's
/// default, and one output.
fn machine(inputs: &[&str]) -> AudioDevices {
    AudioDevices {
        inputs: inputs.iter().copied().map(DeviceName::from).collect(),
        default_input: inputs.first().copied().map(DeviceName::from),
        outputs: vec![DeviceName::from("MacBook Pro Speakers")],
        default_output: Some(DeviceName::from("MacBook Pro Speakers")),
    }
}

/// Right-clicks the middle of the element labelled `label`.
pub fn right_click(cx: &mut VisualTestContext, label: &str) {
    let middle = bounds(cx, label).center();
    cx.simulate_mouse_down(middle, MouseButton::Right, Modifiers::none());
    cx.simulate_mouse_up(middle, MouseButton::Right, Modifiers::none());
    cx.run_until_parked();
}

/// Clicks the track of the slider named `name` at `share` of its width.
#[expect(clippy::arithmetic_side_effects, reason = "pixel positions are small")]
pub fn set_slider(cx: &mut VisualTestContext, name: &str, share: f32) {
    let track = bounds(cx, &format!("slider {name} track"));
    let place = point(track.left() + track.size.width * share, track.center().y);
    cx.simulate_click(place, Modifiers::none());
    cx.run_until_parked();
}

/// What the first media connection plays the device `identity` at, in
/// percent.
pub fn played(ports: &Ports, identity: &str) -> Option<u8> {
    let connection = ports.media.connections().into_iter().next()?;
    let volume = connection.volumes.iter().find(|(known, _)| known == identity)?;
    Some(volume.1.percent())
}

/// Opens the call settings panel and waits for it.
pub fn open_call_settings(cx: &mut VisualTestContext) {
    // The panel and its menus arrive and leave at once: the test window
    // draws no frames for them to move in.
    cx.update(|_, cx| cx.set_reduce_motion(true));
    click(cx, &icon_button(messages::CALL_SETTINGS));
    wait_for(cx, "popover call settings");
}

/// The debug label of the menu row reading `label`.
pub fn menu_row(label: &str) -> String {
    format!("menu-row {label}")
}

#[gpui::test]
fn mute_toggles_and_shows_on_the_own_person(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, voice) = open_with_everyone(cx, &ports);
    join_hangout(cx, &ports, &voice);
    wait_for(cx, &person("Alice"));
    wait_until(cx, |_| ports.media.connections()[0].published == [false]);

    click(cx, &icon_button(messages::MUTE));
    wait_for(cx, &icon_button(messages::UNMUTE));
    wait_until(cx, |_| ports.media.connections()[0].muted == Some(true));
    ports
        .media
        .emit("sfu.", MediaEvent::Voices(vec![sounding(ALICE_IDENTITY, None, true)]));
    wait_for(cx, &format!("avatar {ALICE} muted"));
    assert!(is_shown(cx, &format!("{} mic-off", list_row("Alice"))));

    click(cx, &icon_button(messages::UNMUTE));
    wait_for(cx, &icon_button(messages::MUTE));
    wait_until(cx, |_| ports.media.connections()[0].muted == Some(false));
}

#[gpui::test]
#[expect(clippy::arithmetic_side_effects, reason = "pixel positions are small")]
fn the_settings_button_opens_the_panel_above_the_card(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, voice) = Voice::open_joinable(cx, &ports);
    join_hangout(cx, &ports, &voice);
    assert!(!is_shown(cx, "popover call settings"));

    open_call_settings(cx);
    // It rises into place.
    wait_until(cx, |cx| {
        bounds(cx, "popover call settings").bottom() == bounds(cx, "card profile").top() - px(8.0)
    });
    let (panel, card) = (bounds(cx, "popover call settings"), bounds(cx, "card profile"));
    assert_eq!((panel.left(), panel.size.width), (card.left(), card.size.width));
    assert!(is_shown(cx, &text(messages::MICROPHONE)));
    assert!(is_shown(cx, &text(messages::SOUND)));

    click(cx, &icon_button(messages::CALL_SETTINGS));
    wait_until_gone(cx, "popover call settings");
}

#[gpui::test]
fn leaving_the_call_closes_the_settings_panel(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, voice) = Voice::open_joinable(cx, &ports);
    join_hangout(cx, &ports, &voice);
    open_call_settings(cx);

    ports.media.emit("sfu.", MediaEvent::Ended(MediaEnd::Removed));
    wait_until_gone(cx, "popover call settings");
    join_hangout(cx, &ports, &voice);
    assert!(!is_shown(cx, "popover call settings"));
}

#[gpui::test]
fn the_panel_lists_the_devices_when_a_menu_opens_and_ticks_the_chosen(cx: &mut TestAppContext) {
    let ports = Ports::new();
    ports
        .media
        .set_devices(machine(&["MacBook Pro Microphone", "Yeti Nano"]));
    let (cx, voice) = Voice::open_joinable(cx, &ports);
    join_hangout(cx, &ports, &voice);
    open_call_settings(cx);
    let default = messages::system_default(Some("MacBook Pro Microphone"));
    assert!(is_shown(cx, &format!("select input reads {default}")));
    let speakers = messages::system_default(Some("MacBook Pro Speakers"));
    assert!(is_shown(cx, &format!("select output reads {speakers}")));

    click(cx, "select input");
    wait_for(cx, &menu_row("Yeti Nano"));
    assert!(is_shown(cx, &format!("{} chosen", menu_row(&default))));
    assert!(!is_shown(cx, &menu_row("MacBook Pro Speakers")));
    cx.simulate_keystrokes("escape");
    wait_until_gone(cx, &menu_row("Yeti Nano"));
    assert!(
        is_shown(cx, "popover call settings"),
        "closing the menu leaves the panel open"
    );

    // A device plugged in while the panel is open is there when the menu
    // next opens.
    ports
        .media
        .set_devices(machine(&["MacBook Pro Microphone", "Yeti Nano", "AirPods"]));
    click(cx, "select input");
    wait_for(cx, &menu_row("AirPods"));
    click(cx, &menu_row("Yeti Nano"));
    let yeti = DeviceChoice::Device(DeviceName::from("Yeti Nano"));
    wait_until(cx, |_| ports.media.chosen().0 == yeti);
    assert_eq!(ports.media.chosen().1, DeviceChoice::SystemDefault);
    wait_until_gone(cx, &menu_row("AirPods"));
    assert!(is_shown(cx, "popover call settings"), "choosing leaves the panel open");
    assert!(is_shown(cx, "select input reads Yeti Nano"));

    click(cx, "select input");
    wait_for(cx, &format!("{} chosen", menu_row("Yeti Nano")));
}

#[gpui::test]
fn choosing_an_output_under_the_panels_edge_keeps_the_panel_open(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let mut devices = machine(&["MacBook Pro Microphone"]);
    devices
        .outputs
        .extend(["AirPods", "Display", "HomePod"].map(DeviceName::from));
    ports.media.set_devices(devices);
    let (cx, voice) = Voice::open_joinable(cx, &ports);
    join_hangout(cx, &ports, &voice);
    open_call_settings(cx);

    click(cx, "select output");
    wait_for(cx, &menu_row("HomePod"));
    assert!(bounds(cx, &menu_row("HomePod")).top() > bounds(cx, "popover call settings").bottom());
    click(cx, &menu_row("HomePod"));

    let homepod = DeviceChoice::Device(DeviceName::from("HomePod"));
    wait_until(cx, |_| ports.media.chosen().1 == homepod);
    wait_until_gone(cx, &menu_row("HomePod"));
    assert!(is_shown(cx, "popover call settings"));
}

#[gpui::test]
fn each_slider_sets_its_volume(cx: &mut TestAppContext) {
    let ports = Ports::new();
    ports.media.set_devices(machine(&["MacBook Pro Microphone"]));
    let (cx, voice) = Voice::open_joinable(cx, &ports);
    join_hangout(cx, &ports, &voice);
    open_call_settings(cx);
    assert_eq!(ports.media.microphone_volume().percent(), 100);

    set_slider(cx, messages::MICROPHONE_VOLUME, 0.25);
    wait_until(cx, |_| (24..=26).contains(&ports.media.microphone_volume().percent()));
    assert_eq!(
        played(&ports, MYRA_IDENTITY),
        Some(100),
        "the microphone's volume changes nothing heard"
    );

    set_slider(cx, messages::SOUND_VOLUME, 0.5);
    wait_until(cx, |_| {
        played(&ports, MYRA_IDENTITY).is_some_and(|percent| (49..=51).contains(&percent))
    });
    assert_eq!(played(&ports, MYRA_IDENTITY), played(&ports, ADALIND_IDENTITY));
    assert!((24..=26).contains(&ports.media.microphone_volume().percent()));
}

#[gpui::test]
fn no_input_device_disables_the_input_select_and_slider(cx: &mut TestAppContext) {
    let ports = Ports::new();
    ports.media.set_devices(machine(&[]));
    let (cx, voice) = Voice::open_joinable(cx, &ports);
    join_hangout(cx, &ports, &voice);
    open_call_settings(cx);
    assert!(is_shown(
        cx,
        &format!("select input reads {}", messages::NO_INPUT_DEVICE)
    ));

    click(cx, "select input");
    cx.run_until_parked();
    assert!(!is_shown(cx, "popover input"));
    set_slider(cx, messages::MICROPHONE_VOLUME, 0.25);
    assert_eq!(ports.media.microphone_volume().percent(), 100);

    // The output still works.
    click(cx, "select output");
    wait_for(cx, &menu_row("MacBook Pro Speakers"));
}

#[gpui::test]
fn devices_that_cant_be_listed_show_a_banner_and_disable_both_selects(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, voice) = Voice::open_joinable(cx, &ports);
    join_hangout(cx, &ports, &voice);
    ports.media.fail_devices(AudioDevicesError {
        text: "CoreAudio isn't running".to_owned(),
    });

    open_call_settings(cx);

    let not_listed = error_banner(
        messages::COULDNT_LIST_DEVICES,
        "Couldn't open the audio system: CoreAudio isn't running.",
    );
    wait_for(cx, &not_listed);
    for select in ["select input", "select output"] {
        click(cx, select);
        cx.run_until_parked();
    }
    assert!(!is_shown(cx, "popover input"));
    assert!(!is_shown(cx, "popover output"));
    wait_until_gone(cx, &not_listed);
    assert!(is_shown(cx, "popover call settings"));
}

#[gpui::test]
fn the_call_settings_panel_keeps_what_it_lists_while_it_fades_out(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, voice) = Voice::open_joinable(cx, &ports);
    join_hangout(cx, &ports, &voice);
    click(cx, &icon_button(messages::CALL_SETTINGS));
    wait_for(cx, &text(messages::MICROPHONE));

    click(cx, &icon_button(messages::CALL_SETTINGS));
    cx.run_until_parked();

    // It fades for a moment before it is gone; the test window draws no
    // frames for the fade to end in.
    assert!(is_shown(cx, "popover call settings"));
    assert!(is_shown(cx, &text(messages::MICROPHONE)));
}

#[gpui::test]
fn closing_a_persons_volume_gives_the_list_its_focus_back(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, voice) = open_with_everyone(cx, &ports);
    join_hangout(cx, &ports, &voice);
    wait_for(cx, &person("Myra"));
    pick(cx, "general");
    wait_for(cx, &text("morning"));
    // The right-click puts the keys in the list, and the volume takes them.
    right_click(cx, &list_row("Myra"));
    wait_for(cx, "popover row volume of @myra:example.org");

    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    cx.simulate_keystrokes("up");

    wait_for(cx, &format!("{} highlighted", list_row("hangout")));
}

#[gpui::test]
#[expect(clippy::arithmetic_side_effects, reason = "pixel positions are small")]
fn a_right_click_on_a_person_opens_their_volume_and_a_left_click_opens_nothing(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, voice) = open_with_everyone(cx, &ports);
    join_hangout(cx, &ports, &voice);
    wait_for(cx, &person("Myra"));

    let in_grid = "popover volume of @myra:example.org";
    let in_row = "popover row volume of @myra:example.org";
    click(cx, &person("Myra"));
    cx.run_until_parked();
    assert!(!is_shown(cx, in_grid));

    right_click(cx, &person("Myra"));
    wait_for(cx, in_grid);
    // It rises into place.
    wait_until(cx, |cx| {
        bounds(cx, in_grid).top() == bounds(cx, &person("Myra")).bottom() + px(8.0)
    });
    let (popover, tile) = (bounds(cx, in_grid), bounds(cx, &person("Myra")));
    assert_eq!(popover.center().x, tile.center().x);
    assert_eq!(popover.size.width, px(240.0));

    set_slider(cx, &messages::volume_of("Myra"), 0.75);
    wait_until(cx, |_| {
        played(&ports, MYRA_IDENTITY).is_some_and(|percent| (148..=152).contains(&percent))
    });
    assert_eq!(played(&ports, ADALIND_IDENTITY), Some(100));
    cx.simulate_keystrokes("escape");
    wait_until_gone(cx, in_grid);

    // Under the voice channel's row, with the grid away.
    pick(cx, "general");
    wait_for(cx, &text("morning"));
    click(cx, &list_row("Myra"));
    cx.run_until_parked();
    assert!(!is_shown(cx, in_row));
    right_click(cx, &list_row("Myra"));
    wait_for(cx, in_row);
    wait_until(cx, |cx| {
        bounds(cx, in_row).top() == bounds(cx, &list_row("Myra")).bottom() + px(8.0)
    });
    // The ring of someone speaking sits 2px outside their avatar's edge.
    ports.media.emit(
        "sfu.",
        MediaEvent::Voices(vec![sounding(MYRA_IDENTITY, Some(40), false)]),
    );
    wait_for(cx, "avatar @myra:example.org ring");
    let avatar_left = bounds(cx, "avatar @myra:example.org ring").left() + px(2.0);
    assert_eq!(bounds(cx, in_row).left(), avatar_left);
    // It opens on the volume set in the grid.
    let thumb = bounds(cx, &format!("slider {} thumb", messages::volume_of("Myra")));
    let track = bounds(cx, &format!("slider {} track", messages::volume_of("Myra")));
    assert!(thumb.center().x > track.center().x);
    right_click(cx, &list_row("Adalind"));
    wait_for(cx, &format!("slider {}", messages::volume_of("Adalind")));
    assert!(!is_shown(cx, &format!("slider {}", messages::volume_of("Myra"))));
}

#[gpui::test]
fn the_own_tile_opens_nothing(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, voice) = open_with_everyone(cx, &ports);
    join_hangout(cx, &ports, &voice);
    wait_for(cx, &person("Alice"));

    right_click(cx, &person("Alice"));
    assert!(!is_shown(cx, "popover volume of @alice:example.org"));
    right_click(cx, &list_row("Alice"));
    assert!(!is_shown(cx, "popover row volume of @alice:example.org"));
    // Another person's does open.
    right_click(cx, &person("Myra"));
    wait_for(cx, "popover volume of @myra:example.org");
}

#[gpui::test]
fn a_person_who_leaves_takes_their_volume_away(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, voice) = open_with_everyone(cx, &ports);
    join_hangout(cx, &ports, &voice);
    wait_for(cx, &person("Myra"));
    right_click(cx, &person("Myra"));
    wait_for(cx, "popover volume of @myra:example.org");

    voice.sync_hangout(
        hangout_on(&voice.tokens, &[device("@adalind:example.org", 3_000)]).left_call("@myra:example.org", "DEVICE"),
    );
    wait_until_gone(cx, &person("Myra"));
    wait_until_gone(cx, "popover volume of @myra:example.org");

    // It stays closed when she is back.
    voice.sync_hangout(hangout_on(
        &voice.tokens,
        &[device("@adalind:example.org", 3_000), device("@myra:example.org", 0)],
    ));
    wait_for(cx, &person("Myra"));
    // A popover is placed the frame after its anchor is drawn.
    for _ in 0_u8..3 {
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
    }
    assert!(!is_shown(cx, "popover volume of @myra:example.org"));
}

#[gpui::test]
fn a_speaking_person_is_ringed_in_the_grid_and_under_the_row(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, voice) = open_with_everyone(cx, &ports);
    join_hangout(cx, &ports, &voice);
    wait_for(cx, &person("Myra"));
    let ring = "avatar @myra:example.org ring";
    assert!(!is_shown(cx, ring));

    let speaking = |speaking| MediaEvent::Voices(vec![sounding(MYRA_IDENTITY, speaking, false)]);
    ports.media.emit("sfu.", speaking(Some(40)));
    wait_for(cx, ring);
    // The pane is drawn after the column, so its ring is the one found.
    let around = |cx: &mut VisualTestContext, label: &str| bounds(cx, label).contains(&bounds(cx, ring).center());
    assert!(around(cx, &person("Myra")));
    assert!(!is_shown(cx, "avatar @adalind:example.org ring"));

    pick(cx, "general");
    wait_for(cx, &text("morning"));
    assert!(around(cx, &list_row("Myra")));

    ports.media.emit("sfu.", speaking(None));
    wait_until_gone(cx, ring);
}

#[gpui::test]
fn a_muted_person_is_marked_in_both(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, voice) = open_with_everyone(cx, &ports);
    join_hangout(cx, &ports, &voice);
    wait_for(cx, &person("Myra"));
    let mic_off = format!("{} mic-off", list_row("Myra"));
    assert!(!is_shown(cx, &mic_off));

    ports
        .media
        .emit("sfu.", MediaEvent::Voices(vec![sounding(MYRA_IDENTITY, None, true)]));
    wait_for(cx, "avatar @myra:example.org muted");
    assert!(is_shown(cx, &mic_off));
    assert!(!is_shown(cx, &format!("{} mic-off", list_row("Adalind"))));

    // Leaving the call takes the marks away.
    click(cx, &icon_button(messages::LEAVE_CALL));
    wait_until_gone(cx, &mic_off);
    assert!(!is_shown(cx, "avatar @myra:example.org muted"));
}

/// The debug label of the banner for a microphone macOS refused.
fn microphone_blocked() -> String {
    banner(messages::MICROPHONE_BLOCKED, messages::MICROPHONE_REFUSED)
}

#[gpui::test]
fn a_refused_microphone_shows_its_banner_until_the_call_ends_and_open_settings_is_there(cx: &mut TestAppContext) {
    let ports = Ports::new();
    ports.media.refuse_microphone(MicrophoneError::Refused);
    let (cx, voice) = Voice::open_joinable(cx, &ports);
    join_hangout(cx, &ports, &voice);

    wait_for(cx, &microphone_blocked());
    assert!(bounds(cx, &microphone_blocked()).bottom() < bounds(cx, &call_section("hangout")).top());
    cx.executor().advance_clock(ERROR_SHOWS.saturating_mul(2));
    cx.run_until_parked();
    assert!(is_shown(cx, &microphone_blocked()), "it stays while in the call");

    // The mute control does nothing.
    click(cx, &icon_button(messages::MUTE));
    cx.run_until_parked();
    assert!(is_shown(cx, &icon_button(messages::MUTE)));
    assert!(!is_shown(cx, &icon_button(messages::UNMUTE)));

    #[cfg(target_os = "macos")]
    {
        click(cx, &button(messages::OPEN_SETTINGS));
        assert_eq!(
            cx.opened_url().as_deref(),
            Some("x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone")
        );
    }

    click(cx, &icon_button(messages::LEAVE_CALL));
    wait_until_gone(cx, &microphone_blocked());
}

#[gpui::test]
fn no_microphone_shows_its_banner_while_there_is_none(cx: &mut TestAppContext) {
    let ports = Ports::new();
    ports.media.refuse_microphone(MicrophoneError::NoInputDevice);
    let (cx, voice) = Voice::open_joinable(cx, &ports);
    join_hangout(cx, &ports, &voice);

    let no_microphone = banner(messages::NO_MICROPHONE, messages::NO_INPUT_DEVICE_HERE);
    wait_for(cx, &no_microphone);
    assert!(!is_shown(cx, &button(messages::OPEN_SETTINGS)));
    cx.executor().advance_clock(ERROR_SHOWS.saturating_mul(2));
    cx.run_until_parked();
    assert!(is_shown(cx, &no_microphone));

    ports.media.allow_microphone();
    ports.media.emit("sfu.", MediaEvent::InputsChanged);
    wait_until_gone(cx, &no_microphone);
    wait_until(cx, |_| ports.media.connections()[0].published == [false]);
}

#[gpui::test]
fn a_microphone_that_dropped_out_shows_a_notice_until_it_is_back(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, voice) = Voice::open_joinable(cx, &ports);
    join_hangout(cx, &ports, &voice);
    wait_until(cx, |_| ports.media.connections()[0].published == [false]);

    ports.media.emit("sfu.", MediaEvent::MicrophoneInterrupted);
    wait_for(cx, &dropped_microphone());
    cx.executor().advance_clock(ERROR_SHOWS.saturating_mul(2));
    cx.run_until_parked();
    assert!(
        is_shown(cx, &dropped_microphone()),
        "it stays until the microphone is back"
    );

    ports.media.emit("sfu.", MediaEvent::MicrophoneSent);
    wait_until_gone(cx, &dropped_microphone());
}

#[gpui::test]
fn an_input_that_cant_be_opened_says_why(cx: &mut TestAppContext) {
    let ports = Ports::new();
    ports.media.refuse_microphone(MicrophoneError::InputNotOpened {
        message: "the device is in use".to_owned(),
    });
    let (cx, voice) = Voice::open_joinable(cx, &ports);
    join_hangout(cx, &ports, &voice);

    let not_opened = error_banner(
        messages::CANT_BE_HEARD,
        "Couldn't open the audio input: the device is in use.",
    );
    wait_for(cx, &not_opened);
    assert!(!is_shown(
        cx,
        &banner(messages::NO_MICROPHONE, messages::NO_INPUT_DEVICE_HERE)
    ));
    cx.executor().advance_clock(ERROR_SHOWS.saturating_mul(2));
    cx.run_until_parked();
    assert!(is_shown(cx, &not_opened), "it stays while the input can't be opened");

    ports.media.allow_microphone();
    ports.media.emit("sfu.", MediaEvent::InputsChanged);
    wait_until_gone(cx, &not_opened);
}

#[gpui::test]
fn a_microphone_not_sent_shows_what_failed(cx: &mut TestAppContext) {
    let ports = Ports::new();
    ports.media.refuse_microphone(MicrophoneError::NotTaken {
        message: "track refused".to_owned(),
    });
    let (cx, voice) = Voice::open_joinable(cx, &ports);
    join_hangout(cx, &ports, &voice);

    let address = voice.tokens.url();
    let host = format!("sfu.{}.test", address.rsplit(':').next().unwrap());
    let not_sent = error_banner(
        messages::CANT_BE_HEARD,
        &format!("{host} didn't take the microphone: track refused."),
    );
    wait_for(cx, &not_sent);
    assert!(is_shown(cx, &call_section("hangout")));
    cx.executor().advance_clock(ERROR_SHOWS.saturating_mul(2));
    cx.run_until_parked();
    assert!(is_shown(cx, &not_sent));
    click(cx, &icon_button(messages::LEAVE_CALL));
    wait_until_gone(cx, &not_sent);
}

#[gpui::test]
fn a_key_that_missed_someone_names_them_for_five_seconds(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let tokens = ports.block_on(start_token_service());
    // Myra's device has no keys on the homeserver, so the call's key can't
    // be encrypted for it.
    let hangout = hangout_on(&tokens, &[device("@myra:example.org", 1_000)]).encrypted();
    let (cx, voice) = Voice::open_with(cx, &ports, hangout, tokens);
    // The banner names her as the lists do when the key misses her.
    open_loaf(cx);
    wait_for(cx, &list_row("Myra"));
    join_hangout(cx, &ports, &voice);

    let missed = error_banner(
        messages::NOT_EVERYONE_HEARS,
        &messages::keys_missed(&["Myra".to_owned()]),
    );
    wait_for(cx, &missed);
    assert!(
        is_shown(cx, &icon_button(messages::MUTE)),
        "the mute control is unchanged"
    );
    cx.executor()
        .advance_clock(ERROR_SHOWS.saturating_sub(Duration::from_millis(1)));
    cx.run_until_parked();
    assert!(is_shown(cx, &missed));
    wait_until_gone(cx, &missed);
}

#[gpui::test]
fn a_device_that_fell_back_names_both_for_five_seconds(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, voice) = Voice::open_joinable(cx, &ports);
    join_hangout(cx, &ports, &voice);

    ports.media.emit(
        "sfu.",
        MediaEvent::DeviceFellBack {
            direction: AudioDirection::Input,
            gone: "Yeti Nano".to_owned(),
            now: "MacBook Pro Microphone".to_owned(),
        },
    );
    let fell_back = banner("Yeti Nano disconnected", "Using MacBook Pro Microphone.");
    wait_for(cx, &fell_back);
    assert!(is_shown(cx, &icon_button(messages::MUTE)));
    cx.executor()
        .advance_clock(ERROR_SHOWS.saturating_sub(Duration::from_millis(1)));
    cx.run_until_parked();
    assert!(is_shown(cx, &fell_back));
    wait_until_gone(cx, &fell_back);
}

#[gpui::test]
fn a_chosen_device_back_says_it_is_in_use_again(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, voice) = Voice::open_joinable(cx, &ports);
    join_hangout(cx, &ports, &voice);

    ports.media.emit(
        "sfu.",
        MediaEvent::DeviceReturned {
            direction: AudioDirection::Input,
            device: "Yeti Nano".to_owned(),
        },
    );
    let returned = banner("Yeti Nano is back", "Using Yeti Nano.");
    wait_for(cx, &returned);
    wait_until_gone(cx, &returned);
}

#[gpui::test]
fn the_window_becoming_active_retries_the_microphone(cx: &mut TestAppContext) {
    let ports = Ports::new();
    ports.media.refuse_microphone(MicrophoneError::Refused);
    let (cx, voice) = Voice::open_joinable(cx, &ports);
    join_hangout(cx, &ports, &voice);
    wait_for(cx, &microphone_blocked());

    // Access is granted in System Settings, and the person comes back.
    cx.deactivate_window();
    ports.media.allow_microphone();
    cx.run_until_parked();
    assert!(is_shown(cx, &microphone_blocked()));
    cx.update(|window, _| window.activate_window());

    wait_until_gone(cx, &microphone_blocked());
    wait_until(cx, |_| ports.media.connections()[0].published == [false]);
    click(cx, &icon_button(messages::MUTE));
    wait_for(cx, &icon_button(messages::UNMUTE));
}
