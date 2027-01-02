//! The design system's Avatar: a person or a room, as a photo or initials.
//! People are round, rooms are rounded squares.

use gpui::{
    App, Hsla, ImageSource, IntoElement, ObjectFit, ParentElement as _, Pixels, RenderOnce, SharedString, Styled as _,
    StyledImage as _, Window, div, img, prelude::FluentBuilder as _, px,
};

use unicode_segmentation::UnicodeSegmentation as _;

use crate::ui::fonts;
use crate::ui::theme::{LINE_FOCUS, RADIUS_FULL, Scheme};

/// Who an avatar shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Shape {
    /// A person: round.
    Person,
    /// A room or space: a rounded square.
    Room,
}

/// An avatar's side.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AvatarSize {
    /// 24.
    Xs,
    /// 32.
    Sm,
    /// 40.
    #[default]
    Md,
    /// 52.
    Lg,
    /// 72.
    Xl,
}

/// What each size sets, worked out ahead.
struct Measure {
    /// The side.
    side: Pixels,
    /// The initials, 40% of the side.
    initials: Pixels,
    /// A room's corner, 28% of the side.
    room_radius: Pixels,
    /// The presence dot, 26% of the side.
    dot: Pixels,
}

impl AvatarSize {
    /// The measurements for this size.
    const fn measure(self) -> Measure {
        let (side, initials, room_radius, dot) = match self {
            Self::Xs => (24.0, 9.6, 6.72, 6.24),
            Self::Sm => (32.0, 12.8, 8.96, 8.32),
            Self::Md => (40.0, 16.0, 11.2, 10.4),
            Self::Lg => (52.0, 20.8, 14.56, 13.52),
            Self::Xl => (72.0, 28.8, 20.16, 18.72),
        };
        Measure {
            side: px(side),
            initials: px(initials),
            room_radius: px(room_radius),
            dot: px(dot),
        }
    }

    /// The side at this size.
    pub(crate) const fn side(self) -> Pixels {
        self.measure().side
    }

    /// A room's corner at this size.
    pub(crate) const fn room_radius(self) -> Pixels {
        self.measure().room_radius
    }
}

/// Whether a person is around, as the dot on their avatar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Presence {
    /// Online.
    Online,
    /// Away.
    Away,
    /// Busy.
    Busy,
}

/// The five fill and initials pairs an avatar picks from by id.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pair {
    /// `neutral-soft` and `ink`.
    Neutral,
    /// `accent-soft` and `accent-strong`.
    Accent,
    /// `surface-ink` and `on-ink`.
    Ink,
    /// `success-soft` and `success`.
    Success,
    /// `warning-soft` and `warning`.
    Warning,
}

impl Pair {
    /// The pair for `id`: the same id always gets the same pair.
    #[must_use]
    pub fn for_id(id: &str) -> Self {
        // FNV-1a: stable across runs and platforms.
        let hash = id.bytes().fold(0x811c_9dc5_u32, |hash, byte| {
            (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193)
        });
        match hash.checked_rem(5) {
            Some(1) => Self::Accent,
            Some(2) => Self::Ink,
            Some(3) => Self::Success,
            Some(4) => Self::Warning,
            _ => Self::Neutral,
        }
    }

    /// The fill and the initials' colour in `scheme`.
    const fn colors(self, scheme: &Scheme) -> (Hsla, Hsla) {
        match self {
            Self::Neutral => (scheme.neutral_soft, scheme.ink),
            Self::Accent => (scheme.accent_soft, scheme.accent_strong),
            Self::Ink => (scheme.surface_ink, scheme.on_ink),
            Self::Success => (scheme.success_soft, scheme.success),
            Self::Warning => (scheme.warning_soft, scheme.warning),
        }
    }
}

/// What an avatar without a photo shows for `name`, falling back to the
/// local part of `id`, then its server:
///
/// - with letters: the first letter of the first two words, or the first
///   two letters of a single word, uppercased;
/// - without letters: its first emoji (or other symbol), whole.
///
/// Empty only when all three are empty.
#[must_use]
pub fn initials(name: &str, id: &str) -> SharedString {
    let unsigiled = id.trim_start_matches(['@', '!', '#']);
    let (local, server) = unsigiled.split_once(':').unwrap_or((unsigiled, ""));
    [name, local, server]
        .into_iter()
        .find(|source| !source.trim().is_empty())
        .map_or_else(String::new, |source| {
            letters(source).unwrap_or_else(|| first_symbol(source))
        })
        .into()
}

