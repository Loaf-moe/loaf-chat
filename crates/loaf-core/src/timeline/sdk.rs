//! The one place in `timeline` that touches matrix-sdk and matrix-sdk-ui:
//! a room's live timeline, built and followed, and its items converted
//! into the core's own.

use alloc::sync::Arc;
use core::fmt;

use eyeball_im::{Vector, VectorDiff};
use futures_util::{Stream, StreamExt as _, future, stream};
use matrix_sdk::event_cache::{EventCacheError, PaginationStatus};
use matrix_sdk::media::{MediaFormat, MediaRequestParameters, MediaThumbnailSettings};
use matrix_sdk::room::reply::{self, EnforceThread, ReplyError};
use matrix_sdk::ruma::api::client::state::get_state_events;
use matrix_sdk::ruma::events::Mentions;
use matrix_sdk::ruma::events::room::MediaSource;
use matrix_sdk::ruma::events::room::message::{
    AddMentions, FormattedBody, ImageMessageEventContent, MessageFormat, MessageType,
    RoomMessageEventContentWithoutRelation,
};
use matrix_sdk::ruma::{self, MilliSecondsSinceUnixEpoch, OwnedUserId, TransactionId};
use matrix_sdk::send_queue::{RoomSendQueueError, RoomSendQueueStorageError, SendHandle};
use matrix_sdk::{Client, Room};
use matrix_sdk_ui::room_list_service::RoomListService;
use matrix_sdk_ui::timeline::{
    self, EmbeddedEvent, EventSendState, EventTimelineItem, InReplyToDetails, MembershipChange, PaginationError,
    Profile, TimelineBuilder, TimelineDetails, TimelineFocus, TimelineItem, TimelineItemContent, TimelineItemKind,
    VirtualTimelineItem,
};
use serde::Deserialize;
use url::Url;

use super::bridges::Bridges;
use super::draft::{Draft, Ping};
use super::formatted::Formatted;
use super::load::{LoadError, OlderLoad};
use super::media::{ImageWanted, MediaError};
use super::names::Names;
use super::people::{Person, people_of};
use super::rows::{
    Attempt, Blurhash, Content, Date, Event, EventId, Excerpt, Image, Item, MessageContent, Notice, PixelSize, Quoted,
    Reply, Sender, Text, Timestamp, Unknown, UnsentText,
};
use super::send::{QueueError, SendError, Unsent};
use super::source::{EventSource, SourceError};
use crate::ports::web_pages::WebPages;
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
    /// Fetches the GIFs of `moe.loaf.gif` messages.
    web: Arc<dyn WebPages>,
}

impl JoinedRoom {
    /// `room`, synced by `room_list`, on an account that opened `recent`
    /// last, whose GIF links `web` fetches.
    pub(crate) const fn new(
        room: Room,
        room_list: Arc<RoomListService>,
        recent: Arc<RecentRooms>,
        web: Arc<dyn WebPages>,
    ) -> Self {
        Self {
            room,
            room_list,
            recent,
            web,
        }
    }

    /// What fetches the images this room's messages show.
    pub(crate) fn images(&self) -> Images {
        Images {
            client: self.room.client(),
            web: Arc::clone(&self.web),
        }
    }

