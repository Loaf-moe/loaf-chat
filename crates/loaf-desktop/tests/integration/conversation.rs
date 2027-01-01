//! A channel's messages: picking a row in the column shows that room's
//! messages beside it, and older ones load as its top comes into view.

use alloc::sync::Arc;
use core::cell::RefCell;
use core::iter::repeat_n;
use core::slice;
use core::time::Duration;
use std::io::Cursor;

use gpui::{
    Background, Bounds, Modifiers, MouseButton, Pixels, ScrollDelta, ScrollEvent, TestAppContext, VisualTestContext,
    point, px,
};
use image::codecs::gif::GifEncoder;
use loaf_core::ports::settings_store::SettingsStore as _;
use loaf_core::ports::web_pages::WebPageError;
use loaf_core::rooms::RoomId;
use loaf_core::session::{Account, Refusal, Unreachable};
use loaf_core::settings::{AppSettings, DevMode, LinkPreviews};
use loaf_core::test_support::{
    HeldResponse, MessagesAnswer, RoomListAnswer, SendAnswer, SyncedEvent, SyncedRoom, break_sends, break_timelines,
    mend_sends, mend_timelines, messages_answer, messages_requests, mount_event, mount_hierarchy, mount_messages,
    mount_room_state, mount_sends,
};
use loaf_core::timeline::{Date, Delivery, LoadError, MediaError, SendError, TimelineRow, Timestamp};
use loaf_desktop::ui::theme::Scheme;
use loaf_desktop::{Bridge, messages};
use serde_json::json;
use tokio::time::{sleep, timeout};
use url::Url;
use wiremock::matchers::{method, path_regex};
use wiremock::{Mock, Respond, ResponseTemplate};

use crate::support::{
    Homeserver, Ports, account, bounds, button, click, error, glyph_lines, icon_button, is_shown, matrix_error,
    open_app, real_text, sign_in, text, wait_for, wait_until, wait_until_gone,
};
use crate::voice::right_click;

/// The server name of the account the mock homeserver signs in.
const SERVER: &str = "example.org";
/// The channel most tests open.
const GENERAL: &str = "!general:example.org";
/// When a test's first event was sent.
const SENT: u64 = 1_797_000_000_000;

/// An `m.room.message` of `msgtype` from `@{sender}:example.org`.
fn said(id: &str, sender: &str, msgtype: &str, body: &str) -> SyncedEvent {
    SyncedEvent::message(id, &format!("@{sender}:example.org"), SENT, msgtype, body)
}

/// An `m.text` from `@{sender}:example.org`.
fn wrote(id: &str, sender: &str, body: &str) -> SyncedEvent {
    said(id, sender, "m.text", body)
}

/// The room `!{name}:example.org` named `name`, with Mika in it, holding
/// `events`.
fn room(name: &str, events: &[SyncedEvent]) -> SyncedRoom {
    SyncedRoom::room(&format!("!{name}:example.org"), name)
        .with_members(&[("@mika:example.org", "Mika"), ("@nameless:example.org", "  ")])
        .with_events(events)
}

/// The debug label of the pane's header for the room named `name`.
fn header(name: &str) -> String {
    format!("pane-header {name}")
}

/// The app open on Home, signed in to an account holding rooms and the
/// space Loaf.
struct Chat {
    /// What `general`'s `/messages` answers.
    older: MessagesAnswer,
    /// What sync answers.
    synced: RoomListAnswer,
    /// The account signed in.
    account: Account,
}

impl Chat {
    /// Signs in and waits for Home's rooms. Every room's `/messages` says
    /// the room starts with what sync sent, until a test changes
    /// `general`'s.
    fn open<'app>(
        cx: &'app mut TestAppContext,
        ports: &Ports,
        rooms: &[SyncedRoom],
    ) -> (&'app mut VisualTestContext, Self) {
        Self::open_before(cx, ports, rooms, async |_| {})
    }

    /// As [`Self::open`], mounting what `mount` mounts before signing in.
    fn open_before<'app>(
        cx: &'app mut TestAppContext,
        ports: &Ports,
        rooms: &[SyncedRoom],
        mount: impl AsyncFnOnce(&Homeserver),
    ) -> (&'app mut VisualTestContext, Self) {
        let mut synced = rooms.to_vec();
        synced.push(SyncedRoom::space("!loaf:example.org", "Loaf"));
        let (server, older, synced) = ports.block_on(async {
            let server = Homeserver::new().await;
            let total = u32::try_from(synced.len()).unwrap();
            let answer = server.mount_synced_account(&synced, total).await;
            mount_hierarchy(&server.mock, "!loaf:example.org", &[]).await;
            server.mount_display_name("Alice").await;
            mount(&server).await;
            let mut older = None;
            for room in rooms {
                let answer = mount_messages(&server.mock, room.id(), &[], None).await;
                if room.id() == GENERAL {
                    older = Some(answer);
                }
            }
            (server, older.unwrap(), answer)
        });
        let cx = open_app(cx, ports, server.address());
        let account = sign_in(cx, ports, &server);
        wait_for(cx, "rail-item Loaf");
        (cx, Self { older, synced, account })
    }
}

/// Holds `general`'s next `/messages` answer, `events` and `end` as the
/// token for the page before them, until the test releases it.
async fn hold_older(server: &Homeserver, events: &[SyncedEvent], end: Option<&str>) -> HeldResponse {
    let (held, responder) = HeldResponse::new(messages_answer(GENERAL, events, end));
    messages_requests(GENERAL)
        .respond_with(responder)
        .up_to_n_times(1)
        .with_priority(1)
        .mount(server.mock.server())
        .await;
    held
}

/// Forty messages reading `{words} 0` to `{words} 39`, sent a millisecond
/// apart from `sent`, each from another sender than the one before, so
/// every one has its name over it.
fn talk(words: &str, sent: u64) -> Vec<SyncedEvent> {
    (0_u64..40)
        .map(|number| {
            let sender = if number.is_multiple_of(2) { "mika" } else { "nameless" };
            SyncedEvent::message(
                &format!("${words}{number}"),
                &format!("@{sender}:example.org"),
                sent.saturating_add(number),
                "m.text",
                &format!("{words} {number}"),
            )
        })
        .collect()
}

/// Turns the wheel over `general`'s messages toward their top until they
/// show `label`; fails when they don't in time.
#[track_caller]
#[expect(clippy::arithmetic_side_effects, reason = "pixel positions are small")]
fn scroll_up_to(cx: &mut VisualTestContext, label: &str) {
    let header = bounds(cx, &header("general"));
    let position = point(header.center().x, header.bottom() + px(200.0));
    wait_until(cx, |cx| {
        cx.simulate_event(ScrollEvent {
            position,
            delta: ScrollDelta::Pixels(point(px(0.0), px(1000.0))),
            ..ScrollEvent::default()
        });
        cx.run_until_parked();
        is_shown(cx, label)
    });
}

/// Picks the row named `name` in the column.
fn pick(cx: &mut VisualTestContext, name: &str) {
    let row = format!("list-row {name}");
    wait_for(cx, &row);
    click(cx, &row);
}

#[gpui::test]
fn picking_a_channel_shows_its_messages(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let general = room(
        "general",
        &[wrote("$1", "mika", "morning"), wrote("$2", "mika", "anyone up?")],
    );
    let (cx, _chat) = Chat::open(cx, &ports, &[general]);

    pick(cx, "general");
    wait_for(cx, &text("anyone up?"));
    assert!(is_shown(cx, &header("general")));
    assert!(is_shown(cx, &text("morning")));
    assert!(is_shown(cx, &text("Mika")));
    assert!(!is_shown(cx, &text(messages::PICK_A_CONVERSATION)));
}

#[gpui::test]
fn opening_a_space_shows_the_prompt_again(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, _chat) = Chat::open(cx, &ports, &[room("general", &[wrote("$1", "mika", "morning")])]);
    pick(cx, "general");
    wait_for(cx, &text("morning"));

    click(cx, "rail-item Loaf");
    wait_for(cx, &text(messages::PICK_A_CHANNEL));
    assert!(!is_shown(cx, &header("general")));
    assert!(!is_shown(cx, &text("morning")));
}

#[gpui::test]
fn picking_a_direct_message_shows_its_messages(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let bob = SyncedRoom::room("!bob:example.org", "")
        .direct_with(&["@bob:example.org"])
        .with_heroes(&[("@bob:example.org", "Bob")])
        .with_members(&[("@bob:example.org", "Bob")])
        .with_events(&[wrote("$1", "bob", "lunch?")]);
    let (cx, _chat) = Chat::open(cx, &ports, &[room("general", &[]), bob]);

    pick(cx, "Bob");
    wait_for(cx, &text("lunch?"));
    assert!(is_shown(cx, &header("Bob")));
}

#[gpui::test]
fn a_room_with_no_messages_says_so(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, _chat) = Chat::open(cx, &ports, &[room("general", &[])]);

    pick(cx, "general");
    wait_for(cx, &text(messages::NO_MESSAGES_YET));
}

#[gpui::test]
fn a_room_that_is_loading_shows_the_loaf(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let mut held = None;
    let (cx, _chat) = Chat::open_before(cx, &ports, &[room("general", &[])], async |server| {
        held = Some(hold_older(server, &[], None).await);
    });

    pick(cx, "general");
    wait_for(cx, "loading-loaf");
    assert!(!is_shown(cx, &text(messages::NO_MESSAGES_YET)));

    held.unwrap().release();
    wait_for(cx, &text(messages::NO_MESSAGES_YET));
    assert!(!is_shown(cx, "loading-loaf"));
}

#[gpui::test]
fn an_older_page_that_fails_under_no_message_shows_why_and_recovers(cx: &mut TestAppContext) {
    let ports = Ports::new();
    // A reaction to a message the page doesn't hold has no row.
    let reaction = SyncedEvent::raw(json!({
        "type": "m.reaction",
        "event_id": "$2",
        "sender": "@mika:example.org",
        "origin_server_ts": SENT,
        "content": { "m.relates_to": { "rel_type": "m.annotation", "event_id": "$0", "key": "+1" } },
    }));
    let mut held = None;
    let (cx, chat) = Chat::open_before(cx, &ports, &[room("general", &[])], async |server| {
        held = Some(hold_older(server, &[reaction], Some("before the reaction")).await);
    });
    chat.older.refuse("M_FORBIDDEN", "You are not in this room");
    let refused = LoadError::Refused(Refusal {
        code: "M_FORBIDDEN".to_owned(),
        message: "You are not in this room".to_owned(),
    });
    let sentence = text(&messages::couldnt_load_older_messages(SERVER, &refused));

    pick(cx, "general");
    held.unwrap().release();
    wait_for(cx, &sentence);
    assert!(!is_shown(cx, "loading-loaf"));

    chat.older.set(&[wrote("$1", "mika", "morning")], None);
    wait_for(cx, &text("morning"));
    assert!(!is_shown(cx, &sentence));
}

#[gpui::test]
fn an_event_with_no_row_of_its_own_shows_its_json_under_its_day(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let poll = json!({
        "type": "moe.loaf.poll",
        "event_id": "$1",
        "sender": "@mika:example.org",
        "origin_server_ts": SENT,
        "content": { "question": "lunch?" },
    });
    let (cx, _chat) = Chat::open(cx, &ports, &[room("general", &[SyncedEvent::raw(poll.clone())])]);
    let day = Date::local(Timestamp::from_millis(SENT));
    let label = messages::near_day_label(day, Date::today()).map_or_else(|| messages::written_date(day), str::to_owned);

    pick(cx, "general");
    wait_for(cx, &text(&poll.to_string()));
    assert!(is_shown(cx, &text(&label)));
    assert!(is_shown(cx, &text("Mika")));
}

#[gpui::test]
fn a_page_that_fails_shows_why_and_recovers(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, chat) = Chat::open(cx, &ports, &[room("general", &[wrote("$2", "mika", "anyone up?")])]);
    chat.older.refuse("M_FORBIDDEN", "You are not in this room");
    let refused = LoadError::Refused(Refusal {
        code: "M_FORBIDDEN".to_owned(),
        message: "You are not in this room".to_owned(),
    });
    let sentence = text(&messages::couldnt_load_older_messages(SERVER, &refused));

    pick(cx, "general");
    wait_for(cx, &sentence);
    assert!(is_shown(cx, &text("anyone up?")));

    chat.older.set(&[wrote("$1", "mika", "morning")], None);
    wait_for(cx, &text("morning"));
    wait_until(cx, |cx| !is_shown(cx, &sentence));
}

