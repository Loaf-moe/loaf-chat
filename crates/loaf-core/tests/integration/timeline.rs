//! A room's messages as rows: what each event shows as, and how the rows
//! follow the room.

use alloc::sync::Arc;
use core::time::Duration;
use std::time::{SystemTime, UNIX_EPOCH};

use chrono::NaiveDate;
use eyeball_im::VectorDiff;
use futures_util::future;
use loaf_core::core::Core;
use loaf_core::links::{LinkPreview, LinkPreviewError, LoneLink, PageImage};
use loaf_core::ports::web_pages::WebPageError;
use loaf_core::rooms::{LiveList, RoomId, SyncState};
use loaf_core::session::UserId;
use loaf_core::session::{Ended, Refusal, Unreachable};
use loaf_core::settings::LinkPreviews;
use loaf_core::test_support::{
    HeldResponse, RoomListAnswer, SLIDING_SYNC_PATH, SendAnswer, SyncedEvent, SyncedRoom, break_timelines,
    event_requests, mend_timelines, messages_answer, messages_requests, mount_event, mount_messages, mount_room_state,
    mount_sends, mount_sliding_sync, send_requests,
};
use loaf_core::timeline::{
    Blurhash, Date, Delivery, Draft, DraftPart, EventId, Excerpt, Image, ImageWanted, Load, LoadError, MediaError,
    Message, MessageContent, Network, Notice, OlderLoad, Person, Ping, PixelSize, QueueError, Quoted, RunPlace,
    SendError, SourceError, Timeline, TimelineRow, TimelineState, TimelineStates, Timestamp, Unsent,
};
use serde_json::{Value, json};
use tokio::time::{sleep, timeout};
use url::Url;
use wiremock::matchers::{method, path_regex, query_param};
use wiremock::{Mock, ResponseTemplate};

use crate::support::{MockHomeserver, TestDevice, account, empty_ok, launch_signed_in, quit, wait_until};

/// The room every test opens.
const ROOM: &str = "!general:example.org";

/// When the first event of a test was sent: ten minutes past a quarter
/// hour, so a few seconds on are the same day in every time zone.
const SENT: u64 = 1_797_000_000_000;

/// Two days, in milliseconds.
const TWO_DAYS: u64 = 172_800_000;

/// An account in [`ROOM`], synced.
struct Fixture {
    homeserver: MockHomeserver,
    core: Arc<Core>,
    /// What sliding sync answers.
    answer: RoomListAnswer,
    /// The room's people besides the account.
    members: Vec<(&'static str, &'static str)>,
    /// Keeps the device's data dir for the test.
    device: TestDevice,
}

/// [`ROOM`] with Mika and Juno in it, holding `events`.
fn room(members: &[(&str, &str)], events: &[SyncedEvent]) -> SyncedRoom {
    SyncedRoom::room(ROOM, "general")
        .with_members(members)
        .with_events(events)
}

/// Signs in to an account whose [`ROOM`] holds `events`, and waits for the
/// first sync to finish.
async fn room_holding(events: &[SyncedEvent]) -> Fixture {
    room_among(
        vec![("@mika:example.org", "Mika"), ("@juno:example.org", "Juno")],
        events,
    )
    .await
}

/// Signs in to an account whose [`ROOM`] has `members` and holds `events`,
/// and waits for the first sync to finish.
async fn room_among(members: Vec<(&'static str, &'static str)>, events: &[SyncedEvent]) -> Fixture {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    let answer = mount_sliding_sync(&homeserver.mock, &[room(&members, events)], 1).await;
    let core = launch_signed_in(&homeserver, &device).await;
    let states = account(&core).unwrap().rooms().sync().unwrap();
    wait_until(async || matches!(states.get(), SyncState::Ready { reachable: _ })).await;
    Fixture {
        homeserver,
        core,
        answer,
        members,
        device,
    }
}

impl Fixture {
    /// Sliding sync sends `events` as the room's newest.
    fn sync(&self, events: &[SyncedEvent]) {
        self.answer.set(&[room(&self.members, events)], 1);
    }

    /// [`ROOM`]'s timeline.
    fn timeline(&self) -> Timeline {
        account(&self.core)
            .unwrap()
            .rooms()
            .timeline(&RoomId::try_from(ROOM).unwrap())
            .unwrap()
            .unwrap()
    }
}

/// An `m.text` from `@{sender}:example.org`.
fn text(id: &str, sender: &str, sent: u64, body: &str) -> SyncedEvent {
    said(id, sender, sent, "m.text", body)
}

/// An `m.room.message` of `msgtype` from `@{sender}:example.org`.
fn said(id: &str, sender: &str, sent: u64, msgtype: &str, body: &str) -> SyncedEvent {
    SyncedEvent::message(id, &format!("@{sender}:example.org"), sent, msgtype, body)
}

/// Any event from Mika with `kind` and `content`, and `more` top-level
/// fields.
fn event(id: &str, sent: u64, kind: &str, content: &Value, more: &Value) -> SyncedEvent {
    let mut event = json!({
        "type": kind,
        "event_id": id,
        "sender": "@mika:example.org",
        "origin_server_ts": sent,
        "content": content,
    });
    if let (Some(fields), Some(more)) = (event.as_object_mut(), more.as_object()) {
        fields.extend(more.clone());
    }
    SyncedEvent::raw(event)
}

/// The day label's row for the day `sent` falls on here.
fn day(sent: u64) -> String {
    format!("day {}", NaiveDate::from(Date::local(Timestamp::from_millis(sent))))
}

/// Each row as a line: a day, an emote, or a message with its place, its
/// event, who sent it (their name, or their id without one), its kind and
/// what it says. An unknown event says its JSON's `type`.
fn lines(rows: &[TimelineRow]) -> Vec<String> {
    rows.iter()
        .map(|row| match row {
            TimelineRow::Day(date) => format!("day {}", NaiveDate::from(*date)),
            TimelineRow::Emote(emote) => {
                let name = emote.sender.name.as_deref().unwrap_or(emote.sender.id.as_str());
                format!("emote {} {name} {}", emote.id.as_str(), emote.action)
            }
            TimelineRow::Message(message) => {
                let place = match message.place {
                    RunPlace::Lead => "lead",
                    RunPlace::Continued => "continued",
                };
                let name = message.sender.name.as_deref().unwrap_or(message.sender.id.as_str());
                let said = match &message.content {
                    MessageContent::Text(text) => format!("text: {}", text.body),
                    MessageContent::Notice(notice) => format!("notice: {}", notice.body),
                    MessageContent::Image(image) => format!("image: {}", image.caption),
                    MessageContent::Unknown(unknown) => {
                        let json: Value = serde_json::from_str(&unknown.json).unwrap();
                        format!("unknown: {}", json.get("type").and_then(Value::as_str).unwrap())
                    }
                };
                format!("{place} {} {name} {said}", message.id())
            }
        })
        .collect()
}

/// Waits until `list` shows `wanted`, as [`lines`] writes rows.
async fn wait_for_lines(list: &mut LiveList<TimelineRow>, wanted: &[String]) {
    let reached = timeout(Duration::from_secs(5), async {
        while lines(list.rows()) != wanted {
            assert!(
                list.next().await.is_some(),
                "the rows ended at {:?}",
                lines(list.rows())
            );
        }
    })
    .await;
    assert!(
        reached.is_ok(),
        "the rows never were {wanted:#?}; they are {:#?}",
        lines(list.rows())
    );
}

/// The next batch of changes to `list`.
async fn next_batch(list: &mut LiveList<TimelineRow>) -> Vec<VectorDiff<TimelineRow>> {
    timeout(Duration::from_secs(5), list.next())
        .await
        .expect("no change arrived")
        .expect("the rows ended")
}

/// Waits until `list` ends.
async fn wait_for_end(list: &mut LiveList<TimelineRow>) {
    timeout(Duration::from_secs(5), async { while list.next().await.is_some() {} })
        .await
        .expect("the rows never ended");
}

/// Waits until `states` reports `wanted`.
async fn wait_for_state(states: &mut TimelineStates, wanted: &TimelineState) {
    timeout(Duration::from_secs(5), async {
        loop {
            match states.next().await {
                Some(state) if state == *wanted => return,
                Some(_) => {}
                None => panic!("the states ended before {wanted:?}"),
            }
        }
    })
    .await
    .unwrap_or_else(|_| panic!("the timeline never reported {wanted:?}; last {:?}", states.get()));
}

/// The newest messages loaded, and `older` for the ones before them.
const fn loaded(older: OlderLoad) -> TimelineState {
    TimelineState {
        newest: Load::Loaded,
        older,
    }
}

/// Holds the next answer to [`ROOM`]'s `/messages`, holding `events`,
/// until the test releases it. Answers once, before any other answer.
async fn hold_messages(homeserver: &MockHomeserver, events: &[SyncedEvent], end: Option<&str>) -> HeldResponse {
    let (held, responder) = HeldResponse::new(messages_answer(ROOM, events, end));
    messages_requests(ROOM)
        .respond_with(responder)
        .up_to_n_times(1)
        .with_priority(1)
        .mount(homeserver.mock.server())
        .await;
    held
}

/// The server's refusal of someone who isn't in the room.
fn not_in_room() -> LoadError {
    LoadError::Refused(Refusal {
        code: "M_FORBIDDEN".to_owned(),
        message: "You are not in this room".to_owned(),
    })
}

#[tokio::test]
async fn text_notice_and_emote_become_their_rows() {
    let fixture = room_holding(&[
        text("$1", "mika", SENT, "morning"),
        said("$2", "mika", SENT + 1000, "m.notice", "the oven is on"),
        said("$3", "mika", SENT + 2000, "m.emote", "waves"),
    ])
    .await;
    let timeline = fixture.timeline();
    let mut rows = timeline.rows();

    wait_for_lines(
        &mut rows,
        &[
            day(SENT),
            "lead $1 Mika text: morning".to_owned(),
            "continued $2 Mika notice: the oven is on".to_owned(),
            "emote $3 Mika waves".to_owned(),
        ],
    )
    .await;
    let Some(TimelineRow::Message(first)) = rows.rows().get(1) else {
        panic!("the second row is a message");
    };
    assert_eq!(first.sent, Timestamp::from_millis(SENT));
    assert_eq!(first.sender.id.as_str(), "@mika:example.org");
}

#[tokio::test]
async fn an_event_loaf_cant_draw_carries_its_json() {
    let file = json!({ "msgtype": "m.file", "body": "cat.pdf", "url": "mxc://example.org/cat" });
    let fixture = room_holding(&[
        event("$1", SENT, "m.room.message", &file, &json!({})),
        event(
            "$2",
            SENT + 1000,
            "m.room.topic",
            &json!({ "topic": "bread" }),
            &json!({ "state_key": "" }),
        ),
        event(
            "$3",
            SENT + 2000,
            "moe.loaf.custom",
            &json!({ "crumbs": 3_u8 }),
            &json!({}),
        ),
    ])
    .await;
    let timeline = fixture.timeline();
    let mut rows = timeline.rows();

    wait_for_lines(
        &mut rows,
        &[
            day(SENT),
            "lead $1 Mika unknown: m.room.message".to_owned(),
            "continued $2 Mika unknown: m.room.topic".to_owned(),
            "continued $3 Mika unknown: moe.loaf.custom".to_owned(),
        ],
    )
    .await;
    let Some(TimelineRow::Message(custom)) = rows.rows().get(3) else {
        panic!("the fourth row is a message");
    };
    let MessageContent::Unknown(unknown) = &custom.content else {
        panic!("the custom event is unknown");
    };
    let json: Value = serde_json::from_str(&unknown.json).unwrap();
    assert_eq!(json.get("event_id"), Some(&json!("$3")));
    assert_eq!(json.pointer("/content/crumbs"), Some(&json!(3_u8)));
}

#[tokio::test]
async fn days_split_rows() {
    let fixture = room_holding(&[
        text("$1", "mika", SENT, "night"),
        text("$2", "mika", SENT + TWO_DAYS, "morning"),
    ])
    .await;
    let timeline = fixture.timeline();

    wait_for_lines(
        &mut timeline.rows(),
        &[
            day(SENT),
            "lead $1 Mika text: night".to_owned(),
            day(SENT + TWO_DAYS),
            "lead $2 Mika text: morning".to_owned(),
        ],
    )
    .await;
}

#[tokio::test]
async fn an_edit_changes_its_row_with_one_set() {
    let fixture = room_holding(&[text("$1", "mika", SENT, "mornign")]).await;
    let timeline = fixture.timeline();
    let mut rows = timeline.rows();
    wait_for_lines(&mut rows, &[day(SENT), "lead $1 Mika text: mornign".to_owned()]).await;

    let edit = json!({
        "msgtype": "m.text",
        "body": "* morning",
        "m.new_content": { "msgtype": "m.text", "body": "morning" },
        "m.relates_to": { "rel_type": "m.replace", "event_id": "$1" },
    });
    fixture.sync(&[event("$2", SENT + 1000, "m.room.message", &edit, &json!({}))]);

    let batch = next_batch(&mut rows).await;
    assert!(
        matches!(batch.as_slice(), [VectorDiff::Set { index: 1, value: _ }]),
        "an edit is one set: {batch:?}"
    );
    assert_eq!(lines(rows.rows()), [day(SENT), "lead $1 Mika text: morning".to_owned()]);
}

