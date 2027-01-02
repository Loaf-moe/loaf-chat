//! The title bar's update button: there while a newer release downloads,
//! is in place, or waits on Flatpak, with a popover that says which.

use gpui::{Context, Empty, Entity, IntoElement, ParentElement as _, Render, Styled as _, Subscription, Window, div};

use crate::messages;
use crate::ui::button::{Button, Size};
use crate::ui::code::CodeSentence;
use crate::ui::icon::IconName;
use crate::ui::icon_button::{IconButton, IconVariant};
use crate::ui::popover::{Alignment, Popover};
use crate::ui::progress::Progress;
use crate::ui::text::{Text, TextStyle, Tone};
use crate::ui::theme::SPACE_2;
use crate::updates::Updates;
use crate::updates::notice::{DownloadProgress, UpdateNotice};

/// The update button and its popover. It draws nothing in a build with no
/// updater, and while there is nothing newer to say.
pub struct UpdateButton {
    /// Whether its popover is open.
    open: bool,
    /// Redraws it when the updater changes.
    _following: Subscription,
}

impl UpdateButton {
    /// The button, following the app's updater from whenever it starts.
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            open: false,
            _following: cx.observe_global::<Updates>(|this, cx| {
                // The next update's popover starts closed.
                if Self::notice(cx).is_none() {
                    this.open = false;
                }
                cx.notify();
            }),
        }
    }

    /// What there is to show of the updater.
    fn notice(cx: &Context<Self>) -> Option<UpdateNotice> {
        cx.try_global::<Updates>()?.notice(cx)
    }

    /// The button's label for `notice`.
    const fn label(notice: &UpdateNotice) -> &'static str {
        match notice {
            UpdateNotice::Downloading {
                version: _,
                progress: _,
            } => messages::UPDATE_DOWNLOADING,
            UpdateNotice::Ready { version: _ } => messages::UPDATE_READY,
            UpdateNotice::ThroughFlatpak { version: _ } => messages::UPDATE_AVAILABLE,
        }
    }

    /// The button's icon for `notice`: the download while an update
    /// arrives or waits on Flatpak, the restart once one is in place.
    const fn icon(notice: &UpdateNotice) -> IconName {
        match notice {
            UpdateNotice::Downloading {
                version: _,
                progress: _,
            }
            | UpdateNotice::ThroughFlatpak { version: _ } => IconName::Download,
            UpdateNotice::Ready { version: _ } => IconName::RotateCw,
        }
    }

    /// The popover's title for `notice`.
    fn title(notice: &UpdateNotice) -> String {
        match notice {
            UpdateNotice::Downloading { version, progress: _ } => messages::update_name(version),
            UpdateNotice::Ready { version } => messages::update_is_ready(version),
            UpdateNotice::ThroughFlatpak { version } => messages::update_is_available(version),
        }
    }

    /// The word "downloading" over its bar, with how much has arrived beside
    /// the word where the download says how big it is.
    fn draw_download(progress: DownloadProgress) -> impl IntoElement {
        let words = Text::new(TextStyle::BodySm, messages::DOWNLOADING).tone(Tone::Body);
        let line = div().flex().justify_between().child(words);
        let column = div().flex().flex_col().gap(SPACE_2);
        match progress {
            DownloadProgress::Known { percent } => column
                .child(line.child(Text::new(TextStyle::BodySm, messages::update_share(percent)).tone(Tone::Muted)))
                .child(Progress::new(percent, 100)),
            DownloadProgress::Unknown => column.child(line).child(Progress::indeterminate()),
        }
    }
}

impl Render for UpdateButton {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(notice) = Self::notice(cx) else {
            return Empty.into_any_element();
        };
        let downloading = matches!(
            notice,
            UpdateNotice::Downloading {
                version: _,
                progress: _
            }
        );
        let button = IconButton::new("update", Self::icon(&notice), Self::label(&notice))
            .size(Size::Sm)
            .variant(if downloading {
                IconVariant::Ghost
            } else {
                IconVariant::Accent
            })
            .active(downloading)
            .on_click(cx.listener(|this, _, _, cx| {
                this.open = !this.open;
                cx.notify();
            }));
        let this: Entity<Self> = cx.entity();
        let popover = Popover::new("update", button)
            .alignment(Alignment::End)
            .open(self.open)
            .on_close(move |_, cx| {
                this.update(cx, |this, cx| {
                    this.open = false;
                    cx.notify();
                });
            })
            .child(Text::new(TextStyle::TitleSm, Self::title(&notice)));
        match notice {
            UpdateNotice::Downloading { version: _, progress } => popover.child(Self::draw_download(progress)),
            UpdateNotice::Ready { version: _ } => popover.child(
                Button::new("restart-to-update", messages::RESTART_TO_UPDATE)
                    .full_width()
                    .on_click(|_, _, cx| Updates::restart(cx)),
            ),
            UpdateNotice::ThroughFlatpak { version: _ } => popover.child(CodeSentence::new(
                messages::FLATPAK_UPDATE_BEFORE,
                messages::FLATPAK_UPDATE_COMMAND,
                messages::FLATPAK_UPDATE_AFTER,
            )),
        }
        .into_any_element()
    }
}

#[cfg(test)]
mod unit_tests {
    use gpui::{
        Context, IntoElement, ParentElement as _, Render, Styled as _, TestAppContext, Window, WindowAppearance, div,
        px,
    };

    use super::UpdateButton;
    use crate::test_support::themed_window;
    use crate::updates::notice::DownloadProgress;

    /// The popover's download lines for one state of a download.
    struct Download(DownloadProgress);

    impl Render for Download {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            div().w(px(280.0)).child(UpdateButton::draw_download(self.0))
        }
    }

    #[gpui::test]
    fn a_download_of_unknown_size_shows_the_indeterminate_bar(cx: &mut TestAppContext) {
        let (_, cx) = themed_window(cx, WindowAppearance::Light, |_, _| Download(DownloadProgress::Unknown));
        cx.run_until_parked();
        assert!(cx.debug_bounds("progress indeterminate").is_some());
    }

    #[gpui::test]
    fn a_download_of_known_size_shows_its_share_on_the_bar(cx: &mut TestAppContext) {
        let (_, cx) = themed_window(cx, WindowAppearance::Light, |_, _| {
            Download(DownloadProgress::Known { percent: 42 })
        });
        cx.run_until_parked();
        assert!(cx.debug_bounds("progress 42").is_some());
        assert!(cx.debug_bounds("progress indeterminate").is_none());
    }
}
