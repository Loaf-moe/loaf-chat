//! The design system's Input: a labelled single-line field, with a hint or
//! an error below. Text editing is gpui-component's.

use std::time::Instant;

use crate::ui::icon::IconName;
use gpui::{
    App, Div, Entity, EntityId, Focusable as _, Hsla, InteractiveElement as _, IntoElement, ParentElement as _, Pixels,
    RenderOnce, SharedString, Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::input::{Input as Editor, InputState};
use gpui_component::{Colorize as _, Icon, Sizable as _, Size as EditorSize};

use crate::ui::alert_line::alert_line;
pub use crate::ui::button::Size;
use crate::ui::motion::{Curve, DURATION_QUICK, Timing, Transition, mix};
use crate::ui::text::{Text, TextStyle, Tone};
use crate::ui::theme::{ICON_SM, LINE_CONTROL, OPACITY_DISABLED, RADIUS_LG, SPACE_1, SPACE_2, SPACE_3, Scheme};

/// gpui-component's own padding each side of a single-line input at
/// [`EDITOR_SIZE`]; the editor is pulled out by it so typed text starts
/// `space-3` inside the edge, where the field box puts it.
pub(crate) const EDITOR_PAD: Pixels = px(8.0);
/// The editor's size: gpui-component sets its text at 0.875 of it, which
/// makes `body`'s 15px.
pub(crate) const EDITOR_SIZE: f32 = 17.142_857;

/// A labelled field over an input state the view owns.
#[derive(IntoElement)]
pub struct Input {
    /// The label above it, always shown; tests find the field by it.
    label: SharedString,
    /// The text, cursor and focus.
    state: Entity<InputState>,
    /// The quiet line below, if any.
    hint: Option<SharedString>,
    /// What went wrong, if anything; it replaces the hint.
    error: Option<SharedString>,
    /// The icon at the start of the field, if any.
    icon: Option<IconName>,
    /// How tall it is.
    size: Size,
    /// Faded, and ignoring typing.
    disabled: bool,
}

impl Input {
    /// The field labelled `label` over `state`.
    #[must_use]
    pub fn new(label: impl Into<SharedString>, state: &Entity<InputState>) -> Self {
        Self {
            label: label.into(),
            state: state.clone(),
            hint: None,
            error: None,
            icon: None,
            size: Size::Md,
            disabled: false,
        }
    }

    /// Shows `hint` below the field, unless there is an error.
    #[must_use]
    pub fn hint(mut self, hint: impl Into<SharedString>) -> Self {
        self.hint = Some(hint.into());
        self
    }

    /// Shows `error` below the field, in place of the hint, and edges the
    /// field in `danger`.
    #[must_use]
    pub fn error(mut self, error: Option<SharedString>) -> Self {
        self.error = error;
        self
    }

    /// Puts `icon` at the start of the field.
    #[must_use]
    pub const fn icon(mut self, icon: IconName) -> Self {
        self.icon = Some(icon);
        self
    }

    /// Sets how tall it is.
    #[must_use]
    pub const fn size(mut self, size: Size) -> Self {
        self.size = size;
        self
    }

    /// Fades it, and ignores typing while true.
    #[must_use]
    pub const fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
}

impl RenderOnce for Input {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let scheme = *cx.global::<Scheme>();
        let focused = self.state.read(cx).focus_handle(cx).is_focused(window);
        let validity = Validity::of(self.error.as_ref());
        let focus = FieldFocus::new(self.state.entity_id(), focused, validity, window, cx);
        let edge = focus.edge();
        let glow = focus.glow(RADIUS_LG).map(|glow| {
            let label = self.label.clone();
            glow.debug_selector(move || format!("field {label} glow"))
        });

        let label = self.label.clone();
        let value = self.state.read(cx).value();
        let (field_name, value_name, edge_name, label_name, text_name) = (
            label.clone(),
            label.clone(),
            label.clone(),
            label.clone(),
            label.clone(),
        );
        let below = match (self.error, self.hint) {
            (Some(error), _) => Some(field_error(self.state.entity_id(), error, &scheme)),
            (None, Some(hint)) => {
                let name = hint.clone();
                Some(
                    div()
                        .debug_selector(move || format!("field {label} hint: {name}"))
                        .child(Text::new(TextStyle::BodySm, hint).tone(Tone::Muted)),
                )
            }
            (None, None) => None,
        };

        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(SPACE_2)
            .child(
                div()
                    .debug_selector(move || format!("field {label_name} label"))
                    .child(Text::new(TextStyle::Label, self.label)),
            )
            .child(
                TextStyle::Body
                    .apply(div())
                    .debug_selector(move || format!("field {field_name}"))
                    .relative()
                    .flex()
                    .items_center()
                    .gap(SPACE_2)
                    .h(self.size.height())
                    .px(SPACE_3)
                    .rounded(RADIUS_LG)
                    .bg(if self.disabled {
                        scheme.surface_sunken
                    } else {
                        scheme.surface
                    })
                    .border(LINE_CONTROL)
                    .border_color(edge)
                    .shadow(vec![scheme.shadow_inset.into()])
                    .text_color(scheme.ink)
                    .when(self.disabled, |field| field.opacity(OPACITY_DISABLED))
                    .children(glow)
                    .child(marker(move || format!("field {value_name}: {value}")))
                    .child(marker(move || format!("field {edge_name} edge {}", edge.to_hex())))
                    .when_some(self.icon, |field, icon| {
                        field.child(Icon::new(icon).size(ICON_SM).text_color(scheme.ink_muted))
                    })
                    .child(editor(&self.state, self.disabled, text_name)),
            )
            .children(below)
    }
}

