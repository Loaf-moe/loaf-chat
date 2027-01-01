//! The settings page: the app's own settings and, while signed in, the
//! call's, over whatever page it was opened from. Back or Escape returns
//! there.

use alloc::sync::Arc;

use gpui::{
    AnyElement, Context, Entity, EventEmitter, FocusHandle, InteractiveElement as _, IntoElement, KeyDownEvent,
    ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Task, Window,
    actions, div, px,
};
#[cfg(all(target_os = "linux", feature = "pipewire"))]
use loaf_core::calls::MicrophoneProcessing;
use loaf_core::settings::{Appearance, DevMode, LinkPreviews, Motion, Settings, SettingsError};

use crate::bridge::{Bridge, ObservedCall, ObservedSettings};
use crate::messages;
use crate::platform::system_settings::SystemAppearance;
use crate::ui::banner::{Banner, BannerTone};
use crate::ui::heading::Heading;
use crate::ui::icon::IconName;
use crate::ui::icon_button::IconButton;
use crate::ui::list_row::ListSection;
use crate::ui::segmented::Segmented;
use crate::ui::surface::Surface;
use crate::ui::switch::Switch;
use crate::ui::text::{Text, TextStyle, Tone};
use crate::ui::theme::{SPACE_2, SPACE_3, SPACE_4, SPACE_8};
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
    if system.reports() {
        Appearance::System
    } else {
        Appearance::Light
    }
}

/// The motion shown before one is picked: the system's where it's
/// reported, full elsewhere.
#[must_use]
pub const fn default_motion(system: &SystemAppearance) -> Motion {
    if system.reports() { Motion::System } else { Motion::Full }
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
    if system.reports() || chosen == Appearance::System {
        offered.push((Appearance::System, messages::SYSTEM.into()));
    }
    offered
}

/// The motions offered: the system's where it's reported, or while it's
/// `chosen`.
fn offered_motion(chosen: Motion, system: &SystemAppearance) -> Vec<(Motion, SharedString)> {
    let mut offered = vec![
        (Motion::Full, messages::FULL.into()),
        (Motion::Reduced, messages::REDUCED.into()),
    ];
    if system.reports() || chosen == Motion::System {
        offered.push((Motion::System, messages::SYSTEM.into()));
    }
    offered
}

/// A setting picked on the page.
#[derive(Clone, Copy)]
enum Pick {
    /// Light, dark or the system's.
    Appearance(Appearance),
    /// Full, reduced or the system's.
    Motion(Motion),
    /// On or off.
    LinkPreviews(LinkPreviews),
    /// On or off.
    DevMode(DevMode),
}

/// Leaving the page, by back or Escape.
pub struct Closed;

/// The settings page.
pub struct SettingsScreen {
    /// Changes the settings.
    settings: Arc<Settings>,
    /// The settings as kept.
    observed: Entity<ObservedSettings>,
    /// The account's call, whose settings are shown too; `None` while no
    /// one is signed in.
    #[cfg_attr(
        not(all(target_os = "linux", feature = "pipewire")),
        expect(dead_code, reason = "only the PipeWire backend's processing is shown")
    )]
    call: Option<Entity<ObservedCall>>,
    /// Why the last change wasn't kept, until the next one is.
    refused: Option<SettingsError>,
    /// Takes Escape.
    focus: FocusHandle,
    /// The change being kept.
    keeping: Option<Task<()>>,
    /// Redraws with each change kept.
    _observing: Subscription,
    /// Redraws with each change of the call's settings.
    _observing_call: Option<Subscription>,
}

impl EventEmitter<Closed> for SettingsScreen {}

impl SettingsScreen {
    /// The page for the bridge's settings and those of `call`, holding the
    /// keyboard.
    pub fn new(call: Option<Entity<ObservedCall>>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let settings = Arc::clone(cx.global::<Bridge>().core().settings());
        let observed = Bridge::observe_settings(&settings, cx);
        let observing = cx.observe(&observed, |_, _, cx| cx.notify());
        let observing_call = call.as_ref().map(|call| cx.observe(call, |_, _, cx| cx.notify()));
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        Self {
            settings,
            observed,
            refused: None,
            focus,
            keeping: None,
            call,
            _observing: observing,
            _observing_call: observing_call,
        }
    }

