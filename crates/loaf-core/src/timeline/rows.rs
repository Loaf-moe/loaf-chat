//! The rows a room's messages show as, and how days and runs are worked
//! out.

use core::num::NonZeroU32;

use chrono::{DateTime, Local, NaiveDate, TimeZone as _};

use crate::links::LoneLink;
use crate::rooms::Keyed;
use crate::session::UserId;

use super::formatted::Formatted;
use super::load::LoadError;
use super::sdk::ImageMedia;
use super::send::{Delivery, SendError, Unsent};

/// One row of a room's messages, in the order they show.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TimelineRow {
    /// A local day that has messages, above its first one.
    Day(Date),
    /// A text, a notice, or an event shown as its JSON.
    Message(Message),
    /// An action someone sent with `/me`, on a line of its own.
    Emote(Emote),
}

/// What tells one row from another as the rows change.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum RowKey {
    /// A day's label.
    Day(Date),
    /// An event's row.
    Event(EventId),
    /// The row of a message the server doesn't hold yet.
    Unsent(Unsent),
}

impl Keyed for TimelineRow {
    type Key = RowKey;

    fn key(&self) -> RowKey {
        match self {
            Self::Day(day) => RowKey::Day(*day),
            Self::Message(message) => match &message.delivery {
                Delivery::Sent(id) => RowKey::Event(id.clone()),
                Delivery::Sending(unsent) | Delivery::Failed(unsent, _) => RowKey::Unsent(unsent.clone()),
            },
            Self::Emote(emote) => RowKey::Event(emote.id.clone()),
        }
    }
}

/// Something someone sent, shown under their avatar and name or under
/// their message above.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    /// Whether the server holds it, and as which event.
    pub delivery: Delivery,
    /// Who sent it.
    pub sender: Sender,
    /// When it was sent: the server's time, or this device's until the
    /// server holds it.
    pub sent: Timestamp,
    /// Whether it shows the avatar, name and time.
    pub place: RunPlace,
    /// What it shows.
    pub content: MessageContent,
    /// Whether it mentions the account, by the account's notification
    /// rules.
    pub mentions_you: bool,
    /// The message it replies to, when it is a reply.
    pub reply: Option<Box<Reply>>,
}

/// The message a reply answers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reply {
    /// The replied-to event.
    pub to: EventId,
    /// What is known of it.
    pub quoted: Quoted,
}

/// What is known of the message a reply answers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Quoted {
    /// It isn't in the timeline yet; the core is fetching it.
    Loading,
    /// It, by who sent it and a glimpse of what it says.
    Message {
        /// Who sent it.
        sender: Sender,
        /// What it says, in brief.
        excerpt: Excerpt,
    },
    /// It was deleted.
    Deleted,
    /// Fetching it failed; the core doesn't try again.
    Failed(LoadError),
}

/// A glimpse of what a message says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Excerpt {
    /// Its words on one line, spoilers covered.
    Words(String),
    /// An emote's action, its words on one line.
    Emote(String),
    /// An image.
    Image,
    /// Anything else.
    Other,
}

impl Message {
    /// The link it previews: a text that is one https link and nothing
    /// else, unless it came from Discord, whose own embed previews it.
    #[must_use]
    pub fn previewed_link(&self) -> Option<LoneLink> {
        if self.sender.network == Some(Network::Discord) {
            return None;
        }
        match &self.content {
            MessageContent::Text(text) => text.lone_link(),
            MessageContent::Notice(_) | MessageContent::Image(_) | MessageContent::Unknown(_) => None,
        }
    }

    /// What names the message: its event id, or the transaction id it is
    /// queued under until the server holds it.
    #[must_use]
    pub fn id(&self) -> &str {
        match &self.delivery {
            Delivery::Sent(id) => id.as_str(),
            Delivery::Sending(unsent) | Delivery::Failed(unsent, _) => unsent.as_str(),
        }
    }
}

