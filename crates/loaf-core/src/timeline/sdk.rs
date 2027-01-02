//! The one place in `timeline` that touches matrix-sdk and matrix-sdk-ui:
//! a room's live timeline, built and followed, and its items converted
//! into the core's own.

use alloc::sync::Arc;
use core::fmt;

use eyeball_im::Vector;
use futures_util::{Stream, StreamExt as _, future, stream};
use matrix_sdk::Room;
use matrix_sdk::event_cache::{EventCacheError, PaginationStatus};
use matrix_sdk::ruma::events::room::message::{MessageType, RoomMessageEventContent};
use matrix_sdk::ruma::{self, MilliSecondsSinceUnixEpoch, TransactionId};
use matrix_sdk::send_queue::{RoomSendQueueError, RoomSendQueueStorageError, SendHandle};
use matrix_sdk_ui::room_list_service::RoomListService;
use matrix_sdk_ui::timeline::{
    self, EventItemOrigin, EventSendState, EventTimelineItem, PaginationError, TimelineBuilder, TimelineDetails,
    TimelineFocus, TimelineItem, TimelineItemKind, VirtualTimelineItem,
};

use super::load::{LoadError, OlderLoad};
use super::rows::{
    Attempt, Content, Date, Event, EventId, Item, MessageContent, Notice, Origin, Sender, Text, Timestamp, Unknown,
    UnsentText,
};
use super::send::{QueueError, SendError, Unsent};
use crate::rooms::RecentRooms;
#[cfg(any(test, feature = "test-support"))]
use crate::session::Seam;
use crate::session::{Refusal, Unreachable, UserId};

