//! A room's messages, as rows ready to draw that stay current, and how far
//! they have loaded.

/// The bridges in a room, and whom they bring in.
mod bridges;
/// A message to send, and the people it mentions.
mod draft;
/// A message's formatted text, as the HTML Loaf allows.
mod formatted;
/// How far the messages have loaded, and why a load failed.
mod load;
/// Fetching an image a message shows.
mod media;
/// The names a room's people go by, for mentions.
mod names;
/// The people a message can mention.
mod people;
/// The rows, and how days and runs are worked out.
mod rows;
/// The only place in `timeline` that touches matrix-sdk's types.
mod sdk;
/// What became of a message the account sent.
mod send;
/// An event's source.
mod source;

pub use draft::{Draft, DraftPart, Ping, ReplyTo};
pub use formatted::{Formatted, person_linked};
pub use load::{Load, LoadError, OlderLoad, TimelineState, TimelineStates};
pub use media::{ImageWanted, MediaError};
pub use people::Person;
pub use rows::{
    Blurhash, Date, Emote, EventId, Excerpt, Image, Message, MessageContent, Network, Notice, PixelSize, Quoted, Reply,
    RowKey, RunPlace, Sender, Text, TimelineRow, Timestamp, Unknown,
};
pub(crate) use sdk::JoinedRoom;
pub use sdk::{GifLink, ImageMedia, MatrixImage, ServerPreviews};
pub use send::{Delivery, QueueError, SendError, Unsent};
pub use source::{EventSource, SourceError};

use alloc::sync::{Arc, Weak};
use core::fmt;
use core::time::Duration;
use std::sync::{Mutex, MutexGuard, PoisonError};

use eyeball::SharedObservable;
use eyeball_im::ObservableVector;
use futures_util::future::{self, BoxFuture, Either};
use futures_util::{StreamExt as _, pin_mut};
use matrix_sdk::ruma;
use tokio::sync::{Notify, mpsc, oneshot, watch};
use tokio::time::{sleep, timeout};

use crate::core::CoreRuntime;
use crate::retry::next_retry;
use crate::rooms::{AbortOnDrop, LiveList, reconcile};
use rows::{Item, rows_of};
use sdk::{Images, LiveTimeline, Shown};

/// How long a page that loaded waits for its rows before its state is
/// published: a page whose events draw no row brings none.
const ROWS_WAIT: Duration = Duration::from_secs(2);

/// A room's messages, kept current for as long as this is held. Dropping
/// it stops the work and ends everything it handed out; so does signing
/// out.
pub struct Timeline {
    /// What the task that follows the room keeps; gone once the task is.
    shared: Weak<Shared>,
    /// Fetches the images the room's messages show.
    images: Images,
    /// Asks the server for previews of the room's links.
    previews: ServerPreviews,
    /// Runs those fetches, which need the core's runtime.
    runtime: Arc<CoreRuntime>,
    /// The task that follows the room, stopped when this is dropped.
    _task: AbortOnDrop,
}

/// What a timeline's task keeps current.
struct Shared {
    /// The room's rows, oldest first.
    rows: Mutex<ObservableVector<TimelineRow>>,
    /// The people a message can mention.
    people: Mutex<Vec<Person>>,
    /// How far the messages have loaded.
    state: SharedObservable<TimelineState>,
    /// Wakes the task to load a page of older messages.
    older_wanted: Notify,
    /// The oldest event the rows show.
    oldest_shown: watch::Sender<Option<EventId>>,
    /// What the timeline was asked to do with the account's messages,
    /// for the task to do once the room's timeline is built.
    asked: mpsc::UnboundedSender<Ask>,
    /// Replies whose replied-to message is to be fetched.
    replies_wanted: mpsc::UnboundedSender<ruma::OwnedEventId>,
}

/// Something asked of the timeline's task, and where the outcome goes.
enum Ask {
    /// Something to do with a message of the account's.
    Queue {
        /// What to do.
        action: Action,
        /// Where the outcome goes.
        answer: oneshot::Sender<Result<(), QueueError>>,
    },
    /// An event's source.
    Source {
        /// The event.
        id: EventId,
        /// Where its source goes.
        answer: oneshot::Sender<Result<EventSource, SourceError>>,
    },
}

/// What a timeline does with a message of the account's.
enum Action {
    /// Queue this message to be sent.
    Send(Draft),
    /// Try this message again.
    SendAgain(Unsent),
    /// Take this message out of the queue.
    Delete(Unsent),
}