#[tokio::test]
async fn a_reaction_adds_no_row() {
    let fixture = room_holding(&[text("$1", "mika", SENT, "morning")]).await;
    let timeline = fixture.timeline();
    let mut rows = timeline.rows();
    wait_for_lines(&mut rows, &[day(SENT), "lead $1 Mika text: morning".to_owned()]).await;

    let reaction = json!({ "m.relates_to": { "rel_type": "m.annotation", "event_id": "$1", "key": "🍞" } });
    fixture.sync(&[
        event("$2", SENT + 1000, "m.reaction", &reaction, &json!({})),
        text("$3", "juno", SENT + 2000, "hello"),
    ]);

    let batch = next_batch(&mut rows).await;
    assert!(
        matches!(batch.as_slice(), [VectorDiff::Insert { index: 2, value: _ }]),
        "the message is the one change: {batch:?}"
    );
    assert_eq!(
        lines(rows.rows()),
        [
            day(SENT),
            "lead $1 Mika text: morning".to_owned(),
            "lead $3 Juno text: hello".to_owned()
        ]
    );
}

#[tokio::test]
async fn deleting_a_message_removes_its_row() {
    let fixture = room_holding(&[
        text("$1", "mika", SENT, "oops"),
        text("$2", "mika", SENT + 1000, "morning"),
    ])
    .await;
    let timeline = fixture.timeline();
    let mut rows = timeline.rows();
    wait_for_lines(
        &mut rows,
        &[
            day(SENT),
            "lead $1 Mika text: oops".to_owned(),
            "continued $2 Mika text: morning".to_owned(),
        ],
    )
    .await;

    fixture.sync(&[event(
        "$3",
        SENT + 2000,
        "m.room.redaction",
        &json!({ "redacts": "$1" }),
        &json!({ "redacts": "$1" }),
    )]);

    wait_for_lines(&mut rows, &[day(SENT), "lead $2 Mika text: morning".to_owned()]).await;
}

#[tokio::test]
async fn deleting_a_days_only_message_removes_the_day() {
    let fixture = room_holding(&[
        text("$1", "mika", SENT, "night"),
        text("$2", "mika", SENT + TWO_DAYS, "oops"),
    ])
    .await;
    let timeline = fixture.timeline();
    let mut rows = timeline.rows();
    wait_for_lines(
        &mut rows,
        &[
            day(SENT),
            "lead $1 Mika text: night".to_owned(),
            day(SENT + TWO_DAYS),
            "lead $2 Mika text: oops".to_owned(),
        ],
    )
    .await;

    fixture.sync(&[event(
        "$3",
        SENT + TWO_DAYS + 1000,
        "m.room.redaction",
        &json!({ "redacts": "$2" }),
        &json!({ "redacts": "$2" }),
    )]);

    wait_for_lines(&mut rows, &[day(SENT), "lead $1 Mika text: night".to_owned()]).await;
}

#[tokio::test]
async fn a_name_that_arrives_later_updates_the_row() {
    let mut fixture = room_holding(&[text("$1", "nori", SENT, "hello")]).await;
    let timeline = fixture.timeline();
    let mut rows = timeline.rows();
    wait_for_lines(
        &mut rows,
        &[day(SENT), "lead $1 @nori:example.org text: hello".to_owned()],
    )
    .await;

    fixture.members.push(("@nori:example.org", "Nori"));
    fixture.sync(&[]);

    let batch = next_batch(&mut rows).await;
    assert!(
        matches!(batch.as_slice(), [VectorDiff::Set { index: 1, value: _ }]),
        "a name is one set: {batch:?}"
    );
    assert_eq!(lines(rows.rows()), [day(SENT), "lead $1 Nori text: hello".to_owned()]);
}

#[tokio::test]
async fn opening_a_room_asks_sync_for_the_room() {
    let fixture = room_holding(&[text("$1", "mika", SENT, "morning")]).await;
    let _timeline = fixture.timeline();

    wait_until(async || {
        let requests = fixture.homeserver.mock.server().received_requests().await.unwrap();
        requests
            .iter()
            .filter(|request| request.url.path() == SLIDING_SYNC_PATH)
            .filter_map(|request| request.body_json::<Value>().ok())
            .any(|body| {
                body.pointer("/room_subscriptions")
                    .and_then(|rooms| rooms.get(ROOM))
                    .is_some()
            })
    })
    .await;
}

/// The rooms each sliding sync request subscribes to, oldest request
/// first; a request that names none is left out.
async fn subscriptions(homeserver: &MockHomeserver) -> Vec<Vec<String>> {
    let requests = homeserver.mock.server().received_requests().await.unwrap();
    requests
        .iter()
        .filter(|request| request.url.path() == SLIDING_SYNC_PATH)
        .filter_map(|request| request.body_json::<Value>().ok())
        .filter_map(|body| {
            let rooms = body.pointer("/room_subscriptions")?.as_object()?;
            let mut rooms: Vec<String> = rooms.keys().cloned().collect();
            rooms.sort();
            (!rooms.is_empty()).then_some(rooms)
        })
        .collect()
}

#[tokio::test]
async fn sync_keeps_the_five_rooms_opened_last() {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    let ids: Vec<String> = (1_u8..=6).map(|number| format!("!room{number}:example.org")).collect();
    let synced: Vec<SyncedRoom> = ids.iter().map(|id| SyncedRoom::room(id, "room")).collect();
    let _answer = mount_sliding_sync(&homeserver.mock, &synced, 6).await;
    let core = launch_signed_in(&homeserver, &device).await;
    let rooms = account(&core).unwrap().rooms();
    let states = rooms.sync().unwrap();
    wait_until(async || matches!(states.get(), SyncState::Ready { reachable: _ })).await;

    // Each room is opened, seen by sync and built, then closed, the first
    // one twice.
    for id in ids.iter().take(5).chain(ids.first()) {
        let timeline = rooms
            .timeline(&RoomId::try_from(id.as_str()).unwrap())
            .unwrap()
            .unwrap();
        wait_until(async || {
            subscriptions(&homeserver)
                .await
                .last()
                .is_some_and(|rooms| rooms.contains(id))
        })
        .await;
        let states = timeline.states();
        wait_until(async || states.get().newest != Load::Loading).await;
    }
    assert_eq!(subscriptions(&homeserver).await.last(), Some(&ids[..5].to_vec()));

    // A sixth room takes the place of the one opened longest ago.
    let _timeline = rooms
        .timeline(&RoomId::try_from(ids[5].as_str()).unwrap())
        .unwrap()
        .unwrap();
    let kept: Vec<String> = [0, 2, 3, 4, 5].into_iter().map(|index| ids[index].clone()).collect();
    wait_until(async || subscriptions(&homeserver).await.last() == Some(&kept)).await;
}

#[tokio::test]
async fn a_room_that_isnt_joined_has_no_timeline() {
    let fixture = room_holding(&[]).await;
    let nowhere = RoomId::try_from("!nowhere:example.org").unwrap();

    let timeline = account(&fixture.core).unwrap().rooms().timeline(&nowhere);

    assert!(timeline.unwrap().is_none());
}

#[tokio::test]
async fn signing_out_ends_the_rows() {
    let fixture = room_holding(&[text("$1", "mika", SENT, "morning")]).await;
    fixture.homeserver.mount_logout(empty_ok(), 1).await;
    let alice = account(&fixture.core).unwrap();
    let timeline = fixture.timeline();
    let mut rows = timeline.rows();
    wait_for_lines(&mut rows, &[day(SENT), "lead $1 Mika text: morning".to_owned()]).await;

    alice.sign_out().await;

    wait_for_end(&mut rows).await;
    wait_for_end(&mut timeline.rows()).await;
    assert_eq!(
        alice.rooms().timeline(&RoomId::try_from(ROOM).unwrap()).err(),
        Some(Ended)
    );
    let mut states = timeline.states();
    let ended = timeout(Duration::from_secs(5), async { while states.next().await.is_some() {} }).await;
    assert_eq!(ended, Ok(()), "the states never ended");
    let asked = fixture
        .homeserver
        .mock
        .server()
        .received_requests()
        .await
        .unwrap_or_default()
        .len();
    timeline.load_older();
    sleep(Duration::from_millis(200)).await;
    let asked_after = fixture
        .homeserver
        .mock
        .server()
        .received_requests()
        .await
        .unwrap_or_default()
        .len();
    assert_eq!(asked_after, asked, "an ended timeline asks the server for nothing");
}

#[tokio::test]
async fn dropping_the_timeline_ends_its_rows() {
    let fixture = room_holding(&[text("$1", "mika", SENT, "morning")]).await;
    let timeline = fixture.timeline();
    let mut rows = timeline.rows();
    wait_for_lines(&mut rows, &[day(SENT), "lead $1 Mika text: morning".to_owned()]).await;

    drop(timeline);

    wait_for_end(&mut rows).await;
}

#[tokio::test]
async fn a_timeline_that_cant_open_says_why_then_loads() {
    let fixture = room_holding(&[text("$1", "mika", SENT, "morning")]).await;
    let alice = account(&fixture.core).unwrap();
    break_timelines(&alice).await.unwrap();

    let timeline = fixture.timeline();
    let mut states = timeline.states();
    let failed = TimelineState {
        newest: Load::Failed(LoadError::Sdk {
            message: "the store holds loaf.test.fail_timelines".to_owned(),
        }),
        older: OlderLoad::More,
    };
    wait_for_state(&mut states, &failed).await;
    assert_eq!(timeline.rows().rows(), []);

    mend_timelines(&alice).await.unwrap();
    wait_for_state(&mut states, &loaded(OlderLoad::More)).await;
    assert_eq!(
        lines(timeline.rows().rows()),
        [day(SENT), "lead $1 Mika text: morning".to_owned()]
    );
}

#[tokio::test]
async fn a_room_with_stored_events_is_loaded() {
    let fixture = room_holding(&[text("$1", "mika", SENT, "morning")]).await;
    let timeline = fixture.timeline();

    wait_for_state(&mut timeline.states(), &loaded(OlderLoad::More)).await;
}

#[tokio::test]
async fn an_empty_room_loads_one_page_then_is_at_its_start() {
    let fixture = room_holding(&[]).await;
    mount_messages(&fixture.homeserver.mock, ROOM, &[], None).await;
    let timeline = fixture.timeline();
    let mut states = timeline.states();

    assert_eq!(
        states.next().await,
        Some(TimelineState {
            newest: Load::Loading,
            older: OlderLoad::More
        })
    );
    wait_for_state(&mut states, &loaded(OlderLoad::Start)).await;
    assert_eq!(timeline.rows().rows(), []);
}

#[tokio::test]
async fn an_empty_room_that_cant_load_says_why_then_loads() {
    let fixture = room_holding(&[]).await;
    let page = mount_messages(&fixture.homeserver.mock, ROOM, &[], None).await;
    page.refuse("M_FORBIDDEN", "You are not in this room");
    let timeline = fixture.timeline();
    let mut states = timeline.states();
    wait_for_state(
        &mut states,
        &TimelineState {
            newest: Load::Failed(not_in_room()),
            older: OlderLoad::More,
        },
    )
    .await;

    page.set(&[text("$1", "mika", SENT, "morning")], None);

    wait_for_lines(
        &mut timeline.rows(),
        &[day(SENT), "lead $1 Mika text: morning".to_owned()],
    )
    .await;
    wait_until(async || states.get().newest == Load::Loaded).await;
}

#[tokio::test]
async fn messages_from_sync_load_a_room_whose_first_page_fails() {
    let fixture = room_holding(&[]).await;
    let page = mount_messages(&fixture.homeserver.mock, ROOM, &[], None).await;
    page.refuse("M_FORBIDDEN", "You are not in this room");
    let timeline = fixture.timeline();
    let mut states = timeline.states();
    wait_for_state(
        &mut states,
        &TimelineState {
            newest: Load::Failed(not_in_room()),
            older: OlderLoad::More,
        },
    )
    .await;

    fixture.sync(&[text("$1", "mika", SENT, "morning")]);

    wait_for_state(&mut states, &loaded(OlderLoad::More)).await;
    assert_eq!(
        lines(timeline.rows().rows()),
        [day(SENT), "lead $1 Mika text: morning".to_owned()]
    );
    sleep(Duration::from_millis(1500)).await;
    assert_eq!(
        states.get(),
        loaded(OlderLoad::More),
        "the failing page is no longer tried"
    );
}

