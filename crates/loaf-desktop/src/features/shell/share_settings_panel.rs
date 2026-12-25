//! The share settings panel: how large and how often this device's screen
//! share is sent, picking something else to share, and stopping it. A
//! change applies at once.

use gpui::{App, Div, Entity, IntoElement, ParentElement as _, RenderOnce, Styled as _, Window, div};
use loaf_core::calls::{ShareFrameRate, ShareResolution};

use crate::bridge::ObservedCall;
use crate::messages;
use crate::ui::button::{Button, Size, Variant};
use crate::ui::icon::IconName;
use crate::ui::segmented::Segmented;
use crate::ui::text::{Text, TextStyle};
use crate::ui::theme::{SPACE_2, SPACE_4};

/// What closes the panel.
type Close = Box<dyn Fn(&mut Window, &mut App)>;

/// The share settings panel: "your screen", "resolution", "frame rate",
/// then "share something else" and "stop sharing".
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

/// A group titled `title` over `choice`.
fn draw_group(title: &'static str, choice: impl IntoElement) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(SPACE_2)
        .child(Text::new(TextStyle::TitleSm, title))
        .child(choice)
}

impl RenderOnce for ShareSettingsPanel {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let quality = self.call.read(cx).settings().share;
        let close = self.close;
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
        div()
            .flex()
            .flex_col()
            .gap(SPACE_4)
            .child(Text::new(TextStyle::TitleSm, messages::YOUR_SCREEN).lead(IconName::Monitor))
            .child(draw_group(
                messages::RESOLUTION,
                Segmented::new(
                    "share resolution",
                    messages::RESOLUTION,
                    resolutions,
                    quality.resolution,
                )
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
            ))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(SPACE_2)
                    .child(
                        Button::new("share something else", messages::SHARE_SOMETHING_ELSE)
                            .variant(Variant::Secondary)
                            .size(Size::Sm)
                            .full_width()
                            .on_click(move |_, window, cx| {
                                picking.read(cx).share_something_else();
                                close(window, cx);
                            }),
                    )
                    .child(
                        Button::new("stop sharing", messages::STOP_SHARING)
                            .variant(Variant::Danger)
                            .size(Size::Sm)
                            .full_width()
                            .on_click(move |_, _, cx| stopping.read(cx).stop_sharing()),
                    ),
            )
    }
}
