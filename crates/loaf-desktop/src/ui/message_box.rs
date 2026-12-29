//! The design system's Message box: where a person types a message, under
//! the messages of the open room. One line tall at rest, it grows with
//! its lines to eight and then scrolls inside itself. Text editing is
//! gpui-component's. Over it, a Menu of suggestions can show, which the
//! up and down keys move through while the cursor stays in the box.
//! Over it too, while a reply is written, a bar names whom it replies
//! to, whether they are mentioned, and cancels the reply.

use alloc::rc::Rc;

use gpui::{
    App, Context, Div, Entity, Focusable as _, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    Pixels, RenderOnce, SharedString, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::input::{Enter, Escape, IndentInline, MoveDown, MoveUp, Textarea, TextareaState};
use gpui_component::{Colorize as _, Sizable as _, Size as EditorSize};

use crate::messages::{self, SEND};
use crate::ui::icon::IconName;
use crate::ui::icon_button::{IconButton, IconVariant, Size};
use crate::ui::input::{EDITOR_PAD, EDITOR_SIZE, FieldFocus, Validity, field_error};
use crate::ui::menu::Menu;
use crate::ui::text::TextStyle;
use crate::ui::theme::{CONTROL_MD, LINE_CONTROL, LINE_HAIRLINE, RADIUS_LG, SPACE_1, SPACE_2, Scheme};

/// How many lines the box grows to before its text scrolls.
const MAX_LINES: usize = 8;
/// The box's corner: half its one-line height, kept as it grows.
const CORNER: Pixels = px(20.0);
/// The space left of the text.
const PAD_LEFT: Pixels = px(18.0);
/// The space between the box's edge and the send button: what centres a
/// `control-sm` button in a `control-md` box, less the edge.
const PAD: Pixels = px(2.5);

/// The height of a line of typed text: `body`'s.
const LINE: Pixels = TextStyle::Body.face().line_height;
/// The space above and below the typed text which, with the 2px the
/// editor adds itself, makes one line as tall as the send button.
const TEXT_PAD: Pixels = px(3.0);

/// How wide the suggestions are.
const SUGGESTIONS_WIDTH: Pixels = px(288.0);

/// What pressing send runs.
type OnSend = Rc<dyn Fn(&mut Window, &mut App)>;

/// What a click on the reply bar runs.
type OnBar = Rc<dyn Fn(&mut Window, &mut App)>;

/// What a key or click in the suggestions runs.
type OnSuggestion = Rc<dyn Fn(Suggestion, &mut Window, &mut App)>;

/// What was asked of the suggestions over the box.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Suggestion {
    /// The up key: highlight the row above.
    Up,
    /// The down key: highlight the row below.
    Down,
    /// Enter, Tab or a click: take the row at this place.
    Pick(usize),
    /// Escape: put the suggestions away.
    Close,
}

/// The rows suggested over the box, one highlighted.
struct Suggestions {
    /// Each row's words.
    rows: Vec<SharedString>,
    /// The row the up and down keys are at.
    highlighted: usize,
    /// What the keys and clicks run.
    on_suggestion: OnSuggestion,
}

/// The bar over the box while a reply is written: whom it replies to,
/// whether it mentions them, and a way out.
pub struct ReplyBar {
    /// The name of the person replied to.
    name: SharedString,
    /// Whether the reply mentions them, and what flips it; `None` when it
    /// can't, as for the account's own message.
    ping: Option<(bool, OnBar)>,
    /// What cancelling the reply runs: the close button, or Escape in
    /// the box while no suggestions show.
    on_cancel: OnBar,
}

impl ReplyBar {
    /// The bar of a reply to `name`, cancelled by `on_cancel`.
    #[must_use]
    pub fn new(name: impl Into<SharedString>, on_cancel: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        Self {
            name: name.into(),
            ping: None,
            on_cancel: Rc::new(on_cancel),
        }
    }

    /// Shows whether the reply mentions the person, `on` or not, flipped
    /// by `on_ping`.
    #[must_use]
    pub fn ping(mut self, on: bool, on_ping: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.ping = Some((on, Rc::new(on_ping)));
        self
    }
}

/// The box a message is typed in, over a text state the view owns.
#[derive(IntoElement)]
pub struct MessageBox {
    /// The text, cursor and focus.
    state: Entity<TextareaState>,
    /// Why the message couldn't be queued, if it couldn't.
    error: Option<SharedString>,
    /// What the send button runs.
    on_send: Option<OnSend>,
    /// The rows suggested over it, when any are.
    suggestions: Option<Suggestions>,
    /// The reply being written, when one is.
    replying: Option<ReplyBar>,
}

