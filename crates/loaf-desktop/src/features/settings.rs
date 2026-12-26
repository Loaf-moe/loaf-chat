//! The settings page: the app's own settings, over whatever page it was
//! opened from. Back or Escape returns there.

use alloc::sync::Arc;

use gpui::{
    AnyElement, Context, Entity, EventEmitter, FocusHandle, InteractiveElement as _, IntoElement, KeyDownEvent,
    ParentElement as _, Render, SharedString, Styled as _, Subscription, Task, Window, actions, div, px,
};
use loaf_core::settings::{Appearance, Settings, SettingsError};

use crate::bridge::{Bridge, ObservedSettings};
use crate::messages;
use crate::platform::system_settings::SystemAppearance;
use crate::ui::banner::{Banner, BannerTone};
use crate::ui::heading::Heading;
use crate::ui::icon::IconName;
use crate::ui::icon_button::IconButton;
use crate::ui::list_row::ListSection;
use crate::ui::segmented::Segmented;
use crate::ui::surface::Surface;
use crate::ui::text::TextStyle;
use crate::ui::theme::{SPACE_3, SPACE_4, SPACE_8};
use crate::ui::window_chrome::TitleBarRow;

actions!(loaf, [OpenSettings]);

/// The shortcut that opens settings.
#[cfg(target_os = "macos")]
pub const SETTINGS_KEYSTROKE: &str = "cmd-,";
/// The shortcut that opens settings.
#[cfg(target_os = "linux")]
pub const SETTINGS_KEYSTROKE: &str = "ctrl-,";

/// The column's width.
const COLUMN: f32 = 480.0;

/// The appearance shown until one is picked: the system's where it's
/// reported, else light.
#[must_use]
pub const fn default_appearance(system: &SystemAppearance) -> Appearance {
    match system {
        SystemAppearance::Window | SystemAppearance::Reported(_) => Appearance::System,
        SystemAppearance::Asking | SystemAppearance::Unavailable(_) => Appearance::Light,
    }
}

/// The gear that opens settings.
pub fn gear() -> IconButton {
    IconButton::new("settings", IconName::Settings, messages::SETTINGS)
        .on_click(|_, window, cx| window.dispatch_action(Box::new(OpenSettings), cx))
}

/// The appearances offered: the system's where it's reported, or while it's
/// `chosen`.
fn offered(chosen: Appearance, system: &SystemAppearance) -> Vec<(Appearance, SharedString)> {
    let mut offered = vec![
        (Appearance::Light, messages::LIGHT.into()),
        (Appearance::Dark, messages::DARK.into()),
    ];
    let reported = matches!(system, SystemAppearance::Window | SystemAppearance::Reported(_));
    if reported || chosen == Appearance::System {
        offered.push((Appearance::System, messages::SYSTEM.into()));
    }
    offered
}

/// Leaving the page, by back or Escape.
pub struct Closed;

/// The settings page.
pub struct SettingsScreen {
    /// Changes the settings.
    settings: Arc<Settings>,
    /// The settings as kept.
    observed: Entity<ObservedSettings>,
    /// Why the last change wasn't kept, until the next one is.
    refused: Option<SettingsError>,
    /// Takes Escape.
    focus: FocusHandle,
    /// The change being kept.
    keeping: Option<Task<()>>,
    /// Redraws with each change kept.
    _observing: Subscription,
}

impl EventEmitter<Closed> for SettingsScreen {}

