//! The window wears the settings the person chose, and Settings chooses
//! them.

use alloc::sync::Arc;

use gpui::{App, TestAppContext, VisualTestContext, WindowAppearance};
use loaf_core::ports::settings_store::{SettingsReadError, SettingsStore as _, SettingsWriteError};
use loaf_core::settings::{AppSettings, Mode, Motion, Settings};
use loaf_desktop::Bridge;
use loaf_desktop::SETTINGS_KEYSTROKE;
use loaf_desktop::messages;
use loaf_desktop::ui::theme::{Scheme, Theme};

use crate::support::{
    Homeserver, Ports, button, click, error_banner, icon_button, is_shown, open_app, text, wait_for, wait_until,
    wait_until_gone,
};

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

/// A server, and a session stored in `ports` that has already synced with
/// it: the next launch opens the shell.
fn store_synced_session(ports: &Ports) -> Homeserver {
    let server = ports.block_on(async {
        let server = Homeserver::new().await;
        server.mount_synced_account(&[], 0).await;
        server
    });
    ports.store_synced_session(&server);
    server
}

/// The app open on the shell of the session stored for `server`.
fn open_shell<'app>(cx: &'app mut TestAppContext, ports: &Ports, server: &Homeserver) -> &'app mut VisualTestContext {
    let cx = open_app(cx, ports, server.address());
    wait_for(cx, &icon_button(messages::SETTINGS));
    cx
}

/// The shell with Settings open from the title bar's gear.
fn open_settings<'app>(cx: &'app mut TestAppContext, ports: &Ports) -> &'app mut VisualTestContext {
    let server = store_synced_session(ports);
    let cx = open_shell(cx, ports, &server);
    click(cx, &icon_button(messages::SETTINGS));
    wait_for(cx, &icon_button(messages::CLOSE_SETTINGS));
    cx
}

/// The debug label of `option` in the choice of `label`.
fn option(label: &str, option: &str) -> String {
    format!("segmented {label} {option}")
}

/// The debug label of `option` while it is the one chosen of `label`.
fn chosen(label: &str, option: &str) -> String {
    format!("segmented {label} {option} chosen")
}

/// What the store holds.
fn kept(ports: &Ports) -> Option<AppSettings> {
    ports.block_on(ports.settings.read()).unwrap()
}

#[gpui::test]
fn the_gear_opens_settings_on_appearance(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let server = store_synced_session(&ports);
    let cx = open_shell(cx, &ports, &server);
    assert!(!is_shown(cx, &icon_button(messages::CLOSE_SETTINGS)));

    click(cx, &icon_button(messages::SETTINGS));

    wait_for(cx, &format!("list-row {} selected", messages::APPEARANCE));
    assert!(is_shown(cx, &text(messages::MODE)));
    assert!(is_shown(cx, &text(messages::THEME)));
    assert!(is_shown(cx, &text(messages::MOTION)));
}

#[gpui::test]
fn the_settings_shortcut_opens_settings(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let server = store_synced_session(&ports);
    let cx = open_shell(cx, &ports, &server);

    cx.simulate_keystrokes(SETTINGS_KEYSTROKE);

    wait_for(cx, &icon_button(messages::CLOSE_SETTINGS));
}

#[gpui::test]
fn escape_closes_settings(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let cx = open_settings(cx, &ports);

    cx.simulate_keystrokes("escape");

    wait_until_gone(cx, &icon_button(messages::CLOSE_SETTINGS));
}

#[gpui::test]
fn the_close_button_closes_settings(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let cx = open_settings(cx, &ports);

    click(cx, &icon_button(messages::CLOSE_SETTINGS));

    wait_until_gone(cx, &icon_button(messages::CLOSE_SETTINGS));
}

#[gpui::test]
fn the_gear_closes_the_settings_it_opened(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let cx = open_settings(cx, &ports);

    click(cx, &icon_button(messages::SETTINGS));

    wait_until_gone(cx, &icon_button(messages::CLOSE_SETTINGS));
}

#[gpui::test]
fn sign_in_has_no_way_into_settings(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let cx = open_app(cx, &ports, NOWHERE.to_owned());
    assert!(!is_shown(cx, &icon_button(messages::SETTINGS)));

    cx.simulate_keystrokes(SETTINGS_KEYSTROKE);
    cx.run_until_parked();

    assert!(!is_shown(cx, &icon_button(messages::CLOSE_SETTINGS)));
}

#[gpui::test]
fn the_first_sync_has_no_way_into_settings(cx: &mut TestAppContext) {
    let ports = Ports::new();
    // The server has no sliding sync, so the first-sync page stays.
    let server = ports.block_on(async {
        let server = Homeserver::new().await;
        server.mount_password_flow().await;
        server.mount_password_login("alice", "pw").await;
        server
    });
    ports.store_session(&server);
    let cx = open_app(cx, &ports, server.address());
    wait_for(cx, &button(messages::SIGN_OUT));
    assert!(!is_shown(cx, &icon_button(messages::SETTINGS)));

    cx.simulate_keystrokes(SETTINGS_KEYSTROKE);
    cx.run_until_parked();

    assert!(!is_shown(cx, &icon_button(messages::CLOSE_SETTINGS)));
}

