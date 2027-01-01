//! Sharing a screen in a call: the share control, the share settings
//! panel, the own share's tile, and why a share didn't start or stopped.

use core::time::Duration;

use gpui::{Modifiers, TestAppContext, VisualTestContext};
use loaf_core::calls::{
    PictureId, PictureKind, ShareCursor, ShareError, ShareFrameRate, ShareQuality, ShareResolution, ShareShowing,
    ShareSound, ShareStep, SharedContent, Unshareable,
};
use loaf_core::fakes::ShareCall;
use loaf_core::ports::media_engine::{MediaEvent, MediaPicture, ShareUnsent};
use loaf_desktop::messages;

use crate::support::{
    Ports, bounds, button, click, error_banner, icon_button, is_shown, person, text, tooltip, wait_for, wait_until,
    wait_until_gone,
};
use crate::voice::{ALICE_IDENTITY, ERROR_SHOWS, Voice, join_hangout, open_with_everyone, right_click};

/// Longer than GPUI waits before it shows a tooltip.
const TOOLTIP_WAIT: Duration = Duration::from_secs(1);

/// The debug label of the share settings panel.
const SHARE_SETTINGS_PANEL: &str = "popover share settings";

/// The debug label of the "paused" badge beside the share settings
/// panel's title.
#[cfg(target_os = "linux")]
const SHARE_SETTINGS_PAUSED: &str = "share settings paused";

/// The debug label of the share settings panel's "show cursor" switch.
#[cfg(target_os = "linux")]
const SHOW_CURSOR_SWITCH: &str = "switch share cursor track";

/// The debug label of the share settings panel's "share sound" switch.
#[cfg(all(target_os = "linux", feature = "pipewire"))]
const SHARE_SOUND_SWITCH: &str = "switch share sound track";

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

/// What a share of the window titled `title` shows.
fn window(title: &str, on_screen: bool, source_fits: bool) -> ShareShowing {
    ShareShowing {
        content: SharedContent::Window {
            title: title.to_owned(),
            on_screen,
        },
        source_fits,
    }
}

/// What a share that follows the focus shows: the window `title`, on
/// screen or not.
fn focused(title: &str, on_screen: bool) -> ShareShowing {
    ShareShowing {
        content: SharedContent::FocusedWindow {
            title: title.to_owned(),
            on_screen,
        },
        source_fits: true,
    }
}

/// Says the own share is the picture `id`, and waits for its tile.
fn show_own_share(cx: &mut VisualTestContext, ports: &Ports, id: u64) {
    ports.media.emit(
        "sfu.",
        MediaEvent::Pictures(vec![MediaPicture {
            identity: ALICE_IDENTITY.to_owned(),
            kind: PictureKind::Screen { paused: false },
            id: PictureId::from(id),
        }]),
    );
    wait_for(cx, &format!("video tile {id}"));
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
            cursor: ShareCursor::Shown,
            sound: ShareSound::Sent,
        }
    );
    assert!(is_shown(cx, SHARE_SETTINGS_PANEL), "it stays open while it is used");
}

#[cfg(all(target_os = "linux", feature = "pipewire"))]
#[gpui::test]
fn the_share_settings_panel_turns_the_shares_sound_off_and_on_at_once(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, _voice) = open_in_call(cx, &ports);
    share_screen(cx);
    open_share_settings(cx);
    assert_eq!(ports.media.share_quality().sound, ShareSound::Sent);

    click(cx, SHARE_SOUND_SWITCH);

    wait_until(cx, |_| ports.media.share_quality().sound == ShareSound::Off);
    click(cx, SHARE_SOUND_SWITCH);
    wait_until(cx, |_| ports.media.share_quality().sound == ShareSound::Sent);
    assert!(is_shown(cx, SHARE_SETTINGS_PANEL), "it stays open while it is used");
}

