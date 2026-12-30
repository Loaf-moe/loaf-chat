//! Sharing a screen in a call: the share control, the share settings
//! panel, the own share's tile, and why a share didn't start or stopped.

use core::time::Duration;

use gpui::{TestAppContext, VisualTestContext};
use loaf_core::calls::{
    PictureId, PictureKind, PipeWireStep, PortalStep, ShareError, ShareFrameRate, ShareQuality, ShareResolution,
    ShareStep,
};
use loaf_core::fakes::ShareCall;
use loaf_core::ports::media_engine::{MediaEvent, MediaPicture, ShareUnsent};
use loaf_desktop::messages;

use crate::support::{
    Ports, button, click, error_banner, icon_button, is_shown, person, text, wait_for, wait_until, wait_until_gone,
};
use crate::voice::{ALICE_IDENTITY, ERROR_SHOWS, Voice, join_hangout, open_with_everyone, right_click};

/// The debug label of the share settings panel.
const SHARE_SETTINGS_PANEL: &str = "popover share settings";

/// Signs in to an account whose hangout has people in its call, joins it
/// and waits for the people in the pane.
fn open_in_call<'app>(cx: &'app mut TestAppContext, ports: &Ports) -> (&'app mut VisualTestContext, Voice) {
    let (cx, voice) = open_with_everyone(cx, ports);
    join_hangout(cx, ports, &voice);
    wait_for(cx, &person("Alice"));
    (cx, voice)
}

/// What the share's control was asked of the first media connection.
fn share_calls(ports: &Ports) -> Vec<ShareCall> {
    ports.media.connections()[0].share_calls.clone()
}

/// Shares the screen, which the engine sends, and waits for the control
/// to read "share settings".
fn share_screen(cx: &mut VisualTestContext) {
    click(cx, &icon_button(messages::SHARE_SCREEN));
    wait_for(cx, &icon_button(messages::SHARE_SETTINGS));
}

/// Opens the share settings panel of a running share and waits for it.
fn open_share_settings(cx: &mut VisualTestContext) {
    // The panel arrives and leaves at once: the test window draws no
    // frames for it to move in.
    cx.update(|_, cx| cx.set_reduce_motion(true));
    click(cx, &icon_button(messages::SHARE_SETTINGS));
    wait_for(cx, SHARE_SETTINGS_PANEL);
}

/// The debug label of the chosen option of the choice of `label`, which
/// reads `option`.
fn chosen(label: &str, option: &str) -> String {
    format!("segmented {label} {option} chosen")
}

/// A capture macOS failed at `step`.
fn failed_at(step: ShareStep) -> ShareError {
    ShareError::Failed {
        step,
        domain: "com.apple.ScreenCaptureKit.SCStreamErrorDomain".to_owned(),
        code: -3801,
        text: "The stream failed.".to_owned(),
    }
}

/// The line a banner says for a capture [`failed_at`] its start.
const START_FAILED: &str = "macOS couldn't start the screen capture: The stream failed (com.apple.ScreenCaptureKit.SCStreamErrorDomain error -3801).";

/// The line a banner says for a capture [`failed_at`] capturing.
const CAPTURE_FAILED: &str =
    "macOS stopped the screen capture: The stream failed (com.apple.ScreenCaptureKit.SCStreamErrorDomain error -3801).";

#[gpui::test]
fn the_share_control_asks_what_to_share_and_is_disabled_meanwhile(cx: &mut TestAppContext) {
    let ports = Ports::new();
    ports.media.hold_share_answers();
    let (cx, _voice) = open_in_call(cx, &ports);

    click(cx, &icon_button(messages::SHARE_SCREEN));
    wait_until(cx, |_| share_calls(&ports) == [ShareCall::Start]);

    // While the person picks, a press does nothing.
    click(cx, &icon_button(messages::SHARE_SCREEN));
    cx.run_until_parked();
    assert_eq!(share_calls(&ports), [ShareCall::Start]);

    ports.media.emit("sfu.", MediaEvent::ShareSent);
    wait_for(cx, &icon_button(messages::SHARE_SETTINGS));
}

