//! The design system's Call section: the call the person is in, as the top
//! row of the profile card.

use gpui::{
    App, Hsla, InteractiveElement as _, IntoElement, ParentElement as _, Pixels, RenderOnce, SharedString, Styled as _,
    Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::Icon;
use gpui_kit_assets::IconName;

use crate::messages;
use crate::ui::icon_button::{IconButton, IconVariant, Size};
use crate::ui::loading_loaf::LoadingLoaf;
use crate::ui::text::{Text, TextStyle, Tone};
use crate::ui::theme::{ICON_SM, SPACE_2, SPACE_3, Scheme};

/// The air between the name and the lock after it.
const LOCK_GAP: Pixels = px(6.0);

/// How far along the call is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallStage {
    /// Being joined.
    Joining,
    /// Joined.
    Joined,
}

/// What pressing leave runs.
type OnLeave = Box<dyn Fn(&mut Window, &mut App)>;

/// The call's row: the channel's name, how far along the call is, and the
/// control that leaves it.
#[derive(IntoElement)]
pub struct CallSection {
    /// The voice channel's name.
    channel: SharedString,
    /// How far along the call is.
    stage: CallStage,
    /// Whether the call is encrypted.
    encrypted: bool,
    /// What leaves the call.
    on_leave: OnLeave,
}

impl CallSection {
    /// The unencrypted call of the voice channel `channel`, at `stage`,
    /// which `leave` leaves.
    pub fn new(
        channel: impl Into<SharedString>,
        stage: CallStage,
        leave: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            channel: channel.into(),
            stage,
            encrypted: false,
            on_leave: Box::new(leave),
        }
    }

    /// Shows the lock when the call is `encrypted`.
    #[must_use]
    pub const fn encrypted(mut self, encrypted: bool) -> Self {
        self.encrypted = encrypted;
        self
    }
}

impl RenderOnce for CallSection {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let scheme = *cx.global::<Scheme>();
        let label = format!("call-section {}", self.channel);
        let joining = self.stage == CallStage::Joining;
        let lead = match self.stage {
            CallStage::Joining => LoadingLoaf::new("joining").icon().into_any_element(),
            CallStage::Joined => draw_icon(IconName::Volume2, "call-section speaker", scheme.ink).into_any_element(),
        };
        let name = Text::new(TextStyle::TitleSm, self.channel).tone(if joining { Tone::Muted } else { Tone::Ink });
        let leave = self.on_leave;
        div()
            .debug_selector(move || label)
            .w_full()
            .flex()
            .items_center()
            .gap(SPACE_2)
            .p(SPACE_2)
            .pl(SPACE_3)
            .child(lead)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(LOCK_GAP)
                            .min_w_0()
                            .child(div().min_w_0().truncate().child(name))
                            .when(self.encrypted, |line| {
                                line.child(draw_icon(IconName::Lock, "call-section lock", scheme.ink_muted))
                            }),
                    )
                    .when(joining, |words| {
                        words.child(Text::new(TextStyle::Caption, messages::JOINING).tone(Tone::Muted))
                    }),
            )
            .child(
                IconButton::new("leave call", IconName::PhoneOff, messages::LEAVE_CALL)
                    .variant(IconVariant::Danger)
                    .size(Size::Sm)
                    .on_click(move |_, window, cx| leave(window, cx)),
            )
    }
}

/// `icon` at `icon-sm` in `ink`, which keeps its width; tests find it by
/// `name`.
fn draw_icon(icon: IconName, name: &'static str, ink: Hsla) -> impl IntoElement {
    div()
        .debug_selector(move || name.to_owned())
        .flex_none()
        .size(ICON_SM)
        .child(Icon::new(icon).size(ICON_SM).text_color(ink))
}

#[cfg(test)]
mod unit_tests {
    use alloc::rc::Rc;
    use core::cell::Cell;

    use gpui::{Context, Modifiers, Render, TestAppContext, VisualTestContext, WindowAppearance};

    use super::*;
    use crate::test_support::{bounds, themed_window};

