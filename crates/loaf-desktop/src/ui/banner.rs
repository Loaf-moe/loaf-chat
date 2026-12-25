//! The design system's Banner: an inline message about the state of the
//! screen it sits on. It arrives by fading in while rising, and a
//! [`BannerSlot`] fades it out when it leaves.

use alloc::rc::Rc;
use std::time::Instant;

use crate::ui::icon::IconName;
use gpui::{
    App, ClickEvent, ElementId, Hsla, InteractiveElement as _, IntoElement, ParentElement as _, RenderOnce,
    SharedString, Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::Icon;

use crate::messages;
use crate::ui::button::{Button, Size, Variant};
use crate::ui::icon_button::IconButton;
use crate::ui::motion::arrive::Arrive;
use crate::ui::motion::{Curve, DURATION_BASE, Timing, Transition};
use crate::ui::selectable_text::SelectableText;
use crate::ui::text::{TextStyle, Tone};
use crate::ui::theme::{ICON_MD, RADIUS_LG, SPACE_2, SPACE_3, SPACE_4, Scheme};

/// What a dismissal runs.
type OnDismiss = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;
/// What a banner's action runs.
type OnAction = Rc<dyn Fn(&mut Window, &mut App)>;

/// What a banner says about the screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BannerTone {
    /// Something happened; nothing to do.
    Info,
    /// Something worked and it matters.
    Success,
    /// Something will go wrong unless they act.
    Warning,
    /// Something failed.
    Danger,
}

/// The colours a banner is drawn in.
struct BannerInks {
    /// The fill behind it.
    fill: Hsla,
    /// The icon's colour.
    icon: Hsla,
}

impl BannerTone {
    /// The fill and the icon's colour in `scheme`.
    const fn inks(self, scheme: &Scheme) -> BannerInks {
        let (fill, icon) = match self {
            Self::Info => (scheme.neutral_soft, scheme.ink),
            Self::Success => (scheme.success_soft, scheme.success),
            Self::Warning => (scheme.warning_soft, scheme.warning),
            Self::Danger => (scheme.danger_soft, scheme.danger),
        };
        BannerInks { fill, icon }
    }

    /// The icon it shows unless told otherwise.
    const fn icon(self) -> IconName {
        match self {
            Self::Info => IconName::Info,
            Self::Success => IconName::CircleCheck,
            Self::Warning => IconName::TriangleAlert,
            Self::Danger => IconName::CircleAlert,
        }
    }
}

/// An inline message: an icon, a title, and an optional body line.
#[derive(Clone, IntoElement)]
pub struct Banner {
    /// What it says about the screen.
    tone: BannerTone,
    /// The title.
    title: SharedString,
    /// The line under the title, if any.
    body: Option<SharedString>,
    /// An icon in place of the tone's, if any.
    icon: Option<IconName>,
    /// The one button under its words, and what it runs: the way forward
    /// the banner offers.
    action: Option<(SharedString, OnAction)>,
    /// What dismissing it runs; without one it can't be dismissed.
    on_dismiss: Option<OnDismiss>,
}

impl Banner {
    /// A banner of `tone` titled `title`.
    pub fn new(tone: BannerTone, title: impl Into<SharedString>) -> Self {
        Self {
            tone,
            title: title.into(),
            body: None,
            icon: None,
            action: None,
            on_dismiss: None,
        }
    }

    /// Puts one button labelled `label` under its words, which runs
    /// `handler`.
    #[must_use]
    pub fn action(mut self, label: impl Into<SharedString>, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.action = Some((label.into(), Rc::new(handler)));
        self
    }

    /// Adds a line under the title.
    #[must_use]
    pub fn body(mut self, body: impl Into<SharedString>) -> Self {
        self.body = Some(body.into());
        self
    }

    /// Shows `icon` in place of the tone's.
    #[must_use]
    pub const fn icon(mut self, icon: IconName) -> Self {
        self.icon = Some(icon);
        self
    }

    /// Offers a dismiss button that runs `handler`. Offer it only when
    /// dismissing is safe.
    #[must_use]
    pub fn on_dismiss(mut self, handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_dismiss = Some(Rc::new(handler));
        self
    }

    /// What tests find its content by: `error: {title} {body}` for a danger
    /// banner, `banner: {title} {body}` for the others; the title alone
    /// when it has no body.
    fn content_name(tone: BannerTone, title: &str, body: Option<&str>) -> String {
        let prefix = if tone == BannerTone::Danger { "error" } else { "banner" };
        match body {
            Some(body) => format!("{prefix}: {title} {body}"),
            None => format!("{prefix}: {title}"),
        }
    }
}

/// What a slot remembers across frames: the banner it last showed, and its
/// leave once it's gone.
#[derive(Default)]
struct SlotMemory {
    /// The banner last shown.
    shown: Option<Banner>,
    /// Its fade out, once the slot is emptied.
    leaving: Option<Transition>,
}

impl SlotMemory {
    /// Shows `banner`, calling off any leave.
    fn show(&mut self, banner: Banner) {
        self.shown = Some(banner);
        self.leaving = None;
    }