impl MessageBox {
    /// The text state of a box whose placeholder reads `placeholder`.
    /// Enter is left to the box, which sends, as it does with Cmd or
    /// Ctrl held; Shift+Enter adds a line.
    pub fn state(
        placeholder: impl Into<SharedString>,
        window: &mut Window,
        cx: &mut Context<TextareaState>,
    ) -> TextareaState {
        TextareaState::new(window, cx)
            .auto_grow(1, MAX_LINES)
            .submit_on_enter(true)
            .placeholder(placeholder)
    }

    /// The box over `state`.
    #[must_use]
    pub fn new(state: &Entity<TextareaState>) -> Self {
        Self {
            state: state.clone(),
            error: None,
            on_send: None,
            suggestions: None,
            replying: None,
        }
    }

    /// Shows `rows` over the box, the one at `highlighted` highlighted.
    /// While they show, up and down, Enter and Tab, and Escape go to
    /// `on_suggestion` rather than to the text, as does a click on a row.
    /// No rows show nothing.
    #[must_use]
    pub fn suggestions(
        mut self,
        rows: Vec<SharedString>,
        highlighted: usize,
        on_suggestion: impl Fn(Suggestion, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.suggestions = (!rows.is_empty()).then(|| Suggestions {
            rows,
            highlighted,
            on_suggestion: Rc::new(on_suggestion),
        });
        self
    }

    /// Shows `bar` over the box, as the message is a reply.
    #[must_use]
    pub fn replying(mut self, bar: Option<ReplyBar>) -> Self {
        self.replying = bar;
        self
    }

    /// Shows `error` under the box and edges the box in `danger`.
    #[must_use]
    pub fn error(mut self, error: Option<SharedString>) -> Self {
        self.error = error;
        self
    }

    /// Runs `handler` when Enter or the send button is pressed with text
    /// in the box. The button is disabled while the box is empty, and in
    /// a box with no handler.
    #[must_use]
    pub fn on_send(mut self, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_send = Some(Rc::new(handler));
        self
    }
}

impl RenderOnce for MessageBox {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let scheme = *cx.global::<Scheme>();
        let state = self.state.read(cx);
        let focused = state.focus_handle(cx).is_focused(window);
        let value = state.value();
        let validity = Validity::of(self.error.as_ref());
        let focus = FieldFocus::new(self.state.entity_id(), focused, validity, window, cx);
        let edge = focus.edge();
        let glow = focus
            .glow(CORNER)
            .map(|glow| glow.debug_selector(|| "message box glow".into()));

        let mut send = IconButton::new("send", IconName::Send, SEND)
            .variant(IconVariant::Accent)
            .size(Size::Sm)
            .disabled(value.is_empty() || self.on_send.is_none());
        if let Some(on_send) = self.on_send.clone() {
            send = send.on_click(move |_, window, cx| on_send(window, cx));
        }
        let (on_enter, typed) = (self.on_send, self.state.clone());
        let below = self
            .error
            .map(|error| field_error(self.state.entity_id(), error, &scheme));
        let keys = self
            .suggestions
            .as_ref()
            .map(|shown| (Rc::clone(&shown.on_suggestion), shown.highlighted));
        let over = self.suggestions.map(|shown| draw_suggestions(shown, &scheme));
        let cancel = self
            .replying
            .as_ref()
            .filter(|_| keys.is_none())
            .map(|bar| Rc::clone(&bar.on_cancel));
        let bar = self.replying.map(|bar| draw_reply_bar(bar, &scheme));

