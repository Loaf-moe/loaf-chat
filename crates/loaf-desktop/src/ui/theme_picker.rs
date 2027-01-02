//! The design system's Theme picker: loaf's themes as small pictures of
//! the window, each drawn in its theme's own colours, with one chosen.

use alloc::sync::Arc;

use gpui::{
    AnyElement, App, BoxShadow, ElementId, FontWeight, Hsla, Image, ImageFormat, InteractiveElement as _, IntoElement,
    ParentElement as _, RenderOnce, SharedString, Styled as _, Window, div, img, point, prelude::FluentBuilder as _,
    px,
};
use gpui_component::Colorize as _;

use crate::ui::text::TextStyle;
use crate::ui::theme::{LINE_HAIRLINE, RADIUS_MD, SPACE_2, SPACE_4, Scheme, Theme};

/// How wide a tile and its picture are.
const TILE_WIDTH: f32 = 132.0;

/// How tall a picture is.
const PICTURE_HEIGHT: f32 = 76.0;

/// How far the chosen ring sits off the picture, which is also its width.
const CHOSEN_RING_GAP: f32 = 2.0;

/// How far the chosen ring's outer edge reaches past the picture.
const CHOSEN_RING_REACH: f32 = 4.0;

/// Which side of each theme its picture shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThemeFaces {
    /// The light face: the mode is light.
    Light,
    /// The dark face: the mode is dark.
    Dark,
    /// Both, light at the top left and dark at the bottom right, split
    /// corner to corner: the mode follows the system.
    Both,
}

/// One tile per theme, side by side and wrapping, the chosen one ringed.
#[derive(IntoElement)]
pub struct ThemePicker {
    /// Identifies it for its state.
    id: ElementId,
    /// The themes, in order.
    themes: Vec<Theme>,
    /// The chosen theme's name.
    chosen: &'static str,
    /// Which side of each theme is pictured.
    faces: ThemeFaces,
}

impl ThemePicker {
    /// The choice between `themes`, with `chosen` chosen and each pictured
    /// by `faces`.
    pub fn new(
        id: impl Into<ElementId>,
        themes: impl IntoIterator<Item = Theme>,
        chosen: &Theme,
        faces: ThemeFaces,
    ) -> Self {
        Self {
            id: id.into(),
            themes: themes.into_iter().collect(),
            chosen: chosen.name,
            faces,
        }
    }
}

impl RenderOnce for ThemePicker {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let scheme = *cx.global::<Scheme>();
        let tiles: Vec<AnyElement> = self
            .themes
            .into_iter()
            .map(|theme| tile(&theme, theme.name == self.chosen, self.faces, &scheme))
            .collect();
        div()
            .id(self.id)
            .flex()
            .flex_wrap()
            .items_start()
            .gap(SPACE_4)
            .children(tiles)
    }
}

/// A theme's picture over its name, in lowercase.
fn tile(theme: &Theme, is_chosen: bool, faces: ThemeFaces, scheme: &Scheme) -> AnyElement {
    let ring = |color: Hsla, spread: f32| BoxShadow {
        color,
        offset: point(px(0.0), px(0.0)),
        blur_radius: px(0.0),
        spread_radius: px(spread),
        inset: false,
    };
    // The chosen ring, then the gap in the ground's colour over it.
    let rings = if is_chosen {
        vec![
            ring(scheme.ink, CHOSEN_RING_REACH),
            ring(scheme.surface, CHOSEN_RING_GAP),
        ]
    } else {
        vec![BoxShadow {
            spread_radius: LINE_HAIRLINE,
            ..ring(scheme.border, 0.0)
        }]
    };
    let picture = Arc::new(Image::from_bytes(ImageFormat::Svg, picture(theme, faces).into_bytes()));
    let words = theme.name.to_lowercase();
    let name = format!("theme {words}");
    let chosen_name = format!("{name} chosen");
    let faces_name = format!("{name} pictured {faces:?}");
    TextStyle::BodySm
        .apply(div())
        .debug_selector(move || name)
        .w(px(TILE_WIDTH))
        .flex()
        .flex_col()
        .items_center()
        .gap(SPACE_2)
        .text_color(if is_chosen { scheme.ink } else { scheme.ink_muted })
        .when(is_chosen, |tile| tile.font_weight(FontWeight::SEMIBOLD))
        .child(
            div()
                .debug_selector(move || faces_name)
                .w_full()
                .h(px(PICTURE_HEIGHT))
                .rounded(RADIUS_MD)
                .shadow(rings)
                .child(img(picture).size_full().rounded(RADIUS_MD)),
        )
        .child(
            div()
                .when(is_chosen, |words| words.debug_selector(move || chosen_name))
                .child(SharedString::from(words)),
        )
        .into_any_element()
}

