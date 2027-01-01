//! The design system's Message: what someone said in a channel, with the
//! rows that sit among messages: an emote, a day label, and the notice
//! that messages are loading or didn't load. Every message sits on the
//! left with no bubble; names, text, emotes and raw JSON can be selected.
//! A message the server holds shows its actions over its top right edge
//! while the pointer is on it, and opens a menu on a right-click.

use alloc::rc::Rc;
use alloc::sync::Arc;

use gpui::{
    AnyElement, App, ClickEvent, Div, ElementId, FontWeight, Hsla, InteractiveElement as _, IntoElement, MouseButton,
    MouseDownEvent, ParentElement as _, Pixels, Point, RenderOnce, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::{Colorize as _, Icon};
use loaf_core::session::UserId;
use loaf_core::timeline::{Formatted, Network};

use crate::messages::{DELETE, FROM_DISCORD, REPLY, TRY_AGAIN};
use crate::ui::alert_line::alert_line;
use crate::ui::avatar::{Avatar, AvatarSize};
use crate::ui::button::{Button, Size, Variant};
use crate::ui::fonts;
use crate::ui::icon::IconName;
use crate::ui::icon_button::IconButton;
use crate::ui::link_card::LinkCard;
use crate::ui::loading_loaf::LoadingLoaf;
use crate::ui::motion::part_key;
use crate::ui::picture::Picture;
use crate::ui::rich_text::{OnPerson, RichText, Spoilers};
use crate::ui::selectable_text::SelectableText;
use crate::ui::text::{Text, TextStyle, Tone};
use crate::ui::theme::{ICON_SM, LINE_HAIRLINE, RADIUS_LG, RADIUS_MD, SPACE_1, SPACE_2, SPACE_3, SPACE_4, Scheme};
use crate::ui::tooltip::build_tooltip;

/// The padding above and below every row's words: two continued messages
/// sit `space-1` apart.
const ROW_PAD: Pixels = px(2.0);
/// How far the avatar sits below the top of the row's padding: the name
/// and one line of text are 42px to its 40px, so this leaves a one-line
/// message's avatar 3px above and 3px below.
const AVATAR_DROP: Pixels = px(1.0);
/// Where a row's words start when no avatar leads it, under a lead's
/// text: `space-4`, the avatar's 40 and `space-3`.
const INDENT: Pixels = px(68.0);
/// How far the connector of a reply's line sits in: the middle of the
/// avatar under it.
const CONNECTOR_IN: Pixels = px(19.0);
/// How wide the connector reaches: to the reply line's avatar.
const CONNECTOR_WIDE: Pixels = px(33.0);
/// How tall the connector stands: from the line's middle down to the
/// avatar under it.
const CONNECTOR_TALL: Pixels = px(10.0);
/// The connector's corner.
const CONNECTOR_CORNER: Pixels = px(6.0);
/// The bar at the left edge of a message that mentions you.
const MENTION_BAR: Pixels = px(2.0);
/// The space between a failed message's alert icon and its sentence.
const PROBLEM_GAP: Pixels = px(6.0);
/// The emote's font size.
const EMOTE_SIZE: Pixels = px(15.0);
/// The emote's line height.
const EMOTE_LINE: Pixels = px(22.0);
/// How far the pointer may move between press and release for a press
/// on a name to count as a click, not a drag selecting it.
const CLICK_SLOP: Pixels = px(4.0);

/// What a message holds where its text goes.
#[derive(Clone)]
pub enum MessageBody {
    /// What the person typed, shown whole with its line breaks.
    Text(SharedString),
    /// What the person wrote, with its formatting, and which of its
    /// spoilers show.
    Formatted(Formatted, Spoilers),
    /// An image.
    Picture(Picture),
    /// What the person wrote, with its formatting and spoilers, and a
    /// preview of its link under it.
    Previewed(Formatted, Spoilers, LinkPreview),
    /// An event Loaf can't draw: its JSON as the server sent it.
    RawJson(SharedString),
}

/// What shows under a link.
#[derive(Clone)]
pub enum LinkPreview {
    /// An image, alone.
    Picture(Picture),
    /// A card of the page.
    Card(LinkCard),
}

/// What a failed message's buttons offer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Remedy {
    /// "try again": send the message once more.
    SendAgain,
    /// "delete": take the message out of the queue.
    Delete,
}

/// What a click on one of a failed message's buttons runs, told which.
type OnRemedy = Rc<dyn Fn(Remedy, &mut Window, &mut App)>;

/// What a failed message shows under its text.
struct FailureNotice {
    /// One sentence naming what failed.
    sentence: SharedString,
    /// What a click on either button runs, told which.
    on_remedy: OnRemedy,
}

/// What became of a message, as its row shows it.
enum Delivery {
    /// The server holds it.
    Sent,
    /// The server hasn't accepted it yet: its text is `ink-muted`.
    Sending,
    /// It couldn't be sent: the row fills with `danger-soft` and says why.
    Failed(FailureNotice),
}

/// Who leads a run of messages, and when.
struct Head {
    /// The person: their id picks the avatar's colours.
    person: UserId,
    /// Their name, as they wrote it.
    name: SharedString,
    /// When the message was sent, as the row shows it.
    time: SharedString,
    /// The network a bridge brought them in from.
    network: Option<Network>,
}

