//! Linux's share picker: Loaf asks what to share where macOS has a system
//! picker. A test asks through the same `SharePicker` a capture does.
#![cfg(target_os = "linux")]

use gpui::{Modifiers, MouseButton, MouseDownEvent, MouseUpEvent, TestAppContext, VisualTestContext};
use loaf_core::test_support::SyncedRoom;
use loaf_desktop::{AskedPick, Monitor, Thumbnails, messages};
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

/// The debug label of the screen named `name` in the picker.
fn screen(name: &str) -> String {
    format!("share picker screen {name}")
}

/// Signs in, asks to pick one of [`monitors`] and waits for the picker.
fn ask(cx: &mut TestAppContext, ports: &Ports) -> (&'static mut VisualTestContext, AskedPick) {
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
    let monitors = monitors();
    let thumbnails = Thumbnails(vec![None; monitors.len()]);
    let asked = ports.picks.picker.ask(monitors, thumbnails).unwrap();
    wait_for(cx, PICKER);
    (cx, asked)
}

/// What the picker answered: the output picked, or `None` for nothing.
fn answered(asked: &mut AskedPick) -> Option<String> {
    match asked.answer.try_recv() {
        Ok(monitor) => Some(monitor.output),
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
