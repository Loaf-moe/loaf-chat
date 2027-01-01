//! The settings page: opened from anywhere, its appearance and motion worn
//! at once and kept.

#[cfg(all(target_os = "linux", feature = "pipewire"))]
use gpui::{ScrollDelta, ScrollEvent, point, px, size};
use gpui::{TestAppContext, VisualTestContext};
#[cfg(all(target_os = "linux", feature = "pipewire"))]
use loaf_core::calls::MicrophoneProcessing;
use loaf_core::ports::settings_store::{SettingsStore as _, SettingsStoreError};
use loaf_core::settings::{AppSettings, Appearance, DevMode, LinkPreviews, Motion};
use loaf_core::test_support::SyncedRoom;
use loaf_desktop::messages;
use loaf_desktop::ui::theme::{Scheme, Theme};

#[cfg(all(target_os = "linux", feature = "portal"))]
use loaf_desktop::{PortalError, Unavailable};
#[cfg(target_os = "linux")]
use loaf_desktop::{Scheme as SystemScheme, SystemAppearance};

#[cfg(all(target_os = "linux", feature = "portal"))]
use crate::support::banner;
#[cfg(all(target_os = "linux", feature = "pipewire"))]
use crate::support::bounds;
#[cfg(target_os = "linux")]
use crate::support::open_app_on;
use crate::support::{
    Homeserver, Ports, button, click, error_banner, heading, icon_button, is_shown, open_app, sign_in, wait_for,
    wait_until,
};

/// The label of the appearance choice reading `option`.
fn appearance(option: &str) -> String {
    format!("segmented {} {option}", messages::APPEARANCE)
}

/// The label of the appearance choice reading `option` while it's chosen.
fn chosen(option: &str) -> String {
    format!("{} chosen", appearance(option))
}

/// The label of the motion choice reading `option`.
fn motion(option: &str) -> String {
    format!("segmented {} {option}", messages::MOTION)
}

/// The label of the motion choice reading `option` while it's chosen.
fn chosen_motion(option: &str) -> String {
    format!("{} chosen", motion(option))
}

/// Whether the app's transitions jump.
fn reduces_motion(cx: &mut VisualTestContext) -> bool {
    cx.read(gpui::App::reduce_motion)
}

/// A password server, with the app open on it, signed out.
fn open_signed_out(cx: &mut TestAppContext, ports: &Ports) -> &'static mut VisualTestContext {
    let server = password_server(ports);
    let cx = open_app(cx, ports, server.address());
    wait_for(cx, &button(messages::USE_A_PASSWORD));
    cx
}

/// A server offering password sign-in.
fn password_server(ports: &Ports) -> Homeserver {
    ports.block_on(async {
        let server = Homeserver::new().await;
        server.mount_password_flow().await;
        server
    })
}

/// The app open signed out, the system reporting `system`.
#[cfg(target_os = "linux")]
fn open_signed_out_on(
    cx: &mut TestAppContext,
    ports: &Ports,
    system: SystemAppearance,
) -> &'static mut VisualTestContext {
    let server = password_server(ports);
    let cx = open_app_on(cx, ports, server.address(), system);
    wait_for(cx, &button(messages::USE_A_PASSWORD));
    cx
}

/// Opens settings from the sign-in page's gear.
fn open_settings(cx: &mut VisualTestContext) {
    click(cx, &icon_button(messages::SETTINGS));
    wait_for(cx, &heading(messages::SETTINGS));
}

/// Whether the window wears the theme's dark scheme.
fn wears_dark(cx: &mut VisualTestContext) -> bool {
    cx.read(|cx| *cx.global::<Scheme>() == cx.global::<Theme>().dark)
}

#[gpui::test]
fn the_gear_opens_settings_and_back_returns_to_sign_in(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let cx = open_signed_out(cx, &ports);

    open_settings(cx);
    assert!(!is_shown(cx, &button(messages::USE_A_PASSWORD)));
    click(cx, &icon_button(messages::BACK));

    wait_for(cx, &button(messages::USE_A_PASSWORD));
    assert!(!is_shown(cx, &heading(messages::SETTINGS)));
}

#[gpui::test]
fn the_shortcut_opens_settings_and_escape_leaves(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let cx = open_signed_out(cx, &ports);

    cx.simulate_keystrokes(loaf_desktop::SETTINGS_KEYSTROKE);
    wait_for(cx, &heading(messages::SETTINGS));
    cx.simulate_keystrokes("escape");

    wait_for(cx, &button(messages::USE_A_PASSWORD));
}

