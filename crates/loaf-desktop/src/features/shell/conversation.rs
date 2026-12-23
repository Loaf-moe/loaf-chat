//! The open room: its header, its messages under it, newest at the
//! bottom, and the box a message is written in. Older messages load as
//! the list nears its top.

use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render, SharedString,
    Styled as _, Subscription, Task, WeakEntity, Window, div,
};
use gpui_component::input::TextareaState;
use loaf_core::rooms::RoomId;
use loaf_core::timeline::{
    Date, Delivery, Load, MessageContent, OlderLoad, QueueError, RunPlace, SendError, Sender, Timeline, TimelineRow,
    TimelineState, Unsent,
};

use crate::bridge::{Bridge, ObservedTimeline, TimelineChange};
use crate::messages;
use crate::ui::list_row::Lead;
use crate::ui::message::{DayLabel, EmoteRow, LoadNotice, MessageBody, MessageRow};
use crate::ui::message_box::MessageBox;
use crate::ui::message_list::{ListChange, MessageList, MessageListState};
use crate::ui::pane_header::PaneHeader;
use crate::ui::row_list::RowSpec;
use crate::ui::text::{Text, TextStyle, Tone};
use crate::ui::theme::SPACE_4;

/// What kind of room is open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RoomKind {
    /// A channel, named with its hash.
    Channel,
    /// A conversation with a person or a group.
    Conversation,
}

/// A room as the column lists it.
pub struct Room {
    /// The room.
    id: RoomId,
    /// A channel or a conversation.
    kind: RoomKind,
    /// The name its row shows.
    name: SharedString,
    /// What leads its row.
    lead: Lead,
}

impl Room {
    /// The room `id`, of `kind`, as `row` lists it.
    pub fn new(id: RoomId, kind: RoomKind, row: &RowSpec) -> Self {
        Self {
            id,
            kind,
            name: row.name().clone(),
            lead: row.leading().clone(),
        }
    }
}

/// One room's messages, beside the column its row was picked in.
pub struct Conversation {
    /// The room.
    room: RoomId,
    /// A channel or a conversation.
    kind: RoomKind,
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
    /// The message being written.
    message_box: Entity<TextareaState>,
    /// What the empty box reads: the room's name when it was last drawn.
    placeholder: String,
    /// Why the room's queue didn't take the last thing asked of it.
    queue_error: Option<SharedString>,
    /// Applies the rows' changes to the list, and loads older messages as
    /// the rows, the load state and the scroll change.
    _following: [Subscription; 3],
}

/// What the room's queue is asked to do with a message.
enum Ask {
    /// Take the message with this text.
    Send(SharedString),
    /// Try a failed message again.
    SendAgain,
    /// Drop a failed message.
    Delete,
}