#[gpui::test]
fn a_room_shorter_than_the_pane_loads_older_messages_once(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let general = room("general", &[wrote("$2", "mika", "anyone up?")]);
    let mut held = None;
    let (cx, chat) = Chat::open_before(cx, &ports, &[general], async |server| {
        held = Some(hold_older(server, &[wrote("$1", "mika", "morning")], None).await);
    });
    let held = held.unwrap();

    pick(cx, "general");
    wait_for(cx, &text(messages::LOADING_OLDER_MESSAGES));
    assert!(is_shown(cx, &text("anyone up?")));
    held.release();
    wait_for(cx, &text("morning"));
    wait_until(cx, |cx| !is_shown(cx, &text(messages::LOADING_OLDER_MESSAGES)));
    assert_eq!(chat.older.answered(), 0, "the held answer said the room starts there");
}

#[gpui::test]
fn a_page_that_arrives_is_not_followed_by_the_next_unasked(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let general = room("general", &talk("new", SENT));
    let mut held = None;
    let (cx, chat) = Chat::open_before(cx, &ports, &[general], async |server| {
        held = Some(hold_older(server, &talk("mid", SENT - 1000), Some("before mid")).await);
    });
    let held = held.unwrap();
    pick(cx, "general");
    wait_for(cx, &text("new 39"));

    scroll_up_to(cx, &text(messages::LOADING_OLDER_MESSAGES));
    chat.older.set(&talk("old", SENT - 2000), Some("before old"));
    held.release();
    wait_until(cx, |cx| !is_shown(cx, &text(messages::LOADING_OLDER_MESSAGES)));
    for _ in 0_u8..8 {
        ports.block_on(async { sleep(Duration::from_millis(50)).await });
        cx.run_until_parked();
    }
    assert_eq!(chat.older.answered(), 0, "the page left a pane of messages above");
}

#[gpui::test]
fn a_room_taller_than_the_pane_loads_page_after_page(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let general = room("general", &talk("new", SENT));
    let mut held = None;
    let (cx, chat) = Chat::open_before(cx, &ports, &[general], async |server| {
        held = Some(hold_older(server, &talk("mid", SENT - 1000), Some("before mid")).await);
    });
    let held = held.unwrap();
    pick(cx, "general");
    wait_for(cx, &text("new 39"));
    assert!(!is_shown(cx, &text(messages::LOADING_OLDER_MESSAGES)));

    scroll_up_to(cx, &text(messages::LOADING_OLDER_MESSAGES));
    chat.older.set(&talk("old", SENT - 2000), None);
    held.release();
    scroll_up_to(cx, &text("mid 0"));
    scroll_up_to(cx, &text("old 0"));
    assert_eq!(chat.older.answered(), 1, "one request per page");
}

#[gpui::test]
fn a_page_that_fails_shows_why_over_a_room_taller_than_the_pane(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, chat) = Chat::open(cx, &ports, &[room("general", &talk("new", SENT))]);
    chat.older.refuse("M_FORBIDDEN", "You are not in this room");
    let refused = LoadError::Refused(Refusal {
        code: "M_FORBIDDEN".to_owned(),
        message: "You are not in this room".to_owned(),
    });
    pick(cx, "general");
    wait_for(cx, &text("new 39"));

    scroll_up_to(cx, &text(&messages::couldnt_load_older_messages(SERVER, &refused)));
    assert!(is_shown(cx, &text("new 0")));

    chat.older.set(&talk("old", SENT - 1000), None);
    scroll_up_to(cx, &text("old 0"));
}

#[gpui::test]
fn switching_rooms_mid_load_shows_only_the_new_room(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let rooms = [
        room("general", &[wrote("$2", "mika", "anyone up?")]),
        room("kitchen", &[wrote("$9", "mika", "soup is on")]),
    ];
    let mut held = None;
    let (cx, _chat) = Chat::open_before(cx, &ports, &rooms, async |server| {
        held = Some(hold_older(server, &[wrote("$1", "mika", "morning")], None).await);
    });
    let held = held.unwrap();
    pick(cx, "general");
    wait_for(cx, &text(messages::LOADING_OLDER_MESSAGES));

    pick(cx, "kitchen");
    held.release();
    wait_for(cx, &text("soup is on"));
    assert!(is_shown(cx, &header("kitchen")));
    for gone in ["anyone up?", "morning"] {
        assert!(!is_shown(cx, &text(gone)), "{gone}");
    }
}

#[gpui::test]
fn a_sender_without_a_name_shows_their_local_part(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, _chat) = Chat::open(cx, &ports, &[room("general", &[wrote("$1", "nameless", "hello")])]);

    pick(cx, "general");
    wait_for(cx, &text("hello"));
    assert!(is_shown(cx, &text("nameless")));
}

#[gpui::test]
fn an_emote_reads_name_then_action(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, _chat) = Chat::open(
        cx,
        &ports,
        &[room("general", &[said("$1", "mika", "m.emote", "waves")])],
    );

    pick(cx, "general");
    wait_for(cx, &emote_line("$1", "Mika", "waves"));
}

#[gpui::test]
fn a_room_renamed_while_open_shows_its_new_name(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let events = [wrote("$1", "mika", "morning")];
    let (cx, chat) = Chat::open(cx, &ports, &[room("general", &events)]);
    pick(cx, "general");
    wait_for(cx, &text("morning"));

    let renamed = SyncedRoom::room(GENERAL, "lounge").with_events(&events);
    chat.synced
        .set(&[renamed, SyncedRoom::space("!loaf:example.org", "Loaf")], 2);
    wait_for(cx, &header("lounge"));
    assert!(is_shown(cx, &text("morning")));
    assert!(!is_shown(cx, &header("general")));
}

#[gpui::test]
#[expect(clippy::arithmetic_side_effects, reason = "pixel positions are small")]
fn older_messages_load_before_the_top_is_reached(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let general = room("general", &talk("new", SENT));
    let mut held = None;
    let (cx, _chat) = Chat::open_before(cx, &ports, &[general], async |server| {
        held = Some(hold_older(server, &talk("old", SENT - 1000), None).await);
    });
    let held = held.unwrap();
    pick(cx, "general");
    wait_for(cx, &text("new 39"));

    // Each turn of the wheel is a fraction of the pane, and the page is
    // asked for with the first message still above it.
    let header = bounds(cx, &header("general"));
    let position = point(header.center().x, header.bottom() + px(200.0));
    wait_until(cx, |cx| {
        cx.simulate_event(ScrollEvent {
            position,
            delta: ScrollDelta::Pixels(point(px(0.0), px(50.0))),
            ..ScrollEvent::default()
        });
        cx.run_until_parked();
        ports
            .block_on(async { timeout(Duration::from_millis(200), held.wait_for_request()).await })
            .is_ok()
    });
    assert!(!is_shown(cx, &text("new 0")), "the first message is above the pane");
}

#[gpui::test]
fn a_room_that_cant_open_shows_why_and_recovers(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, chat) = Chat::open(cx, &ports, &[room("general", &[wrote("$1", "mika", "morning")])]);
    ports.block_on(break_timelines(&chat.account)).unwrap();
    let failed = LoadError::Sdk {
        message: "the store holds loaf.test.fail_timelines".to_owned(),
    };
    let sentence = text(&messages::couldnt_load_messages(SERVER, &failed));

    pick(cx, "general");
    wait_for(cx, &sentence);
    assert!(is_shown(cx, &header("general")));
    assert!(!is_shown(cx, &text("morning")));

    ports.block_on(mend_timelines(&chat.account)).unwrap();
    wait_for(cx, &text("morning"));
    assert!(!is_shown(cx, &sentence));
}

#[gpui::test]
fn a_page_holding_no_message_is_followed_by_the_next(cx: &mut TestAppContext) {
    let ports = Ports::new();
    // A reaction to a message the page doesn't hold has no row.
    let reaction = SyncedEvent::raw(json!({
        "type": "m.reaction",
        "event_id": "$2",
        "sender": "@mika:example.org",
        "origin_server_ts": SENT,
        "content": { "m.relates_to": { "rel_type": "m.annotation", "event_id": "$0", "key": "+1" } },
    }));
    let mut held = None;
    let (cx, chat) = Chat::open_before(cx, &ports, &[room("general", &[])], async |server| {
        held = Some(hold_older(server, &[reaction], Some("before the reaction")).await);
    });
    chat.older.set(&[wrote("$1", "mika", "morning")], None);

    pick(cx, "general");
    held.unwrap().release();
    wait_for(cx, &text("morning"));
}

/// `general` open with Mika's "morning" in it, what the server answers
/// a message sent into it, and the chat.
fn open_general<'app>(cx: &'app mut TestAppContext, ports: &Ports) -> (&'app mut VisualTestContext, SendAnswer, Chat) {
    let sends = RefCell::new(None);
    let general = room("general", &[wrote("$1", "mika", "morning")]);
    let (cx, chat) = Chat::open_before(cx, ports, &[general, room("kitchen", &[])], async |server| {
        *sends.borrow_mut() = Some(mount_sends(&server.mock, GENERAL, "$sent").await);
    });
    pick(cx, "general");
    wait_for(cx, &text("morning"));
    (cx, sends.into_inner().unwrap(), chat)
}

/// The debug label of the message box holding `typed`.
fn box_holding(typed: &str) -> String {
    format!("message box: {typed}")
}

/// Types `words` into the message box.
fn type_message(cx: &mut VisualTestContext, words: &str) {
    click(cx, "message box");
    cx.simulate_input(words);
}

/// The sentence a failed message shows when the server refused it.
fn refused_sentence() -> String {
    messages::couldnt_send(
        SERVER,
        &SendError::Refused(Refusal {
            code: "M_FORBIDDEN".to_owned(),
            message: "You can't post here".to_owned(),
        }),
    )
}

#[gpui::test]
fn typing_and_pressing_enter_sends_the_message(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, sends, _chat) = open_general(cx, &ports);

    type_message(cx, "hello");
    cx.simulate_keystrokes("enter");

    wait_for(cx, &text("hello"));
    wait_until(cx, |_| sends.bodies() == ["hello"]);
    assert!(is_shown(cx, &box_holding("")));
}

#[gpui::test]
fn the_send_button_sends_the_message(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, sends, _chat) = open_general(cx, &ports);

    type_message(cx, "hello");
    click(cx, &icon_button(messages::SEND));

    wait_until(cx, |_| sends.bodies() == ["hello"]);
    assert!(is_shown(cx, &box_holding("")));
}

#[gpui::test]
fn shift_enter_adds_a_line(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, sends, _chat) = open_general(cx, &ports);

    type_message(cx, "one");
    cx.simulate_keystrokes("shift-enter");
    cx.simulate_input("two");
    cx.run_until_parked();

    assert!(is_shown(cx, &box_holding("one\ntwo")));
    assert!(sends.bodies().is_empty(), "{:?}", sends.bodies());
}

#[gpui::test]
fn enter_on_an_empty_box_sends_nothing(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, sends, _chat) = open_general(cx, &ports);

    click(cx, "message box");
    cx.simulate_keystrokes("enter");
    ports.block_on(async { sleep(Duration::from_millis(300)).await });
    cx.run_until_parked();

    assert!(sends.bodies().is_empty(), "{:?}", sends.bodies());
    assert!(is_shown(cx, &text("morning")));
}

#[gpui::test]
fn a_refused_message_says_why_and_try_again_sends_it(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, sends, _chat) = open_general(cx, &ports);
    sends.refuse("M_FORBIDDEN", "You can't post here");

    type_message(cx, "hello");
    cx.simulate_keystrokes("enter");
    wait_for(cx, &text(&refused_sentence()));
    assert!(is_shown(cx, &text("hello")));

    sends.accept("$sent");
    click(cx, &button(messages::TRY_AGAIN));

    wait_until(cx, |_| sends.bodies() == ["hello", "hello"]);
    wait_until(cx, |cx| !is_shown(cx, &text(&refused_sentence())));
    assert!(is_shown(cx, &text("hello")));
}

#[gpui::test]
fn deleting_a_refused_message_takes_its_row_away(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, sends, _chat) = open_general(cx, &ports);
    sends.refuse("M_FORBIDDEN", "You can't post here");

    type_message(cx, "hello");
    cx.simulate_keystrokes("enter");
    wait_for(cx, &text(&refused_sentence()));

    click(cx, &button(messages::DELETE));

    wait_until(cx, |cx| !is_shown(cx, &text("hello")));
    assert_eq!(sends.bodies(), ["hello"]);
    assert!(is_shown(cx, &text("morning")));
}