        div()
            .w_full()
            .relative()
            .flex()
            .flex_col()
            .gap(SPACE_2)
            .children(over)
            .children(bar)
            .child(
                TextStyle::Body
                    .apply(div())
                    .debug_selector(|| "message box".into())
                    .when_some(keys, |field, (on, highlighted)| capture_keys(field, &on, highlighted))
                    .when_some(cancel, |field, cancel| {
                        field.capture_action(move |_: &Escape, window, cx| {
                            cancel(window, cx);
                            cx.stop_propagation();
                        })
                    })
                    // The editor hands on an Enter that adds no line.
                    .on_action(move |_: &Enter, window, cx| {
                        if let Some(on_enter) = &on_enter
                            && !typed.read(cx).value().is_empty()
                        {
                            on_enter(window, cx);
                        }
                    })
                    .relative()
                    .flex()
                    .items_end()
                    .gap(SPACE_2)
                    .min_h(CONTROL_MD)
                    .p(PAD)
                    .pl(PAD_LEFT)
                    .rounded(CORNER)
                    .bg(scheme.surface)
                    .border(LINE_CONTROL)
                    .border_color(edge)
                    .shadow(vec![scheme.shadow_inset.into()])
                    .text_color(scheme.ink)
                    .children(glow)
                    .child(
                        div()
                            .debug_selector(move || format!("message box: {value}"))
                            .absolute()
                            .inset_0(),
                    )
                    .child(
                        div()
                            .debug_selector(move || format!("message box edge {}", edge.to_hex()))
                            .absolute()
                            .inset_0(),
                    )
                    .child(
                        div().flex_1().min_w_0().mx(-EDITOR_PAD).child(
                            Textarea::new(&self.state)
                                .appearance(false)
                                .with_size(EditorSize::Size(px(EDITOR_SIZE)))
                                .line_height(LINE)
                                .py(TEXT_PAD),
                        ),
                    )
                    .child(send),
            )
            .children(below)
    }
}

/// `field` with up and down, Enter and Tab, and Escape going to `on` as
/// asks of suggestions whose row at `highlighted` is highlighted, never
/// reaching the text.
fn capture_keys(field: Div, on: &OnSuggestion, highlighted: usize) -> Div {
    let key = |asked: Suggestion| {
        let on = Rc::clone(on);
        move |window: &mut Window, cx: &mut App| {
            on(asked, window, cx);
            cx.stop_propagation();
        }
    };
    let (up, down, enter, tab, escape) = (
        key(Suggestion::Up),
        key(Suggestion::Down),
        key(Suggestion::Pick(highlighted)),
        key(Suggestion::Pick(highlighted)),
        key(Suggestion::Close),
    );
    field
        .capture_action(move |_: &MoveUp, window, cx| up(window, cx))
        .capture_action(move |_: &MoveDown, window, cx| down(window, cx))
        .capture_action(move |_: &Enter, window, cx| enter(window, cx))
        .capture_action(move |_: &IndentInline, window, cx| tab(window, cx))
        .capture_action(move |_: &Escape, window, cx| escape(window, cx))
}

/// The reply bar: "Replying to" and the name on the left, in line with
/// the typed text, the mention switch and the close button on the right.
fn draw_reply_bar(bar: ReplyBar, scheme: &Scheme) -> impl IntoElement {
    let name = bar.name.clone();
    let ping = bar.ping.map(|(on, on_ping)| {
        let words = if on { messages::PING_ON } else { messages::PING_OFF };
        TextStyle::Label
            .apply(div())
            .id("reply ping")
            .debug_selector(move || format!("reply ping {words}"))
            .cursor_pointer()
            .text_color(if on { scheme.accent } else { scheme.ink_muted })
            .on_click(move |_, window, cx| on_ping(window, cx))
            .child(words)
    });
    let on_cancel = bar.on_cancel;
    div()
        .debug_selector(move || format!("reply bar {name}"))
        .flex()
        .items_center()
        .gap(SPACE_2)
        .pl(PAD_LEFT)
        .pr(PAD)
        .child(
            TextStyle::BodySm
                .apply(div())
                .flex_1()
                .min_w_0()
                .truncate()
                .text_color(scheme.ink_muted)
                .child(messages::REPLYING_TO)
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(scheme.ink)
                        .child(bar.name),
                ),
        )
        .children(ping)
        .child(
            IconButton::new("cancel reply", IconName::Close, messages::CANCEL_REPLY)
                .size(Size::Sm)
                .on_click(move |_, window, cx| on_cancel(window, cx)),
        )
}

/// The suggestions as a Menu on a menu's ground, `space-1` over the box's
/// left edge.
fn draw_suggestions(shown: Suggestions, scheme: &Scheme) -> impl IntoElement {
    let on = shown.on_suggestion;
    div()
        .debug_selector(|| "message box suggestions".into())
        .absolute()
        .bottom_full()
        .left_0()
        .mb(SPACE_1)
        .w(SUGGESTIONS_WIDTH)
        .bg(scheme.surface)
        .border(LINE_HAIRLINE)
        .border_color(scheme.border)
        .shadow(vec![scheme.shadow_md.into()])
        .rounded(RADIUS_LG)
        .p(SPACE_1)
        .child(
            Menu::new("suggestions", shown.rows, None)
                .highlighted(Some(shown.highlighted))
                .on_pick(move |place, window, cx| on(Suggestion::Pick(place), window, cx)),
        )
}

