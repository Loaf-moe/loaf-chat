//! The one place in `timeline` that touches matrix-sdk and matrix-sdk-ui:
//! a room's live timeline, built and followed, and its items converted
//! into the core's own.

use alloc::sync::Arc;

use futures_util::{StreamExt as _, pin_mut};
use matrix_sdk::Room;
use matrix_sdk::ruma::MilliSecondsSinceUnixEpoch;
use matrix_sdk::ruma::events::room::message::MessageType;
use matrix_sdk_ui::room_list_service::RoomListService;
use matrix_sdk_ui::timeline::{
    self, EventTimelineItem, TimelineBuilder, TimelineDetails, TimelineFocus, TimelineItem, TimelineItemKind,
    VirtualTimelineItem,
};

use super::rows::{Content, Date, Event, EventId, Item, Notice, Sender, Text, Timestamp, Unknown};
use crate::session::UserId;

/// A room the account has joined, and the room list whose sync brings
/// its events.
pub(crate) struct JoinedRoom {
    /// The room.
    room: Room,
    /// The room list, which asks sync for all of an open room's events.
    room_list: Arc<RoomListService>,
}

impl JoinedRoom {
    /// `room`, synced by `room_list`.
    pub(crate) const fn new(room: Room, room_list: Arc<RoomListService>) -> Self {
        Self { room, room_list }
    }
}

/// matrix-sdk-ui's live timeline of a room: its newest events, kept
/// current by sync.
pub(crate) struct LiveTimeline(timeline::Timeline);

impl LiveTimeline {
    /// The live timeline of `room`, after asking sync for all of the
    /// room's events. Threaded messages sit in place, events that fail to
    /// parse are kept, and every event has an item of its own but the ones
    /// the SDK folds into the item they are about: edits, reactions and
    /// deletions among them.
    ///
    /// # Errors
    ///
    /// The timeline couldn't be built on the account's store.
    pub(crate) async fn build(room: &JoinedRoom) -> Result<Self, timeline::Error> {
        room.room_list
            .set_room_subscriptions(&[room.room.room_id()])
            .await;
        TimelineBuilder::new(&room.room)
            .with_focus(TimelineFocus::Live {
                hide_threaded_events: false,
            })
            .add_failed_to_parse(true)
            .event_filter(|_, _| true)
            .build()
            .await
            .map(Self)
    }

    /// Calls `publish` with the timeline's items now and after each batch
    /// of changes, oldest first. Runs until the timeline is gone.
    pub(crate) async fn follow(&self, mut publish: impl FnMut(Vec<Item>)) {
        let (mut items, changes) = self.0.subscribe().await;
        pin_mut!(changes);
        publish(items.iter().filter_map(|item| item_of(item)).collect());
        while let Some(batch) = changes.next().await {
            for change in batch {
                change.apply(&mut items);
            }
            publish(items.iter().filter_map(|item| item_of(item)).collect());
        }
    }
}

/// The core's item for the SDK's: a day for a date divider, an event for
/// an event that still has its content. The read marker, the start of the
/// room and a deleted event have none.
fn item_of(item: &TimelineItem) -> Option<Item> {
    match item.kind() {
        TimelineItemKind::Virtual(VirtualTimelineItem::DateDivider(start)) => {
            Some(Item::Day(Date::local(Timestamp::from(*start))))
        }
        TimelineItemKind::Virtual(VirtualTimelineItem::ReadMarker | VirtualTimelineItem::TimelineStart) => None,
        TimelineItemKind::Event(event) => event_of(event).map(Item::Event),
    }
}

/// The core's event for the SDK's item; `None` for a deleted event, and
/// for an item with no event id or no JSON, which a synced event always
/// has.
fn event_of(item: &EventTimelineItem) -> Option<Event> {
    if item.content().is_redacted() {
        return None;
    }
    let (Some(id), Some(json)) = (item.event_id(), item.original_json()) else {
        tracing::warn!(item = ?item.identifier(), "skipping a timeline item with no event id or no JSON");
        return None;
    };
    let content = match item.content().as_message().map(timeline::Message::msgtype) {
        Some(MessageType::Text(text)) => Content::Text(Text {
            body: text.body.clone(),
        }),
        Some(MessageType::Notice(notice)) => Content::Notice(Notice {
            body: notice.body.clone(),
        }),
        Some(MessageType::Emote(emote)) => Content::Emote(emote.body.clone()),
        Some(_) | None => Content::Unknown(Unknown {
            json: json.json().get().to_owned(),
        }),
    };
    let name = match item.sender_profile() {
        TimelineDetails::Ready(profile) => profile.display_name.clone(),
        TimelineDetails::Unavailable | TimelineDetails::Pending | TimelineDetails::Error(_) => None,
    };
    Some(Event {
        id: EventId::new(id.as_str()),
        sender: Sender {
            id: UserId::from(item.sender()),
            name,
        },
        sent: Timestamp::from(item.timestamp()),
        content,
    })
}

impl From<MilliSecondsSinceUnixEpoch> for Timestamp {
    /// The core's moment for the SDK's.
    fn from(moment: MilliSecondsSinceUnixEpoch) -> Self {
        Self::from_millis(moment.get().into())
    }
}
