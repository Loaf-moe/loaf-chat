//! Updates: the title bar's update button and its popover in each state, and
//! the toast for a failure the person should know of.

use std::path::PathBuf;

use gpui::{TestAppContext, VisualTestContext};
use gpui_updater::{DriverEvent, ErrorKind, Version};
use loaf_core::test_support::SyncedRoom;
use loaf_desktop::UpdateBackend;
use loaf_desktop::messages;

use crate::scripted_updates::ScriptedUpdates;
use crate::support::{
    Homeserver, Ports, button, click, error_banner, icon_button, is_shown, list_row, open_app, sign_in, text, wait_for,
    wait_until_gone,
};

/// The release the tests find.
fn version() -> Version {
    Version::new(0, 2, 1)
}

/// A build that replaces its own AppImage.
fn appimage() -> UpdateBackend {
    UpdateBackend::AppImage {
        file: PathBuf::from("/opt/Loaf-Chat.AppImage"),
    }
}

/// Signs in to an account with one room and waits for its row, in an app
/// whose updater a test scripts.
fn open(cx: &mut TestAppContext, backend: UpdateBackend) -> (&mut VisualTestContext, ScriptedUpdates) {
    let ports = Ports::new();
    let server = ports.block_on(async {
        let server = Homeserver::new().await;
        server
            .mount_synced_account(&[SyncedRoom::room("!kitchen:example.org", "kitchen")], 1)
            .await;
        server
    });
    let cx = open_app(cx, &ports, server.address());
    sign_in(cx, &ports, &server);
    wait_for(cx, &list_row("kitchen"));
    let updates = ScriptedUpdates::give_the_app(cx, backend);
    (cx, updates)
}

/// The labels of every banner an update's failure can show for `version`.
fn failure_banners(version: &Version) -> [String; 4] {
    let install = format!("couldn't install loaf {version}");
    [
        error_banner(
            &format!("couldn't verify loaf {version}"),
            "The download didn't match its signature, so loaf didn't install it.",
        ),
        error_banner(
            &format!("couldn't download loaf {version}"),
            "loaf can't write to the folder its AppImage is in.",
        ),
        error_banner(&install, "loaf will try again the next time it quits."),
        error_banner(&install, "Flatpak reported an error installing it."),
    ]
}

/// Whether any update failure banner for `version` shows.
fn shows_a_failure(cx: &mut VisualTestContext, version: &Version) -> bool {
    failure_banners(version).iter().any(|banner| is_shown(cx, banner))
}

#[gpui::test]
fn no_update_draws_no_button(cx: &mut TestAppContext) {
    let (cx, updates) = open(cx, appimage());
    updates.emit(cx, DriverEvent::Checking);
    updates.emit(cx, DriverEvent::UpToDate);
    for label in [
        messages::UPDATE_DOWNLOADING,
        messages::UPDATE_READY,
        messages::UPDATE_AVAILABLE,
    ] {
        assert!(!is_shown(cx, &icon_button(label)), "{label}");
    }
}

#[gpui::test]
fn a_download_draws_the_button_and_its_share(cx: &mut TestAppContext) {
    let (cx, updates) = open(cx, appimage());
    updates.find(cx, "0.2.1");
    updates.emit(
        cx,
        DriverEvent::Downloading {
            downloaded: 42,
            total: Some(100),
        },
    );
    click(cx, &icon_button(messages::UPDATE_DOWNLOADING));
    cx.run_until_parked();
    assert!(is_shown(cx, &text("loaf 0.2.1")));
    assert!(is_shown(cx, &text("downloading")));
    assert!(is_shown(cx, &text("42%")));
    assert!(is_shown(cx, "progress 42"));
}

#[gpui::test]
fn a_download_of_unknown_size_shows_no_share(cx: &mut TestAppContext) {
    let (cx, updates) = open(cx, UpdateBackend::Sparkle);
    updates.find(cx, "0.2.1");
    updates.emit(
        cx,
        DriverEvent::Downloading {
            downloaded: 0,
            total: None,
        },
    );
    click(cx, &icon_button(messages::UPDATE_DOWNLOADING));
    cx.run_until_parked();
    assert!(is_shown(cx, &text("loaf 0.2.1")));
    assert!(is_shown(cx, &text("downloading")));
    assert!(!is_shown(cx, &text("0%")));
}

#[gpui::test]
fn a_ready_update_offers_the_restart(cx: &mut TestAppContext) {
    let (cx, updates) = open(cx, appimage());
    updates.find(cx, "0.2.1");
    updates.emit(cx, DriverEvent::ReadyToRelaunch(version()));
    click(cx, &icon_button(messages::UPDATE_READY));
    cx.run_until_parked();
    assert!(is_shown(cx, &text("loaf 0.2.1 is ready")));
    assert_eq!(updates.relaunches(), 0);
    click(cx, &button("restart to update"));
    cx.run_until_parked();
    assert_eq!(updates.relaunches(), 1);
}

#[gpui::test]
fn a_second_press_of_restart_asks_for_nothing_more(cx: &mut TestAppContext) {
    let (cx, updates) = open(cx, appimage());
    updates.find(cx, "0.2.1");
    updates.emit(cx, DriverEvent::ReadyToRelaunch(version()));
    click(cx, &icon_button(messages::UPDATE_READY));
    cx.run_until_parked();
    click(cx, &button("restart to update"));
    cx.run_until_parked();
    click(cx, &button("restart to update"));
    cx.run_until_parked();
    assert_eq!(updates.relaunches(), 1);
}