    /// Keeps `pick`; the window wears it once kept.
    fn pick(&mut self, pick: Pick, cx: &mut Context<Self>) {
        let settings = Arc::clone(&self.settings);
        self.keeping = Some(cx.spawn(async move |this, cx| {
            let kept = match pick {
                Pick::Appearance(appearance) => settings.set_appearance(appearance).await,
                Pick::Motion(motion) => settings.set_motion(motion).await,
                Pick::LinkPreviews(link_previews) => settings.set_link_previews(link_previews).await,
                Pick::DevMode(dev_mode) => settings.set_dev_mode(dev_mode).await,
            };
            drop(this.update(cx, |this, cx| {
                this.refused = kept.err();
                cx.notify();
            }));
        }));
    }

    /// The banners over the sections: why the kept settings couldn't be
    /// read, why the last change wasn't kept, and why the system's
    /// appearance or motion, where chosen, can't be followed.
    fn banners(&self, chosen: Appearance, motion: Motion, system: &SystemAppearance) -> Vec<AnyElement> {
        let unread = self
            .settings
            .load_error()
            .map(|error| (messages::COULDNT_READ_SETTINGS, messages::settings_store_cause(&error)));
        let refused = self.refused.as_ref().map(|SettingsError::Store(error)| {
            (messages::COULDNT_SAVE_SETTINGS, messages::settings_store_cause(error))
        });
        let unfollowed = match system {
            SystemAppearance::Unavailable(why) => [
                (chosen == Appearance::System).then(|| {
                    (
                        messages::CANT_FOLLOW_SYSTEM_APPEARANCE,
                        messages::system_appearance_unavailable(why),
                    )
                }),
                (motion == Motion::System).then(|| {
                    (
                        messages::CANT_FOLLOW_SYSTEM_MOTION,
                        messages::system_motion_unavailable(why),
                    )
                }),
            ],
            SystemAppearance::Window | SystemAppearance::Reported(_) | SystemAppearance::Asking => [None, None],
        }
        .into_iter()
        .flatten()
        .map(|(title, body)| Banner::new(BannerTone::Info, title).body(body).into_any_element());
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
        let picked = self.observed.read(cx).settings().clone();
        let chosen = picked.appearance.unwrap_or_else(|| default_appearance(&system));
        let motion = picked.motion.unwrap_or_else(|| default_motion(&system));
        let banners = self.banners(chosen, motion, &system);
        let this = cx.entity().downgrade();
        let appearance_picker = Segmented::new("appearance", messages::APPEARANCE, offered(chosen, &system), chosen)
            .on_change({
                let this = this.clone();
                move |appearance, _, cx| {
                    drop(this.update(cx, |this, cx| this.pick(Pick::Appearance(appearance), cx)));
                }
            });
        let motion_picker = Segmented::new("motion", messages::MOTION, offered_motion(motion, &system), motion)
            .on_change({
                let this = this.clone();
                move |motion, _, cx| {
                    drop(this.update(cx, |this, cx| this.pick(Pick::Motion(motion), cx)));
                }
            });
        let previews_on = picked.link_previews() == LinkPreviews::On;
        let link_previews =
            Switch::new("link-previews", messages::LINK_PREVIEWS, previews_on).on_toggle(move |on, _, cx| {
                let link_previews = if on { LinkPreviews::On } else { LinkPreviews::Off };
                drop(this.update(cx, |this, cx| this.pick(Pick::LinkPreviews(link_previews), cx)));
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
                    div()
                        .id("settings page")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .flex()
                        .justify_center()
                        // The column is as tall as what it holds, so the
                        // page can scroll past the window's foot.
                        .items_start()
                        .px(SPACE_8)
                        .pb(SPACE_4)
                        .child(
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
                                .child(div().pb(SPACE_4).child(appearance_picker))
                                .child(ListSection::new(messages::MOTION))
                                .child(div().pb(SPACE_4).child(motion_picker))
                                .child(ListSection::new(messages::LINK_PREVIEWS))
                                .child(
                                    div()
                                        .pb(SPACE_4)
                                        .flex()
                                        .flex_col()
                                        .gap(SPACE_2)
                                        .child(link_previews)
                                        .child(
                                            Text::new(TextStyle::BodySm, messages::LINK_PREVIEWS_HINT)
                                                .tone(Tone::Muted),
                                        ),
                                )
                                .children(self.microphone_section(cx))
                                .child(ListSection::new(messages::DEV_MODE))
                                .child(self.dev_mode_section(cx)),
                        ),
                ),
        )
    }
}

