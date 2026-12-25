//! The open room: its header, and its messages under it, newest at the
//! bottom. Older messages load as the list nears its top.

use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render, SharedString,
    Styled as _, Subscription, Window, div,
};
use loaf_core::timeline::{
    Date, Load, MessageContent, OlderLoad, RunPlace, Sender, Timeline, TimelineRow, TimelineState,
};

use crate::bridge::{Bridge, ObservedTimeline, TimelineChange};
use crate::messages::{self, LOADING_OLDER_MESSAGES, NO_MESSAGES_YET};
use crate::ui::list_row::Lead;
use crate::ui::message::{DayLabel, EmoteRow, LoadNotice, MessageBody, MessageRow};
use crate::ui::message_list::{ListChange, MessageList, MessageListState};
use crate::ui::pane_header::PaneHeader;
use crate::ui::text::{Text, TextStyle, Tone};

/// One room's messages, beside the column its row was picked in.
pub struct Conversation {
    /// The room's name, as its row shows it now.
    name: SharedString,
    /// What leads the row: a channel's hash, a person's avatar.
    lead: Lead,
    /// The server the messages come from, as errors name it.
    server: SharedString,
    /// The room's rows and how far they have loaded.
    timeline: Entity<ObservedTimeline<ShownRow>>,
    /// How far the rows are scrolled.
    list: Entity<MessageListState>,
    /// Applies the rows' changes to the list, and loads older messages as
    /// the rows, the load state and the scroll change.
    _following: [Subscription; 3],
}

impl Conversation {
    /// The messages `timeline` holds, of the room the column lists as
    /// `name` led by `lead`, on `server`.
    pub fn new(
        timeline: Timeline,
        name: SharedString,
        lead: Lead,
        server: SharedString,
        cx: &mut Context<Self>,
    ) -> Self {
        let timeline = Bridge::observe_timeline(timeline, cx);
        let count = timeline.read(cx).rows().len();
        let list = cx.new(|cx| {
            let mut list = MessageListState::new(cx);
            list.apply(ListChange::Reset { count }, cx);
            list
        });
        let following = [
            cx.subscribe(&timeline, |this, _, change: &TimelineChange, cx| {
                this.list.update(cx, |list, cx| {
                    for change in change.changes() {
                        list.apply(*change, cx);
                    }
                });
                this.load_older_when_due(cx);
                cx.notify();
            }),
            cx.observe(&timeline, |this, _, cx| {
                // What is over the first row follows the load state.
                this.list.update(cx, MessageListState::redraw_above);
                this.load_older_when_due(cx);
                cx.notify();
            }),
            cx.observe(&list, |this, _, cx| this.load_older_when_due(cx)),
        ];
        Self {
            name,
            lead,
            server,
            timeline,
            list,
            _following: following,
        }
    }

    /// Shows the room under `name` led by `lead`, as its row now does.
    pub fn show_as(&mut self, name: SharedString, lead: Lead, cx: &mut Context<Self>) {
        self.name = name;
        self.lead = lead;
        cx.notify();
    }

    /// Asks for a page of older messages when the list is near its top,
    /// or shows no row at all: a room whose held events all fold into
    /// other messages. The timeline takes the ask only when there may be
    /// more and none is loading.
    fn load_older_when_due(&self, cx: &App) {
        let timeline = self.timeline.read(cx);
        if timeline.rows().is_empty() || self.list.read(cx).is_near_top() {
            timeline.load_older();
        }
    }

    /// The rows in their list, with what loads older messages over the
    /// first one.
    fn list(&self) -> MessageList {
        let rows = self.timeline.clone();
        let slot = self.timeline.clone();
        let server = self.server.clone();
        let today = Date::today();
        MessageList::new(
            "messages",
            &self.list,
            move |index, _, cx| {
                rows.read(cx)
                    .rows()
                    .get(index)
                    .map_or_else(|| div().into_any_element(), |row| row.draw(today))
            },
            move |_, cx| draw_older_notice(&slot.read(cx).state().older, &server),
        )
    }

    /// What fills the pane while the room shows no row: the loading loaf,
    /// why the messages didn't load, or that there are none.
    fn draw_empty(&self, state: &TimelineState) -> AnyElement {
        let failed = |sentence: String| LoadNotice::failed("messages failed", sentence).into_any_element();
        match (&state.newest, &state.older) {
            (Load::Failed(error), _) => failed(messages::couldnt_load_messages(&self.server, error)),
            (Load::Loaded, OlderLoad::Failed(error)) => {
                failed(messages::couldnt_load_older_messages(&self.server, error))
            }
            (Load::Loaded, OlderLoad::Start) => div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .child(Text::new(TextStyle::Body, NO_MESSAGES_YET).tone(Tone::Muted))
                .into_any_element(),
            (Load::Loading, _) | (Load::Loaded, OlderLoad::More | OlderLoad::Loading) => {
                LoadNotice::loading("messages loading").into_any_element()
            }
        }
    }
}