#[tokio::test]
async fn an_empty_room_that_opens_after_failing_is_loading() {
    let fixture = room_holding(&[]).await;
    let held = hold_messages(&fixture.homeserver, &[], None).await;
    let alice = account(&fixture.core).unwrap();
    break_timelines(&alice).await.unwrap();
    let timeline = fixture.timeline();
    let mut states = timeline.states();
    wait_until(async || matches!(states.get().newest, Load::Failed(_))).await;

    mend_timelines(&alice).await.unwrap();
    held.wait_for_request().await;

    assert_eq!(states.get().newest, Load::Loading);
    held.release();
    wait_for_state(&mut states, &loaded(OlderLoad::Start)).await;
}

#[tokio::test]
async fn a_room_whose_one_page_reaches_the_start_is_loaded_with_its_rows() {
    let fixture = room_holding(&[]).await;
    mount_messages(
        &fixture.homeserver.mock,
        ROOM,
        &[text("$1", "mika", SENT, "morning")],
        None,
    )
    .await;
    let timeline = fixture.timeline();
    let mut states = timeline.states();

    wait_for_state(&mut states, &loaded(OlderLoad::Start)).await;

    assert_eq!(
        lines(timeline.rows().rows()),
        [day(SENT), "lead $1 Mika text: morning".to_owned()]
    );
}

#[tokio::test]
async fn load_older_puts_rows_above() {
    let fixture = room_holding(&[text("$3", "mika", SENT + 2000, "three")]).await;
    let held = hold_messages(
        &fixture.homeserver,
        &[text("$1", "mika", SENT, "one"), text("$2", "mika", SENT + 1000, "two")],
        Some("oldest"),
    )
    .await;
    let timeline = fixture.timeline();
    let mut states = timeline.states();
    let mut rows = timeline.rows();
    wait_for_state(&mut states, &loaded(OlderLoad::More)).await;
    wait_for_lines(&mut rows, &[day(SENT), "lead $3 Mika text: three".to_owned()]).await;

    timeline.load_older();
    held.wait_for_request().await;
    assert_eq!(states.get(), loaded(OlderLoad::Loading));
    held.release();

    wait_for_lines(
        &mut rows,
        &[
            day(SENT),
            "lead $1 Mika text: one".to_owned(),
            "continued $2 Mika text: two".to_owned(),
            "continued $3 Mika text: three".to_owned(),
        ],
    )
    .await;
    wait_for_state(&mut states, &loaded(OlderLoad::More)).await;
}

#[tokio::test]
async fn a_pages_rows_are_there_once_more_can_be_asked_for() {
    let fixture = room_holding(&[text("$3", "mika", SENT + 2000, "three")]).await;
    let held = hold_messages(
        &fixture.homeserver,
        &[text("$1", "mika", SENT, "one"), text("$2", "mika", SENT + 1000, "two")],
        Some("oldest"),
    )
    .await;
    let timeline = fixture.timeline();
    let mut states = timeline.states();
    wait_for_state(&mut states, &loaded(OlderLoad::More)).await;

    timeline.load_older();
    wait_for_state(&mut states, &loaded(OlderLoad::Loading)).await;
    held.release();
    wait_for_state(&mut states, &loaded(OlderLoad::More)).await;

    assert_eq!(timeline.rows().rows().len(), 4, "a day and three messages");
}

#[tokio::test]
async fn a_message_that_arrives_as_a_page_loads_doesnt_stand_in_for_the_page() {
    let fixture = room_holding(&[text("$3", "mika", SENT + 2000, "three")]).await;
    let held = hold_messages(
        &fixture.homeserver,
        &[text("$1", "mika", SENT, "one"), text("$2", "mika", SENT + 1000, "two")],
        Some("oldest"),
    )
    .await;
    let timeline = fixture.timeline();
    let mut states = timeline.states();
    wait_for_state(&mut states, &loaded(OlderLoad::More)).await;

    timeline.load_older();
    held.wait_for_request().await;
    fixture.sync(&[text("$4", "mika", SENT + 3000, "four")]);
    sleep(Duration::from_millis(200)).await;
    held.release();
    wait_for_state(&mut states, &loaded(OlderLoad::More)).await;

    let held_rows = lines(timeline.rows().rows());
    assert!(
        held_rows.contains(&"lead $1 Mika text: one".to_owned()),
        "the page's rows are held: {held_rows:#?}"
    );
}

#[tokio::test]
async fn held_messages_shown_as_a_page_loads_dont_stand_in_for_the_page() {
    // More messages than the timeline shows before older ones are asked for.
    let synced: Vec<_> = (0_u64..40)
        .map(|number| text(&format!("$new{number}"), "mika", SENT + 1000 + number, "new"))
        .collect();
    let fixture = room_holding(&synced).await;
    let held = hold_messages(
        &fixture.homeserver,
        &[text("$old", "mika", SENT, "old")],
        Some("oldest"),
    )
    .await;
    let timeline = fixture.timeline();
    let mut states = timeline.states();
    wait_for_state(&mut states, &loaded(OlderLoad::More)).await;

    timeline.load_older();
    held.wait_for_request().await;
    wait_until(async || timeline.rows().rows().len() == 41).await;
    held.release();
    wait_for_state(&mut states, &loaded(OlderLoad::More)).await;

    let held_rows = lines(timeline.rows().rows());
    assert!(
        held_rows.contains(&"lead $old Mika text: old".to_owned()),
        "the page's rows are held: {} rows",
        held_rows.len()
    );
}

#[tokio::test]
async fn the_first_event_is_the_start() {
    let fixture = room_holding(&[text("$2", "mika", SENT + 1000, "two")]).await;
    let page = mount_messages(&fixture.homeserver.mock, ROOM, &[text("$1", "mika", SENT, "one")], None).await;
    let timeline = fixture.timeline();
    let mut states = timeline.states();
    wait_for_state(&mut states, &loaded(OlderLoad::More)).await;

    timeline.load_older();
    wait_for_state(&mut states, &loaded(OlderLoad::Start)).await;
    timeline.load_older();
    sleep(Duration::from_millis(200)).await;

    assert_eq!(states.get(), loaded(OlderLoad::Start));
    assert_eq!(page.answered(), 1);
}

#[tokio::test]
async fn events_missed_after_the_start_can_be_loaded() {
    let fixture = room_holding(&[text("$2", "mika", SENT + 1000, "two")]).await;
    mount_messages(&fixture.homeserver.mock, ROOM, &[text("$1", "mika", SENT, "one")], None).await;
    let timeline = fixture.timeline();
    let mut states = timeline.states();
    wait_for_state(&mut states, &loaded(OlderLoad::More)).await;
    timeline.load_older();
    wait_for_state(&mut states, &loaded(OlderLoad::Start)).await;

    let newest = room(&fixture.members, &[text("$9", "mika", SENT + 9000, "nine")]).limited();
    fixture.answer.set(&[newest], 1);

    wait_for_state(&mut states, &loaded(OlderLoad::More)).await;
}

#[tokio::test]
async fn events_missed_while_a_page_waits_for_its_rows_can_be_loaded() {
    let fixture = room_holding(&[text("$2", "mika", SENT + 1000, "two")]).await;
    mount_messages(&fixture.homeserver.mock, ROOM, &[], None).await;
    let timeline = fixture.timeline();
    let mut states = timeline.states();
    wait_for_state(&mut states, &loaded(OlderLoad::More)).await;
    timeline.load_older();
    wait_for_state(&mut states, &loaded(OlderLoad::Loading)).await;
    // The page has reached the start and waits for rows it doesn't bring.
    sleep(Duration::from_millis(300)).await;

    let newest = room(&fixture.members, &[text("$9", "mika", SENT + 9000, "nine")]).limited();
    fixture.answer.set(&[newest], 1);

    wait_for_lines(
        &mut timeline.rows(),
        &[day(SENT + 9000), "lead $9 Mika text: nine".to_owned()],
    )
    .await;
    sleep(Duration::from_millis(300)).await;
    assert_eq!(states.get(), loaded(OlderLoad::More));
}

#[tokio::test]
async fn a_refused_page_is_failed_then_clears() {
    let fixture = room_holding(&[text("$2", "mika", SENT + 1000, "two")]).await;
    let page = mount_messages(&fixture.homeserver.mock, ROOM, &[], None).await;
    page.refuse("M_FORBIDDEN", "You are not in this room");
    let timeline = fixture.timeline();
    let mut states = timeline.states();
    wait_for_state(&mut states, &loaded(OlderLoad::More)).await;

    timeline.load_older();
    wait_for_state(&mut states, &loaded(OlderLoad::Failed(not_in_room()))).await;
    page.set(&[text("$1", "mika", SENT, "one")], None);

    wait_for_state(&mut states, &loaded(OlderLoad::Start)).await;
    wait_for_lines(
        &mut timeline.rows(),
        &[
            day(SENT),
            "lead $1 Mika text: one".to_owned(),
            "continued $2 Mika text: two".to_owned(),
        ],
    )
    .await;
}

#[tokio::test]
async fn a_server_that_doesnt_answer_as_matrix_is_couldnt_reach() {
    let fixture = room_holding(&[text("$2", "mika", SENT + 1000, "two")]).await;
    let page = mount_messages(&fixture.homeserver.mock, ROOM, &[], None).await;
    page.fail_with_status(502);
    let timeline = fixture.timeline();
    let mut states = timeline.states();
    wait_for_state(&mut states, &loaded(OlderLoad::More)).await;

    timeline.load_older();

    let unreachable = LoadError::CouldntReach(Unreachable::Status { code: 502 });
    wait_for_state(&mut states, &loaded(OlderLoad::Failed(unreachable))).await;
}

#[tokio::test]
async fn a_second_load_older_while_one_runs_sends_one_request() {
    let fixture = room_holding(&[text("$2", "mika", SENT + 1000, "two")]).await;
    let later = mount_messages(&fixture.homeserver.mock, ROOM, &[], None).await;
    let held = hold_messages(&fixture.homeserver, &[text("$1", "mika", SENT, "one")], Some("oldest")).await;
    let timeline = fixture.timeline();
    let mut states = timeline.states();
    wait_for_state(&mut states, &loaded(OlderLoad::More)).await;

    timeline.load_older();
    held.wait_for_request().await;
    timeline.load_older();
    held.release();

    wait_for_state(&mut states, &loaded(OlderLoad::More)).await;
    sleep(Duration::from_millis(200)).await;
    assert_eq!(later.answered(), 0);
}

/// Each message row as a line saying what became of it and what it says:
/// `sending`, `sent` with its event, or `failed` with why.
fn deliveries(rows: &[TimelineRow]) -> Vec<String> {
    rows.iter()
        .filter_map(|row| match row {
            TimelineRow::Message(message) => Some(message),
            TimelineRow::Day(_) | TimelineRow::Emote(_) => None,
        })
        .map(|message| {
            let MessageContent::Text(text) = &message.content else {
                panic!("{message:?} is no text");
            };
            let delivery = match &message.delivery {
                Delivery::Sent(event) => format!("sent {}", event.as_str()),
                Delivery::Sending(_) => "sending".to_owned(),
                Delivery::Failed(_, SendError::Refused(refusal)) => {
                    format!("failed refused {} {}", refusal.code, refusal.message)
                }
                Delivery::Failed(_, SendError::CouldntReach(_)) => "failed unreachable".to_owned(),
                Delivery::Failed(_, SendError::Sdk { message }) => format!("failed sdk {message}"),
            };
            format!("{delivery}: {}", text.body)
        })
        .collect()
}

/// Waits until `list`'s messages are `wanted`, as [`deliveries`] writes
/// them.
async fn wait_for_deliveries(list: &mut LiveList<TimelineRow>, wanted: &[&str]) {
    let reached = timeout(Duration::from_secs(5), async {
        while deliveries(list.rows()) != wanted {
            assert!(list.next().await.is_some(), "the rows ended");
        }
    })
    .await;
    assert!(
        reached.is_ok(),
        "the messages never were {wanted:#?}; they are {:#?}",
        deliveries(list.rows())
    );
}

/// The account's own `m.text`, as sync echoes it.
fn own_text(id: &str, sent: u64, body: &str) -> SyncedEvent {
    text(id, "alice", sent, body)
}

#[tokio::test]
async fn a_sent_message_is_sending_then_sent() {
    let fixture = room_holding(&[text("$1", "mika", SENT, "morning")]).await;
    let (held, responder) = HeldResponse::new(ResponseTemplate::new(200).set_body_json(json!({ "event_id": "$sent" })));
    send_requests(ROOM)
        .respond_with(responder)
        .mount(fixture.homeserver.mock.server())
        .await;
    let timeline = fixture.timeline();
    let mut rows = timeline.rows();
    wait_for_deliveries(&mut rows, &["sent $1: morning"]).await;

    timeline.send(&Draft::from("hello")).await.unwrap();

    wait_for_deliveries(&mut rows, &["sent $1: morning", "sending: hello"]).await;
    held.wait_for_request().await;
    held.release();
    wait_for_deliveries(&mut rows, &["sent $1: morning", "sent $sent: hello"]).await;

    fixture.sync(&[own_text("$sent", SENT + 1000, "hello")]);
    sleep(Duration::from_millis(300)).await;
    assert_eq!(deliveries(rows.rows()), ["sent $1: morning", "sent $sent: hello"]);
}