/// Covers the field it is in and carries `name`, for tests to find the
/// field's value and edge by.
fn marker(name: impl FnOnce() -> String + 'static) -> Div {
    div().debug_selector(name).absolute().inset_0()
}

/// The line under the field named `field` that says what went wrong:
/// an alert icon, then `error`.
pub(crate) fn field_error(field: EntityId, error: SharedString, scheme: &Scheme) -> Div {
    let named = error.clone();
    alert_line(("field error", field), error, SPACE_1, scheme).debug_selector(move || format!("error: {named}"))
}

/// Whether a field's value stands or has an error under it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Validity {
    /// Nothing is wrong with it.
    Valid,
    /// An error is shown under it.
    Invalid,
}

impl Validity {
    /// Invalid when the field shows `error`.
    pub(crate) const fn of(error: Option<&SharedString>) -> Self {
        match error {
            Some(_) => Self::Invalid,
            None => Self::Valid,
        }
    }
}

/// How far a focused field's glow reaches past its edge.
const GLOW_REACH: Pixels = px(3.0);
/// How much of `focus` the glow is.
const GLOW_OPACITY: f32 = 0.22;

/// How a field shows that it has the focus: its edge's colour, and the
/// glow around it.
pub(crate) struct FieldFocus {
    /// The edge's colour.
    edge: Hsla,
    /// The glow's colour: `focus`, clear on a field without the focus.
    glow: Hsla,
}

impl FieldFocus {
    /// The look of the field named `field`: its edge `danger` while it is
    /// invalid, and otherwise `border-strong` turning `focus` as it gains
    /// the focus, the glow coming with it.
    pub(crate) fn new(field: EntityId, focused: bool, validity: Validity, window: &mut Window, cx: &mut App) -> Self {
        let scheme = *cx.global::<Scheme>();
        let focus = window.use_keyed_state(("field focus", field), cx, |_, _| Transition::at(0.0));
        let target = if focused { 1.0 } else { 0.0 };
        let now = Instant::now();
        let reduce = cx.reduce_motion();
        focus.update(cx, |focus, _| {
            let quick = Timing::new(DURATION_QUICK, Curve::Out);
            focus.set_target(target, quick, quick, now);
        });
        let focus = *focus.read(cx);
        if focus.running(now, reduce) {
            window.request_animation_frame();
        }
        let gained = focus.value(now, reduce);
        Self {
            edge: match validity {
                Validity::Invalid => scheme.danger,
                Validity::Valid => mix(scheme.border_strong, scheme.focus, gained),
            },
            glow: mix(scheme.focus.opacity(0.0), scheme.focus.opacity(GLOW_OPACITY), gained),
        }
    }

    /// The edge's colour.
    pub(crate) const fn edge(&self) -> Hsla {
        self.edge
    }

    /// The glow, as a child of a field whose corner is `corner`: it
    /// touches the field's edge and follows its shape, its own corner
    /// wider by its reach. Nothing on a field without the focus.
    #[expect(clippy::arithmetic_side_effects, reason = "three small pixel lengths")]
    pub(crate) fn glow(&self, corner: Pixels) -> Option<Div> {
        (self.glow.a > 0.0).then(|| {
            div()
                .absolute()
                .inset(-(LINE_CONTROL + GLOW_REACH))
                .rounded(corner + GLOW_REACH)
                .border(GLOW_REACH)
                .border_color(self.glow)
        })
    }
}

/// gpui-component's editor at `body` size, pulled out by its own padding;
/// `field {label} text` marks where its text starts.
fn editor(state: &Entity<InputState>, disabled: bool, label: SharedString) -> Div {
    div()
        .relative()
        .flex_1()
        .mx(-EDITOR_PAD)
        .child(
            Editor::new(state)
                .appearance(false)
                .with_size(EditorSize::Size(px(EDITOR_SIZE)))
                .disabled(disabled),
        )
        .child(
            div()
                .debug_selector(move || format!("field {label} text"))
                .absolute()
                .left(EDITOR_PAD),
        )
}

