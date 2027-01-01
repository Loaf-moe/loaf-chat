//! Linux's share picker: Loaf asks what to share where macOS has a system
//! picker. A test asks through the same `SharePicker` a capture does.
#![cfg(target_os = "linux")]

use gpui::{Modifiers, MouseButton, MouseDownEvent, MouseUpEvent, TestAppContext, VisualTestContext};
use loaf_core::test_support::SyncedRoom;
use loaf_desktop::{AskedPick, Away, Monitor, Offer, ShareTarget, SharedWindow, Thumbnails, messages};
use tokio::sync::oneshot::error::TryRecvError;

use crate::support::{
    Homeserver, Ports, bounds, button, click, icon_button, open_app, sign_in, text, wait_for, wait_until_gone,
};

/// The debug label of the picker.
const PICKER: &str = "share picker";

/// Two monitors side by side, the right one standing upright.
fn monitors() -> Vec<Monitor> {
    vec![
        Monitor {
            output: "DisplayPort-1".to_owned(),
            x: 0,
            y: 1000,
            width: 3840,
            height: 2160,
        },
        Monitor {
            output: "DisplayPort-2".to_owned(),
            x: 3840,
            y: 0,
            width: 2160,
            height: 3840,
        },
    ]
}

/// A window on screen and one on workspace "4".
fn windows() -> Vec<SharedWindow> {
    vec![
        SharedWindow {
            id: 0x40_0001,
            title: "notes.md - editor".to_owned(),
            icon: None,
            away: None,
        },
        SharedWindow {
            id: 0x40_0002,
            title: "build log".to_owned(),
            icon: None,
            away: Some(Away::Workspace("4".to_owned())),
        },
    ]
}

/// The debug label of the window titled `title` in the picker.
fn window(title: &str) -> String {
    format!("share picker window {title}")
}

/// The debug label of the focused window's tile in the picker.
const FOCUSED: &str = "share picker focused window";

/// The debug label of the screen named `name` in the picker.
fn screen(name: &str) -> String {
    format!("share picker screen {name}")
}

/// Signs in, asks to pick one of [`monitors`] or [`windows`] and waits
/// for the picker.
fn ask(cx: &mut TestAppContext, ports: &Ports) -> (&'static mut VisualTestContext, AskedPick) {
    ask_with(cx, ports, windows())
}

/// Signs in, asks to pick one of [`monitors`] or `windows` and waits for
/// the picker.
fn ask_with(
    cx: &mut TestAppContext,
    ports: &Ports,
    windows: Vec<SharedWindow>,
) -> (&'static mut VisualTestContext, AskedPick) {
    ask_offering(cx, ports, monitors(), windows)
}

/// Signs in, asks to pick one of `monitors` or `windows` and waits for
/// the picker.
fn ask_offering(
    cx: &mut TestAppContext,
    ports: &Ports,
    monitors: Vec<Monitor>,
    windows: Vec<SharedWindow>,
) -> (&'static mut VisualTestContext, AskedPick) {
    let server = ports.block_on(async {
        let server = Homeserver::new().await;
        server
            .mount_synced_account(&[SyncedRoom::room("!kitchen:example.org", "kitchen")], 1)
            .await;
        server
    });
    let cx = open_app(cx, ports, server.address());
    sign_in(cx, ports, &server);
    wait_for(cx, "space-rail");
    let offer = Offer { monitors, windows };
    let thumbnails = Thumbnails::none_for(&offer);
    let asked = ports.picks.picker.ask(offer, thumbnails).unwrap();
    wait_for(cx, PICKER);
    (cx, asked)
}

/// What the picker answered: the output or the window title picked, or
/// `None` for nothing.
fn answered(asked: &mut AskedPick) -> Option<String> {
    match asked.answer.try_recv() {
        Ok(ShareTarget::Monitor(monitor)) => Some(monitor.output),
        Ok(ShareTarget::Window(window)) => Some(window.title),
        Ok(ShareTarget::FocusedWindow) => Some(messages::THE_FOCUSED_WINDOW.to_owned()),
        Err(TryRecvError::Closed) => None,
        Err(TryRecvError::Empty) => panic!("the picker hasn't answered"),
    }
}

/// Double-clicks the middle of the element labelled `label`.
fn double_click(cx: &mut VisualTestContext, label: &str) {
    let position = bounds(cx, label).center();
    for click_count in [1, 2] {
        cx.simulate_event(MouseDownEvent {
            button: MouseButton::Left,
            position,
            modifiers: Modifiers::none(),
            click_count,
            first_mouse: false,
        });
        cx.simulate_event(MouseUpEvent {
            button: MouseButton::Left,
            position,
            modifiers: Modifiers::none(),
            click_count,
        });
    }
}

#[gpui::test]
fn the_picker_shows_each_monitor_by_name_size_and_place(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, _asked) = ask(cx, &ports);

    wait_for(cx, &screen("DisplayPort-1"));
    wait_for(cx, &text("3840 × 2160 · left"));
    wait_for(cx, &screen("DisplayPort-2"));
    wait_for(cx, &text("2160 × 3840 · right, portrait"));
}

#[gpui::test]
fn enter_shares_the_first_monitor(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, mut asked) = ask(cx, &ports);

    cx.simulate_keystrokes("enter");

    wait_until_gone(cx, PICKER);
    assert_eq!(answered(&mut asked).as_deref(), Some("DisplayPort-1"));
}

