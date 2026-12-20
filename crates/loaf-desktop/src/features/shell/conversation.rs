//! The open room: its header, and its messages under it, newest at the
//! bottom. Older messages load as the list nears its top.

use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render, SharedString,
    Styled as _, Subscription, Window, div,
};
use loaf_core::timeline::{
    Date, Load, Message, MessageContent, OlderLoad, RunPlace, Sender, Timeline, TimelineRow, TimelineState,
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
    timeline: Entity<ObservedTimeline>,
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
                    for change in &change.0 {
                        list.apply(*change, cx);
                    }
                });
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

    /// Asks for a page of older messages when there may be more and the
    /// list is near its top, or shows no row at all: a room whose held
    /// events all fold into other messages.
    fn load_older_when_due(&self, cx: &App) {
        let timeline = self.timeline.read(cx);
        let state = timeline.state();
        let near_top = timeline.rows().is_empty() || self.list.read(cx).is_near_top();
        if near_top && state.newest == Load::Loaded && state.older == OlderLoad::More {
            timeline.load_older();
        }
    }

    /// The rows in their list, with what loads older messages over the
    /// first one.
    fn list(&self) -> MessageList {
        let rows = self.timeline.clone();
        let slot = self.timeline.clone();
        let server = self.server.clone();
        let today = messages::today();
        MessageList::new("messages", &self.list, move |index, _, cx| {
            rows.read(cx)
                .rows()
                .get(index)
                .map_or_else(|| div().into_any_element(), |row| draw_row(row, today))
        })
        .above(move |_, cx| draw_older_notice(&slot.read(cx).state().older, &server))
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
fn shown_name(sender: &Sender) -> String {
    sender
        .name
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| sender.id.local_part())
        .to_owned()
}

/// `row` as it draws; day labels read against `today`.
fn draw_row(row: &TimelineRow, today: Date) -> AnyElement {
    match row {
        TimelineRow::Day(day) => DayLabel::new(messages::day_label(*day, today)).into_any_element(),
        TimelineRow::Message(message) => draw_message(message).into_any_element(),
        TimelineRow::Emote(emote) => EmoteRow::new(
            emote.id.as_str().to_owned(),
            messages::emote(&shown_name(&emote.sender), &emote.action),
        )
        .into_any_element(),
    }
}

/// `message` as its row: the first of a run under its sender's avatar,
/// name and time, or a continued one.
fn draw_message(message: &Message) -> MessageRow {
    let id = message.id.as_str().to_owned();
    let body = match &message.content {
        MessageContent::Text(text) => MessageBody::Text(text.body.clone().into()),
        MessageContent::Notice(notice) => MessageBody::Text(notice.body.clone().into()),
        MessageContent::Unknown(unknown) => MessageBody::RawJson(unknown.json.clone().into()),
    };
    match message.place {
        RunPlace::Lead => MessageRow::lead(
            id,
            message.sender.id.as_str().to_owned(),
            shown_name(&message.sender),
            messages::clock_time(message.sent),
            body,
        ),
        RunPlace::Continued => MessageRow::continued(id, body),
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