#[gpui::test]
fn the_profile_cards_gear_opens_settings_and_back_returns_to_the_shell(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let rooms = [SyncedRoom::room("!kitchen:example.org", "kitchen")];
    let server = ports.block_on(async {
        let server = Homeserver::new().await;
        server.mount_synced_account(&rooms, 1).await;
        server
    });
    let cx = open_app(cx, &ports, server.address());
    sign_in(cx, &ports, &server);
    wait_for(cx, "space-rail");

    open_settings(cx);
    assert!(!is_shown(cx, "space-rail"));
    click(cx, &icon_button(messages::BACK));

    wait_for(cx, "space-rail");
}

/// Opens settings from the profile card of an account signed in.
#[cfg(all(target_os = "linux", feature = "pipewire"))]
fn open_signed_in_settings<'cx>(cx: &'cx mut TestAppContext, ports: &Ports) -> &'cx mut VisualTestContext {
    let rooms = [SyncedRoom::room("!kitchen:example.org", "kitchen")];
    let server = ports.block_on(async {
        let server = Homeserver::new().await;
        server.mount_synced_account(&rooms, 1).await;
        server
    });
    let cx = open_app(cx, ports, server.address());
    sign_in(cx, ports, &server);
    wait_for(cx, "space-rail");
    open_settings(cx);
    cx
}

/// Clicks the switch whose id is `id`.
fn toggle(cx: &mut VisualTestContext, id: &str) {
    click(cx, &format!("switch {id} track"));
    cx.run_until_parked();
}

#[cfg(all(target_os = "linux", feature = "pipewire"))]
#[gpui::test]
fn a_microphone_process_switched_off_reaches_the_engine_alone(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let cx = open_signed_in_settings(cx, &ports);

    toggle(cx, "noise-suppression");

    wait_until(cx, |_| {
        ports.media.microphone_processing()
            == MicrophoneProcessing {
                noise_suppression: false,
                ..MicrophoneProcessing::default()
            }
    });
}

#[cfg(all(target_os = "linux", feature = "pipewire"))]
#[gpui::test]
fn processing_switched_off_reaches_the_engine_and_holds_each_process(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let cx = open_signed_in_settings(cx, &ports);
    let off = MicrophoneProcessing {
        on: false,
        ..MicrophoneProcessing::default()
    };

    toggle(cx, "microphone-processing");
    wait_until(cx, |_| ports.media.microphone_processing() == off);
    toggle(cx, "echo-cancellation");

    assert_eq!(
        ports.media.microphone_processing(),
        off,
        "each process waits while it's off"
    );
}

#[cfg(all(target_os = "linux", feature = "pipewire"))]
#[gpui::test]
fn settings_taller_than_the_window_scroll_to_their_last_switch(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let cx = open_signed_in_settings(cx, &ports);
    let short = size(px(760.0), px(300.0));
    cx.simulate_resize(short);
    cx.run_until_parked();
    let last = "switch gain-control track";
    assert!(bounds(cx, last).bottom() > short.height);

    let position = bounds(cx, &heading(messages::SETTINGS)).center();
    cx.simulate_event(ScrollEvent {
        position,
        delta: ScrollDelta::Pixels(point(px(0.0), px(-100_000.0))),
        ..ScrollEvent::default()
    });
    cx.run_until_parked();

    assert!(bounds(cx, last).bottom() <= short.height, "{:?}", bounds(cx, last));
}

#[cfg(all(target_os = "linux", feature = "pipewire"))]
#[gpui::test]
fn signed_out_settings_show_no_microphone_processing(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let cx = open_signed_out(cx, &ports);
    open_settings(cx);

    assert!(!is_shown(cx, "switch microphone-processing track"));
}

#[gpui::test]
fn picking_dark_wears_it_and_keeps_it(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let cx = open_signed_out(cx, &ports);
    open_settings(cx);

    click(cx, &appearance(messages::DARK));

    wait_until(cx, wears_dark);
    assert!(is_shown(cx, &chosen(messages::DARK)));
    assert_eq!(
        ports.block_on(ports.settings.read()),
        Ok(Some(AppSettings {
            appearance: Some(Appearance::Dark),
            ..AppSettings::default()
        }))
    );
}

#[gpui::test]
fn a_kept_appearance_is_worn_at_launch(cx: &mut TestAppContext) {
    let ports = Ports::new();
    ports
        .block_on(ports.settings.write(&AppSettings {
            appearance: Some(Appearance::Dark),
            ..AppSettings::default()
        }))
        .unwrap();

    let cx = open_signed_out(cx, &ports);

    assert!(wears_dark(cx));
}

#[cfg(target_os = "linux")]
#[gpui::test]
fn on_linux_the_appearance_is_light_or_dark_starting_light(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let cx = open_signed_out(cx, &ports);
    open_settings(cx);

    assert!(is_shown(cx, &chosen(messages::LIGHT)));
    assert!(is_shown(cx, &appearance(messages::DARK)));
    assert!(!is_shown(cx, &appearance(messages::SYSTEM)));
}