impl Conversation {
    /// The messages `timeline` holds of `room`, on `server`. Its box holds
    /// `draft` and has the focus.
    pub fn new(
        room: Room,
        timeline: Timeline,
        server: SharedString,
        draft: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let Room { id, kind, name, lead } = room;
        let timeline = Bridge::observe_timeline(timeline, cx);
        let placeholder = placeholder(kind, &name);
        let message_box = cx.new(|cx| {
            let mut state = MessageBox::state(placeholder.clone(), window, cx);
            // Typing goes on after the draft.
            state.insert(draft, window, cx);
            state.focus(window, cx);
            state
        });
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
            room: id,
            kind,
            name,
            lead,
            server,
            timeline,
            list,
            message_box,
            placeholder,
            queue_error: None,
            _following: following,
        }
    }

    /// Shows the room under `name` led by `lead`, as its row now does.
    pub fn show_as(&mut self, name: SharedString, lead: Lead, cx: &mut Context<Self>) {
        self.name = name;
        self.lead = lead;
        cx.notify();
    }

    /// The room, and what is written in its box and not sent.
    pub fn draft(&self, cx: &App) -> (RoomId, String) {
        (self.room.clone(), self.message_box.read(cx).value().into())
    }

    /// Sends what the box holds, empties the box and shows the newest
    /// message. An empty box sends nothing.
    fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.message_box.read(cx).value();
        if text.is_empty() {
            return;
        }
        self.message_box.update(cx, |state, cx| state.set_value("", window, cx));
        self.list.update(cx, MessageListState::scroll_to_end);
        self.show_queue_error(None, cx);
        let sending = self.timeline.read(cx).send(&text, cx);
        Self::follow_outcome(Ask::Send(text), sending, window, cx);
    }

    /// Tries the failed message `unsent` again.
    fn send_again(&mut self, unsent: &Unsent, window: &mut Window, cx: &mut Context<Self>) {
        self.show_queue_error(None, cx);
        let sending = self.timeline.read(cx).send_again(unsent, cx);
        Self::follow_outcome(Ask::SendAgain, sending, window, cx);
    }

    /// Drops the failed message `unsent`.
    fn delete(&mut self, unsent: &Unsent, window: &mut Window, cx: &mut Context<Self>) {
        self.show_queue_error(None, cx);
        let deleting = self.timeline.read(cx).delete(unsent, cx);
        Self::follow_outcome(Ask::Delete, deleting, window, cx);
    }

    /// Once `outcome` says the queue's store failed at `ask`, says so
    /// under the box and puts back a message the queue didn't take. A
    /// timeline that ended may have stored the message, and one already
    /// sent or deleted shows so in its row: neither is said here.
    fn follow_outcome(ask: Ask, outcome: Task<Result<(), QueueError>>, window: &Window, cx: &mut Context<Self>) {
        cx.spawn_in(window, async move |this, cx| {
            let Err(QueueError::Sdk { message }) = outcome.await else {
                return;
            };
            drop(this.update_in(cx, |this, window, cx| {
                let sentence = match ask {
                    Ask::Send(text) => {
                        this.put_back(&text, window, cx);
                        messages::couldnt_queue(&message)
                    }
                    Ask::SendAgain => messages::couldnt_queue(&message),
                    Ask::Delete => messages::couldnt_delete(&message),
                };
                this.show_queue_error(Some(sentence.into()), cx);
            }));
        })
        .detach();
    }

    /// Puts `text` back in the box, on a line of its own under what the
    /// box holds, with the cursor after it.
    fn put_back(&self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.message_box.update(cx, |state, cx| {
            let held = state.value();
            let all = if held.is_empty() {
                text.to_owned()
            } else {
                format!("{held}\n{text}")
            };
            state.set_value("", window, cx);
            state.insert(all, window, cx);
        });
    }

    /// Shows `error` under the box, or nothing there.
    fn show_queue_error(&mut self, error: Option<SharedString>, cx: &mut Context<Self>) {
        self.queue_error = error;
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
    /// first one. A failed message's buttons act on `conversation`, this
    /// one.
    fn list(&self, conversation: WeakEntity<Self>) -> MessageList {
        let rows = self.timeline.clone();
        let slot = self.timeline.clone();
        let server = self.server.clone();
        let above = self.server.clone();
        let today = Date::today();
        MessageList::new(
            "messages",
            &self.list,
            move |index, _, cx| {
                rows.read(cx).rows().get(index).map_or_else(
                    || div().into_any_element(),
                    |row| row.draw(today, &server, &conversation),
                )
            },
            move |_, cx| draw_older_notice(&slot.read(cx).state().older, &above),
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
                .child(Text::new(TextStyle::Body, messages::NO_MESSAGES_YET).tone(Tone::Muted))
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
        OlderLoad::Loading => {
            LoadNotice::loading_older("older loading", messages::LOADING_OLDER_MESSAGES).into_any_element()
        }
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

/// What an empty box reads in the room of `kind` shown as `name`.
fn placeholder(kind: RoomKind, name: &str) -> String {
    match kind {
        RoomKind::Channel => messages::channel_placeholder(name),
        RoomKind::Conversation => messages::conversation_placeholder(name),
    }
}

/// How a shown message stands with the server.
enum ShownDelivery {
    /// The server holds it.
    Sent,
    /// It is in the queue, not yet sent.
    Sending,
    /// It is in the queue as `unsent`, and the last try at sending it
    /// failed with `error`.
    Failed {
        /// The message in the queue.
        unsent: Unsent,
        /// Why the last try failed.
        error: SendError,
    },
}

impl From<&Delivery> for ShownDelivery {
    /// What the list keeps of `delivery`.
    fn from(delivery: &Delivery) -> Self {
        match delivery {
            Delivery::Sent(_) => Self::Sent,
            Delivery::Sending(_) => Self::Sending,
            Delivery::Failed(unsent, error) => Self::Failed {
                unsent: unsent.clone(),
                error: error.clone(),
            },
        }
    }
}

impl ShownDelivery {
    /// `row` as this delivery has it: muted while it is sending, and one
    /// that failed says why `server` didn't take it, over buttons that
    /// have `conversation` send it again or delete it.
    fn show_on(&self, row: MessageRow, server: &str, conversation: &WeakEntity<Conversation>) -> MessageRow {
        match self {
            Self::Sent => row,
            Self::Sending => row.sending(),
            Self::Failed { unsent, error } => {
                let (retried, dropped) = (unsent.clone(), unsent.clone());
                let (retrying, dropping) = (conversation.clone(), conversation.clone());
                row.failed(
                    messages::couldnt_send(server, error),
                    move |window, cx| {
                        drop(retrying.update(cx, |conversation, cx| conversation.send_again(&retried, window, cx)));
                    },
                    move |window, cx| {
                        drop(dropping.update(cx, |conversation, cx| conversation.delete(&dropped, window, cx)));
                    },
                )
            }
        }
    }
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
        /// The event's id, or the queue's name for an unsent message,
        /// which names the row.
        id: SharedString,
        /// The sender's user id.
        person: SharedString,
        /// The name the sender shows by.
        name: SharedString,
        /// When it was sent, on the clock.
        time: SharedString,
        /// What it says.
        body: MessageBody,
        /// How it stands with the server.
        delivery: ShownDelivery,
    },
    /// A message under another from the same sender.
    Continued {
        /// The event's id, or the queue's name for an unsent message,
        /// which names the row.
        id: SharedString,
        /// What it says.
        body: MessageBody,
        /// How it stands with the server.
        delivery: ShownDelivery,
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
                let id = message.id().to_owned().into();
                let delivery = ShownDelivery::from(&message.delivery);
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
                        delivery,
                    },
                    RunPlace::Continued => Self::Continued { id, body, delivery },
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
    /// The row as it draws; a day's label reads against `today`, a failed
    /// message names `server`, and its buttons act on `conversation`.
    fn draw(&self, today: Date, server: &str, conversation: &WeakEntity<Conversation>) -> AnyElement {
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
                delivery,
            } => {
                let row = MessageRow::lead(id.clone(), person.clone(), name.clone(), time.clone(), body.clone());
                delivery.show_on(row, server, conversation).into_any_element()
            }
            Self::Continued { id, body, delivery } => delivery
                .show_on(MessageRow::continued(id.clone(), body.clone()), server, conversation)
                .into_any_element(),
            Self::Emote { id, line } => EmoteRow::new(id.clone(), line.clone()).into_any_element(),
        }
    }
}

impl Render for Conversation {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let placeholder = placeholder(self.kind, &self.name);
        if self.placeholder != placeholder {
            self.placeholder.clone_from(&placeholder);
            self.message_box
                .update(cx, |state, cx| state.set_placeholder(placeholder, window, cx));
        }
        let timeline = self.timeline.read(cx);
        let content = if timeline.rows().is_empty() {
            self.draw_empty(timeline.state())
        } else {
            self.list(cx.weak_entity()).into_any_element()
        };
        // A message is taken once the room's timeline has opened.
        let conversation = (timeline.state().newest == Load::Loaded).then(|| cx.weak_entity());
        let mut message_box = MessageBox::new(&self.message_box).error(self.queue_error.clone());
        if let Some(conversation) = conversation {
            message_box = message_box.on_send(move |window, cx| {
                drop(conversation.update(cx, |conversation, cx| conversation.send(window, cx)));
            });
        }
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(PaneHeader::new(self.name.clone()).lead(self.lead.clone()))
            .child(div().flex_1().min_h_0().child(content))
            .child(div().flex_none().px(SPACE_4).pb(SPACE_4).child(message_box))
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
