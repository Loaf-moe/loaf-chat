//! The window wears the settings the person chose, and Settings chooses
//! them.

use alloc::sync::Arc;

use gpui::{App, TestAppContext, VisualTestContext, WindowAppearance};
use loaf_core::ports::settings_store::SettingsStore as _;
use loaf_core::settings::{AppSettings, Mode, Motion, Settings};
use loaf_desktop::Bridge;
use loaf_desktop::ui::theme::{Scheme, Theme};

use crate::support::{Ports, open_app, wait_until};

/// A server address no test reaches: these tests stay on the sign-in page.
const NOWHERE: &str = "http://127.0.0.1:9";

/// The core's settings.
fn settings(cx: &mut VisualTestContext) -> Arc<Settings> {
    cx.read(|cx| Arc::clone(cx.global::<Bridge>().core().settings()))
}

/// Whether the window wears the chosen theme's scheme for `appearance`.
fn wears(cx: &mut VisualTestContext, appearance: WindowAppearance) -> bool {
    cx.read(|cx| *cx.global::<Scheme>() == cx.global::<Theme>().scheme(appearance))
}

#[gpui::test]
fn a_kept_dark_mode_opens_the_window_dark(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let dark = AppSettings {
        mode: Mode::Dark,
        motion: Motion::System,
    };
    ports.block_on(ports.settings.write(dark)).unwrap();

    let cx = open_app(cx, &ports, NOWHERE.to_owned());

    assert!(wears(cx, WindowAppearance::Dark));
}

#[gpui::test]
fn a_chosen_mode_changes_the_window_at_once(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let cx = open_app(cx, &ports, NOWHERE.to_owned());
    // The test window is light, which mode system follows.
    assert!(wears(cx, WindowAppearance::Light));
    let settings = settings(cx);

    ports.block_on(settings.set_mode(Mode::Dark));
    wait_until(cx, |cx| wears(cx, WindowAppearance::Dark));

    ports.block_on(settings.set_mode(Mode::Light));
    wait_until(cx, |cx| wears(cx, WindowAppearance::Light));
}

#[gpui::test]
fn a_chosen_motion_changes_the_apps_motion_at_once(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let cx = open_app(cx, &ports, NOWHERE.to_owned());
    let settings = settings(cx);

    ports.block_on(settings.set_motion(Motion::Reduced));
    wait_until(cx, |cx| cx.read(App::reduce_motion));

    ports.block_on(settings.set_motion(Motion::Full));
    wait_until(cx, |cx| !cx.read(App::reduce_motion));
}
