//! Round, icon-only buttons for toolbars, composers and rows.

use gpui::{
    App, ClickEvent, ElementId, Hsla, InteractiveElement as _, IntoElement, MouseButton, ParentElement as _, Pixels,
    RenderOnce, SharedString, StatefulInteractiveElement as _, Styled as _, Transformation, Window, div,
    prelude::FluentBuilder as _, size,
};
use gpui_component::tooltip::Tooltip;
use gpui_component::{Colorize as _, Icon};
use gpui_kit_assets::IconName;

pub use crate::ui::button::Size;
use crate::ui::focus_ring::focus_ring;
use crate::ui::motion::feel::{Frame, use_feel};
use crate::ui::motion::rise::RiseFill;
use crate::ui::theme::{ICON_LG, ICON_MD, ICON_SM, LINE_CONTROL, OPACITY_DISABLED, RADIUS_FULL, Scheme, Shadow};

/// What a click runs.
type OnClick = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

/// How an icon button looks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum IconVariant {
    /// No fill; `neutral-soft` on hover and when active.
    #[default]
    Ghost,
    /// `surface` with a `border-strong` edge.
    Outline,
    /// Ink.
    Solid,
    /// Terracotta: send, and the one primary icon action per view.
    Accent,
}

/// An icon button's colours in a scheme.
struct Paint {
    /// The fill at rest.
    rest: Hsla,
    /// The fill that rises on hover.
    rise: Hsla,
    /// The icon.
    ink: Hsla,
    /// The edge, if it has one.
    edge: Option<Hsla>,
    /// The shadow under it, if it has one.
    shadow: Option<Shadow>,
}

impl Paint {
    /// `variant`'s colours in `scheme`; an active ghost rests on its hover fill.
    fn new(variant: IconVariant, active: bool, scheme: &Scheme) -> Self {
        match variant {
            IconVariant::Ghost => Self {
                rest: if active {
                    scheme.neutral_soft
                } else {
                    Hsla::transparent_black()
                },
                rise: scheme.neutral_soft,
                ink: scheme.ink,
                edge: None,
                shadow: None,
            },
            IconVariant::Outline => Self {
                rest: scheme.surface,
                rise: scheme.surface_sunken,
                ink: scheme.ink,
                edge: Some(scheme.border_strong),
                shadow: None,
            },
            IconVariant::Solid => Self {
                rest: scheme.surface_ink,
                rise: scheme.surface_ink_hover,
                ink: scheme.on_ink,
                edge: None,
                shadow: None,
            },
            IconVariant::Accent => Self {
                rest: scheme.accent,
                rise: scheme.accent_strong,
                ink: scheme.on_accent,
                edge: None,
                shadow: Some(scheme.shadow_accent),
            },
        }
    }
}

/// The icon size that goes with a control size.
const fn icon_size(size: Size) -> Pixels {
    match size {
        Size::Sm => ICON_SM,
        Size::Md => ICON_MD,
        Size::Lg => ICON_LG,
    }
}

/// A round button holding one icon, labelled by a tooltip.
#[derive(IntoElement)]
pub struct IconButton {
    /// Identifies it for clicks, its state and tests.
    id: ElementId,
    /// The icon.
    icon: IconName,
    /// What it does, shown as its tooltip.
    label: SharedString,
    /// How it looks.
    variant: IconVariant,
    /// How big it is.
    size: Size,
    /// Showing as on: a ghost rests on its hover fill.
    active: bool,
    /// Faded and ignoring clicks.
    disabled: bool,
    /// What a click runs.
    on_click: Option<OnClick>,
}

impl IconButton {
    /// A medium ghost button showing `icon`, labelled `label`.
    pub fn new(id: impl Into<ElementId>, icon: impl Into<IconName>, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            icon: icon.into(),
            label: label.into(),
            variant: IconVariant::Ghost,
            size: Size::Md,
            active: false,
            disabled: false,
            on_click: None,
        }
    }

    /// Sets how it looks.
    #[must_use]
    pub const fn variant(mut self, variant: IconVariant) -> Self {
        self.variant = variant;
        self
    }

    /// Sets how big it is.
    #[must_use]
    pub const fn size(mut self, size: Size) -> Self {
        self.size = size;
        self
    }

    /// Shows it as on.
    #[must_use]
    pub const fn active(mut self, active: bool) -> Self {
        self.active = active;
        self
    }

    /// Fades it out; clicks do nothing.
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