#[tokio::test]
async fn a_refused_send_is_failed_with_the_servers_answer() {
    let fixture = room_holding(&[text("$1", "mika", SENT, "morning")]).await;
    let sends = mount_sends(&fixture.homeserver.mock, ROOM, "$sent").await;
    sends.refuse("M_FORBIDDEN", "You can't post here");
    let timeline = fixture.timeline();
    let mut rows = timeline.rows();
    wait_for_deliveries(&mut rows, &["sent $1: morning"]).await;

    timeline.send(&Draft::from("hello")).await.unwrap();

    wait_for_deliveries(
        &mut rows,
        &[
            "sent $1: morning",
            "failed refused M_FORBIDDEN You can't post here: hello",
        ],
    )
    .await;
}

#[tokio::test]
async fn a_sent_message_continues_the_accounts_run() {
    // Sent now, so no day label falls between it and the message sent.
    let now = u64::try_from(SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis()).unwrap();
    let fixture = room_holding(&[own_text("$1", now, "morning")]).await;
    mount_sends(&fixture.homeserver.mock, ROOM, "$sent").await;
    let timeline = fixture.timeline();
    let mut rows = timeline.rows();
    wait_for_deliveries(&mut rows, &["sent $1: morning"]).await;

    timeline.send(&Draft::from("hello")).await.unwrap();

    wait_for_deliveries(&mut rows, &["sent $1: morning", "sent $sent: hello"]).await;
    let places: Vec<RunPlace> = rows
        .rows()
        .iter()
        .filter_map(|row| match row {
            TimelineRow::Message(message) => Some(message.place),
            TimelineRow::Day(_) | TimelineRow::Emote(_) => None,
        })
        .collect();
    assert_eq!(places, [RunPlace::Lead, RunPlace::Continued]);
}

#[tokio::test]
async fn a_message_of_spaces_is_sent_as_typed() {
    let fixture = room_holding(&[text("$1", "mika", SENT, "morning")]).await;
    let sends = mount_sends(&fixture.homeserver.mock, ROOM, "$sent").await;
    let timeline = fixture.timeline();
    let mut rows = timeline.rows();

    timeline.send(&Draft::from("  \n ")).await.unwrap();

    wait_for_deliveries(&mut rows, &["sent $1: morning", "sent $sent:   \n "]).await;
    assert_eq!(sends.bodies(), ["  \n "]);
}

#[tokio::test]
async fn a_message_sent_before_the_timeline_opens_is_queued() {
    let fixture = room_holding(&[text("$1", "mika", SENT, "morning")]).await;
    mount_sends(&fixture.homeserver.mock, ROOM, "$sent").await;
    break_timelines(&account(&fixture.core).unwrap()).await.unwrap();
    let timeline = fixture.timeline();
    let states = timeline.states();
    wait_until(async || matches!(states.get().newest, Load::Failed(_))).await;

    let mend = async {
        sleep(Duration::from_millis(100)).await;
        mend_timelines(&account(&fixture.core).unwrap()).await.unwrap();
    };
    let (sent, ()) = timeout(
        Duration::from_secs(5),
        future::join(timeline.send(&Draft::from("hello")), mend),
    )
    .await
    .unwrap();

    sent.unwrap();
    wait_for_deliveries(&mut timeline.rows(), &["sent $1: morning", "sent $sent: hello"]).await;
}

#[tokio::test]
async fn a_message_is_queued_in_a_room_whose_messages_didnt_load() {
    let fixture = room_holding(&[]).await;
    let page = mount_messages(&fixture.homeserver.mock, ROOM, &[], None).await;
    page.fail_with_status(502);
    let sends = mount_sends(&fixture.homeserver.mock, ROOM, "$sent").await;
    let timeline = fixture.timeline();
    let states = timeline.states();
    wait_until(async || matches!(states.get().newest, Load::Failed(_))).await;

    timeline.send(&Draft::from("hello")).await.unwrap();

    wait_for_deliveries(&mut timeline.rows(), &["sent $sent: hello"]).await;
    assert_eq!(sends.bodies(), ["hello"]);
}

#[tokio::test]
async fn sending_after_signing_out_says_the_timeline_ended() {
    let fixture = room_holding(&[text("$1", "mika", SENT, "morning")]).await;
    fixture.homeserver.mount_logout(empty_ok(), 1).await;
    let timeline = fixture.timeline();
    let mut rows = timeline.rows();
    wait_for_deliveries(&mut rows, &["sent $1: morning"]).await;

    account(&fixture.core).unwrap().sign_out().await;
    wait_for_end(&mut rows).await;

    assert_eq!(timeline.send(&Draft::from("hello")).await, Err(QueueError::Ended));
}

/// The unsent message among `rows` that says `body`.
fn unsent(rows: &[TimelineRow], body: &str) -> Unsent {
    rows.iter()
        .find_map(|row| match row {
            TimelineRow::Message(message) => match (&message.delivery, &message.content) {
                (Delivery::Sending(unsent) | Delivery::Failed(unsent, _), MessageContent::Text(text))
                    if text.body == body =>
                {
                    Some(unsent.clone())
                }
                _ => None,
            },
            TimelineRow::Day(_) | TimelineRow::Emote(_) => None,
        })
        .unwrap_or_else(|| panic!("no unsent message says {body}"))
}

/// A room holding Mika's "morning" whose server answers a sent message
/// with the bare status 502.
async fn room_behind_a_stopped_server() -> (Fixture, SendAnswer) {
    let fixture = room_holding(&[text("$1", "mika", SENT, "morning")]).await;
    let sends = mount_sends(&fixture.homeserver.mock, ROOM, "$sent").await;
    sends.fail_with_status(502);
    (fixture, sends)
}

#[tokio::test]
async fn a_message_that_went_unanswered_is_sent_when_its_room_is_opened_again() {
    let (fixture, sends) = room_behind_a_stopped_server().await;
    let timeline = fixture.timeline();
    let mut rows = timeline.rows();
    timeline.send(&Draft::from("hello")).await.unwrap();
    wait_for_deliveries(&mut rows, &["sent $1: morning", "failed unreachable: hello"]).await;
    drop((timeline, rows));

    sends.accept("$sent");
    let timeline = fixture.timeline();
    let mut rows = timeline.rows();
    wait_for_deliveries(&mut rows, &["sent $1: morning", "sent $sent: hello"]).await;
}

#[tokio::test]
async fn a_message_unsent_at_quit_is_sent_at_the_next_launch() {
    let (fixture, sends) = room_behind_a_stopped_server().await;
    let timeline = fixture.timeline();
    let mut rows = timeline.rows();
    timeline.send(&Draft::from("hello")).await.unwrap();
    wait_for_deliveries(&mut rows, &["sent $1: morning", "failed unreachable: hello"]).await;
    drop((timeline, rows));
    let Fixture {
        homeserver,
        core,
        device,
        answer: _,
        members: _,
    } = fixture;
    quit(core).await;
    let asked = sends.bodies().len();

    sends.accept("$sent");
    let core = device.launch().await;
    wait_until(async || sends.bodies().len() > asked).await;
    assert_eq!(sends.bodies().last().map(String::as_str), Some("hello"));
    drop((core, homeserver));
}

#[tokio::test]
async fn a_send_the_server_doesnt_answer_is_failed() {
    let (fixture, _sends) = room_behind_a_stopped_server().await;
    let timeline = fixture.timeline();
    let mut rows = timeline.rows();

    timeline.send(&Draft::from("hello")).await.unwrap();

    wait_for_deliveries(&mut rows, &["sent $1: morning", "failed unreachable: hello"]).await;
}

#[tokio::test]
async fn sending_again_sends_a_refused_message() {
    let fixture = room_holding(&[text("$1", "mika", SENT, "morning")]).await;
    let sends = mount_sends(&fixture.homeserver.mock, ROOM, "$sent").await;
    sends.refuse("M_FORBIDDEN", "You can't post here");
    let timeline = fixture.timeline();
    let mut rows = timeline.rows();
    timeline.send(&Draft::from("hello")).await.unwrap();
    wait_for_deliveries(
        &mut rows,
        &[
            "sent $1: morning",
            "failed refused M_FORBIDDEN You can't post here: hello",
        ],
    )
    .await;

    sends.accept("$sent");
    timeline.send_again(&unsent(rows.rows(), "hello")).await.unwrap();

    wait_for_deliveries(&mut rows, &["sent $1: morning", "sent $sent: hello"]).await;
    assert_eq!(sends.bodies(), ["hello", "hello"]);
}

#[tokio::test]
async fn sending_again_sends_a_message_the_server_didnt_answer() {
    let (fixture, sends) = room_behind_a_stopped_server().await;
    let timeline = fixture.timeline();
    let mut rows = timeline.rows();
    timeline.send(&Draft::from("hello")).await.unwrap();
    wait_for_deliveries(&mut rows, &["sent $1: morning", "failed unreachable: hello"]).await;

    sends.accept("$sent");
    timeline.send_again(&unsent(rows.rows(), "hello")).await.unwrap();

    wait_for_deliveries(&mut rows, &["sent $1: morning", "sent $sent: hello"]).await;
}

#[tokio::test]
async fn a_message_waits_behind_a_failed_one_and_goes_when_it_is_deleted() {
    let fixture = room_holding(&[text("$1", "mika", SENT, "morning")]).await;
    let sends = mount_sends(&fixture.homeserver.mock, ROOM, "$sent").await;
    sends.refuse("M_FORBIDDEN", "You can't post here");
    let timeline = fixture.timeline();
    let mut rows = timeline.rows();
    timeline.send(&Draft::from("one")).await.unwrap();
    let refused = "failed refused M_FORBIDDEN You can't post here: one";
    wait_for_deliveries(&mut rows, &["sent $1: morning", refused]).await;

    sends.accept("$sent");
    timeline.send(&Draft::from("two")).await.unwrap();
    wait_for_deliveries(&mut rows, &["sent $1: morning", refused, "sending: two"]).await;
    sleep(Duration::from_millis(300)).await;
    assert_eq!(sends.bodies(), ["one"]);

    timeline.delete(&unsent(rows.rows(), "one")).await.unwrap();

    wait_for_deliveries(&mut rows, &["sent $1: morning", "sent $sent: two"]).await;
    assert_eq!(sends.bodies(), ["one", "two"]);
}

#[tokio::test]
async fn a_message_waits_behind_an_unanswered_one_and_both_go_when_it_is_sent_again() {
    let (fixture, sends) = room_behind_a_stopped_server().await;
    let timeline = fixture.timeline();
    let mut rows = timeline.rows();
    timeline.send(&Draft::from("one")).await.unwrap();
    let unanswered = "failed unreachable: one";
    wait_for_deliveries(&mut rows, &["sent $1: morning", unanswered]).await;
    let asked = sends.bodies().len();

    sends.accept("$sent");
    timeline.send(&Draft::from("two")).await.unwrap();
    wait_for_deliveries(&mut rows, &["sent $1: morning", unanswered, "sending: two"]).await;
    sleep(Duration::from_millis(300)).await;
    assert_eq!(sends.bodies().len(), asked, "{:?}", sends.bodies());

    timeline.send_again(&unsent(rows.rows(), "one")).await.unwrap();

    wait_until(async || sends.bodies().len() == asked + 2).await;
    assert_eq!(sends.bodies()[asked..], ["one", "two"]);
}

#[tokio::test]
async fn sending_again_or_deleting_a_sent_message_says_it_is_gone() {
    let fixture = room_holding(&[text("$1", "mika", SENT, "morning")]).await;
    let (held, responder) = HeldResponse::new(ResponseTemplate::new(200).set_body_json(json!({ "event_id": "$sent" })));
    send_requests(ROOM)
        .respond_with(responder)
        .mount(fixture.homeserver.mock.server())
        .await;
    let timeline = fixture.timeline();
    let mut rows = timeline.rows();
    timeline.send(&Draft::from("hello")).await.unwrap();
    wait_for_deliveries(&mut rows, &["sent $1: morning", "sending: hello"]).await;
    let hello = unsent(rows.rows(), "hello");
    held.wait_for_request().await;
    held.release();
    wait_for_deliveries(&mut rows, &["sent $1: morning", "sent $sent: hello"]).await;

    assert_eq!(timeline.send_again(&hello).await, Err(QueueError::Gone));
    assert_eq!(timeline.delete(&hello).await, Err(QueueError::Gone));
    assert_eq!(
        deliveries(timeline.rows().rows()),
        ["sent $1: morning", "sent $sent: hello"]
    );
}