#[gpui::test]
fn a_draft_is_kept_per_room(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, sends, _chat) = open_general(cx, &ports);
    type_message(cx, "half a thought");

    pick(cx, "kitchen");
    wait_for(cx, &header("kitchen"));
    wait_for(cx, &box_holding(""));

    pick(cx, "general");
    wait_for(cx, &box_holding("half a thought"));
    cx.simulate_input(", finished");
    cx.run_until_parked();
    assert!(is_shown(cx, &box_holding("half a thought, finished")));
    assert!(sends.bodies().is_empty(), "{:?}", sends.bodies());
}

#[gpui::test]
fn a_message_the_queue_cant_store_stays_in_the_box_with_why(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, sends, chat) = open_general(cx, &ports);
    ports.block_on(break_sends(&chat.account)).unwrap();

    type_message(cx, "hello");
    cx.simulate_keystrokes("enter");

    wait_for(cx, &error(&messages::couldnt_queue(STORE_REFUSED)));
    assert!(is_shown(cx, &box_holding("hello")));
    assert!(sends.bodies().is_empty(), "{:?}", sends.bodies());
}

/// What the box says under it when the test store refuses the queue.
const STORE_REFUSED: &str = "the store holds loaf.test.fail_sends";

#[gpui::test]
fn the_reason_under_the_box_goes_at_the_next_send(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, sends, chat) = open_general(cx, &ports);
    ports.block_on(break_sends(&chat.account)).unwrap();
    type_message(cx, "hello");
    cx.simulate_keystrokes("enter");
    wait_for(cx, &error(&messages::couldnt_queue(STORE_REFUSED)));

    ports.block_on(mend_sends(&chat.account)).unwrap();
    cx.simulate_keystrokes("enter");

    wait_until(cx, |_| sends.bodies() == ["hello"]);
    wait_until(cx, |cx| !is_shown(cx, &error(&messages::couldnt_queue(STORE_REFUSED))));
    assert!(is_shown(cx, &box_holding("")));
}

#[gpui::test]
fn a_failed_message_the_store_wont_delete_or_send_again_says_why(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, sends, chat) = open_general(cx, &ports);
    sends.refuse("M_FORBIDDEN", "You can't post here");
    type_message(cx, "hello");
    cx.simulate_keystrokes("enter");
    wait_for(cx, &text(&refused_sentence()));
    ports.block_on(break_sends(&chat.account)).unwrap();

    click(cx, &button(messages::DELETE));
    wait_for(cx, &error(&messages::couldnt_delete(STORE_REFUSED)));
    assert!(is_shown(cx, &text("hello")));

    click(cx, &button(messages::TRY_AGAIN));
    wait_for(cx, &error(&messages::couldnt_queue(STORE_REFUSED)));
    assert_eq!(sends.bodies(), ["hello"]);
}

#[gpui::test]
fn a_message_sent_in_a_room_still_opening_goes_once_it_opens(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let sends = RefCell::new(None);
    let general = room("general", &[wrote("$1", "mika", "morning")]);
    let (cx, chat) = Chat::open_before(cx, &ports, &[general], async |server| {
        *sends.borrow_mut() = Some(mount_sends(&server.mock, GENERAL, "$sent").await);
    });
    let sends = sends.into_inner().unwrap();
    ports.block_on(break_timelines(&chat.account)).unwrap();
    pick(cx, "general");
    wait_for(cx, &header("general"));

    type_message(cx, "hello");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert!(is_shown(cx, &box_holding("")));
    assert!(sends.bodies().is_empty(), "{:?}", sends.bodies());

    ports.block_on(mend_timelines(&chat.account)).unwrap();

    wait_for(cx, &text("hello"));
    wait_until(cx, |_| sends.bodies() == ["hello"]);
}

/// What the sender gave as image.png's blurred preview.
const BLURHASH: &str = "U09?g@Q7000ytlIUt7%M0Jr@?HxaNGIUbH%M";

/// Mika's image.png, four pixels by two, as message `$1`.
fn image_message() -> SyncedEvent {
    SyncedEvent::raw(json!({
        "type": "m.room.message",
        "event_id": "$1",
        "sender": "@mika:example.org",
        "origin_server_ts": SENT,
        "content": {
            "msgtype": "m.image",
            "body": "image.png",
            "url": "mxc://example.org/picture",
            "info": { "w": 4_u32, "h": 2_u32, "mimetype": "image/png", "xyz.amorgan.blurhash": BLURHASH },
        },
    }))
}

/// A PNG four pixels by two.
fn png() -> Vec<u8> {
    let mut png = Vec::new();
    image::RgbaImage::new(4, 2)
        .write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png)
        .unwrap();
    png
}

/// The answer of a server that has the PNG.
fn png_answer() -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_raw(png(), "image/png")
}

/// Has `server` answer requests for image.png's `kind`, `thumbnail` or
/// `download`, with `answer`.
async fn mount_image(server: &Homeserver, kind: &str, answer: impl Respond + 'static) {
    Mock::given(method("GET"))
        .and(path_regex(format!(
            "^/_matrix/client/v1/media/{kind}/example.org/picture$"
        )))
        .respond_with(answer)
        .mount(server.mock.server())
        .await;
}

/// Message `$1`'s image in the conversation, in `state`.
fn picture(state: &str) -> String {
    format!("picture $1 {state}")
}

/// Message `$1`'s image over the window, in `state`.
fn full_picture(state: &str) -> String {
    format!("picture $1 full {state}")
}

/// Opens `general`, holding image.png, with its preview as `thumbnail`
/// answers and its whole file as `download` does, and waits for the
/// preview to show.
fn open_image<'app>(
    cx: &'app mut TestAppContext,
    ports: &Ports,
    download: ResponseTemplate,
) -> &'app mut VisualTestContext {
    let (cx, _chat) = Chat::open_before(cx, ports, &[room("general", &[image_message()])], async |server| {
        mount_image(server, "thumbnail", png_answer()).await;
        mount_image(server, "download", download).await;
    });
    pick(cx, "general");
    wait_for(cx, &picture("shown"));
    cx
}

#[gpui::test]
fn an_image_shows_its_blurred_preview_until_it_arrives(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let mut held = None;
    let (cx, _chat) = Chat::open_before(cx, &ports, &[room("general", &[image_message()])], async |server| {
        let (preview, responder) = HeldResponse::new(png_answer());
        mount_image(server, "thumbnail", responder).await;
        held = Some(preview);
    });

    pick(cx, "general");
    wait_for(cx, &picture("loading"));
    held.unwrap().release();
    wait_for(cx, &picture("shown"));
}

#[gpui::test]
fn an_image_the_server_doesnt_have_says_why(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, _chat) = Chat::open_before(cx, &ports, &[room("general", &[image_message()])], async |server| {
        let missing = matrix_error(404, "M_NOT_FOUND", json!({ "error": "Not found" }));
        mount_image(server, "thumbnail", missing).await;
    });
    let refused = MediaError::Refused(Refusal {
        code: "M_NOT_FOUND".to_owned(),
        message: "Not found".to_owned(),
    });

    pick(cx, "general");
    wait_for(cx, &text(&messages::image_not_loaded("image.png", SERVER, &refused)));
    assert!(is_shown(cx, &picture("failed")));
}

#[gpui::test]
fn an_image_whose_bytes_arent_an_image_says_so(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, _chat) = Chat::open_before(cx, &ports, &[room("general", &[image_message()])], async |server| {
        mount_image(
            server,
            "thumbnail",
            ResponseTemplate::new(200).set_body_raw("not an image", "image/png"),
        )
        .await;
    });

    pick(cx, "general");
    wait_for(cx, &text(&messages::image_undrawable("image.png")));
}

#[gpui::test]
fn a_click_shows_an_image_full_size_until_escape(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let cx = open_image(cx, &ports, png_answer());

    click(cx, &picture("shown"));
    wait_for(cx, &full_picture("shown"));
    cx.simulate_keystrokes("escape");
    wait_until_gone(cx, "lightbox $1");
}

#[gpui::test]
fn a_click_on_the_backdrop_closes_an_image_shown_full_size(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let cx = open_image(cx, &ports, png_answer());

    click(cx, &picture("shown"));
    wait_for(cx, &full_picture("shown"));
    // The backdrop's corner, away from the image in its middle.
    let corner = bounds(cx, "lightbox $1").origin;
    cx.simulate_click(corner, Modifiers::none());
    wait_until_gone(cx, "lightbox $1");
}

#[gpui::test]
fn an_image_whose_whole_file_doesnt_come_says_why_over_the_window(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let cx = open_image(cx, &ports, ResponseTemplate::new(502));

    click(cx, &picture("shown"));
    wait_for(cx, &full_picture("failed"));
    let unreachable = MediaError::CouldntReach(Unreachable::Status { code: 502 });
    assert!(is_shown(
        cx,
        &text(&messages::image_not_loaded("image.png", SERVER, &unreachable))
    ));
}

#[gpui::test]
fn a_click_on_an_image_shown_full_size_keeps_it_shown(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let cx = open_image(cx, &ports, png_answer());

    click(cx, &picture("shown"));
    wait_for(cx, &full_picture("shown"));
    click(cx, &full_picture("shown"));
    cx.run_until_parked();
    assert!(is_shown(cx, "lightbox $1"));
}

/// Opens `general`, holding image.gif, whose whole file is a GIF of two
/// frames, and waits for it to show.
fn open_gif<'app>(cx: &'app mut TestAppContext, ports: &Ports) -> &'app mut VisualTestContext {
    let gif_message = SyncedEvent::raw(json!({
        "type": "m.room.message",
        "event_id": "$1",
        "sender": "@mika:example.org",
        "origin_server_ts": SENT,
        "content": {
            "msgtype": "m.image",
            "body": "image.gif",
            "url": "mxc://example.org/picture",
            "info": { "w": 4_u32, "h": 2_u32, "mimetype": "image/gif" },
        },
    }));
    let mut gif = Vec::new();
    let frame = image::Frame::from_parts(
        image::RgbaImage::new(4, 2),
        0,
        0,
        image::Delay::from_numer_denom_ms(100, 1),
    );
    let frames = repeat_n(frame, 2);
    GifEncoder::new(&mut gif).encode_frames(frames).unwrap();
    let (cx, _chat) = Chat::open_before(cx, ports, &[room("general", &[gif_message])], async |server| {
        mount_image(
            server,
            "download",
            ResponseTemplate::new(200).set_body_raw(gif, "image/gif"),
        )
        .await;
    });

    pick(cx, "general");
    wait_for(cx, &picture("shown"));
    cx
}

#[gpui::test]
fn a_gif_shows_from_its_whole_file(cx: &mut TestAppContext) {
    let ports = Ports::new();
    open_gif(cx, &ports);
}

#[gpui::test]
fn a_gif_opens_full_size_at_once_as_it_already_holds_its_whole_file(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let cx = open_gif(cx, &ports);

    click(cx, &picture("shown"));
    cx.run_until_parked();

    assert!(is_shown(cx, &full_picture("shown")));
}

/// Tenor's page for a dog, as posted alone.
const DOG_PAGE: &str = "https://tenor.com/view/stagger-dog";
/// The dog's GIF, which the page offers.
const DOG_GIF: &str = "https://media1.tenor.com/m/x/dog.gif";

/// A GIF of two frames, 4×2.
fn gif() -> Vec<u8> {
    let mut gif = Vec::new();
    let frame = image::Frame::from_parts(
        image::RgbaImage::new(4, 2),
        0,
        0,
        image::Delay::from_numer_denom_ms(100, 1),
    );
    GifEncoder::new(&mut gif).encode_frames(repeat_n(frame, 2)).unwrap();
    gif
}

/// Mika's `moe.loaf.gif` of the GIF at `link`, as message `$1`.
fn loaf_gif_message(link: &str) -> SyncedEvent {
    SyncedEvent::raw(json!({
        "type": "m.room.message",
        "event_id": "$1",
        "sender": "@mika:example.org",
        "origin_server_ts": SENT,
        "content": {
            "msgtype": "moe.loaf.gif",
            "body": link,
            "url": link,
            "info": { "w": 4_u32, "h": 2_u32, "mimetype": "image/gif" },
        },
    }))
}

