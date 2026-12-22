//! The header over the content pane: what leads the open room's row in
//! the column, and its name, with a hairline under it.

use gpui::{
    App, InteractiveElement as _, IntoElement, ParentElement as _, Pixels, RenderOnce, SharedString, Styled as _,
    Window, div, px,
};
use gpui_component::Icon;

use crate::ui::avatar::AvatarSize;
use crate::ui::inset_panel::Divider;
use crate::ui::list_row::Lead;
use crate::ui::text::{Text, TextStyle};
use crate::ui::theme::{ICON_MD, SPACE_2, SPACE_4, Scheme};

/// The header's height above its hairline.
const HEIGHT: Pixels = px(52.0);

/// The pane's header: a lead and a name over a hairline.
#[derive(IntoElement)]
pub struct PaneHeader {
    /// The open room's name, as its row shows it.
    name: SharedString,
    /// What leads the name: a channel's hash, a person's avatar.
    lead: Lead,
}

impl PaneHeader {
    /// The header naming `name`, with nothing leading it.
    pub fn new(name: impl Into<SharedString>) -> Self {
        Self {
            name: name.into(),
            lead: Lead::None,
        }
    }

    /// Sets what leads the name: an icon at `icon-md` in `ink-muted`, or
    /// an avatar at 24px.
    #[must_use]
    pub fn lead(mut self, lead: Lead) -> Self {
        self.lead = lead;
        self
    }
}

impl RenderOnce for PaneHeader {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let scheme = *cx.global::<Scheme>();
        let name = self.name.clone();
        let lead = match self.lead {
            Lead::None | Lead::Blank => None,
            Lead::Icon(icon) => Some(
                Icon::new(icon)
                    .size(ICON_MD)
                    .text_color(scheme.ink_muted)
                    .into_any_element(),
            ),
            Lead::Avatar(avatar) => Some(avatar.size(AvatarSize::Xs).into_any_element()),
        };
        div()
            .debug_selector(move || format!("pane-header {name}"))
            .flex()
            .flex_col()
            .flex_none()
            .w_full()
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(SPACE_2)
                    .h(HEIGHT)
                    .px(SPACE_4)
                    .children(lead.map(|lead| div().flex_none().child(lead)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(Text::new(TextStyle::TitleMd, self.name)),
                    ),
            )
            .child(Divider::Across)
    }
}