/// One message: the first of a run, with its avatar, name and time, or a
/// continued one under it.
#[derive(IntoElement)]
pub struct MessageRow {
    /// Names the row and its selectable text.
    id: SharedString,
    /// The avatar, name and time; a continued message has none.
    head: Option<Head>,
    /// What it says.
    body: MessageBody,
    /// What became of it.
    delivery: Delivery,
    /// Whether it mentions the account.
    mentions_you: bool,
    /// What a click on its sender's name or avatar, or a mention in it,
    /// does.
    on_person: Option<OnPerson>,
    /// The line above it naming the message it replies to.
    reply: Option<ReplyLine>,
    /// Whether it is tinted for a moment, having been jumped to.
    flashed: bool,
}

/// What the line above a reply shows of the message it answers.
pub enum Quote {
    /// The message, by its sender and a glimpse of its words.
    Message {
        /// Who sent it: their id picks the avatar's colours.
        person: UserId,
        /// The name they go by.
        name: SharedString,
        /// A glimpse of what it says.
        excerpt: SharedString,
    },
    /// Words in its place: it is loading, deleted, or failed to load.
    Note(SharedString),
}

/// What a click on a reply's line does.
type OnJump = Rc<dyn Fn(&mut Window, &mut App)>;

/// The line above a reply: what it answers, and what a click on it does.
pub struct ReplyLine {
    /// What it shows.
    quote: Quote,
    /// What a click does; nothing without one.
    on_jump: Option<OnJump>,
}

impl ReplyLine {
    /// A line showing `quote`.
    #[must_use]
    pub fn new(quote: Quote) -> Self {
        Self { quote, on_jump: None }
    }

    /// Has a click on the line, not a drag, run `on_jump`.
    #[must_use]
    pub fn on_jump(mut self, on_jump: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_jump = Some(Rc::new(on_jump));
        self
    }

    /// The line over row `id`: a connector from the avatar under it, then
    /// the quote on one line.
    fn draw(self, id: &SharedString, scheme: &Scheme) -> Stateful<Div> {
        let named = id.clone();
        let quoted = match self.quote {
            Quote::Message { person, name, excerpt } => div()
                .flex()
                .items_center()
                .gap(SPACE_1)
                .min_w_0()
                .child(
                    div()
                        .flex_none()
                        .child(Avatar::person(person.as_str().to_owned(), name.clone()).size(AvatarSize::Xxs)),
                )
                .child(
                    div()
                        .flex_none()
                        .child(Text::new(TextStyle::Label, name).tone(Tone::Accent)),
                )
                .child(
                    div()
                        .min_w_0()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .child(Text::new(TextStyle::BodySm, excerpt).tone(Tone::Muted)),
                ),
            Quote::Note(note) => div()
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .child(Text::new(TextStyle::BodySm, note).tone(Tone::Muted)),
        };
        let line = div()
            .id(part_key(&ElementId::Name(id.clone()), "reply"))
            .debug_selector(move || format!("reply {named}"))
            .flex()
            .items_center()
            .w_full()
            .min_w_0()
            .child(
                div()
                    .flex_none()
                    .self_end()
                    .ml(CONNECTOR_IN)
                    .mr(SPACE_1)
                    .w(CONNECTOR_WIDE)
                    .h(CONNECTOR_TALL)
                    .border_t(LINE_HAIRLINE)
                    .border_l(LINE_HAIRLINE)
                    .border_color(scheme.border_strong)
                    .rounded_tl(CONNECTOR_CORNER),
            )
            .child(quoted);
        match self.on_jump {
            Some(on_jump) => line.cursor_pointer().on_click(move |event, window, cx| {
                if is_click(event) {
                    on_jump(window, cx);
                }
            }),
            None => line,
        }
    }
}

impl MessageRow {
    /// The first message of a run, from `person` named `name`, sent at
    /// `time`.
    pub fn lead(
        id: impl Into<SharedString>,
        person: UserId,
        name: impl Into<SharedString>,
        time: impl Into<SharedString>,
        body: MessageBody,
    ) -> Self {
        Self {
            id: id.into(),
            head: Some(Head {
                person,
                name: name.into(),
                time: time.into(),
                network: None,
            }),
            body,
            delivery: Delivery::Sent,
            mentions_you: false,
            on_person: None,
            reply: None,
            flashed: false,
        }
    }

    /// A message from the same person as the one above it.
    pub fn continued(id: impl Into<SharedString>, body: MessageBody) -> Self {
        Self {
            id: id.into(),
            head: None,
            body,
            delivery: Delivery::Sent,
            mentions_you: false,
            on_person: None,
            reply: None,
            flashed: false,
        }
    }

    /// Puts `reply` above the message, naming what it answers. Only a
    /// run's first message shows one.
    #[must_use]
    pub fn reply(mut self, reply: ReplyLine) -> Self {
        self.reply = Some(reply);
        self
    }

    /// Tints the message for a moment, as the one a reply's line jumped
    /// to.
    #[must_use]
    pub const fn flashed(mut self, flashed: bool) -> Self {
        self.flashed = flashed;
        self
    }