/// What sits over the oldest message: that older ones are loading, why
/// they didn't load, or nothing.
fn draw_older_notice(older: &OlderLoad, server: &str) -> AnyElement {
    match older {
        OlderLoad::Loading => LoadNotice::loading_older("older loading", LOADING_OLDER_MESSAGES).into_any_element(),
        OlderLoad::Failed(error) => {
            LoadNotice::failed_older("older failed", messages::couldnt_load_older_messages(server, error))
                .into_any_element()
        }
        OlderLoad::More | OlderLoad::Start => div().into_any_element(),
    }
}

/// The name a sender shows by: their display name, or their user id's
/// local part when it is missing or blank.
fn shown_name(sender: &Sender) -> &str {
    sender
        .name
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| sender.id.local_part())
}

/// A row of the room with its words as the list draws them, worked out
/// once, as the row arrives.
enum ShownRow {
    /// A day that has messages.
    Day {
        /// The day.
        day: Date,
        /// The day written out, which labels it once it is neither today
        /// nor yesterday.
        written: SharedString,
    },
    /// The first message of a run.
    Lead {
        /// The event's id, which names the row.
        id: SharedString,
        /// The sender's user id.
        person: SharedString,
        /// The name the sender shows by.
        name: SharedString,
        /// When it was sent, on the clock.
        time: SharedString,
        /// What it says.
        body: MessageBody,
    },
    /// A message under another from the same sender.
    Continued {
        /// The event's id, which names the row.
        id: SharedString,
        /// What it says.
        body: MessageBody,
    },
    /// An action someone sent.
    Emote {
        /// The event's id, which names the row.
        id: SharedString,
        /// The sender's name, then the action.
        line: SharedString,
    },
}

impl From<&TimelineRow> for ShownRow {
    /// `row` with its words as the list draws them.
    fn from(row: &TimelineRow) -> Self {
        match row {
            TimelineRow::Day(day) => Self::Day {
                day: *day,
                written: messages::written_date(*day).into(),
            },
            TimelineRow::Message(message) => {
                let id = message.id.as_str().to_owned().into();
                let body = match &message.content {
                    MessageContent::Text(text) => MessageBody::Text(text.body.clone().into()),
                    MessageContent::Notice(notice) => MessageBody::Text(notice.body.clone().into()),
                    MessageContent::Unknown(unknown) => MessageBody::RawJson(unknown.json.clone().into()),
                };
                match message.place {
                    RunPlace::Lead => Self::Lead {
                        id,
                        person: message.sender.id.as_str().to_owned().into(),
                        name: shown_name(&message.sender).to_owned().into(),
                        time: messages::clock_time(message.sent).into(),
                        body,
                    },
                    RunPlace::Continued => Self::Continued { id, body },
                }
            }
            TimelineRow::Emote(emote) => Self::Emote {
                id: emote.id.as_str().to_owned().into(),
                line: messages::emote(shown_name(&emote.sender), &emote.action).into(),
            },
        }
    }
}

impl ShownRow {
    /// The row as it draws; a day's label reads against `today`.
    fn draw(&self, today: Date) -> AnyElement {
        match self {
            Self::Day { day, written } => {
                let label =
                    messages::near_day_label(*day, today).map_or_else(|| written.clone(), SharedString::new_static);
                DayLabel::new(label).into_any_element()
            }
            Self::Lead {
                id,
                person,
                name,
                time,
                body,
            } => MessageRow::lead(id.clone(), person.clone(), name.clone(), time.clone(), body.clone())
                .into_any_element(),
            Self::Continued { id, body } => MessageRow::continued(id.clone(), body.clone()).into_any_element(),
            Self::Emote { id, line } => EmoteRow::new(id.clone(), line.clone()).into_any_element(),
        }
    }
}

impl Render for Conversation {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let timeline = self.timeline.read(cx);
        let content = if timeline.rows().is_empty() {
            self.draw_empty(timeline.state())
        } else {
            self.list().into_any_element()
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(PaneHeader::new(self.name.clone()).lead(self.lead.clone()))
            .child(div().flex_1().min_h_0().child(content))
    }
}

#[cfg(test)]
mod unit_tests {
    use loaf_core::session::UserId;

    use super::*;

    /// Mika, with `name` as her display name in the room.
    fn mika(name: Option<&str>) -> Sender {
        Sender {
            id: UserId::try_from("@mika:loaf.moe").unwrap(),
            name: name.map(str::to_owned),
        }
    }

    #[test]
    fn a_sender_shows_by_their_name_or_their_local_part() {
        assert_eq!(shown_name(&mika(Some("Mika Tanaka"))), "Mika Tanaka");
        assert_eq!(shown_name(&mika(Some(" Mika "))), "Mika");
        assert_eq!(shown_name(&mika(Some("  "))), "mika");
        assert_eq!(shown_name(&mika(None)), "mika");
    }
}
