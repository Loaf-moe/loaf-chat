//! The open room: its header, its messages under it, newest at the
//! bottom, and the box a message is written in. Older messages load as
//! the list nears its top. A message can be answered with a reply.

mod pictures;

use alloc::collections::{BTreeMap, BTreeSet};
use alloc::sync::Arc;
use core::time::Duration;

use gpui::{
    AnchoredPositionMode, AnyElement, App, AppContext as _, Context, Entity, FocusHandle, Global, IntoElement,
    ParentElement, Pixels, Point, Render, SharedString, Styled as _, Subscription, Task, WeakEntity, Window, anchored,
    deferred, div, prelude::FluentBuilder as _, px,
};

use super::room::Room;
use gpui_component::input::TextareaState;
use loaf_core::links::LoneLink;
use loaf_core::rooms::RoomId;
use loaf_core::session::UserId;
use loaf_core::settings::DevMode;
use loaf_core::timeline::{
    Date, Delivery, Draft, EventId, Excerpt, Formatted, Image, ImageWanted, Load, MessageContent, Network, OlderLoad,
    Person, Ping, PixelSize, QueueError, Quoted, Reply, RunPlace, SendError, Sender, Timeline, TimelineRow,
    TimelineState, Unsent,
};
use pictures::{Changed, LinkShown, Pictures, load, pixels_of, release};

use crate::bridge::{Bridge, ObservedSettings, ObservedTimeline, TimelineChange};
use crate::messages;
use crate::ui::lightbox::Lightbox;
use crate::ui::link_card::LinkCard;
use crate::ui::list_row::Lead;
use crate::ui::menu::Menu;
use crate::ui::message::{
    DayLabel, EmoteRow, LinkPreview, LoadNotice, MessageActions, MessageBody, MessageRow, Quote, Remedy, ReplyLine,
};
use crate::ui::message_box::{MessageBox, ReplyBar, Suggestion};
use crate::ui::message_list::{ListChange, MessageList, MessageListState};
use crate::ui::pane_header::PaneHeader;
use crate::ui::picture::{LARGEST, Picture, PictureState, fit};
use crate::ui::popover::Popover;
use crate::ui::rich_text::{OnPerson, Spoilers};
use crate::ui::source_view::{SourceState, SourceView};
use crate::ui::text::{Text, TextStyle, Tone};
use crate::ui::theme::SPACE_4;

/// How wide a message's menu is.
const MENU_WIDTH: f32 = 200.0;
/// How long a message jumped to stays tinted.
const FLASH: Duration = Duration::from_millis(1500);

/// One room's messages, beside the column its row was picked in.
pub struct Conversation {
    /// The room, as its row lists it now.
    room: Room,
    /// The server the messages come from, as errors name it.
    server: SharedString,
    /// The room's rows and how far they have loaded.
    timeline: Entity<ObservedTimeline<ShownRow>>,
    /// How far the rows are scrolled.
    list: Entity<MessageListState>,
    /// The message being written.
    message_box: Entity<TextareaState>,
    /// The message the one being written replies to, when it is a reply.
    replying: Option<Answered>,
    /// The account, which a reply to its own message can't mention.
    you: UserId,
    /// Where the people to mention suggested over the box stand.
    suggesting: Suggesting,
    /// The room's name in what the empty box reads.
    name_in_placeholder: SharedString,
    /// Why the room's queue didn't take the last thing asked of it.
    queue_error: Option<SharedString>,
    /// The images its messages show.
    pictures: Entity<Pictures>,
    /// The image shown full size over the window.
    viewing: Option<Viewing>,
    /// Whether the tools for looking inside the app show.
    dev_mode: DevMode,
    /// The menu a right-click on a message opened.
    menu: Option<MessageMenu>,
    /// A message's source shown over the window.
    source: Option<ShowingSource>,
    /// The message a reply's line was clicked to jump to, while older
    /// pages load to find it.
    jumping: Option<EventId>,
    /// The message just jumped to, tinted for a moment.
    flash: Option<Flash>,
    /// The app's settings, which say whether dev mode is on.
    _settings: Entity<ObservedSettings>,
    /// Follows dev mode as the settings change.
    _dev_mode: Subscription,
    /// Applies the rows' changes to the list, loads older messages as the
    /// rows, the load state and the scroll change, measures a row again
    /// when its image arrives, and redraws as the box's text and cursor
    /// move.
    _following: [Subscription; 5],
    /// Frees the whole file shown full size once the room closes.
    _release: Subscription,
}

/// Where the people suggested over the box stand, across frames.
#[derive(Default)]
struct Suggesting {
    /// Where the `@` being completed is in the box's text.
    at: Option<usize>,
    /// The suggested row the up and down keys are at.
    highlighted: usize,
    /// The `@` whose suggestions Escape put away, until it is no longer
    /// the one being completed.
    closed: Option<usize>,
}

/// The people to mention that what is typed before the cursor asks for.
struct Suggested {
    /// Where its `@` is in the box's text.
    at: usize,
    /// Where the cursor is.
    cursor: usize,
    /// Whom it suggests, best first.
    people: Vec<Person>,
}

/// How many people a suggestion lists.
const SUGGESTED: usize = 8;

/// Where the `@` being typed before `cursor` in `text` is, and what
/// follows it: an `@` that starts the text or follows what is no letter
/// or digit, with no space between it and the cursor.
fn asking(text: &str, cursor: usize) -> Option<(usize, &str)> {
    let before = text.get(..cursor)?;
    let at = before.rfind('@')?;
    let (head, typed) = before.split_at_checked(at)?;
    let typed = typed.get(1..)?;
    let starts = head.chars().last().is_none_or(|last| !last.is_alphanumeric());
    (starts && !typed.contains(char::is_whitespace)).then_some((at, typed))
}