#[gpui::test]
fn a_loaf_gif_shows_from_its_link(cx: &mut TestAppContext) {
    const LINK: &str = "https://gifs.example.org/api/gif/media/dog/full";
    let ports = Ports::new();
    ports.web_pages.put_image(&Url::parse(LINK).unwrap(), &gif());
    let (cx, _chat) = Chat::open(cx, &ports, &[room("general", &[loaf_gif_message(LINK)])]);

    pick(cx, "general");

    wait_for(cx, &picture("shown"));
}

#[gpui::test]
fn a_loaf_gif_from_another_host_says_why(cx: &mut TestAppContext) {
    const LINK: &str = "https://gifs.example.com/dog.gif";
    let ports = Ports::new();
    let (cx, _chat) = Chat::open(cx, &ports, &[room("general", &[loaf_gif_message(LINK)])]);
    let outside = MediaError::OutsideServer {
        host: "gifs.example.com".to_owned(),
        server: "example.org".to_owned(),
    };

    pick(cx, "general");

    wait_for(cx, &text(&messages::image_not_loaded(LINK, SERVER, &outside)));
    assert!(is_shown(cx, &picture("failed")));
    assert_eq!(ports.web_pages.fetches(), 0);
}

/// Puts tenor's dog page, and its GIF, on `ports`' web.
fn put_up_the_dog(ports: &Ports) {
    let page = Url::parse(DOG_PAGE).unwrap();
    ports.web_pages.put_page(
        &page,
        &format!(r#"<head><meta property="og:image" content="{DOG_GIF}"></head>"#),
    );
    ports.web_pages.put_image(&Url::parse(DOG_GIF).unwrap(), &gif());
}

/// Opens `general`, holding a message that is only the dog's link.
fn open_link<'app>(cx: &'app mut TestAppContext, ports: &Ports) -> &'app mut VisualTestContext {
    let (cx, _chat) = Chat::open_before(
        cx,
        ports,
        &[room("general", &[wrote("$1", "mika", DOG_PAGE)])],
        async |_| {},
    );
    pick(cx, "general");
    cx
}

#[gpui::test]
fn a_link_only_message_shows_the_gif_its_page_offers(cx: &mut TestAppContext) {
    let ports = Ports::new();
    put_up_the_dog(&ports);

    let cx = open_link(cx, &ports);

    wait_for(cx, &picture("shown"));
}

#[gpui::test]
fn a_gif_sites_gif_shows_under_its_link(cx: &mut TestAppContext) {
    let ports = Ports::new();
    put_up_the_dog(&ports);

    let cx = open_link(cx, &ports);

    wait_for(cx, &picture("shown"));
    assert!(is_shown(cx, &rich_text("$1")));
}

/// A link whose site the server previews.
const BREAD: &str = "https://loaf.moe/bread";

/// Opens `general`, holding a message that is only `link`, the server
/// answering for its preview with `preview`.
fn open_previewed<'app>(
    cx: &'app mut TestAppContext,
    ports: &Ports,
    link: &str,
    preview: ResponseTemplate,
) -> &'app mut VisualTestContext {
    let (cx, _chat) = Chat::open_before(
        cx,
        ports,
        &[room("general", &[wrote("$1", "mika", link)])],
        async move |server| {
            Mock::given(method("GET"))
                .and(path_regex("/preview_url$"))
                .respond_with(preview)
                .mount(server.mock.server())
                .await;
            Mock::given(method("GET"))
                .and(path_regex("/(thumbnail|download)/example.org/bread$"))
                .respond_with(ResponseTemplate::new(200).set_body_bytes(gif()))
                .mount(server.mock.server())
                .await;
        },
    );
    pick(cx, "general");
    cx
}

#[gpui::test]
fn a_link_the_server_previews_shows_its_card_under_it(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let preview = ResponseTemplate::new(200).set_body_json(json!({
        "og:site_name": "Loaf",
        "og:title": "Bread",
        "og:description": "All about bread.",
        "og:image": "mxc://example.org/bread",
        "og:image:width": 64_u32,
        "og:image:height": 48_u32,
    }));

    let cx = open_previewed(cx, &ports, BREAD, preview);

    wait_for(cx, &picture("shown"));
    assert!(is_shown(cx, &rich_text("$1")));
    for words in ["Loaf", "Bread", "All about bread."] {
        assert!(is_shown(cx, &text(words)), "{words}");
    }
}

#[gpui::test]
fn a_link_with_no_preview_shows_only_its_link(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let refused = ResponseTemplate::new(403).set_body_json(json!({ "errcode": "M_UNKNOWN", "error": "blocked" }));

    let cx = open_previewed(cx, &ports, "https://www.youtube.com/watch?v=BKKlHmMZJmQ", refused);

    wait_for(cx, &rich_text("$1"));
    cx.run_until_parked();
    assert!(!is_shown(cx, "link-card $1"));
    assert!(!is_shown(cx, &picture("shown")));
    assert_eq!(ports.web_pages.fetches(), 0);
}

#[gpui::test]
fn a_click_shows_a_links_gif_full_size(cx: &mut TestAppContext) {
    let ports = Ports::new();
    put_up_the_dog(&ports);
    let cx = open_link(cx, &ports);
    wait_for(cx, &picture("shown"));

    click(cx, &picture("shown"));
    cx.run_until_parked();

    assert!(is_shown(cx, &full_picture("shown")));
}

#[gpui::test]
fn a_gif_sites_page_that_cant_be_fetched_shows_only_its_link(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let refused = WebPageError::Refused {
        host: "tenor.com".to_owned(),
        status: 404,
    };
    ports.web_pages.fail(&Url::parse(DOG_PAGE).unwrap(), refused);

    let cx = open_link(cx, &ports);

    wait_until(cx, |_| ports.web_pages.fetches() == 1);
    cx.run_until_parked();
    assert!(is_shown(cx, &rich_text("$1")));
    assert!(!is_shown(cx, &picture("loading")));
}

#[gpui::test]
fn with_link_previews_off_a_link_shows_its_words_and_nothing_is_fetched(cx: &mut TestAppContext) {
    let ports = Ports::new();
    put_up_the_dog(&ports);
    ports
        .block_on(ports.settings.write(&AppSettings {
            link_previews: Some(LinkPreviews::Off),
            ..AppSettings::default()
        }))
        .unwrap();

    let cx = open_link(cx, &ports);

    wait_for(cx, &rich_text("$1"));
    assert_eq!(ports.web_pages.fetches(), 0);
}

#[gpui::test]
#[expect(clippy::arithmetic_side_effects, reason = "pixel positions are small")]
fn a_click_on_a_link_that_isnt_previewed_opens_it(cx: &mut TestAppContext) {
    let ports = Ports::new();
    put_up_the_dog(&ports);
    ports
        .block_on(ports.settings.write(&AppSettings {
            link_previews: Some(LinkPreviews::Off),
            ..AppSettings::default()
        }))
        .unwrap();
    let cx = open_link(cx, &ports);
    wait_for(cx, &rich_text("$1"));
    let shown = bounds(cx, &rich_text("$1"));

    cx.simulate_click(point(shown.origin.x + px(8.0), shown.center().y), Modifiers::none());

    assert_eq!(cx.opened_url().as_deref(), Some(DOG_PAGE));
}

/// Flips the link previews switch on the settings page, and leaves it.
fn flip_link_previews(cx: &mut VisualTestContext) {
    cx.simulate_keystrokes(loaf_desktop::SETTINGS_KEYSTROKE);
    wait_for(cx, "switch link-previews track");
    click(cx, "switch link-previews track");
    cx.run_until_parked();
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
}

#[gpui::test]
fn switching_link_previews_off_shows_an_open_rooms_links_as_words(cx: &mut TestAppContext) {
    let ports = Ports::new();
    put_up_the_dog(&ports);
    let cx = open_link(cx, &ports);
    wait_for(cx, &picture("shown"));

    flip_link_previews(cx);

    wait_for(cx, &rich_text("$1"));
    assert!(!is_shown(cx, &picture("shown")));
}

#[gpui::test]
fn switching_link_previews_on_previews_an_open_rooms_links(cx: &mut TestAppContext) {
    let ports = Ports::new();
    put_up_the_dog(&ports);
    ports
        .block_on(ports.settings.write(&AppSettings {
            link_previews: Some(LinkPreviews::Off),
            ..AppSettings::default()
        }))
        .unwrap();
    let cx = open_link(cx, &ports);
    wait_for(cx, &rich_text("$1"));

    flip_link_previews(cx);

    wait_for(cx, &picture("shown"));
}

#[gpui::test]
fn a_gif_that_doesnt_draw_shows_only_its_link(cx: &mut TestAppContext) {
    let ports = Ports::new();
    put_up_the_dog(&ports);
    ports.web_pages.put_image(&Url::parse(DOG_GIF).unwrap(), b"not a gif");

    let cx = open_link(cx, &ports);

    wait_until(cx, |_| ports.web_pages.fetches() == 2);
    cx.run_until_parked();
    assert!(is_shown(cx, &rich_text("$1")));
    assert!(!is_shown(cx, &picture("loading")));
}

#[gpui::test]
fn a_link_shows_its_words_while_its_page_loads(cx: &mut TestAppContext) {
    let ports = Ports::new();
    put_up_the_dog(&ports);
    let _held = ports.web_pages.hold(&Url::parse(DOG_PAGE).unwrap());

    let cx = open_link(cx, &ports);

    wait_for(cx, &rich_text("$1"));
    assert!(!is_shown(cx, &picture("loading")));
}

#[gpui::test]
fn a_links_gif_loads_in_a_box_at_the_size_its_page_gives(cx: &mut TestAppContext) {
    let ports = Ports::new();
    ports.web_pages.put_page(
        &Url::parse(DOG_PAGE).unwrap(),
        &format!(
            r#"<head><meta property="og:image" content="{DOG_GIF}">
            <meta property="og:image:width" content="200"><meta property="og:image:height" content="100"></head>"#
        ),
    );
    ports.web_pages.put_image(&Url::parse(DOG_GIF).unwrap(), &gif());
    let held = ports.web_pages.hold(&Url::parse(DOG_GIF).unwrap());
    let cx = open_link(cx, &ports);

    wait_for(cx, &picture("loading"));
    let size = bounds(cx, &picture("loading")).size;
    held.release();

    assert_eq!((size.width, size.height), (px(200.0), px(100.0)));
    wait_for(cx, &picture("shown"));
}

#[gpui::test]
fn a_link_whose_page_gives_no_size_shows_its_words_until_its_gif_arrives(cx: &mut TestAppContext) {
    let ports = Ports::new();
    put_up_the_dog(&ports);
    let held = ports.web_pages.hold(&Url::parse(DOG_GIF).unwrap());
    let cx = open_link(cx, &ports);

    wait_until(cx, |_| ports.web_pages.fetches() == 2);
    let waiting = is_shown(cx, &rich_text("$1")) && !is_shown(cx, &picture("loading"));
    held.release();

    assert!(waiting);
    wait_for(cx, &picture("shown"));
}

/// The menu row that shows a message's source.
fn view_source() -> String {
    format!("menu-row {}", messages::VIEW_SOURCE)
}

/// Opens `general`, holding Mika's "morning", with dev mode `on` or off.
fn open_morning<'app>(cx: &'app mut TestAppContext, ports: &Ports, on: bool) -> &'app mut VisualTestContext {
    ports
        .block_on(ports.settings.write(&AppSettings {
            dev_mode: Some(if on { DevMode::On } else { DevMode::Off }),
            ..AppSettings::default()
        }))
        .unwrap();
    let (cx, _chat) = Chat::open(cx, ports, &[room("general", &[wrote("$1", "mika", "morning")])]);
    pick(cx, "general");
    wait_for(cx, &text("morning"));
    cx
}

/// The source of `general`'s first message, as the core gives it.
fn morning_source(cx: &mut VisualTestContext, ports: &Ports) -> String {
    let timeline = account(cx)
        .rooms()
        .timeline(&RoomId::try_from(GENERAL).unwrap())
        .unwrap()
        .unwrap();
    let first_sent = || {
        timeline.rows().rows().iter().find_map(|row| match row {
            TimelineRow::Message(message) => match &message.delivery {
                Delivery::Sent(id) => Some(id.clone()),
                Delivery::Sending(_) | Delivery::Failed(_, _) => None,
            },
            TimelineRow::Day(_) | TimelineRow::Emote(_) => None,
        })
    };
    wait_until(cx, |_| first_sent().is_some());
    let id = first_sent().unwrap();
    ports.block_on(timeline.source(&id)).unwrap().original
}

