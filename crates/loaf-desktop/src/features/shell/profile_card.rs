//! The profile card: who is signed in, floating at the bottom left, under
//! the call the account is in.

use gpui::{
    App, Div, IntoElement, ParentElement as _, RenderOnce, SharedString, Styled as _, Window, div,
    prelude::FluentBuilder as _,
};

use crate::features::settings;
use crate::ui::avatar::{Avatar, AvatarSize};
use crate::ui::call_section::CallSection;
use crate::ui::card::{Card, CardPadding};
use crate::ui::inset_panel::Divider;
use crate::ui::text::{Text, TextStyle, Tone};
use crate::ui::theme::{SPACE_3, SPACE_4};

/// The account's avatar, display name and user id on an elevated card, with
/// the account's call, if any, over them.
#[derive(IntoElement)]
pub struct ProfileCard {
    /// The account's user id.
    user: SharedString,
    /// The display name, or what stands in for it.
    name: SharedString,
    /// The call the account is in.
    call: Option<CallSection>,
}

impl ProfileCard {
    /// The card for `user`, named `name`.
    pub fn new(user: impl Into<SharedString>, name: impl Into<SharedString>) -> Self {
        Self {
            user: user.into(),
            name: name.into(),
            call: None,
        }
    }

    /// Puts `call` on top, over a hairline; `None` shows the profile alone.
    #[must_use]
    pub fn call(mut self, call: Option<CallSection>) -> Self {
        self.call = call;
        self
    }

    /// The avatar beside the name and the user id.
    fn draw_profile(user: SharedString, name: SharedString) -> Div {
        div()
            .flex()
            .items_center()
            .gap(SPACE_3)
            .min_w_0()
            .p(SPACE_4)
            .child(Avatar::person(user.clone(), name.clone()).size(AvatarSize::Sm))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .child(div().min_w_0().truncate().child(Text::new(TextStyle::TitleSm, name)))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .child(Text::new(TextStyle::Code, user).tone(Tone::Muted)),
                    ),
            )
            .child(settings::gear())
    }
}

impl RenderOnce for ProfileCard {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        Card::new(
            "profile",
            div()
                .flex()
                .flex_col()
                .when_some(self.call, |card, call| card.child(call).child(Divider::Across))
                .child(Self::draw_profile(self.user, self.name)),
        )
        .padding(CardPadding::None)
        .elevated()
    }
}