/// The picture of `theme` as an SVG: the face or faces `faces` asks for.
fn picture(theme: &Theme, faces: ThemeFaces) -> String {
    let (light, dark) = (face(&theme.light), face(&theme.dark));
    let drawn = match faces {
        ThemeFaces::Light => light,
        ThemeFaces::Dark => dark,
        ThemeFaces::Both => format!(
            r#"{light}<clipPath id="bottom-right"><polygon points="132,0 132,76 0,76"/></clipPath><g clip-path="url(#bottom-right)">{dark}</g>"#
        ),
    };
    format!(r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 132 76">{drawn}</svg>"#)
}

/// One side of a theme: its `bg`, a `surface` pane from the top left, three
/// `ink` lines and one `accent` dot.
fn face(scheme: &Scheme) -> String {
    let (bg, surface, ink, accent) = (
        scheme.bg.to_hex(),
        scheme.surface.to_hex(),
        scheme.ink.to_hex(),
        scheme.accent.to_hex(),
    );
    format!(
        r#"<rect width="132" height="76" fill="{bg}"/><path d="M12 76V20a6 6 0 0 1 6-6h114v62z" fill="{surface}"/><rect x="22" y="24" width="44" height="5" rx="2.5" fill="{ink}"/><rect x="22" y="35" width="70" height="5" rx="2.5" fill="{ink}" opacity="0.35"/><rect x="22" y="46" width="50" height="5" rx="2.5" fill="{ink}" opacity="0.35"/><circle cx="82" cy="48" r="4" fill="{accent}"/>"#
    )
}

#[cfg(test)]
mod unit_tests {
    use super::*;
    use crate::test_support::{bounds, themed_window};
    use gpui::{Context, IntoElement, Render, TestAppContext, VisualTestContext, Window, WindowAppearance, size};

    /// Matcha and a second theme, one of them chosen.
    struct Themes {
        chosen: fn() -> Theme,
        faces: ThemeFaces,
    }

    /// A second theme to choose between: matcha under another name.
    fn other() -> Theme {
        Theme {
            name: "Other",
            ..Theme::matcha()
        }
    }

    impl Render for Themes {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            ThemePicker::new("themes", [Theme::matcha(), other()], &(self.chosen)(), self.faces)
        }
    }

    fn open(cx: &mut TestAppContext, chosen: fn() -> Theme, faces: ThemeFaces) -> &mut VisualTestContext {
        let (_, cx) = themed_window(cx, WindowAppearance::Light, |_, _| Themes { chosen, faces });
        cx.run_until_parked();
        cx
    }

    #[gpui::test]
    fn only_the_chosen_theme_is_marked(cx: &mut TestAppContext) {
        let cx = open(cx, other, ThemeFaces::Light);

        assert!(cx.debug_bounds("theme other chosen").is_some());
        assert!(cx.debug_bounds("theme matcha chosen").is_none());
    }

    #[gpui::test]
    fn a_theme_is_named_in_lowercase(cx: &mut TestAppContext) {
        let cx = open(cx, Theme::matcha, ThemeFaces::Dark);

        assert!(cx.debug_bounds("theme matcha chosen").is_some());
    }

    #[gpui::test]
    fn tiles_sit_side_by_side_at_the_systems_sizes(cx: &mut TestAppContext) {
        let cx = open(cx, Theme::matcha, ThemeFaces::Both);

        let (matcha, other) = (bounds(cx, "theme matcha"), bounds(cx, "theme other"));
        let picture = bounds(cx, "theme matcha pictured Both");

        assert_eq!(picture.size, size(px(132.0), px(76.0)));
        assert_eq!(matcha.size.width, px(132.0));
        // `space-4` between tiles.
        assert_eq!(other.left(), px(148.0));
        assert_eq!(matcha.right(), px(132.0));
        assert_eq!(other.top(), matcha.top());
    }

    #[test]
    fn one_face_is_drawn_in_that_sides_colours_alone() {
        let theme = Theme::matcha();

        let (light, dark) = (picture(&theme, ThemeFaces::Light), picture(&theme, ThemeFaces::Dark));

        let (light_accent, dark_accent) = (theme.light.accent.to_hex(), theme.dark.accent.to_hex());
        assert!(light.contains(&light_accent) && !light.contains(&dark_accent));
        assert!(dark.contains(&dark_accent) && !dark.contains(&light_accent));
    }

    #[test]
    fn both_faces_draw_light_whole_and_dark_clipped_to_the_bottom_right() {
        let theme = Theme::matcha();

        let both = picture(&theme, ThemeFaces::Both);

        let (light, dark) = (face(&theme.light), face(&theme.dark));
        assert_eq!(
            both,
            format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 132 76">{light}<clipPath id="bottom-right"><polygon points="132,0 132,76 0,76"/></clipPath><g clip-path="url(#bottom-right)">{dark}</g></svg>"#
            )
        );
    }
}
