//! Settings: a dialog over the signed-in app, opened from the title bar's
//! gear or the settings shortcut (⌘, on macOS, Ctrl+, elsewhere), with its
//! sections listed down its side.

mod appearance;

use alloc::sync::Arc;

use gpui::{
    App, Context, Entity, InteractiveElement as _, IntoElement, KeyBinding, ParentElement as _, Pixels, Render, Size,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window, actions, div, px, size,
};

use appearance::AppearanceSection;

use crate::app::Root;
use crate::bridge::{Bridge, ObservedSettings};
use crate::messages;
use crate::ui::button;
use crate::ui::dialog::Dialog;
use crate::ui::icon::IconName;
use crate::ui::icon_button::IconButton;
use crate::ui::list_row::{Lead, ListRow, RowState};
use crate::ui::text::{Text, TextStyle};
use crate::ui::theme::{LINE_HAIRLINE, RADIUS_XL, SPACE_1, SPACE_2, SPACE_3, SPACE_6, Scheme};
use crate::ui::window_chrome;

actions!(loaf, [OpenSettings]);

/// The settings shortcut. (GPUI's `secondary-` modifier needs the host OS
/// passed in, which `KeyBinding::new` doesn't do, so each OS names its own.)
#[cfg(target_os = "macos")]
pub const SETTINGS_KEYSTROKE: &str = "cmd-,";
/// The settings shortcut.
#[cfg(target_os = "linux")]
pub const SETTINGS_KEYSTROKE: &str = "ctrl-,";

/// How big the dialog is, where the window has the room.
const SIZE: Size<Pixels> = size(px(720.0), px(540.0));

/// How wide the list of sections is.
const SECTIONS_WIDTH: Pixels = px(248.0);

/// How tall the header over a section is.
const HEADER_HEIGHT: Pixels = px(64.0);

/// Opens Settings in the app's window on the settings shortcut, whatever
/// has the focus.
pub fn bind_shortcut(cx: &mut App) {
    cx.on_action(|_: &OpenSettings, cx| {
        let Some(window) = cx.windows().first().copied() else {
            return;
        };
        // The key arrives while the window is in use: it is free once this
        // returns.
        cx.defer(move |cx| {
            let opened = window.update(cx, |_, window, cx| {
                let view = gpui_component::Root::read(window, cx).view().clone();
                if let Ok(root) = view.downcast::<Root>() {
                    root.update(cx, |root, cx| root.open_settings(cx));
                }
            });
            if let Err(error) = opened {
                tracing::error!(%error, "couldn't open Settings in the window");
            }
        });
    });
    cx.bind_keys([KeyBinding::new(SETTINGS_KEYSTROKE, OpenSettings, None)]);
}

/// The Settings dialog, closed until asked for.
pub struct SettingsDialog {
    /// Whether it is open.
    open: bool,
    /// The settings chosen, and what went wrong keeping them.
    settings: Entity<ObservedSettings>,
    /// Redraws it when the settings change.
    _observing: Subscription,
}

impl SettingsDialog {
    /// The dialog, closed, following the app's settings.
    pub fn new(cx: &mut Context<Self>) -> Self {
        let kept = Arc::clone(cx.global::<Bridge>().core().settings());
        let settings = Bridge::observe_settings(&kept, cx);
        Self {
            open: false,
            _observing: cx.observe(&settings, |_, _, cx| cx.notify()),
            settings,
        }
    }

    /// Whether it is open.
    pub const fn is_open(&self) -> bool {
        self.open
    }

    /// Opens it.
    pub fn open(&mut self, cx: &mut Context<Self>) {
        self.open = true;
        cx.notify();
    }

    /// Closes it.
    pub fn close(&mut self, cx: &mut Context<Self>) {
        self.open = false;
        cx.notify();
    }

    /// Opens it when closed, and closes it when open.
    fn toggle(&mut self, cx: &mut Context<Self>) {
        self.open = !self.open;
        cx.notify();
    }
}

impl Render for SettingsDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let scheme = *cx.global::<Scheme>();
        let sections = div()
            .flex_none()
            .w(SECTIONS_WIDTH)
            .h_full()
            .flex()
            .flex_col()
            .gap(SPACE_1)
            .px(SPACE_2)
            .py(SPACE_3)
            .bg(scheme.bg)
            // The dialog's corners, which its ground doesn't clip to.
            .rounded_tl(RADIUS_XL)
            .rounded_bl(RADIUS_XL)
            .border_r(LINE_HAIRLINE)
            .border_color(scheme.border)
            .child(
                ListRow::new("appearance", messages::APPEARANCE)
                    .lead(Lead::Icon(IconName::Palette))
                    .state(RowState::Selected),
            );
        let header = div()
            .flex_none()
            .h(HEADER_HEIGHT)
            .flex()
            .items_center()
            .gap(SPACE_2)
            .pl(SPACE_6)
            .pr(SPACE_3)
            .border_b(LINE_HAIRLINE)
            .border_color(scheme.border)
            .child(
                div()
                    .flex_1()
                    .child(Text::new(TextStyle::TitleMd, messages::APPEARANCE)),
            )
            .child(
                IconButton::new("close settings", IconName::Close, messages::CLOSE_SETTINGS)
                    .size(button::Size::Sm)
                    .on_click(cx.listener(|this, _, _, cx| this.close(cx))),
            );
        let kept = Arc::clone(cx.global::<Bridge>().core().settings());
        let section = AppearanceSection::new(self.settings.read(cx).state().clone(), kept);
        let content = div().flex_1().min_w_0().h_full().flex().flex_col().child(header).child(
            div()
                .id("settings section")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .child(section),
        );
        let dialog = cx.entity().downgrade();
        Dialog::new(
            "settings",
            messages::SETTINGS,
            SIZE,
            div().size_full().flex().child(sections).child(content),
        )
        .open(self.open)
        .below(window_chrome::HEIGHT)
        .on_close(move |_, cx| {
            // A dialog already gone has nothing to close.
            drop(dialog.update(cx, SettingsDialog::close));
        })
    }
}

/// The title bar's gear: it opens Settings, is active while Settings is
/// open, and closes it again.
pub struct SettingsButton {
    /// The dialog it opens.
    dialog: Entity<SettingsDialog>,
    /// Redraws it when the dialog opens or closes.
    _observing: Subscription,
}

impl SettingsButton {
    /// The gear for `dialog`.
    pub fn new(dialog: Entity<SettingsDialog>, cx: &mut Context<Self>) -> Self {
        Self {
            _observing: cx.observe(&dialog, |_, _, cx| cx.notify()),
            dialog,
        }
    }
}

impl Render for SettingsButton {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let dialog = self.dialog.clone();
        IconButton::new("settings", IconName::Settings, messages::SETTINGS)
            .size(button::Size::Sm)
            .active(self.dialog.read(cx).is_open())
            .on_click(move |_, _, cx| dialog.update(cx, SettingsDialog::toggle))
    }
}
