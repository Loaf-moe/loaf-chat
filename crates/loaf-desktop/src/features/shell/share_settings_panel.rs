//! The share settings panel: how large and how often this device's screen
//! share is sent, pausing it on Xorg, picking something else to share, and
//! stopping it. A change applies at once.

use gpui::{
    App, Div, Entity, InteractiveElement as _, IntoElement, ParentElement as _, RenderOnce, SharedString, Styled as _,
    Window, div, prelude::FluentBuilder as _,
};
#[cfg(target_os = "linux")]
use loaf_core::calls::ShareCursor;
#[cfg(all(target_os = "linux", feature = "pipewire"))]
use loaf_core::calls::ShareSound;
use loaf_core::calls::{ShareFrameRate, ShareResolution, SharedContent};

use super::call_settings_panel::draw_group;
use crate::bridge::ObservedCall;
use crate::messages;
use crate::ui::badge::{Badge, BadgeTone};
use crate::ui::banner::{Banner, BannerTone};
use crate::ui::button::{Button, Size, Variant};
use crate::ui::icon::IconName;
use crate::ui::segmented::Segmented;
#[cfg(target_os = "linux")]
use crate::ui::switch::Switch;
use crate::ui::text::{Text, TextStyle, Tone};
use crate::ui::theme::{SPACE_1, SPACE_2, SPACE_4};

/// What closes the panel.
type Close = Box<dyn Fn(&mut Window, &mut App)>;

/// The share settings panel: what is shared, "resolution", "frame rate",
/// "show cursor" on Xorg, "share sound" on Xorg with `PipeWire`, then
/// "pause" or "resume" on Xorg, "share something else" and "stop
/// sharing".
#[derive(IntoElement)]
pub struct ShareSettingsPanel {
    /// The account's call, which holds the settings and takes the changes.
    call: Entity<ObservedCall>,
    /// Closes the panel as the system's picker opens.
    close: Close,
}

impl ShareSettingsPanel {
    /// The panel for the share of `call`; `close` closes it when "share
    /// something else" opens the system's picker.
    pub fn new(call: Entity<ObservedCall>, close: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        Self {
            call,
            close: Box::new(close),
        }
    }
}

impl RenderOnce for ShareSettingsPanel {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let call = self.call.read(cx);
        let mut quality = call.settings().share;
        let showing = call.share_showing().cloned().unwrap_or_default();
        // Content too large for "source" is sent at 1440p; the setting
        // stays, for a later share that fits.
        if !showing.source_fits && quality.resolution == ShareResolution::Source {
            quality.resolution = ShareResolution::P1440;
        }
        let (title, follows_focus, off_screen_note): (SharedString, bool, Option<&'static str>) = match showing.content
        {
            SharedContent::Screen => (messages::YOUR_SCREEN.into(), false, None),
            SharedContent::Window { title, on_screen } => {
                (title.into(), false, (!on_screen).then_some(messages::WINDOW_OFF_SCREEN))
            }
            SharedContent::FocusedWindow { title, on_screen } => (
                title.into(),
                true,
                (!on_screen).then_some(messages::FOCUSED_WINDOW_OFF_SCREEN),
            ),
        };
        let close = self.close;
        let paused = call.share_paused();
        #[cfg(target_os = "linux")]
        let cursor = cursor_switch(self.call.clone(), quality.cursor);
        #[cfg(all(target_os = "linux", feature = "pipewire"))]
        let sound = sound_switch(self.call.clone(), quality.sound);
        #[cfg(target_os = "linux")]
        let pause = pause_button(self.call.clone(), paused);
        let (sized, timed, picking, stopping) = (self.call.clone(), self.call.clone(), self.call.clone(), self.call);
        let resolutions = [
            (ShareResolution::P720, messages::P720.into()),
            (ShareResolution::P1080, messages::P1080.into()),
            (ShareResolution::P1440, messages::P1440.into()),
            (ShareResolution::Source, messages::SOURCE.into()),
        ];
        let frame_rates = [
            (ShareFrameRate::Fps15, messages::FPS_15.into()),
            (ShareFrameRate::Fps30, messages::FPS_30.into()),
            (ShareFrameRate::Fps60, messages::FPS_60.into()),
        ];
        let panel = div()
            .flex()
            .flex_col()
            .gap(SPACE_4)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(SPACE_1)
                    .child(title_row(title, paused))
                    .when(follows_focus, |heading| {
                        heading.child(Text::new(TextStyle::BodySm, messages::FOLLOWS_FOCUS).tone(Tone::Muted))
                    }),
            )
            .children(off_screen_note.map(|note| Banner::new(BannerTone::Info, note)))
            .when(paused, |panel| {
                panel.child(Banner::new(BannerTone::Info, messages::SHARE_PAUSED))
            })
            .child(draw_group(
                messages::RESOLUTION,
                Segmented::new(
                    "share resolution",
                    messages::RESOLUTION,
                    resolutions,
                    quality.resolution,
                )
                .when(!showing.source_fits, |choice| {
                    choice.unavailable(ShareResolution::Source, messages::SOURCE_TOO_LARGE)
                })
                .on_change(move |resolution, _, cx| sized.read(cx).set_share_resolution(resolution)),
            ))
            .child(draw_group(
                messages::FRAME_RATE,
                Segmented::new(
                    "share frame rate",
                    messages::FRAME_RATE,
                    frame_rates,
                    quality.frame_rate,
                )
                .on_change(move |frame_rate, _, cx| timed.read(cx).set_share_frame_rate(frame_rate)),
            ));
        #[cfg(target_os = "linux")]
        let panel = panel.child(cursor);
        #[cfg(all(target_os = "linux", feature = "pipewire"))]
        let panel = panel.child(sound);
        let buttons = div().flex().flex_col().gap(SPACE_2);
        #[cfg(target_os = "linux")]
        let buttons = buttons.child(pause);
        panel.child(
            buttons.child(picking_button(picking, close)).child(
                Button::new("stop sharing", messages::STOP_SHARING)
                    .variant(Variant::Danger)
                    .size(Size::Sm)
                    .full_width()
                    .on_click(move |_, _, cx| stopping.read(cx).stop_sharing()),
            ),
        )
    }
}