impl Timeline {
    /// A timeline of `room`, kept current by work that `spawn` runs in a
    /// task; its images are fetched on `runtime`.
    pub(crate) fn following(
        room: JoinedRoom,
        runtime: Arc<CoreRuntime>,
        spawn: impl FnOnce(BoxFuture<'static, ()>) -> AbortOnDrop,
    ) -> Self {
        let (asked, asks) = mpsc::unbounded_channel();
        let (replies_wanted, replies) = mpsc::unbounded_channel();
        let shared = Arc::new(Shared {
            rows: Mutex::default(),
            people: Mutex::default(),
            state: SharedObservable::new(TimelineState::opening()),
            older_wanted: Notify::new(),
            oldest_shown: watch::Sender::new(None),
            asked,
            replies_wanted,
        });
        let held = Arc::downgrade(&shared);
        Self {
            shared: held,
            images: room.images(),
            previews: room.previews(),
            runtime,
            _task: spawn(Box::pin(async move { shared.follow(&room, asks, replies).await })),
        }
    }

    /// The room's rows, oldest first: each day that has messages, then
    /// its messages and emotes. The list ends when this timeline is
    /// dropped or the account signs out.
    #[must_use]
    pub fn rows(&self) -> LiveList<TimelineRow> {
        self.shared
            .upgrade()
            .map_or_else(LiveList::ended, |shared| LiveList::from(&*lock(&shared.rows)))
    }

    /// The people a message can mention now: those who spoke in the
    /// messages held, the latest first, then the room's other members by
    /// name. Empty once the timeline has ended.
    #[must_use]
    pub fn people(&self) -> Vec<Person> {
        self.shared
            .upgrade()
            .map_or_else(Vec::new, |shared| lock(&shared.people).clone())
    }

    /// The bytes of `wanted` of an image a message of the room shows, by
    /// its `media`, awaited from any executor. Dropping the future stops
    /// the fetch; dropping this timeline doesn't.
    ///
    /// # Errors
    ///
    /// The server couldn't be reached or refused, the file couldn't be
    /// decrypted, or matrix-sdk failed.
    pub fn image(
        &self,
        media: &ImageMedia,
        wanted: ImageWanted,
    ) -> impl Future<Output = Result<Vec<u8>, MediaError>> + Send + use<> {
        let (images, media, runtime) = (self.images.clone(), media.clone(), Arc::clone(&self.runtime));
        async move { runtime.run(async move { images.fetch(&media, wanted).await }).await }
    }

    /// What asks the account's server for previews of the room's links.
    #[must_use]
    pub fn server_previews(&self) -> ServerPreviews {
        self.previews.clone()
    }

    /// How far the messages have loaded, now and as it changes; its first
    /// `next()` yields the current state at once. The states end when
    /// this timeline is dropped or the account signs out.
    #[must_use]
    pub fn states(&self) -> TimelineStates {
        self.shared.upgrade().map_or_else(TimelineStates::ended, |shared| {
            TimelineStates::new(shared.state.subscribe_reset())
        })
    }

    /// Loads a page of the messages before the oldest one held, which
    /// arrive as rows above it. Does nothing until the newest messages
    /// have loaded, while a page is loading or being retried, and once
    /// the room's first event is held.
    pub fn load_older(&self) {
        let Some(shared) = self.shared.upgrade() else {
            return;
        };
        let mut started = false;
        shared.state.update_if(|state| {
            started = state.newest == Load::Loaded && state.older == OlderLoad::More;
            if started {
                state.older = OlderLoad::Loading;
            }
            started
        });
        if started {
            shared.older_wanted.notify_one();
        }
    }

    /// Queues `draft` to be sent into the room, once the room's timeline
    /// has opened: as HTML with a link for each person it mentions, who
    /// are named in its `m.mentions`; as plain text when it mentions
    /// nobody. The message then has a row, which says what becomes of it.
    /// The message is handed over when this is called, in the order of
    /// the calls: the future gives the outcome, and dropping it leaves the
    /// message queued.
    ///
    /// # Errors
    ///
    /// [`QueueError::Ended`] when the timeline was dropped or the account
    /// signed out; [`QueueError::Sdk`] when the message couldn't be
    /// stored.
    pub fn send(&self, draft: &Draft) -> impl Future<Output = Result<(), QueueError>> + Send + use<> {
        self.ask(Action::Send(draft.clone()))
    }

    /// Tries `unsent` again: a message that failed, which shows as
    /// sending once more.
    ///
    /// # Errors
    ///
    /// [`QueueError::Gone`] when the message was sent or deleted
    /// meanwhile; the others as for [`Self::send`].
    pub fn send_again(&self, unsent: &Unsent) -> impl Future<Output = Result<(), QueueError>> + Send + use<> {
        self.ask(Action::SendAgain(unsent.clone()))
    }

    /// Takes `unsent` out of the queue, and its row with it. The messages
    /// queued behind it are then sent.
    ///
    /// # Errors
    ///
    /// As for [`Self::send_again`].
    pub fn delete(&self, unsent: &Unsent) -> impl Future<Output = Result<(), QueueError>> + Send + use<> {
        self.ask(Action::Delete(unsent.clone()))
    }

    /// Hands `action` to the timeline's task now, and gives a future of
    /// its outcome, which holds nothing of this timeline.
    fn ask(&self, action: Action) -> impl Future<Output = Result<(), QueueError>> + Send + use<> {
        let (answer, outcome) = oneshot::channel();
        let asked = self.shared.upgrade().ok_or(QueueError::Ended).and_then(|shared| {
            shared
                .asked
                .send(Ask::Queue { action, answer })
                .map_err(|_ended| QueueError::Ended)
        });
        async move {
            asked?;
            outcome.await.map_err(|_ended| QueueError::Ended)?
        }
    }

    /// The source of `id`: the event as the server sent it, and its
    /// latest edit.
    ///
    /// # Errors
    ///
    /// [`SourceError::NotInTimeline`] when the timeline no longer holds
    /// the event; [`SourceError::NotEchoed`] when the server hasn't sent
    /// the account's event back yet; [`SourceError::NotHeld`] when it holds
    /// it without the server's copy; [`SourceError::Ended`] when the
    /// timeline has ended.
    pub fn source(&self, id: &EventId) -> impl Future<Output = Result<EventSource, SourceError>> + Send + use<> {
        let (answer, outcome) = oneshot::channel();
        let asked = self.shared.upgrade().ok_or(SourceError::Ended).and_then(|shared| {
            shared
                .asked
                .send(Ask::Source { id: id.clone(), answer })
                .map_err(|_ended| SourceError::Ended)
        });
        async move {
            asked?;
            outcome.await.map_err(|_ended| SourceError::Ended)?
        }
    }
}

// Shows whether the timeline still follows its room.
impl fmt::Debug for Timeline {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Timeline")
            .field("following", &(self.shared.strong_count() > 0))
            .finish_non_exhaustive()
    }
}

