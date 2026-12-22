//! The design system's Message: what someone said in a channel, with the
//! rows that sit among messages: an emote, a day label, and the notice
//! that messages are loading or didn't load. Every message sits on the
//! left with no bubble; names, text, emotes and raw JSON can be selected.

use gpui::{
    App, Div, ElementId, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _, Pixels, RenderOnce,
    SharedString, Stateful, Styled as _, Window, div, px,
};
use gpui_base::SelectableText as Selectable;
use gpui_component::{Icon, IconName};

use crate::ui::avatar::Avatar;
use crate::ui::fonts;
use crate::ui::loading_loaf::LoadingLoaf;
use crate::ui::motion::part_key;
use crate::ui::selectable_text::SelectableText;
use crate::ui::text::{Text, TextStyle, Tone};
use crate::ui::theme::{ICON_SM, LINE_HAIRLINE, RADIUS_LG, SPACE_2, SPACE_3, SPACE_4, Scheme};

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
/// The emote's font size.
const EMOTE_SIZE: Pixels = px(15.0);
/// The emote's line height.
const EMOTE_LINE: Pixels = px(22.0);

/// What a message holds where its text goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MessageBody {
    /// What the person typed, shown whole with its line breaks.
    Text(SharedString),
    /// An event Loaf can't draw: its JSON as the server sent it.
    RawJson(SharedString),
}

/// Who leads a run of messages, and when.
struct Head {
    /// The person's user id: picks the avatar's colours.
    person: SharedString,
    /// Their name, as they wrote it.
    name: SharedString,
    /// When the message was sent, as the row shows it.
    time: SharedString,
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
}

impl MessageRow {
    /// The first message of a run, from `person` (their user id) named
    /// `name`, sent at `time`.
    pub fn lead(
        id: impl Into<SharedString>,
        person: impl Into<SharedString>,
        name: impl Into<SharedString>,
        time: impl Into<SharedString>,
        body: MessageBody,
    ) -> Self {
        Self {
            id: id.into(),
            head: Some(Head {
                person: person.into(),
                name: name.into(),
                time: time.into(),
            }),
            body,
        }
    }

    /// A message from the same person as the one above it.
    pub fn continued(id: impl Into<SharedString>, body: MessageBody) -> Self {
        Self {
            id: id.into(),
            head: None,
            body,
        }
    }
}

/// A row as wide as the list, `space-4` at each side, with its words
/// starting `left` in. Under the pointer it fills with `surface-hover`;
/// `id` names it, which is what has it draw again as the pointer comes
/// and goes.
fn row(id: &SharedString, left: Pixels, scheme: &Scheme) -> Stateful<Div> {
    let fill = scheme.surface_hover;
    div()
        .id(part_key(&ElementId::Name(id.clone()), "row"))
        .flex()
        .w_full()
        .py(ROW_PAD)
        .pl(left)
        .pr(SPACE_4)
        .hover(move |row| row.bg(fill))
}