impl RenderOnce for IconButton {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let scheme = *cx.global::<Scheme>();
        let paint = Paint::new(self.variant, self.active, &scheme);
        let feel = use_feel(&self.id, window, cx);
        let frame = Frame::now(&feel, window, cx);
        let live = !self.disabled;
        let side = self.size.height();
        let label = self.label.clone();
        let tip = self.label.clone();
        let fill_selector = format!(
            "icon-button {} fill {} rise {}",
            self.label,
            paint.rest.to_hex(),
            paint.rise.to_hex()
        );
        let shadows: Vec<_> = paint.shadow.map(Into::into).into_iter().collect();
        let mut focused = focus_ring(&scheme);
        focused.extend(shadows.iter().cloned());
        let (hover_feel, down_feel, up_feel, out_feel) = (feel.clone(), feel.clone(), feel.clone(), feel);
        let scale = frame.spring_scale();

        div()
            .id(self.id)
            .debug_selector(move || format!("icon-button {label}"))
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(side)
            .rounded(RADIUS_FULL)
            .shadow(shadows)
            .when_some(paint.edge, |button, edge| {
                button.border(LINE_CONTROL).border_color(edge)
            })
            .when(!live, |button| button.opacity(OPACITY_DISABLED))
            .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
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
                            feel.spring(true);
                            cx.notify();
                        });
                    })
                    .on_mouse_up(MouseButton::Left, move |_, _, cx| {
                        up_feel.update(cx, |feel, cx| {
                            feel.spring(false);
                            cx.notify();
                        });
                    })
                    // A press dragged off and let go elsewhere lets go too.
                    .on_mouse_up_out(MouseButton::Left, move |_, _, cx| {
                        out_feel.update(cx, |feel, cx| {
                            feel.spring(false);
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
                    .inset(frame.spring_inset()),
                ),
            )
            .child(
                Icon::new(self.icon)
                    .size(icon_size(self.size))
                    .text_color(paint.ink)
                    .transform(Transformation::scale(size(scale, scale))),
            )
    }
}

#[cfg(test)]
mod unit_tests {
    use gpui::{Context, IntoElement, Render, TestAppContext, VisualTestContext, Window, WindowAppearance, div};
    use gpui_component::IconName;

    use super::*;
    use crate::test_support::themed_window;
    use crate::ui::theme::{CONTROL_LG, CONTROL_MD, CONTROL_SM, Theme};

    /// Icon buttons of each kind.
    struct IconButtons;

    impl Render for IconButtons {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            div()
                .child(IconButton::new("send", IconName::ArrowUp, "send").variant(IconVariant::Accent))
                .child(IconButton::new("close", IconName::Close, "close").active(true))
                .child(IconButton::new("small", IconName::Plus, "small").size(Size::Sm))
                .child(IconButton::new("large", IconName::Plus, "large").size(Size::Lg))
        }
    }

    /// Opens the icon buttons in light.
    fn open(cx: &mut TestAppContext) -> &mut VisualTestContext {
        let (_, cx) = themed_window(cx, WindowAppearance::Light, |_, _| IconButtons);
        cx.run_until_parked();
        cx
    }

    /// Whether an element carries `selector`.
    fn shown(cx: &mut VisualTestContext, selector: String) -> bool {
        cx.debug_bounds(Box::leak(selector.into_boxed_str())).is_some()
    }

    #[gpui::test]
    fn accent_paints_the_accent(cx: &mut TestAppContext) {
        let cx = open(cx);
        let scheme = Theme::matcha().light;
        assert!(shown(
            cx,
            format!(
                "icon-button send fill {} rise {}",
                scheme.accent.to_hex(),
                scheme.accent_strong.to_hex()
            )
        ));
    }

    #[gpui::test]
    fn an_active_ghost_rests_on_neutral_soft(cx: &mut TestAppContext) {
        let cx = open(cx);
        let scheme = Theme::matcha().light;
        assert!(shown(
            cx,
            format!(
                "icon-button close fill {} rise {}",
                scheme.neutral_soft.to_hex(),
                scheme.neutral_soft.to_hex()
            )
        ));
    }

    #[gpui::test]
    fn sizes_are_square_controls(cx: &mut TestAppContext) {
        let cx = open(cx);
        for (label, side) in [("small", CONTROL_SM), ("send", CONTROL_MD), ("large", CONTROL_LG)] {
            let bounds = cx
                .debug_bounds(Box::leak(format!("icon-button {label}").into_boxed_str()))
                .unwrap();
            assert_eq!((bounds.size.width, bounds.size.height), (side, side), "{label}");
        }
    }
}