/// Where a message sits in its sender's run of messages.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunPlace {
    /// The run's first message: it shows the avatar, name and time.
    Lead,
    /// A later message of the run: it shows only what it says.
    Continued,
}

/// What a message shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MessageContent {
    /// An `m.text` message.
    Text(Text),
    /// An `m.notice` message.
    Notice(Notice),
    /// An `m.image` message.
    Image(Image),
    /// Any other event.
    Unknown(Unknown),
}

/// An `m.image` message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Image {
    /// Its caption, or its file's name when it has none.
    pub caption: String,
    /// Its size as the sender gave it, when that is a size an image can
    /// have.
    pub size: Option<PixelSize>,
    /// The blurred preview the sender gave, to draw while it loads.
    pub blurhash: Option<Blurhash>,
    /// Where its file and thumbnail are, for [`Timeline::image`](super::Timeline::image).
    pub media: ImageMedia,
}

/// A width and height in pixels, each from 1 to [`PixelSize::LARGEST`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PixelSize {
    /// Pixels across.
    width: NonZeroU32,
    /// Pixels down.
    height: NonZeroU32,
}

impl PixelSize {
    /// The widest or tallest an image's side may be.
    pub const LARGEST: u32 = 0x8000;

    /// `width` by `height`; `None` when either is 0 or over
    /// [`PixelSize::LARGEST`].
    #[must_use]
    pub fn new(width: u32, height: u32) -> Option<Self> {
        let side = |pixels: u32| NonZeroU32::new(pixels).filter(|side| side.get() <= Self::LARGEST);
        Some(Self {
            width: side(width)?,
            height: side(height)?,
        })
    }

    /// Pixels across.
    #[must_use]
    pub const fn width(self) -> u32 {
        self.width.get()
    }

    /// Pixels down.
    #[must_use]
    pub const fn height(self) -> u32 {
        self.height.get()
    }
}

/// A blurred preview of an image, as a blurhash string the sender wrote.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Blurhash(String);

impl Blurhash {
    /// `hash` trimmed; `None` when nothing is left.
    pub(crate) fn new(hash: &str) -> Option<Self> {
        let hash = hash.trim();
        (!hash.is_empty()).then(|| Self(hash.to_owned()))
    }

    /// The string as the sender wrote it.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// An `m.text` message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Text {
    /// Its plain-text body, as the sender wrote it.
    pub body: String,
    /// Its formatted text, when it has any that shows.
    pub formatted: Option<Formatted>,
}

impl Text {
    /// The link the message is, when it is one https link and nothing
    /// else.
    #[must_use]
    pub fn lone_link(&self) -> Option<LoneLink> {
        LoneLink::of(&self.body)
    }
}

/// An `m.notice` message: text a bot or a bridge sent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    /// Its plain-text body, as the sender wrote it.
    pub body: String,
    /// Its formatted text, when it has any that shows.
    pub formatted: Option<Formatted>,
}

/// An event with no type of its own here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unknown {
    /// The event's JSON exactly as the server sent it.
    pub json: String,
}

/// An `m.emote` message: an action someone sent with `/me`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Emote {
    /// The event.
    pub id: EventId,
    /// Who sent it.
    pub sender: Sender,
    /// When the server says it was sent.
    pub sent: Timestamp,
    /// What follows the sender's name: "waves".
    pub action: String,
    /// The action with its formatting, when it has any that shows.
    pub formatted: Option<Formatted>,
    /// Whether it mentions the account, by the account's notification
    /// rules.
    pub mentions_you: bool,
}

/// A chat network a bridge brings people in from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Network {
    /// Discord.
    Discord,
}

/// Who sent an event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sender {
    /// Their user id.
    pub id: UserId,
    /// Their display name in the room, when they have one.
    pub name: Option<String>,
    /// The network a bridge brought them in from, when one did.
    pub network: Option<Network>,
}

/// A Matrix event id such as `$abc`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct EventId(String);

impl EventId {
    /// The event id `id`, as Matrix writes it.
    pub(crate) fn new(id: impl Into<String>) -> Self {
        Self(id.into())
    }