#[tokio::test]
async fn a_failed_message_is_there_after_a_restart() {
    let fixture = room_holding(&[text("$1", "mika", SENT, "morning")]).await;
    let sends = mount_sends(&fixture.homeserver.mock, ROOM, "$sent").await;
    sends.refuse("M_FORBIDDEN", "You can't post here");
    let timeline = fixture.timeline();
    let mut rows = timeline.rows();
    timeline.send(&Draft::from("hello")).await.unwrap();
    wait_for_deliveries(
        &mut rows,
        &[
            "sent $1: morning",
            "failed refused M_FORBIDDEN You can't post here: hello",
        ],
    )
    .await;
    drop((timeline, rows));
    let Fixture {
        homeserver,
        core,
        device,
        answer: _,
        members: _,
    } = fixture;
    quit(core).await;

    let core = device.launch().await;
    let states = account(&core).unwrap().rooms().sync().unwrap();
    wait_until(async || matches!(states.get(), SyncState::Ready { reachable: _ })).await;
    let timeline = account(&core)
        .unwrap()
        .rooms()
        .timeline(&RoomId::try_from(ROOM).unwrap())
        .unwrap()
        .unwrap();
    let mut rows = timeline.rows();
    timeout(Duration::from_secs(5), async {
        while !rows
            .rows()
            .iter()
            .any(|row| matches!(row, TimelineRow::Message(message) if matches!(message.delivery, Delivery::Failed(_, SendError::Sdk { message: _ }))))
        {
            assert!(rows.next().await.is_some(), "the rows ended");
        }
    })
    .await
    .unwrap_or_else(|_| panic!("no message failed with the SDK's stored text: {:?}", rows.rows()));

    sends.accept("$sent");
    timeline.send_again(&unsent(rows.rows(), "hello")).await.unwrap();
    wait_for_deliveries(&mut rows, &["sent $1: morning", "sent $sent: hello"]).await;
    drop(homeserver);
}

/// An `m.image` from Mika of `mxc://example.org/{media}`, with `info`.
fn image_event(id: &str, sent: u64, media: &str, info: &Value) -> SyncedEvent {
    event(
        id,
        sent,
        "m.room.message",
        &json!({
            "msgtype": "m.image",
            "body": "image.png",
            "url": format!("mxc://example.org/{media}"),
            "info": info,
        }),
        &json!({}),
    )
}

/// The image `$1` shows, once [`ROOM`]'s timeline holds it.
async fn shown_image(fixture: &Fixture) -> (Timeline, Image) {
    shown_captioned(fixture, "image.png").await
}

/// The image `$1` shows with `caption`, once [`ROOM`]'s timeline holds it.
async fn shown_captioned(fixture: &Fixture, caption: &str) -> (Timeline, Image) {
    let timeline = fixture.timeline();
    let mut list = timeline.rows();
    wait_for_lines(&mut list, &[day(SENT), format!("lead $1 Mika image: {caption}")]).await;
    let image = list
        .rows()
        .iter()
        .find_map(|row| match row {
            TimelineRow::Message(message) => match &message.content {
                MessageContent::Image(image) => Some(image.clone()),
                MessageContent::Text(_) | MessageContent::Notice(_) | MessageContent::Unknown(_) => None,
            },
            TimelineRow::Day(_) | TimelineRow::Emote(_) => None,
        })
        .unwrap();
    (timeline, image)
}

/// Answers requests for `mxc://example.org/{media}` whose path has `kind`
/// (`thumbnail` or `download`) with `answer`.
async fn mount_media(homeserver: &MockHomeserver, kind: &str, media: &str, answer: ResponseTemplate) {
    Mock::given(method("GET"))
        .and(path_regex(format!("/{kind}/example.org/{media}$")))
        .respond_with(answer)
        .mount(homeserver.mock.server())
        .await;
}

#[tokio::test]
async fn an_image_shows_its_caption_size_and_blurhash() {
    let fixture = room_holding(&[image_event(
        "$1",
        SENT,
        "abc",
        &json!({ "w": 1462_u32, "h": 1322_u32, "mimetype": "image/png", "xyz.amorgan.blurhash": "U09?g@Q7000y" }),
    )])
    .await;

    let (_timeline, image) = shown_image(&fixture).await;

    assert_eq!(image.caption, "image.png");
    assert_eq!(image.size.map(|size| (size.width(), size.height())), Some((1462, 1322)));
    assert_eq!(image.blurhash.as_ref().map(Blurhash::as_str), Some("U09?g@Q7000y"));
}

#[tokio::test]
async fn an_images_blurhash_is_read_under_its_stable_name_too() {
    let fixture = room_holding(&[image_event("$1", SENT, "abc", &json!({ "blurhash": "LEHV6nWB2y" }))]).await;

    let (_timeline, image) = shown_image(&fixture).await;

    assert_eq!(image.blurhash.as_ref().map(Blurhash::as_str), Some("LEHV6nWB2y"));
}

#[tokio::test]
async fn an_image_with_a_size_out_of_bounds_has_none() {
    let fixture = room_holding(&[image_event("$1", SENT, "abc", &json!({ "w": 0_u32, "h": 99_999_u32 }))]).await;

    let (_timeline, image) = shown_image(&fixture).await;

    assert_eq!(image.size, None);
}