#[cfg(target_os = "linux")]
#[gpui::test]
fn the_share_settings_panel_hides_and_shows_the_cursor_at_once(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, _voice) = open_in_call(cx, &ports);
    share_screen(cx);
    open_share_settings(cx);
    assert_eq!(ports.media.share_quality().cursor, ShareCursor::Shown);

    click(cx, SHOW_CURSOR_SWITCH);

    wait_until(cx, |_| ports.media.share_quality().cursor == ShareCursor::Hidden);
    click(cx, SHOW_CURSOR_SWITCH);
    wait_until(cx, |_| ports.media.share_quality().cursor == ShareCursor::Shown);
    assert!(is_shown(cx, SHARE_SETTINGS_PANEL), "it stays open while it is used");
}

#[cfg(target_os = "linux")]
#[gpui::test]
fn pausing_from_the_share_settings_panel_pauses_the_share_and_says_so(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, _voice) = open_in_call(cx, &ports);
    share_screen(cx);
    open_share_settings(cx);
    assert!(!is_shown(cx, &text(messages::SHARE_PAUSED)));

    click(cx, &button(messages::PAUSE_SHARE));

    wait_for(cx, &button(messages::RESUME_SHARE));
    assert_eq!(share_calls(&ports), [ShareCall::Start, ShareCall::Pause]);
    assert!(is_shown(cx, &text(messages::SHARE_PAUSED)));
    assert!(is_shown(cx, SHARE_SETTINGS_PAUSED));
    assert!(is_shown(cx, SHARE_SETTINGS_PANEL), "it stays open while it is used");
}

#[cfg(target_os = "linux")]
#[gpui::test]
fn resuming_from_the_share_settings_panel_sends_the_share_again(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, _voice) = open_in_call(cx, &ports);
    share_screen(cx);
    open_share_settings(cx);
    click(cx, &button(messages::PAUSE_SHARE));
    wait_for(cx, &button(messages::RESUME_SHARE));

    click(cx, &button(messages::RESUME_SHARE));

    wait_for(cx, &button(messages::PAUSE_SHARE));
    assert_eq!(
        share_calls(&ports),
        [ShareCall::Start, ShareCall::Pause, ShareCall::Resume]
    );
    assert!(!is_shown(cx, &text(messages::SHARE_PAUSED)));
    assert!(!is_shown(cx, SHARE_SETTINGS_PAUSED));
}

#[gpui::test]
fn a_paused_own_share_is_marked_paused_on_its_tile(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, _voice) = open_in_call(cx, &ports);
    share_screen(cx);
    show_own_share(cx, &ports, 4);
    let note = format!("video tile 4 note {}", messages::PAUSED);
    assert!(!is_shown(cx, &note));

    ports.media.emit(
        "sfu.",
        MediaEvent::Pictures(vec![MediaPicture {
            identity: ALICE_IDENTITY.to_owned(),
            kind: PictureKind::Screen { paused: true },
            id: PictureId::from(4),
        }]),
    );

    wait_for(cx, &note);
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
    ports.media.forbid_screen_sharing(Unshareable::NoGpuExport);
    let (cx, _voice) = open_in_call(cx, &ports);

    click(cx, &icon_button(messages::SHARE_SCREEN));
    cx.run_until_parked();

    assert_eq!(share_calls(&ports), []);
}

#[gpui::test]
fn the_disabled_controls_tooltip_says_why_the_screen_cant_be_shared(cx: &mut TestAppContext) {
    let ports = Ports::new();
    ports.media.forbid_screen_sharing(Unshareable::NoGpuExport);
    let (cx, _voice) = open_in_call(cx, &ports);

    let middle = bounds(cx, &icon_button(messages::SHARE_SCREEN)).center();
    cx.simulate_mouse_move(middle, None, Modifiers::none());
    cx.executor().advance_clock(TOOLTIP_WAIT);

    wait_for(cx, &tooltip(messages::NO_GPU_EXPORT));
}