/// The button that asks the person again what to share, and runs `close`
/// as the picker opens.
fn picking_button(call: Entity<ObservedCall>, close: Close) -> Button {
    Button::new("share something else", messages::SHARE_SOMETHING_ELSE)
        .variant(Variant::Secondary)
        .size(Size::Sm)
        .full_width()
        .on_click(move |_, window, cx| {
            call.read(cx).share_something_else();
            close(window, cx);
        })
}

/// The panel's title, `title`, with a "paused" badge while `paused`.
fn title_row(title: SharedString, paused: bool) -> Div {
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap(SPACE_2)
        .child(Text::new(TextStyle::TitleSm, title).lead(IconName::Monitor))
        .when(paused, |row| {
            row.child(
                div()
                    .debug_selector(|| "share settings paused".into())
                    .child(Badge::new(messages::PAUSED).tone(BadgeTone::Warning).small(true)),
            )
        })
}

/// The button that pauses the share, or resumes it while `paused`: only
/// the Xorg capture pauses.
#[cfg(target_os = "linux")]
fn pause_button(call: Entity<ObservedCall>, paused: bool) -> Button {
    let (id, label) = if paused {
        ("resume share", messages::RESUME_SHARE)
    } else {
        ("pause share", messages::PAUSE_SHARE)
    };
    Button::new(id, label)
        .variant(Variant::Secondary)
        .size(Size::Sm)
        .full_width()
        .on_click(move |_, _, cx| {
            let call = call.read(cx);
            if paused {
                call.resume_share();
            } else {
                call.pause_share();
            }
        })
}

/// The switch that sends the shared apps' sound or leaves it out: only
/// `PipeWire` captures it.
#[cfg(all(target_os = "linux", feature = "pipewire"))]
fn sound_switch(call: Entity<ObservedCall>, sound: ShareSound) -> Switch {
    Switch::new("share sound", messages::SHARE_SOUND, sound == ShareSound::Sent).on_toggle(move |on, _, cx| {
        call.read(cx)
            .set_share_sound(if on { ShareSound::Sent } else { ShareSound::Off });
    })
}

/// The switch that draws the cursor in the shared picture or leaves it
/// out: only the Xorg capture can leave it out.
#[cfg(target_os = "linux")]
fn cursor_switch(call: Entity<ObservedCall>, cursor: ShareCursor) -> Switch {
    Switch::new("share cursor", messages::SHOW_CURSOR, cursor == ShareCursor::Shown).on_toggle(move |on, _, cx| {
        call.read(cx)
            .set_share_cursor(if on { ShareCursor::Shown } else { ShareCursor::Hidden });
    })
}