    /// The id as Matrix writes it: `$abc`.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// A moment, as milliseconds since the Unix epoch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Timestamp(u64);

impl Timestamp {
    /// The moment `millis` milliseconds after the Unix epoch.
    #[must_use]
    pub const fn from_millis(millis: u64) -> Self {
        Self(millis)
    }

    /// Milliseconds since the Unix epoch.
    #[must_use]
    pub const fn as_millis(self) -> u64 {
        self.0
    }

    /// This moment in this device's time zone. A moment the calendar
    /// can't hold reads as now.
    #[must_use]
    pub fn local(self) -> DateTime<Local> {
        i64::try_from(self.0)
            .ok()
            .and_then(|millis| Local.timestamp_millis_opt(millis).single())
            .unwrap_or_else(Local::now)
    }
}

/// A day on the calendar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Date(NaiveDate);

impl Date {
    /// The day `moment` falls on in this device's time zone.
    #[must_use]
    pub fn local(moment: Timestamp) -> Self {
        Self(moment.local().date_naive())
    }

    /// Today in this device's time zone.
    #[must_use]
    pub fn today() -> Self {
        Self(Local::now().date_naive())
    }

    /// The day before this one; `None` on the calendar's first day.
    #[must_use]
    pub fn previous(self) -> Option<Self> {
        self.0.pred_opt().map(Self)
    }
}

impl From<NaiveDate> for Date {
    /// The calendar day `day`.
    fn from(day: NaiveDate) -> Self {
        Self(day)
    }
}

impl From<Date> for NaiveDate {
    /// The day as chrono writes it, to format.
    fn from(day: Date) -> Self {
        day.0
    }
}

/// One thing a room's timeline holds, before runs are worked out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Item {
    /// The start of a local day.
    Day(Date),
    /// An event.
    Event(Event),
    /// A text the account sent that the server doesn't hold yet.
    Unsent(UnsentText),
}

/// A text the account sent that the server doesn't hold yet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct UnsentText {
    /// The message in the queue.
    pub unsent: Unsent,
    /// The account.
    pub sender: Sender,
    /// When it was queued, by this device's clock.
    pub sent: Timestamp,
    /// What it says.
    pub body: String,
    /// What it says, with its formatting, when it has any that shows.
    pub formatted: Option<Formatted>,
    /// What became of the last try at sending it.
    pub attempt: Attempt,
}

/// What became of the last try at sending an unsent text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Attempt {
    /// It is queued or on its way.
    Pending,
    /// It failed.
    Failed(SendError),
}

/// An event a room's timeline holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Event {
    /// The event.
    pub id: EventId,
    /// Who sent it.
    pub sender: Sender,
    /// When the server says it was sent.
    pub sent: Timestamp,
    /// What it holds.
    pub content: Content,
    /// Whether it mentions the account.
    pub mentions_you: bool,
    /// The message it replies to, when it is a reply.
    pub reply: Option<Box<Reply>>,
}

/// What an event holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Content {
    /// What shows as a message: a text, a notice, or any other event.
    Message(MessageContent),
    /// An `m.emote` message's action.
    Emote {
        /// Its plain words.
        action: String,
        /// Its formatting, when it has any that shows.
        formatted: Option<Formatted>,
    },
}

/// `items` as rows: each day that has an event under it, each emote on its
/// own line, and each other event as a message that leads its sender's run
/// or continues it. A run is one sender's messages in a row; a day, an
/// emote or another sender ends it.
pub(crate) fn rows_of(items: Vec<Item>) -> Vec<TimelineRow> {
    let mut rows: Vec<TimelineRow> = Vec::with_capacity(items.len());
    for item in items {
        let row = match item {
            Item::Day(day) => {
                rows.pop_if(|above| matches!(above, TimelineRow::Day(_)));
                TimelineRow::Day(day)
            }
            Item::Event(event) => event.into_row(rows.last()),
            Item::Unsent(text) => TimelineRow::Message(text.into_message(rows.last())),
        };
        rows.push(row);
    }
    rows.pop_if(|last| matches!(last, TimelineRow::Day(_)));
    rows
}