#[gpui::test]
fn a_window_shares_panel_is_titled_with_the_window(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, _voice) = open_in_call(cx, &ports);
    share_screen(cx);
    ports.media.emit(
        "sfu.",
        MediaEvent::ShareShowing(window("Firefox: release notes", true, true)),
    );

    open_share_settings(cx);

    wait_for(cx, &text("Firefox: release notes"));
    assert!(!is_shown(cx, &text(messages::YOUR_SCREEN)));
    assert!(!is_shown(cx, &text(messages::WINDOW_OFF_SCREEN)));
}

#[gpui::test]
fn a_shared_window_off_screen_is_noted_in_the_panel_and_on_the_own_tile(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, _voice) = open_in_call(cx, &ports);
    share_screen(cx);
    show_own_share(cx, &ports, 4);

    ports
        .media
        .emit("sfu.", MediaEvent::ShareShowing(window("notes", false, true)));
    open_share_settings(cx);

    wait_for(cx, &text(messages::WINDOW_OFF_SCREEN));
    let note = format!("video tile 4 note {}", messages::WINDOW_NOT_ON_SCREEN);
    assert!(is_shown(cx, &note));

    ports
        .media
        .emit("sfu.", MediaEvent::ShareShowing(window("notes", true, true)));

    wait_until_gone(cx, &note);
    assert!(!is_shown(cx, &text(messages::WINDOW_OFF_SCREEN)));
}

#[gpui::test]
fn a_share_following_the_focus_is_titled_with_the_focused_window_and_says_it_follows(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, _voice) = open_in_call(cx, &ports);
    share_screen(cx);
    ports
        .media
        .emit("sfu.", MediaEvent::ShareShowing(focused("kitty: ~/dev/loaf", true)));

    open_share_settings(cx);

    wait_for(cx, &text("kitty: ~/dev/loaf"));
    assert!(is_shown(cx, &text(messages::FOLLOWS_FOCUS)));
    assert!(!is_shown(cx, &text(messages::FOCUSED_WINDOW_OFF_SCREEN)));
}

#[gpui::test]
fn a_followed_window_off_screen_is_noted_in_the_panel_and_on_the_own_tile(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, _voice) = open_in_call(cx, &ports);
    share_screen(cx);
    show_own_share(cx, &ports, 4);

    ports
        .media
        .emit("sfu.", MediaEvent::ShareShowing(focused("kitty: ~/dev/loaf", false)));
    open_share_settings(cx);

    wait_for(cx, &text(messages::FOCUSED_WINDOW_OFF_SCREEN));
    assert!(is_shown(
        cx,
        &format!("video tile 4 note {}", messages::WINDOW_NOT_ON_SCREEN)
    ));
    assert!(!is_shown(cx, &text(messages::WINDOW_OFF_SCREEN)));
}

#[gpui::test]
fn a_share_too_large_for_source_is_sent_at_1440p_and_says_why(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, _voice) = open_in_call(cx, &ports);
    share_screen(cx);
    open_share_settings(cx);
    click(cx, &format!("segmented {} {}", messages::RESOLUTION, messages::SOURCE));
    wait_for(cx, &chosen(messages::RESOLUTION, messages::SOURCE));

    ports
        .media
        .emit("sfu.", MediaEvent::ShareShowing(window("notes", true, false)));

    wait_for(cx, &chosen(messages::RESOLUTION, messages::P1440));
    let source = format!("segmented {} {}", messages::RESOLUTION, messages::SOURCE);
    assert!(is_shown(cx, &format!("{source} unavailable")));
    let middle = bounds(cx, &source).center();
    cx.simulate_mouse_move(middle, None, Modifiers::none());
    cx.executor().advance_clock(TOOLTIP_WAIT);
    wait_for(cx, &tooltip(messages::SOURCE_TOO_LARGE));
    // A later share that fits is sent at its own size again.
    assert_eq!(ports.media.share_quality().resolution, ShareResolution::Source);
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
            kind: PictureKind::Screen { paused: false },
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
