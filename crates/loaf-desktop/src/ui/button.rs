//! Pill buttons: the design system's Button, with the rise on hover and the
//! press.

use gpui::{
    App, ClickEvent, Div, ElementId, Hsla, InteractiveElement as _, IntoElement, MouseButton, ParentElement as _,
    Pixels, RenderOnce, SharedString, StatefulInteractiveElement as _, Styled, Window, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::{Colorize as _, Icon, IconName};

use crate::ui::focus_ring::focus_ring;
use crate::ui::motion::feel::{Frame, use_feel};
use crate::ui::motion::rise::RiseFill;
use crate::ui::text::TextStyle;
use crate::ui::theme::{
    CONTROL_LG, CONTROL_MD, CONTROL_SM, ICON_SM, LINE_CONTROL, OPACITY_DISABLED, RADIUS_FULL, SPACE_2, Scheme, Shadow,
};

/// The label of a button that runs what failed again.
pub const TRY_AGAIN: &str = "try again";

/// What a click runs.
type OnClick = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

/// How a button looks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Variant {
    /// Terracotta: the one thing the screen is for.
    #[default]
    Primary,
    /// Ink: a strong action that isn't the main one.
    Secondary,
    /// An edged pill: the alternative beside a primary.
    Outline,
    /// No fill: low-weight actions.
    Ghost,
    /// A danger-edged pill: destructive actions.
    Danger,
}

/// A control's size: its height, padding and label.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Size {
    /// `control-sm`, 32 tall.
    Sm,
    /// `control-md`, 40 tall.
    #[default]
    Md,
    /// `control-lg`, 48 tall.
    Lg,
}

impl Size {
    /// The control's height.
    #[must_use]
    pub const fn height(self) -> Pixels {
        match self {
            Self::Sm => CONTROL_SM,
            Self::Md => CONTROL_MD,
            Self::Lg => CONTROL_LG,
        }
    }

    /// A button's side padding.
    const fn padding(self) -> Pixels {
        match self {
            Self::Sm => px(12.0),
            Self::Md => px(18.0),
            Self::Lg => px(26.0),
        }
    }

    /// A button label's size.
    const fn label(self) -> Pixels {
        match self {
            Self::Sm => px(13.0),
            Self::Md => px(15.0),
            Self::Lg => px(17.0),
        }
    }
}

/// A variant's colours in a scheme.
struct Paint {
    /// The fill at rest.
    rest: Hsla,
    /// The fill that rises on hover.
    rise: Hsla,
    /// The label.
    text: Hsla,
    /// The edge, if it has one.
    edge: Option<Hsla>,
    /// The shadow under it, if it has one.
    shadow: Option<Shadow>,
}

impl Paint {
    /// `variant`'s colours in `scheme`.
    fn new(variant: Variant, scheme: &Scheme) -> Self {
        match variant {
            Variant::Primary => Self {
                rest: scheme.accent,
                rise: scheme.accent_strong,
                text: scheme.on_accent,
                edge: None,
                shadow: Some(scheme.shadow_accent),
            },
            Variant::Secondary => Self {
                rest: scheme.surface_ink,
                rise: scheme.surface_ink_hover,
                text: scheme.on_ink,
                edge: None,
                shadow: None,
            },
            Variant::Outline => Self {
                rest: scheme.surface,
                rise: scheme.surface_sunken,
                text: scheme.ink,
                edge: Some(scheme.border_strong),
                shadow: None,
            },
            Variant::Ghost => Self {
                rest: Hsla::transparent_black(),
                rise: scheme.neutral_soft,
                text: scheme.ink,
                edge: None,
                shadow: None,
            },
            Variant::Danger => Self {
                rest: scheme.surface,
                rise: scheme.danger_soft,
                text: scheme.danger,
                edge: Some(scheme.danger),
                shadow: None,
            },
        }
    }
}