impl Shared {
    /// Asks sync for every event of `room`, then keeps the rows and the
    /// state showing its messages, and does what the timeline is asked
    /// with the account's messages, for as long as it is polled. Dropping
    /// this future drops them, which ends every list and every state
    /// handed out.
    async fn follow(
        &self,
        room: &JoinedRoom,
        mut asks: mpsc::UnboundedReceiver<Ask>,
        mut replies: mpsc::UnboundedReceiver<ruma::OwnedEventId>,
    ) {
        room.subscribe().await;
        let timeline = retried(
            || LiveTimeline::build(room),
            |error| self.set_newest(Load::Failed(error)),
        )
        .await;
        // A failure leaves the room's queue stopped, and it outlives the
        // timeline that was open then.
        timeline.resume_sending();
        let (shown, changes) = timeline.items().await;
        let holds_an_event = shown.items.iter().any(|item| matches!(item, Item::Event(_)));
        self.show(shown);
        self.set_newest(if holds_an_event { Load::Loaded } else { Load::Loading });
        let show_changes = async {
            pin_mut!(changes);
            while let Some(shown) = changes.next().await {
                self.show(shown);
            }
        };
        let load_pages = async {
            if !holds_an_event {
                self.load_newest(&timeline).await;
            }
            self.load_older_pages(&timeline).await
        };
        // Runs after `load_pages` on each wake, so a page that reached the
        // start is published before a later loss of it is.
        let reopen_older = async {
            let short_of_start = timeline.short_of_start().await;
            pin_mut!(short_of_start);
            while short_of_start.next().await.is_some() {
                self.state.update_if(|state| {
                    let at_start = state.older == OlderLoad::Start;
                    if at_start {
                        state.older = OlderLoad::More;
                    }
                    at_start
                });
            }
        };
        let answer_asks = async {
            while let Some(ask) = asks.recv().await {
                // The caller may have stopped waiting.
                match ask {
                    Ask::Queue { action, answer } => {
                        let outcome = match action {
                            Action::Send(draft) => timeline.send(&draft).await,
                            Action::SendAgain(unsent) => timeline.send_again(&unsent).await,
                            Action::Delete(unsent) => timeline.delete(&unsent).await,
                        };
                        drop(answer.send(outcome));
                    }
                    Ask::Source { id, answer } => drop(answer.send(timeline.source(&id).await)),
                }
            }
        };
        // The SDK skips a reply whose message is fetched or being fetched,
        // and only replies it hasn't tried are asked for, so each is tried
        // once: a failure shows on its row.
        let fetch_replies = async {
            while let Some(reply) = replies.recv().await {
                timeline.fetch_reply(&reply).await;
            }
        };
        Box::pin(future::join5(
            show_changes,
            load_pages,
            reopen_older,
            answer_asks,
            fetch_replies,
        ))
        .await;
    }

