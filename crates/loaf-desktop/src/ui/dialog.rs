//! The design system's Dialog: a ground in the middle of the window over a
//! scrim, and nothing behind it can be used until it closes. gpui-base's
//! `Dialog` covers the window, keeps Tab inside, and closes on Escape or a
//! press on the scrim. Drawn here are the scrim and the ground, their
//! arrival and leaving, and where the focus goes as it opens and closes.
#![expect(
    clippy::float_arithmetic,
    clippy::arithmetic_side_effects,
    reason = "the arrival, and the room the window leaves, are float maths"
)]

use alloc::rc::Rc;

use gpui::{
    AnyElement, App, Context, ElementId, FocusHandle, InteractiveElement as _, IntoElement, ParentElement as _, Pixels,
    RenderOnce, SharedString, Styled as _, Window, div, px, size,
};

use crate::ui::motion::{Curve, DURATION_BASE, DURATION_SLOW, Timing, part_key, use_toggle};
use crate::ui::theme::{LINE_HAIRLINE, RADIUS_XL, SPACE_4, Scheme};

/// What closing runs.
type OnClose = Rc<dyn Fn(&mut Window, &mut App)>;

/// A dialog's focus across frames.
struct DialogFocus {
    /// The dialog's own focus, which Tab stays inside.
    focus: FocusHandle,
    /// What had the focus when it opened, and gets it back.
    returns_to: Option<FocusHandle>,
    /// Whether it was open the last frame.
    open: bool,
}

impl DialogFocus {
    /// The focus of a dialog that hasn't opened yet.
    fn new(cx: &mut App) -> Self {
        Self {
            focus: cx.focus_handle(),
            returns_to: None,
            open: false,
        }
    }

    /// Takes the focus as the dialog opens, and gives it back as it closes.
    fn move_focus(&mut self, open: bool, window: &mut Window, cx: &mut Context<Self>) {
        if open == self.open {
            return;
        }
        self.open = open;
        if open {
            self.returns_to = window.focused(cx);
            window.focus(&self.focus, cx);
            return;
        }
        if let Some(opener) = self.returns_to.take() {
            window.focus(&opener, cx);
        }
    }
}

/// A dialog of the size given, its content edge to edge. The scrim starts
/// `top` down the window, under the title bar, which stays in use.
#[derive(IntoElement)]
pub struct Dialog {
    /// Identifies it for its state.
    id: ElementId,
    /// What it is called, to assistive technology and to tests.
    name: SharedString,
    /// Whether it is open.
    open: bool,
    /// How wide and how tall its ground is, where the window has the room.
    size: gpui::Size<Pixels>,
    /// How far down the window the scrim starts.
    top: Pixels,
    /// What it holds.
    content: AnyElement,
    /// What Escape and a press on the scrim run.
    on_close: Option<OnClose>,
}

impl Dialog {
    /// The dialog called `name`, `size` at most, holding `content`.
    pub fn new(
        id: impl Into<ElementId>,
        name: impl Into<SharedString>,
        size: gpui::Size<Pixels>,
        content: impl IntoElement,
    ) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            open: false,
            size,
            top: px(0.0),
            content: content.into_any_element(),
            on_close: None,
        }
    }

    /// Whether it is open. It fades out where it is once it no longer is.
    #[must_use]
    pub const fn open(mut self, open: bool) -> Self {
        self.open = open;
        self
    }

    /// Starts the scrim `top` down the window.
    #[must_use]
    pub const fn below(mut self, top: Pixels) -> Self {
        self.top = top;
        self
    }

    /// Runs `handler` on Escape and on a press on the scrim.
    #[must_use]
    pub fn on_close(mut self, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_close = Some(Rc::new(handler));
        self
    }
}