    /// What asks the account's server for previews of web pages.
    pub(crate) fn previews(&self) -> ServerPreviews {
        ServerPreviews(self.room.client())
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
    /// batch of changes, until the timeline is gone. Senders carry their
    /// bridge's network, and mentions the names people go by, once the
    /// room's state, asked of the server now, arrives.
    pub(crate) async fn items(&self) -> (Shown, impl Stream<Item = Shown> + Send + use<>) {
        let (mut items, changes) = self.0.subscribe().await;
        let room = self.0.room().clone();
        let mut state = RoomState::of(&room);
        let now = core_items(&items, &state);
        let found = stream::once(async move { room_state(&room).await }).map(Change::State);
        let later = stream::select(changes.map(Change::Items), found).filter_map(move |change| {
            let shows_more = match change {
                Change::Items(batch) => {
                    for change in batch {
                        change.apply(&mut items);
                    }
                    true
                }
                Change::State(found) => {
                    let new = found != state;
                    state = found;
                    new
                }
            };
            future::ready(shows_more.then(|| core_items(&items, &state)))
        });
        (now, later)
    }

    /// The source of `id`: the server's copy of it, and of its latest
    /// edit, pretty-printed.
    ///
    /// # Errors
    ///
    /// [`SourceError::NotInTimeline`] when the timeline doesn't hold
    /// `id`; [`SourceError::NotEchoed`] when the server hasn't sent the
    /// account's event back yet; [`SourceError::NotHeld`] when it holds it
    /// without the server's copy.
    pub(crate) async fn source(&self, id: &EventId) -> Result<EventSource, SourceError> {
        let id = ruma::EventId::parse(id.as_str()).map_err(|_not_an_id| SourceError::NotInTimeline)?;
        let item = self.0.item_by_event_id(&id).await.ok_or(SourceError::NotInTimeline)?;
        if item.is_local_echo() {
            return Err(SourceError::NotEchoed);
        }
        let original = item.original_json().ok_or(SourceError::NotHeld)?;
        Ok(EventSource {
            original: pretty(original.json().get()),
            latest_edit: item.latest_edit_json().map(|edit| pretty(edit.json().get())),
        })
    }

    /// Fetches the message the reply `id` answers, which then shows on its
    /// row. A failure shows there too, as the reply's own state.
    pub(crate) async fn fetch_reply(&self, id: &ruma::EventId) {
        if let Err(error) = self.0.fetch_details_for_event(id).await {
            tracing::warn!(%error, %id, "couldn't fetch the message a reply answers");
        }
    }

    /// The oldest event the timeline holds, whether or not it shows it
    /// yet: the SDK holds back all but the newest events until older
    /// ones are asked for.
    pub(crate) async fn oldest_event(&self) -> Option<EventId> {
        self.0
            .items()
            .await
            .iter()
            .find_map(|item| match Item::from_sdk(item, &RoomState::default()) {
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

    /// Queues `draft` to be sent into the room.
    ///
    /// # Errors
    ///
    /// The message couldn't be stored in the queue.
    pub(crate) async fn send(&self, draft: &Draft) -> Result<(), QueueError> {
        #[cfg(any(test, feature = "test-support"))]
        self.fail_when_sends_are_broken().await?;
        let body = draft.body();
        let content = draft.html().map_or_else(
            || RoomMessageEventContentWithoutRelation::text_plain(&body),
            |html| RoomMessageEventContentWithoutRelation::text_html(&body, html),
        );
        let mentioned = draft.mentioned().into_iter().filter_map(|user| {
            OwnedUserId::try_from(user.as_str())
                .inspect_err(|error| tracing::warn!(%error, user = user.as_str(), "can't name a mention in m.mentions"))
                .ok()
        });
        let content = content.add_mentions(Mentions::with_user_ids(mentioned));
        let content = match draft.reply() {
            None => content.with_relation(None),
            Some(reply) => {
                let event_id =
                    ruma::OwnedEventId::try_from(reply.to.as_str()).map_err(|error| QueueError::Replied {
                        message: error.to_string(),
                    })?;
                let add_mentions = match reply.ping {
                    Ping::Author => AddMentions::Yes,
                    Ping::Quiet => AddMentions::No,
                };
                self.0
                    .room()
                    .make_reply_event(
                        content,
                        reply::Reply {
                            event_id,
                            enforce_thread: EnforceThread::MaybeThreaded,
                            add_mentions,
                        },
                    )
                    .await?
            }
        };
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

/// The core's items for the SDK's, oldest first, with the names people
/// go by after the changes `items` holds.
fn core_items(items: &Vector<Arc<TimelineItem>>, state: &RoomState) -> Shown {
    let mut state = state.clone();
    for item in items {
        state.names.follow(item);
    }
    let unfetched = unfetched_replies(items);
    let items: Vec<Item> = items.iter().filter_map(|item| Item::from_sdk(item, &state)).collect();
    let people = people_of(&items, &state.names);
    Shown {
        items,
        people,
        unfetched,
    }
}

/// A timeline's items as the core reads them, and the people they and the
/// room's state hold.
pub(crate) struct Shown {
    /// The items, oldest first.
    pub items: Vec<Item>,
    /// The people a message can mention, as [`people_of`] orders them.
    pub people: Vec<Person>,
    /// The replies whose replied-to message the timeline doesn't hold
    /// and hasn't been asked to fetch.
    pub unfetched: Vec<ruma::OwnedEventId>,
}

/// The server's replies in `items` whose replied-to message the timeline
/// hasn't fetched or been asked to.
fn unfetched_replies(items: &Vector<Arc<TimelineItem>>) -> Vec<ruma::OwnedEventId> {
    items
        .iter()
        .filter_map(|item| item.as_event())
        .filter(|event| {
            event
                .content()
                .in_reply_to()
                .is_some_and(|replied| matches!(replied.event, TimelineDetails::Unavailable))
        })
        .filter_map(|event| event.event_id().map(ToOwned::to_owned))
        .collect()
}

/// What changed in a live timeline.
enum Change {
    /// A batch of the SDK's changes to its items.
    Items(Vec<VectorDiff<Arc<TimelineItem>>>),
    /// The room's state, as the server gave it.
    State(RoomState),
}

/// What a room's state says, as far as its timeline reads it, and who
/// the account is in it.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
struct RoomState {
    /// The bridges in the room.
    bridges: Bridges,
    /// The names its people go by.
    names: Names,
    /// The account.
    you: Option<UserId>,
}

impl RoomState {
    /// Nothing known of `room`'s state yet, but who the account is.
    fn of(room: &Room) -> Self {
        Self {
            you: Some(UserId::from(room.own_user_id())),
            ..Self::default()
        }
    }
}

/// `room`'s state, asked of the server: sync carries neither bridge state
/// nor every member. Empty when the server can't say.
async fn room_state(room: &Room) -> RoomState {
    match room
        .client()
        .send(get_state_events::v3::Request::new(room.room_id().to_owned()))
        .await
    {
        Ok(state) => RoomState {
            bridges: Bridges::from_events(state.room_state.iter().map(|event| event.json().get())),
            names: Names::from_events(state.room_state.iter().map(|event| event.json().get())),
            ..RoomState::of(room)
        },
        Err(error) => {
            tracing::warn!(room = %room.room_id(), %error, "couldn't ask for the room's state");
            RoomState::of(room)
        }
    }
}

impl Names {
    /// These names after `item`, when it renames someone, or brings them
    /// in or out of the room.
    fn follow(&mut self, item: &TimelineItem) {
        let Some(event) = item.as_event() else {
            return;
        };
        if let TimelineItemContent::ProfileChange(change) = event.content()
            && let Some(name) = change.displayname_change()
        {
            self.rename(UserId::from(change.user_id()), name.new.clone());
        }
        if let TimelineItemContent::MembershipChange(change) = event.content() {
            match change.change() {
                Some(
                    MembershipChange::Joined
                    | MembershipChange::Invited
                    | MembershipChange::InvitationAccepted
                    | MembershipChange::KnockAccepted,
                ) => {
                    self.rename(UserId::from(change.user_id()), change.display_name());
                }
                Some(
                    MembershipChange::Left
                    | MembershipChange::Banned
                    | MembershipChange::Kicked
                    | MembershipChange::KickedAndBanned
                    | MembershipChange::InvitationRejected
                    | MembershipChange::InvitationRevoked,
                ) => self.leave(&UserId::from(change.user_id())),
                Some(_) | None => {}
            }
        }
    }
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
    fn from_sdk(item: &TimelineItem, state: &RoomState) -> Option<Self> {
        match item.kind() {
            TimelineItemKind::Virtual(VirtualTimelineItem::DateDivider(start)) => {
                Some(Self::Day(Date::local(Timestamp::from(*start))))
            }
            TimelineItemKind::Virtual(VirtualTimelineItem::ReadMarker | VirtualTimelineItem::TimelineStart) => None,
            TimelineItemKind::Event(event) => Self::from_sdk_event(event, state),
        }
    }

    /// The core's item for the SDK's event item: an unsent text while the
    /// server doesn't hold it, an event once it does. `None` for a deleted
    /// event.
    fn from_sdk_event(item: &EventTimelineItem, state: &RoomState) -> Option<Self> {
        if item.content().is_redacted() {
            return None;
        }
        match (item.event_id(), item.transaction_id()) {
            (None, Some(transaction)) => UnsentText::from_sdk(item, transaction, state).map(Self::Unsent),
            (Some(id), _) => Event::from_sdk(item, id, state).map(Self::Event),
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
    fn from_sdk(item: &EventTimelineItem, transaction: &TransactionId, state: &RoomState) -> Option<Self> {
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
            sender: Sender::from_sdk(item, &state.bridges),
            sent: Timestamp::from(item.timestamp()),
            body: text.body.clone(),
            formatted: formatted(&text.body, text.formatted.as_ref(), state),
            attempt,
        })
    }
}

impl Event {
    /// The core's event for the SDK's item the server holds as `id`.
    /// `None` for an item with no content to show, which a synced event
    /// always has.
    fn from_sdk(item: &EventTimelineItem, id: &ruma::EventId, state: &RoomState) -> Option<Self> {
        let Some(content) = Content::from_sdk(item, state) else {
            tracing::warn!(item = ?item.identifier(), "skipping a timeline item with no JSON");
            return None;
        };
        Some(Self {
            id: EventId::new(id.as_str()),
            sender: Sender::from_sdk(item, &state.bridges),
            sent: Timestamp::from(item.timestamp()),
            content,
            mentions_you: item.is_highlighted(),
            reply: item
                .content()
                .in_reply_to()
                .map(|replied| Box::new(Reply::from_sdk(&replied, state))),
        })
    }
}

impl Reply {
    /// The reply `replied` describes, with what the timeline knows of the
    /// message it answers.
    fn from_sdk(replied: &InReplyToDetails, state: &RoomState) -> Self {
        let quoted = match &replied.event {
            TimelineDetails::Unavailable | TimelineDetails::Pending => Quoted::Loading,
            TimelineDetails::Ready(event) if event.content.is_redacted() => Quoted::Deleted,
            TimelineDetails::Ready(event) => Quoted::Message {
                sender: Sender::from_embedded(event, &state.bridges),
                excerpt: Excerpt::from_sdk(&event.content, state),
            },
            TimelineDetails::Error(error) => Quoted::Failed(LoadError::from(&**error)),
        };
        Self {
            to: EventId::new(replied.event_id.as_str()),
            quoted,
        }
    }
}

impl Excerpt {
    /// A glimpse of `content`: a text's or a notice's words, from its
    /// formatted text when it has some so its spoilers stay covered, an
    /// emote's action, or what kind of message it is.
    fn from_sdk(content: &TimelineItemContent, state: &RoomState) -> Self {
        let words = |body: &str, html: Option<&FormattedBody>| {
            formatted(body, html, state).map_or_else(
                || body.split_whitespace().collect::<Vec<_>>().join(" "),
                |formatted| formatted.words(),
            )
        };
        match content.as_message().map(timeline::Message::msgtype) {
            Some(MessageType::Text(text)) => Self::Words(words(&text.body, text.formatted.as_ref())),
            Some(MessageType::Notice(notice)) => Self::Words(words(&notice.body, notice.formatted.as_ref())),
            Some(MessageType::Emote(emote)) => Self::Emote(words(&emote.body, emote.formatted.as_ref())),
            Some(MessageType::Image(_)) => Self::Image,
            Some(_) | None => Self::Other,
        }
    }
}

impl Content {
    /// What the SDK's item holds: a text, a notice or an emote by its
    /// body, with its mentions named as `state` has them, and any other
    /// event by its JSON. `None` for an event shown by its JSON that has
    /// none.
    fn from_sdk(item: &EventTimelineItem, state: &RoomState) -> Option<Self> {
        Some(match item.content().as_message().map(timeline::Message::msgtype) {
            Some(MessageType::Text(text)) => Self::Message(MessageContent::Text(Text {
                body: text.body.clone(),
                formatted: formatted(&text.body, text.formatted.as_ref(), state),
            })),
            Some(MessageType::Notice(notice)) => Self::Message(MessageContent::Notice(Notice {
                body: notice.body.clone(),
                formatted: formatted(&notice.body, notice.formatted.as_ref(), state),
            })),
            Some(MessageType::Emote(emote)) => Self::Emote {
                action: emote.body.clone(),
                formatted: formatted(&emote.body, emote.formatted.as_ref(), state),
            },
            Some(MessageType::Image(image)) => Self::Message(MessageContent::Image(Image::from_sdk(image, item))),
            Some(other) if other.msgtype() == LOAF_GIF => match Image::from_loaf_gif(other) {
                Some(image) => Self::Message(MessageContent::Image(image)),
                None => Self::unknown(item)?,
            },
            Some(_) | None => Self::unknown(item)?,
        })
    }

    /// `item` shown by its JSON; `None` when it has none.
    fn unknown(item: &EventTimelineItem) -> Option<Self> {
        Some(Self::Message(MessageContent::Unknown(Unknown {
            json: item.original_json()?.json().get().to_owned(),
        })))
    }
}

/// The msgtype of a GIF from Loaf's GIF server: its file is at an https
/// link, not on Matrix.
const LOAF_GIF: &str = "moe.loaf.gif";

/// What Loaf reads of a `moe.loaf.gif` message's content.
#[derive(Deserialize)]
struct LoafGif {
    /// Where the GIF is.
    url: Url,
    /// Its size, when the sender gave it.
    info: Option<LoafGifInfo>,
}

/// The size a `moe.loaf.gif` message gives its GIF.
#[derive(Deserialize)]
struct LoafGifInfo {
    /// Pixels across.
    #[serde(rename = "w")]
    width: Option<u32>,
    /// Pixels down.
    #[serde(rename = "h")]
    height: Option<u32>,
}

impl Image {
    /// The GIF a `moe.loaf.gif` message shows; `None` when its content has
    /// no https link.
    fn from_loaf_gif(message: &MessageType) -> Option<Self> {
        let gif: LoafGif = serde_json::from_value(serde_json::Value::Object(message.data().into_owned())).ok()?;
        let link = GifLink::new(gif.url)?;
        let size = gif.info.and_then(|info| PixelSize::new(info.width?, info.height?));
        Some(Self {
            caption: message.body().to_owned(),
            size,
            blurhash: None,
            media: ImageMedia::Web(link),
        })
    }

    /// The image `image` of `item` shows. Its blurhash is read from the
    /// event's JSON, under MSC2448's name or the one it had unstable.
    fn from_sdk(image: &ImageMessageEventContent, item: &EventTimelineItem) -> Self {
        let info = image.info.as_deref();
        let size = info.and_then(|info| {
            let side = |pixels: Option<ruma::UInt>| u32::try_from(u64::from(pixels?)).ok();
            PixelSize::new(side(info.width)?, side(info.height)?)
        });
        let blurhash = item.original_json().and_then(|json| {
            let event: serde_json::Value = json.deserialize_as().ok()?;
            let info = event.get("content")?.get("info")?;
            ["blurhash", "xyz.amorgan.blurhash"]
                .iter()
                .find_map(|key| info.get(key)?.as_str().and_then(Blurhash::new))
        });
        Self {
            caption: image.body.clone(),
            size,
            blurhash,
            media: ImageMedia::Matrix(MatrixImage {
                file: image.source.clone(),
                thumbnail: info.and_then(|info| info.thumbnail_source.clone()),
                gif: info
                    .and_then(|info| info.mimetype.as_deref())
                    .is_some_and(|mimetype| mimetype.eq_ignore_ascii_case("image/gif")),
            }),
        }
    }
}

/// Where an image's file is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImageMedia {
    /// On Matrix.
    Matrix(MatrixImage),
    /// At a link: a `moe.loaf.gif`'s GIF.
    Web(GifLink),
}

/// An https link to a `moe.loaf.gif`'s GIF.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GifLink(Url);

impl GifLink {
    /// `url`, when it is https.
    fn new(url: Url) -> Option<Self> {
        (url.scheme() == "https").then_some(Self(url))
    }
}

/// Where an image's file is on Matrix, and its thumbnail when the sender
/// gave one.
#[derive(Debug, Clone)]
pub struct MatrixImage {
    /// The file.
    file: MediaSource,
    /// The sender's thumbnail of it.
    thumbnail: Option<MediaSource>,
    /// Whether the sender says it is a GIF, whose thumbnails are stills.
    gif: bool,
}

// `MediaSource` has no `PartialEq` of its own.
#[expect(clippy::missing_trait_methods, reason = "`ne` is `eq` negated")]
impl PartialEq for MatrixImage {
    /// The same files at the same places.
    fn eq(&self, other: &Self) -> bool {
        place(&self.file) == place(&other.file)
            && self.thumbnail.as_ref().map(place) == other.thumbnail.as_ref().map(place)
            && self.gif == other.gif
    }
}

#[expect(
    clippy::missing_trait_methods,
    reason = "its one method is the derive's hidden check"
)]
impl Eq for MatrixImage {}

/// Where `source`'s file is.
const fn place(source: &MediaSource) -> &ruma::OwnedMxcUri {
    match source {
        MediaSource::Plain(uri) => uri,
        MediaSource::Encrypted(file) => &file.url,
    }
}

impl ImageMedia {
    /// The unencrypted Matrix file at `uri`, a GIF when `gif`; `None` when
    /// `uri` is no valid `mxc://` URI.
    pub(crate) fn from_mxc(uri: &str, gif: bool) -> Option<Self> {
        let file = ruma::OwnedMxcUri::from(uri);
        file.is_valid().then(|| {
            Self::Matrix(MatrixImage {
                file: MediaSource::Plain(file),
                thumbnail: None,
                gif,
            })
        })
    }

    /// Whether a preview of it is its whole file: a GIF at a link, which
    /// nothing thumbnails, or see [`MatrixImage::preview_is_full`].
    #[must_use]
    pub fn preview_is_full(&self) -> bool {
        match self {
            Self::Matrix(matrix) => matrix.preview_is_full(),
            Self::Web(_) => true,
        }
    }
}

impl MatrixImage {
    /// Whether a preview of it is its whole file: a GIF, whose thumbnails
    /// are stills, or an encrypted file the sender gave no thumbnail of,
    /// which the server can't make one of.
    fn preview_is_full(&self) -> bool {
        self.gif || matches!((&self.file, &self.thumbnail), (MediaSource::Encrypted(_), None))
    }

    /// What to ask matrix-sdk for to get `wanted` of this image.
    fn request(&self, wanted: ImageWanted) -> MediaRequestParameters {
        let (source, format) = match (wanted, &self.thumbnail) {
            (ImageWanted::Preview(_), _) if self.preview_is_full() => (self.file.clone(), MediaFormat::File),
            (ImageWanted::Preview(size), _) if matches!(self.file, MediaSource::Plain(_)) => (
                self.file.clone(),
                MediaFormat::Thumbnail(MediaThumbnailSettings::new(size.width().into(), size.height().into())),
            ),
            (ImageWanted::Preview(_), Some(thumbnail)) => (thumbnail.clone(), MediaFormat::File),
            (ImageWanted::Preview(_), None) | (ImageWanted::Full, _) => (self.file.clone(), MediaFormat::File),
        };
        MediaRequestParameters { source, format }
    }
}

/// Fetches the images an account's messages show: Matrix files through
/// the authenticated media endpoints when the server has them, decrypted,
/// and kept in the account's store; GIF links from the web, only from the
/// account's own server.
#[derive(Clone)]
pub(crate) struct Images {
    /// The account.
    client: Client,
    /// Fetches GIF links.
    web: Arc<dyn WebPages>,
}

impl Images {
    /// The bytes of `wanted` of `media`.
    ///
    /// # Errors
    ///
    /// The server couldn't be reached or refused, the file couldn't be
    /// decrypted, or matrix-sdk failed; for a link,
    /// [`MediaError::OutsideServer`] or [`MediaError::Web`].
    pub(crate) async fn fetch(&self, media: &ImageMedia, wanted: ImageWanted) -> Result<Vec<u8>, MediaError> {
        match media {
            ImageMedia::Matrix(matrix) => self
                .client
                .media()
                .get_media_content(&matrix.request(wanted), true)
                .await
                .map_err(|error| MediaError::from(&error)),
            ImageMedia::Web(GifLink(url)) => {
                self.check_on_server(url)?;
                Ok(self.web.image(url).await?)
            }
        }
    }

    /// Whether `url`'s host is the account's server or one of its
    /// subdomains, the only hosts a message may make Loaf fetch from.
    ///
    /// # Errors
    ///
    /// [`MediaError::OutsideServer`] for any other host.
    fn check_on_server(&self, url: &Url) -> Result<(), MediaError> {
        let server = self.client.user_id().map_or("", |user| user.server_name().as_str());
        let host = url.host_str().unwrap_or_default();
        let on_server =
            !server.is_empty() && (host == server || host.strip_suffix(server).is_some_and(|sub| sub.ends_with('.')));
        if on_server {
            return Ok(());
        }
        Err(MediaError::OutsideServer {
            host: host.to_owned(),
            server: server.to_owned(),
        })
    }
}

/// Asks the account's server for previews of web pages, which it makes
/// only for the sites it allows.
#[derive(Clone)]
pub struct ServerPreviews(Client);

impl ServerPreviews {
    /// The server's preview data for `url`, its `OpenGraph` fields by
    /// name; `None` when it has none or won't make one, which is logged.
    pub(crate) async fn data(&self, url: &url::Url) -> Option<serde_json::Value> {
        match self.0.media().get_media_preview(url.as_str(), None).await {
            Ok(data) => data.and_then(|raw| {
                serde_json::from_str(raw.get())
                    .inspect_err(|error| tracing::debug!(%error, %url, "the server's preview isn't JSON"))
                    .ok()
            }),
            Err(error) => {
                tracing::debug!(%error, %url, "the server has no preview of a link");
                None
            }
        }
    }
}

impl fmt::Debug for ServerPreviews {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ServerPreviews").finish_non_exhaustive()
    }
}

impl From<&matrix_sdk::Error> for MediaError {
    /// Why an image couldn't be fetched.
    fn from(error: &matrix_sdk::Error) -> Self {
        if let matrix_sdk::Error::DecryptorError(decryptor) = error {
            return Self::Undecryptable {
                message: decryptor.to_string(),
            };
        }
        match RequestError::from(error) {
            RequestError::CouldntReach(unreachable) => Self::CouldntReach(unreachable),
            RequestError::Refused(refusal) => Self::Refused(refusal),
            RequestError::Sdk(message) => Self::Sdk { message },
        }
    }
}

impl Sender {
    /// Who sent `item`, with their display name once the SDK has it, and
    /// the network one of `bridges` brought them from.
    fn from_sdk(item: &EventTimelineItem, bridges: &Bridges) -> Self {
        Self::of(item.sender(), item.sender_profile(), bridges)
    }

    /// Who sent the replied-to `event`, as [`Self::from_sdk`] names them.
    fn from_embedded(event: &EmbeddedEvent, bridges: &Bridges) -> Self {
        Self::of(&event.sender, &event.sender_profile, bridges)
    }

    /// The person `sender`, by the display name in `profile` once the SDK
    /// has it, and the network one of `bridges` brought them from.
    fn of(sender: &ruma::UserId, profile: &TimelineDetails<Profile>, bridges: &Bridges) -> Self {
        let name = match profile {
            TimelineDetails::Ready(profile) => profile.display_name.clone(),
            TimelineDetails::Unavailable | TimelineDetails::Pending | TimelineDetails::Error(_) => None,
        };
        let id = UserId::from(sender);
        Self {
            network: bridges.network_of(&id),
            id,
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

impl From<ReplyError> for QueueError {
    /// Why the message a reply answers couldn't be read.
    fn from(error: ReplyError) -> Self {
        Self::Replied {
            message: error.to_string(),
        }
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

/// The formatted text a message holds, with its mentions named as `state`
/// has them: its `html`, when that is HTML with something that shows, else
/// its plain `body` when that has web links.
fn formatted(body: &str, html: Option<&FormattedBody>, state: &RoomState) -> Option<Formatted> {
    let html = html.filter(|html| html.format == MessageFormat::Html);
    html.map_or_else(|| Formatted::from_plain(body), |html| Formatted::from_html(&html.body))
        .map(|formatted| formatted.named(&state.names, state.you.as_ref()))
}

/// `json` laid out with indents; as it is if it doesn't parse, which JSON
/// the SDK holds always does.
fn pretty(json: &str) -> String {
    serde_json::from_str::<serde_json::Value>(json)
        .and_then(|value| serde_json::to_string_pretty(&value))
        .unwrap_or_else(|_unparsed| json.to_owned())
}

#[cfg(test)]
mod unit_tests {
    use matrix_sdk::media::MediaFormat;
    use matrix_sdk::ruma::events::room::MediaSource;
    use serde_json::json;

    use super::{ImageWanted, MatrixImage, PixelSize};

    /// A source for an unencrypted file at `mxc://example.org/{media}`.
    fn plain(media: &str) -> MediaSource {
        MediaSource::Plain(format!("mxc://example.org/{media}").into())
    }

    /// A source for an encrypted file at `mxc://example.org/{media}`.
    fn encrypted(media: &str) -> MediaSource {
        serde_json::from_value(json!({ "file": {
            "url": format!("mxc://example.org/{media}"),
            "key": { "kty": "oct", "key_ops": ["encrypt", "decrypt"], "alg": "A256CTR", "k": "qcHVMSgYg-71CauWBezXI5qkaRb0LuIy-Wx5kIaHMIA", "ext": true },
            "iv": "X85+XgHN+HEAAAAAAAAAAA",
            "hashes": { "sha256": "5qG4fFnbbVdlAB1Q72JDKwCagV6Dbkx9uds4rSak37c" },
            "v": "v2",
        } }))
        .unwrap()
    }

    /// Where `wanted` of `media` is fetched from, and whether as a
    /// server thumbnail.
    fn fetched(media: &MatrixImage, wanted: ImageWanted) -> (String, bool) {
        let request = media.request(wanted);
        let place = super::place(&request.source).to_string();
        (place, matches!(request.format, MediaFormat::Thumbnail(_)))
    }

    /// A preview at the box an image shows in.
    fn preview() -> ImageWanted {
        ImageWanted::Preview(PixelSize::new(400, 320).unwrap())
    }

    #[test]
    fn an_unencrypted_preview_is_the_servers_thumbnail_of_the_file() {
        let media = MatrixImage {
            file: plain("file"),
            thumbnail: Some(plain("thumb")),
            gif: false,
        };

        assert_eq!(fetched(&media, preview()), ("mxc://example.org/file".to_owned(), true));
    }

    #[test]
    fn an_encrypted_preview_is_the_senders_thumbnail() {
        let media = MatrixImage {
            file: encrypted("file"),
            thumbnail: Some(encrypted("thumb")),
            gif: false,
        };

        assert_eq!(
            fetched(&media, preview()),
            ("mxc://example.org/thumb".to_owned(), false)
        );
    }

    #[test]
    fn an_encrypted_preview_without_a_thumbnail_is_the_file() {
        let media = MatrixImage {
            file: encrypted("file"),
            thumbnail: None,
            gif: false,
        };

        assert_eq!(fetched(&media, preview()), ("mxc://example.org/file".to_owned(), false));
    }

    #[test]
    fn the_full_image_is_always_the_file() {
        let media = MatrixImage {
            file: encrypted("file"),
            thumbnail: Some(encrypted("thumb")),
            gif: false,
        };

        assert_eq!(
            fetched(&media, ImageWanted::Full),
            ("mxc://example.org/file".to_owned(), false)
        );
    }

    #[test]
    fn a_preview_is_the_whole_file_only_when_its_fetched_as_the_file() {
        let thumbnailed = |file, thumbnail, gif| MatrixImage { file, thumbnail, gif };

        assert!(thumbnailed(plain("file"), None, true).preview_is_full());
        assert!(thumbnailed(encrypted("file"), None, false).preview_is_full());
        assert!(!thumbnailed(plain("file"), None, false).preview_is_full());
        assert!(!thumbnailed(encrypted("file"), Some(encrypted("thumb")), false).preview_is_full());
    }

    #[test]
    fn a_gifs_preview_is_its_whole_file() {
        let unencrypted = MatrixImage {
            file: plain("file"),
            thumbnail: Some(plain("thumb")),
            gif: true,
        };
        let encrypted = MatrixImage {
            file: encrypted("file"),
            thumbnail: Some(encrypted("thumb")),
            gif: true,
        };

        assert_eq!(
            fetched(&unencrypted, preview()),
            ("mxc://example.org/file".to_owned(), false)
        );
        assert_eq!(
            fetched(&encrypted, preview()),
            ("mxc://example.org/file".to_owned(), false)
        );
    }
}