#[cfg(target_os = "macos")]
#[gpui::test]
fn on_macos_the_appearance_starts_as_the_systems(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let cx = open_signed_out(cx, &ports);
    open_settings(cx);

    assert!(is_shown(cx, &chosen(messages::SYSTEM)));
}

#[gpui::test]
fn an_appearance_that_cant_be_kept_says_why_and_stays_as_it_was(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let cx = open_signed_out(cx, &ports);
    open_settings(cx);
    let refused = SettingsStoreError::CouldntWrite {
        message: "/data/settings.json: Permission denied (os error 13)".to_owned(),
    };
    ports.settings.fail_next_write_with(refused.clone());

    click(cx, &appearance(messages::DARK));

    wait_for(
        cx,
        &error_banner(
            messages::COULDNT_SAVE_SETTINGS,
            &messages::settings_store_cause(&refused),
        ),
    );
    assert!(!wears_dark(cx));
    assert!(!is_shown(cx, &chosen(messages::DARK)));
}

#[gpui::test]
fn settings_that_couldnt_be_read_say_why(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let unreadable = SettingsStoreError::Unreadable {
        cause: "/data/settings.json: expected value at line 1 column 1".to_owned(),
    };
    ports.settings.fail_next_read_with(unreadable.clone());
    let cx = open_signed_out(cx, &ports);

    open_settings(cx);

    assert!(is_shown(
        cx,
        &error_banner(
            messages::COULDNT_READ_SETTINGS,
            &messages::settings_store_cause(&unreadable)
        )
    ));
}

/// Keeps "system" as the picked appearance.
#[cfg(all(target_os = "linux", feature = "portal"))]
fn pick_system(ports: &Ports) {
    ports
        .block_on(ports.settings.write(&AppSettings {
            appearance: Some(Appearance::System),
            ..AppSettings::default()
        }))
        .unwrap();
}

/// The desktop now reports `system`.
#[cfg(target_os = "linux")]
fn report(cx: &mut VisualTestContext, system: SystemAppearance) {
    cx.update(|_, cx| cx.set_global(system));
    cx.run_until_parked();
}

#[cfg(target_os = "linux")]
#[gpui::test]
fn on_linux_a_reported_dark_desktop_is_worn_with_nothing_picked(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let cx = open_signed_out_on(cx, &ports, SystemAppearance::Reported(SystemScheme::Dark));

    assert!(wears_dark(cx));
    open_settings(cx);
    assert!(is_shown(cx, &chosen(messages::SYSTEM)));
}

#[cfg(target_os = "linux")]
#[gpui::test]
fn on_linux_the_desktop_answering_late_is_worn_once_it_answers(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let cx = open_signed_out_on(cx, &ports, SystemAppearance::Asking);
    open_settings(cx);
    assert!(!wears_dark(cx));
    assert!(!is_shown(cx, &appearance(messages::SYSTEM)));

    report(cx, SystemAppearance::Reported(SystemScheme::Dark));

    assert!(wears_dark(cx));
    assert!(is_shown(cx, &chosen(messages::SYSTEM)));
}

#[cfg(all(target_os = "linux", feature = "portal"))]
#[gpui::test]
fn a_picked_system_appearance_the_portal_stops_reporting_is_light_and_says_why(cx: &mut TestAppContext) {
    let ports = Ports::new();
    pick_system(&ports);
    let cx = open_signed_out_on(cx, &ports, SystemAppearance::Reported(SystemScheme::Dark));
    open_settings(cx);
    assert!(wears_dark(cx));
    let missing = Unavailable::Portal(PortalError::NotProvided);

    report(cx, SystemAppearance::Unavailable(missing.clone()));

    assert!(is_shown(cx, &chosen(messages::SYSTEM)));
    assert!(is_shown(
        cx,
        &banner(
            messages::CANT_FOLLOW_SYSTEM_APPEARANCE,
            &messages::system_appearance_unavailable(&missing)
        )
    ));
    let light = cx.read(|cx| *cx.global::<Scheme>() == cx.global::<Theme>().light);
    assert!(light);
}

#[cfg(all(target_os = "linux", feature = "portal"))]
#[gpui::test]
fn a_picked_system_appearance_while_asking_says_nothing_yet(cx: &mut TestAppContext) {
    let ports = Ports::new();
    pick_system(&ports);
    let cx = open_signed_out_on(cx, &ports, SystemAppearance::Asking);
    open_settings(cx);

    assert!(is_shown(cx, &chosen(messages::SYSTEM)));
    assert!(!is_shown(
        cx,
        &banner(
            messages::CANT_FOLLOW_SYSTEM_APPEARANCE,
            &messages::system_appearance_unavailable(&Unavailable::Portal(PortalError::NotProvided))
        )
    ));
}