/// How many events a page of older messages asks the server for.
const PAGE: u16 = 50;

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
        if let Ok(Some(_)) = room
            .room
            .client()
            .state_store()
            .get_custom_value(Seam::Timelines.key())
            .await
        {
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

    /// The oldest event the timeline holds, whether or not it shows it
    /// yet: the SDK holds back all but the newest events until older
    /// ones are asked for.
    pub(crate) async fn oldest_event(&self) -> Option<EventId> {
        self.0.items().await.iter().find_map(|item| match Item::from_sdk(item) {
            Some(Item::Event(event)) => Some(event.id),
            Some(Item::Day(_) | Item::Unsent(_)) | None => None,
        })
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

    /// Queues `text` to be sent into the room as a plain-text message.
    ///
    /// # Errors
    ///
    /// The message couldn't be stored in the queue.
    pub(crate) async fn send(&self, text: &str) -> Result<(), QueueError> {
        #[cfg(any(test, feature = "test-support"))]
        self.fail_when_sends_are_broken().await?;
        let content = RoomMessageEventContent::text_plain(text);
        self.0.send(content.into()).await?;
        Ok(())
    }

    /// Has the room's queue send again after a failure stopped it.
    pub(crate) fn resume_sending(&self) {
        self.0.room().send_queue().set_enabled(true);
    }

    /// Tries `unsent` again.
    ///
    /// # Errors
    ///
    /// [`QueueError::Gone`] when the message was sent or deleted;
    /// [`QueueError::Sdk`] when the store failed. A message still unsent
    /// is tried again however often this is called, and sent once.
    pub(crate) async fn send_again(&self, unsent: &Unsent) -> Result<(), QueueError> {
        #[cfg(any(test, feature = "test-support"))]
        self.fail_when_sends_are_broken().await?;
        let queued = self.queued(unsent).await?;
        queued.unwedge().await?;
        self.resume_sending();
        Ok(())
    }

    /// Takes `unsent` out of the queue, which then sends the messages
    /// behind it.
    ///
    /// # Errors
    ///
    /// [`QueueError::Gone`] when the message was sent or deleted;
    /// [`QueueError::Sdk`] when the store failed.
    pub(crate) async fn delete(&self, unsent: &Unsent) -> Result<(), QueueError> {
        #[cfg(any(test, feature = "test-support"))]
        self.fail_when_sends_are_broken().await?;
        let queued = self.queued(unsent).await?;
        if !queued.abort().await? {
            return Err(QueueError::Gone);
        }
        self.resume_sending();
        Ok(())
    }

    /// The queue's handle on `unsent`.
    ///
    /// # Errors
    ///
    /// [`QueueError::Gone`] when the timeline holds no unsent message of
    /// that name: it was sent or deleted.
    async fn queued(&self, unsent: &Unsent) -> Result<SendHandle, QueueError> {
        self.0
            .items()
            .await
            .iter()
            .filter_map(|item| item.as_event())
            .find(|event| {
                event.event_id().is_none()
                    && event
                        .transaction_id()
                        .is_some_and(|transaction| transaction.as_str() == unsent.as_str())
            })
            .and_then(EventTimelineItem::local_echo_send_handle)
            .ok_or(QueueError::Gone)
    }

    /// Fails as a store that won't answer does, while a test has broken
    /// [`Seam::Sends`].
    #[cfg(any(test, feature = "test-support"))]
    async fn fail_when_sends_are_broken(&self) -> Result<(), QueueError> {
        let client = self.0.room().client();
        match client.state_store().get_custom_value(Seam::Sends.key()).await {
            Ok(Some(_)) => Err(QueueError::Sdk {
                message: "the store holds loaf.test.fail_sends".to_owned(),
            }),
            Ok(None) | Err(_) => Ok(()),
        }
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
        match RequestError::from(error) {
            RequestError::CouldntReach(unreachable) => Self::CouldntReach(unreachable),
            RequestError::Refused(refusal) => Self::Refused(refusal),
            RequestError::Sdk(message) => Self::Sdk { message },
        }
    }
}

/// Why a request to the server failed.
enum RequestError {
    /// The server gave no Matrix answer.
    CouldntReach(Unreachable),
    /// The server's answer, kept whole.
    Refused(Refusal),
    /// matrix-sdk failed on this device; this is its own text.
    Sdk(String),
}

impl From<&matrix_sdk::Error> for RequestError {
    fn from(error: &matrix_sdk::Error) -> Self {
        if let Ok(unreachable) = Unreachable::try_from(error) {
            return Self::CouldntReach(unreachable);
        }
        error.as_client_api_error().map_or_else(
            || Self::Sdk(error.to_string()),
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
    /// or an unsent text for an event that still has its content. The
    /// read marker, the start of the room and a deleted event have none.
    fn from_sdk(item: &TimelineItem) -> Option<Self> {
        match item.kind() {
            TimelineItemKind::Virtual(VirtualTimelineItem::DateDivider(start)) => {
                Some(Self::Day(Date::local(Timestamp::from(*start))))
            }
            TimelineItemKind::Virtual(VirtualTimelineItem::ReadMarker | VirtualTimelineItem::TimelineStart) => None,
            TimelineItemKind::Event(event) => Self::from_sdk_event(event),
        }
    }

    /// The core's item for the SDK's event item: an unsent text while the
    /// server doesn't hold it, an event once it does. `None` for a deleted
    /// event.
    fn from_sdk_event(item: &EventTimelineItem) -> Option<Self> {
        if item.content().is_redacted() {
            return None;
        }
        match (item.event_id(), item.transaction_id()) {
            (None, Some(transaction)) => UnsentText::from_sdk(item, transaction).map(Self::Unsent),
            (Some(id), _) => Event::from_sdk(item, id).map(Self::Event),
            (None, None) => {
                tracing::warn!(item = ?item.identifier(), "skipping a timeline item with no id");
                None
            }
        }
    }
}

impl UnsentText {
    /// The core's unsent text for the SDK's local item queued as
    /// `transaction`; `None` for anything but a text, which is all the
    /// core queues.
    fn from_sdk(item: &EventTimelineItem, transaction: &TransactionId) -> Option<Self> {
        let Some(MessageType::Text(text)) = item.content().as_message().map(timeline::Message::msgtype) else {
            tracing::warn!(item = ?item.identifier(), "skipping a queued event that is no text");
            return None;
        };
        let attempt = match item.send_state() {
            Some(EventSendState::SendingFailed {
                error,
                is_recoverable: _,
            }) => Attempt::Failed(SendError::from(&**error)),
            Some(EventSendState::NotSentYet { progress: _ } | EventSendState::Sent { event_id: _ }) | None => {
                Attempt::Pending
            }
        };
        Some(Self {
            unsent: Unsent::new(transaction.as_str()),
            sender: Sender::from_sdk(item),
            sent: Timestamp::from(item.timestamp()),
            body: text.body.clone(),
            attempt,
        })
    }
}

impl Event {
    /// The core's event for the SDK's item the server holds as `id`.
    /// `None` for an item with no content to show, which a synced event
    /// always has.
    fn from_sdk(item: &EventTimelineItem, id: &ruma::EventId) -> Option<Self> {
        let Some(content) = Content::from_sdk(item) else {
            tracing::warn!(item = ?item.identifier(), "skipping a timeline item with no JSON");
            return None;
        };
        Some(Self {
            id: EventId::new(id.as_str()),
            sender: Sender::from_sdk(item),
            sent: Timestamp::from(item.timestamp()),
            content,
            origin: Origin::from(item.origin()),
        })
    }
}

impl From<Option<EventItemOrigin>> for Origin {
    /// The core's origin for the SDK's.
    fn from(origin: Option<EventItemOrigin>) -> Self {
        match origin {
            Some(EventItemOrigin::Sync) => Self::Sync,
            Some(EventItemOrigin::Local | EventItemOrigin::Pagination | EventItemOrigin::Cache) | None => {
                Self::Elsewhere
            }
        }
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

impl Sender {
    /// Who sent `item`, with their display name once the SDK has it.
    fn from_sdk(item: &EventTimelineItem) -> Self {
        let name = match item.sender_profile() {
            TimelineDetails::Ready(profile) => profile.display_name.clone(),
            TimelineDetails::Unavailable | TimelineDetails::Pending | TimelineDetails::Error(_) => None,
        };
        Self {
            id: UserId::from(item.sender()),
            name,
        }
    }
}

impl From<timeline::Error> for QueueError {
    /// Why the timeline didn't queue a message.
    fn from(error: timeline::Error) -> Self {
        Self::sdk(&error)
    }
}

impl From<RoomSendQueueError> for QueueError {
    /// Why the room's queue didn't take a message back.
    fn from(error: RoomSendQueueError) -> Self {
        Self::sdk(&error)
    }
}

impl From<RoomSendQueueStorageError> for QueueError {
    /// Why the queue's store didn't drop a message.
    fn from(error: RoomSendQueueStorageError) -> Self {
        Self::sdk(&error)
    }
}

impl QueueError {
    /// The SDK's failure `error`, as its own text.
    fn sdk(error: &impl fmt::Display) -> Self {
        Self::Sdk {
            message: error.to_string(),
        }
    }
}

impl From<&matrix_sdk::Error> for SendError {
    /// Why a message wasn't sent.
    fn from(error: &matrix_sdk::Error) -> Self {
        match RequestError::from(error) {
            RequestError::CouldntReach(unreachable) => Self::CouldntReach(unreachable),
            RequestError::Refused(refusal) => Self::Refused(refusal),
            RequestError::Sdk(message) => Self::Sdk { message },
        }
    }
}

impl From<MilliSecondsSinceUnixEpoch> for Timestamp {
    /// The core's moment for the SDK's.
    fn from(moment: MilliSecondsSinceUnixEpoch) -> Self {
        Self::from_millis(moment.get().into())
    }
}
