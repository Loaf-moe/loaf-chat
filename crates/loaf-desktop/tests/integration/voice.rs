//! Voice channels: a call room is listed with the speaker and the people
//! in its call under it; opening it shows those people in the pane and
//! joins the call, and quitting leaves it.

use alloc::rc::Rc;
use core::cell::RefCell;

use gpui::{TestAppContext, VisualTestContext};
use loaf_core::fakes::FakeConnection;
use loaf_core::ports::media_engine::{MediaEnd, MediaEvent};
use loaf_core::test_support::{
    CallDevice, CallHomeserver, RoomListAnswer, SyncedEvent, SyncedRoom, TokenService, mount_call_backend,
    mount_hierarchy, mount_messages, start_token_service,
};
use loaf_desktop::{QUIT_KEYSTROKE, install_quit, messages};
use serde_json::{Value, json};

use crate::support::{
    Homeserver, Ports, bounds, click, is_shown, list_row, open_app, pane_header, person, sign_in, text, wait_for,
    wait_until,
};

/// The space the voice channels are in.
const LOAF: &str = "!loaf:example.org";
/// The joined voice channel in Loaf.
const HANGOUT: &str = "!hangout:example.org";
/// The voice room on Home.
const LOUNGE: &str = "!lounge:example.org";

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
    _server: Homeserver,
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
            _server: server,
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