impl RenderOnce for Dialog {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let scheme = *cx.global::<Scheme>();
        let open = self.open;
        let kept_focus = window.use_keyed_state(part_key(&self.id, "focus"), cx, |_, cx| DialogFocus::new(cx));
        kept_focus.update(cx, |kept_focus, cx| kept_focus.move_focus(open, window, cx));
        let focus = kept_focus.read(cx).focus.clone();
        // It fades in while rising `space-4`, and fades out where it is.
        let arrival = use_toggle(
            part_key(&self.id, "arrival"),
            open,
            Timing::new(DURATION_SLOW, Curve::Rise),
            Timing::new(DURATION_BASE, Curve::In),
            window,
            cx,
        );
        if !open && arrival <= 0.0 {
            return div().into_any_element();
        }

        let rise = if open {
            px(f32::from(SPACE_4) * (1.0 - arrival))
        } else {
            px(0.0)
        };
        // Opacity fades each part on its own, so the shadow would show
        // through the fading ground: it comes in last.
        let mut shadow = scheme.shadow_xl;
        shadow.color = shadow.color.opacity(arrival * arrival * arrival);
        // The window's frame: on Linux the viewport also holds the room
        // around the frame that its shadow is drawn in.
        let paddings = gpui_component::window_paddings(window);
        let viewport = window.viewport_size();
        let frame = size(
            viewport.width - paddings.left - paddings.right,
            viewport.height - paddings.top - paddings.bottom,
        );
        let name = self.name.clone();
        let ground = div()
            .debug_selector(move || format!("dialog {name}"))
            .relative()
            .top(rise)
            .w(self.size.width)
            .h(self.size.height)
            .max_w(frame.width - SPACE_4 - SPACE_4)
            .max_h(frame.height - self.top - SPACE_4 - SPACE_4)
            .flex()
            .overflow_hidden()
            .bg(scheme.surface)
            .border(LINE_HAIRLINE)
            .border_color(scheme.border)
            .rounded(RADIUS_XL)
            .shadow(vec![shadow.into()])
            .opacity(arrival)
            .child(self.content);
        let scrim = div().absolute().left_0().right_0().bottom_0();
        let shade = scheme.scrim.opacity(arrival);
        let on_close = self.on_close;
        let host = gpui_base::Dialog::new(cx)
            .focus_handle(focus)
            .accessibility_label(self.name)
            .top(paddings.top)
            .left(paddings.left)
            .w(frame.width)
            .h(frame.height)
            .pt(self.top)
            .close_on_escape(open);
        if !open {
            // Leaving, it is only a picture: a press on it does nothing, and
            // one beside it goes to what is under the scrim.
            return host
                .popup(
                    div()
                        .relative()
                        .size_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(scrim.top_0().bg(shade))
                        .child(ground.child(div().absolute().inset_0().occlude())),
                )
                .into_any_element();
        }
        host.dismiss_below_y(paddings.top + self.top)
            .on_open_change(move |_, reason, window, cx| {
                // Enter, which gpui-base takes as a dialog's confirming, is
                // no way out of this one.
                let leaving = matches!(
                    reason,
                    gpui_base::DialogChangeReason::Cancel | gpui_base::DialogChangeReason::BackdropPress
                );
                if let Some(close) = on_close.as_ref().filter(|_| leaving) {
                    close(window, cx);
                }
            })
            .backdrop(scrim.top(self.top).bg(shade))
            // A press on the ground is no press on the scrim behind it.
            .popup(ground.occlude())
            .into_any_element()
    }
}

#[cfg(test)]
mod unit_tests {
    use core::cell::Cell;

    use alloc::rc::Rc;
    use gpui::{Context, IntoElement, Render, TestAppContext, VisualTestContext, Window, WindowAppearance, div, size};

    use super::*;
    use crate::test_support::{bounds, themed_window};
    use crate::ui::icon::IconName;
    use crate::ui::icon_button::IconButton;

    /// A window with a control that had the focus, and a dialog over it.
    struct Fixture {
        /// Whether the dialog is open.
        open: bool,
        /// How often the dialog asked to close.
        closes: Rc<Cell<usize>>,
        /// The focus of the control under the dialog.
        opener: FocusHandle,
    }