    /// Hands a click on the sender's name or avatar, or on a mention in
    /// the message, to `on_person`. A press that moves more than
    /// `CLICK_SLOP` before its release selects, not clicks.
    #[must_use]
    pub fn on_person(mut self, on_person: OnPerson) -> Self {
        self.on_person = Some(on_person);
        self
    }

    /// Marks the sender as brought in from `network` by a bridge; a
    /// continued message shows no mark, its run's first one does.
    #[must_use]
    pub fn network(mut self, network: Option<Network>) -> Self {
        if let Some(head) = &mut self.head {
            head.network = network;
        }
        self
    }

    /// Shows the message as one that mentions the account when
    /// `mentions_you` says: tinted, with a bar at its left edge.
    #[must_use]
    pub const fn mentions_you(mut self, mentions_you: bool) -> Self {
        self.mentions_you = mentions_you;
        self
    }

    /// Shows the message as one the server hasn't accepted yet.
    #[must_use]
    pub fn sending(mut self) -> Self {
        self.delivery = Delivery::Sending;
        self
    }

    /// Shows the message as one that couldn't be sent: `sentence` names
    /// what failed, over a "try again" and a "delete" button; a click on
    /// either runs `on_remedy` with which.
    #[must_use]
    pub fn failed(
        mut self,
        sentence: impl Into<SharedString>,
        on_remedy: impl Fn(Remedy, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.delivery = Delivery::Failed(FailureNotice {
            sentence: sentence.into(),
            on_remedy: Rc::new(on_remedy),
        });
        self
    }
}

/// Under a failed message's text: why it failed, then its two buttons.
fn draw_failure_notice(id: &SharedString, notice: FailureNotice, scheme: &Scheme) -> Div {
    let key = part_key(&ElementId::Name(id.clone()), "problem");
    let (named, sentence) = (id.clone(), notice.sentence.clone());
    let (retried, deleted) = (id.clone(), id.clone());
    let (on_send_again, on_delete) = (Rc::clone(&notice.on_remedy), notice.on_remedy);
    div()
        .flex()
        .flex_col()
        .gap(SPACE_2)
        .mt(SPACE_2)
        .child(
            alert_line(key, notice.sentence, PROBLEM_GAP, scheme)
                .debug_selector(move || format!("message-problem {named}: {sentence}")),
        )
        .child(
            div()
                .flex()
                .gap(SPACE_2)
                .child(
                    div()
                        .debug_selector(move || format!("message-try-again {retried}"))
                        .child(
                            Button::new(part_key(&ElementId::Name(id.clone()), "try again"), TRY_AGAIN)
                                .variant(Variant::Outline)
                                .size(Size::Sm)
                                .on_click(move |_, window, cx| on_send_again(Remedy::SendAgain, window, cx)),
                        ),
                )
                .child(
                    div().debug_selector(move || format!("message-delete {deleted}")).child(
                        Button::new(part_key(&ElementId::Name(id.clone()), "delete"), DELETE)
                            .variant(Variant::Danger)
                            .size(Size::Sm)
                            .on_click(move |_, window, cx| on_delete(Remedy::Delete, window, cx)),
                    ),
                ),
        )
}

/// What a message's row is filled with.
#[derive(Clone, Copy)]
enum RowFill {
    /// Nothing, and `surface-hover` under the pointer.
    Hover,
    /// `danger-soft`, under the pointer too: a message that failed.
    Danger,
    /// `accent-soft` with an `accent` bar at its left edge, under the
    /// pointer too: a message that mentions you.
    Mention,
    /// `accent-soft`, under the pointer too: a message just jumped to.
    Flash,
}

/// A row as wide as the list, `space-4` at each side, with its words
/// starting `left` in and `fill` behind them; `id` names it, which is
/// what has it draw again as the pointer comes and goes.
fn draw_row(id: &SharedString, left: Pixels, fill: RowFill, scheme: &Scheme) -> Stateful<Div> {
    let row = div()
        .id(part_key(&ElementId::Name(id.clone()), "row"))
        .flex()
        .w_full()
        .pl(left)
        .pr(SPACE_4);
    match fill {
        RowFill::Hover => {
            let hover = scheme.surface_hover;
            row.py(ROW_PAD).hover(move |row| row.bg(hover))
        }
        RowFill::Danger => row.pt(SPACE_2).pb(SPACE_3).bg(scheme.danger_soft),
        RowFill::Flash => row.py(ROW_PAD).bg(scheme.accent_soft),
        RowFill::Mention => row.relative().py(ROW_PAD).bg(scheme.accent_soft).child(
            div()
                .absolute()
                .left_0()
                .top_0()
                .bottom_0()
                .w(MENTION_BAR)
                .bg(scheme.accent),
        ),
    }
}

/// The alert icon beside what failed, in `color`.
fn draw_alert(color: Hsla) -> Icon {
    Icon::new(IconName::CircleAlert).size(ICON_SM).text_color(color)
}

/// The mark beside the name of someone `network` brings in, on row `id`,
/// naming the network when the pointer rests on it.
fn draw_network(id: &SharedString, network: Network, scheme: &Scheme) -> Stateful<Div> {
    let (icon, tip, word) = match network {
        Network::Discord => (IconName::Discord, FROM_DISCORD, "discord"),
    };
    let named = id.clone();
    div()
        .id(part_key(&ElementId::Name(id.clone()), "network"))
        .flex_none()
        .self_center()
        .debug_selector(move || format!("message-network {named} {word}"))
        .tooltip(move |window, cx| build_tooltip(tip.into(), window, cx))
        .child(Icon::new(icon).size(ICON_SM).text_color(scheme.ink_muted))
}

/// Whether `event` is a click rather than the end of a drag.
#[expect(clippy::arithmetic_side_effects, reason = "window positions are small")]
fn is_click(event: &ClickEvent) -> bool {
    match event {
        ClickEvent::Mouse(mouse) => {
            let moved = mouse.up.position - mouse.down.position;
            moved.x.abs() <= CLICK_SLOP && moved.y.abs() <= CLICK_SLOP
        }
        ClickEvent::Keyboard(_) | ClickEvent::Touch(_) => true,
    }
}

/// `element`, a click on which hands `person` to `on_person`.
fn naming(element: Stateful<Div>, person: &UserId, on_person: Option<&OnPerson>) -> Stateful<Div> {
    match on_person {
        Some(on_person) => {
            let (person, on_person) = (person.clone(), Arc::clone(on_person));
            element.cursor_pointer().on_click(move |event, window, cx| {
                if is_click(event) {
                    on_person(person.clone(), window, cx);
                }
            })
        }
        None => element,
    }
}

/// `body` as it draws under a name: text, or raw JSON on its block; a
/// click on a mention in it goes to `on_person`.
fn draw_body(id: &SharedString, body: MessageBody, tone: Tone, on_person: Option<&OnPerson>, scheme: &Scheme) -> Div {
    let key = part_key(&ElementId::Name(id.clone()), "text");
    let named = id.clone();
    let name = move || format!("message-text {named}");
    match body {
        MessageBody::Text(text) => div()
            .debug_selector(name)
            .w_full()
            .min_w_0()
            .child(SelectableText::new(key, TextStyle::Body, text).tone(tone)),
        MessageBody::Picture(picture) => div().debug_selector(name).py(SPACE_1).child(picture),
        MessageBody::Formatted(formatted, spoilers) => div().debug_selector(name).w_full().min_w_0().child(
            RichText::new(key, id.clone(), &formatted, &spoilers)
                .tone(tone)
                .on_person(on_person.cloned()),
        ),
        MessageBody::Previewed(formatted, spoilers, preview) => div()
            .debug_selector(name)
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .child(
                RichText::new(key, id.clone(), &formatted, &spoilers)
                    .tone(tone)
                    .on_person(on_person.cloned()),
            )
            .child(match preview {
                LinkPreview::Picture(picture) => div().py(SPACE_1).child(picture),
                LinkPreview::Card(card) => div().child(card),
            }),
        MessageBody::RawJson(json) => div()
            .debug_selector(name)
            .flex()
            .items_start()
            .gap(SPACE_2)
            .w_full()
            .min_w_0()
            .mt(ROW_PAD)
            .py(SPACE_2)
            .px(SPACE_3)
            .rounded(RADIUS_LG)
            .bg(scheme.danger_soft)
            .child(div().flex_none().mt(ROW_PAD).child(draw_alert(scheme.danger)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(SelectableText::new(key, TextStyle::Code, json).tone(Tone::Body)),
            ),
    }
}

impl RenderOnce for MessageRow {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let scheme = *cx.global::<Scheme>();
        let named = self.id.clone();
        let (body, fill) = match self.delivery {
            Delivery::Sent => (
                draw_body(&self.id, self.body, Tone::Body, self.on_person.as_ref(), &scheme),
                if self.flashed {
                    RowFill::Flash
                } else if self.mentions_you {
                    RowFill::Mention
                } else {
                    RowFill::Hover
                },
            ),
            Delivery::Sending => {
                let sending = self.id.clone();
                let tone = Tone::Muted;
                let muted = draw_body(&self.id, self.body, tone, self.on_person.as_ref(), &scheme);
                (
                    div()
                        .debug_selector(move || {
                            format!("message-sending {sending} in {}", tone.color(&scheme).to_hex())
                        })
                        .w_full()
                        .min_w_0()
                        .child(muted),
                    RowFill::Hover,
                )
            }
            Delivery::Failed(notice) => {
                let text = draw_body(&self.id, self.body, Tone::Body, self.on_person.as_ref(), &scheme);
                let notice = draw_failure_notice(&self.id, notice, &scheme);
                (div().w_full().min_w_0().child(text).child(notice), RowFill::Danger)
            }
        };
        let left = if self.head.is_some() { SPACE_4 } else { INDENT };
        let hovering = draw_row(&self.id, left, fill, &scheme).debug_selector(move || format!("message-row {named}"));
        let Some(head) = self.head else {
            return div().w_full().child(hovering.child(body));
        };
        let named = self.id.clone();
        let mark_id = self.id.clone();
        let row_key = ElementId::Name(self.id);
        let name_key = part_key(&row_key, "name");
        let avatar = div()
            .id(part_key(&row_key, "avatar"))
            .flex_none()
            .self_start()
            .mt(AVATAR_DROP)
            .debug_selector(move || format!("message-avatar {named}"))
            .child(Avatar::person(head.person.as_str().to_owned(), head.name.clone()));
        let name = div()
            .id(part_key(&row_key, "name-box"))
            .min_w_0()
            .child(SelectableText::new(name_key, TextStyle::TitleSm, head.name));
        let on_person = self.on_person.as_ref();
        let reply = self.reply.map(|reply| reply.draw(&mark_id, &scheme));
        div().w_full().pt(SPACE_4).child(
            hovering.flex_col().children(reply).child(
                div()
                    .flex()
                    .w_full()
                    .gap(SPACE_3)
                    .child(naming(avatar, &head.person, on_person))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .flex()
                                    .items_baseline()
                                    .gap(SPACE_2)
                                    .child(naming(name, &head.person, on_person))
                                    .children(head.network.map(|network| draw_network(&mark_id, network, &scheme)))
                                    .child(
                                        div()
                                            .flex_none()
                                            .child(Text::new(TextStyle::Caption, head.time).tone(Tone::Muted)),
                                    ),
                            )
                            .child(body),
                    ),
            ),
        )
    }
}

