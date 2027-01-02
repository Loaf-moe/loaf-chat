//! Settings › updates: the release this build is, and what the updater has
//! to say: nothing newer and when it last looked, a download, an update in
//! place, one Flatpak has to install, or what went wrong.

use std::time::Instant;

use gpui::{App, Div, IntoElement, ParentElement as _, RenderOnce, Styled as _, Window, div};
use semver::Version;

use crate::messages;
use crate::ui::banner::{Banner, BannerTone};
use crate::ui::button::{self, Button, Variant};
use crate::ui::code::CodeSentence;
use crate::ui::progress::Progress;
use crate::ui::text::{Text, TextStyle, Tone};
use crate::ui::theme::{RADIUS_LG, SPACE_1, SPACE_3, SPACE_4, SPACE_6, Scheme};
use crate::updates::Updates;
use crate::updates::notice::{DownloadProgress, UpdateFailure, UpdateNotice};

/// The updates section, as the updater stood when it was made.
#[derive(IntoElement)]
pub struct UpdatesSection {
    /// The release this build is.
    current: Version,
    /// The update that is downloading, in place or held back.
    notice: Option<UpdateNotice>,
    /// What went wrong, and the release it is of.
    failure: Option<(UpdateFailure, Version)>,
    /// What there is to say when there is no update and no failure.
    quiet: Quiet,
}

/// What the section says of an updater with no update and no failure.
struct Quiet {
    /// When it last found nothing newer.
    checked: Option<Instant>,
    /// Whether "check now" is offered, and whether a check is running.
    check: Option<Check>,
}

/// Where a check the person can ask for stands.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Check {
    /// None is running.
    Ready,
    /// One is running.
    Running,
}

impl UpdatesSection {
    /// The section for `updates` as it stands.
    pub fn new(updates: &Updates, cx: &App) -> Self {
        let check = updates.checks_when_asked().then(|| {
            if updates.is_checking(cx) {
                Check::Running
            } else {
                Check::Ready
            }
        });
        Self {
            current: updates.current().clone(),
            notice: updates.notice(cx),
            failure: updates.failure().cloned(),
            quiet: Quiet {
                checked: updates.checked(),
                check,
            },
        }
    }

    /// This build's name over when the updater last found nothing newer,
    /// with "check now" at the end.
    fn draw_quiet(name: String, quiet: &Quiet) -> Div {
        let checked = quiet
            .checked
            .map(|checked| Text::new(TextStyle::BodySm, messages::up_to_date(checked.elapsed())).tone(Tone::Muted));
        let check = quiet.check.map(|check| {
            Button::new("check-now", messages::CHECK_NOW)
                .variant(Variant::Outline)
                .size(button::Size::Sm)
                .disabled(check == Check::Running)
                .on_click(|_, _, cx| Updates::check(cx))
        });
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
                    .children(checked),
            )
            .children(check)
    }

    /// The panel for the update in `notice`.
    fn draw_notice(notice: UpdateNotice, scheme: &Scheme) -> Div {
        let panel = div()
            .flex()
            .flex_col()
            .gap(SPACE_3)
            .p(SPACE_4)
            .rounded(RADIUS_LG)
            .bg(scheme.neutral_soft);
        match notice {
            UpdateNotice::Downloading { version, progress } => panel
                .child(
                    div()
                        .flex()
                        .justify_between()
                        .items_baseline()
                        .child(Text::new(TextStyle::TitleSm, messages::update_name(&version)))
                        .child(Text::new(TextStyle::BodySm, messages::update_download(progress)).tone(Tone::Muted)),
                )
                .child(match progress {
                    DownloadProgress::Known { percent } => Progress::new(percent, 100),
                    DownloadProgress::Unknown => Progress::indeterminate(),
                }),
            UpdateNotice::Ready { version } => panel.child(
                div()
                    .flex()
                    .items_center()
                    .gap(SPACE_4)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(Text::new(TextStyle::TitleSm, messages::update_is_ready(&version))),
                    )
                    .child(
                        Button::new("restart-to-update", messages::RESTART_TO_UPDATE)
                            .size(button::Size::Sm)
                            .on_click(|_, _, cx| Updates::restart(cx)),
                    ),
            ),
            UpdateNotice::ThroughFlatpak { version } => panel
                .child(Text::new(TextStyle::TitleSm, messages::update_is_available(&version)))
                .child(CodeSentence::new(
                    messages::FLATPAK_UPDATE_BEFORE,
                    messages::FLATPAK_UPDATE_COMMAND,
                    messages::FLATPAK_UPDATE_AFTER,
                )),
        }
    }
}

impl RenderOnce for UpdatesSection {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let scheme = *cx.global::<Scheme>();
        let name = messages::update_name(&self.current);
        let section = div().flex().flex_col().gap(SPACE_6).p(SPACE_6);
        if self.notice.is_none() && self.failure.is_none() {
            return section.child(Self::draw_quiet(name, &self.quiet));
        }
        section
            .child(Text::new(TextStyle::TitleSm, name))
            .children(self.failure.map(|(failure, version)| {
                Banner::new(BannerTone::Danger, messages::update_failure_title(failure, &version))
                    .body(messages::update_failure_body(failure))
            }))
            .children(self.notice.map(|notice| Self::draw_notice(notice, &scheme)))
    }
}
