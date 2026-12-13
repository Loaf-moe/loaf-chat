//! The design system's Banner: an inline message about the state of the
//! screen it sits on. It arrives by fading in while rising.

use gpui::{
    App, ClickEvent, Hsla, InteractiveElement as _, IntoElement, ParentElement as _, RenderOnce, SharedString,
    Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::{Colorize as _, Icon, IconName};

use crate::ui::button::Size;
use crate::ui::icon_button::IconButton;
use crate::ui::motion::arrive::Arrive;
use crate::ui::selectable_text::SelectableText;
use crate::ui::text::{TextStyle, Tone};
use crate::ui::theme::{ICON_MD, RADIUS_LG, SPACE_3, SPACE_4, Scheme};

/// What a dismissal runs.
type OnDismiss = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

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

impl BannerTone {
    /// The fill and the icon's colour in `scheme`.
    const fn colors(self, scheme: &Scheme) -> (Hsla, Hsla) {
        match self {
            Self::Info => (scheme.neutral_soft, scheme.ink),
            Self::Success => (scheme.success_soft, scheme.success),
            Self::Warning => (scheme.warning_soft, scheme.warning),
            Self::Danger => (scheme.danger_soft, scheme.danger),
        }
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
#[derive(IntoElement)]
pub struct Banner {
    /// What it says about the screen.
    tone: BannerTone,
    /// The title.
    title: SharedString,
    /// The line under the title, if any.
    body: Option<SharedString>,
    /// An icon in place of the tone's, if any.
    icon: Option<IconName>,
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
            on_dismiss: None,
        }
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
        self.on_dismiss = Some(Box::new(handler));
        self
    }
}

impl RenderOnce for Banner {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let scheme = *cx.global::<Scheme>();
        let (fill, ink) = self.tone.colors(&scheme);
        let title = self.title.clone();
        let fill_name = format!("banner {title} fill {}", fill.to_hex());
        let error_name = (self.tone == BannerTone::Danger).then(|| match &self.body {
            Some(body) => format!("error: {title} {body}"),
            None => format!("error: {title}"),
        });
        let banner = div()
            .debug_selector(move || fill_name)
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
                    .when_some(error_name, |content, name| content.debug_selector(move || name))
                    .child(SelectableText::new(
                        SharedString::from(format!("banner title {title}")),
                        TextStyle::TitleSm,
                        self.title,
                    ))
                    .when_some(self.body, |content, body| {
                        let name = format!("banner body: {body}");
                        content.child(
                            div().debug_selector(move || name).child(
                                SelectableText::new(
                                    SharedString::from(format!("banner body {title}")),
                                    TextStyle::BodySm,
                                    body,
                                )
                                .tone(Tone::Body),
                            ),
                        )
                    }),
            )
            .when_some(self.on_dismiss, |banner, handler| {
                banner.child(
                    IconButton::new(
                        SharedString::from(format!("dismiss {title}")),
                        IconName::Close,
                        "dismiss",
                    )
                    .size(Size::Sm)
                    .on_click(handler),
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

    use super::*;
    use crate::test_support::themed_window;
    use crate::ui::theme::Theme;

    /// A danger banner with a body, and an info banner without.
    struct Banners;

    impl Render for Banners {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            div()
                .w_80()
                .child(TextSelectionLayer)
                .child(
                    Banner::new(BannerTone::Danger, "can't reach loaf.example")
                        .body("Check your connection, then try again."),
                )
                .child(Banner::new(BannerTone::Info, "you're up to date"))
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

    #[gpui::test]
    fn a_danger_banner_rests_on_danger_soft(cx: &mut TestAppContext) {
        let cx = open(cx);
        let fill = Theme::matcha().light.danger_soft.to_hex();
        assert!(shown(cx, format!("banner can't reach loaf.example fill {fill}")));
    }

    #[gpui::test]
    fn a_danger_banner_reads_as_an_error(cx: &mut TestAppContext) {
        let cx = open(cx);
        assert!(shown(
            cx,
            "error: can't reach loaf.example Check your connection, then try again.".into()
        ));
    }

    #[gpui::test]
    fn an_info_banner_rests_on_neutral_soft(cx: &mut TestAppContext) {
        let cx = open(cx);
        let fill = Theme::matcha().light.neutral_soft.to_hex();
        assert!(shown(cx, format!("banner you're up to date fill {fill}")));
    }
}