/// A pill button: a 1 to 3 word label in one of five variants and three sizes.
#[derive(IntoElement)]
pub struct Button {
    /// Identifies it for clicks, its state and tests.
    id: ElementId,
    /// Its words.
    label: SharedString,
    /// The icon before the words, if any.
    icon: Option<IconName>,
    /// How it looks.
    variant: Variant,
    /// How big it is.
    size: Size,
    /// Fills its container's width.
    full_width: bool,
    /// Faded and ignoring clicks.
    disabled: bool,
    /// What a click runs.
    on_click: Option<OnClick>,
}

impl Button {
    /// A primary, medium button reading `label`.
    pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            variant: Variant::Primary,
            size: Size::Md,
            full_width: false,
            disabled: false,
            icon: None,
            on_click: None,
        }
    }

    /// Sets how it looks.
    #[must_use]
    pub const fn variant(mut self, variant: Variant) -> Self {
        self.variant = variant;
        self
    }

    /// Sets how big it is.
    #[must_use]
    pub const fn size(mut self, size: Size) -> Self {
        self.size = size;
        self
    }

    /// Puts `icon` before the label.
    #[must_use]
    pub const fn icon(mut self, icon: IconName) -> Self {
        self.icon = Some(icon);
        self
    }

    /// Fills its container's width.
    #[must_use]
    pub const fn full_width(mut self) -> Self {
        self.full_width = true;
        self
    }

    /// Fades it out; clicks do nothing. A busy button is a disabled one whose
    /// label says what is happening.
    #[must_use]
    pub const fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Runs `handler` on a click, unless disabled.
    #[must_use]
    pub fn on_click(mut self, handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Box::new(handler));
        self
    }
}

impl RenderOnce for Button {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let scheme = *cx.global::<Scheme>();
        let paint = Paint::new(self.variant, &scheme);
        let feel = use_feel(&self.id, window, cx);
        let frame = Frame::now(&feel, window, cx);
        let live = !self.disabled;
        let label = self.label.clone();
        let fill_selector = format!(
            "button {} fill {} rise {}",
            self.label,
            paint.rest.to_hex(),
            paint.rise.to_hex()
        );
        let shadows: Vec<_> = paint
            .shadow
            .map(|shadow| frame.pressed_shadow(shadow).into())
            .into_iter()
            .collect();
        let mut focused = focus_ring(&scheme);
        focused.extend(shadows.iter().cloned());
        let (hover_feel, down_feel, up_feel, out_feel) = (feel.clone(), feel.clone(), feel.clone(), feel);

        TextStyle::Label
            .apply(div())
            .id(self.id)
            .debug_selector(move || format!("button {label}"))
            .relative()
            .flex()
            // It may shrink to its room, never past it; the label truncates.
            .flex_initial()
            .min_w_0()
            .max_w_full()
            .items_center()
            .justify_center()
            .h(self.size.height())
            .px(self.size.padding())
            .text_size(self.size.label())
            .text_color(paint.text)
            .rounded(RADIUS_FULL)
            .top(frame.press_drop())
            .shadow(shadows)
            .when(self.full_width, Styled::w_full)
            .when_some(paint.edge, |button, edge| {
                button.border(LINE_CONTROL).border_color(edge)
            })
            .when(!live, |button| button.opacity(OPACITY_DISABLED))
            .when(live, |button| {
                button
                    .tab_stop(true)
                    .focus_visible(move |style| style.shadow(focused))
                    .on_hover(move |hovered, _, cx| {
                        hover_feel.update(cx, |feel, cx| {
                            feel.hover(*hovered);
                            cx.notify();
                        });
                    })
                    .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                        down_feel.update(cx, |feel, cx| {
                            feel.press(true);
                            cx.notify();
                        });
                    })
                    .on_mouse_up(MouseButton::Left, move |_, _, cx| {
                        up_feel.update(cx, |feel, cx| {
                            feel.press(false);
                            cx.notify();
                        });
                    })
                    // A press dragged off and let go elsewhere lets go too.
                    .on_mouse_up_out(MouseButton::Left, move |_, _, cx| {
                        out_feel.update(cx, |feel, cx| {
                            feel.press(false);
                            cx.notify();
                        });
                    })
            })
            .when_some(self.on_click.filter(|_| live), |button, handler| {
                button.cursor_pointer().on_click(handler)
            })
            .child(
                div().debug_selector(move || fill_selector).absolute().inset_0().child(
                    RiseFill::new(
                        paint.rest,
                        paint.rise,
                        if live { frame.hover } else { 0.0 },
                        RADIUS_FULL,
                    )
                    .inset(frame.press_inset()),
                ),
            )
            .child(content(self.icon, self.label, paint.text))
    }
}