#[gpui::test]
fn with_dev_mode_off_a_messages_menu_offers_a_reply_and_no_source(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let cx = open_morning(cx, &ports, false);

    right_click(cx, &text("morning"));

    wait_for(cx, &menu_reply());
    assert!(!is_shown(cx, &view_source()));
}

#[gpui::test]
fn with_dev_mode_on_a_right_click_on_a_message_offers_its_source(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let cx = open_morning(cx, &ports, true);

    right_click(cx, &text("morning"));

    wait_for(cx, &view_source());
}

#[gpui::test]
fn switching_dev_mode_on_offers_an_open_rooms_message_menus(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let cx = open_morning(cx, &ports, false);
    let settings = cx.read(|cx| Arc::clone(cx.global::<Bridge>().core().settings()));
    ports.block_on(settings.set_dev_mode(DevMode::On)).unwrap();
    cx.run_until_parked();

    right_click(cx, &text("morning"));

    wait_for(cx, &view_source());
}

#[gpui::test]
fn viewing_a_messages_source_shows_its_event(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let cx = open_morning(cx, &ports, true);
    right_click(cx, &text("morning"));
    wait_for(cx, &view_source());

    click(cx, &view_source());

    let source = morning_source(cx, &ports);
    wait_for(cx, &text(&source));
    assert!(!is_shown(cx, &view_source()));
}

#[gpui::test]
fn escape_closes_a_messages_source(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let cx = open_morning(cx, &ports, true);
    right_click(cx, &text("morning"));
    wait_for(cx, &view_source());
    click(cx, &view_source());
    let source = morning_source(cx, &ports);
    wait_for(cx, &text(&source));

    cx.simulate_keystrokes("escape");

    wait_until_gone(cx, &text(&source));
}

#[gpui::test]
fn a_click_on_a_messages_source_keeps_it_open(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let cx = open_morning(cx, &ports, true);
    right_click(cx, &text("morning"));
    wait_for(cx, &view_source());
    click(cx, &view_source());
    let source = morning_source(cx, &ports);
    wait_for(cx, &text(&source));

    click(cx, &text(&source));

    assert!(is_shown(cx, &text(&source)));
}

/// Opens the source of `general`'s "morning", and returns it as the core
/// gives it once it shows.
fn show_morning_source(cx: &mut VisualTestContext, ports: &Ports) -> String {
    right_click(cx, &text("morning"));
    wait_for(cx, &view_source());
    click(cx, &view_source());
    let source = morning_source(cx, ports);
    wait_for(cx, &text(&source));
    source
}

#[gpui::test]
fn the_close_button_closes_a_messages_source(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let cx = open_morning(cx, &ports, true);
    let source = show_morning_source(cx, &ports);

    click(cx, &icon_button(messages::CLOSE));

    wait_until_gone(cx, &text(&source));
}

#[gpui::test]
fn copying_a_messages_source_puts_its_event_on_the_clipboard(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let cx = open_morning(cx, &ports, true);
    let source = show_morning_source(cx, &ports);

    click(cx, &icon_button(messages::COPY_SOURCE));

    let copied = cx.read_from_clipboard().and_then(|item| item.text());
    assert_eq!(copied, Some(source));
}

#[gpui::test]
fn a_copied_source_says_so(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let cx = open_morning(cx, &ports, true);
    show_morning_source(cx, &ports);

    click(cx, &icon_button(messages::COPY_SOURCE));

    wait_for(cx, &icon_button(messages::COPIED));
    assert!(!is_shown(cx, &icon_button(messages::COPY_SOURCE)));
}

#[gpui::test]
fn a_source_shown_again_offers_to_copy_again(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let cx = open_morning(cx, &ports, true);
    let source = show_morning_source(cx, &ports);
    click(cx, &icon_button(messages::COPY_SOURCE));
    wait_for(cx, &icon_button(messages::COPIED));
    cx.simulate_keystrokes("escape");
    wait_until_gone(cx, &text(&source));

    show_morning_source(cx, &ports);

    assert!(is_shown(cx, &icon_button(messages::COPY_SOURCE)));
}

/// Mika's notice `id`, as `html` with `body` as its plain words.
fn formatted(id: &str, html: &str, body: &str) -> SyncedEvent {
    SyncedEvent::raw(json!({
        "type": "m.room.message",
        "event_id": id,
        "sender": "@mika:example.org",
        "origin_server_ts": SENT,
        "content": {
            "msgtype": "m.notice",
            "body": body,
            "format": "org.matrix.custom.html",
            "formatted_body": html,
        },
    }))
}

/// How the formatted text of message `id` is named.
fn rich_text(id: &str) -> String {
    format!("rich-text {id}")
}

/// The debug label of Mika's emote `id`, her name shown as `name`,
/// reading `action`.
fn emote_line(id: &str, name: &str, action: &str) -> String {
    format!(
        r#"rich-text {id}: <span data-name><a href="https://matrix.to/#/@mika:example.org">{name}</a></span> {action}"#
    )
}

#[gpui::test]
fn a_formatted_message_shows_its_formatted_text(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let embed = formatted(
        "$1",
        "<blockquote><p><strong>bread</strong> is up</p></blockquote>",
        "| **bread** is up",
    );
    let (cx, _chat) = Chat::open(cx, &ports, &[room("general", &[embed])]);

    pick(cx, "general");

    wait_for(cx, &rich_text("$1"));
    assert!(!is_shown(cx, &text("| **bread** is up")));
}