    /// The banner still leaving, with no dismiss button, and how solid it
    /// is, if one is; forgets it once its fade is over.
    fn leave(&mut self, now: Instant, reduce_motion: bool) -> Option<(Banner, f32)> {
        let mut banner = self.shown.clone()?;
        banner.on_dismiss = None;
        let leaving = self.leaving.get_or_insert_with(|| {
            let fading = Timing::new(DURATION_BASE, Curve::In);
            let mut leaving = Transition::at(1.0);
            leaving.set_target(0.0, fading, fading, now);
            leaving
        });
        if leaving.running(now, reduce_motion) {
            Some((banner, leaving.value(now, reduce_motion)))
        } else {
            *self = Self::default();
            None
        }
    }
}

/// Where a banner may show: it arrives when given one, and when emptied it
/// fades the last one out over `duration-base` on `ease-in`. Empty, it
/// takes no room.
#[derive(IntoElement)]
pub struct BannerSlot {
    /// Keeps the slot's banner across frames.
    id: ElementId,
    /// The banner it shows now, if any.
    banner: Option<Banner>,
}

impl BannerSlot {
    /// The slot `id`, showing `banner` if there is one.
    pub fn new(id: impl Into<ElementId>, banner: Option<Banner>) -> Self {
        Self { id: id.into(), banner }
    }
}

impl RenderOnce for BannerSlot {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let memory = window.use_keyed_state(self.id.clone(), cx, |_, _| SlotMemory::default());
        // The id keeps two slots' banners apart when their titles match.
        let slot = div().id(self.id).w_full();
        if let Some(banner) = self.banner {
            memory.update(cx, |memory, _| memory.show(banner.clone()));
            return slot.child(banner);
        }
        let reduce = cx.reduce_motion();
        match memory.update(cx, |memory, _| memory.leave(Instant::now(), reduce)) {
            Some((banner, opacity)) => {
                window.request_animation_frame();
                slot.opacity(opacity).child(banner)
            }
            None => slot.hidden(),
        }
    }
}

impl RenderOnce for Banner {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let scheme = *cx.global::<Scheme>();
        let BannerInks { fill, icon: ink } = self.tone.inks(&scheme);
        let title = self.title.clone();
        let (tone, named_title, named_body) = (self.tone, self.title.clone(), self.body.clone());
        let banner = div()
            .w_full()
            .flex()
            .items_start()
            .gap(SPACE_3)
            .py(px(14.0))
            .px(SPACE_4)
            .rounded(RADIUS_LG)
            .bg(fill)
            .child(
                div()
                    .flex_none()
                    .size(ICON_MD)
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        Icon::new(self.icon.unwrap_or_else(|| self.tone.icon()))
                            .size(ICON_MD)
                            .text_color(ink),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .debug_selector(move || Self::content_name(tone, &named_title, named_body.as_deref()))
                    .child(SelectableText::new(
                        SharedString::from(format!("banner title {title}")),
                        TextStyle::TitleSm,
                        self.title,
                    ))
                    .when_some(self.body, |content, body| {
                        let name = body.clone();
                        content.child(
                            div().debug_selector(move || format!("banner body: {name}")).child(
                                SelectableText::new(
                                    SharedString::from(format!("banner body {title}")),
                                    TextStyle::BodySm,
                                    body,
                                )
                                .tone(Tone::Body),
                            ),
                        )
                    })
                    .when_some(self.action, |content, (label, handler)| {
                        content.child(
                            div().flex().pt(SPACE_2).child(
                                Button::new(SharedString::from(format!("action {title}")), label)
                                    .variant(Variant::Secondary)
                                    .size(Size::Sm)
                                    .on_click(move |_, window, cx| handler(window, cx)),
                            ),
                        )
                    }),
            )
            .when_some(self.on_dismiss, |banner, handler| {
                banner.child(
                    IconButton::new(
                        SharedString::from(format!("dismiss {title}")),
                        IconName::Close,
                        messages::DISMISS,
                    )
                    .size(Size::Sm)
                    .on_click(move |event, window, cx| handler(event, window, cx)),
                )
            });
        Arrive::new(SharedString::from(format!("banner {title}")), banner)
    }
}

#[cfg(test)]
mod unit_tests {
    use gpui::{
        Context, IntoElement, Modifiers, MouseButton, Render, TestAppContext, VisualTestContext, Window,
        WindowAppearance, div, point,
    };
    use gpui_base::{TextSelection, TextSelectionLayer};

    use core::time::Duration;
    use std::thread;

    use gpui::Entity;

    use super::*;
    use crate::test_support::themed_window;

    /// A danger banner with a body.
    struct Banners;

