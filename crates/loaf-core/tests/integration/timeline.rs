//! A room's messages as rows: what each event shows as, and how the rows
//! follow the room.

use alloc::sync::Arc;
use core::time::Duration;

use eyeball_im::VectorDiff;
use loaf_core::core::Core;
use loaf_core::rooms::{LiveList, RoomId, SyncState};
use loaf_core::test_support::{RoomListAnswer, SLIDING_SYNC_PATH, SyncedEvent, SyncedRoom, mount_sliding_sync};
use loaf_core::timeline::{Date, MessageContent, RunPlace, Timeline, TimelineRow, Timestamp};
use serde_json::{Value, json};
use tokio::time::timeout;

use crate::support::{MockHomeserver, TestDevice, account, empty_ok, launch_signed_in, wait_until};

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
    _device: TestDevice,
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
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    let members = vec![("@mika:example.org", "Mika"), ("@juno:example.org", "Juno")];
    let answer = mount_sliding_sync(&homeserver.mock, &[room(&members, events)], 1).await;
    let core = launch_signed_in(&homeserver, &device).await;
    let states = account(&core).unwrap().rooms().sync();
    wait_until(async || matches!(states.get(), SyncState::Ready { reachable: _ })).await;
    Fixture {
        homeserver,
        core,
        answer,
        members,
        _device: device,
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
    let date = Date::local(Timestamp::from_millis(sent));
    format!("day {}-{}-{}", date.year, date.month, date.day)
}

/// Each row as a line: a day, an emote, or a message with its place, its
/// event, who sent it (their name, or their id without one), its kind and
/// what it says. An unknown event says its JSON's `type`.
fn lines(rows: &[TimelineRow]) -> Vec<String> {
    rows.iter()
        .map(|row| match row {
            TimelineRow::Day(date) => format!("day {}-{}-{}", date.year, date.month, date.day),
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
                    MessageContent::Unknown(unknown) => {
                        let json: Value = serde_json::from_str(&unknown.json).unwrap();
                        format!("unknown: {}", json.get("type").and_then(Value::as_str).unwrap())
                    }
                };
                format!("{place} {} {name} {said}", message.id.as_str())
            }
        })
        .collect()
}

/// Waits until `list` shows `wanted`, as [`lines`] writes rows.
async fn wait_for_lines(list: &mut LiveList<TimelineRow>, wanted: &[String]) {
    let reached = timeout(Duration::from_secs(5), async {
        while lines(list.rows()) != wanted {
            assert!(list.next().await.is_some(), "the rows ended at {:?}", lines(list.rows()));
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

fn owned(lines: &[&str]) -> Vec<String> {
    lines.iter().map(|line| (*line).to_owned()).collect()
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
    let image = json!({ "msgtype": "m.image", "body": "cat.png", "url": "mxc://example.org/cat" });
    let fixture = room_holding(&[
        event("$1", SENT, "m.room.message", &image, &json!({})),
        event(
            "$2",
            SENT + 1000,
            "m.room.topic",
            &json!({ "topic": "bread" }),
            &json!({ "state_key": "" }),
        ),
        event("$3", SENT + 2000, "moe.loaf.custom", &json!({ "crumbs": 3_u8 }), &json!({})),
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
    wait_for_lines(&mut rows, &[day(SENT), "lead $1 @nori:example.org text: hello".to_owned()]).await;

    fixture.members.push(("@nori:example.org", "Nori"));
    fixture.sync(&[]);

    wait_for_lines(&mut rows, &[day(SENT), "lead $1 Nori text: hello".to_owned()]).await;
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
            .any(|body| body.pointer("/room_subscriptions").and_then(|rooms| rooms.get(ROOM)).is_some())
    })
    .await;
}

#[tokio::test]
async fn a_room_that_isnt_joined_is_ended() {
    let fixture = room_holding(&[]).await;
    let nowhere = RoomId::try_from("!nowhere:example.org").unwrap();

    let timeline = account(&fixture.core).unwrap().rooms().timeline(&nowhere);

    assert_eq!(lines(timeline.rows().rows()), owned(&[]));
    wait_for_end(&mut timeline.rows()).await;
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
    wait_for_end(&mut alice.rooms().timeline(&RoomId::try_from(ROOM).unwrap()).rows()).await;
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