/// The initials' letters in `source`, if it has any.
fn letters(source: &str) -> Option<String> {
    let lettered = |text: &str| text.chars().any(char::is_alphanumeric);
    let words: Vec<&str> = source.split_whitespace().filter(|word| lettered(word)).collect();
    let letters: String = match words.as_slice() {
        [first, second, ..] => [first, second]
            .into_iter()
            .filter_map(|word| word.chars().find(|letter| letter.is_alphanumeric()))
            .collect(),
        [only] => only.chars().filter(|letter| letter.is_alphanumeric()).take(2).collect(),
        [] => return None,
    };
    Some(letters.to_uppercase())
}

/// The first symbol in `source` that isn't a space, kept whole however many
/// code points it takes (a family, a flag).
fn first_symbol(source: &str) -> String {
    source
        .graphemes(true)
        .find(|grapheme| !grapheme.trim().is_empty())
        .unwrap_or_default()
        .to_owned()
}

/// A person or a room, as a photo or as initials.
#[derive(IntoElement, Clone)]
pub struct Avatar {
    /// Who it shows: picks the initials' colours.
    id: SharedString,
    /// Their name: gives the initials.
    name: SharedString,
    /// Round for a person, a rounded square for a room.
    shape: Shape,
    /// Their photo, if they have one.
    image: Option<ImageSource>,
    /// How big it is.
    size: AvatarSize,
    /// A person's presence dot, if shown.
    presence: Option<Presence>,
}

impl Avatar {
    /// The round avatar of the person `id`, named `name`.
    pub fn person(id: impl Into<SharedString>, name: impl Into<SharedString>) -> Self {
        Self::new(id.into(), name.into(), Shape::Person)
    }

    /// The rounded-square avatar of the room `id`, named `name`.
    pub fn room(id: impl Into<SharedString>, name: impl Into<SharedString>) -> Self {
        Self::new(id.into(), name.into(), Shape::Room)
    }

    /// An avatar of `shape`.
    const fn new(id: SharedString, name: SharedString, shape: Shape) -> Self {
        Self {
            id,
            name,
            shape,
            image: None,
            size: AvatarSize::Md,
            presence: None,
        }
    }

    /// Shows `image` in place of the initials.
    #[must_use]
    pub fn image(mut self, image: impl Into<ImageSource>) -> Self {
        self.image = Some(image.into());
        self
    }

    /// Sets how big it is.
    #[must_use]
    pub const fn size(mut self, size: AvatarSize) -> Self {
        self.size = size;
        self
    }

    /// Shows a person's presence dot.
    #[must_use]
    pub const fn presence(mut self, presence: Presence) -> Self {
        self.presence = Some(presence);
        self
    }

    /// The fill and initials pair it draws in, picked by its id.
    #[must_use]
    pub fn pair(&self) -> Pair {
        Pair::for_id(&self.id)
    }

    /// The initials this avatar draws: a room's are lowercase, and a 24px
    /// avatar draws only the first.
    fn shown_initials(&self) -> SharedString {
        let all = initials(&self.name, &self.id);
        let cut = match self.size {
            AvatarSize::Xs => all.graphemes(true).next().unwrap_or_default().to_owned(),
            AvatarSize::Sm | AvatarSize::Md | AvatarSize::Lg | AvatarSize::Xl => all.to_string(),
        };
        match self.shape {
            Shape::Person => cut.into(),
            Shape::Room => cut.to_lowercase().into(),
        }
    }
}