#[gpui::test]
#[expect(clippy::arithmetic_side_effects, reason = "pixel positions are small")]
fn a_click_on_a_formatted_messages_link_opens_it(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let link = formatted("$1", r#"<a href="https://loaf.moe/">loaf</a>"#, "loaf");
    let (cx, _chat) = Chat::open(cx, &ports, &[room("general", &[link])]);
    pick(cx, "general");
    wait_for(cx, &rich_text("$1"));
    let shown = bounds(cx, &rich_text("$1"));

    cx.simulate_click(point(shown.origin.x + px(8.0), shown.center().y), Modifiers::none());

    assert_eq!(cx.opened_url().as_deref(), Some("https://loaf.moe/"));
}

#[gpui::test]
#[expect(clippy::arithmetic_side_effects, reason = "pixel positions are small")]
fn a_click_on_a_link_in_plain_words_opens_it(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let link = wrote("$1", "mika", "https://loaf.moe/ is up");
    let (cx, _chat) = Chat::open(cx, &ports, &[room("general", &[link])]);
    pick(cx, "general");
    wait_for(cx, &rich_text("$1"));
    let shown = bounds(cx, &rich_text("$1"));

    cx.simulate_click(point(shown.origin.x + px(8.0), shown.center().y), Modifiers::none());

    assert_eq!(cx.opened_url().as_deref(), Some("https://loaf.moe/"));
}

#[gpui::test]
fn a_formatted_link_only_message_still_shows_its_pages_gif(cx: &mut TestAppContext) {
    let ports = Ports::new();
    put_up_the_dog(&ports);
    let link = SyncedEvent::raw(json!({
        "type": "m.room.message",
        "event_id": "$1",
        "sender": "@mika:example.org",
        "origin_server_ts": SENT,
        "content": {
            "msgtype": "m.text",
            "body": DOG_PAGE,
            "format": "org.matrix.custom.html",
            "formatted_body": format!(r#"<a href="{DOG_PAGE}">{DOG_PAGE}</a>"#),
        },
    }));
    let (cx, _chat) = Chat::open(cx, &ports, &[room("general", &[link])]);

    pick(cx, "general");

    wait_for(cx, &picture("shown"));
}

/// The blocks covering spoilers in message `id`'s formatted text, left to
/// right, in window pixels.
#[expect(clippy::float_arithmetic, reason = "scaled pixels back to window pixels")]
fn covers(cx: &mut VisualTestContext, id: &str) -> Vec<Bounds<Pixels>> {
    let shown = bounds(cx, &rich_text(id));
    let mut covers: Vec<Bounds<Pixels>> = cx.update(|window, cx| {
        let cover = Background::from(cx.global::<Scheme>().ink_muted);
        let scale = window.scale_factor();
        window
            .painted_quads()
            .into_iter()
            .filter(|quad| quad.background == cover)
            .map(|quad| {
                let drawn = quad.bounds;
                Bounds::new(
                    point(px(drawn.origin.x.0 / scale), px(drawn.origin.y.0 / scale)),
                    gpui::size(px(drawn.size.width.0 / scale), px(drawn.size.height.0 / scale)),
                )
            })
            .filter(|cover| shown.contains(&cover.center()))
            .collect()
    });
    covers.sort_by(|one, other| one.origin.x.as_f32().total_cmp(&other.origin.x.as_f32()));
    covers
}

#[gpui::test]
fn a_spoiler_is_covered(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let spoiler = formatted(
        "$1",
        "it was <span data-mx-spoiler>the butler</span>",
        "it was the butler",
    );
    let (cx, _chat) = Chat::open(cx, &ports, &[room("general", &[spoiler])]);

    pick(cx, "general");
    wait_for(cx, &rich_text("$1"));

    assert_eq!(covers(cx, "$1").len(), 1);
}

#[gpui::test]
fn a_click_on_a_spoiler_reveals_it(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let spoiler = formatted(
        "$1",
        "it was <span data-mx-spoiler>the butler</span>",
        "it was the butler",
    );
    let (cx, _chat) = Chat::open(cx, &ports, &[room("general", &[spoiler])]);
    pick(cx, "general");
    wait_for(cx, &rich_text("$1"));
    let cover = covers(cx, "$1")[0];

    cx.simulate_click(cover.center(), Modifiers::none());
    cx.run_until_parked();

    assert_eq!(covers(cx, "$1"), []);
    assert_eq!(cx.opened_url(), None);
}

#[gpui::test]
fn revealing_one_spoiler_leaves_the_next_covered(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let spoilers = formatted(
        "$1",
        "<span data-mx-spoiler>the butler</span> and <span data-mx-spoiler>the cook</span>",
        "the butler and the cook",
    );
    let (cx, _chat) = Chat::open(cx, &ports, &[room("general", &[spoilers])]);
    pick(cx, "general");
    wait_for(cx, &rich_text("$1"));
    let [first, second] = covers(cx, "$1")[..] else {
        panic!("two covers");
    };

    cx.simulate_click(first.center(), Modifiers::none());
    cx.run_until_parked();

    let left = covers(cx, "$1");
    assert_eq!(left.len(), 1);
    assert!(
        left[0].origin.x >= first.right(),
        "{left:?} after {first:?}, {second:?}"
    );
}

#[gpui::test]
fn a_revealed_spoiler_stays_revealed_after_another_room(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let spoiler = formatted(
        "$1",
        "it was <span data-mx-spoiler>the butler</span>",
        "it was the butler",
    );
    let (cx, _chat) = Chat::open(cx, &ports, &[room("general", &[spoiler]), room("random", &[])]);
    pick(cx, "general");
    wait_for(cx, &rich_text("$1"));
    let cover = covers(cx, "$1")[0];
    cx.simulate_click(cover.center(), Modifiers::none());
    cx.run_until_parked();

    pick(cx, "random");
    wait_until_gone(cx, &rich_text("$1"));
    pick(cx, "general");
    wait_for(cx, &rich_text("$1"));

    assert_eq!(covers(cx, "$1"), []);
}

#[gpui::test]
fn an_edit_covers_a_revealed_spoiler_again(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let spoiler = formatted(
        "$1",
        "it was <span data-mx-spoiler>the butler</span>",
        "it was the butler",
    );
    let (cx, chat) = Chat::open(cx, &ports, &[room("general", slice::from_ref(&spoiler))]);
    pick(cx, "general");
    wait_for(cx, &rich_text("$1"));
    let cover = covers(cx, "$1")[0];
    cx.simulate_click(cover.center(), Modifiers::none());
    cx.run_until_parked();
    assert_eq!(covers(cx, "$1"), []);
    let edit = SyncedEvent::raw(json!({
        "type": "m.room.message",
        "event_id": "$2",
        "sender": "@mika:example.org",
        "origin_server_ts": SENT + 1,
        "content": {
            "msgtype": "m.notice",
            "body": "* it was the cook",
            "m.new_content": {
                "msgtype": "m.notice",
                "body": "it was the cook",
                "format": "org.matrix.custom.html",
                "formatted_body": "it was <span data-mx-spoiler>the cook</span>",
            },
            "m.relates_to": {"rel_type": "m.replace", "event_id": "$1"},
        },
    }));

    chat.synced.set(
        &[
            room("general", &[spoiler, edit]),
            SyncedRoom::space("!loaf:example.org", "Loaf"),
        ],
        2,
    );

    wait_until(cx, |cx| covers(cx, "$1").len() == 1);
}

/// Mika's emote `id`, as `html` with `body` as its plain words.
fn formatted_emote(id: &str, html: &str, body: &str) -> SyncedEvent {
    SyncedEvent::raw(json!({
        "type": "m.room.message",
        "event_id": id,
        "sender": "@mika:example.org",
        "origin_server_ts": SENT,
        "content": {
            "msgtype": "m.emote",
            "body": body,
            "format": "org.matrix.custom.html",
            "formatted_body": html,
        },
    }))
}

#[gpui::test]
fn a_formatted_emote_shows_its_formatted_text(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let emote = formatted_emote("$1", "waves <strong>hard</strong>", "waves **hard**");
    let (cx, _chat) = Chat::open(cx, &ports, &[room("general", &[emote])]);

    pick(cx, "general");

    wait_for(cx, &rich_text("$1"));
    assert!(!is_shown(cx, &text("Mika waves **hard**")));
}

#[gpui::test]
fn a_revealed_spoiler_in_an_emote_stays_revealed_when_the_sender_is_renamed(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let events = [
        formatted_emote("$1", "waves <span data-mx-spoiler>hard</span>", "waves hard"),
        said("$2", "mika", "m.emote", "naps"),
    ];
    let (cx, chat) = Chat::open(cx, &ports, &[room("general", &events)]);
    pick(cx, "general");
    wait_for(cx, &rich_text("$1"));
    let cover = covers(cx, "$1")[0];
    cx.simulate_click(cover.center(), Modifiers::none());
    cx.run_until_parked();

    let renamed = SyncedRoom::room(GENERAL, "general")
        .with_members(&[("@mika:example.org", "Miko")])
        .with_events(&events);
    chat.synced
        .set(&[renamed, SyncedRoom::space("!loaf:example.org", "Loaf")], 2);
    wait_for(cx, &emote_line("$2", "Miko", "naps"));

    assert_eq!(covers(cx, "$1"), []);
}

#[test]
fn a_formatted_emotes_name_and_action_paint_on_one_line() {
    let mut cx = real_text();
    let ports = Ports::new();
    let emote = formatted_emote("$1", "waves <strong>hard</strong>", "waves **hard**");
    let (cx, _chat) = Chat::open(&mut cx, &ports, &[room("general", &[emote])]);
    pick(cx, "general");
    wait_for(cx, &rich_text("$1"));

    let shown = bounds(cx, &rich_text("$1"));
    let lines = glyph_lines(cx, shown);

    assert_eq!(lines.iter().map(Vec::len).collect::<Vec<_>>(), ["Mikawaveshard".len()]);
}

#[test]
fn a_formatted_emote_paints_in_a_plain_emotes_type() {
    let mut cx = real_text();
    let ports = Ports::new();
    let plain = said("$1", "mika", "m.emote", "waves");
    let formatted = formatted_emote("$2", "waves <strong>hard</strong>", "waves **hard**");
    let (cx, _chat) = Chat::open(&mut cx, &ports, &[room("general", &[plain, formatted])]);
    pick(cx, "general");
    wait_for(cx, &rich_text("$2"));
    let plain = bounds(cx, &rich_text("$1"));
    let formatted = bounds(cx, &rich_text("$2"));

    let sizes = |lines: Vec<Vec<Bounds<Pixels>>>| -> Vec<_> {
        lines[0]
            .iter()
            .take("Mikawaves".len())
            .map(|glyph| glyph.size)
            .collect()
    };
    let (plain, formatted) = (sizes(glyph_lines(cx, plain)), sizes(glyph_lines(cx, formatted)));

    assert_eq!(plain.len(), "Mikawaves".len());
    for (plain, formatted) in plain.iter().zip(&formatted) {
        assert!(
            (plain.width - formatted.width).abs() <= px(1.0) && (plain.height - formatted.height).abs() <= px(1.0),
            "{plain:?} plain, {formatted:?} formatted"
        );
    }
}

#[test]
fn a_long_formatted_emote_wraps_back_under_the_name() {
    let mut cx = real_text();
    let ports = Ports::new();
    let action = "waves <strong>hard</strong> at everyone in the room, then keeps on waving for quite a while longer \
                  than anyone expected, until the whole channel is waving back at once";
    let emote = formatted_emote("$1", action, "waves hard at everyone");
    let (cx, _chat) = Chat::open(&mut cx, &ports, &[room("general", &[emote])]);
    pick(cx, "general");
    wait_for(cx, &rich_text("$1"));

    let action = bounds(cx, &rich_text("$1"));
    let row = Bounds::new(
        point(px(0.0), action.origin.y),
        gpui::size(px(f32::MAX), action.size.height),
    );
    let lines = glyph_lines(cx, row);

    assert!(lines.len() > 1, "the emote wraps: {lines:?}");
    let (name, wrapped) = (lines[0][0].center().x, lines[1][0].center().x);
    assert!(
        (wrapped - name).abs() < px(4.0),
        "line 2 starts at {wrapped:?}, the name at {name:?}"
    );
}

#[gpui::test]
fn a_click_on_an_emotes_spoiler_reveals_it(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let emote = formatted_emote("$1", "waves <span data-mx-spoiler>hard</span>", "waves hard");
    let (cx, _chat) = Chat::open(cx, &ports, &[room("general", &[emote])]);
    pick(cx, "general");
    wait_for(cx, &rich_text("$1"));
    let cover = covers(cx, "$1")[0];

    cx.simulate_click(cover.center(), Modifiers::none());
    cx.run_until_parked();

    assert_eq!(covers(cx, "$1"), []);
}

#[gpui::test]
fn with_dev_mode_on_a_right_click_on_formatted_text_offers_its_source(cx: &mut TestAppContext) {
    let ports = Ports::new();
    ports
        .block_on(ports.settings.write(&AppSettings {
            dev_mode: Some(DevMode::On),
            ..AppSettings::default()
        }))
        .unwrap();
    let embed = formatted(
        "$1",
        "<blockquote><p><strong>bread</strong> is up</p></blockquote>",
        "| **bread** is up",
    );
    let (cx, _chat) = Chat::open(cx, &ports, &[room("general", &[embed])]);
    pick(cx, "general");
    wait_for(cx, &rich_text("$1"));

    right_click(cx, &rich_text("$1"));

    wait_for(cx, &view_source());
}

/// OOYE's bridge from `general` to a Discord channel.
fn ooye_bridge() -> SyncedEvent {
    SyncedEvent::raw(json!({
        "type": "uk.half-shot.bridge",
        "state_key": "moe.cadence.ooye://discord/1/1",
        "event_id": "$bridge",
        "sender": "@_ooye_bot:example.org",
        "origin_server_ts": SENT,
        "content": {
            "bridgebot": "@_ooye_bot:example.org",
            "protocol": { "id": "discord", "displayname": "Discord" },
        },
    }))
}

/// Opens `general`, bridged to Discord by OOYE, holding `events`.
fn open_bridged<'app>(
    cx: &'app mut TestAppContext,
    ports: &Ports,
    events: &[SyncedEvent],
) -> &'app mut VisualTestContext {
    let (cx, _chat) = Chat::open_before(cx, ports, &[room("general", events)], async |server| {
        mount_room_state(&server.mock, GENERAL, &[ooye_bridge()]).await;
    });
    pick(cx, "general");
    cx
}

/// How the Discord mark on message `id` is named.
fn discord_mark(id: &str) -> String {
    format!("message-network {id} discord")
}

#[gpui::test]
fn a_message_from_discord_carries_the_discord_mark(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let cx = open_bridged(cx, &ports, &[said("$1", "_ooye_juno", "m.text", "from discord")]);

    wait_for(cx, &discord_mark("$1"));
}

#[gpui::test]
fn a_message_from_matrix_in_a_bridged_room_carries_no_mark(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let events = [
        said("$1", "_ooye_juno", "m.text", "from discord"),
        said("$2", "mika", "m.text", "from matrix"),
    ];
    let cx = open_bridged(cx, &ports, &events);

    wait_for(cx, &discord_mark("$1"));
    assert!(!is_shown(cx, &discord_mark("$2")));
}

#[gpui::test]
fn an_action_from_discord_carries_the_discord_mark(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let cx = open_bridged(cx, &ports, &[said("$1", "_ooye_juno", "m.emote", "waves")]);

    wait_for(cx, &discord_mark("$1"));
}

/// `user` joined to `general` as `name`, renamed from `before` when given.
fn member(id: &str, user: &str, name: &str, before: Option<&str>) -> SyncedEvent {
    let mut event = json!({
        "type": "m.room.member",
        "event_id": id,
        "sender": user,
        "state_key": user,
        "origin_server_ts": SENT,
        "content": { "membership": "join", "displayname": name },
    });
    if let Some(before) = before {
        event["unsigned"] = json!({ "prev_content": { "membership": "join", "displayname": before } });
    }
    SyncedEvent::raw(event)
}