/// An image shown full size.
struct Viewing {
    /// Its message's id.
    id: SharedString,
    /// What names it under the image.
    caption: SharedString,
    /// Its size as the sender gave it, when given.
    size: Option<PixelSize>,
    /// What it shows: the preview, which the conversation's picture
    /// shares, until the whole file is decoded, or the conversation's own
    /// whole file.
    state: PictureState,
    /// Takes Escape while it shows.
    focus: FocusHandle,
    /// Fetches and decodes the whole file, dropped as it closes; `None`
    /// when it draws the conversation's own whole file, which the
    /// conversation keeps and frees.
    loading: Option<Task<()>>,
}

/// What a room's box holds that wasn't sent: its words, and the message
/// they reply to, if any.
#[derive(Clone, Default)]
pub struct Typed {
    /// The words.
    pub text: String,
    /// The message they reply to.
    pub replying: Option<Answered>,
}

impl Typed {
    /// Whether nothing was typed and no reply begun.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.text.is_empty() && self.replying.is_none()
    }
}

/// A message the server holds, as a reply to it needs it.
#[derive(Clone)]
pub struct Answered {
    /// Its event.
    to: EventId,
    /// Who sent it.
    author: UserId,
    /// The name they show by.
    name: SharedString,
}

/// Whether replies mention the author of the message they answer: one
/// switch for every room, kept while Loaf runs.
struct ReplyPing(bool);

impl Default for ReplyPing {
    fn default() -> Self {
        Self(true)
    }
}

impl Global for ReplyPing {}

/// The menu of a message, open where it was right-clicked.
struct MessageMenu {
    /// The message.
    message: Answered,
    /// What names its row.
    id: SharedString,
    /// Where in the window the pointer was.
    at: Point<Pixels>,
}

/// What a message's menu offers.
#[derive(Clone, Copy)]
enum MenuAction {
    /// Start a reply to it.
    Reply,
    /// Show its source; in dev mode.
    ViewSource,
}

impl MenuAction {
    /// The row's words.
    const fn label(self) -> &'static str {
        match self {
            Self::Reply => messages::REPLY,
            Self::ViewSource => messages::VIEW_SOURCE,
        }
    }
}

/// A message's source, shown over the window.
struct ShowingSource {
    /// What names its row.
    id: SharedString,
    /// What it shows.
    state: SourceState,
    /// Takes Escape while it shows.
    focus: FocusHandle,
    /// Fetches the source, dropped as it closes.
    _loading: Task<()>,
}

/// What the room's queue is asked to do with a message.
enum Ask {
    /// Take the message with this text, replying to this message.
    Send(SharedString, Option<Answered>),
    /// Try a failed message again.
    SendAgain,
    /// Drop a failed message.
    Delete,
}

