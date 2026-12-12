//! A text field: gpui-component's input in loaf's border and focus ring.

use gpui::{
    App, BoxShadow, Entity, Focusable as _, InteractiveElement as _, IntoElement, ParentElement as _, RenderOnce,
    Styled as _, Window, div, point, px,
};
use gpui_component::input::{Input, InputState};

use crate::ui::theme::{RADIUS_LG, Scheme};

/// One field over an input state the view owns.
#[derive(IntoElement)]
pub struct TextField {
    /// Which field it is, such as "username"; tests find it by this.
    name: &'static str,
    /// The text, cursor and focus.
    state: Entity<InputState>,
    /// Ignores typing.
    disabled: bool,
}

impl TextField {
    /// The `name` field over `state`.
    #[must_use]
    pub fn new(name: &'static str, state: &Entity<InputState>) -> Self {
        Self {
            name,
            state: state.clone(),
            disabled: false,
        }
    }

    /// Ignores typing while true.
    #[must_use]
    pub const fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
}

impl RenderOnce for TextField {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = *cx.global::<Scheme>();
        let focused = self.state.read(cx).focus_handle(cx).is_focused(window);
        let frame = div()
            .w_full()
            .rounded(RADIUS_LG)
            .bg(theme.surface)
            .border(px(1.5))
            .px(px(4.0))
            .debug_selector(|| format!("field {}: {}", self.name, self.state.read(cx).value()))
            .border_color(if focused { theme.accent } else { theme.border });
        let frame = if focused {
            frame.shadow(vec![BoxShadow {
                color: theme.focus,
                offset: point(px(0.0), px(0.0)),
                blur_radius: px(0.0),
                spread_radius: px(3.0),
                inset: false,
            }])
        } else {
            frame
        };
        // Tests find the field by "field <name>" and its text by "field <name>: <text>".
        div()
            .w_full()
            .debug_selector(|| format!("field {}", self.name))
            .child(frame.child(Input::new(&self.state).appearance(false).disabled(self.disabled)))
    }
}
