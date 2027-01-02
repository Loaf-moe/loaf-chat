//! Settings › appearance: the mode, the theme and the motion, each applied
//! as it is chosen, under a banner while settings.json can't be read or
//! saved.

use alloc::sync::Arc;

use gpui::{App, IntoElement, ParentElement as _, Pixels, RenderOnce, SharedString, Styled as _, Window, div, px};
use loaf_core::settings::{Mode, Motion, Settings, SettingsState};

use crate::messages;
use crate::ui::banner::{Banner, BannerSlot, BannerTone};
use crate::ui::segmented::Segmented;
use crate::ui::text::{Text, TextStyle, Tone};
use crate::ui::theme::{SPACE_1, SPACE_3, SPACE_4, SPACE_6, Theme};
use crate::ui::theme_picker::{ThemeFaces, ThemePicker};

/// How wide each choice of three is.
const CHOICE_WIDTH: Pixels = px(228.0);

/// The room around the theme pictures, for the chosen one's ring.
const RING_ROOM: Pixels = px(4.0);

/// The appearance section for the settings in `state`.
#[derive(IntoElement)]
pub struct AppearanceSection {
    /// The settings chosen, and what went wrong keeping them.
    state: SettingsState,
    /// The app's settings, which a choice goes to.
    settings: Arc<Settings>,
}

impl AppearanceSection {
    /// The section showing `state`, whose choices go to `settings`.
    pub const fn new(state: SettingsState, settings: Arc<Settings>) -> Self {
        Self { state, settings }
    }

    /// A setting's name over the line that explains it, with its choice at
    /// the end.
    fn draw_setting(name: &'static str, line: &'static str, choice: impl IntoElement) -> impl IntoElement {
        div()
            .flex()
            .items_center()
            .gap(SPACE_4)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(SPACE_1)
                    .child(Text::new(TextStyle::TitleSm, name))
                    .child(Text::new(TextStyle::BodySm, line).tone(Tone::Muted)),
            )
            .child(div().flex_none().w(CHOICE_WIDTH).child(choice))
    }
}

/// The faces a theme's picture shows in a mode: system shows both.
impl From<Mode> for ThemeFaces {
    fn from(mode: Mode) -> Self {
        match mode {
            Mode::Light => Self::Light,
            Mode::Dark => Self::Dark,
            Mode::System => Self::Both,
        }
    }
}

impl RenderOnce for AppearanceSection {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let chosen = self.state.chosen;
        let failure = self.state.failure.as_ref().map(|failure| {
            let (title, cause) = messages::settings_failure(failure);
            Banner::new(BannerTone::Danger, title).body(cause)
        });
        let (for_mode, for_motion) = (Arc::clone(&self.settings), self.settings);
        let mode = Segmented::new(
            "mode",
            messages::MODE,
            [
                (Mode::Light, SharedString::new_static(messages::LIGHT)),
                (Mode::Dark, SharedString::new_static(messages::DARK)),
                (Mode::System, SharedString::new_static(messages::SYSTEM)),
            ],
            chosen.mode,
        )
        .on_change(move |mode, _, cx| {
            let settings = Arc::clone(&for_mode);
            cx.background_executor()
                .spawn(async move { settings.set_mode(mode).await })
                .detach();
        });
        let motion = Segmented::new(
            "motion",
            messages::MOTION,
            [
                (Motion::Full, SharedString::new_static(messages::FULL)),
                (Motion::Reduced, SharedString::new_static(messages::REDUCED)),
                (Motion::System, SharedString::new_static(messages::SYSTEM)),
            ],
            chosen.motion,
        )
        .on_change(move |motion, _, cx| {
            let settings = Arc::clone(&for_motion);
            cx.background_executor()
                .spawn(async move { settings.set_motion(motion).await })
                .detach();
        });
        let theme = *cx.global::<Theme>();
        div()
            .flex()
            .flex_col()
            .gap(SPACE_6)
            .p(SPACE_6)
            // Empty, the slot takes no room and no gap.
            .child(BannerSlot::new("settings failure", failure))
            .child(Self::draw_setting(messages::MODE, messages::MODE_LINE, mode))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(SPACE_3)
                    .child(Text::new(TextStyle::TitleSm, messages::THEME))
                    .child(div().p(RING_ROOM).child(ThemePicker::new(
                        "theme",
                        [Theme::matcha()],
                        &theme,
                        chosen.mode.into(),
                    ))),
            )
            .child(Self::draw_setting(messages::MOTION, messages::MOTION_LINE, motion))
    }
}
