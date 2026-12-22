//! The one place in `timeline` that touches matrix-sdk and matrix-sdk-ui:
//! a room's live timeline, built and followed, and its items converted
//! into the core's own.

use alloc::collections::VecDeque;
use alloc::sync::Arc;

use eyeball_im::Vector;
use futures_util::{Stream, StreamExt as _, future, stream};
use matrix_sdk::Room;
use matrix_sdk::event_cache::{EventCacheError, PaginationStatus};
use matrix_sdk::ruma::events::room::message::MessageType;
use matrix_sdk::ruma::{MilliSecondsSinceUnixEpoch, OwnedRoomId, RoomId};
use matrix_sdk_ui::room_list_service::RoomListService;
use matrix_sdk_ui::timeline::{
    self, EventTimelineItem, PaginationError, TimelineBuilder, TimelineDetails, TimelineFocus, TimelineItem,
    TimelineItemKind, VirtualTimelineItem,
};

use tokio::sync::Mutex;

use super::load::{LoadError, OlderLoad};
use super::rows::{Content, Date, Event, EventId, Item, Notice, Sender, Text, Timestamp, Unknown};
#[cfg(any(test, feature = "test-support"))]
use crate::session::MatrixClient;
use crate::session::{Refusal, Unreachable, UserId};
#[cfg(any(test, feature = "test-support"))]
use matrix_sdk::StoreError;

/// How many events a page of older messages asks the server for.
const PAGE: u16 = 50;

/// The store's custom value that makes opening a timeline fail, as a store
/// that won't answer does; only test builds read it.
#[cfg(any(test, feature = "test-support"))]
const FAIL_TIMELINES: &[u8] = b"loaf.test.fail_timelines";

/// Makes opening a timeline on `client`'s store fail when `broken`, and
/// work again when not, for tests.
///
/// # Errors
///
/// The store wouldn't take the change.
#[cfg(any(test, feature = "test-support"))]
pub(crate) async fn set_timelines_broken(client: &MatrixClient, broken: bool) -> Result<(), StoreError> {
    let store = client.sdk().state_store();
    if broken {
        store
            .set_custom_value(FAIL_TIMELINES, vec![1])
            .await
            .map(|_previous| ())
    } else {
        store.remove_custom_value(FAIL_TIMELINES).await.map(|_previous| ())
    }
}

/// How many rooms sync brings every event of: the ones opened last.
const SUBSCRIBED_ROOMS: usize = 5;

/// The rooms an account opened last, newest first, which sync brings
/// every event of.
#[derive(Default)]
pub(crate) struct RecentRooms(Mutex<VecDeque<OwnedRoomId>>);

impl RecentRooms {
    /// Puts `room` first and asks `room_list` to sync every event of the
    /// [`SUBSCRIBED_ROOMS`] opened last. Rooms opened at once are asked
    /// for one after the other, so what sync is asked for last holds
    /// every one of them.
    async fn open(&self, room: &RoomId, room_list: &RoomListService) {
        let mut rooms = self.0.lock().await;
        rooms.retain(|opened| opened != room);
        rooms.push_front(room.to_owned());
        rooms.truncate(SUBSCRIBED_ROOMS);
        let subscribed: Vec<&RoomId> = rooms.iter().map(AsRef::as_ref).collect();
        room_list.set_room_subscriptions(&subscribed).await;
    }
}

/// A room the account has joined, and the room list whose sync brings
/// its events.
pub(crate) struct JoinedRoom {
    /// The room.
    room: Room,
    /// The room list, which asks sync for all of an open room's events.
    room_list: Arc<RoomListService>,
    /// The rooms the account opened last.
    recent: Arc<RecentRooms>,
}

impl JoinedRoom {
    /// `room`, synced by `room_list`, on an account that opened `recent`
    /// last.
    pub(crate) const fn new(room: Room, room_list: Arc<RoomListService>, recent: Arc<RecentRooms>) -> Self {
        Self {
            room,
            room_list,
            recent,
        }
    }
}

/// matrix-sdk-ui's live timeline of a room: its newest events, kept
/// current by sync.
pub(crate) struct LiveTimeline(timeline::Timeline);