/// The button's icon and label, the label truncating when it runs out of room.
fn content(icon: Option<IconName>, label: SharedString, text: Hsla) -> Div {
    div()
        .relative()
        .flex()
        .min_w_0()
        .items_center()
        .gap(SPACE_2)
        .when_some(icon, |content, icon| {
            let selector = format!("button {label} icon");
            content.child(
                div()
                    .debug_selector(move || selector)
                    .flex_none()
                    .child(Icon::new(icon).size(ICON_SM).text_color(text)),
            )
        })
        .child({
            let selector = format!("button {label} label");
            div().debug_selector(move || selector).min_w_0().truncate().child(label)
        })
}

#[cfg(test)]
mod unit_tests {
    use gpui::{
        Context, IntoElement, Modifiers, Render, TestAppContext, VisualTestContext, Window, WindowAppearance, div,
        point,
    };

    use super::*;
    use crate::test_support::themed_window;
    use crate::ui::theme::{CONTROL_LG, CONTROL_MD, CONTROL_SM, ICON_SM, SPACE_2, Scheme, Theme};

    /// One button of each variant and size.
    struct Buttons;

    impl Render for Buttons {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(Button::new("primary", "primary"))
                .child(Button::new("secondary", "secondary").variant(Variant::Secondary))
                .child(Button::new("outline", "outline").variant(Variant::Outline))
                .child(Button::new("ghost", "ghost").variant(Variant::Ghost))
                .child(Button::new("danger", "danger").variant(Variant::Danger))
                .child(Button::new("small", "small").size(Size::Sm))
                .child(Button::new("large", "large").size(Size::Lg))
                .child(Button::new("invite", "invite people").icon(IconName::Plus))
        }
    }

    /// The selector a button of `label` carries when it rests on `rest` and
    /// rises to `rise`.
    fn fill(label: &str, rest: Hsla, rise: Hsla) -> String {
        format!("button {label} fill {} rise {}", rest.to_hex(), rise.to_hex())
    }

    /// Opens the buttons in `appearance`.
    fn open(cx: &mut TestAppContext, appearance: WindowAppearance) -> &mut VisualTestContext {
        let (_, cx) = themed_window(cx, appearance, |_, _| Buttons);
        cx.run_until_parked();
        cx
    }

    /// Asserts each variant rests on and rises to its design-system fills in `scheme`.
    fn assert_variant_fills(cx: &mut VisualTestContext, scheme: &Scheme) {
        let transparent = Hsla::transparent_black();
        for (label, rest, rise) in [
            ("primary", scheme.accent, scheme.accent_strong),
            ("secondary", scheme.surface_ink, scheme.surface_ink_hover),
            ("outline", scheme.surface, scheme.surface_sunken),
            ("ghost", transparent, scheme.neutral_soft),
            ("danger", scheme.surface, scheme.danger_soft),
        ] {
            let selector = fill(label, rest, rise);
            assert!(
                cx.debug_bounds(Box::leak(selector.clone().into_boxed_str())).is_some(),
                "{selector}"
            );
        }
    }

    #[gpui::test]
    fn each_variant_paints_its_fills(cx: &mut TestAppContext) {
        let cx = open(cx, WindowAppearance::Light);
        assert_variant_fills(cx, &Theme::matcha().light);
    }

    #[gpui::test]
    fn primary_in_dark_paints_the_dark_accent(cx: &mut TestAppContext) {
        let cx = open(cx, WindowAppearance::Dark);
        assert_variant_fills(cx, &Theme::matcha().dark);
    }

    #[gpui::test]
    fn sizes_are_control_heights(cx: &mut TestAppContext) {
        let cx = open(cx, WindowAppearance::Light);
        for (label, height) in [("small", CONTROL_SM), ("primary", CONTROL_MD), ("large", CONTROL_LG)] {
            let selector: &'static str = Box::leak(format!("button {label}").into_boxed_str());
            assert_eq!(cx.debug_bounds(selector).unwrap().size.height, height, "{label}");
        }
    }

    #[gpui::test]
    #[expect(clippy::arithmetic_side_effects, reason = "pixel positions are small")]
    fn an_icon_sits_before_the_label(cx: &mut TestAppContext) {
        let cx = open(cx, WindowAppearance::Light);
        let icon = cx.debug_bounds("button invite people icon").unwrap();
        let label = cx.debug_bounds("button invite people label").unwrap();
        assert_eq!(icon.size.width, ICON_SM);
        assert_eq!(icon.right() + SPACE_2, label.left());
    }

    /// Buttons sized to their labels, each label too long for its 120px
    /// room: one in a column, one in a row.
    struct Cramped;

    /// The column's button label.
    const IN_COLUMN: &str = "use another server for this column";
    /// The row's button label.
    const IN_ROW: &str = "use another server for this row";

    impl Render for Cramped {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            div()
                .child(
                    div()
                        .w(px(120.0))
                        .flex()
                        .flex_col()
                        .items_center()
                        .debug_selector(|| "column".into())
                        .child(Button::new("in-column", IN_COLUMN)),
                )
                .child(
                    div()
                        .w(px(120.0))
                        .flex()
                        .debug_selector(|| "row".into())
                        .child(Button::new("in-row", IN_ROW)),
                )
        }
    }

    #[gpui::test]
    fn a_long_label_stays_inside_its_room(cx: &mut TestAppContext) {
        let (_, cx) = themed_window(cx, WindowAppearance::Light, |_, _| Cramped);
        cx.run_until_parked();
        for (room, label) in [("column", IN_COLUMN), ("row", IN_ROW)] {
            let room_bounds = cx.debug_bounds(Box::leak(room.to_owned().into_boxed_str())).unwrap();
            let button = cx
                .debug_bounds(Box::leak(format!("button {label}").into_boxed_str()))
                .unwrap();
            assert!(
                button.right() <= room_bounds.right(),
                "{room}: {button:?} past {room_bounds:?}"
            );
        }
    }

    #[gpui::test]
    fn a_press_released_outside_lets_go(cx: &mut TestAppContext) {
        cx.update(|cx| cx.set_reduce_motion(true));
        let cx = open(cx, WindowAppearance::Light);
        let resting = cx.debug_bounds("button primary").unwrap();
        cx.simulate_mouse_down(resting.center(), MouseButton::Left, Modifiers::none());
        cx.run_until_parked();
        let pressed = cx.debug_bounds("button primary").unwrap();
        let outside = point(px(900.0), px(600.0));
        assert_ne!(pressed.top(), resting.top(), "the press doesn't show");
        cx.simulate_mouse_move(outside, MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_up(outside, MouseButton::Left, Modifiers::none());
        cx.run_until_parked();
        assert_eq!(cx.debug_bounds("button primary").unwrap().top(), resting.top());
    }

    #[gpui::test]
    fn a_theme_switch_repaints_in_the_new_colours(cx: &mut TestAppContext) {
        let cx = open(cx, WindowAppearance::Light);
        cx.update(|_, cx| Theme::apply(WindowAppearance::Dark, cx));
        cx.run_until_parked();
        assert_variant_fills(cx, &Theme::matcha().dark);
    }
}
