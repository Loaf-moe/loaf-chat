//! The design system's source view: a message's event as JSON over the
//! whole window, on a dimmed backdrop, coloured as code, each part with a
//! button that copies it.

use alloc::rc::Rc;
use core::ops::Range;

use gpui::{
    AnchoredPositionMode, App, ClipboardItem, FocusHandle, HighlightStyle, InteractiveElement as _, IntoElement,
    KeyDownEvent, ParentElement as _, RenderOnce, SharedString, StatefulInteractiveElement as _, Styled as _, Window,
    anchored, deferred, div, point, px,
};
use gpui_component::ActiveTheme as _;

use crate::messages;
use crate::ui::heading::Heading;
use crate::ui::icon::IconName;
use crate::ui::icon_button::IconButton;
use crate::ui::json::{JsonToken, tokens};
use crate::ui::selectable_text::SelectableText;
use crate::ui::text::{Text, TextStyle, Tone};
use crate::ui::theme::{RADIUS_XL, SPACE_2, SPACE_3, SPACE_4, SPACE_8, Scheme};

/// How much of the backdrop's ink shows.
const BACKDROP: f32 = 0.88;
/// How wide the panel is at most.
const WIDTH: f32 = 760.0;

/// What closing runs.
type OnClose = Rc<dyn Fn(&mut Window, &mut App)>;

/// What a source view shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SourceState {
    /// The source is on its way.
    Loading,
    /// The event's JSON, and its latest edit's when it was edited.
    Shown {
        /// The event.
        original: SharedString,
        /// Its latest edit.
        latest_edit: Option<SharedString>,
    },
    /// It couldn't be shown, for this reason.
    Failed(SharedString),
}

/// A message's source shown over the window.
#[derive(IntoElement)]
pub struct SourceView {
    /// What names it: the message's id.
    id: SharedString,
    /// What it shows.
    state: SourceState,
    /// Takes Escape while it shows.
    focus: FocusHandle,
    /// What Escape, the close button or a click on the backdrop runs.
    on_close: OnClose,
}

impl SourceView {
    /// The source of message `id`, showing `state`; `focus` takes Escape,
    /// which runs `on_close`, as the close button and a click on the
    /// backdrop do.
    pub fn new(
        id: impl Into<SharedString>,
        state: SourceState,
        focus: FocusHandle,
        on_close: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            id: id.into(),
            state,
            focus,
            on_close: Rc::new(on_close),
        }
    }
}

/// A part of a source: the event, or its latest edit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Part {
    /// The event.
    Event,
    /// Its latest edit.
    LatestEdit,
}

impl Part {
    /// What heads it.
    const fn title(self) -> &'static str {
        match self {
            Self::Event => messages::EVENT_SOURCE,
            Self::LatestEdit => messages::LATEST_EDIT,
        }
    }

    /// What its copy button does.
    const fn copy(self) -> &'static str {
        match self {
            Self::Event => messages::COPY_SOURCE,
            Self::LatestEdit => messages::COPY_EDIT,
        }
    }
}

/// How `json`'s parts are coloured, in the theme's colours for code.
fn coloured(json: &str, cx: &App) -> Vec<(Range<usize>, HighlightStyle)> {
    let syntax = &cx.theme().highlight_theme;
    tokens(json)
        .into_iter()
        .filter_map(|(range, token)| {
            let name = match token {
                JsonToken::Key => "property",
                JsonToken::String => "string",
                JsonToken::Number => "number",
                JsonToken::Literal => "boolean",
                JsonToken::Punctuation => "punctuation",
            };
            syntax.style(name).map(|style| (range, style))
        })
        .collect()
}

/// The button that copies `json`, the `part` of message `id`'s source,
/// which says so once it has.
fn copy_button(id: &SharedString, part: Part, json: &SharedString, window: &mut Window, cx: &mut App) -> IconButton {
    let copied = window.use_keyed_state(format!("source {id} {part:?} copied"), cx, |_, _| false);
    let (icon, label) = if *copied.read(cx) {
        (IconName::Check, messages::COPIED)
    } else {
        (IconName::Copy, part.copy())
    };
    let copying = json.clone();
    IconButton::new(format!("source {id} {part:?} copy"), icon, label).on_click(move |_, _, cx| {
        cx.write_to_clipboard(ClipboardItem::new_string(copying.to_string()));
        copied.update(cx, |copied, cx| {
            *copied = true;
            cx.notify();
        });
    })
}