#[gpui::test]
fn a_picker_closed_with_nothing_picked_puts_the_control_back_with_no_banner(cx: &mut TestAppContext) {
    let ports = Ports::new();
    ports.media.hold_share_answers();
    let (cx, _voice) = open_in_call(cx, &ports);
    click(cx, &icon_button(messages::SHARE_SCREEN));
    wait_until(cx, |_| share_calls(&ports) == [ShareCall::Start]);

    ports.media.emit("sfu.", MediaEvent::ShareEnded);

    // Enabled again: a press asks once more.
    wait_until(cx, |cx| {
        click(cx, &icon_button(messages::SHARE_SCREEN));
        share_calls(&ports) == [ShareCall::Start, ShareCall::Start]
    });
    assert!(!is_shown(cx, &text(messages::SHARE_DIDNT_START)));
    assert!(!is_shown(cx, &text(messages::SHARE_STOPPED)));
}

#[gpui::test]
fn the_share_settings_panel_sets_the_resolution_and_frame_rate_at_once(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, _voice) = open_in_call(cx, &ports);
    share_screen(cx);

    open_share_settings(cx);

    assert!(is_shown(cx, &text(messages::YOUR_SCREEN)));
    assert!(is_shown(cx, &chosen(messages::RESOLUTION, messages::P1080)));
    assert!(is_shown(cx, &chosen(messages::FRAME_RATE, messages::FPS_30)));

    click(cx, &format!("segmented {} {}", messages::RESOLUTION, messages::SOURCE));
    click(cx, &format!("segmented {} {}", messages::FRAME_RATE, messages::FPS_60));

    wait_for(cx, &chosen(messages::RESOLUTION, messages::SOURCE));
    wait_for(cx, &chosen(messages::FRAME_RATE, messages::FPS_60));
    assert_eq!(
        ports.media.share_quality(),
        ShareQuality {
            resolution: ShareResolution::Source,
            frame_rate: ShareFrameRate::Fps60,
        }
    );
    assert!(is_shown(cx, SHARE_SETTINGS_PANEL), "it stays open while it is used");
}

#[gpui::test]
fn share_something_else_closes_the_panel_and_asks_again_while_the_share_goes_on(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, _voice) = open_in_call(cx, &ports);
    share_screen(cx);
    open_share_settings(cx);

    click(cx, &button(messages::SHARE_SOMETHING_ELSE));

    wait_until(cx, |_| share_calls(&ports) == [ShareCall::Start, ShareCall::PickAgain]);
    assert!(is_shown(cx, &icon_button(messages::SHARE_SETTINGS)));
    assert!(!is_shown(cx, SHARE_SETTINGS_PANEL), "it closes as the picker opens");
}

#[gpui::test]
fn stop_sharing_stops_the_share_and_closes_the_panel(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, _voice) = open_in_call(cx, &ports);
    share_screen(cx);
    open_share_settings(cx);

    click(cx, &button(messages::STOP_SHARING));

    wait_for(cx, &icon_button(messages::SHARE_SCREEN));
    assert_eq!(share_calls(&ports), [ShareCall::Start, ShareCall::Stop]);
    assert!(!is_shown(cx, SHARE_SETTINGS_PANEL));
}

#[gpui::test]
fn a_share_ended_outside_the_app_closes_the_panel_with_no_banner(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, _voice) = open_in_call(cx, &ports);
    share_screen(cx);
    open_share_settings(cx);

    ports.media.emit("sfu.", MediaEvent::ShareEnded);

    wait_for(cx, &icon_button(messages::SHARE_SCREEN));
    assert!(!is_shown(cx, SHARE_SETTINGS_PANEL));
    assert!(!is_shown(cx, &text(messages::SHARE_STOPPED)));
}

#[gpui::test]
fn a_share_that_didnt_start_names_what_failed_for_five_seconds(cx: &mut TestAppContext) {
    let ports = Ports::new();
    ports.media.refuse_share(failed_at(ShareStep::Start));
    let (cx, voice) = open_in_call(cx, &ports);
    let failed = error_banner(messages::SHARE_DIDNT_START, START_FAILED);

    click(cx, &icon_button(messages::SHARE_SCREEN));
    wait_for(cx, &failed);
    assert!(is_shown(cx, &icon_button(messages::SHARE_SCREEN)));
    cx.executor()
        .advance_clock(ERROR_SHOWS.saturating_sub(Duration::from_millis(1)));
    cx.run_until_parked();
    assert!(is_shown(cx, &failed));
    wait_until_gone(cx, &failed);

    // A share the backend didn't take names the backend.
    ports.media.refuse_share(ShareUnsent::NotTaken {
        message: "track limit reached".to_owned(),
    });
    click(cx, &icon_button(messages::SHARE_SCREEN));
    let host = voice.sfu_host();
    wait_for(
        cx,
        &error_banner(
            messages::SHARE_DIDNT_START,
            &format!("{host} didn't take the screen share: track limit reached."),
        ),
    );
}