    impl Render for Banners {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            div().w_80().child(TextSelectionLayer).child(
                Banner::new(BannerTone::Danger, "can't reach loaf.example")
                    .body("Check your connection, then try again."),
            )
        }
    }

    /// Opens the banners in light.
    fn open(cx: &mut TestAppContext) -> &mut VisualTestContext {
        let (_, cx) = themed_window(cx, WindowAppearance::Light, |_, _| Banners);
        cx.run_until_parked();
        cx
    }

    /// Whether an element carries `selector`.
    fn shown(cx: &mut VisualTestContext, selector: String) -> bool {
        cx.debug_bounds(Box::leak(selector.into_boxed_str())).is_some()
    }

    /// A slot whose error comes and goes.
    struct Slot {
        /// The error it shows, if any.
        error: Option<&'static str>,
    }

    impl Render for Slot {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            let banner = self
                .error
                .map(|error| Banner::new(BannerTone::Danger, "couldn't sign in").body(error));
            div()
                .w_80()
                .flex()
                .flex_col()
                .gap(SPACE_3)
                .child(div().h(px(10.0)).debug_selector(|| "above".into()))
                .child(BannerSlot::new("errors", banner))
                .child(div().h(px(10.0)).debug_selector(|| "below".into()))
        }
    }

    /// The slot showing an error, opened in light.
    fn open_slot(cx: &mut TestAppContext) -> (Entity<Slot>, &mut VisualTestContext) {
        let (slot, cx) = themed_window(cx, WindowAppearance::Light, |_, _| Slot {
            error: Some("Too many tries."),
        });
        cx.run_until_parked();
        (slot, cx)
    }

    /// Clears the slot's error and draws the next frame.
    fn clear(slot: &Entity<Slot>, cx: &mut VisualTestContext) {
        slot.update(cx, |slot, cx| {
            slot.error = None;
            cx.notify();
        });
        cx.run_until_parked();
    }

    /// Whether the slot's banner is drawn.
    fn banner_shown(cx: &mut VisualTestContext) -> bool {
        cx.debug_bounds("error: couldn't sign in Too many tries.").is_some()
    }

    #[gpui::test]
    fn a_cleared_banner_fades_before_it_goes(cx: &mut TestAppContext) {
        let (slot, cx) = open_slot(cx);
        clear(&slot, cx);
        assert!(banner_shown(cx), "gone at once");
        // Past duration-base, the leave is over.
        thread::sleep(Duration::from_millis(300));
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        assert!(!banner_shown(cx), "still shown after leaving");
    }

    #[gpui::test]
    fn with_reduced_motion_a_cleared_banner_goes_at_once(cx: &mut TestAppContext) {
        cx.update(|cx| cx.set_reduce_motion(true));
        let (slot, cx) = open_slot(cx);
        clear(&slot, cx);
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        assert!(!banner_shown(cx));
    }

    #[gpui::test]
    #[expect(clippy::arithmetic_side_effects, reason = "pixel positions are small")]
    fn an_empty_slot_takes_no_room(cx: &mut TestAppContext) {
        cx.update(|cx| cx.set_reduce_motion(true));
        let (slot, cx) = open_slot(cx);
        clear(&slot, cx);
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        let above = cx.debug_bounds("above").unwrap();
        let below = cx.debug_bounds("below").unwrap();
        assert_eq!(below.top(), above.bottom() + SPACE_3);
    }

    #[gpui::test]
    fn its_body_can_be_selected(cx: &mut TestAppContext) {
        let cx = open(cx);
        let body = cx
            .debug_bounds("banner body: Check your connection, then try again.")
            .unwrap();
        // The body wraps, so the drag runs from its first line's start to its
        // last line's end.
        let (from, to) = (body.origin, point(body.right(), body.bottom()));
        cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_move(to, MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
        cx.run_until_parked();
        cx.update(|window, cx| {
            assert_eq!(
                TextSelection::selected_text(window, cx),
                "Check your connection, then try again."
            );
        });
    }

    /// A warning whose button counts its presses.
    struct Blocked {
        /// How many times its button was pressed.
        presses: u32,
    }

    impl Render for Blocked {
        fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let blocked = cx.entity();
            div().w_80().child(
                Banner::new(BannerTone::Warning, "microphone blocked")
                    .body("macOS denied loaf access to the microphone.")
                    .action("open settings", move |_, cx| {
                        blocked.update(cx, |blocked, _| blocked.presses = blocked.presses.saturating_add(1));
                    }),
            )
        }
    }

    #[gpui::test]
    #[expect(clippy::arithmetic_side_effects, reason = "pixel positions are small")]
    fn its_action_is_one_button_under_the_body_that_runs_it(cx: &mut TestAppContext) {
        let (blocked, cx) = themed_window(cx, WindowAppearance::Light, |_, _| Blocked { presses: 0 });
        cx.run_until_parked();
        let button = cx.debug_bounds("button open settings").unwrap();
        let body = cx
            .debug_bounds("banner body: macOS denied loaf access to the microphone.")
            .unwrap();
        assert_eq!(button.top(), body.bottom() + SPACE_2);
        assert_eq!(button.left(), body.left());

        cx.simulate_click(button.center(), Modifiers::none());
        assert_eq!(blocked.read_with(cx, |blocked, _| blocked.presses), 1);
    }

    #[gpui::test]
    fn a_danger_banner_reads_as_an_error(cx: &mut TestAppContext) {
        let cx = open(cx);
        assert!(shown(
            cx,
            "error: can't reach loaf.example Check your connection, then try again.".into()
        ));
    }
}