/// `body` as it draws under a name: text, or raw JSON on its block.
fn draw_body(id: &SharedString, body: MessageBody, scheme: &Scheme) -> Div {
    let key = part_key(&ElementId::Name(id.clone()), "text");
    let named = id.clone();
    let name = move || format!("message-text {named}");
    match body {
        MessageBody::Text(text) => div()
            .debug_selector(name)
            .w_full()
            .min_w_0()
            .child(SelectableText::new(key, TextStyle::Body, text).tone(Tone::Body)),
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
            .child(
                div()
                    .flex_none()
                    .mt(ROW_PAD)
                    .child(Icon::new(IconName::CircleAlert).size(ICON_SM).text_color(scheme.danger)),
            )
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
        let body = draw_body(&self.id, self.body, &scheme);
        let hovering = row(&self.id, if self.head.is_some() { SPACE_4 } else { INDENT }, &scheme)
            .debug_selector(move || format!("message-row {named}"));
        let Some(head) = self.head else {
            return div().w_full().child(hovering.child(body));
        };
        let named = self.id.clone();
        let name_key = part_key(&ElementId::Name(self.id), "name");
        div().w_full().pt(SPACE_4).child(
            hovering
                .gap(SPACE_3)
                .child(
                    div()
                        .flex_none()
                        .self_start()
                        .mt(AVATAR_DROP)
                        .debug_selector(move || format!("message-avatar {named}"))
                        .child(Avatar::person(head.person, head.name.clone())),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .flex()
                                .items_baseline()
                                .gap(SPACE_2)
                                .child(div().min_w_0().child(SelectableText::new(
                                    name_key,
                                    TextStyle::TitleSm,
                                    head.name,
                                )))
                                .child(
                                    div()
                                        .flex_none()
                                        .child(Text::new(TextStyle::Caption, head.time).tone(Tone::Muted)),
                                ),
                        )
                        .child(body),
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
    /// The line: "Mika waves".
    line: SharedString,
}

impl EmoteRow {
    /// The emote reading `line`.
    pub fn new(id: impl Into<SharedString>, line: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            line: line.into(),
        }
    }
}

impl RenderOnce for EmoteRow {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let scheme = *cx.global::<Scheme>();
        let named = self.id.clone();
        let words = self.line.clone();
        let hovering = row(&self.id, INDENT, &scheme);
        let key = part_key(&ElementId::Name(self.id), "text");
        div().w_full().pt(SPACE_4).child(
            hovering.child(
                div()
                    .debug_selector(move || format!("message-text {named}"))
                    .w_full()
                    .min_w_0()
                    .font_family(fonts::DISPLAY)
                    .italic()
                    .font_weight(FontWeight::MEDIUM)
                    .text_size(EMOTE_SIZE)
                    .line_height(EMOTE_LINE)
                    .text_color(scheme.ink_muted)
                    .child(
                        div()
                            .debug_selector(move || format!("text {words}"))
                            .child(Selectable::new(key, self.line).selection_color(scheme.selection)),
                    ),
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

/// What a notice says.
enum Notice {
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
    notice: Notice,
    /// Where it sits.
    place: Place,
}

impl LoadNotice {
    /// The loading loaf, centred in the pane it fills.
    pub fn loading(id: impl Into<ElementId>) -> Self {
        Self {
            id: id.into(),
            notice: Notice::Loading(None),
            place: Place::Pane,
        }
    }

    /// A small loading loaf with `label` to its right, centred above the
    /// oldest message.
    pub fn loading_older(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            notice: Notice::Loading(Some(label.into())),
            place: Place::AboveOldest,
        }
    }

    /// An alert icon and `sentence`, centred in the pane it fills.
    pub fn failed(id: impl Into<ElementId>, sentence: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            notice: Notice::Failed(sentence.into()),
            place: Place::Pane,
        }
    }

    /// An alert icon and `sentence`, centred above the oldest message.
    pub fn failed_older(id: impl Into<ElementId>, sentence: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            notice: Notice::Failed(sentence.into()),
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
            Notice::Loading(None) => frame.child(LoadingLoaf::new(self.id)),
            Notice::Loading(Some(label)) => frame
                .child(LoadingLoaf::new(self.id).small())
                .child(Text::new(style, label).tone(Tone::Muted)),
            Notice::Failed(sentence) => frame
                .child(
                    div()
                        .flex_none()
                        .child(Icon::new(IconName::CircleAlert).size(ICON_SM).text_color(scheme.danger)),
                )
                .child(
                    div()
                        .min_w_0()
                        .child(SelectableText::new(self.id, style, sentence).tone(Tone::Body)),
                ),
        }
    }
}

#[cfg(test)]
mod unit_tests {
    use alloc::rc::Rc;
    use core::cell::Cell;

    use gpui::{
        Context, IntoElement, Modifiers, MouseButton, Render, TestAppContext, Window, WindowAppearance, div, point, px,
    };
    use gpui_base::{TextSelection, TextSelectionLayer};

    use super::*;
    use crate::test_support::themed_window;

    /// A word no line can hold.
    fn long_word() -> SharedString {
        "a".repeat(400).into()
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
                        "@mika:loaf.moe",
                        "Mika",
                        "9:12 AM",
                        MessageBody::Text("morning".into()),
                    ))
                    .child(MessageRow::continued("next", MessageBody::Text("anyone up?".into())))
                    .child(EmoteRow::new("emote", "Mika waves"))
                    .child(MessageRow::lead(
                        "long lead",
                        "@mika:loaf.moe",
                        "Mika",
                        "9:13 AM",
                        MessageBody::Text(long_word()),
                    ))
                    .child(MessageRow::continued("long", MessageBody::Text(long_word())))
                    .child(MessageRow::continued("raw", MessageBody::RawJson(long_word()))),
            )
        }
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
        for wrapped in ["message-text long lead", "message-text long", "message-text raw"] {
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
                    "@mika:loaf.moe",
                    "Mika",
                    "9:12 AM",
                    MessageBody::Text("morning".into()),
                ))
                .child(MessageRow::continued("next", MessageBody::Text("anyone up?".into())))
                .child(EmoteRow::new("emote", "Mika waves"))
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