    /// Shows the items as the room's rows, and keeps the people.
    fn show(
        &self,
        Shown {
            items,
            people,
            unfetched,
        }: Shown,
    ) {
        *lock(&self.people) = people;
        for reply in unfetched {
            drop(self.replies_wanted.send(reply));
        }
        let oldest = items.iter().find_map(|item| match item {
            Item::Event(event) => Some(event.id.clone()),
            Item::Day(_) | Item::Unsent(_) => None,
        });
        reconcile(&mut lock(&self.rows), rows_of(items));
        self.oldest_shown.send_if_modified(|shown| {
            let changed = *shown != oldest;
            *shown = oldest;
            changed
        });
    }

    /// Loads the newest messages of a room that holds no event: they
    /// have loaded once a page has, or once sync brings an event, which
    /// ends the tries of that page. A page that fails is tried again
    /// until it loads.
    async fn load_newest(&self, timeline: &LiveTimeline) {
        let mut oldest_shown = self.oldest_shown.subscribe();
        let page = self.load_page(timeline, |error| self.set_newest(Load::Failed(error)));
        let synced = async { drop(oldest_shown.wait_for(Option::is_some).await) };
        pin_mut!(page, synced);
        let older = match future::select(page, synced).await {
            Either::Left((older, _synced)) => older,
            Either::Right(((), _page)) => OlderLoad::More,
        };
        self.state.set(TimelineState {
            newest: Load::Loaded,
            older,
        });
    }

    /// Loads a page of older messages each time one is asked for. A page
    /// that fails is tried again until it loads.
    async fn load_older_pages(&self, timeline: &LiveTimeline) -> ! {
        loop {
            self.older_wanted.notified().await;
            let older = self
                .load_page(timeline, |error| self.set_older(OlderLoad::Failed(error)))
                .await;
            self.set_older(older);
        }
    }

    /// Loads a page of older messages, trying again after each failure,
    /// which goes to `report`. Gives what the page says of older ones
    /// once the rows show the page, or after [`ROWS_WAIT`] when the page
    /// brings none: the SDK answers before its timeline holds the page,
    /// a caller told of more may ask for the next page at once, and one
    /// told of the start draws the rows as all there are. A page that
    /// reached the start says there are more when a sync that skipped
    /// events has since left the timeline short of it.
    async fn load_page(&self, timeline: &LiveTimeline, report: impl FnMut(LoadError)) -> OlderLoad {
        let mut oldest_shown = self.oldest_shown.subscribe();
        let shown_before = oldest_shown.borrow_and_update().clone();
        let held_before = timeline.oldest_event().await;
        let older = retried(|| timeline.load_older(), report).await;
        let page_shown = async {
            loop {
                let shown = oldest_shown.borrow_and_update().clone();
                let held = timeline.oldest_event().await;
                // The SDK shows events it held back before it asks the
                // server, and those are older rows too. A page from the
                // server moves the oldest event the timeline holds, and
                // is shown once the rows start there; one made only of
                // events held back leaves it, and the rows start after it.
                let shown_whole = if held == held_before {
                    shown != shown_before && shown != held
                } else {
                    shown == held
                };
                if shown_whole || oldest_shown.changed().await.is_err() {
                    return;
                }
            }
        };
        // A timeout means the page brought no rows.
        drop(timeout(ROWS_WAIT, page_shown).await);
        if older == OlderLoad::Start && timeline.is_short_of_start().await {
            OlderLoad::More
        } else {
            older
        }
    }

    /// Publishes `newest` as the state of the newest messages.
    fn set_newest(&self, newest: Load) {
        self.state.update(|state| state.newest = newest);
    }

    /// Publishes `older` as the state of the older messages.
    fn set_older(&self, older: OlderLoad) {
        self.state.update(|state| state.older = older);
    }
}

/// What `attempt` gives once it works: each failure goes to `report`,
/// and the next try comes after the doubling wait.
async fn retried<T, Fut>(mut attempt: impl FnMut() -> Fut, mut report: impl FnMut(LoadError)) -> T
where
    Fut: Future<Output = Result<T, LoadError>>,
{
    let mut wait: Option<Duration> = None;
    loop {
        match attempt().await {
            Ok(loaded) => return loaded,
            Err(error) => {
                report(error);
                let delay = next_retry(wait);
                wait = Some(delay);
                sleep(delay).await;
            }
        }
    }
}

/// Locks `mutex`, whether or not a holder panicked.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