#[gpui::test]
fn appearance_shows_the_kept_choices(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let dark_and_still = AppSettings {
        mode: Mode::Dark,
        motion: Motion::Reduced,
    };
    ports.block_on(ports.settings.write(dark_and_still)).unwrap();

    let cx = open_settings(cx, &ports);

    assert!(is_shown(cx, &chosen(messages::MODE, messages::DARK)));
    assert!(is_shown(cx, &chosen(messages::MOTION, messages::REDUCED)));
    assert!(is_shown(cx, "theme matcha chosen"));
    assert!(is_shown(cx, "theme matcha pictured Dark"));
}

#[gpui::test]
fn appearance_with_nothing_kept_follows_the_system(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let cx = open_settings(cx, &ports);

    assert!(is_shown(cx, &chosen(messages::MODE, messages::SYSTEM)));
    assert!(is_shown(cx, &chosen(messages::MOTION, messages::SYSTEM)));
    assert!(is_shown(cx, "theme matcha pictured Both"));
}

#[gpui::test]
fn a_chosen_mode_is_worn_and_kept(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let cx = open_settings(cx, &ports);

    click(cx, &option(messages::MODE, messages::DARK));

    wait_for(cx, &chosen(messages::MODE, messages::DARK));
    wait_until(cx, |cx| wears(cx, WindowAppearance::Dark));
    assert!(is_shown(cx, "theme matcha pictured Dark"));
    wait_until(cx, |_| kept(&ports).is_some_and(|kept| kept.mode == Mode::Dark));
}

#[gpui::test]
fn a_chosen_motion_is_used_and_kept(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let cx = open_settings(cx, &ports);

    click(cx, &option(messages::MOTION, messages::REDUCED));

    wait_for(cx, &chosen(messages::MOTION, messages::REDUCED));
    wait_until(cx, |cx| cx.read(App::reduce_motion));
    wait_until(cx, |_| kept(&ports).is_some_and(|kept| kept.motion == Motion::Reduced));
}

#[gpui::test]
fn a_settings_file_that_cant_be_read_is_named_with_its_cause(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let server = store_synced_session(&ports);
    ports.settings.fail_next_read_with(SettingsReadError {
        cause: "expected value at line 3 column 1".to_owned(),
    });

    let cx = open_shell(cx, &ports, &server);
    click(cx, &icon_button(messages::SETTINGS));

    wait_for(
        cx,
        &error_banner(messages::COULDNT_READ_SETTINGS, "Expected value at line 3 column 1."),
    );
    // The defaults stand in for what couldn't be read.
    assert!(is_shown(cx, &chosen(messages::MODE, messages::SYSTEM)));
}

#[gpui::test]
fn a_choice_that_cant_be_saved_is_used_and_the_failure_named(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let cx = open_settings(cx, &ports);
    let failure = error_banner(messages::COULDNT_SAVE_SETTINGS, "Permission denied (os error 13).");
    assert!(!is_shown(cx, &failure));
    ports.settings.fail_next_write_with(SettingsWriteError {
        cause: "Permission denied (os error 13)".to_owned(),
    });

    click(cx, &option(messages::MOTION, messages::REDUCED));

    wait_for(cx, &failure);
    assert!(is_shown(cx, &chosen(messages::MOTION, messages::REDUCED)));
    assert!(cx.read(App::reduce_motion));
    assert_eq!(kept(&ports), None);
}

#[gpui::test]
fn the_next_save_that_works_takes_the_failure_away(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let cx = open_settings(cx, &ports);
    let failure = error_banner(messages::COULDNT_SAVE_SETTINGS, "Permission denied (os error 13).");
    ports.settings.fail_next_write_with(SettingsWriteError {
        cause: "Permission denied (os error 13)".to_owned(),
    });
    click(cx, &option(messages::MOTION, messages::REDUCED));
    wait_for(cx, &failure);

    click(cx, &option(messages::MODE, messages::LIGHT));

    wait_until_gone(cx, &failure);
    assert_eq!(
        kept(&ports),
        Some(AppSettings {
            mode: Mode::Light,
            motion: Motion::Reduced,
        })
    );
}

#[gpui::test]
fn a_failure_is_still_named_when_settings_opens_again(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let cx = open_settings(cx, &ports);
    let failure = error_banner(messages::COULDNT_SAVE_SETTINGS, "Permission denied (os error 13).");
    ports.settings.fail_next_write_with(SettingsWriteError {
        cause: "Permission denied (os error 13)".to_owned(),
    });
    click(cx, &option(messages::MODE, messages::DARK));
    wait_for(cx, &failure);

    cx.simulate_keystrokes("escape");
    wait_until_gone(cx, &failure);
    click(cx, &icon_button(messages::SETTINGS));

    wait_for(cx, &failure);
}
