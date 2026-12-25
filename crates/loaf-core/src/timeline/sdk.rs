//! The one place in `timeline` that touches matrix-sdk and matrix-sdk-ui:
//! a room's live timeline, built and followed, and its items converted
//! into the core's own.

use alloc::sync::Arc;

use eyeball_im::Vector;
use futures_util::{Stream, StreamExt as _, future, stream};
use matrix_sdk::Room;
use matrix_sdk::event_cache::{EventCacheError, PaginationStatus};
use matrix_sdk::ruma::MilliSecondsSinceUnixEpoch;
use matrix_sdk::ruma::events::room::message::MessageType;
use matrix_sdk_ui::room_list_service::RoomListService;
use matrix_sdk_ui::timeline::{
    self, EventTimelineItem, PaginationError, TimelineBuilder, TimelineDetails, TimelineFocus, TimelineItem,
    TimelineItemKind, VirtualTimelineItem,
};

use super::load::{LoadError, OlderLoad};
use super::rows::{Content, Date, Event, EventId, Item, MessageContent, Notice, Sender, Text, Timestamp, Unknown};
use crate::rooms::RecentRooms;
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

/// Makes opening a timeline on `client`'s store fail, for tests, until
/// [`mend_timelines`].
///
/// # Errors
///
/// The store wouldn't take the change.
#[cfg(any(test, feature = "test-support"))]
pub(crate) async fn break_timelines(client: &MatrixClient) -> Result<(), StoreError> {
    let store = client.sdk().state_store();
    store
        .set_custom_value(FAIL_TIMELINES, vec![1])
        .await
        .map(|_previous| ())
}

/// Lets timelines open on `client`'s store again after
/// [`break_timelines`].
///
/// # Errors
///
/// The store wouldn't take the change.
#[cfg(any(test, feature = "test-support"))]
pub(crate) async fn mend_timelines(client: &MatrixClient) -> Result<(), StoreError> {
    let store = client.sdk().state_store();
    store.remove_custom_value(FAIL_TIMELINES).await.map(|_previous| ())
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

    /// Asks sync for every event of this room and of the rooms opened
    /// just before it.
    pub(crate) async fn subscribe(&self) {
        self.recent.open(self.room.room_id(), &self.room_list).await;
    }
}

/// matrix-sdk-ui's live timeline of a room: its newest events, kept
/// current by sync.
pub(crate) struct LiveTimeline(timeline::Timeline);

impl LiveTimeline {
    /// The live timeline of `room`. Threaded messages sit in place,
    /// events that fail to parse are kept, and every event has an item
    /// of its own but the ones the SDK folds into the item they are
    /// about: edits, reactions and deletions among them.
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

    /// Whether the timeline is short of the room's first event now, with
    /// no page loading.
    pub(crate) async fn is_short_of_start(&self) -> bool {
        self.0
            .live_back_pagination_status()
            .await
            .is_some_and(|(now, _later)| is_short_of_start(now))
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
        statuses.filter_map(|status| future::ready(is_short_of_start(status).then_some(())))
    }
}

/// Whether `status` is a timeline short of the room's first event with
/// no page loading.
fn is_short_of_start(status: PaginationStatus) -> bool {
    status
        == PaginationStatus::Idle {
            hit_timeline_start: false,
        }
}

/// The core's items for the SDK's, oldest first.
fn core_items(items: &Vector<Arc<TimelineItem>>) -> Vec<Item> {
    items.iter().filter_map(|item| Item::from_sdk(item)).collect()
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

impl Item {
    /// The core's item for the SDK's: a day for a date divider, an event
    /// for an event that still has its content. The read marker, the
    /// start of the room and a deleted event have none.
    fn from_sdk(item: &TimelineItem) -> Option<Self> {
        match item.kind() {
            TimelineItemKind::Virtual(VirtualTimelineItem::DateDivider(start)) => {
                Some(Self::Day(Date::local(Timestamp::from(*start))))
            }
            TimelineItemKind::Virtual(VirtualTimelineItem::ReadMarker | VirtualTimelineItem::TimelineStart) => None,
            TimelineItemKind::Event(event) => Event::from_sdk(event).map(Self::Event),
        }
    }
}

impl Event {
    /// The core's event for the SDK's item; `None` for a deleted event,
    /// and for an item with no event id or no content to show, which a
    /// synced event always has.
    fn from_sdk(item: &EventTimelineItem) -> Option<Self> {
        if item.content().is_redacted() {
            return None;
        }
        let (Some(id), Some(content)) = (item.event_id(), Content::from_sdk(item)) else {
            tracing::warn!(item = ?item.identifier(), "skipping a timeline item with no event id or no JSON");
            return None;
        };
        let name = match item.sender_profile() {
            TimelineDetails::Ready(profile) => profile.display_name.clone(),
            TimelineDetails::Unavailable | TimelineDetails::Pending | TimelineDetails::Error(_) => None,
        };
        Some(Self {
            id: EventId::new(id.as_str()),
            sender: Sender {
                id: UserId::from(item.sender()),
                name,
            },
            sent: Timestamp::from(item.timestamp()),
            content,
        })
    }
}

impl Content {
    /// What the SDK's item holds: a text, a notice or an emote by its
    /// body, and any other event by its JSON. `None` for an event shown
    /// by its JSON that has none.
    fn from_sdk(item: &EventTimelineItem) -> Option<Self> {
        Some(match item.content().as_message().map(timeline::Message::msgtype) {
            Some(MessageType::Text(text)) => Self::Message(MessageContent::Text(Text {
                body: text.body.clone(),
            })),
            Some(MessageType::Notice(notice)) => Self::Message(MessageContent::Notice(Notice {
                body: notice.body.clone(),
            })),
            Some(MessageType::Emote(emote)) => Self::Emote(emote.body.clone()),
            Some(_) | None => Self::Message(MessageContent::Unknown(Unknown {
                json: item.original_json()?.json().get().to_owned(),
            })),
        })
    }
}

impl From<MilliSecondsSinceUnixEpoch> for Timestamp {
    /// The core's moment for the SDK's.
    fn from(moment: MilliSecondsSinceUnixEpoch) -> Self {
        Self::from_millis(moment.get().into())
    }
}