#[cfg(test)]
mod unit_tests {
    use gpui::{
        AppContext as _, Context, Entity, IntoElement, Render, TestAppContext, VisualTestContext, Window,
        WindowAppearance, div,
    };
    use gpui_component::input::InputState;

    use super::*;
    use crate::test_support::themed_window;
    use crate::ui::theme::Theme;

    /// Three fields: plain, hinted, and hinted with an error.
    struct Fields {
        plain: Entity<InputState>,
        hinted: Entity<InputState>,
        failed: Entity<InputState>,
    }

    impl Fields {
        fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
            Self {
                plain: cx.new(|cx| InputState::new(window, cx)),
                hinted: cx.new(|cx| InputState::new(window, cx)),
                failed: cx.new(|cx| InputState::new(window, cx)),
            }
        }
    }

    impl Render for Fields {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            div()
                .w_80()
                .child(Input::new("plain", &self.plain))
                .child(Input::new("server", &self.hinted).hint("Looking for loaf.example."))
                .child(
                    Input::new("password", &self.failed)
                        .hint("At least 8 characters.")
                        .error(Some("That password is wrong.".into())),
                )
        }
    }

    /// Opens the fields in light, with reduced motion so edges land at once.
    fn open(cx: &mut TestAppContext) -> (Entity<Fields>, &mut VisualTestContext) {
        cx.update(|cx| cx.set_reduce_motion(true));
        let (fields, cx) = themed_window(cx, WindowAppearance::Light, Fields::new);
        cx.run_until_parked();
        (fields, cx)
    }

    /// Whether an element carries `selector`.
    fn shown(cx: &mut VisualTestContext, selector: String) -> bool {
        cx.debug_bounds(Box::leak(selector.into_boxed_str())).is_some()
    }

    #[gpui::test]
    fn the_label_sits_above_the_field(cx: &mut TestAppContext) {
        let (_, cx) = open(cx);
        let label = cx.debug_bounds("field plain label").unwrap();
        let field = cx.debug_bounds("field plain").unwrap();
        assert!(label.bottom() <= field.top(), "{label:?} {field:?}");
    }

    #[gpui::test]
    #[expect(clippy::arithmetic_side_effects, reason = "pixel positions are small")]
    fn typed_text_starts_space_3_inside_the_edge(cx: &mut TestAppContext) {
        let (_, cx) = open(cx);
        let field = cx.debug_bounds("field plain").unwrap();
        let text = cx.debug_bounds("field plain text").unwrap();
        assert_eq!(text.left(), field.left() + LINE_CONTROL + SPACE_3, "{field:?} {text:?}");
    }

    #[gpui::test]
    fn a_hint_shows_below(cx: &mut TestAppContext) {
        let (_, cx) = open(cx);
        assert!(shown(cx, "field server hint: Looking for loaf.example.".into()));
    }

    #[gpui::test]
    fn an_error_replaces_the_hint(cx: &mut TestAppContext) {
        let (_, cx) = open(cx);
        assert!(shown(cx, "error: That password is wrong.".into()));
        assert!(!shown(cx, "field password hint: At least 8 characters.".into()));
        let danger = Theme::matcha().light.danger.to_hex();
        assert!(shown(cx, format!("field password edge {danger}")));
    }

    #[gpui::test]
    fn focus_turns_the_edge_focus(cx: &mut TestAppContext) {
        let (fields, cx) = open(cx);
        let scheme = Theme::matcha().light;
        assert!(shown(cx, format!("field plain edge {}", scheme.border_strong.to_hex())));
        cx.update(|window, cx| {
            let handle = fields.read(cx).plain.focus_handle(cx);
            window.focus(&handle, cx);
        });
        cx.run_until_parked();
        let focused = cx.update(|window, cx| fields.read(cx).plain.focus_handle(cx).is_focused(window));
        assert!(focused, "focus didn't land");
        assert!(shown(cx, format!("field plain edge {}", scheme.focus.to_hex())));
    }

    #[gpui::test]
    #[expect(clippy::arithmetic_side_effects, reason = "pixel positions are small")]
    fn focus_puts_a_glow_around_the_field_touching_its_edge(cx: &mut TestAppContext) {
        let (fields, cx) = open(cx);
        assert!(!shown(cx, "field plain glow".to_owned()));
        cx.update(|window, cx| {
            let handle = fields.read(cx).plain.focus_handle(cx);
            window.focus(&handle, cx);
        });
        cx.run_until_parked();
        let field = cx.debug_bounds("field plain").unwrap();
        let glow = cx.debug_bounds("field plain glow").unwrap();
        assert_eq!(field.left() - glow.left(), px(3.0), "{field:?} {glow:?}");
        assert_eq!(glow.bottom() - field.bottom(), px(3.0), "{field:?} {glow:?}");
    }
}
