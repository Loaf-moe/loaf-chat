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

/// The appearance shown until one is picked: the system's on macOS, light
/// on Linux, where the app reads no system appearance.
#[cfg(target_os = "macos")]
pub const DEFAULT_APPEARANCE: Appearance = Appearance::System;
/// The appearance shown until one is picked.
#[cfg(target_os = "linux")]
pub const DEFAULT_APPEARANCE: Appearance = Appearance::Light;

/// The gear that opens settings.
pub fn gear() -> IconButton {
    IconButton::new("settings", IconName::Settings, messages::SETTINGS)
        .on_click(|_, window, cx| window.dispatch_action(Box::new(OpenSettings), cx))
}

/// The appearances offered, ending with `chosen` if it isn't among them.
fn offered(chosen: Appearance) -> Vec<(Appearance, SharedString)> {
    let mut offered = vec![
        (Appearance::Light, messages::LIGHT.into()),
        (Appearance::Dark, messages::DARK.into()),
    ];
    if cfg!(target_os = "macos") || chosen == Appearance::System {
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
    /// read, and why the last change wasn't kept.
    fn banners(&self) -> Vec<AnyElement> {
        let unread = self
            .settings
            .load_error()
            .map(|error| (messages::COULDNT_READ_SETTINGS, messages::settings_store_cause(&error)));
        let refused = self.refused.as_ref().map(|SettingsError::Store(error)| {
            (messages::COULDNT_SAVE_SETTINGS, messages::settings_store_cause(error))
        });
        unread
            .into_iter()
            .chain(refused)
            .map(|(title, body)| Banner::new(BannerTone::Danger, title).body(body).into_any_element())
            .collect()
    }
}

impl Render for SettingsScreen {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let chosen = self
            .observed
            .read(cx)
            .settings()
            .appearance
            .unwrap_or(DEFAULT_APPEARANCE);
        let picker = Segmented::new("appearance", messages::APPEARANCE, offered(chosen), chosen).on_change({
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
                            .children(self.banners())
                            .child(ListSection::new(messages::APPEARANCE).first(true))
                            .child(div().pb(SPACE_4).child(picker)),
                    ),
                ),
        )
    }
}