impl Conversation {
    /// The messages `timeline` holds of `room`, on `server`, as `you`
    /// reads them. Its box holds `draft` and has the focus.
    pub fn new(
        room: Room,
        timeline: Timeline,
        server: SharedString,
        you: UserId,
        draft: Typed,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let timeline = Bridge::observe_timeline(timeline, cx);
        let message_box = cx.new(|cx| {
            let mut state = MessageBox::state(room.placeholder(), window, cx);
            // Typing goes on after the draft.
            state.insert(draft.text, window, cx);
            state.focus(window, cx);
            state
        });
        let pictures = cx.new(|cx| Pictures::new(timeline.clone(), server.clone(), cx));
        let core = Arc::clone(cx.global::<Bridge>().core());
        let settings = Bridge::observe_settings(core.settings(), cx);
        let dev_mode = settings.read(cx).settings().dev_mode();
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
                this.go_on_jumping(cx);
                cx.notify();
            }),
            cx.observe(&timeline, |this, _, cx| {
                // What is over the first row follows the load state.
                this.list.update(cx, MessageListState::redraw_above);
                this.load_older_when_due(cx);
                this.go_on_jumping(cx);
                cx.notify();
            }),
            cx.observe(&list, |this, _, cx| this.load_older_when_due(cx)),
            cx.observe(&message_box, |_, _, cx| cx.notify()),
            cx.subscribe(&pictures, |this, _, Changed(id), cx| {
                let index = this
                    .timeline
                    .read(cx)
                    .rows()
                    .iter()
                    .position(|row| row.id() == Some(id));
                if let Some(index) = index {
                    this.list
                        .update(cx, |list, cx| list.apply(ListChange::Set { index }, cx));
                }
                cx.notify();
            }),
        ];
        Self {
            name_in_placeholder: room.name().clone(),
            room,
            server,
            timeline,
            list,
            message_box,
            replying: draft.replying,
            you,
            suggesting: Suggesting::default(),
            queue_error: None,
            pictures,
            viewing: None,
            dev_mode,
            menu: None,
            source: None,
            jumping: None,
            flash: None,
            _dev_mode: cx.observe(&settings, |this, settings, cx| {
                this.dev_mode = settings.read(cx).settings().dev_mode();
                cx.notify();
            }),
            _settings: settings,
            _following: following,
            _release: cx.on_release(|this, cx| {
                if let Some(viewing) = this.viewing.take() {
                    Self::release_view(viewing, cx);
                }
            }),
        }
    }

    /// Shows the room under `name` led by `lead`, as its row now does.
    pub fn show_as(&mut self, name: SharedString, lead: Lead, cx: &mut Context<Self>) {
        self.room.show_as(name, lead);
        cx.notify();
    }

    /// The room.
    pub const fn room(&self) -> &RoomId {
        self.room.id()
    }

    /// What is written in the box and not sent.
    pub fn draft(&self, cx: &App) -> Typed {
        Typed {
            text: self.message_box.read(cx).value().into(),
            replying: self.replying.clone(),
        }
    }

    /// Sends what the box holds, empties the box and shows the newest
    /// message.
    fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.message_box.read(cx).value();
        self.message_box.update(cx, |state, cx| state.set_value("", window, cx));
        self.list.update(cx, MessageListState::scroll_to_end);
        self.show_queue_error(None, cx);
        let replying = self.replying.take();
        let ping = cx.default_global::<ReplyPing>().0;
        let timeline = self.timeline.read(cx);
        let mut draft = Draft::typed(&text, &timeline.people());
        if let Some(answered) = &replying {
            let ping = if ping && answered.author != self.you {
                Ping::Author
            } else {
                Ping::Quiet
            };
            draft = draft.in_reply_to(answered.to.clone(), ping);
        }
        let sending = timeline.send(&draft, cx);
        Self::show_queue_failure(Ask::Send(text, replying), sending, window, cx);
    }

    /// The people to mention that what is typed before the box's cursor
    /// asks for, Escape or not.
    fn asked_for(&self, cx: &App) -> Option<Suggested> {
        let state = self.message_box.read(cx);
        let (text, cursor) = (state.value(), state.cursor());
        let (at, typed) = asking(&text, cursor)?;
        let people: Vec<Person> = self
            .timeline
            .read(cx)
            .people()
            .into_iter()
            .filter(|person| person.matches(typed))
            .take(SUGGESTED)
            .collect();
        (!people.is_empty()).then_some(Suggested { at, cursor, people })
    }

    /// The people suggested over the box: those asked for, unless Escape
    /// put them away.
    fn suggested(&self, cx: &App) -> Option<Suggested> {
        self.asked_for(cx)
            .filter(|suggested| self.suggesting.closed != Some(suggested.at))
    }

    /// Does what `asked` asks of the suggestions over the box.
    fn suggestion(&mut self, asked: Suggestion, window: &mut Window, cx: &mut Context<Self>) {
        let Some(suggested) = self.suggested(cx) else {
            return;
        };
        let last = suggested.people.len().saturating_sub(1);
        match asked {
            Suggestion::Up => self.suggesting.highlighted = self.suggesting.highlighted.checked_sub(1).unwrap_or(last),
            Suggestion::Down => {
                self.suggesting.highlighted = if self.suggesting.highlighted >= last {
                    0
                } else {
                    self.suggesting.highlighted.saturating_add(1)
                };
            }
            Suggestion::Close => self.suggesting.closed = Some(suggested.at),
            Suggestion::Pick(place) => {
                if let Some(person) = suggested.people.get(place) {
                    let mention = format!("{} ", person.typed());
                    self.message_box.update(cx, |state, cx| {
                        state.set_selected_range(suggested.at..suggested.cursor, cx);
                        state.replace(mention, window, cx);
                    });
                }
            }
        }
        cx.notify();
    }

    /// Puts a mention of `person` in the message box at its cursor, with a
    /// space before it unless the cursor is at the start or after
    /// whitespace, and focuses the box. The mention reads `@` and the
    /// name `person` goes by among the room's people, else their id.
    fn mention(&mut self, person: &UserId, window: &mut Window, cx: &mut Context<Self>) {
        let typed = self
            .timeline
            .read(cx)
            .people()
            .into_iter()
            .find(|known| known.user == *person)
            .map_or_else(|| person.as_str().to_owned(), |known| known.typed());
        self.message_box.update(cx, |state, cx| {
            let text = state.value();
            let before = text.get(..state.cursor()).and_then(|before| before.chars().last());
            let lead = if before.is_none_or(char::is_whitespace) {
                ""
            } else {
                " "
            };
            state.insert(format!("{lead}{typed} "), window, cx);
            state.focus(window, cx);
        });
    }

    /// Starts a reply to `answered`, and focuses the box.
    fn reply_to(&mut self, answered: Answered, window: &mut Window, cx: &mut Context<Self>) {
        self.replying = Some(answered);
        self.menu = None;
        self.message_box.update(cx, |state, cx| state.focus(window, cx));
        cx.notify();
    }

    /// Stops writing a reply; what was typed stays, and the box has the
    /// focus.
    fn cancel_reply(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.replying = None;
        self.message_box.update(cx, |state, cx| state.focus(window, cx));
        cx.notify();
    }

    /// Flips whether replies mention their author, in every room.
    fn flip_ping(cx: &mut App) {
        let ping = cx.default_global::<ReplyPing>();
        ping.0 = !ping.0;
        cx.refresh_windows();
    }

    /// Tries the failed message `unsent` again.
    fn send_again(&mut self, unsent: &Unsent, window: &mut Window, cx: &mut Context<Self>) {
        self.show_queue_error(None, cx);
        let sending = self.timeline.read(cx).send_again(unsent, cx);
        Self::show_queue_failure(Ask::SendAgain, sending, window, cx);
    }

    /// Drops the failed message `unsent`.
    fn delete(&mut self, unsent: &Unsent, window: &mut Window, cx: &mut Context<Self>) {
        self.show_queue_error(None, cx);
        let deleting = self.timeline.read(cx).delete(unsent, cx);
        Self::show_queue_failure(Ask::Delete, deleting, window, cx);
    }

    /// Once `outcome` says the queue's store failed at `ask`, says so
    /// under the box and puts back a message the queue didn't take. A
    /// timeline that ended may have stored the message, and one already
    /// sent or deleted shows so in its row: neither is said here.
    fn show_queue_failure(ask: Ask, outcome: Task<Result<(), QueueError>>, window: &Window, cx: &mut Context<Self>) {
        cx.spawn_in(window, async move |this, cx| {
            let message = match outcome.await {
                Ok(()) | Err(QueueError::Ended | QueueError::Gone) => return,
                Err(QueueError::Sdk { message }) => message,
                Err(error @ QueueError::Replied { message: _ }) => error.to_string(),
            };
            drop(this.update_in(cx, |this, window, cx| {
                let sentence = match ask {
                    Ask::Send(text, replying) => {
                        this.put_back(&text, window, cx);
                        if this.replying.is_none() {
                            this.replying = replying;
                        }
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

    /// Shows spoiler `spoiler` of message `id` while it reads `formatted`,
    /// for as long as Loaf runs.
    fn reveal(&mut self, id: &SharedString, formatted: &Formatted, spoiler: usize, cx: &mut Context<Self>) {
        let revealed = cx.default_global::<RevealedSpoilers>();
        let shown = revealed.0.entry(id.clone()).or_insert_with(|| Revealed {
            formatted: formatted.clone(),
            spoilers: BTreeSet::new(),
        });
        if !shown.formatted.reads_as(formatted) {
            *shown = Revealed {
                formatted: formatted.clone(),
                spoilers: BTreeSet::new(),
            };
        }
        shown.spoilers.insert(spoiler);
        let index = self
            .timeline
            .read(cx)
            .rows()
            .iter()
            .position(|row| row.id() == Some(id));
        if let Some(index) = index {
            self.list
                .update(cx, |list, cx| list.apply(ListChange::Set { index }, cx));
        }
        cx.notify();
    }

    /// Shows message `id`'s `image` full size: the whole file the
    /// conversation already shows, else its preview until the whole file
    /// is decoded.
    fn view(&mut self, id: SharedString, image: &Image, window: &mut Window, cx: &mut Context<Self>) {
        let (state, loading) = if let Some(whole) = self.pictures.read(cx).whole(&id) {
            (PictureState::Shown(whole), None)
        } else {
            let preview = match self.pictures.read(cx).shown(&id) {
                Some(PictureState::Shown(preview)) => Some(Arc::clone(preview)),
                Some(PictureState::Loading(_) | PictureState::Failed(_)) | None => None,
            };
            let loading = load(self.timeline.read(cx), image, ImageWanted::Full, &self.server, cx);
            let named = id.clone();
            let loading = cx.spawn(async move |this, cx| {
                let state = loading.await;
                // A room already closed shows no image.
                drop(this.update(cx, |this, cx| {
                    if let Some(viewing) = this.viewing.as_mut().filter(|viewing| viewing.id == named) {
                        viewing.state = state;
                        cx.notify();
                    }
                }));
            });
            (PictureState::Loading(preview), Some(loading))
        };
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        self.viewing = Some(Viewing {
            id,
            caption: image.caption.clone().into(),
            size: image.size,
            state,
            focus,
            loading,
        });
        cx.notify();
    }

    /// Shows link-only message `id`'s preview, from `host`, full size, once
    /// the conversation shows it: a preview is its whole file.
    fn view_link(&mut self, id: SharedString, host: SharedString, window: &mut Window, cx: &mut Context<Self>) {
        let Some(whole) = self.pictures.read(cx).whole(&id) else {
            return;
        };
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        self.viewing = Some(Viewing {
            id,
            caption: host,
            size: None,
            state: PictureState::Shown(whole),
            focus,
            loading: None,
        });
        cx.notify();
    }

    /// Closes the image shown full size, freeing its whole file, and hands
    /// the focus back to the box.
    fn close_view(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(viewing) = self.viewing.take() {
            Self::release_view(viewing, cx);
        }
        self.message_box.update(cx, |state, cx| state.focus(window, cx));
        cx.notify();
    }

    /// Frees the window's copy of the whole file `viewing` fetched; what
    /// the conversation's picture draws stays.
    fn release_view(viewing: Viewing, cx: &mut App) {
        if viewing.loading.is_some() && matches!(viewing.state, PictureState::Shown(_)) {
            release(viewing.state, cx);
        }
    }

    /// The full-size image, when one shows.
    fn draw_view(&self, cx: &Context<Self>) -> Option<Lightbox> {
        let viewing = self.viewing.as_ref()?;
        let pixels = viewing
            .size
            .map(|size| (size.width(), size.height()))
            .or_else(|| pixels_of(&viewing.state));
        let conversation = cx.weak_entity();
        Some(Lightbox::new(
            viewing.id.clone(),
            viewing.caption.clone(),
            pixels,
            viewing.state.clone(),
            viewing.focus.clone(),
            move |window, cx| {
                drop(conversation.update(cx, |conversation, cx| conversation.close_view(window, cx)));
            },
        ))
    }

    /// Opens the menu of `message`, whose row `id` names, at `at`.
    fn open_menu(&mut self, message: Answered, id: SharedString, at: Point<Pixels>, cx: &mut Context<Self>) {
        self.menu = Some(MessageMenu { message, id, at });
        cx.notify();
    }

    /// Closes the open menu.
    fn close_menu(&mut self, cx: &mut Context<Self>) {
        self.menu = None;
        cx.notify();
    }

    /// Shows the source of the message whose menu is open, and closes the
    /// menu.
    fn view_source(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(menu) = self.menu.take() else {
            return;
        };
        let fetching = self.timeline.read(cx).source(&menu.message.to, cx);
        let named = menu.id.clone();
        let loading = cx.spawn(async move |this, cx| {
            let state = match fetching.await {
                Ok(source) => SourceState::Shown {
                    original: source.original.into(),
                    latest_edit: source.latest_edit.map(SharedString::from),
                },
                Err(error) => SourceState::Failed(messages::source_not_shown(&error).into()),
            };
            // A source already closed shows nothing.
            drop(this.update(cx, |this, cx| {
                if let Some(source) = this.source.as_mut().filter(|source| source.id == named) {
                    source.state = state;
                    cx.notify();
                }
            }));
        });
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        self.source = Some(ShowingSource {
            id: menu.id,
            state: SourceState::Loading,
            focus,
            _loading: loading,
        });
        cx.notify();
    }

    /// Closes the source shown, and hands the focus back to the box.
    fn close_source(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.source = None;
        self.message_box.update(cx, |state, cx| state.focus(window, cx));
        cx.notify();
    }

    /// The bar over the box while a reply is written.
    fn reply_bar(&self, cx: &mut Context<Self>) -> Option<ReplyBar> {
        let answered = self.replying.as_ref()?;
        let cancel = cx.weak_entity();
        let bar = ReplyBar::new(answered.name.clone(), move |window, cx| {
            drop(cancel.update(cx, |conversation, cx| conversation.cancel_reply(window, cx)));
        });
        Some(if answered.author == self.you {
            bar
        } else {
            bar.ping(cx.default_global::<ReplyPing>().0, |_, cx| Self::flip_ping(cx))
        })
    }

    /// The open message menu, floating where it was opened.
    fn draw_menu(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let menu = self.menu.as_ref()?;
        let (close, pick) = (cx.weak_entity(), cx.weak_entity());
        let mut actions = vec![MenuAction::Reply];
        if self.dev_mode == DevMode::On {
            actions.push(MenuAction::ViewSource);
        }
        let rows = actions.iter().map(|action| action.label().into()).collect();
        let answered = menu.message.clone();
        let rows = Menu::new("message", rows, None).on_pick(move |place, window, cx| {
            drop(pick.update(cx, |conversation, cx| match actions.get(place) {
                Some(MenuAction::Reply) => conversation.reply_to(answered.clone(), window, cx),
                Some(MenuAction::ViewSource) => conversation.view_source(window, cx),
                None => {}
            }));
        });
        let popover = Popover::menu(format!("message {}", menu.id), div(), px(MENU_WIDTH))
            .open(true)
            .on_close(move |_, cx| {
                drop(close.update(cx, Conversation::close_menu));
            })
            .child(rows);
        Some(
            deferred(
                anchored()
                    .position_mode(AnchoredPositionMode::Window)
                    .position(menu.at)
                    .child(div().w(px(MENU_WIDTH)).child(popover)),
            )
            .into_any_element(),
        )
    }

    /// The source shown over the window, when one is.
    fn draw_source(&self, cx: &Context<Self>) -> Option<SourceView> {
        let source = self.source.as_ref()?;
        let conversation = cx.weak_entity();
        Some(SourceView::new(
            source.id.clone(),
            source.state.clone(),
            source.focus.clone(),
            move |window, cx| {
                drop(conversation.update(cx, |conversation, cx| conversation.close_source(window, cx)));
            },
        ))
    }

    /// Puts `text` back in the box, on a line of its own under what the
    /// box holds, with the cursor after it.
    fn put_back(&self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.message_box.update(cx, |state, cx| {
            let all = under(&state.value(), text);
            state.set_value("", window, cx);
            state.insert(all, window, cx);
        });
    }

    /// Shows `error` under the box, or nothing there.
    fn show_queue_error(&mut self, error: Option<SharedString>, cx: &mut Context<Self>) {
        self.queue_error = error;
        cx.notify();
    }

    /// Scrolls to the message `to` and tints it for a moment; loads older
    /// pages until it is found when it isn't held yet.
    fn jump_to(&mut self, to: EventId, cx: &mut Context<Self>) {
        self.jumping = Some(to);
        self.go_on_jumping(cx);
    }

    /// Takes the jump a step on: scrolls to the message once a row shows
    /// it, else asks for an older page while there may be more. Reaching
    /// the room's start ends it.
    fn go_on_jumping(&mut self, cx: &mut Context<Self>) {
        let Some(to) = self.jumping.clone() else {
            return;
        };
        let timeline = self.timeline.read(cx);
        if let Some(index) = timeline.rows().iter().position(|row| row.event() == Some(&to)) {
            self.jumping = None;
            self.list.update(cx, |list, cx| list.scroll_to_row(index, cx));
            self.flash = Some(Flash {
                event: to,
                _ending: cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(FLASH).await;
                    drop(this.update(cx, |this, cx| {
                        this.flash = None;
                        cx.notify();
                    }));
                }),
            });
            cx.notify();
            return;
        }
        match timeline.state().older {
            OlderLoad::Start => {
                tracing::warn!(
                    event = to.as_str(),
                    "the room's start came before the message a reply answers"
                );
                self.jumping = None;
            }
            OlderLoad::More => timeline.load_older(),
            OlderLoad::Loading | OlderLoad::Failed(_) => {}
        }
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
    fn list(&self, cx: &Context<Self>) -> MessageList {
        let conversation = cx.weak_entity();
        let rows = self.timeline.clone();
        let slot = self.timeline.clone();
        let pictures = self.pictures.clone();
        let server = self.server.clone();
        let above = self.server.clone();
        let now = ListNow {
            today: Date::today(),
            flashed: self.flash.as_ref().map(|flash| flash.event.clone()),
        };
        MessageList::new(
            "messages",
            &self.list,
            move |index, window, cx| {
                rows.read(cx).rows().get(index).cloned().map_or_else(
                    || div().into_any_element(),
                    |row| {
                        let drawn = row.draw(&now, &server, &conversation, &pictures, window, cx);
                        row.offering_actions(drawn, &conversation)
                    },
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

/// `text` on a line of its own under `held`, or alone when `held` is
/// empty.
fn under(held: &str, text: &str) -> String {
    if held.is_empty() {
        text.to_owned()
    } else {
        format!("{held}\n{text}")
    }
}

/// How a shown message stands with the server.
#[derive(Clone)]
enum ShownDelivery {
    /// The server holds it as this event.
    Sent(EventId),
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
            Delivery::Sent(event) => Self::Sent(event.clone()),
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
            Self::Sent(_) => row,
            Self::Sending => row.sending(),
            Self::Failed { unsent, error } => {
                let (unsent, conversation) = (unsent.clone(), conversation.clone());
                row.failed(messages::couldnt_send(server, error), move |remedy, window, cx| {
                    drop(conversation.update(cx, |conversation, cx| match remedy {
                        Remedy::SendAgain => conversation.send_again(&unsent, window, cx),
                        Remedy::Delete => conversation.delete(&unsent, window, cx),
                    }));
                })
            }
        }
    }
}

/// The spoilers shown while Loaf runs, by the message that holds them.
#[derive(Default)]
struct RevealedSpoilers(BTreeMap<SharedString, Revealed>);

impl Global for RevealedSpoilers {}

/// A message's spoilers shown: their numbers, while it reads `formatted`;
/// an edit covers them again, a rename of someone it mentions doesn't.
struct Revealed {
    /// What the message read when they were shown.
    formatted: Formatted,
    /// Their numbers.
    spoilers: BTreeSet<usize>,
}

/// Message `id`'s spoilers while it reads `formatted`: those shown so
/// far, a click on another revealed through `conversation`.
fn spoilers_of(
    id: &SharedString,
    formatted: &Formatted,
    conversation: &WeakEntity<Conversation>,
    cx: &App,
) -> Spoilers {
    let revealed = cx
        .try_global::<RevealedSpoilers>()
        .and_then(|revealed| revealed.0.get(id))
        .filter(|shown| shown.formatted.reads_as(formatted))
        .map_or_else(BTreeSet::new, |shown| shown.spoilers.clone());
    let (named, reading, conversation) = (id.clone(), formatted.clone(), conversation.clone());
    let on_reveal = Arc::new(move |spoiler, cx: &mut App| {
        drop(conversation.update(cx, |conversation, cx| {
            conversation.reveal(&named, &reading, spoiler, cx);
        }));
    });
    Spoilers::new(revealed, on_reveal)
}

/// What the list's rows draw against this frame.
struct ListNow {
    /// The day it is, which a day's label reads against.
    today: Date,
    /// The message just jumped to, tinted for a moment.
    flashed: Option<EventId>,
}

impl ListNow {
    /// Whether `row` is the message tinted as jumped to.
    fn tints(&self, row: &ShownRow) -> bool {
        self.flashed.is_some() && row.event() == self.flashed.as_ref()
    }
}

/// A message just jumped to, tinted until its moment is up.
struct Flash {
    /// The message.
    event: EventId,
    /// Takes the tint off once the moment is up.
    _ending: Task<()>,
}

/// The line above a reply answering `reply`, a click on which has
/// `conversation` jump to the message it answers once it is known. A
/// failure names `server`.
fn reply_line(reply: &Reply, server: &str, conversation: &WeakEntity<Conversation>) -> ReplyLine {
    let quote = match &reply.quoted {
        Quoted::Loading => Quote::Note(messages::REPLY_LOADING.into()),
        Quoted::Deleted => Quote::Note(messages::REPLY_DELETED.into()),
        Quoted::Failed(error) => Quote::Note(messages::couldnt_load_replied_to(server, error).into()),
        Quoted::Message { sender, excerpt } => {
            let name = shown_name(sender);
            let excerpt = match excerpt {
                Excerpt::Words(words) => words.clone(),
                Excerpt::Emote(action) => messages::replied_emote(name, action),
                Excerpt::Image => messages::REPLY_IMAGE.to_owned(),
                Excerpt::Other => messages::REPLY_OTHER.to_owned(),
            };
            Quote::Message {
                person: sender.id.clone(),
                name: name.to_owned().into(),
                excerpt: excerpt.into(),
            }
        }
    };
    let line = ReplyLine::new(quote);
    match reply.quoted {
        Quoted::Message { sender: _, excerpt: _ } => {
            let (to, conversation) = (reply.to.clone(), conversation.clone());
            line.on_jump(move |_, cx| {
                drop(conversation.update(cx, |conversation, cx| conversation.jump_to(to.clone(), cx)));
            })
        }
        Quoted::Loading | Quoted::Deleted | Quoted::Failed(_) => line,
    }
}

/// What a click on a person's name, avatar or mention does: mention them
/// in `conversation`'s message box.
fn mentioning(conversation: &WeakEntity<Conversation>) -> OnPerson {
    let conversation = conversation.clone();
    Arc::new(move |person, window, cx| {
        drop(conversation.update(cx, |conversation, cx| conversation.mention(&person, window, cx)));
    })
}

/// What a shown message holds.
#[derive(Clone)]
enum ShownBody {
    /// Words, or what stands in for an event Loaf can't draw.
    Words(MessageBody),
    /// Words with formatting, their spoilers as revealed when drawn.
    Formatted(Formatted),
    /// An image, drawn as it arrives.
    Image(Arc<Image>),
    /// A message that is only a link: the image its page offers, else the
    /// link.
    Link {
        /// The link.
        link: LoneLink,
        /// The message's words, the link in them.
        words: Formatted,
    },
}

/// A row of the room with its words as the list draws them, worked out
/// once, as the row arrives.
#[derive(Clone)]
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
        /// The sender.
        person: UserId,
        /// The name the sender shows by.
        name: SharedString,
        /// When it was sent, on the clock.
        time: SharedString,
        /// The network a bridge brought the sender in from.
        network: Option<Network>,
        /// What it says.
        body: ShownBody,
        /// How it stands with the server.
        delivery: ShownDelivery,
        /// Whether it mentions the account.
        mentions_you: bool,
        /// The message it replies to, when it is a reply.
        reply: Option<Box<Reply>>,
    },
    /// A message under another from the same sender.
    Continued {
        /// The event's id, or the queue's name for an unsent message,
        /// which names the row.
        id: SharedString,
        /// The sender.
        person: UserId,
        /// The name the sender shows by.
        name: SharedString,
        /// What it says.
        body: ShownBody,
        /// How it stands with the server.
        delivery: ShownDelivery,
        /// Whether it mentions the account.
        mentions_you: bool,
    },
    /// An action someone sent.
    Emote {
        /// The event's id, which names the row.
        id: SharedString,
        /// The sender.
        person: UserId,
        /// The sender's name, as the line leads with it.
        name: SharedString,
        /// The action, with its formatting when it has any.
        action: Formatted,
        /// The network a bridge brought the sender in from.
        network: Option<Network>,
        /// The event.
        event: EventId,
        /// Whether it mentions the account.
        mentions_you: bool,
    },
}

/// A message's words: formatted when it has formatting, else `body`.
fn words(body: &str, formatted: Option<&Formatted>) -> ShownBody {
    formatted.map_or_else(
        || ShownBody::Words(MessageBody::Text(body.to_owned().into())),
        |formatted| ShownBody::Formatted(formatted.clone()),
    )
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
                    MessageContent::Text(text) => match (message.previewed_link(), text.formatted.clone()) {
                        (Some(link), Some(words)) => ShownBody::Link { link, words },
                        (Some(_) | None, _) => words(&text.body, text.formatted.as_ref()),
                    },
                    MessageContent::Notice(notice) => words(&notice.body, notice.formatted.as_ref()),
                    MessageContent::Image(image) => ShownBody::Image(Arc::new(image.clone())),
                    MessageContent::Unknown(unknown) => {
                        ShownBody::Words(MessageBody::RawJson(unknown.json.clone().into()))
                    }
                };
                match message.place {
                    RunPlace::Lead => Self::Lead {
                        id,
                        person: message.sender.id.clone(),
                        name: shown_name(&message.sender).to_owned().into(),
                        time: messages::clock_time(message.sent).into(),
                        network: message.sender.network,
                        body,
                        delivery,
                        mentions_you: message.mentions_you,
                        reply: message.reply.clone(),
                    },
                    RunPlace::Continued => Self::Continued {
                        id,
                        person: message.sender.id.clone(),
                        name: shown_name(&message.sender).to_owned().into(),
                        body,
                        delivery,
                        mentions_you: message.mentions_you,
                    },
                }
            }
            TimelineRow::Emote(emote) => Self::Emote {
                id: emote.id.as_str().to_owned().into(),
                person: emote.sender.id.clone(),
                name: shown_name(&emote.sender).to_owned().into(),
                action: emote
                    .formatted
                    .clone()
                    .unwrap_or_else(|| Formatted::plain(&emote.action)),
                network: emote.sender.network,
                event: emote.id.clone(),
                mentions_you: emote.mentions_you,
            },
        }
    }
}

impl ShownBody {
    /// What link-only message `id` holds as it draws: its `words`, the
    /// link in them, and under them `link`'s preview as `pictures` has it
    /// now. A click on a shown image has `conversation` show it full size.
    fn draw_link(
        id: &SharedString,
        link: &LoneLink,
        words: &Formatted,
        conversation: &WeakEntity<Conversation>,
        pictures: &Entity<Pictures>,
        cx: &mut App,
    ) -> MessageBody {
        let spoilers = spoilers_of(id, words, conversation, cx);
        let shown = pictures.update(cx, |pictures, cx| pictures.link_state(id, link, cx));
        let host = SharedString::from(link.host().to_owned());
        let picture = |state: PictureState, size: Option<PixelSize>| {
            let frame = fit(
                size.map(|size| (size.width(), size.height()))
                    .or_else(|| pixels_of(&state)),
                LARGEST,
            );
            let (named, host, conversation) = (id.clone(), host.clone(), conversation.clone());
            Picture::new(id.clone(), frame, state).on_click(move |window, cx| {
                drop(conversation.update(cx, |conversation, cx| {
                    conversation.view_link(named.clone(), host.clone(), window, cx);
                }));
            })
        };
        let preview = match shown {
            // A GIF of no known size gets no box until it comes.
            LinkShown::Bare
            | LinkShown::Gif {
                state: PictureState::Loading(_),
                size: None,
            } => return MessageBody::Formatted(words.clone(), spoilers),
            LinkShown::Gif { state, size } => LinkPreview::Picture(picture(state, size)),
            LinkShown::Card { card, image } => {
                let words = |text: &Option<String>| text.clone().map(SharedString::from);
                let size = card.image.as_ref().and_then(|image| image.size);
                LinkPreview::Card(LinkCard::new(
                    id.clone(),
                    words(&card.site),
                    words(&card.title),
                    words(&card.description),
                    image.map(|state| picture(state, size)),
                ))
            }
        };
        MessageBody::Previewed(words.clone(), spoilers, preview)
    }

    /// What message `id` holds as it draws, an image as `pictures` has it
    /// now; a click on a shown image has `conversation` show it full size.
    fn draw(
        &self,
        id: &SharedString,
        conversation: &WeakEntity<Conversation>,
        pictures: &Entity<Pictures>,
        window: &Window,
        cx: &mut App,
    ) -> MessageBody {
        let image = match self {
            Self::Words(body) => return body.clone(),
            Self::Formatted(formatted) => {
                return MessageBody::Formatted(formatted.clone(), spoilers_of(id, formatted, conversation, cx));
            }
            Self::Image(image) => image,
            Self::Link { link, words } => return Self::draw_link(id, link, words, conversation, pictures, cx),
        };
        let state = pictures.update(cx, |pictures, cx| pictures.state(id, image, window.scale_factor(), cx));
        let frame = fit(
            image
                .size
                .map(|size| (size.width(), size.height()))
                .or_else(|| pixels_of(&state)),
            LARGEST,
        );
        let (named, image, conversation) = (id.clone(), Arc::clone(image), conversation.clone());
        MessageBody::Picture(Picture::new(id.clone(), frame, state).on_click(move |window, cx| {
            drop(conversation.update(cx, |conversation, cx| {
                conversation.view(named.clone(), &image, window, cx);
            }));
        }))
    }
}

impl ShownRow {
    /// The message's id; `None` for a day.
    fn id(&self) -> Option<&SharedString> {
        match self {
            Self::Day { day: _, written: _ } => None,
            Self::Lead {
                id,
                person: _,
                name: _,
                time: _,
                network: _,
                body: _,
                delivery: _,
                mentions_you: _,
                reply: _,
            }
            | Self::Continued {
                id,
                person: _,
                name: _,
                body: _,
                delivery: _,
                mentions_you: _,
            }
            | Self::Emote {
                id,
                person: _,
                name: _,
                action: _,
                network: _,
                event: _,
                mentions_you: _,
            } => Some(id),
        }
    }

    /// The event the row shows, once the server holds it.
    const fn event(&self) -> Option<&EventId> {
        match self {
            Self::Day { day: _, written: _ } => None,
            Self::Lead {
                id: _,
                person: _,
                name: _,
                time: _,
                network: _,
                body: _,
                delivery,
                mentions_you: _,
                reply: _,
            }
            | Self::Continued {
                id: _,
                person: _,
                name: _,
                body: _,
                delivery,
                mentions_you: _,
            } => match delivery {
                ShownDelivery::Sent(event) => Some(event),
                ShownDelivery::Sending | ShownDelivery::Failed { unsent: _, error: _ } => None,
            },
            Self::Emote {
                id: _,
                person: _,
                name: _,
                action: _,
                network: _,
                event,
                mentions_you: _,
            } => Some(event),
        }
    }

    /// The row as it draws; a day's label reads against `now`'s day, the
    /// message `now` tints is tinted, a failed message names `server`, its
    /// buttons act on `conversation`, and an image is as `pictures` has
    /// it.
    fn draw(
        &self,
        now: &ListNow,
        server: &str,
        conversation: &WeakEntity<Conversation>,
        pictures: &Entity<Pictures>,
        window: &Window,
        cx: &mut App,
    ) -> AnyElement {
        match self {
            Self::Day { day, written } => {
                let label =
                    messages::near_day_label(*day, now.today).map_or_else(|| written.clone(), SharedString::new_static);
                DayLabel::new(label).into_any_element()
            }
            Self::Lead {
                id,
                person,
                name,
                time,
                network,
                body,
                delivery,
                mentions_you,
                reply,
            } => {
                let body = body.draw(id, conversation, pictures, window, cx);
                let mut row = MessageRow::lead(id.clone(), person.clone(), name.clone(), time.clone(), body)
                    .network(*network)
                    .mentions_you(*mentions_you)
                    .flashed(now.tints(self))
                    .on_person(mentioning(conversation));
                if let Some(reply) = reply {
                    row = row.reply(reply_line(reply, server, conversation));
                }
                delivery.show_on(row, server, conversation).into_any_element()
            }
            Self::Continued {
                id,
                person: _,
                name: _,
                body,
                delivery,
                mentions_you,
            } => {
                let body = body.draw(id, conversation, pictures, window, cx);
                let row = MessageRow::continued(id.clone(), body)
                    .mentions_you(*mentions_you)
                    .flashed(now.tints(self))
                    .on_person(mentioning(conversation));
                delivery.show_on(row, server, conversation).into_any_element()
            }
            Self::Emote {
                id,
                person,
                name,
                action,
                network,
                event: _,
                mentions_you,
            } => EmoteRow::new(
                id.clone(),
                action.led_by(name, person),
                spoilers_of(id, action, conversation, cx),
            )
            .network(*network)
            .mentions_you(*mentions_you)
            .flashed(now.tints(self))
            .on_person(mentioning(conversation))
            .into_any_element(),
        }
    }

    /// `row`, as drawn, offering a reply and its menu when the server
    /// holds its message.
    fn offering_actions(&self, row: AnyElement, conversation: &WeakEntity<Conversation>) -> AnyElement {
        let (Some(answered), Some(id)) = (self.answered(), self.id()) else {
            return row;
        };
        let (replying, menu) = (conversation.clone(), conversation.clone());
        let (named, reply) = (id.clone(), answered.clone());
        MessageActions::new(id.clone(), row)
            .on_reply(move |window, cx| {
                drop(replying.update(cx, |conversation, cx| conversation.reply_to(reply.clone(), window, cx)));
            })
            .on_menu(move |at, _, cx| {
                drop(menu.update(cx, |conversation, cx| {
                    conversation.open_menu(answered.clone(), named.clone(), at, cx);
                }));
            })
            .into_any_element()
    }

    /// The row's message as a reply to it needs it, once the server holds
    /// it.
    fn answered(&self) -> Option<Answered> {
        let to = self.event()?.clone();
        let (author, name) = match self {
            Self::Day { day: _, written: _ } => return None,
            Self::Lead {
                id: _,
                person,
                name,
                time: _,
                network: _,
                body: _,
                delivery: _,
                mentions_you: _,
                reply: _,
            }
            | Self::Continued {
                id: _,
                person,
                name,
                body: _,
                delivery: _,
                mentions_you: _,
            }
            | Self::Emote {
                id: _,
                person,
                name,
                action: _,
                network: _,
                event: _,
                mentions_you: _,
            } => (person.clone(), name.clone()),
        };
        Some(Answered { to, author, name })
    }
}

impl Render for Conversation {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.name_in_placeholder != *self.room.name() {
            self.name_in_placeholder = self.room.name().clone();
            let placeholder = self.room.placeholder();
            self.message_box
                .update(cx, |state, cx| state.set_placeholder(placeholder, window, cx));
        }
        let timeline = self.timeline.read(cx);
        let content = if timeline.rows().is_empty() {
            self.draw_empty(timeline.state())
        } else {
            self.list(cx).into_any_element()
        };
        let conversation = cx.weak_entity();
        let at = self.asked_for(cx).map(|suggested| suggested.at);
        if self.suggesting.at != at {
            self.suggesting = Suggesting {
                at,
                highlighted: 0,
                closed: None,
            };
        }
        let suggested = self.suggested(cx);
        let rows: Vec<SharedString> = suggested
            .iter()
            .flat_map(|suggested| &suggested.people)
            .map(|person| SharedString::from(person.shown().to_owned()))
            .collect();
        let suggests = conversation.clone();
        let bar = self.reply_bar(cx);
        let message_box = MessageBox::new(&self.message_box)
            .replying(bar)
            .error(self.queue_error.clone())
            .suggestions(rows, self.suggesting.highlighted, move |asked, window, cx| {
                drop(suggests.update(cx, |conversation, cx| conversation.suggestion(asked, window, cx)));
            })
            .on_send(move |window, cx| {
                drop(conversation.update(cx, |conversation, cx| conversation.send(window, cx)));
            });
        let view = self.draw_view(cx);
        let menu = self.draw_menu(cx);
        let source = self.draw_source(cx);
        div()
            .size_full()
            .flex()
            .flex_col()
            .when_some(view, ParentElement::child)
            .when_some(menu, ParentElement::child)
            .when_some(source, ParentElement::child)
            .child(PaneHeader::new(self.room.name().clone()).lead(self.room.lead().clone()))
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
            network: None,
        }
    }

    #[test]
    fn a_sender_shows_by_their_name_or_their_local_part() {
        assert_eq!(shown_name(&mika(Some("Mika Tanaka"))), "Mika Tanaka");
        assert_eq!(shown_name(&mika(Some(" Mika "))), "Mika");
        assert_eq!(shown_name(&mika(Some("  "))), "mika");
        assert_eq!(shown_name(&mika(None)), "mika");
    }

    #[test]
    fn a_message_put_back_goes_on_its_own_line_under_what_was_typed_since() {
        assert_eq!(under("", "hello"), "hello");
        assert_eq!(under("typed since", "hello"), "typed since\nhello");
    }
}