/// An action someone sent: one line, the person's name then the action,
/// lined up with message text.
#[derive(IntoElement)]
pub struct EmoteRow {
    /// Names the row and its selectable line.
    id: SharedString,
    /// The line: "Mika waves", its name a link to its sender.
    line: Formatted,
    /// Which of the line's spoilers show.
    spoilers: Spoilers,
    /// The network a bridge brought the sender in from.
    network: Option<Network>,
    /// Whether it mentions the account.
    mentions_you: bool,
    /// What a click on the sender's name or a mention does.
    on_person: Option<OnPerson>,
    /// Whether it is tinted for a moment, having been jumped to.
    flashed: bool,
}

impl EmoteRow {
    /// The emote reading `line`, its sender's name and their action, with
    /// its spoilers as `spoilers` has them.
    pub fn new(id: impl Into<SharedString>, line: Formatted, spoilers: Spoilers) -> Self {
        Self {
            id: id.into(),
            line,
            spoilers,
            network: None,
            mentions_you: false,
            on_person: None,
            flashed: false,
        }
    }

    /// Tints the emote for a moment, as the one a reply's line jumped to.
    #[must_use]
    pub const fn flashed(mut self, flashed: bool) -> Self {
        self.flashed = flashed;
        self
    }

    /// Hands a click on the sender's name, or on a mention in the line, to
    /// `on_person`.
    #[must_use]
    pub fn on_person(mut self, on_person: OnPerson) -> Self {
        self.on_person = Some(on_person);
        self
    }