impl SettingsScreen {
    /// The switch for the tools for looking inside Loaf, and what it means.
    fn dev_mode_section(&self, cx: &Context<Self>) -> impl IntoElement {
        let on = self.observed.read(cx).settings().dev_mode() == DevMode::On;
        let this = cx.entity().downgrade();
        let switch = Switch::new("dev-mode", messages::DEV_MODE, on).on_toggle(move |on, _, cx| {
            let dev_mode = if on { DevMode::On } else { DevMode::Off };
            drop(this.update(cx, |this, cx| this.pick(Pick::DevMode(dev_mode), cx)));
        });
        div()
            .pb(SPACE_4)
            .flex()
            .flex_col()
            .gap(SPACE_2)
            .child(switch)
            .child(Text::new(TextStyle::BodySm, messages::DEV_MODE_HINT).tone(Tone::Muted))
    }

    /// The microphone's processes, each with its switch, under one for
    /// them all; `None` while no one is signed in.
    #[cfg(all(target_os = "linux", feature = "pipewire"))]
    fn microphone_section(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let call = self.call.clone()?;
        let processing = call.read(cx).settings().microphone_processing;
        let switch = |id: &'static str, label: &'static str, on: bool, change: fn(&mut MicrophoneProcessing, bool)| {
            let call = call.clone();
            Switch::new(id, label, on).on_toggle(move |on, _, cx| {
                let mut changed = processing;
                change(&mut changed, on);
                call.read(cx).set_microphone_processing(changed);
            })
        };
        // Each process holds its state while processing is off.
        let held = !processing.on;
        Some(
            div()
                .flex()
                .flex_col()
                .gap(SPACE_3)
                .child(ListSection::new(messages::MICROPHONE))
                .child(switch(
                    "microphone-processing",
                    messages::MICROPHONE_PROCESSING,
                    processing.on,
                    |processing, on| processing.on = on,
                ))
                .child(
                    switch(
                        "echo-cancellation",
                        messages::ECHO_CANCELLATION,
                        processing.echo_cancellation,
                        |processing, on| processing.echo_cancellation = on,
                    )
                    .disabled(held),
                )
                .child(
                    switch(
                        "high-pass",
                        messages::HIGH_PASS_FILTER,
                        processing.high_pass,
                        |processing, on| processing.high_pass = on,
                    )
                    .disabled(held),
                )
                .child(
                    switch(
                        "noise-suppression",
                        messages::NOISE_SUPPRESSION,
                        processing.noise_suppression,
                        |processing, on| processing.noise_suppression = on,
                    )
                    .disabled(held),
                )
                .child(
                    switch(
                        "gain-control",
                        messages::GAIN_CONTROL,
                        processing.gain_control,
                        |processing, on| processing.gain_control = on,
                    )
                    .disabled(held),
                )
                .into_any_element(),
        )
    }

    /// Nothing: `WebRTC`'s audio device keeps its own processing.
    #[cfg(not(all(target_os = "linux", feature = "pipewire")))]
    #[expect(clippy::unused_self, reason = "the PipeWire build's reads the call")]
    const fn microphone_section(&self, _cx: &Context<Self>) -> Option<AnyElement> {
        None
    }
}

#[cfg(test)]
mod unit_tests {
    use loaf_core::settings::{Appearance, Motion};

    use super::{offered, offered_motion};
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

    /// The motions offered, without their words.
    fn motions(chosen: Motion, system: &SystemAppearance) -> Vec<Motion> {
        offered_motion(chosen, system)
            .into_iter()
            .map(|(choice, _)| choice)
            .collect()
    }

    #[test]
    fn the_systems_motion_is_offered_when_reported() {
        for system in [SystemAppearance::Window, SystemAppearance::Reported(Scheme::Light)] {
            assert_eq!(
                motions(Motion::Full, &system),
                [Motion::Full, Motion::Reduced, Motion::System]
            );
        }
    }

    #[test]
    fn the_systems_motion_isnt_offered_when_unknown_or_unavailable() {
        for system in [
            SystemAppearance::Asking,
            SystemAppearance::Unavailable(Unavailable::NotBuilt),
        ] {
            assert_eq!(motions(Motion::Full, &system), [Motion::Full, Motion::Reduced]);
        }
    }

    #[test]
    fn the_systems_motion_stays_offered_while_picked_and_unavailable() {
        let system = SystemAppearance::Unavailable(Unavailable::NotBuilt);
        assert_eq!(
            motions(Motion::System, &system),
            [Motion::Full, Motion::Reduced, Motion::System]
        );
    }
}