#[gpui::test]
fn a_share_macos_stops_says_it_stopped_and_why(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, _voice) = open_in_call(cx, &ports);
    share_screen(cx);

    ports
        .media
        .emit("sfu.", MediaEvent::ShareNotSent(failed_at(ShareStep::Capture).into()));

    wait_for(cx, &error_banner(messages::SHARE_STOPPED, CAPTURE_FAILED));
    wait_for(cx, &icon_button(messages::SHARE_SCREEN));
}

#[gpui::test]
fn a_share_a_linux_desktop_fails_says_which_part_failed_and_why(cx: &mut TestAppContext) {
    let ports = Ports::new();
    ports.media.refuse_share(ShareError::Portal {
        step: PortalStep::Start,
        text: "Failed to start the screencast.".to_owned(),
    });
    let (cx, _voice) = open_in_call(cx, &ports);

    click(cx, &icon_button(messages::SHARE_SCREEN));
    wait_for(
        cx,
        &error_banner(
            messages::SHARE_DIDNT_START,
            "The desktop's portal couldn't start the screen capture: Failed to start the screencast.",
        ),
    );

    ports.media.allow_share();
    share_screen(cx);
    ports.media.emit(
        "sfu.",
        MediaEvent::ShareNotSent(
            ShareError::PipeWire {
                step: PipeWireStep::Capture,
                text: "stream error: no more input formats".to_owned(),
            }
            .into(),
        ),
    );
    wait_for(
        cx,
        &error_banner(
            messages::SHARE_STOPPED,
            "PipeWire stopped the screen capture: stream error: no more input formats.",
        ),
    );
}

#[gpui::test]
fn a_share_that_fails_with_the_panel_open_closes_it_and_says_why(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, _voice) = open_in_call(cx, &ports);
    share_screen(cx);
    open_share_settings(cx);

    ports
        .media
        .emit("sfu.", MediaEvent::ShareNotSent(failed_at(ShareStep::Capture).into()));

    wait_for(cx, &error_banner(messages::SHARE_STOPPED, CAPTURE_FAILED));
    wait_for(cx, &icon_button(messages::SHARE_SCREEN));
    assert!(!is_shown(cx, SHARE_SETTINGS_PANEL));
}

#[gpui::test]
fn the_same_failure_twice_is_said_twice(cx: &mut TestAppContext) {
    let ports = Ports::new();
    ports.media.refuse_share(failed_at(ShareStep::Start));
    let (cx, _voice) = open_in_call(cx, &ports);
    let failed = error_banner(messages::SHARE_DIDNT_START, START_FAILED);

    click(cx, &icon_button(messages::SHARE_SCREEN));
    wait_for(cx, &failed);
    cx.executor().advance_clock(ERROR_SHOWS);
    wait_until_gone(cx, &failed);

    click(cx, &icon_button(messages::SHARE_SCREEN));
    wait_for(cx, &failed);
}

#[gpui::test]
fn a_machine_whose_screen_cant_be_shared_has_the_control_disabled(cx: &mut TestAppContext) {
    let ports = Ports::new();
    ports.media.forbid_screen_sharing();
    let (cx, _voice) = open_in_call(cx, &ports);

    click(cx, &icon_button(messages::SHARE_SCREEN));
    cx.run_until_parked();

    assert_eq!(share_calls(&ports), []);
}

#[gpui::test]
fn the_own_shares_popover_is_called_your_screen_and_holds_how_the_picture_sits(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, _voice) = open_in_call(cx, &ports);
    share_screen(cx);
    ports.media.emit(
        "sfu.",
        MediaEvent::Pictures(vec![MediaPicture {
            identity: ALICE_IDENTITY.to_owned(),
            kind: PictureKind::Screen,
            id: PictureId::from(4),
        }]),
    );
    wait_for(cx, "video tile 4");

    right_click(cx, "video tile 4");
    cx.update(|window, _| window.refresh());
    wait_for(cx, "popover tile 4");

    assert!(is_shown(cx, &text(messages::YOUR_SCREEN)));
    // Neither the tile nor its popover names the share as another person's.
    assert!(!is_shown(cx, &text(&messages::screen_of("Alice"))));
    assert!(is_shown(
        cx,
        &format!("segmented {} {} chosen", messages::PICTURE_FIT, messages::FIT)
    ));
    assert!(!is_shown(
        cx,
        &format!("slider {} track", messages::share_volume_of("Alice"))
    ));
}