#[cfg(all(target_os = "linux", feature = "portal"))]
#[gpui::test]
fn a_portal_that_fails_after_asking_says_why_on_the_open_page(cx: &mut TestAppContext) {
    let ports = Ports::new();
    pick_system(&ports);
    let cx = open_signed_out_on(cx, &ports, SystemAppearance::Asking);
    open_settings(cx);
    let missing = Unavailable::Portal(PortalError::NotProvided);

    report(cx, SystemAppearance::Unavailable(missing.clone()));

    assert!(is_shown(
        cx,
        &banner(
            messages::CANT_FOLLOW_SYSTEM_APPEARANCE,
            &messages::system_appearance_unavailable(&missing)
        )
    ));
}

#[gpui::test]
fn picking_reduced_motion_reduces_it_and_keeps_it(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let cx = open_signed_out(cx, &ports);
    open_settings(cx);

    click(cx, &motion(messages::REDUCED));

    wait_until(cx, reduces_motion);
    assert!(is_shown(cx, &chosen_motion(messages::REDUCED)));
    assert_eq!(
        ports.block_on(ports.settings.read()),
        Ok(Some(AppSettings {
            motion: Some(Motion::Reduced),
            ..AppSettings::default()
        }))
    );
}

#[gpui::test]
fn picking_full_motion_after_reduced_lets_transitions_move(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let cx = open_signed_out(cx, &ports);
    open_settings(cx);
    click(cx, &motion(messages::REDUCED));
    wait_until(cx, reduces_motion);

    click(cx, &motion(messages::FULL));

    wait_until(cx, |cx| !reduces_motion(cx));
    assert!(is_shown(cx, &chosen_motion(messages::FULL)));
}

#[gpui::test]
fn a_kept_reduced_motion_is_worn_at_launch(cx: &mut TestAppContext) {
    let ports = Ports::new();
    ports
        .block_on(ports.settings.write(&AppSettings {
            motion: Some(Motion::Reduced),
            ..AppSettings::default()
        }))
        .unwrap();

    let cx = open_signed_out(cx, &ports);

    assert!(reduces_motion(cx));
}

#[gpui::test]
fn picking_motion_keeps_the_picked_appearance(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let cx = open_signed_out(cx, &ports);
    open_settings(cx);
    click(cx, &appearance(messages::DARK));
    wait_until(cx, wears_dark);

    click(cx, &motion(messages::REDUCED));

    wait_until(cx, reduces_motion);
    assert!(wears_dark(cx));
    assert!(is_shown(cx, &chosen(messages::DARK)));
}

#[cfg(target_os = "linux")]
#[gpui::test]
fn without_portal_support_motion_offers_no_system(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let cx = open_signed_out_on(
        cx,
        &ports,
        SystemAppearance::Unavailable(loaf_desktop::Unavailable::NotBuilt),
    );
    open_settings(cx);

    assert!(is_shown(cx, &chosen_motion(messages::FULL)));
    assert!(!is_shown(cx, &motion(messages::SYSTEM)));
}

#[cfg(all(target_os = "linux", feature = "portal"))]
#[gpui::test]
fn a_picked_system_motion_the_portal_stops_reporting_is_full_and_says_why(cx: &mut TestAppContext) {
    let ports = Ports::new();
    ports
        .block_on(ports.settings.write(&AppSettings {
            motion: Some(Motion::System),
            ..AppSettings::default()
        }))
        .unwrap();
    let cx = open_signed_out_on(cx, &ports, SystemAppearance::Reported(SystemScheme::Light));
    open_settings(cx);
    cx.update(|_, cx| cx.set_reduce_motion(true));
    let missing = Unavailable::Portal(PortalError::NotProvided);

    report(cx, SystemAppearance::Unavailable(missing.clone()));

    assert!(!reduces_motion(cx));
    assert!(is_shown(cx, &chosen_motion(messages::SYSTEM)));
    assert!(is_shown(
        cx,
        &banner(
            messages::CANT_FOLLOW_SYSTEM_MOTION,
            &messages::system_motion_unavailable(&missing)
        )
    ));
}

#[gpui::test]
fn switching_dev_mode_on_keeps_it(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let cx = open_signed_out(cx, &ports);
    open_settings(cx);

    toggle(cx, "dev-mode");

    let on = AppSettings {
        dev_mode: Some(DevMode::On),
        ..AppSettings::default()
    };
    wait_until(cx, |_| ports.block_on(ports.settings.read()) == Ok(Some(on.clone())));
}

#[gpui::test]
fn switching_link_previews_off_keeps_it(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let cx = open_signed_out(cx, &ports);
    open_settings(cx);

    toggle(cx, "link-previews");

    let off = AppSettings {
        link_previews: Some(LinkPreviews::Off),
        ..AppSettings::default()
    };
    wait_until(cx, |_| ports.block_on(ports.settings.read()) == Ok(Some(off.clone())));
}