/// `part`'s title, with `buttons` at its end.
fn heading_row(part: Part, buttons: Vec<IconButton>) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .gap(SPACE_2)
        .child(div().flex_1().child(Heading::new(TextStyle::TitleSm, part.title())))
        .children(buttons)
}

/// `json`, the `part` of message `id`'s source, selectable and coloured.
fn code(id: &SharedString, part: Part, json: SharedString, cx: &App) -> impl IntoElement {
    let highlights = coloured(&json, cx);
    SelectableText::new(
        SharedString::from(format!("source {id} {part:?}")),
        TextStyle::Code,
        json,
    )
    .highlights(highlights)
}

impl RenderOnce for SourceView {
    #[expect(clippy::arithmetic_side_effects, reason = "the window less its margins")]
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let scheme = *cx.global::<Scheme>();
        let viewport = window.viewport_size();
        let (on_key, on_click, on_button) = (Rc::clone(&self.on_close), Rc::clone(&self.on_close), self.on_close);
        let id = self.id.clone();
        let close = IconButton::new(format!("source {} close", self.id), IconName::Close, messages::CLOSE)
            .on_click(move |_, window, cx| on_button(window, cx));
        // The heading and its buttons stay put while the JSON scrolls.
        let (header, body) = match self.state {
            SourceState::Loading => (
                heading_row(Part::Event, vec![close]),
                Text::new(TextStyle::Body, messages::SOURCE_LOADING)
                    .tone(Tone::Muted)
                    .into_any_element(),
            ),
            SourceState::Failed(why) => (
                heading_row(Part::Event, vec![close]),
                Text::new(TextStyle::Body, why).tone(Tone::Muted).into_any_element(),
            ),
            SourceState::Shown { original, latest_edit } => {
                let copy = copy_button(&self.id, Part::Event, &original, window, cx);
                let edit = latest_edit.map(|edit| {
                    let copy = copy_button(&self.id, Part::LatestEdit, &edit, window, cx);
                    div()
                        .flex()
                        .flex_col()
                        .gap(SPACE_3)
                        .child(heading_row(Part::LatestEdit, vec![copy]))
                        .child(code(&self.id, Part::LatestEdit, edit, cx))
                });
                let body = div()
                    .flex()
                    .flex_col()
                    .gap(SPACE_8)
                    .child(code(&self.id, Part::Event, original, cx))
                    .children(edit)
                    .into_any_element();
                (heading_row(Part::Event, vec![copy, close]), body)
            }
        };
        deferred(
            anchored()
                .position_mode(AnchoredPositionMode::Window)
                .position(point(px(0.0), px(0.0)))
                .child(
                    div()
                        .id(format!("source view {}", self.id))
                        .debug_selector(move || format!("source {id}"))
                        .track_focus(&self.focus)
                        .on_key_down(move |event: &KeyDownEvent, window, cx| {
                            if event.keystroke.key == "escape" {
                                on_key(window, cx);
                            }
                        })
                        .occlude()
                        .w(viewport.width)
                        .h(viewport.height)
                        .bg(scheme.surface_ink.opacity(BACKDROP))
                        .flex()
                        .items_center()
                        .justify_center()
                        .on_click(move |_, window, cx| on_click(window, cx))
                        // A click on the panel isn't one on the backdrop.
                        .child(
                            div()
                                .occlude()
                                .w(px(WIDTH))
                                .max_w(viewport.width - SPACE_8 * 2.0)
                                .max_h(viewport.height - SPACE_8 * 2.0)
                                .flex()
                                .flex_col()
                                .gap(SPACE_3)
                                .p(SPACE_4)
                                .rounded(RADIUS_XL)
                                .bg(scheme.surface)
                                .child(header)
                                .child(
                                    div()
                                        .id(format!("source panel {}", self.id))
                                        .flex_1()
                                        .min_h_0()
                                        .overflow_y_scroll()
                                        .child(body),
                                ),
                        ),
                ),
        )
        .with_priority(1)
    }
}