impl RenderOnce for Avatar {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let scheme = *cx.global::<Scheme>();
        let measure = self.size.measure();
        let radius = match self.shape {
            Shape::Person => RADIUS_FULL,
            Shape::Room => measure.room_radius,
        };
        let (fill, ink) = self.pair().colors(&scheme);
        let shown = self.shown_initials();
        let face = div()
            .size(measure.side)
            .rounded(radius)
            .overflow_hidden()
            .flex()
            .items_center()
            .justify_center()
            .bg(fill)
            .text_color(ink)
            .font_family(fonts::DISPLAY)
            .font_weight(gpui::FontWeight::SEMIBOLD)
            .text_size(measure.initials);
        let face = match self.image {
            Some(image) => face.child(img(image).size_full().object_fit(ObjectFit::Cover)),
            None => face.child(shown),
        };
        div()
            .relative()
            .flex_none()
            .size(measure.side)
            .child(face)
            .when_some(self.presence, |avatar, presence| {
                let color = match presence {
                    Presence::Online => scheme.success,
                    Presence::Away => scheme.warning,
                    Presence::Busy => scheme.accent,
                };
                avatar.child(
                    div()
                        .absolute()
                        .right_0()
                        .bottom_0()
                        .size(measure.dot)
                        .rounded(RADIUS_FULL)
                        .bg(color)
                        .border(LINE_FOCUS)
                        .border_color(scheme.bg),
                )
            })
    }
}

#[cfg(test)]
mod unit_tests {
    use super::*;

    #[test]
    fn initials_take_two_words() {
        assert_eq!(initials("Mika Tanaka", "@mika:loaf.moe").as_ref(), "MT");
        assert_eq!(initials("game night crew", "!a:loaf.moe").as_ref(), "GN");
    }

    #[test]
    fn one_word_gives_two_letters() {
        assert_eq!(initials("chris", "@chris:loaf.moe").as_ref(), "CH");
    }

    #[test]
    fn initials_survive_odd_ids() {
        assert_eq!(initials("", "@a:x").as_ref(), "A");
        assert_eq!(initials("", "@:x").as_ref(), "X");
    }

    #[test]
    fn a_name_without_letters_shows_its_first_emoji() {
        assert_eq!(initials("🍞", "@bread:x").as_ref(), "🍞");
        assert_eq!(initials("🍞🥐", "@bread:x").as_ref(), "🍞");
        assert_eq!(initials("", "@🍞:x").as_ref(), "🍞");
    }

    #[test]
    fn an_emoji_is_kept_whole() {
        let family = "\u{1f468}\u{200d}\u{1f469}\u{200d}\u{1f467}";
        assert_eq!(initials(family, "@f:x").as_ref(), family);
        assert_eq!(initials("\u{1f1ef}\u{1f1f5}", "@f:x").as_ref(), "\u{1f1ef}\u{1f1f5}");
    }

    #[test]
    fn a_rooms_initials_are_lowercase() {
        assert_eq!(Avatar::room("!f:x", "Family").shown_initials().as_ref(), "fa");
        assert_eq!(Avatar::person("@chris:x", "chris").shown_initials().as_ref(), "CH");
    }

    #[test]
    fn a_24px_avatar_shows_one_initial() {
        let person = Avatar::person("@a:x", "Adalind").size(AvatarSize::Xs);
        assert_eq!(person.shown_initials().as_ref(), "A");
        let room = Avatar::room("!g:x", "Adalind, Myra").size(AvatarSize::Xs);
        assert_eq!(room.shown_initials().as_ref(), "a");
    }

    #[test]
    fn an_emoji_name_stays_whole_at_24px() {
        let bread = Avatar::room("!b:x", "🍞").size(AvatarSize::Xs);
        assert_eq!(bread.shown_initials().as_ref(), "🍞");
        let family = "\u{1f468}\u{200d}\u{1f469}\u{200d}\u{1f467}";
        let person = Avatar::person("@f:x", family).size(AvatarSize::Xs);
        assert_eq!(person.shown_initials().as_ref(), family);
    }

    #[test]
    fn the_same_id_keeps_its_colour() {
        let first = Pair::for_id("@mika:loaf.moe");
        assert_eq!(Pair::for_id("@mika:loaf.moe"), first);
        let all: Vec<_> = ["@a:x", "@b:x", "@c:x", "@d:x", "@e:x", "@f:x"]
            .into_iter()
            .map(Pair::for_id)
            .collect();
        assert!(all.iter().any(|pair| *pair != first), "every id gets the same colour");
    }
}