#[tokio::test]
async fn an_images_preview_is_the_servers_thumbnail_at_the_size_asked() {
    let fixture = room_holding(&[image_event("$1", SENT, "abc", &json!({}))]).await;
    Mock::given(method("GET"))
        .and(path_regex("/thumbnail/example.org/abc$"))
        .and(query_param("width", "400"))
        .and(query_param("height", "320"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(b"thumbnail".to_vec()))
        .mount(fixture.homeserver.mock.server())
        .await;
    let (timeline, image) = shown_image(&fixture).await;

    let bytes = timeline
        .image(&image.media, ImageWanted::Preview(PixelSize::new(400, 320).unwrap()))
        .await;

    assert_eq!(bytes.unwrap(), b"thumbnail");
}

#[tokio::test]
async fn an_images_full_size_is_its_file() {
    let fixture = room_holding(&[image_event("$1", SENT, "abc", &json!({}))]).await;
    mount_media(
        &fixture.homeserver,
        "download",
        "abc",
        ResponseTemplate::new(200).set_body_bytes(b"the file".to_vec()),
    )
    .await;
    let (timeline, image) = shown_image(&fixture).await;

    let bytes = timeline.image(&image.media, ImageWanted::Full).await;

    assert_eq!(bytes.unwrap(), b"the file");
}

#[tokio::test]
async fn a_gifs_preview_is_its_whole_file() {
    for mimetype in ["image/gif", "IMAGE/GIF"] {
        assert_eq!(gif_preview(mimetype).await, b"the gif", "{mimetype}");
    }
}

/// The preview of a GIF whose sender gives `mimetype`, with only its whole
/// file served.
async fn gif_preview(mimetype: &str) -> Vec<u8> {
    let fixture = room_holding(&[image_event(
        "$1",
        SENT,
        "gif",
        &json!({ "w": 400_u32, "h": 300_u32, "mimetype": mimetype }),
    )])
    .await;
    mount_media(
        &fixture.homeserver,
        "download",
        "gif",
        ResponseTemplate::new(200).set_body_bytes(b"the gif".to_vec()),
    )
    .await;
    let (timeline, image) = shown_image(&fixture).await;

    timeline
        .image(&image.media, ImageWanted::Preview(PixelSize::new(400, 300).unwrap()))
        .await
        .unwrap()
}

#[tokio::test]
async fn an_image_the_server_doesnt_have_is_refused_with_its_code() {
    let fixture = room_holding(&[image_event("$1", SENT, "gone", &json!({}))]).await;
    mount_media(
        &fixture.homeserver,
        "download",
        "gone",
        ResponseTemplate::new(404).set_body_json(json!({ "errcode": "M_NOT_FOUND", "error": "Not found" })),
    )
    .await;
    let (timeline, image) = shown_image(&fixture).await;

    let error = timeline.image(&image.media, ImageWanted::Full).await.unwrap_err();

    assert_eq!(
        error,
        MediaError::Refused(Refusal {
            code: "M_NOT_FOUND".to_owned(),
            message: "Not found".to_owned(),
        })
    );
}

#[tokio::test]
async fn an_image_behind_a_failing_proxy_couldnt_be_reached() {
    let fixture = room_holding(&[image_event("$1", SENT, "abc", &json!({}))]).await;
    mount_media(&fixture.homeserver, "download", "abc", ResponseTemplate::new(502)).await;
    let (timeline, image) = shown_image(&fixture).await;

    let error = timeline.image(&image.media, ImageWanted::Full).await.unwrap_err();

    assert_eq!(error, MediaError::CouldntReach(Unreachable::Status { code: 502 }));
}

/// A `moe.loaf.gif` from Mika with `content` besides its `msgtype`.
fn loaf_gif_event(content: &Value) -> SyncedEvent {
    let mut content = content.clone();
    content["msgtype"] = json!("moe.loaf.gif");
    event("$1", SENT, "m.room.message", &content, &json!({}))
}

/// A `moe.loaf.gif` of the GIF at `link`, 480 by 270.
fn loaf_gif_at(link: &str) -> SyncedEvent {
    loaf_gif_event(&json!({
        "body": link,
        "url": link,
        "info": { "w": 480_u32, "h": 270_u32, "mimetype": "image/gif", "size": 4_753_643_u32 },
    }))
}

/// The full image of the `moe.loaf.gif` at `link`, as the timeline fetches
/// it while the device's web serves `served` there.
async fn fetched_loaf_gif(link: &str, served: Result<&[u8], WebPageError>) -> (Result<Vec<u8>, MediaError>, usize) {
    let fixture = room_holding(&[loaf_gif_at(link)]).await;
    let url = Url::parse(link).unwrap();
    match served {
        Ok(bytes) => fixture.device.web_pages.put_image(&url, bytes),
        Err(error) => fixture.device.web_pages.fail(&url, error),
    }
    let (timeline, image) = shown_captioned(&fixture, link).await;
    let bytes = timeline.image(&image.media, ImageWanted::Full).await;
    (bytes, fixture.device.web_pages.fetches())
}

#[tokio::test]
async fn a_loaf_gif_shows_as_an_image_of_its_size() {
    let link = "https://gifs.example.org/api/gif/media/dog/full";
    let fixture = room_holding(&[loaf_gif_at(link)]).await;

    let (_timeline, image) = shown_captioned(&fixture, link).await;

    assert_eq!(image.caption, link);
    assert_eq!(image.size.map(|size| (size.width(), size.height())), Some((480, 270)));
    assert!(image.media.preview_is_full());
}

#[tokio::test]
async fn a_loaf_gif_is_fetched_from_its_link_on_a_subdomain_of_the_accounts_server() {
    let fetched = Box::pin(fetched_loaf_gif(
        "https://gifs.example.org/api/gif/media/dog/full",
        Ok(b"GIF89a"),
    ))
    .await;

    assert_eq!(fetched, (Ok(b"GIF89a".to_vec()), 1));
}

#[tokio::test]
async fn a_loaf_gif_is_fetched_from_the_accounts_server_itself() {
    let fetched = Box::pin(fetched_loaf_gif("https://example.org/dog.gif", Ok(b"GIF89a"))).await;

    assert_eq!(fetched, (Ok(b"GIF89a".to_vec()), 1));
}

#[tokio::test]
async fn a_loaf_gif_on_another_host_isnt_fetched() {
    let fetched = Box::pin(fetched_loaf_gif("https://gifs.example.com/dog.gif", Ok(b"GIF89a"))).await;

    assert_eq!(
        fetched,
        (
            Err(MediaError::OutsideServer {
                host: "gifs.example.com".to_owned(),
                server: "example.org".to_owned(),
            }),
            0
        )
    );
}

#[tokio::test]
async fn a_loaf_gif_on_a_host_ending_in_the_servers_name_isnt_fetched() {
    let fetched = Box::pin(fetched_loaf_gif("https://badexample.org/dog.gif", Ok(b"GIF89a"))).await;

    assert_eq!(
        fetched,
        (
            Err(MediaError::OutsideServer {
                host: "badexample.org".to_owned(),
                server: "example.org".to_owned(),
            }),
            0
        )
    );
}

#[tokio::test]
async fn a_loaf_gif_that_isnt_served_says_why() {
    let refused = WebPageError::Refused {
        host: "gifs.example.org".to_owned(),
        status: 404,
    };

    let fetched = Box::pin(fetched_loaf_gif(
        "https://gifs.example.org/gone.gif",
        Err(refused.clone()),
    ))
    .await;

    assert_eq!(fetched, (Err(MediaError::Web(refused)), 1));
}

#[tokio::test]
async fn a_loaf_gif_with_an_http_link_shows_as_unknown() {
    let link = "http://gifs.example.org/dog.gif";
    let fixture = room_holding(&[loaf_gif_event(&json!({ "body": link, "url": link }))]).await;
    let timeline = fixture.timeline();
    let mut rows = timeline.rows();

    wait_for_lines(
        &mut rows,
        &[day(SENT), "lead $1 Mika unknown: m.room.message".to_owned()],
    )
    .await;
}

#[tokio::test]
async fn a_loaf_gif_with_no_link_shows_as_unknown() {
    let fixture = room_holding(&[loaf_gif_event(&json!({ "body": "dog" }))]).await;
    let timeline = fixture.timeline();
    let mut rows = timeline.rows();

    wait_for_lines(
        &mut rows,
        &[day(SENT), "lead $1 Mika unknown: m.room.message".to_owned()],
    )
    .await;
}

/// The event id of the message row at `index` of `rows`.
fn sent_id(rows: &[TimelineRow], index: usize) -> EventId {
    match &rows[index] {
        TimelineRow::Message(message) => match &message.delivery {
            Delivery::Sent(id) => id.clone(),
            other @ (Delivery::Sending(_) | Delivery::Failed(..)) => panic!("row {index} isn't sent: {other:?}"),
        },
        other @ (TimelineRow::Day(_) | TimelineRow::Emote(_)) => panic!("row {index} isn't a message: {other:?}"),
    }
}

#[tokio::test]
async fn a_messages_source_is_its_event_as_the_server_sent_it() {
    let fixture = room_holding(&[text("$1", "mika", SENT, "morning")]).await;
    let timeline = fixture.timeline();
    let mut rows = timeline.rows();
    wait_for_lines(&mut rows, &[day(SENT), "lead $1 Mika text: morning".to_owned()]).await;

    let source = timeline.source(&sent_id(rows.rows(), 1)).await.unwrap();

    let original: Value = serde_json::from_str(&source.original).unwrap();
    assert_eq!(
        (&original["event_id"], &original["content"]["body"], &original["type"]),
        (&json!("$1"), &json!("morning"), &json!("m.room.message"))
    );
    assert_eq!(source.latest_edit, None);
}

#[tokio::test]
async fn an_edited_messages_source_holds_its_latest_edit() {
    let fixture = room_holding(&[text("$1", "mika", SENT, "mornign")]).await;
    let timeline = fixture.timeline();
    let mut rows = timeline.rows();
    wait_for_lines(&mut rows, &[day(SENT), "lead $1 Mika text: mornign".to_owned()]).await;
    let edit = json!({
        "msgtype": "m.text",
        "body": "* morning",
        "m.new_content": { "msgtype": "m.text", "body": "morning" },
        "m.relates_to": { "rel_type": "m.replace", "event_id": "$1" },
    });
    fixture.sync(&[event("$2", SENT + 1000, "m.room.message", &edit, &json!({}))]);
    wait_for_lines(&mut rows, &[day(SENT), "lead $1 Mika text: morning".to_owned()]).await;

    let source = timeline.source(&sent_id(rows.rows(), 1)).await.unwrap();

    let latest: Value = serde_json::from_str(&source.latest_edit.unwrap()).unwrap();
    assert_eq!(latest["event_id"], json!("$2"));
}

#[tokio::test]
async fn a_deleted_messages_source_isnt_held() {
    let fixture = room_holding(&[text("$1", "mika", SENT, "morning")]).await;
    let timeline = fixture.timeline();
    let mut rows = timeline.rows();
    wait_for_lines(&mut rows, &[day(SENT), "lead $1 Mika text: morning".to_owned()]).await;
    let id = sent_id(rows.rows(), 1);
    fixture.sync(&[event(
        "$3",
        SENT + 1000,
        "m.room.redaction",
        &json!({ "redacts": "$1" }),
        &json!({ "redacts": "$1" }),
    )]);
    wait_for_lines(&mut rows, &[]).await;

    assert_eq!(timeline.source(&id).await, Err(SourceError::NotHeld));
}

#[tokio::test]
async fn a_sent_messages_source_waits_for_the_servers_copy() {
    let fixture = room_holding(&[text("$1", "mika", SENT, "morning")]).await;
    mount_sends(&fixture.homeserver.mock, ROOM, "$sent").await;
    let timeline = fixture.timeline();
    let mut rows = timeline.rows();
    wait_for_deliveries(&mut rows, &["sent $1: morning"]).await;
    timeline.send(&Draft::from("hello")).await.unwrap();
    wait_for_deliveries(&mut rows, &["sent $1: morning", "sent $sent: hello"]).await;

    let source = timeline.source(&sent_id(rows.rows(), 3)).await;

    assert_eq!(source, Err(SourceError::NotEchoed));
}

/// The first notice in `rows`.
fn first_notice(rows: &[TimelineRow]) -> Notice {
    rows.iter()
        .find_map(|row| match row {
            TimelineRow::Message(message) => match &message.content {
                MessageContent::Notice(notice) => Some(notice.clone()),
                MessageContent::Text(_) | MessageContent::Image(_) | MessageContent::Unknown(_) => None,
            },
            TimelineRow::Day(_) | TimelineRow::Emote(_) => None,
        })
        .unwrap()
}

#[tokio::test]
async fn an_emote_in_html_carries_its_formatted_text() {
    let content = json!({
        "msgtype": "m.emote",
        "body": "waves **hard**",
        "format": "org.matrix.custom.html",
        "formatted_body": "waves <strong>hard</strong>",
    });
    let fixture = room_holding(&[event("$1", SENT, "m.room.message", &content, &json!({}))]).await;
    let timeline = fixture.timeline();
    let mut rows = timeline.rows();
    wait_for_lines(&mut rows, &[day(SENT), "emote $1 Mika waves **hard**".to_owned()]).await;

    let formatted = rows
        .rows()
        .iter()
        .find_map(|row| match row {
            TimelineRow::Emote(emote) => emote.formatted.clone(),
            TimelineRow::Day(_) | TimelineRow::Message(_) => None,
        })
        .unwrap();

    assert_eq!(formatted.html(|_| false), "waves <strong>hard</strong>");
}

#[tokio::test]
async fn a_notice_in_html_carries_its_formatted_text() {
    let embed = "<blockquote><p><strong>r/ClaudeAI</strong></p></blockquote>";
    let content = json!({
        "msgtype": "m.notice",
        "body": "| ## r/ClaudeAI",
        "format": "org.matrix.custom.html",
        "formatted_body": embed,
    });
    let fixture = room_holding(&[event("$1", SENT, "m.room.message", &content, &json!({}))]).await;
    let timeline = fixture.timeline();
    let mut rows = timeline.rows();
    wait_for_lines(
        &mut rows,
        &[day(SENT), "lead $1 Mika notice: | ## r/ClaudeAI".to_owned()],
    )
    .await;

    let formatted = first_notice(rows.rows()).formatted.unwrap();

    assert_eq!(formatted.html(|_| false), embed);
}

#[tokio::test]
async fn a_notice_with_only_a_body_has_no_formatted_text() {
    let fixture = room_holding(&[said("$1", "mika", SENT, "m.notice", "plain")]).await;
    let timeline = fixture.timeline();
    let mut rows = timeline.rows();
    wait_for_lines(&mut rows, &[day(SENT), "lead $1 Mika notice: plain".to_owned()]).await;

    assert_eq!(first_notice(rows.rows()).formatted, None);
}

/// OOYE's bridge to a Discord channel: its bot is `@_ooye_bot:example.org`.
fn ooye_bridge(id: &str, sent: u64) -> SyncedEvent {
    let content = json!({
        "bridgebot": "@_ooye_bot:example.org",
        "protocol": { "id": "discord", "displayname": "Discord" },
        "channel": { "id": "1", "displayname": "general" },
    });
    event(
        id,
        sent,
        "uk.half-shot.bridge",
        &content,
        &json!({ "state_key": "moe.cadence.ooye://discord/1/1" }),
    )
}

/// Message `id` in `rows`, when they hold it.
fn message<'rows>(rows: &'rows [TimelineRow], id: &str) -> Option<&'rows Message> {
    rows.iter().find_map(|row| match row {
        TimelineRow::Message(message) if message.id() == id => Some(message),
        TimelineRow::Message(_) | TimelineRow::Day(_) | TimelineRow::Emote(_) => None,
    })
}

#[tokio::test]
async fn a_message_from_a_bridges_namespace_carries_its_network() {
    let fixture = room_holding(&[
        said("$1", "_ooye_juno", SENT, "m.text", "from discord"),
        said("$2", "mika", SENT.saturating_add(1), "m.text", "from matrix"),
    ])
    .await;
    mount_room_state(&fixture.homeserver.mock, ROOM, &[ooye_bridge("$0", SENT)]).await;
    let timeline = fixture.timeline();
    let mut rows = timeline.rows();

    let from_discord = |rows: &[TimelineRow]| {
        message(rows, "$1").is_some_and(|message| message.sender.network == Some(Network::Discord))
    };
    timeout(Duration::from_secs(5), async {
        while !from_discord(rows.rows()) {
            assert!(
                rows.next().await.is_some(),
                "the rows ended at {:?}",
                lines(rows.rows())
            );
        }
    })
    .await
    .unwrap();

    assert_eq!(message(rows.rows(), "$2").unwrap().sender.network, None);
}

/// A link whose site the server previews.
const BREAD: &str = "https://loaf.moe/bread";
/// Tenor's page for the dog, and its GIF.
const DOG_PAGE: &str = "https://tenor.com/view/stagger-dog";
const DOG_GIF: &str = "https://media1.tenor.com/m/x/dog.gif";

fn lone(link: &str) -> LoneLink {
    LoneLink::of(link).unwrap()
}

/// Has the server answer every request for a link's preview with
/// `answer`, `times` times when given.
async fn mount_preview(fixture: &Fixture, answer: ResponseTemplate, times: Option<u64>) {
    let mock = Mock::given(method("GET"))
        .and(path_regex("/preview_url$"))
        .respond_with(answer);
    match times {
        Some(times) => mock.expect(times),
        None => mock,
    }
    .mount(fixture.homeserver.mock.server())
    .await;
}

/// Tenor's page for the dog, offering its GIF at 400 × 300.
fn put_up_the_dog(fixture: &Fixture) {
    fixture.device.web_pages.put_page(
        &Url::parse(DOG_PAGE).unwrap(),
        r#"<head><meta property="og:image" content="https://media1.tenor.com/m/x/dog.gif">
        <meta property="og:image:width" content="400"><meta property="og:image:height" content="300"></head>"#,
    );
}

/// What the server answers when its rules don't let it preview a site.
fn not_allowed() -> ResponseTemplate {
    ResponseTemplate::new(403).set_body_json(json!({ "errcode": "M_UNKNOWN", "error": "IP address blocked" }))
}

#[tokio::test]
async fn a_servers_preview_of_a_link_is_its_card() {
    let fixture = room_holding(&[]).await;
    mount_preview(
        &fixture,
        ResponseTemplate::new(200).set_body_json(json!({
            "og:site_name": "Loaf",
            "og:title": "Bread",
            "og:description": "All about bread.",
            "og:image": "mxc://example.org/abc",
            "og:image:width": 400_u32,
            "og:image:height": 300_u32,
        })),
        None,
    )
    .await;
    mount_media(
        &fixture.homeserver,
        "download",
        "abc",
        ResponseTemplate::new(200).set_body_bytes(b"png".to_vec()),
    )
    .await;
    let timeline = fixture.timeline();

    let Ok(LinkPreview::Card(card)) = fixture
        .core
        .links()
        .preview(&lone(BREAD), &timeline.server_previews())
        .await
    else {
        panic!("no card");
    };
    let image = card.image.unwrap();
    let bytes = timeline.image(&image.media, ImageWanted::Full).await.unwrap();

    assert_eq!(
        (card.site.as_deref(), card.title.as_deref(), card.description.as_deref()),
        (Some("Loaf"), Some("Bread"), Some("All about bread."))
    );
    assert_eq!((image.size, bytes), (PixelSize::new(400, 300), b"png".to_vec()));
}

#[tokio::test]
async fn a_servers_preview_with_no_title_and_no_image_is_none() {
    let fixture = room_holding(&[]).await;
    mount_preview(
        &fixture,
        ResponseTemplate::new(200).set_body_json(json!({ "og:description": "words" })),
        None,
    )
    .await;
    let timeline = fixture.timeline();

    let preview = fixture
        .core
        .links()
        .preview(&lone(BREAD), &timeline.server_previews())
        .await;

    assert_eq!(
        preview,
        Err(LinkPreviewError::NothingToShow {
            host: "loaf.moe".to_owned()
        })
    );
}