#[gpui::test]
fn the_popover_closes_when_its_update_is_gone(cx: &mut TestAppContext) {
    let (cx, updates) = open(cx, appimage());
    updates.find(cx, "0.2.1");
    updates.emit(cx, DriverEvent::ReadyToRelaunch(version()));
    click(cx, &icon_button(messages::UPDATE_READY));
    cx.run_until_parked();
    updates.emit(cx, DriverEvent::UpToDate);
    wait_until_gone(cx, &text("loaf 0.2.1 is ready"));
    // The next update's popover starts closed.
    updates.find(cx, "0.2.2");
    updates.emit(cx, DriverEvent::ReadyToRelaunch(Version::new(0, 2, 2)));
    assert!(is_shown(cx, &icon_button(messages::UPDATE_READY)));
    assert!(!is_shown(cx, &text("loaf 0.2.2 is ready")));
}

#[gpui::test]
fn an_update_flatpak_holds_back_names_flatpak_update(cx: &mut TestAppContext) {
    let (cx, updates) = open(cx, UpdateBackend::Flatpak);
    updates.find(cx, "0.2.1");
    click(cx, &icon_button(messages::UPDATE_AVAILABLE));
    cx.run_until_parked();
    assert!(is_shown(cx, &text("loaf 0.2.1 is available")));
    assert!(is_shown(cx, "code flatpak update"));
    assert!(!is_shown(cx, &button("restart to update")));
}

#[gpui::test]
fn a_bad_signature_shows_the_verify_banner(cx: &mut TestAppContext) {
    let (cx, updates) = open(cx, appimage());
    updates.find(cx, "0.2.1");
    updates.fail(cx, ErrorKind::Verification);
    wait_for(cx, &failure_banners(&version())[0]);
}

#[gpui::test]
fn a_network_failure_shows_no_banner(cx: &mut TestAppContext) {
    let (cx, updates) = open(cx, appimage());
    updates.find(cx, "0.2.1");
    updates.fail(cx, ErrorKind::Network);
    assert!(!shows_a_failure(cx, &version()));
}

#[gpui::test]
fn a_folder_that_cant_be_written_shows_the_download_banner(cx: &mut TestAppContext) {
    let (cx, updates) = open(cx, appimage());
    updates.find(cx, "0.2.1");
    updates.fail(cx, ErrorKind::Permission);
    wait_for(cx, &failure_banners(&version())[1]);
}

#[gpui::test]
fn a_failure_stays_through_the_next_check(cx: &mut TestAppContext) {
    let (cx, updates) = open(cx, appimage());
    updates.find(cx, "0.2.1");
    updates.fail(cx, ErrorKind::Verification);
    let banner = &failure_banners(&version())[0];
    wait_for(cx, banner);
    updates.emit(cx, DriverEvent::Checking);
    updates.find(cx, "0.2.1");
    assert!(is_shown(cx, banner));
}

#[gpui::test]
fn a_failure_goes_once_the_update_is_in_place(cx: &mut TestAppContext) {
    let (cx, updates) = open(cx, appimage());
    updates.find(cx, "0.2.1");
    updates.fail(cx, ErrorKind::Verification);
    let banner = &failure_banners(&version())[0];
    wait_for(cx, banner);
    updates.emit(cx, DriverEvent::Checking);
    updates.find(cx, "0.2.1");
    updates.emit(cx, DriverEvent::ReadyToRelaunch(version()));
    wait_until_gone(cx, banner);
}

#[gpui::test]
fn a_dismissed_banner_stays_away_for_that_version(cx: &mut TestAppContext) {
    let (cx, updates) = open(cx, appimage());
    updates.find(cx, "0.2.1");
    updates.fail(cx, ErrorKind::Verification);
    let banner = &failure_banners(&version())[0];
    wait_for(cx, banner);
    click(cx, &icon_button(messages::DISMISS));
    wait_until_gone(cx, banner);

    updates.emit(cx, DriverEvent::Checking);
    updates.find(cx, "0.2.1");
    updates.fail(cx, ErrorKind::Verification);
    assert!(!shows_a_failure(cx, &version()));

    updates.emit(cx, DriverEvent::Checking);
    updates.find(cx, "0.2.2");
    updates.fail(cx, ErrorKind::Verification);
    wait_for(cx, &failure_banners(&Version::new(0, 2, 2))[0]);
}

#[gpui::test]
fn a_failed_flatpak_restart_says_to_reopen_loaf(cx: &mut TestAppContext) {
    let (cx, updates) = open(cx, UpdateBackend::Flatpak);
    updates.find(cx, "0.2.1");
    updates.emit(cx, DriverEvent::ReadyToRelaunch(version()));
    click(cx, &icon_button(messages::UPDATE_READY));
    cx.run_until_parked();
    click(cx, &button("restart to update"));
    cx.run_until_parked();
    updates.fail(cx, ErrorKind::Install);
    wait_for(
        cx,
        &error_banner(
            "couldn't restart into loaf 0.2.1",
            "Quit and reopen loaf to get the update.",
        ),
    );
}

#[gpui::test]
fn a_failed_restart_shows_the_install_banner(cx: &mut TestAppContext) {
    let (cx, updates) = open(cx, appimage());
    updates.find(cx, "0.2.1");
    updates.emit(cx, DriverEvent::ReadyToRelaunch(version()));
    click(cx, &icon_button(messages::UPDATE_READY));
    cx.run_until_parked();
    click(cx, &button("restart to update"));
    cx.run_until_parked();
    updates.fail(cx, ErrorKind::Other);
    wait_for(cx, &failure_banners(&version())[2]);
}

#[gpui::test]
fn a_failed_flatpak_install_shows_its_banner(cx: &mut TestAppContext) {
    let (cx, updates) = open(cx, UpdateBackend::Flatpak);
    updates.find(cx, "0.2.1");
    updates.fail(cx, ErrorKind::Install);
    wait_for(cx, &failure_banners(&version())[3]);
}