impl Event {
    /// This event as the row under `above`. A reply leads a run of its
    /// own, so the line naming what it answers sits by its sender's name.
    fn into_row(self, above: Option<&TimelineRow>) -> TimelineRow {
        let place = if self.reply.is_some() {
            RunPlace::Lead
        } else {
            place_under(&self.sender, above)
        };
        match self.content {
            Content::Emote { action, formatted } => TimelineRow::Emote(Emote {
                id: self.id,
                sender: self.sender,
                sent: self.sent,
                action,
                formatted,
                mentions_you: self.mentions_you,
            }),
            Content::Message(content) => TimelineRow::Message(Message {
                delivery: Delivery::Sent(self.id),
                sender: self.sender,
                sent: self.sent,
                place,
                content,
                mentions_you: self.mentions_you,
                reply: self.reply,
            }),
        }
    }
}

impl UnsentText {
    /// This text as the message under `above`.
    fn into_message(self, above: Option<&TimelineRow>) -> Message {
        let place = place_under(&self.sender, above);
        Message {
            delivery: match self.attempt {
                Attempt::Pending => Delivery::Sending(self.unsent),
                Attempt::Failed(error) => Delivery::Failed(self.unsent, error),
            },
            sender: self.sender,
            sent: self.sent,
            place,
            content: MessageContent::Text(Text {
                body: self.body,
                formatted: self.formatted,
            }),
            mentions_you: false,
            reply: None,
        }
    }
}

/// Where a message from `sender` sits under `above`: it continues a run
/// only under a message from the same sender.
fn place_under(sender: &Sender, above: Option<&TimelineRow>) -> RunPlace {
    match above {
        Some(TimelineRow::Message(message)) if message.sender.id == sender.id => RunPlace::Continued,
        Some(TimelineRow::Message(_) | TimelineRow::Day(_) | TimelineRow::Emote(_)) | None => RunPlace::Lead,
    }
}

#[cfg(test)]
mod unit_tests {
    use super::*;

    fn sender(user: &str) -> Sender {
        Sender {
            id: UserId::try_from(user).unwrap(),
            name: None,
            network: None,
        }
    }

    fn said(id: &str, user: &str, content: Content) -> Item {
        Item::Event(Event {
            id: EventId::new(id),
            sender: sender(user),
            sent: Timestamp::from_millis(0),
            content,
            mentions_you: false,
            reply: None,
        })
    }

    fn text(id: &str, user: &str) -> Item {
        said(
            id,
            user,
            Content::Message(MessageContent::Text(Text {
                body: id.to_owned(),
                formatted: None,
            })),
        )
    }

    /// The `day`th of December 2026.
    fn december(day: u32) -> Date {
        NaiveDate::from_ymd_opt(2026, 12, day).unwrap().into()
    }