/// A notice asking `user`, mentioned by a link.
fn asking(id: &str, user: &str, more: &str) -> SyncedEvent {
    formatted(
        id,
        &format!(r#"{more}ask <a href="https://matrix.to/#/{user}">them</a>"#),
        &format!("{more}ask them"),
    )
}

#[test]
fn a_mention_paints_an_accent_pill_with_the_name_its_person_goes_by() {
    let mut cx = real_text();
    let ports = Ports::new();
    let events = [asking("$1", "@juno:example.org", "")];
    let (cx, _chat) = Chat::open_before(&mut cx, &ports, &[room("general", &events)], async |server| {
        mount_room_state(
            &server.mock,
            GENERAL,
            &[member("$0", "@juno:example.org", "Juno Park", None)],
        )
        .await;
    });
    pick(cx, "general");
    wait_for(cx, &rich_text("$1"));
    let shown = bounds(cx, &rich_text("$1"));

    let (pills, inked) = cx.update(|window, cx| {
        let scheme = *cx.global::<Scheme>();
        let scale = window.scale_factor();
        let inside = |drawn: Bounds<gpui::ScaledPixels>| {
            let drawn = Bounds::new(
                point(px(drawn.origin.x.0 / scale), px(drawn.origin.y.0 / scale)),
                gpui::size(px(drawn.size.width.0 / scale), px(drawn.size.height.0 / scale)),
            );
            shown.contains(&drawn.center()).then_some(drawn)
        };
        let mut pills: Vec<Bounds<Pixels>> = window
            .painted_quads()
            .into_iter()
            .filter(|quad| quad.background == Background::from(scheme.accent_soft))
            .filter_map(|quad| inside(quad.bounds))
            .collect();
        pills.dedup();
        let inked: Vec<Bounds<Pixels>> = window
            .painted_sprites()
            .into_iter()
            .filter(|sprite| sprite.color == scheme.accent_strong)
            .filter_map(|sprite| inside(sprite.bounds))
            .collect();
        (pills, inked)
    });

    assert_eq!(pills.len(), 1, "{pills:?}");
    assert_eq!(inked.len(), "@JunoPark".len());
    assert!(inked.iter().all(|glyph| pills[0].contains(&glyph.center())));
}

#[gpui::test]
fn a_revealed_spoiler_stays_revealed_when_someone_its_message_mentions_is_renamed(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let events = [
        asking("$1", "@mika:example.org", "<span data-mx-spoiler>twist</span> "),
        said("$2", "mika", "m.emote", "naps"),
    ];
    let (cx, chat) = Chat::open(cx, &ports, &[room("general", &events)]);
    pick(cx, "general");
    wait_for(cx, &rich_text("$1"));
    let cover = covers(cx, "$1")[0];
    cx.simulate_click(cover.center(), Modifiers::none());
    cx.run_until_parked();

    let renamed = SyncedRoom::room(GENERAL, "general")
        .with_members(&[("@mika:example.org", "Miko")])
        .with_events(&[
            events[0].clone(),
            events[1].clone(),
            member("$3", "@mika:example.org", "Miko", Some("Mika")),
        ]);
    chat.synced
        .set(&[renamed, SyncedRoom::space("!loaf:example.org", "Loaf")], 2);
    wait_for(cx, &emote_line("$2", "Miko", "naps"));

    assert_eq!(covers(cx, "$1"), []);
}

/// [`room`], with the account, Alice, among its members, which the SDK
/// needs to tell what mentions her.
fn room_with_you(name: &str, events: &[SyncedEvent]) -> SyncedRoom {
    SyncedRoom::room(&format!("!{name}:example.org"), name)
        .with_members(&[("@mika:example.org", "Mika"), ("@alice:example.org", "Alice")])
        .with_events(events)
}

/// A message of `msgtype` from Mika whose `m.mentions` names `user`.
fn naming(id: &str, msgtype: &str, user: &str) -> SyncedEvent {
    SyncedEvent::raw(json!({
        "type": "m.room.message",
        "event_id": id,
        "sender": "@mika:example.org",
        "origin_server_ts": SENT,
        "content": { "msgtype": msgtype, "body": format!("hey {id}"), "m.mentions": { "user_ids": [user] } },
    }))
}

/// The boxes the window last painted in `color` whose centre lies in
/// `within`, each once.
#[expect(clippy::float_arithmetic, reason = "scaled pixels back to window pixels")]
fn fills(cx: &mut VisualTestContext, color: gpui::Hsla, within: Bounds<Pixels>) -> Vec<Bounds<Pixels>> {
    let mut fills: Vec<Bounds<Pixels>> = cx.update(|window, _| {
        let scale = window.scale_factor();
        window
            .painted_quads()
            .into_iter()
            .filter(|quad| quad.background == Background::from(color))
            .map(|quad| {
                let drawn = quad.bounds;
                Bounds::new(
                    point(px(drawn.origin.x.0 / scale), px(drawn.origin.y.0 / scale)),
                    gpui::size(px(drawn.size.width.0 / scale), px(drawn.size.height.0 / scale)),
                )
            })
            .filter(|fill| within.contains(&fill.center()))
            .collect()
    });
    fills.dedup();
    fills
}

#[gpui::test]
fn a_message_that_mentions_you_stands_out(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let events = [
        naming("$1", "m.text", "@alice:example.org"),
        naming("$2", "m.text", "@juno:example.org"),
    ];
    let (cx, _chat) = Chat::open(cx, &ports, &[room_with_you("general", &events)]);
    pick(cx, "general");
    wait_for(cx, &text("hey $2"));
    let scheme = cx.update(|_, cx| *cx.global::<Scheme>());
    let (mentioning, other) = (bounds(cx, "message-row $1"), bounds(cx, "message-row $2"));

    let tint = fills(cx, scheme.accent_soft, mentioning);
    let bar = fills(cx, scheme.accent, mentioning);
    let (text_mentioning, text_other) = (bounds(cx, &text("hey $1")), bounds(cx, &text("hey $2")));

    assert_eq!(tint, [mentioning]);
    assert_eq!(bar.len(), 1, "{bar:?}");
    assert_eq!(bar[0].origin.x, mentioning.origin.x);
    assert_eq!(bar[0].size.height, mentioning.size.height);
    assert_eq!(fills(cx, scheme.accent_soft, other), []);
    assert_eq!(fills(cx, scheme.accent, other), []);
    assert_eq!(text_mentioning.origin.x, text_other.origin.x, "the words stay in line");
}

#[gpui::test]
fn an_emote_that_mentions_you_stands_out(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let events = [naming("$1", "m.emote", "@alice:example.org")];
    let (cx, _chat) = Chat::open(cx, &ports, &[room_with_you("general", &events)]);
    pick(cx, "general");
    wait_for(cx, &emote_line("$1", "Mika", "hey $1"));
    let scheme = cx.update(|_, cx| *cx.global::<Scheme>());
    let row = bounds(cx, "emote-row $1");

    assert_eq!(fills(cx, scheme.accent_soft, row), [row]);
}

#[test]
fn a_mention_of_you_paints_an_accent_pill() {
    let mut cx = real_text();
    let ports = Ports::new();
    let events = [asking("$1", "@alice:example.org", "")];
    let (cx, _chat) = Chat::open(&mut cx, &ports, &[room_with_you("general", &events)]);
    pick(cx, "general");
    wait_for(cx, &rich_text("$1"));
    let scheme = cx.update(|_, cx| *cx.global::<Scheme>());
    let shown = bounds(cx, &rich_text("$1"));

    let pills = fills(cx, scheme.accent, shown);
    let inked: Vec<Bounds<Pixels>> = cx.update(|window, _| {
        let scale = window.scale_factor();
        window
            .painted_sprites()
            .into_iter()
            .filter(|sprite| sprite.color == scheme.on_accent)
            .map(|sprite| {
                let drawn = sprite.bounds;
                Bounds::new(
                    point(px(drawn.origin.x.0 / scale), px(drawn.origin.y.0 / scale)),
                    gpui::size(px(drawn.size.width.0 / scale), px(drawn.size.height.0 / scale)),
                )
            })
            .filter(|glyph| shown.contains(&glyph.center()))
            .collect()
    });

    assert_eq!(pills.len(), 1, "{pills:?}");
    assert_eq!(inked.len(), "@them".len());
    assert!(inked.iter().all(|glyph| pills[0].contains(&glyph.center())));
}

/// The debug label of the suggested row reading `words`.
fn suggested(words: &str) -> String {
    format!("menu-row {words}")
}

#[gpui::test]
fn typing_an_at_suggests_the_people_it_leads_to(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, _sends, _chat) = open_general(cx, &ports);

    type_message(cx, "hi @mi");

    wait_for(cx, &suggested("Mika"));
    assert!(!is_shown(cx, &suggested("@nameless:example.org")));
}

#[gpui::test]
fn enter_takes_the_highlighted_person_without_sending(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, sends, _chat) = open_general(cx, &ports);
    type_message(cx, "hi @mi");
    wait_for(cx, &suggested("Mika"));

    cx.simulate_keystrokes("down enter");

    wait_for(cx, &box_holding("hi @Mika "));
    assert!(!is_shown(cx, &suggested("Mika")));
    cx.run_until_parked();
    assert_eq!(sends.bodies(), Vec::<String>::new());
}

#[gpui::test]
fn a_click_takes_a_suggested_person(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, _sends, _chat) = open_general(cx, &ports);
    type_message(cx, "@");
    wait_for(cx, &suggested("Mika"));

    click(cx, &suggested("Mika"));

    wait_for(cx, &box_holding("@Mika "));
}

#[gpui::test]
fn escape_puts_the_suggestions_away(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, _sends, _chat) = open_general(cx, &ports);
    type_message(cx, "@mi");
    wait_for(cx, &suggested("Mika"));

    cx.simulate_keystrokes("escape");

    wait_until(cx, |cx| !is_shown(cx, &suggested("Mika")));
    assert!(is_shown(cx, &box_holding("@mi")));
}

#[gpui::test]
fn a_typed_name_after_an_at_goes_as_a_mention(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, sends, _chat) = open_general(cx, &ports);

    type_message(cx, "hi @Mika");
    cx.simulate_keystrokes("escape enter");

    wait_until(cx, |_| sends.contents().len() == 1);
    let sent = &sends.contents()[0];
    assert_eq!(
        sent["formatted_body"],
        r#"hi <a href="https://matrix.to/#/@mika:example.org">@Mika</a>"#
    );
    assert_eq!(sent["m.mentions"], json!({ "user_ids": ["@mika:example.org"] }));
}

#[gpui::test]
fn suggestions_put_away_come_back_with_another_at(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, _sends, _chat) = open_general(cx, &ports);
    type_message(cx, "@mi");
    wait_for(cx, &suggested("Mika"));
    cx.simulate_keystrokes("escape");
    wait_until(cx, |cx| !is_shown(cx, &suggested("Mika")));

    cx.simulate_keystrokes("backspace backspace backspace");
    cx.simulate_input("@m");

    wait_for(cx, &suggested("Mika"));
}

#[gpui::test]
fn a_click_on_a_senders_name_mentions_them(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, _sends, _chat) = open_general(cx, &ports);

    click(cx, &text("Mika"));

    wait_for(cx, &box_holding("@Mika "));
}

#[gpui::test]
fn a_click_on_a_senders_avatar_mentions_them(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, _sends, _chat) = open_general(cx, &ports);

    click(cx, "message-avatar $1");

    wait_for(cx, &box_holding("@Mika "));
}

#[gpui::test]
fn a_mention_goes_after_what_is_typed_with_a_space(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, _sends, _chat) = open_general(cx, &ports);
    type_message(cx, "hi");

    click(cx, &text("Mika"));

    wait_for(cx, &box_holding("hi @Mika "));
}

#[gpui::test]
#[expect(clippy::arithmetic_side_effects, reason = "window positions are small")]
fn dragging_across_a_senders_name_mentions_nobody(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, _sends, _chat) = open_general(cx, &ports);
    let name = bounds(cx, &text("Mika"));
    let (from, to) = (
        point(name.left() + px(1.0), name.center().y),
        point(name.right() - px(1.0), name.center().y),
    );

    cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_move(to, Some(MouseButton::Left), Modifiers::none());
    cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();

    assert!(is_shown(cx, &box_holding("")));
}

#[test]
fn a_click_on_a_mention_mentions_its_person() {
    let mut cx = real_text();
    let ports = Ports::new();
    let events = [asking("$1", "@mika:example.org", "")];
    let (cx, _chat) = Chat::open(&mut cx, &ports, &[room("general", &events)]);
    pick(cx, "general");
    wait_for(cx, &rich_text("$1"));
    let scheme = cx.update(|_, cx| *cx.global::<Scheme>());
    let shown = bounds(cx, &rich_text("$1"));
    let pill = fills(cx, scheme.accent_soft, shown)[0];

    cx.simulate_click(pill.center(), Modifiers::none());

    wait_for(cx, &box_holding("@Mika "));
}

#[test]
fn a_click_on_the_name_in_an_emote_mentions_its_sender() {
    let mut cx = real_text();
    let ports = Ports::new();
    let events = [said("$1", "mika", "m.emote", "waves")];
    let (cx, _chat) = Chat::open(&mut cx, &ports, &[room("general", &events)]);
    pick(cx, "general");
    wait_for(cx, &rich_text("$1"));
    let shown = bounds(cx, &rich_text("$1"));
    let first = glyph_lines(cx, shown)[0][0];

    cx.simulate_click(first.center(), Modifiers::none());

    wait_for(cx, &box_holding("@Mika "));
}

#[test]
fn a_click_on_a_mention_of_you_mentions_you() {
    let mut cx = real_text();
    let ports = Ports::new();
    let sends = RefCell::new(None);
    let general = room_with_you("general", &[asking("$1", "@alice:example.org", "")]);
    let (cx, _chat) = Chat::open_before(&mut cx, &ports, &[general], async |server| {
        *sends.borrow_mut() = Some(mount_sends(&server.mock, GENERAL, "$sent").await);
        mount_room_state(
            &server.mock,
            GENERAL,
            &[member("$0", "@alice:example.org", "Alice", None)],
        )
        .await;
    });
    let sends = sends.into_inner().unwrap();
    pick(cx, "general");
    wait_for(cx, &rich_text("$1"));
    let scheme = cx.update(|_, cx| *cx.global::<Scheme>());
    let shown = bounds(cx, &rich_text("$1"));
    let pill = fills(cx, scheme.accent, shown)[0];

    cx.simulate_click(pill.center(), Modifiers::none());
    wait_for(cx, &box_holding("@Alice "));
    cx.simulate_keystrokes("enter");

    wait_until(cx, |_| sends.contents().len() == 1);
    assert_eq!(
        sends.contents()[0]["m.mentions"],
        json!({ "user_ids": ["@alice:example.org"] })
    );
}

/// Mika's text `body`, replying to `to`.
fn replying(id: &str, to: &str, body: &str) -> SyncedEvent {
    SyncedEvent::raw(json!({
        "type": "m.room.message",
        "event_id": id,
        "sender": "@mika:example.org",
        "origin_server_ts": SENT + 1,
        "content": {
            "msgtype": "m.text",
            "body": body,
            "m.relates_to": { "m.in_reply_to": { "event_id": to } },
        },
    }))
}

/// The debug label of the line above the reply `id`.
fn reply_line(id: &str) -> String {
    format!("reply {id}")
}

/// Whether the row of message `id` is tinted as one jumped to.
fn tinted(cx: &mut VisualTestContext, id: &str) -> bool {
    let label = format!("message-row {id}");
    if !is_shown(cx, &label) {
        return false;
    }
    let scheme = cx.update(|_, cx| *cx.global::<Scheme>());
    let row = bounds(cx, &label);
    !fills(cx, scheme.accent_soft, row).is_empty()
}