impl SettingsScreen {
    /// The page for the bridge's settings, holding the keyboard.
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let settings = Arc::clone(cx.global::<Bridge>().core().settings());
        let observed = Bridge::observe_settings(&settings, cx);
        let observing = cx.observe(&observed, |_, _, cx| cx.notify());
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        Self {
            settings,
            observed,
            refused: None,
            focus,
            keeping: None,
            _observing: observing,
        }
    }

    /// Keeps `appearance`; the window wears it once kept.
    fn pick(&mut self, appearance: Appearance, cx: &mut Context<Self>) {
        let settings = Arc::clone(&self.settings);
        self.keeping = Some(cx.spawn(async move |this, cx| {
            let kept = settings.set_appearance(appearance).await;
            drop(this.update(cx, |this, cx| {
                this.refused = kept.err();
                cx.notify();
            }));
        }));
    }

    /// The banners over the sections: why the kept settings couldn't be
    /// read, why the last change wasn't kept, and why the system's
    /// appearance, `chosen`, can't be followed.
    fn banners(&self, chosen: Appearance, system: &SystemAppearance) -> Vec<AnyElement> {
        let unread = self
            .settings
            .load_error()
            .map(|error| (messages::COULDNT_READ_SETTINGS, messages::settings_store_cause(&error)));
        let refused = self.refused.as_ref().map(|SettingsError::Store(error)| {
            (messages::COULDNT_SAVE_SETTINGS, messages::settings_store_cause(error))
        });
        let unfollowed = match system {
            SystemAppearance::Unavailable(why) if chosen == Appearance::System => Some(
                Banner::new(BannerTone::Info, messages::CANT_FOLLOW_SYSTEM_APPEARANCE)
                    .body(messages::system_appearance_unavailable(why))
                    .into_any_element(),
            ),
            SystemAppearance::Unavailable(_)
            | SystemAppearance::Window
            | SystemAppearance::Reported(_)
            | SystemAppearance::Asking => None,
        };
        unread
            .into_iter()
            .chain(refused)
            .map(|(title, body)| Banner::new(BannerTone::Danger, title).body(body).into_any_element())
            .chain(unfollowed)
            .collect()
    }
}

impl Render for SettingsScreen {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let system = cx.global::<SystemAppearance>().clone();
        let chosen = self
            .observed
            .read(cx)
            .settings()
            .appearance
            .unwrap_or_else(|| default_appearance(&system));
        let banners = self.banners(chosen, &system);
        let picker = Segmented::new("appearance", messages::APPEARANCE, offered(chosen, &system), chosen).on_change({
            let this = cx.entity().downgrade();
            move |appearance, _, cx| {
                drop(this.update(cx, |this, cx| this.pick(appearance, cx)));
            }
        });
        Surface::new(
            div()
                .track_focus(&self.focus)
                .on_key_down(cx.listener(|_, event: &KeyDownEvent, _, cx| {
                    if event.keystroke.key == "escape" {
                        cx.emit(Closed);
                    }
                }))
                .size_full()
                .flex()
                .flex_col()
                .child(TitleBarRow)
                .child(
                    div().flex_1().flex().justify_center().px(SPACE_8).child(
                        div()
                            .w_full()
                            .max_w(px(COLUMN))
                            .flex()
                            .flex_col()
                            .gap(SPACE_3)
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(SPACE_3)
                                    .child(
                                        IconButton::new("back", IconName::ArrowLeft, messages::BACK)
                                            .on_click(cx.listener(|_, _, _, cx| cx.emit(Closed))),
                                    )
                                    .child(Heading::new(TextStyle::TitleLg, messages::SETTINGS)),
                            )
                            .children(banners)
                            .child(ListSection::new(messages::APPEARANCE).first(true))
                            .child(div().pb(SPACE_4).child(picker)),
                    ),
                ),
        )
    }
}

#[cfg(test)]
mod unit_tests {
    use loaf_core::settings::Appearance;

    use super::offered;
    use crate::platform::system_settings::{Scheme, SystemAppearance, Unavailable};

    /// The appearances offered, without their words.
    fn choices(chosen: Appearance, system: &SystemAppearance) -> Vec<Appearance> {
        offered(chosen, system).into_iter().map(|(choice, _)| choice).collect()
    }

    #[test]
    fn the_systems_appearance_is_offered_when_reported() {
        for system in [SystemAppearance::Window, SystemAppearance::Reported(Scheme::Dark)] {
            assert_eq!(
                choices(Appearance::Light, &system),
                [Appearance::Light, Appearance::Dark, Appearance::System]
            );
        }
    }

    #[test]
    fn the_systems_appearance_isnt_offered_when_unknown_or_unavailable() {
        for system in [
            SystemAppearance::Asking,
            SystemAppearance::Unavailable(Unavailable::NotBuilt),
        ] {
            assert_eq!(
                choices(Appearance::Light, &system),
                [Appearance::Light, Appearance::Dark]
            );
        }
    }

    #[test]
    fn the_systems_appearance_stays_offered_while_picked_and_unavailable() {
        let system = SystemAppearance::Unavailable(Unavailable::NotBuilt);
        assert_eq!(
            choices(Appearance::System, &system),
            [Appearance::Light, Appearance::Dark, Appearance::System]
        );
    }
}
