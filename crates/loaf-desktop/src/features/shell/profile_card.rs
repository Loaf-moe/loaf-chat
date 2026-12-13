//! The profile card: who is signed in, floating at the bottom left. It
//! shows and does nothing more.

use gpui::{App, IntoElement, ParentElement as _, RenderOnce, SharedString, Styled as _, Window, div};

use crate::ui::avatar::{Avatar, AvatarSize};
use crate::ui::card::{Card, CardPadding};
use crate::ui::text::{Text, TextStyle, Tone};
use crate::ui::theme::SPACE_3;

/// The account's avatar, display name and user id on an elevated card.
#[derive(IntoElement)]
pub struct ProfileCard {
    /// The account's user id.
    user: SharedString,
    /// The display name, or what stands in for it.
    name: SharedString,
}

impl ProfileCard {
    /// The card for `user`, named `name`.
    pub fn new(user: impl Into<SharedString>, name: impl Into<SharedString>) -> Self {
        Self {
            user: user.into(),
            name: name.into(),
        }
    }
}

impl RenderOnce for ProfileCard {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        Card::new(
            "profile",
            div()
                .flex()
                .items_center()
                .gap(SPACE_3)
                .min_w_0()
                .child(Avatar::person(self.user.clone(), self.name.clone()).size(AvatarSize::Sm))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .child(Text::new(TextStyle::TitleSm, self.name)),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .child(Text::new(TextStyle::Code, self.user).tone(Tone::Muted)),
                        ),
                ),
        )
        .padding(CardPadding::Sm)
        .elevated()
    }
}