    /// Marks the sender as brought in from `network` by a bridge.
    #[must_use]
    pub const fn network(mut self, network: Option<Network>) -> Self {
        self.network = network;
        self
    }

    /// Shows the emote as one that mentions the account when
    /// `mentions_you` says: tinted, with a bar at its left edge.
    #[must_use]
    pub const fn mentions_you(mut self, mentions_you: bool) -> Self {
        self.mentions_you = mentions_you;
        self
    }
}

impl RenderOnce for EmoteRow {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let scheme = *cx.global::<Scheme>();
        let named = self.id.clone();
        let fill = if self.flashed {
            RowFill::Flash
        } else if self.mentions_you {
            RowFill::Mention
        } else {
            RowFill::Hover
        };
        let row = self.id.clone();
        let hovering = draw_row(&self.id, INDENT, fill, &scheme).debug_selector(move || format!("emote-row {row}"));
        let mark = self.network.map(|network| draw_network(&self.id, network, &scheme));
        let key = part_key(&ElementId::Name(self.id.clone()), "text");
        let line = div().flex_1().min_w_0().child(
            RichText::new(key, self.id, &self.line, &self.spoilers)
                .tone(Tone::Muted)
                .inherit_type()
                .on_person(self.on_person),
        );
        div().w_full().pt(SPACE_4).child(
            hovering.child(
                div()
                    .debug_selector(move || format!("message-text {named}"))
                    .w_full()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(SPACE_2)
                    .children(mark)
                    .font_family(fonts::DISPLAY)
                    .italic()
                    .font_weight(FontWeight::MEDIUM)
                    .text_size(EMOTE_SIZE)
                    .line_height(EMOTE_LINE)
                    .text_color(scheme.ink_muted)
                    .child(line),
            ),
        )
    }
}

/// The label that opens a day's messages, with a hairline to the right edge.
#[derive(IntoElement)]
pub struct DayLabel {
    /// "Today", "Yesterday", or the date.
    label: SharedString,
}

impl DayLabel {
    /// The label reading `label`.
    pub fn new(label: impl Into<SharedString>) -> Self {
        Self { label: label.into() }
    }
}

impl RenderOnce for DayLabel {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let scheme = *cx.global::<Scheme>();
        div()
            .flex()
            .items_center()
            .gap(SPACE_3)
            .w_full()
            .pt(SPACE_4)
            .px(SPACE_4)
            .child(
                div()
                    .flex_none()
                    .child(Text::new(TextStyle::Eyebrow, self.label).tone(Tone::Muted)),
            )
            .child(div().flex_1().h(LINE_HAIRLINE).bg(scheme.border))
    }
}