    /// Each row as a word: a day, an emote, or a message's place.
    fn shape(rows: &[TimelineRow]) -> Vec<&'static str> {
        rows.iter()
            .map(|row| match row {
                TimelineRow::Day(_) => "day",
                TimelineRow::Emote(_) => "emote",
                TimelineRow::Message(message) => match message.place {
                    RunPlace::Lead => "lead",
                    RunPlace::Continued => "continued",
                },
            })
            .collect()
    }

    #[test]
    fn a_reply_leads_a_run_of_its_own() {
        let mut reply = text("$2", "@mika:x.org");
        if let Item::Event(event) = &mut reply {
            event.reply = Some(Box::new(Reply {
                to: EventId::new("$0"),
                quoted: Quoted::Loading,
            }));
        }
        let rows = rows_of(vec![text("$1", "@mika:x.org"), reply, text("$3", "@mika:x.org")]);
        assert_eq!(shape(&rows), ["lead", "lead", "continued"]);
    }

    #[test]
    fn one_persons_messages_lead_then_continue() {
        let rows = rows_of(vec![
            text("$1", "@mika:x.org"),
            text("$2", "@mika:x.org"),
            text("$3", "@mika:x.org"),
        ]);
        assert_eq!(shape(&rows), ["lead", "continued", "continued"]);
    }

    #[test]
    fn another_sender_starts_a_run() {
        let rows = rows_of(vec![
            text("$1", "@mika:x.org"),
            text("$2", "@mika:x.org"),
            text("$3", "@juno:x.org"),
            text("$4", "@mika:x.org"),
        ]);
        assert_eq!(shape(&rows), ["lead", "continued", "lead", "lead"]);
    }

    #[test]
    fn a_day_starts_a_run() {
        let rows = rows_of(vec![
            text("$1", "@mika:x.org"),
            Item::Day(december(19)),
            text("$2", "@mika:x.org"),
        ]);
        assert_eq!(shape(&rows), ["lead", "day", "lead"]);
        assert_eq!(rows.get(1), Some(&TimelineRow::Day(december(19))));
    }

    #[test]
    fn a_day_with_nothing_under_it_is_left_out() {
        let rows = rows_of(vec![
            Item::Day(december(17)),
            Item::Day(december(18)),
            text("$1", "@mika:x.org"),
            Item::Day(december(19)),
        ]);
        assert_eq!(shape(&rows), ["day", "lead"]);
        assert_eq!(rows.first(), Some(&TimelineRow::Day(december(18))));
    }

    #[test]
    fn an_emote_ends_the_run_and_the_next_message_leads() {
        let rows = rows_of(vec![
            text("$1", "@mika:x.org"),
            said(
                "$2",
                "@mika:x.org",
                Content::Emote {
                    action: "waves".to_owned(),
                    formatted: None,
                },
            ),
            text("$3", "@mika:x.org"),
        ]);
        assert_eq!(shape(&rows), ["lead", "emote", "lead"]);
    }

    #[test]
    fn an_unknown_event_sits_in_a_run() {
        let json = Unknown { json: "{}".to_owned() };
        let rows = rows_of(vec![
            text("$1", "@juno:x.org"),
            said(
                "$2",
                "@juno:x.org",
                Content::Message(MessageContent::Unknown(json.clone())),
            ),
        ]);
        assert_eq!(shape(&rows), ["lead", "continued"]);
        let Some(TimelineRow::Message(second)) = rows.get(1) else {
            panic!("the second row is a message");
        };
        assert_eq!(second.content, MessageContent::Unknown(json));
    }

    #[test]
    fn a_removed_lead_hands_the_lead_on() {
        let both = rows_of(vec![text("$1", "@mika:x.org"), text("$2", "@mika:x.org")]);
        let one = rows_of(vec![text("$2", "@mika:x.org")]);
        assert_eq!(shape(&both), ["lead", "continued"]);
        assert_eq!(shape(&one), ["lead"]);
    }

    #[test]
    fn a_moment_the_calendar_cant_hold_reads_as_now() {
        let before = Local::now();
        let read = Timestamp::from_millis(u64::MAX).local();
        assert!(before <= read && read <= Local::now());
    }

    #[test]
    fn a_size_takes_sides_from_one_to_the_largest() {
        assert_eq!(
            PixelSize::new(1, PixelSize::LARGEST).map(|size| (size.width(), size.height())),
            Some((1, 0x8000))
        );
    }

    #[test]
    fn a_size_with_a_side_of_nothing_or_too_much_is_none() {
        assert_eq!(PixelSize::new(0, 10), None);
        assert_eq!(PixelSize::new(10, PixelSize::LARGEST + 1), None);
    }

    #[test]
    fn a_blurhash_is_trimmed_and_never_empty() {
        assert_eq!(Blurhash::new("  LEHV  ").map(|hash| hash.0), Some("LEHV".to_owned()));
        assert_eq!(Blurhash::new("   "), None);
    }
}