#[gpui::test]
fn an_arrow_moves_the_pick_that_enter_shares(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, mut asked) = ask(cx, &ports);

    cx.simulate_keystrokes("right enter");

    wait_until_gone(cx, PICKER);
    assert_eq!(answered(&mut asked).as_deref(), Some("DisplayPort-2"));
}

#[gpui::test]
fn the_share_button_shares_the_monitor_clicked(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, mut asked) = ask(cx, &ports);

    click(cx, &screen("DisplayPort-2"));
    click(cx, &button(messages::SHARE));

    wait_until_gone(cx, PICKER);
    assert_eq!(answered(&mut asked).as_deref(), Some("DisplayPort-2"));
}

#[gpui::test]
fn a_double_click_shares_the_monitor_at_once(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, mut asked) = ask(cx, &ports);

    double_click(cx, &screen("DisplayPort-2"));

    wait_until_gone(cx, PICKER);
    assert_eq!(answered(&mut asked).as_deref(), Some("DisplayPort-2"));
}

#[gpui::test]
fn the_picker_shows_each_window_by_title(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, _asked) = ask(cx, &ports);

    wait_for(cx, &window("notes.md - editor"));
    wait_for(cx, &window("build log"));
}

#[gpui::test]
fn a_window_on_another_workspace_says_which(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, _asked) = ask(cx, &ports);

    wait_for(
        cx,
        &format!("{} away {}", window("build log"), messages::on_workspace("4")),
    );
}

#[gpui::test]
fn with_no_windows_the_picker_says_none_are_open(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, _asked) = ask_with(cx, &ports, Vec::new());

    wait_for(cx, &text(messages::NO_OTHER_WINDOWS));
}

#[gpui::test]
fn with_no_windows_the_focused_window_can_still_be_picked(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, mut asked) = ask_with(cx, &ports, Vec::new());

    cx.simulate_keystrokes("down enter");

    wait_until_gone(cx, PICKER);
    assert_eq!(answered(&mut asked).as_deref(), Some(messages::THE_FOCUSED_WINDOW));
}

#[gpui::test]
fn the_focused_window_is_offered_first_among_the_windows(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, mut asked) = ask(cx, &ports);

    wait_for(cx, &format!("{FOCUSED} {}", messages::THE_FOCUSED_WINDOW));
    cx.simulate_keystrokes("down enter");

    wait_until_gone(cx, PICKER);
    assert_eq!(answered(&mut asked).as_deref(), Some(messages::THE_FOCUSED_WINDOW));
}

#[gpui::test]
fn right_from_the_focused_window_picks_the_first_window(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, mut asked) = ask(cx, &ports);

    cx.simulate_keystrokes("down right enter");

    wait_until_gone(cx, PICKER);
    assert_eq!(answered(&mut asked).as_deref(), Some("notes.md - editor"));
}

#[gpui::test]
fn a_double_click_shares_the_focused_window_at_once(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, mut asked) = ask(cx, &ports);

    double_click(cx, &format!("{FOCUSED} {}", messages::THE_FOCUSED_WINDOW));

    wait_until_gone(cx, PICKER);
    assert_eq!(answered(&mut asked).as_deref(), Some(messages::THE_FOCUSED_WINDOW));
}

#[gpui::test]
fn a_double_click_shares_the_window_at_once(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, mut asked) = ask(cx, &ports);

    double_click(cx, &window("build log"));

    wait_until_gone(cx, PICKER);
    assert_eq!(answered(&mut asked).as_deref(), Some("build log"));
}

#[gpui::test]
fn windows_with_the_same_title_are_each_their_own_pick(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let terminal = |id| SharedWindow {
        id,
        title: "bash".to_owned(),
        icon: None,
        away: None,
    };
    let (cx, mut asked) = ask_with(cx, &ports, vec![terminal(0x40_0001), terminal(0x40_0002)]);

    cx.simulate_keystrokes("down right right enter");

    wait_until_gone(cx, PICKER);
    let Ok(ShareTarget::Window(shared)) = asked.answer.try_recv() else {
        panic!("the picker didn't answer with a window");
    };
    assert_eq!(shared.id, 0x40_0002);
}

#[gpui::test]
fn escape_closes_the_picker_with_nothing_picked(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, mut asked) = ask(cx, &ports);

    cx.simulate_keystrokes("escape");

    wait_until_gone(cx, PICKER);
    assert_eq!(answered(&mut asked), None);
}

#[gpui::test]
fn cancel_closes_the_picker_with_nothing_picked(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, mut asked) = ask(cx, &ports);

    click(cx, &button(messages::CANCEL));

    wait_until_gone(cx, PICKER);
    assert_eq!(answered(&mut asked), None);
}

#[gpui::test]
fn the_close_button_closes_the_picker_with_nothing_picked(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, mut asked) = ask(cx, &ports);

    click(cx, &icon_button(messages::CLOSE));

    wait_until_gone(cx, PICKER);
    assert_eq!(answered(&mut asked), None);
}

#[gpui::test]
fn with_no_monitors_enter_shares_the_focused_window(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (cx, mut asked) = ask_offering(cx, &ports, Vec::new(), windows());

    cx.simulate_keystrokes("enter");

    wait_until_gone(cx, PICKER);
    assert_eq!(answered(&mut asked).as_deref(), Some(messages::THE_FOCUSED_WINDOW));
}