    impl Render for Fixture {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            let closes = Rc::clone(&self.closes);
            div().size_full().child(div().size_4().track_focus(&self.opener)).child(
                Dialog::new(
                    "dialog",
                    "test",
                    size(px(300.0), px(200.0)),
                    IconButton::new("inside", IconName::Check, "inside"),
                )
                .open(self.open)
                .below(px(44.0))
                .on_close(move |_, _| closes.set(closes.get().saturating_add(1))),
            )
        }
    }

    /// The fixture's window with the dialog open, and its count of closes.
    fn open_dialog(cx: &mut TestAppContext) -> (gpui::Entity<Fixture>, &mut VisualTestContext, Rc<Cell<usize>>) {
        let closes = Rc::new(Cell::new(0));
        let counted = Rc::clone(&closes);
        let (view, cx) = themed_window(cx, WindowAppearance::Light, move |_, cx| Fixture {
            open: true,
            closes: counted,
            opener: cx.focus_handle(),
        });
        cx.run_until_parked();
        (view, cx, closes)
    }

    #[gpui::test]
    fn escape_asks_to_close(cx: &mut TestAppContext) {
        let (_view, cx, closes) = open_dialog(cx);

        cx.simulate_keystrokes("escape");

        assert_eq!(closes.get(), 1);
    }

    #[gpui::test]
    fn a_press_on_the_scrim_asks_to_close(cx: &mut TestAppContext) {
        let (_view, cx, closes) = open_dialog(cx);

        cx.simulate_click(gpui::point(px(10.0), px(100.0)), gpui::Modifiers::none());

        assert_eq!(closes.get(), 1);
    }

    #[gpui::test]
    fn a_press_on_the_ground_or_over_the_scrim_leaves_it_open(cx: &mut TestAppContext) {
        let (_view, cx, closes) = open_dialog(cx);
        let ground = bounds(cx, "dialog test");

        cx.simulate_click(ground.center(), gpui::Modifiers::none());
        // The title bar's row, which the scrim starts under.
        cx.simulate_click(gpui::point(px(200.0), px(20.0)), gpui::Modifiers::none());

        assert_eq!(closes.get(), 0);
    }

    #[gpui::test]
    fn a_press_while_it_leaves_asks_for_nothing(cx: &mut TestAppContext) {
        let (view, cx, closes) = open_dialog(cx);
        view.update(cx, |fixture, cx| {
            fixture.open = false;
            cx.notify();
        });
        cx.run_until_parked();
        // No frame has passed, so it is still drawn, fading.
        assert!(cx.debug_bounds("dialog test").is_some());

        cx.simulate_click(gpui::point(px(10.0), px(100.0)), gpui::Modifiers::none());
        cx.simulate_keystrokes("escape");

        assert_eq!(closes.get(), 0);
    }

    #[gpui::test]
    fn enter_leaves_it_open(cx: &mut TestAppContext) {
        let (_view, cx, closes) = open_dialog(cx);

        cx.simulate_keystrokes("enter");

        assert_eq!(closes.get(), 0);
    }

    #[gpui::test]
    fn the_focus_goes_back_where_it_was_when_it_closes(cx: &mut TestAppContext) {
        let closes = Rc::new(Cell::new(0));
        let (view, cx) = themed_window(cx, WindowAppearance::Light, move |_, cx| Fixture {
            open: false,
            closes,
            opener: cx.focus_handle(),
        });
        cx.run_until_parked();
        let opener = view.read_with(cx, |fixture, _| fixture.opener.clone());
        cx.update(|window, cx| window.focus(&opener, cx));

        view.update(cx, |fixture, cx| {
            fixture.open = true;
            cx.notify();
        });
        cx.run_until_parked();
        assert_ne!(cx.update(|window, cx| window.focused(cx)), Some(opener.clone()));

        view.update(cx, |fixture, cx| {
            fixture.open = false;
            cx.notify();
        });
        cx.run_until_parked();
        assert_eq!(cx.update(|window, cx| window.focused(cx)), Some(opener));
    }
}