#[tokio::test]
async fn a_link_the_server_wont_preview_has_none_and_its_page_isnt_fetched() {
    let fixture = room_holding(&[]).await;
    mount_preview(&fixture, not_allowed(), None).await;
    let timeline = fixture.timeline();

    let preview = fixture
        .core
        .links()
        .preview(
            &lone("https://www.youtube.com/watch?v=BKKlHmMZJmQ"),
            &timeline.server_previews(),
        )
        .await;

    assert_eq!(
        (preview, fixture.device.web_pages.fetches()),
        (
            Err(LinkPreviewError::NothingToShow {
                host: "www.youtube.com".to_owned()
            }),
            0
        )
    );
}

#[tokio::test]
async fn a_gif_site_the_server_wont_preview_shows_its_pages_gif() {
    let fixture = room_holding(&[]).await;
    mount_preview(&fixture, not_allowed(), None).await;
    put_up_the_dog(&fixture);
    let timeline = fixture.timeline();

    let preview = fixture
        .core
        .links()
        .preview(&lone(DOG_PAGE), &timeline.server_previews())
        .await;

    assert_eq!(
        preview,
        Ok(LinkPreview::Gif(PageImage {
            url: Url::parse(DOG_GIF).unwrap(),
            size: PixelSize::new(400, 300),
        }))
    );
}

#[tokio::test]
async fn a_gif_site_the_server_previews_shows_the_servers_card() {
    let fixture = room_holding(&[]).await;
    mount_preview(
        &fixture,
        ResponseTemplate::new(200).set_body_json(json!({ "og:title": "Stagger dog" })),
        None,
    )
    .await;
    put_up_the_dog(&fixture);
    let timeline = fixture.timeline();

    let preview = fixture
        .core
        .links()
        .preview(&lone(DOG_PAGE), &timeline.server_previews())
        .await;

    assert!(matches!(preview, Ok(LinkPreview::Card(_))));
    assert_eq!(fixture.device.web_pages.fetches(), 0);
}

#[tokio::test]
async fn a_gif_sites_page_that_cant_be_fetched_has_no_preview() {
    let fixture = room_holding(&[]).await;
    mount_preview(&fixture, not_allowed(), None).await;
    fixture.device.web_pages.fail(
        &Url::parse(DOG_PAGE).unwrap(),
        WebPageError::Refused {
            host: "tenor.com".to_owned(),
            status: 404,
        },
    );
    let timeline = fixture.timeline();

    let preview = fixture
        .core
        .links()
        .preview(&lone(DOG_PAGE), &timeline.server_previews())
        .await;

    assert_eq!(
        preview,
        Err(LinkPreviewError::NothingToShow {
            host: "tenor.com".to_owned()
        })
    );
}

#[tokio::test]
async fn with_previews_off_no_preview_is_asked_for() {
    let fixture = room_holding(&[]).await;
    mount_preview(&fixture, not_allowed(), Some(0)).await;
    put_up_the_dog(&fixture);
    fixture
        .core
        .settings()
        .set_link_previews(LinkPreviews::Off)
        .await
        .unwrap();
    let timeline = fixture.timeline();

    let preview = fixture
        .core
        .links()
        .preview(&lone(DOG_PAGE), &timeline.server_previews())
        .await;

    assert_eq!(
        (preview, fixture.device.web_pages.fetches()),
        (Err(LinkPreviewError::Off), 0)
    );
}

#[tokio::test]
async fn a_preview_once_found_is_kept_for_the_session() {
    let fixture = room_holding(&[]).await;
    mount_preview(
        &fixture,
        ResponseTemplate::new(200).set_body_json(json!({ "og:title": "Bread" })),
        Some(1),
    )
    .await;
    let timeline = fixture.timeline();

    for _ in 0..2_u8 {
        fixture
            .core
            .links()
            .preview(&lone(BREAD), &timeline.server_previews())
            .await
            .unwrap();
    }
}

#[tokio::test]
async fn a_lone_link_from_discord_isnt_previewed_and_one_from_matrix_is() {
    let fixture = room_holding(&[
        said("$1", "_ooye_juno", SENT, "m.text", BREAD),
        said("$2", "mika", SENT.saturating_add(1), "m.text", BREAD),
    ])
    .await;
    mount_room_state(&fixture.homeserver.mock, ROOM, &[ooye_bridge("$0", SENT)]).await;
    let timeline = fixture.timeline();
    let mut rows = timeline.rows();

    let from_discord = |rows: &[TimelineRow]| {
        message(rows, "$1").is_some_and(|message| message.sender.network == Some(Network::Discord))
    };
    timeout(Duration::from_secs(5), async {
        while !from_discord(rows.rows()) {
            assert!(
                rows.next().await.is_some(),
                "the rows ended at {:?}",
                lines(rows.rows())
            );
        }
    })
    .await
    .unwrap();

    assert_eq!(message(rows.rows(), "$1").unwrap().previewed_link(), None);
    assert_eq!(message(rows.rows(), "$2").unwrap().previewed_link(), Some(lone(BREAD)));
}

/// `user`'s membership in [`ROOM`]'s state, joined as `name`, with
/// `before` as the name it replaced.
fn joined_as(id: &str, sent: u64, user: &str, name: &str, before: Option<&str>) -> SyncedEvent {
    let mut more = json!({ "state_key": user });
    if let Some(before) = before {
        more["unsigned"] = json!({ "prev_content": { "membership": "join", "displayname": before } });
    }
    event(
        id,
        sent,
        "m.room.member",
        &json!({ "membership": "join", "displayname": name }),
        &more,
    )
}

/// The HTML of the first notice in `rows`, when it has formatted text,
/// its spoilers covered.
fn notice_html(rows: &[TimelineRow]) -> Option<String> {
    rows.iter().find_map(|row| match row {
        TimelineRow::Message(message) => match &message.content {
            MessageContent::Notice(notice) => notice.formatted.as_ref().map(|formatted| formatted.html(|_| false)),
            MessageContent::Text(_) | MessageContent::Image(_) | MessageContent::Unknown(_) => None,
        },
        TimelineRow::Day(_) | TimelineRow::Emote(_) => None,
    })
}

/// Waits until the first notice in `rows` reads `html`.
async fn wait_for_notice(rows: &mut LiveList<TimelineRow>, html: &str) {
    timeout(Duration::from_secs(5), async {
        while notice_html(rows.rows()).as_deref() != Some(html) {
            assert!(
                rows.next().await.is_some(),
                "the notice ended as {:?}",
                notice_html(rows.rows())
            );
        }
    })
    .await
    .unwrap();
}

/// A notice mentioning Mika.
fn mentioning_mika(id: &str, sent: u64) -> SyncedEvent {
    let content = json!({
        "msgtype": "m.notice",
        "body": "ask mika",
        "format": "org.matrix.custom.html",
        "formatted_body": r#"ask <a href="https://matrix.to/#/@mika:example.org">mika</a>"#,
    });
    event(id, sent, "m.room.message", &content, &json!({}))
}

#[tokio::test]
async fn a_mention_reads_the_name_the_room_state_gives() {
    let fixture = room_holding(&[mentioning_mika("$1", SENT)]).await;
    mount_room_state(
        &fixture.homeserver.mock,
        ROOM,
        &[joined_as("$0", SENT, "@mika:example.org", "Mika Ito", None)],
    )
    .await;
    let timeline = fixture.timeline();
    let mut rows = timeline.rows();

    wait_for_notice(
        &mut rows,
        r#"ask <span data-mention><a href="https://matrix.to/#/@mika:example.org">@Mika Ito</a></span>"#,
    )
    .await;
}

#[tokio::test]
async fn a_mention_reads_the_name_its_person_took_since() {
    let fixture = room_holding(&[mentioning_mika("$1", SENT)]).await;
    mount_room_state(
        &fixture.homeserver.mock,
        ROOM,
        &[joined_as("$0", SENT, "@mika:example.org", "Mika Ito", None)],
    )
    .await;
    let timeline = fixture.timeline();
    let mut rows = timeline.rows();
    wait_for_notice(
        &mut rows,
        r#"ask <span data-mention><a href="https://matrix.to/#/@mika:example.org">@Mika Ito</a></span>"#,
    )
    .await;

    fixture.sync(&[
        mentioning_mika("$1", SENT),
        joined_as(
            "$2",
            SENT.saturating_add(1),
            "@mika:example.org",
            "Miko",
            Some("Mika Ito"),
        ),
    ]);

    wait_for_notice(
        &mut rows,
        r#"ask <span data-mention><a href="https://matrix.to/#/@mika:example.org">@Miko</a></span>"#,
    )
    .await;
}

/// [`room_holding`], with the account among its members, which the SDK
/// needs to tell what mentions it.
async fn room_with_you(events: &[SyncedEvent]) -> Fixture {
    room_among(
        vec![
            ("@mika:example.org", "Mika"),
            ("@juno:example.org", "Juno"),
            ("@alice:example.org", "Alice"),
        ],
        events,
    )
    .await
}

/// A message of `msgtype` from Mika whose `m.mentions` names `user`.
fn naming(id: &str, sent: u64, msgtype: &str, user: &str) -> SyncedEvent {
    let content = json!({
        "msgtype": msgtype,
        "body": "hey",
        "m.mentions": { "user_ids": [user] },
    });
    event(id, sent, "m.room.message", &content, &json!({}))
}

#[tokio::test]
async fn a_message_naming_the_account_mentions_you() {
    let fixture = room_with_you(&[
        naming("$1", SENT, "m.text", "@alice:example.org"),
        naming("$2", SENT.saturating_add(1), "m.text", "@juno:example.org"),
    ])
    .await;
    let timeline = fixture.timeline();
    let mut rows = timeline.rows();
    wait_until(async || message(rows.rows(), "$2").is_some() || rows.next().await.is_none()).await;

    assert!(message(rows.rows(), "$1").unwrap().mentions_you);
    assert!(!message(rows.rows(), "$2").unwrap().mentions_you);
}

#[tokio::test]
async fn an_emote_naming_the_account_mentions_you() {
    let fixture = room_with_you(&[naming("$1", SENT, "m.emote", "@alice:example.org")]).await;
    let timeline = fixture.timeline();
    let mut rows = timeline.rows();
    wait_until(async || {
        rows.rows().iter().any(|row| matches!(row, TimelineRow::Emote(_))) || rows.next().await.is_none()
    })
    .await;

    let emote = rows.rows().iter().find_map(|row| match row {
        TimelineRow::Emote(emote) => Some(emote.clone()),
        TimelineRow::Day(_) | TimelineRow::Message(_) => None,
    });
    assert!(emote.unwrap().mentions_you);
}

/// A message to Mika: "hi Mika".
fn to_mika() -> Draft {
    Draft::new(vec![
        DraftPart::Text("hi ".to_owned()),
        DraftPart::Mention {
            user: UserId::try_from("@mika:example.org").unwrap(),
            name: "Mika".to_owned(),
        },
    ])
}

#[tokio::test]
async fn a_message_that_mentions_someone_links_and_names_them() {
    let fixture = room_holding(&[]).await;
    let sends = mount_sends(&fixture.homeserver.mock, ROOM, "$sent").await;
    let timeline = fixture.timeline();

    timeline.send(&to_mika()).await.unwrap();

    wait_for_deliveries(&mut timeline.rows(), &["sent $sent: hi Mika"]).await;
    let sent = sends.contents();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["format"], "org.matrix.custom.html");
    assert_eq!(
        sent[0]["formatted_body"],
        r#"hi <a href="https://matrix.to/#/@mika:example.org">Mika</a>"#
    );
    assert_eq!(sent[0]["m.mentions"], json!({ "user_ids": ["@mika:example.org"] }));
}

#[tokio::test]
async fn a_message_that_mentions_nobody_goes_as_plain_text_naming_nobody() {
    let fixture = room_holding(&[]).await;
    let sends = mount_sends(&fixture.homeserver.mock, ROOM, "$sent").await;
    let timeline = fixture.timeline();

    timeline.send(&Draft::from("hi mika")).await.unwrap();

    wait_for_deliveries(&mut timeline.rows(), &["sent $sent: hi mika"]).await;
    let sent = sends.contents();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].get("formatted_body"), None);
    assert_eq!(sent[0]["m.mentions"], json!({}));
}

#[tokio::test]
async fn a_message_still_sending_shows_its_mentions() {
    let fixture = room_holding(&[]).await;
    let (_held, responder) =
        HeldResponse::new(ResponseTemplate::new(200).set_body_json(json!({ "event_id": "$sent" })));
    send_requests(ROOM)
        .respond_with(responder)
        .mount(fixture.homeserver.mock.server())
        .await;
    let timeline = fixture.timeline();
    let mut rows = timeline.rows();

    timeline.send(&to_mika()).await.unwrap();

    wait_for_deliveries(&mut rows, &["sending: hi Mika"]).await;
    let formatted = rows.rows().iter().find_map(|row| match row {
        TimelineRow::Message(message) => match &message.content {
            MessageContent::Text(text) => text.formatted.clone(),
            MessageContent::Notice(_) | MessageContent::Image(_) | MessageContent::Unknown(_) => None,
        },
        TimelineRow::Day(_) | TimelineRow::Emote(_) => None,
    });
    assert_eq!(
        formatted.unwrap().html(|_| false),
        r#"hi <span data-mention><a href="https://matrix.to/#/@mika:example.org">@Mika</a></span>"#
    );
}