    /// A call section as wide as the profile card, counting leaves.
    struct Section {
        /// The channel's name.
        channel: &'static str,
        /// How far along the call is.
        stage: CallStage,
        /// Whether it is encrypted.
        encrypted: bool,
        /// How many times leave was pressed.
        leaves: Rc<Cell<u32>>,
    }

    impl Render for Section {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            let leaves = Rc::clone(&self.leaves);
            div().w(px(306.0)).child(
                CallSection::new(self.channel, self.stage, move |_, _| {
                    leaves.set(leaves.get().saturating_add(1));
                })
                .encrypted(self.encrypted),
            )
        }
    }

    /// Opens the section of `channel` at `stage`, and returns its count of
    /// leaves.
    fn open<'app>(
        cx: &'app mut TestAppContext,
        channel: &'static str,
        stage: CallStage,
        encrypted: bool,
    ) -> (Rc<Cell<u32>>, &'app mut VisualTestContext) {
        let leaves = Rc::new(Cell::new(0));
        let section = Section {
            channel,
            stage,
            encrypted,
            leaves: Rc::clone(&leaves),
        };
        let (_, cx) = themed_window(cx, WindowAppearance::Light, |_, _| section);
        cx.run_until_parked();
        (leaves, cx)
    }

    #[gpui::test]
    fn joining_draws_the_loaf_in_the_speakers_place(cx: &mut TestAppContext) {
        let (_, cx) = open(cx, "hangout", CallStage::Joining, false);
        assert_eq!(bounds(cx, "loading-loaf").size.width, px(20.0));
        assert!(cx.debug_bounds("call-section speaker").is_none());
        let (name, state) = (bounds(cx, "text hangout"), bounds(cx, "text joining"));
        assert_eq!(state.left(), name.left());
        assert!(state.top() >= name.bottom());
    }

    #[gpui::test]
    fn joined_draws_the_speaker_and_no_state(cx: &mut TestAppContext) {
        let (_, cx) = open(cx, "hangout", CallStage::Joined, false);
        assert!(bounds(cx, "call-section speaker").right() < bounds(cx, "text hangout").left());
        assert!(cx.debug_bounds("loading-loaf").is_none());
        assert!(cx.debug_bounds("text joining").is_none());
        assert!(cx.debug_bounds("call-section lock").is_none());
    }

    #[gpui::test]
    #[expect(clippy::arithmetic_side_effects, reason = "pixel positions are small")]
    fn the_lock_sits_6px_after_the_name(cx: &mut TestAppContext) {
        let (_, cx) = open(cx, "hangout", CallStage::Joined, true);
        let gap = bounds(cx, "call-section lock").left() - bounds(cx, "text hangout").right();
        assert_eq!(gap, px(6.0));
    }

    #[gpui::test]
    #[expect(clippy::arithmetic_side_effects, reason = "pixel positions are small")]
    fn a_long_name_never_pushes_out_the_lock_or_leave(cx: &mut TestAppContext) {
        let name = "a-very-long-voice-channel-name-that-never-seems-to-end";
        let (_, cx) = open(cx, name, CallStage::Joined, true);
        let section = bounds(cx, &format!("call-section {name}"));
        let (lock, leave) = (bounds(cx, "call-section lock"), bounds(cx, "icon-button leave call"));
        assert_eq!(section.size.width, px(306.0));
        assert_eq!(lock.size.width, px(16.0));
        assert!(lock.right() <= leave.left(), "{lock:?} under {leave:?}");
        assert_eq!(leave.right() + SPACE_2, section.right());
        assert_eq!(leave.size.width, px(32.0));
    }

    #[gpui::test]
    fn leave_can_be_pressed_at_every_stage(cx: &mut TestAppContext) {
        for stage in [CallStage::Joining, CallStage::Joined] {
            let (leaves, cx) = open(cx, "hangout", stage, false);
            let leave = bounds(cx, "icon-button leave call").center();
            cx.simulate_click(leave, Modifiers::none());
            assert_eq!(leaves.get(), 1, "{stage:?}");
        }
    }
}