/// What a load notice says.
enum Said {
    /// Messages are loading; an older page names what loads beside the loaf.
    Loading(Option<SharedString>),
    /// They didn't load: one sentence naming what failed and why.
    Failed(SharedString),
}

/// Where a notice sits.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Place {
    /// Centred in the empty pane.
    Pane,
    /// Centred above the oldest message.
    AboveOldest,
}

/// That a channel's messages are loading, or why they didn't load.
#[derive(IntoElement)]
pub struct LoadNotice {
    /// Names the loaf's loop or the sentence's selection.
    id: ElementId,
    /// What it says.
    notice: Said,
    /// Where it sits.
    place: Place,
}

impl LoadNotice {
    /// The loading loaf, centred in the pane it fills.
    pub fn loading(id: impl Into<ElementId>) -> Self {
        Self {
            id: id.into(),
            notice: Said::Loading(None),
            place: Place::Pane,
        }
    }

    /// A small loading loaf with `label` to its right, centred above the
    /// oldest message.
    pub fn loading_older(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            notice: Said::Loading(Some(label.into())),
            place: Place::AboveOldest,
        }
    }

    /// An alert icon and `sentence`, centred in the pane it fills.
    pub fn failed(id: impl Into<ElementId>, sentence: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            notice: Said::Failed(sentence.into()),
            place: Place::Pane,
        }
    }

    /// An alert icon and `sentence`, centred above the oldest message.
    pub fn failed_older(id: impl Into<ElementId>, sentence: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            notice: Said::Failed(sentence.into()),
            place: Place::AboveOldest,
        }
    }
}

impl RenderOnce for LoadNotice {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let scheme = *cx.global::<Scheme>();
        let frame = div().flex().items_center().justify_center().gap(SPACE_2);
        let (frame, style) = match self.place {
            Place::Pane => (frame.size_full().px(SPACE_4), TextStyle::Body),
            Place::AboveOldest => (frame.w_full().pt(SPACE_4).px(SPACE_4), TextStyle::Caption),
        };
        match self.notice {
            Said::Loading(None) => frame.child(LoadingLoaf::new(self.id)),
            Said::Loading(Some(label)) => frame
                .child(LoadingLoaf::new(self.id).small())
                .child(Text::new(style, label).tone(Tone::Muted)),
            Said::Failed(sentence) => frame.child(div().flex_none().child(draw_alert(scheme.danger))).child(
                div()
                    .min_w_0()
                    .child(SelectableText::new(self.id, style, sentence).tone(Tone::Body)),
            ),
        }
    }
}

/// The space around the buttons of a message's actions.
const BAR_PAD: Pixels = px(2.0);

/// What a click on a message's action runs.
type OnAction = Rc<dyn Fn(&mut Window, &mut App)>;

/// What a right-click on a message runs, given where in the window it was.
type OnMenu = Rc<dyn Fn(Point<Pixels>, &mut Window, &mut App)>;

/// A message the server holds, with its actions: a bar over its top
/// right edge while the pointer is on the row, and a menu on a
/// right-click.
#[derive(IntoElement)]
pub struct MessageActions {
    /// What names the row.
    id: SharedString,
    /// The row as drawn.
    row: AnyElement,
    /// What the reply button runs.
    on_reply: Option<OnAction>,
    /// What a right-click runs.
    on_menu: Option<OnMenu>,
}

impl MessageActions {
    /// The actions of `row`, which `id` names.
    #[must_use]
    pub fn new(id: SharedString, row: AnyElement) -> Self {
        Self {
            id,
            row,
            on_reply: None,
            on_menu: None,
        }
    }

    /// Offers a reply, which `handler` starts.
    #[must_use]
    pub fn on_reply(mut self, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_reply = Some(Rc::new(handler));
        self
    }

    /// Runs `handler` with where in the window a right-click on the row
    /// was.
    #[must_use]
    pub fn on_menu(mut self, handler: impl Fn(Point<Pixels>, &mut Window, &mut App) + 'static) -> Self {
        self.on_menu = Some(Rc::new(handler));
        self
    }
}

impl RenderOnce for MessageActions {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let scheme = *cx.global::<Scheme>();
        let group: SharedString = format!("message actions {}", self.id).into();
        let named = self.id.clone();
        let bar = self.on_reply.map(|on_reply| {
            div()
                .debug_selector(move || format!("message actions of {named}"))
                .absolute()
                .top(-SPACE_3)
                .right(SPACE_4)
                .invisible()
                .group_hover(group.clone(), Styled::visible)
                .p(BAR_PAD)
                .rounded(RADIUS_MD)
                .bg(scheme.surface)
                .border(LINE_HAIRLINE)
                .border_color(scheme.border)
                .shadow(vec![scheme.shadow_sm.into()])
                .child(
                    IconButton::new(
                        ElementId::Name(format!("reply {}", self.id).into()),
                        IconName::Reply,
                        REPLY,
                    )
                    .size(Size::Sm)
                    .on_click(move |_, window, cx| on_reply(window, cx)),
                )
        });
        div()
            .group(group)
            .relative()
            .when_some(self.on_menu, |row, on_menu| {
                row.on_mouse_down(MouseButton::Right, move |down: &MouseDownEvent, window, cx| {
                    on_menu(down.position, window, cx);
                })
            })
            .child(self.row)
            .children(bar)
    }
}