#[cfg(test)]
#[expect(clippy::arithmetic_side_effects, reason = "pixel lengths in a small box")]
mod unit_tests {
    use alloc::rc::Rc;
    use core::cell::Cell;

    use gpui::{
        AppContext as _, Context, Entity, IntoElement, Modifiers, Render, TestAppContext, VisualTestContext, Window,
        WindowAppearance, div,
    };

    use super::*;
    use crate::test_support::themed_window;
    use crate::ui::theme::{CONTROL_SM, Theme};

    /// A box 480 wide, counting its sends, with `error` under it.
    struct Boxed {
        state: Entity<TextareaState>,
        sends: Rc<Cell<u32>>,
        error: Option<SharedString>,
    }

    impl Render for Boxed {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            let sends = Rc::clone(&self.sends);
            div().w(px(480.0)).child(
                MessageBox::new(&self.state)
                    .error(self.error.clone())
                    .on_send(move |_, _| sends.set(sends.get().saturating_add(1))),
            )
        }
    }

    /// Opens the box in light, with reduced motion so edges land at once.
    fn open<'app>(
        cx: &'app mut TestAppContext,
        error: Option<&str>,
    ) -> (Entity<Boxed>, Rc<Cell<u32>>, &'app mut VisualTestContext) {
        cx.update(|cx| cx.set_reduce_motion(true));
        let sends = Rc::new(Cell::new(0));
        let counted = Rc::clone(&sends);
        let error = error.map(SharedString::from);
        let (boxed, cx) = themed_window(cx, WindowAppearance::Light, move |window, cx| Boxed {
            state: cx.new(|cx| MessageBox::state("write to #general", window, cx)),
            sends: counted,
            error,
        });
        cx.run_until_parked();
        (boxed, sends, cx)
    }

    /// Puts `text` in the box, with the cursor after it.
    fn fill(boxed: &Entity<Boxed>, text: &str, cx: &mut VisualTestContext) {
        let text = text.to_owned();
        cx.update(|window, cx| {
            let state = boxed.read(cx).state.clone();
            state.update(cx, |state, cx| {
                state.set_value("", window, cx);
                state.insert(text, window, cx);
            });
        });
        cx.run_until_parked();
    }

    /// Puts the cursor in the box.
    fn focus(boxed: &Entity<Boxed>, cx: &mut VisualTestContext) {
        cx.update(|window, cx| {
            let state = boxed.read(cx).state.clone();
            state.update(cx, |state, cx| state.focus(window, cx));
        });
        cx.run_until_parked();
    }

    /// Clicks the send button.
    fn press_send(cx: &mut VisualTestContext) {
        let send = cx.debug_bounds("icon-button Send").unwrap().center();
        cx.simulate_click(send, Modifiers::none());
        cx.run_until_parked();
    }

    #[gpui::test]
    fn send_does_nothing_while_the_box_is_empty(cx: &mut TestAppContext) {
        let (_, sends, cx) = open(cx, None);
        press_send(cx);
        assert_eq!(sends.get(), 0);
    }

    #[gpui::test]
    fn send_runs_once_text_is_in_the_box(cx: &mut TestAppContext) {
        let (boxed, sends, cx) = open(cx, None);
        fill(&boxed, " ", cx);
        press_send(cx);
        assert_eq!(sends.get(), 1);
    }

    #[gpui::test]
    fn enter_sends_and_adds_no_line(cx: &mut TestAppContext) {
        let (boxed, sends, cx) = open(cx, None);
        fill(&boxed, "hello", cx);
        focus(&boxed, cx);

        cx.simulate_keystrokes("enter");

        assert_eq!(sends.get(), 1);
        assert_eq!(boxed.read_with(cx, |boxed, cx| boxed.state.read(cx).value()), "hello");
    }

    #[gpui::test]
    fn enter_with_the_secondary_key_sends(cx: &mut TestAppContext) {
        let (boxed, sends, cx) = open(cx, None);
        fill(&boxed, "hello", cx);
        focus(&boxed, cx);

        cx.simulate_keystrokes("secondary-enter");

        assert_eq!(sends.get(), 1);
        assert_eq!(boxed.read_with(cx, |boxed, cx| boxed.state.read(cx).value()), "hello");
    }

    #[gpui::test]
    fn focus_puts_a_glow_around_the_box_touching_its_edge(cx: &mut TestAppContext) {
        let (boxed, _, cx) = open(cx, None);
        assert!(cx.debug_bounds("message box glow").is_none());

        focus(&boxed, cx);

        let field = cx.debug_bounds("message box").unwrap();
        let glow = cx.debug_bounds("message box glow").unwrap();
        assert_eq!(field.left() - glow.left(), px(3.0), "{field:?} {glow:?}");
        assert_eq!(glow.bottom() - field.bottom(), px(3.0), "{field:?} {glow:?}");
    }

    #[gpui::test]
    fn shift_enter_adds_a_line_and_sends_nothing(cx: &mut TestAppContext) {
        let (boxed, sends, cx) = open(cx, None);
        fill(&boxed, "hello", cx);
        focus(&boxed, cx);

        cx.simulate_keystrokes("shift-enter");

        assert_eq!(sends.get(), 0);
        assert_eq!(boxed.read_with(cx, |boxed, cx| boxed.state.read(cx).value()), "hello\n");
    }

    #[gpui::test]
    fn enter_in_an_empty_box_sends_nothing(cx: &mut TestAppContext) {
        let (boxed, sends, cx) = open(cx, None);
        focus(&boxed, cx);

        cx.simulate_keystrokes("enter");

        assert_eq!(sends.get(), 0);
        assert_eq!(boxed.read_with(cx, |boxed, cx| boxed.state.read(cx).value()), "");
    }

    #[gpui::test]
    fn an_empty_box_is_one_control_tall_with_send_inside_it(cx: &mut TestAppContext) {
        let (_, _, cx) = open(cx, None);
        let field = cx.debug_bounds("message box").unwrap();
        let send = cx.debug_bounds("icon-button Send").unwrap();
        assert_eq!(field.size.height, CONTROL_MD, "{field:?}");
        assert_eq!(send.size.height, CONTROL_SM, "{send:?}");
        assert_eq!(
            field.bottom() - send.bottom(),
            send.top() - field.top(),
            "{field:?} {send:?}"
        );
        assert_eq!(
            field.right() - send.right(),
            field.bottom() - send.bottom(),
            "{field:?} {send:?}"
        );
    }

    #[gpui::test]
    fn the_box_grows_with_its_lines_and_send_stays_at_the_bottom(cx: &mut TestAppContext) {
        let (boxed, _, cx) = open(cx, None);
        let one_line = cx.debug_bounds("message box").unwrap();
        let gap = one_line.bottom() - cx.debug_bounds("icon-button Send").unwrap().bottom();

        fill(&boxed, "one\ntwo\nthree", cx);

        let grown = cx.debug_bounds("message box").unwrap();
        let send = cx.debug_bounds("icon-button Send").unwrap();
        assert_eq!(grown.size.height, one_line.size.height + LINE * 2.0, "{grown:?}");
        assert_eq!(grown.bottom() - send.bottom(), gap, "{grown:?} {send:?}");
    }

    #[gpui::test]
    fn the_box_stops_growing_at_eight_lines(cx: &mut TestAppContext) {
        let (boxed, _, cx) = open(cx, None);
        fill(&boxed, "line\n".repeat(7).trim_end(), cx);
        let seven = cx.debug_bounds("message box").unwrap().size.height;
        fill(&boxed, &"line\n".repeat(7), cx);
        let eight = cx.debug_bounds("message box").unwrap().size.height;

        fill(&boxed, &"line\n".repeat(20), cx);

        let many = cx.debug_bounds("message box").unwrap().size.height;
        assert!(seven < eight, "{seven:?} {eight:?}");
        assert_eq!(many, eight);
    }

    #[gpui::test]
    fn an_error_shows_under_the_box_and_turns_its_edge(cx: &mut TestAppContext) {
        let (_, _, cx) = open(cx, Some("Couldn't send: database is locked."));
        let field = cx.debug_bounds("message box").unwrap();
        let error = cx.debug_bounds("error: Couldn't send: database is locked.").unwrap();
        assert!(error.top() >= field.bottom(), "{field:?} {error:?}");
        let danger = Theme::matcha().light.danger.to_hex();
        let edge: &'static str = Box::leak(format!("message box edge {danger}").into_boxed_str());
        assert!(cx.debug_bounds(edge).is_some());
    }

    /// A box writing a reply to Mika, counting what its bar asks.
    struct Replying {
        state: Entity<TextareaState>,
        ping: Option<bool>,
        suggesting: bool,
        pings: Rc<Cell<u32>>,
        cancels: Rc<Cell<u32>>,
        closes: Rc<Cell<u32>>,
    }

    impl Render for Replying {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            let (pings, cancels, closes) = (
                Rc::clone(&self.pings),
                Rc::clone(&self.cancels),
                Rc::clone(&self.closes),
            );
            let mut bar = ReplyBar::new("Mika", move |_, _| cancels.set(cancels.get() + 1));
            if let Some(on) = self.ping {
                bar = bar.ping(on, move |_, _| pings.set(pings.get() + 1));
            }
            let rows = if self.suggesting {
                vec!["Mika".into()]
            } else {
                Vec::new()
            };
            div()
                .w(px(480.0))
                .child(
                    MessageBox::new(&self.state)
                        .replying(Some(bar))
                        .suggestions(rows, 0, move |asked, _, _| {
                            if asked == Suggestion::Close {
                                closes.set(closes.get() + 1);
                            }
                        }),
                )
        }
    }

    /// Opens a box replying to Mika, its bar showing `ping`.
    fn replying(
        cx: &mut TestAppContext,
        ping: Option<bool>,
        suggesting: bool,
    ) -> (Entity<Replying>, &mut VisualTestContext) {
        cx.update(|cx| cx.set_reduce_motion(true));
        let (view, cx) = themed_window(cx, WindowAppearance::Light, move |window, cx| Replying {
            state: cx.new(|cx| MessageBox::state("write to #general", window, cx)),
            ping,
            suggesting,
            pings: Rc::new(Cell::new(0)),
            cancels: Rc::new(Cell::new(0)),
            closes: Rc::new(Cell::new(0)),
        });
        cx.update(|window, cx| {
            let state = view.read(cx).state.clone();
            state.update(cx, |state, cx| state.focus(window, cx));
        });
        cx.run_until_parked();
        (view, cx)
    }

    /// How many times the bar asked to flip the mention, to cancel, and
    /// the suggestions to close.
    fn asked(view: &Entity<Replying>, cx: &mut VisualTestContext) -> (u32, u32, u32) {
        view.read_with(cx, |view, _| (view.pings.get(), view.cancels.get(), view.closes.get()))
    }

    #[gpui::test]
    fn a_reply_bar_names_whom_it_replies_to_over_the_box(cx: &mut TestAppContext) {
        let (_, cx) = replying(cx, None, false);
        let bar = cx.debug_bounds("reply bar Mika").unwrap();
        let field = cx.debug_bounds("message box").unwrap();
        assert!(bar.bottom() <= field.top(), "{bar:?} {field:?}");
    }

    #[gpui::test]
    fn a_reply_bar_shows_whether_it_mentions_and_flips_it(cx: &mut TestAppContext) {
        let (view, cx) = replying(cx, Some(true), false);
        assert!(cx.debug_bounds("reply ping @ OFF").is_none());
        let ping = cx.debug_bounds("reply ping @ ON").unwrap().center();

        cx.simulate_click(ping, Modifiers::none());

        assert_eq!(asked(&view, cx), (1, 0, 0));
    }

    #[gpui::test]
    fn a_reply_bar_shows_a_mention_off(cx: &mut TestAppContext) {
        let (_, cx) = replying(cx, Some(false), false);
        assert!(cx.debug_bounds("reply ping @ OFF").is_some());
    }

    #[gpui::test]
    fn a_reply_that_cant_mention_shows_no_switch(cx: &mut TestAppContext) {
        let (_, cx) = replying(cx, None, false);
        assert!(cx.debug_bounds("reply ping @ ON").is_none());
        assert!(cx.debug_bounds("reply ping @ OFF").is_none());
    }

    #[gpui::test]
    fn the_close_button_cancels_a_reply(cx: &mut TestAppContext) {
        let (view, cx) = replying(cx, Some(true), false);
        let close = cx.debug_bounds("icon-button Cancel reply").unwrap().center();

        cx.simulate_click(close, Modifiers::none());

        assert_eq!(asked(&view, cx), (0, 1, 0));
    }

    #[gpui::test]
    fn escape_in_the_box_cancels_a_reply(cx: &mut TestAppContext) {
        let (view, cx) = replying(cx, Some(true), false);
        cx.simulate_keystrokes("escape");
        assert_eq!(asked(&view, cx), (0, 1, 0));
    }

    #[gpui::test]
    fn escape_puts_suggestions_away_before_cancelling_a_reply(cx: &mut TestAppContext) {
        let (view, cx) = replying(cx, Some(true), true);
        cx.simulate_keystrokes("escape");
        assert_eq!(asked(&view, cx), (0, 0, 1));
    }
}