impl LiveTimeline {
    /// The live timeline of `room`, after asking sync for every event of
    /// it and of the rooms opened just before it. Threaded messages sit in place, events that fail to
    /// parse are kept, and every event has an item of its own but the ones
    /// the SDK folds into the item they are about: edits, reactions and
    /// deletions among them.
    ///
    /// # Errors
    ///
    /// The timeline couldn't be built on the account's store.
    pub(crate) async fn build(room: &JoinedRoom) -> Result<Self, LoadError> {
        #[cfg(any(test, feature = "test-support"))]
        if let Ok(Some(_)) = room.room.client().state_store().get_custom_value(FAIL_TIMELINES).await {
            return Err(LoadError::Sdk {
                message: "the store holds loaf.test.fail_timelines".to_owned(),
            });
        }
        room.recent.open(room.room.room_id(), &room.room_list).await;
        TimelineBuilder::new(&room.room)
            .with_focus(TimelineFocus::Live {
                hide_threaded_events: false,
            })
            .add_failed_to_parse(true)
            .event_filter(|_, _| true)
            .build()
            .await
            .map(Self)
            .map_err(|error| LoadError::from(&error))
    }

    /// The timeline's items now, oldest first, and the items after each
    /// batch of changes, until the timeline is gone.
    pub(crate) async fn items(&self) -> (Vec<Item>, impl Stream<Item = Vec<Item>> + Send + use<>) {
        let (mut items, changes) = self.0.subscribe().await;
        let now = core_items(&items);
        let later = changes.map(move |batch| {
            for change in batch {
                change.apply(&mut items);
            }
            core_items(&items)
        });
        (now, later)
    }

    /// Loads a page of the events before the oldest one held, from the
    /// store or the server, and says whether older ones may remain.
    ///
    /// # Errors
    ///
    /// The server didn't answer, refused, or the store failed.
    pub(crate) async fn load_older(&self) -> Result<OlderLoad, LoadError> {
        match self.0.paginate_backwards(PAGE).await {
            Ok(true) => Ok(OlderLoad::Start),
            Ok(false) => Ok(OlderLoad::More),
            Err(error) => Err(LoadError::from(&error)),
        }
    }

    /// Yields each time the timeline is short of the room's first event
    /// with no page loading: after a page that has older events before
    /// it, and after a sync that skipped events, which makes the SDK
    /// keep only the newest ones. Yields nothing for a timeline with no
    /// pages to follow.
    pub(crate) async fn short_of_start(&self) -> impl Stream<Item = ()> + Send + use<> {
        let statuses = match self.0.live_back_pagination_status().await {
            Some((_now, later)) => later.left_stream(),
            None => stream::empty().right_stream(),
        };
        statuses.filter_map(|status| {
            future::ready(
                (status
                    == PaginationStatus::Idle {
                        hit_timeline_start: false,
                    })
                .then_some(()),
            )
        })
    }
}

/// The core's items for the SDK's, oldest first.
fn core_items(items: &Vector<Arc<TimelineItem>>) -> Vec<Item> {
    items.iter().filter_map(|item| item_of(item)).collect()
}

impl From<&timeline::Error> for LoadError {
    /// Why the timeline failed: the request's own failure when a request
    /// to the server did, and the SDK's text for anything else.
    fn from(error: &timeline::Error) -> Self {
        failed_request(error).map_or_else(
            || Self::Sdk {
                message: error.to_string(),
            },
            Self::from,
        )
    }
}

impl From<&matrix_sdk::Error> for LoadError {
    /// Why a request for a room's events failed.
    fn from(error: &matrix_sdk::Error) -> Self {
        if let Ok(unreachable) = Unreachable::try_from(error) {
            return unreachable.into();
        }
        error.as_client_api_error().map_or_else(
            || Self::Sdk {
                message: error.to_string(),
            },
            |refusal| Self::Refused(Refusal::from(refusal)),
        )
    }
}

/// The failed request inside `error`, when a request to the server is
/// what failed.
fn failed_request(error: &timeline::Error) -> Option<&matrix_sdk::Error> {
    if let timeline::Error::Sdk(request) = error {
        return Some(request);
    }
    if let timeline::Error::EventCacheError(EventCacheError::PaginationError(request))
    | timeline::Error::PaginationError(PaginationError::EventCache(EventCacheError::PaginationError(request))) =
        error
    {
        return Some(request.as_ref());
    }
    None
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