/// Whether `label` is drawn inside the line above the reply `id`.
fn in_reply_line(cx: &mut VisualTestContext, id: &str, label: &str) -> bool {
    is_shown(cx, label) && bounds(cx, &reply_line(id)).contains(&bounds(cx, label).center())
}

/// Opens `general` holding `events`, and the server holding `held`, an
/// event the room's rows don't; waits for its rows.
fn open_replies<'app>(
    cx: &'app mut TestAppContext,
    ports: &Ports,
    events: &[SyncedEvent],
    held: Option<(&str, ResponseTemplate)>,
) -> &'app mut VisualTestContext {
    let (cx, _chat) = Chat::open_before(cx, ports, &[room("general", events)], async |server| {
        if let Some((id, answer)) = held {
            mount_event(&server.mock, GENERAL, id, answer).await;
        }
    });
    pick(cx, "general");
    cx
}

#[gpui::test]
fn a_reply_shows_who_it_answers_and_what_they_said(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let events = [
        wrote("$1", "nameless", "Hey can we fork OOYE"),
        replying("$2", "$1", "Why lol?"),
    ];
    let cx = open_replies(cx, &ports, &events, None);
    wait_for(cx, &reply_line("$2"));

    assert!(in_reply_line(cx, "$2", &text("Hey can we fork OOYE")));
    assert!(in_reply_line(cx, "$2", &text("nameless")));
}

#[gpui::test]
fn a_replys_line_covers_a_spoiler(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let spoiled = SyncedEvent::raw(json!({
        "type": "m.room.message",
        "event_id": "$1",
        "sender": "@nameless:example.org",
        "origin_server_ts": SENT,
        "content": {
            "msgtype": "m.text",
            "body": "she lives",
            "format": "org.matrix.custom.html",
            "formatted_body": "the end: <span data-mx-spoiler>she lives</span>",
        },
    }));
    let cx = open_replies(cx, &ports, &[spoiled, replying("$2", "$1", "noo")], None);
    wait_for(cx, &reply_line("$2"));

    assert!(in_reply_line(cx, "$2", &text("the end: [spoiler]")));
}

#[gpui::test]
fn a_reply_to_a_message_not_held_shows_it_once_fetched(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let earlier = SyncedEvent::message("$0", "@nameless:example.org", SENT - 1000, "m.text", "from long ago");
    let answer = ResponseTemplate::new(200).set_body_json(earlier.to_json());
    let cx = open_replies(cx, &ports, &[replying("$2", "$0", "what")], Some(("$0", answer)));

    wait_until(cx, |cx| in_reply_line(cx, "$2", &text("from long ago")));
}

#[gpui::test]
fn a_reply_says_so_while_what_it_answers_loads(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (held, responder) = HeldResponse::new(ResponseTemplate::new(200).set_body_json(json!({})));
    let (cx, _chat) = Chat::open_before(
        cx,
        &ports,
        &[room("general", &[replying("$2", "$0", "what")])],
        async |server| {
            Mock::given(method("GET"))
                .and(path_regex("/event/"))
                .respond_with(responder)
                .mount(server.mock.server())
                .await;
        },
    );
    pick(cx, "general");

    wait_until(cx, |cx| in_reply_line(cx, "$2", &text(messages::REPLY_LOADING)));
    held.release();
}

#[gpui::test]
fn a_reply_to_a_message_the_server_refuses_says_why(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let refused = matrix_error(403, "M_FORBIDDEN", json!({ "error": "You can't see this" }));
    let cx = open_replies(cx, &ports, &[replying("$2", "$0", "what")], Some(("$0", refused)));

    let why = messages::couldnt_load_replied_to(
        SERVER,
        &LoadError::Refused(Refusal {
            code: "M_FORBIDDEN".to_owned(),
            message: "You can't see this".to_owned(),
        }),
    );
    wait_until(cx, |cx| in_reply_line(cx, "$2", &text(&why)));
}

#[gpui::test]
fn a_reply_to_a_deleted_message_says_so(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let deletion = SyncedEvent::raw(json!({
        "type": "m.room.redaction",
        "event_id": "$r",
        "sender": "@nameless:example.org",
        "origin_server_ts": SENT,
        "redacts": "$1",
        "content": { "redacts": "$1" },
    }));
    let events = [
        wrote("$1", "nameless", "oops"),
        deletion,
        replying("$2", "$1", "what was that"),
    ];
    let cx = open_replies(cx, &ports, &events, None);

    wait_until(cx, |cx| in_reply_line(cx, "$2", &text(messages::REPLY_DELETED)));
}

#[gpui::test]
fn a_click_on_a_replys_line_tints_what_it_answers(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let events = [
        wrote("$1", "nameless", "Hey can we fork OOYE"),
        replying("$2", "$1", "Why lol?"),
    ];
    let cx = open_replies(cx, &ports, &events, None);
    wait_for(cx, &reply_line("$2"));

    click(cx, &reply_line("$2"));

    wait_until(cx, |cx| tinted(cx, "$1"));
}

#[gpui::test]
#[expect(clippy::arithmetic_side_effects, reason = "window positions are small")]
fn dragging_across_a_replys_line_jumps_nowhere(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let events = [
        wrote("$1", "nameless", "Hey can we fork OOYE"),
        replying("$2", "$1", "Why lol?"),
    ];
    let cx = open_replies(cx, &ports, &events, None);
    wait_for(cx, &reply_line("$2"));
    let line = bounds(cx, &reply_line("$2"));
    let (from, to) = (
        point(line.right() - px(40.0), line.center().y),
        point(line.right() - px(4.0), line.center().y),
    );

    cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_move(to, Some(MouseButton::Left), Modifiers::none());
    cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();

    assert!(!tinted(cx, "$1"));
}

#[gpui::test]
fn a_click_on_a_reply_to_a_message_pages_back_loads_back_to_it(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let mut events = talk("new", SENT);
    events.push(replying("$r", "$old5", "remember this?"));
    let earlier = SyncedEvent::message("$old5", "@mika:example.org", SENT - 1995, "m.text", "old 5");
    let mut later = None;
    let (cx, chat) = Chat::open_before(cx, &ports, &[room("general", &events)], async |server| {
        mount_event(
            &server.mock,
            GENERAL,
            "$old5",
            ResponseTemplate::new(200).set_body_json(earlier.to_json()),
        )
        .await;
        later = Some(hold_older(server, &talk("mid", SENT - 1000), Some("before mid")).await);
    });
    later.unwrap().release();
    chat.older.set(&talk("old", SENT - 2000), None);
    pick(cx, "general");
    wait_until(cx, |cx| in_reply_line(cx, "$r", &text("old 5")));

    click(cx, &reply_line("$r"));

    wait_until(cx, |cx| tinted(cx, "$old5"));
}

#[gpui::test]
fn the_jump_button_takes_a_room_back_to_its_newest_message(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let general = room("general", &talk("new", SENT));
    let (cx, _chat) = Chat::open(cx, &ports, &[general]);
    pick(cx, "general");
    wait_for(cx, &text("new 39"));
    scroll_up_to(cx, &text("new 0"));
    wait_for(cx, &button(messages::JUMP_TO_LATEST));

    click(cx, &button(messages::JUMP_TO_LATEST));

    wait_until(cx, |cx| {
        cx.executor().advance_clock(Duration::from_millis(20));
        cx.update(|window, cx| {
            window.simulate_next_frame(cx);
        });
        is_shown(cx, &text("new 39")) && !is_shown(cx, &button(messages::JUMP_TO_LATEST))
    });
}

/// The menu row that starts a reply.
fn menu_reply() -> String {
    format!("menu-row {}", messages::REPLY)
}

/// The bar over the box while a reply to `name` is written.
fn reply_bar(name: &str) -> String {
    format!("reply bar {name}")
}

/// Puts the pointer on the element labelled `label`.
fn hover(cx: &mut VisualTestContext, label: &str) {
    let middle = bounds(cx, label).center();
    cx.simulate_mouse_move(middle, None, Modifiers::none());
    cx.run_until_parked();
}

/// Starts a reply to the message `id` with its reply button, once it
/// shows.
fn reply_to(cx: &mut VisualTestContext, id: &str) {
    let actions = format!("message actions of {id}");
    wait_for(cx, &actions);
    hover(cx, &actions);
    click(cx, &actions);
    cx.run_until_parked();
}

/// Sends `words` from the box.
fn send(cx: &mut VisualTestContext, words: &str) {
    type_message(cx, words);
    cx.simulate_keystrokes("enter");
}

#[gpui::test]
fn a_messages_reply_button_starts_a_reply_to_it(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, _sends, _chat) = open_general(cx, &ports);

    reply_to(cx, "$1");

    wait_for(cx, &reply_bar("Mika"));
    assert!(is_shown(cx, "message box glow"));
}

#[gpui::test]
fn a_messages_menu_starts_a_reply_to_it(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let cx = open_morning(cx, &ports, false);
    right_click(cx, &text("morning"));
    wait_for(cx, &menu_reply());

    click(cx, &menu_reply());

    wait_for(cx, &reply_bar("Mika"));
}

#[gpui::test]
fn a_reply_goes_as_a_reply_mentioning_its_author(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, sends, _chat) = open_general(cx, &ports);
    reply_to(cx, "$1");

    send(cx, "same to you");

    wait_until(cx, |_| sends.bodies() == ["same to you"]);
    let sent = &sends.contents()[0];
    assert_eq!(sent["m.relates_to"]["m.in_reply_to"]["event_id"], "$1");
    assert_eq!(sent["m.mentions"], json!({ "user_ids": ["@mika:example.org"] }));
    assert!(!is_shown(cx, &reply_bar("Mika")));
}

#[gpui::test]
fn a_cancelled_reply_goes_as_a_plain_message(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, sends, _chat) = open_general(cx, &ports);
    reply_to(cx, "$1");
    wait_for(cx, &reply_bar("Mika"));

    click(cx, &icon_button(messages::CANCEL_REPLY));
    send(cx, "hello");

    wait_until(cx, |_| sends.bodies() == ["hello"]);
    assert_eq!(sends.contents()[0].get("m.relates_to"), None);
    assert!(!is_shown(cx, &reply_bar("Mika")));
}

#[gpui::test]
fn a_reply_switched_to_not_mention_stays_so_for_the_next(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, sends, _chat) = open_general(cx, &ports);
    reply_to(cx, "$1");
    wait_for(cx, &format!("reply ping {}", messages::PING_ON));

    click(cx, &format!("reply ping {}", messages::PING_ON));
    send(cx, "quiet");
    wait_until(cx, |_| sends.bodies() == ["quiet"]);
    reply_to(cx, "$1");

    wait_for(cx, &format!("reply ping {}", messages::PING_OFF));
    assert_eq!(sends.contents()[0]["m.mentions"], json!({}));
}

#[gpui::test]
fn a_reply_to_the_accounts_own_message_offers_no_mention(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, _chat) = Chat::open(cx, &ports, &[room("general", &[wrote("$1", "alice", "mine")])]);
    pick(cx, "general");
    wait_for(cx, &text("mine"));

    reply_to(cx, "$1");

    wait_for(cx, &reply_bar("alice"));
    assert!(!is_shown(cx, &format!("reply ping {}", messages::PING_ON)));
    assert!(!is_shown(cx, &format!("reply ping {}", messages::PING_OFF)));
}

#[gpui::test]
fn a_reply_being_written_is_kept_with_its_rooms_draft(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, _sends, _chat) = open_general(cx, &ports);
    reply_to(cx, "$1");
    wait_for(cx, &reply_bar("Mika"));

    pick(cx, "kitchen");
    wait_for(cx, &header("kitchen"));
    assert!(!is_shown(cx, &reply_bar("Mika")));
    pick(cx, "general");

    wait_for(cx, &reply_bar("Mika"));
}

#[gpui::test]
fn a_reply_the_queue_cant_store_stays_a_reply(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, _sends, chat) = open_general(cx, &ports);
    ports.block_on(break_sends(&chat.account)).unwrap();
    reply_to(cx, "$1");

    send(cx, "hello");

    wait_for(cx, &error(&messages::couldnt_queue(STORE_REFUSED)));
    assert!(is_shown(cx, &box_holding("hello")));
    assert!(is_shown(cx, &reply_bar("Mika")));
}