/// Who `timeline` offers to mention, as `user name` lines.
fn people(timeline: &Timeline) -> Vec<String> {
    timeline
        .people()
        .iter()
        .map(|person: &Person| format!("{} {}", person.user.as_str(), person.shown()))
        .collect()
}

#[tokio::test]
async fn the_people_to_mention_are_the_members_and_the_latest_speaker_first() {
    let fixture = room_holding(&[]).await;
    mount_room_state(
        &fixture.homeserver.mock,
        ROOM,
        &[
            joined_as("$a", SENT, "@mika:example.org", "Mika", None),
            joined_as("$b", SENT, "@juno:example.org", "Juno", None),
            joined_as("$c", SENT, "@alice:example.org", "Alice", None),
        ],
    )
    .await;
    let timeline = fixture.timeline();
    let wanted = [
        "@alice:example.org Alice",
        "@juno:example.org Juno",
        "@mika:example.org Mika",
    ];
    wait_until(async || people(&timeline) == wanted).await;

    fixture.sync(&[text("$1", "mika", SENT, "morning")]);

    let wanted = [
        "@mika:example.org Mika",
        "@alice:example.org Alice",
        "@juno:example.org Juno",
    ];
    wait_until(async || people(&timeline) == wanted).await;
}

/// Juno's text `body`, replying to `to`.
fn reply(id: &str, sent: u64, to: &str, body: &str) -> SyncedEvent {
    SyncedEvent::raw(json!({
        "type": "m.room.message",
        "event_id": id,
        "sender": "@juno:example.org",
        "origin_server_ts": sent,
        "content": {
            "msgtype": "m.text",
            "body": body,
            "m.relates_to": { "m.in_reply_to": { "event_id": to } },
        },
    }))
}

/// What the row of the message `id` shows of the message it replies to.
fn quoted(rows: &[TimelineRow], id: &str) -> Option<Quoted> {
    rows.iter().find_map(|row| match row {
        TimelineRow::Message(message) if message.id() == id => message.reply.as_ref().map(|reply| reply.quoted.clone()),
        TimelineRow::Message(_) | TimelineRow::Day(_) | TimelineRow::Emote(_) => None,
    })
}

/// Waits until the row of the reply `id` shows what `wanted` accepts.
async fn wait_for_quote(timeline: &Timeline, id: &str, wanted: impl Fn(&Quoted) -> bool) {
    Box::pin(quote_when(timeline, id, |quoted| wanted(quoted).then_some(()))).await;
}

/// Waits until `pick` takes something from what the row of the reply
/// `id` shows, and gives it.
async fn quote_when<T>(timeline: &Timeline, id: &str, pick: impl Fn(&Quoted) -> Option<T>) -> T {
    let mut rows = timeline.rows();
    let reached = timeout(Duration::from_secs(5), async {
        loop {
            if let Some(found) = quoted(rows.rows(), id).as_ref().and_then(&pick) {
                return found;
            }
            assert!(rows.next().await.is_some(), "the rows ended");
        }
    })
    .await;
    reached.unwrap_or_else(|_| panic!("{id} never quoted as wanted; it quotes {:?}", quoted(rows.rows(), id)))
}

/// The excerpt a reply to `replied`, held in the room, shows.
async fn excerpt_of(replied: SyncedEvent) -> Excerpt {
    let fixture = room_holding(&[replied, reply("$2", SENT + 1000, "$1", "what")]).await;
    let timeline = fixture.timeline();
    quote_when(&timeline, "$2", |quoted| match quoted {
        Quoted::Message { sender: _, excerpt } => Some(excerpt.clone()),
        Quoted::Loading | Quoted::Deleted | Quoted::Failed(_) => None,
    })
    .await
}

#[tokio::test]
async fn a_reply_to_a_held_message_quotes_its_sender_and_words() {
    let fixture = room_holding(&[
        text("$1", "mika", SENT, "Hey can we fork OOYE"),
        reply("$2", SENT + 1000, "$1", "Why lol?"),
    ])
    .await;
    let timeline = fixture.timeline();

    wait_for_quote(&timeline, "$2", |quoted| {
        matches!(quoted, Quoted::Message { sender, excerpt }
            if sender.id.as_str() == "@mika:example.org"
                && sender.name.as_deref() == Some("Mika")
                && *excerpt == Excerpt::Words("Hey can we fork OOYE".to_owned()))
    })
    .await;
}

#[tokio::test]
async fn a_reply_to_a_message_not_held_quotes_it_once_fetched() {
    let fixture = room_holding(&[reply("$2", SENT + 1000, "$0", "Why lol?")]).await;
    let earlier = text("$0", "mika", SENT, "Hey can we fork OOYE");
    mount_event(
        &fixture.homeserver.mock,
        ROOM,
        "$0",
        ResponseTemplate::new(200).set_body_json(earlier.to_json()),
    )
    .await;
    let timeline = fixture.timeline();

    wait_for_quote(&timeline, "$2", |quoted| {
        matches!(quoted, Quoted::Message { sender: _, excerpt }
            if *excerpt == Excerpt::Words("Hey can we fork OOYE".to_owned()))
    })
    .await;
}

#[tokio::test]
async fn a_replied_to_message_the_server_refuses_is_failed_and_asked_for_once() {
    let fixture = room_holding(&[reply("$2", SENT + 1000, "$0", "Why lol?")]).await;
    mount_event(
        &fixture.homeserver.mock,
        ROOM,
        "$0",
        ResponseTemplate::new(404).set_body_json(json!({ "errcode": "M_NOT_FOUND", "error": "Event not found." })),
    )
    .await;
    let timeline = fixture.timeline();
    wait_for_quote(&timeline, "$2", |quoted| {
        matches!(quoted, Quoted::Failed(LoadError::Refused(_)))
    })
    .await;

    fixture.sync(&[text("$3", "mika", SENT + 2000, "anyone?")]);
    let mut rows = timeline.rows();
    wait_for_lines(
        &mut rows,
        &[
            day(SENT),
            "lead $2 Juno text: Why lol?".to_owned(),
            "lead $3 Mika text: anyone?".to_owned(),
        ],
    )
    .await;
    sleep(Duration::from_millis(200)).await;

    assert_eq!(event_requests(&fixture.homeserver.mock, ROOM, "$0").await, 1);
}

#[tokio::test]
async fn a_reply_to_a_deleted_message_says_so() {
    let fixture = room_holding(&[
        text("$1", "mika", SENT, "oops"),
        event(
            "$r",
            SENT + 500,
            "m.room.redaction",
            &json!({ "redacts": "$1" }),
            &json!({ "redacts": "$1" }),
        ),
        reply("$2", SENT + 1000, "$1", "what was that"),
    ])
    .await;
    let timeline = fixture.timeline();

    wait_for_quote(&timeline, "$2", |quoted| *quoted == Quoted::Deleted).await;
}

#[tokio::test]
async fn an_excerpt_is_one_line() {
    let excerpt = Box::pin(excerpt_of(text("$1", "mika", SENT, "Hey can we\n\nfork  OOYE"))).await;
    assert_eq!(excerpt, Excerpt::Words("Hey can we fork OOYE".to_owned()));
}

#[tokio::test]
async fn an_excerpt_covers_a_spoiler() {
    let content = json!({
        "msgtype": "m.text",
        "body": "she lives",
        "format": "org.matrix.custom.html",
        "formatted_body": "the end: <span data-mx-spoiler>she lives</span>",
    });
    let excerpt = Box::pin(excerpt_of(event("$1", SENT, "m.room.message", &content, &json!({})))).await;
    assert_eq!(excerpt, Excerpt::Words("the end: [spoiler]".to_owned()));
}

#[tokio::test]
async fn an_emotes_excerpt_is_its_action() {
    let excerpt = Box::pin(excerpt_of(said("$1", "mika", SENT, "m.emote", "waves"))).await;
    assert_eq!(excerpt, Excerpt::Emote("waves".to_owned()));
}

#[tokio::test]
async fn an_images_excerpt_says_image() {
    let excerpt = Box::pin(excerpt_of(image_event("$1", SENT, "pic", &json!({})))).await;
    assert_eq!(excerpt, Excerpt::Image);
}

/// The room holding `events`, sends answered.
async fn showing(events: &[SyncedEvent]) -> (Fixture, SendAnswer) {
    let fixture = room_holding(events).await;
    let sends = mount_sends(&fixture.homeserver.mock, ROOM, "$sent").await;
    (fixture, sends)
}

/// The rows of `timeline` once the message `id` shows.
async fn rows_showing(timeline: &Timeline, id: &str) -> Vec<TimelineRow> {
    let mut rows = timeline.rows();
    wait_until(async || {
        rows.rows()
            .iter()
            .any(|row| matches!(row, TimelineRow::Message(message) if message.id() == id))
            || rows.next().await.is_none()
    })
    .await;
    rows.rows().to_vec()
}

/// The event id of the message `id` of `timeline`, once it shows.
async fn held(timeline: &Timeline, id: &str) -> EventId {
    let rows = rows_showing(timeline, id).await;
    let index = rows
        .iter()
        .position(|row| matches!(row, TimelineRow::Message(message) if message.id() == id))
        .unwrap();
    sent_id(&rows, index)
}

#[tokio::test]
async fn a_reply_names_the_message_it_answers() {
    let (fixture, sends) = showing(&[text("$1", "mika", SENT, "morning")]).await;
    let timeline = fixture.timeline();
    let to = held(&timeline, "$1").await;

    timeline
        .send(&Draft::from("hi").in_reply_to(to, Ping::Author))
        .await
        .unwrap();

    wait_until(async || !sends.contents().is_empty()).await;
    assert_eq!(sends.contents()[0]["m.relates_to"]["m.in_reply_to"]["event_id"], "$1");
}

#[tokio::test]
async fn a_reply_that_pings_mentions_its_author_beside_the_drafts_own() {
    let (fixture, sends) = showing(&[text("$1", "juno", SENT, "morning")]).await;
    let timeline = fixture.timeline();
    let to = held(&timeline, "$1").await;

    timeline.send(&to_mika().in_reply_to(to, Ping::Author)).await.unwrap();

    wait_until(async || !sends.contents().is_empty()).await;
    let mut mentioned: Vec<String> =
        serde_json::from_value(sends.contents()[0]["m.mentions"]["user_ids"].clone()).unwrap();
    mentioned.sort();
    assert_eq!(mentioned, ["@juno:example.org", "@mika:example.org"]);
}

#[tokio::test]
async fn a_quiet_reply_leaves_its_author_unmentioned() {
    let (fixture, sends) = showing(&[text("$1", "juno", SENT, "morning")]).await;
    let timeline = fixture.timeline();
    let to = held(&timeline, "$1").await;

    timeline.send(&to_mika().in_reply_to(to, Ping::Quiet)).await.unwrap();

    wait_until(async || !sends.contents().is_empty()).await;
    assert_eq!(
        sends.contents()[0]["m.mentions"],
        json!({ "user_ids": ["@mika:example.org"] })
    );
}

#[tokio::test]
async fn a_reply_to_the_accounts_own_message_mentions_nobody() {
    let (fixture, sends) = showing(&[own_text("$1", SENT, "morning")]).await;
    let timeline = fixture.timeline();
    let to = held(&timeline, "$1").await;

    timeline
        .send(&Draft::from("hi").in_reply_to(to, Ping::Author))
        .await
        .unwrap();

    wait_until(async || !sends.contents().is_empty()).await;
    assert_eq!(sends.contents()[0]["m.mentions"], json!({}));
}

#[tokio::test]
async fn a_reply_to_a_message_the_server_wont_give_isnt_queued() {
    let (fixture, sends) = showing(&[reply("$2", SENT, "$gone", "what?")]).await;
    mount_event(
        &fixture.homeserver.mock,
        ROOM,
        "$gone",
        ResponseTemplate::new(404).set_body_json(json!({
            "errcode": "M_NOT_FOUND",
            "error": "Event not found.",
        })),
    )
    .await;
    let timeline = fixture.timeline();
    let to = rows_showing(&timeline, "$2")
        .await
        .iter()
        .find_map(|row| match row {
            TimelineRow::Message(message) => message.reply.as_ref().map(|reply| reply.to.clone()),
            TimelineRow::Day(_) | TimelineRow::Emote(_) => None,
        })
        .unwrap();

    let sent = timeline.send(&Draft::from("hi").in_reply_to(to, Ping::Author)).await;

    assert!(matches!(sent, Err(QueueError::Replied { message: _ })), "{sent:?}");
    assert_eq!(sends.contents(), Vec::<Value>::new());
}