#[cfg(test)]
mod unit_tests {
    use alloc::rc::Rc;
    use core::cell::Cell;

    use alloc::collections::BTreeSet;
    use gpui::{
        Context, IntoElement, Modifiers, MouseButton, Render, TestAppContext, Window, WindowAppearance, div, point, px,
    };

    use gpui_base::{TextSelection, TextSelectionLayer};

    use super::*;
    use crate::test_support::themed_window;
    use crate::ui::theme::Theme;

    /// A word no line can hold.
    fn long_word() -> SharedString {
        "a".repeat(400).into()
    }

    /// The person with `id`.
    fn person(id: &str) -> UserId {
        UserId::try_from(id).unwrap()
    }

    /// Mika's emote `id` reading `action`, no spoilers revealed.
    fn emote(id: &str, action: &str) -> EmoteRow {
        let line = Formatted::plain(action).led_by("Mika", &person("@mika:loaf.moe"));
        EmoteRow::new(id, line, Spoilers::new(BTreeSet::new(), Arc::new(|_, _| {})))
    }

    /// A column 480 wide holding one of each row.
    struct Rows;

    impl Render for Rows {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            div().size_full().child(TextSelectionLayer).child(
                div()
                    .debug_selector(|| "column".into())
                    .w(px(480.0))
                    .child(MessageRow::lead(
                        "lead",
                        person("@mika:loaf.moe"),
                        "Mika",
                        "9:12 AM",
                        MessageBody::Text("morning".into()),
                    ))
                    .child(MessageRow::continued("next", MessageBody::Text("anyone up?".into())))
                    .child(emote("emote", "waves"))
                    .child(MessageRow::lead(
                        "long lead",
                        person("@mika:loaf.moe"),
                        "Mika",
                        "9:13 AM",
                        MessageBody::Text(long_word()),
                    ))
                    .child(MessageRow::continued("long", MessageBody::Text(long_word())))
                    .child(MessageRow::continued("raw", MessageBody::RawJson(long_word())))
                    .child(emote("long emote", &long_word()).network(Some(Network::Discord))),
            )
        }
    }

    /// A sending message, then a failed one that counts its presses.
    struct Unsent {
        again: Rc<Cell<u32>>,
        deleted: Rc<Cell<u32>>,
    }

    impl Render for Unsent {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            let (again, deleted) = (Rc::clone(&self.again), Rc::clone(&self.deleted));
            div()
                .debug_selector(|| "column".into())
                .w(px(480.0))
                .child(
                    MessageRow::lead(
                        "sending",
                        person("@sol:loaf.moe"),
                        "Sol",
                        "9:40 AM",
                        MessageBody::Text("I'll carry the table".into()),
                    )
                    .sending(),
                )
                .child(
                    MessageRow::continued("failed", MessageBody::Text("who has the good dice?".into())).failed(
                        "Couldn't send: can't reach loaf.example.",
                        move |remedy, _, _| {
                            let presses = match remedy {
                                Remedy::SendAgain => &again,
                                Remedy::Delete => &deleted,
                            };
                            presses.set(presses.get().saturating_add(1));
                        },
                    ),
                )
        }
    }

    #[gpui::test]
    fn a_failed_message_says_why_under_its_text_and_each_button_runs(cx: &mut TestAppContext) {
        let (again, deleted) = (Rc::new(Cell::new(0)), Rc::new(Cell::new(0)));
        let unsent = Unsent {
            again: Rc::clone(&again),
            deleted: Rc::clone(&deleted),
        };
        let (_, cx) = themed_window(cx, WindowAppearance::Light, move |_, _| unsent);
        cx.run_until_parked();
        let text = cx.debug_bounds("message-text failed").unwrap();
        let problem = cx
            .debug_bounds("message-problem failed: Couldn't send: can't reach loaf.example.")
            .unwrap();
        let try_again = cx.debug_bounds("message-try-again failed").unwrap();
        let delete = cx.debug_bounds("message-delete failed").unwrap();
        assert!(problem.top() >= text.bottom(), "{text:?} {problem:?}");
        assert!(try_again.top() >= problem.bottom(), "{problem:?} {try_again:?}");
        assert!(delete.left() >= try_again.right(), "{try_again:?} {delete:?}");

        cx.simulate_click(try_again.center(), Modifiers::none());
        cx.simulate_click(delete.center(), Modifiers::none());
        cx.simulate_click(delete.center(), Modifiers::none());
        assert_eq!((again.get(), deleted.get()), (1, 2));
    }

    #[gpui::test]
    fn a_failed_messages_fill_spans_the_columns_width(cx: &mut TestAppContext) {
        let unsent = Unsent {
            again: Rc::default(),
            deleted: Rc::default(),
        };
        let (_, cx) = themed_window(cx, WindowAppearance::Light, move |_, _| unsent);
        cx.run_until_parked();
        let column = cx.debug_bounds("column").unwrap();
        let row = cx.debug_bounds("message-row failed").unwrap();
        assert_eq!((row.left(), row.right()), (column.left(), column.right()));
    }

    #[gpui::test]
    fn a_sending_messages_text_is_muted(cx: &mut TestAppContext) {
        let unsent = Unsent {
            again: Rc::default(),
            deleted: Rc::default(),
        };
        let (_, cx) = themed_window(cx, WindowAppearance::Light, move |_, _| unsent);
        cx.run_until_parked();
        let muted = Theme::matcha().light.ink_muted.to_hex();
        let selector: &'static str = Box::leak(format!("message-sending sending in {muted}").into_boxed_str());
        assert!(cx.debug_bounds(selector).is_some());
    }

    #[gpui::test]
    fn continued_and_emote_text_line_up_under_a_leads(cx: &mut TestAppContext) {
        let (_, cx) = themed_window(cx, WindowAppearance::Light, |_, _| Rows);
        cx.run_until_parked();
        let lead = cx.debug_bounds("message-text lead").unwrap().left();
        assert_eq!(cx.debug_bounds("message-text next").unwrap().left(), lead);
        assert_eq!(cx.debug_bounds("message-text emote").unwrap().left(), lead);
    }

    #[gpui::test]
    #[expect(clippy::arithmetic_side_effects, reason = "pixel positions are small")]
    fn a_long_word_wraps_inside_the_row(cx: &mut TestAppContext) {
        let (_, cx) = themed_window(cx, WindowAppearance::Light, |_, _| Rows);
        cx.run_until_parked();
        let column = cx.debug_bounds("column").unwrap();
        let one_line = cx.debug_bounds("message-text next").unwrap().size.height;
        for wrapped in [
            "message-text long lead",
            "message-text long",
            "message-text raw",
            "message-text long emote",
        ] {
            let text = cx.debug_bounds(wrapped).unwrap();
            assert!(text.right() <= column.right() - SPACE_4, "{wrapped}: {text:?}");
            assert!(text.size.height > one_line * 2.0, "{wrapped}: {text:?}");
        }
    }

    /// One of each row that fills on hover, counting how often it draws.
    struct CountedRows(Rc<Cell<u32>>);

    impl Render for CountedRows {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            self.0.set(self.0.get().saturating_add(1));
            div()
                .w(px(480.0))
                .child(MessageRow::lead(
                    "lead",
                    person("@mika:loaf.moe"),
                    "Mika",
                    "9:12 AM",
                    MessageBody::Text("morning".into()),
                ))
                .child(MessageRow::continued("next", MessageBody::Text("anyone up?".into())))
                .child(emote("emote", "waves"))
        }
    }

    #[gpui::test]
    fn a_row_draws_again_when_the_pointer_reaches_it(cx: &mut TestAppContext) {
        let draws = Rc::new(Cell::new(0));
        let counted = Rc::clone(&draws);
        let (_, cx) = themed_window(cx, WindowAppearance::Light, move |_, _| CountedRows(counted));
        cx.run_until_parked();
        for hovered in ["message-row lead", "message-row next", "message-text emote"] {
            let before = draws.get();
            let row = cx.debug_bounds(hovered).unwrap();
            cx.simulate_mouse_move(row.center(), None, Modifiers::none());
            cx.run_until_parked();
            assert!(draws.get() > before, "{hovered}");
        }
    }

    #[gpui::test]
    #[expect(clippy::arithmetic_side_effects, reason = "pixel positions are small")]
    fn a_one_line_messages_avatar_has_the_same_space_above_and_below(cx: &mut TestAppContext) {
        let (_, cx) = themed_window(cx, WindowAppearance::Light, |_, _| Rows);
        cx.run_until_parked();
        let row = cx.debug_bounds("message-row lead").unwrap();
        let avatar = cx.debug_bounds("message-avatar lead").unwrap();
        assert_eq!(
            avatar.top() - row.top(),
            row.bottom() - avatar.bottom(),
            "{row:?} {avatar:?}"
        );
    }

    #[gpui::test]
    fn a_rows_hover_fill_spans_the_columns_width(cx: &mut TestAppContext) {
        let (_, cx) = themed_window(cx, WindowAppearance::Light, |_, _| Rows);
        cx.run_until_parked();
        let column = cx.debug_bounds("column").unwrap();
        for hovered in ["message-row lead", "message-row next"] {
            let row = cx.debug_bounds(hovered).unwrap();
            assert_eq!((row.left(), row.right()), (column.left(), column.right()), "{hovered}");
        }
    }

    #[gpui::test]
    #[expect(clippy::arithmetic_side_effects, reason = "pixel positions are small")]
    fn dragging_across_a_message_selects_its_words(cx: &mut TestAppContext) {
        let (_, cx) = themed_window(cx, WindowAppearance::Light, |_, _| Rows);
        cx.run_until_parked();
        let text = cx.debug_bounds("message-text next").unwrap();
        let from = point(text.left() + px(1.0), text.center().y);
        let to = point(text.right(), text.center().y);
        cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_move(to, MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
        cx.run_until_parked();
        cx.update(|window, cx| assert_eq!(TextSelection::selected_text(window, cx), "anyone up?"));
    }
}
