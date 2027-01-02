//! Settings: a dialog over the signed-in app, opened from the title bar's
//! gear or the settings shortcut (⌘, on macOS, Ctrl+, elsewhere), with its
//! sections listed down its side.

mod appearance;
mod updates;

use alloc::sync::Arc;

use gpui::{
    App, Context, Entity, InteractiveElement as _, IntoElement, KeyBinding, ParentElement as _, Pixels, Render,
    SharedString, Size, StatefulInteractiveElement as _, Styled as _, Subscription, Window, actions, div, px, size,
};

use appearance::AppearanceSection;
use loaf_core::session::UserId;
use loaf_core::settings::Settings;
use updates::UpdatesSection;

use crate::app::Root;
use crate::bridge::{Bridge, ObservedProfile, ObservedSettings};
use crate::messages;
use crate::ui::avatar::{Avatar, AvatarSize};
use crate::ui::button;
use crate::ui::dialog::Dialog;
use crate::ui::icon::IconName;
use crate::ui::icon_button::IconButton;
use crate::ui::list_row::{Lead, ListRow, RowState};
use crate::ui::text::{Text, TextStyle, Tone};
use crate::ui::theme::{LINE_HAIRLINE, RADIUS_XL, SPACE_1, SPACE_2, SPACE_3, SPACE_4, SPACE_6, Scheme};
use crate::ui::window_chrome;
use crate::updates::Updates;

actions!(loaf, [OpenSettings]);

/// The settings shortcut. (GPUI's `secondary-` modifier needs the host OS
/// passed in, which `KeyBinding::new` doesn't do, so each OS names its own.)
#[cfg(target_os = "macos")]
pub const SETTINGS_KEYSTROKE: &str = "cmd-,";
/// The settings shortcut.
#[cfg(not(target_os = "macos"))]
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
        let Some(window) = cx.active_window().or_else(|| cx.windows().first().copied()) else {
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

/// A section of Settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Section {
    /// The mode, the theme and the motion.
    Appearance,
    /// The release this build is, and the updater.
    Updates,
}

impl Section {
    /// Its name, in the list and over its content.
    const fn name(self) -> &'static str {
        match self {
            Self::Appearance => messages::APPEARANCE,
            Self::Updates => messages::UPDATES,
        }
    }

    /// Its icon in the list.
    const fn icon(self) -> IconName {
        match self {
            Self::Appearance => IconName::Palette,
            Self::Updates => IconName::Download,
        }
    }
}

/// The Settings dialog, closed until asked for.
pub struct SettingsDialog {
    /// Whether it is open.
    open: bool,
    /// The section on show.
    section: Section,
    /// Whose settings these are.
    user: UserId,
    /// The account's profile, for the name over the sections.
    profile: Entity<ObservedProfile>,
    /// The app's settings, which a choice goes to.
    kept: Arc<Settings>,
    /// The settings chosen, and what went wrong keeping them.
    settings: Entity<ObservedSettings>,
    /// Redraws it when the settings, the profile or the updater change.
    _observing: [Subscription; 3],
}

impl SettingsDialog {
    /// The dialog for `user`, closed, following the app's settings.
    pub fn new(user: UserId, profile: Entity<ObservedProfile>, cx: &mut Context<Self>) -> Self {
        let kept = Arc::clone(cx.global::<Bridge>().core().settings());
        let settings = Bridge::observe_settings(&kept, cx);
        Self {
            open: false,
            section: Section::Appearance,
            user,
            _observing: [
                cx.observe(&settings, |_, _, cx| cx.notify()),
                cx.observe(&profile, |_, _, cx| cx.notify()),
                cx.observe_global::<Updates>(|_, cx| cx.notify()),
            ],
            profile,
            kept,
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

    /// The sections this build has: updates only where it updates itself.
    fn sections(cx: &App) -> impl Iterator<Item = Section> {
        [Section::Appearance]
            .into_iter()
            .chain(cx.has_global::<Updates>().then_some(Section::Updates))
    }

    /// The section on show: appearance where the one chosen isn't listed.
    fn shown_section(&self, cx: &App) -> Section {
        if Self::sections(cx).any(|section| section == self.section) {
            self.section
        } else {
            Section::Appearance
        }
    }

    /// Whose settings these are: the avatar beside the name and the user id.
    fn draw_profile(&self, scheme: &Scheme, cx: &App) -> impl IntoElement + use<> {
        let user: SharedString = self.user.as_str().to_owned().into();
        let name: SharedString = self.profile.read(cx).profile().shown_name(&self.user).to_owned().into();
        div()
            .flex_none()
            .h(HEADER_HEIGHT)
            .flex()
            .items_center()
            .gap(SPACE_3)
            .pl(SPACE_4)
            .pr(SPACE_2)
            .border_b(LINE_HAIRLINE)
            .border_color(scheme.border)
            .child(Avatar::person(user.clone(), name.clone()).size(AvatarSize::Sm))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .child(div().min_w_0().truncate().child(Text::new(TextStyle::TitleSm, name)))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .child(Text::new(TextStyle::Code, user).tone(Tone::Muted)),
                    ),
            )
    }

    /// The list of sections, the one on show selected.
    fn draw_sections(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let shown = self.shown_section(cx);
        let rows = Self::sections(cx).map(|section| {
            ListRow::new(section.name(), section.name())
                .lead(Lead::Icon(section.icon()))
                .state(if section == shown {
                    RowState::Selected
                } else {
                    RowState::Plain
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.section = section;
                    cx.notify();
                }))
        });
        div()
            .flex()
            .flex_col()
            .gap(SPACE_1)
            .px(SPACE_2)
            .py(SPACE_3)
            .children(rows.collect::<Vec<_>>())
    }
}

impl Render for SettingsDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let scheme = *cx.global::<Scheme>();
        let shown = self.shown_section(cx);
        let side = div()
            .flex_none()
            .w(SECTIONS_WIDTH)
            .h_full()
            .flex()
            .flex_col()
            .bg(scheme.bg)
            // The dialog's corners, which its ground doesn't clip to.
            .rounded_tl(RADIUS_XL)
            .rounded_bl(RADIUS_XL)
            .border_r(LINE_HAIRLINE)
            .border_color(scheme.border)
            .child(self.draw_profile(&scheme, cx))
            .child(self.draw_sections(cx));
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
            .child(div().flex_1().child(Text::new(TextStyle::TitleMd, shown.name())))
            .child(
                IconButton::new("close settings", IconName::Close, messages::CLOSE_SETTINGS)
                    .size(button::Size::Sm)
                    .on_click(cx.listener(|this, _, _, cx| this.close(cx))),
            );
        let section = match shown {
            Section::Updates => cx
                .try_global::<Updates>()
                .map(|updates| UpdatesSection::new(updates, cx).into_any_element()),
            Section::Appearance => Some(
                AppearanceSection::new(self.settings.read(cx).state().clone(), Arc::clone(&self.kept))
                    .into_any_element(),
            ),
        };
        let content = div().flex_1().min_w_0().h_full().flex().flex_col().child(header).child(
            div()
                .id("settings section")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .children(section),
        );
        let dialog = cx.entity().downgrade();
        Dialog::new(
            "settings",
            messages::SETTINGS,
            SIZE,
            div().size_full().flex().child(side).child(content),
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
