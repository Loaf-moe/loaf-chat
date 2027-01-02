//! The app's own settings: read at launch, applied as they are chosen, and
//! kept on the device.

use loaf_core::ports::settings_store::{SettingsReadError, SettingsStore as _, SettingsWriteError};
use loaf_core::settings::{AppSettings, Mode, Motion, SettingsFailure, SettingsState};

use crate::support::TestDevice;

/// A write the store refuses, in its words.
fn refused() -> SettingsWriteError {
    SettingsWriteError {
        cause: "Permission denied (os error 13)".to_owned(),
    }
}

/// A read the store fails, in its words.
fn unreadable() -> SettingsReadError {
    SettingsReadError {
        cause: "expected value at line 3 column 1".to_owned(),
    }
}

/// Dark mode, with the motion left to the system.
fn dark() -> AppSettings {
    AppSettings {
        mode: Mode::Dark,
        motion: Motion::System,
    }
}

#[tokio::test]
async fn nothing_kept_follows_the_system() {
    let device = TestDevice::new();

    let core = device.launch().await;

    let system = AppSettings {
        mode: Mode::System,
        motion: Motion::System,
    };
    assert_eq!(
        core.settings().state().get(),
        SettingsState {
            chosen: system,
            failure: None
        }
    );
}

#[tokio::test]
async fn kept_settings_are_read_at_launch() {
    let device = TestDevice::new();
    device.settings.write(dark()).await.unwrap();

    let core = device.launch().await;

    assert_eq!(core.settings().state().get().chosen, dark());
}

#[tokio::test]
async fn a_chosen_mode_is_published_and_kept() {
    let device = TestDevice::new();
    let core = device.launch().await;

    core.settings().set_mode(Mode::Dark).await;

    assert_eq!(
        core.settings().state().get(),
        SettingsState {
            chosen: dark(),
            failure: None
        }
    );
    assert_eq!(device.settings.read().await.unwrap(), Some(dark()));
}

#[tokio::test]
async fn a_chosen_motion_leaves_the_mode() {
    let device = TestDevice::new();
    device.settings.write(dark()).await.unwrap();
    let core = device.launch().await;

    core.settings().set_motion(Motion::Reduced).await;

    let chosen = AppSettings {
        mode: Mode::Dark,
        motion: Motion::Reduced,
    };
    assert_eq!(core.settings().state().get().chosen, chosen);
    assert_eq!(device.settings.read().await.unwrap(), Some(chosen));
}

#[tokio::test]
async fn a_choice_the_store_wont_save_applies_and_says_why() {
    let device = TestDevice::new();
    let core = device.launch().await;
    device.settings.fail_next_write_with(refused());

    core.settings().set_mode(Mode::Dark).await;

    assert_eq!(
        core.settings().state().get(),
        SettingsState {
            chosen: dark(),
            failure: Some(SettingsFailure::Write(refused()))
        }
    );
    assert_eq!(device.settings.read().await.unwrap(), None);
}

#[tokio::test]
async fn the_next_saved_choice_clears_a_failed_save() {
    let device = TestDevice::new();
    let core = device.launch().await;
    device.settings.fail_next_write_with(refused());
    core.settings().set_mode(Mode::Dark).await;

    core.settings().set_motion(Motion::Full).await;

    let chosen = AppSettings {
        mode: Mode::Dark,
        motion: Motion::Full,
    };
    assert_eq!(core.settings().state().get(), SettingsState { chosen, failure: None });
    assert_eq!(device.settings.read().await.unwrap(), Some(chosen));
}

#[tokio::test]
async fn settings_that_cant_be_read_follow_the_system_and_say_why() {
    let device = TestDevice::new();
    device.settings.write(dark()).await.unwrap();
    device.settings.fail_next_read_with(unreadable());

    let core = device.launch().await;

    assert_eq!(
        core.settings().state().get(),
        SettingsState {
            chosen: AppSettings::default(),
            failure: Some(SettingsFailure::Read(unreadable()))
        }
    );
}

#[tokio::test]
async fn a_saved_choice_clears_a_failed_read() {
    let device = TestDevice::new();
    device.settings.fail_next_read_with(unreadable());
    let core = device.launch().await;

    core.settings().set_mode(Mode::Dark).await;

    assert_eq!(core.settings().state().get().failure, None);
    assert_eq!(device.settings.read().await.unwrap(), Some(dark()));
}

#[tokio::test]
async fn a_subscriber_gets_the_state_now_and_each_change() {
    let device = TestDevice::new();
    let core = device.launch().await;
    let mut states = core.settings().state();

    assert_eq!(states.next().await.unwrap().chosen, AppSettings::default());
    core.settings().set_mode(Mode::Dark).await;

    assert_eq!(states.next().await.unwrap().chosen, dark());
}
