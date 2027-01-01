//! The app's own settings: read at launch, kept before they show.

use loaf_core::ports::settings_store::{SettingsStore as _, SettingsStoreError};
use loaf_core::settings::{AppSettings, Appearance, DevMode, LinkPreviews, Motion, SettingsError};

use crate::support::TestDevice;

/// A write the store refuses, in its words.
fn refused() -> SettingsStoreError {
    SettingsStoreError::CouldntWrite {
        message: "disk full".to_owned(),
    }
}

#[tokio::test]
async fn nothing_kept_means_nothing_picked() {
    let device = TestDevice::new();

    let core = device.launch().await;

    assert_eq!(core.settings().get(), AppSettings::default());
    assert_eq!(core.settings().load_error(), None);
}

#[tokio::test]
async fn kept_settings_are_read_at_launch() {
    let device = TestDevice::new();
    let dark = AppSettings {
        appearance: Some(Appearance::Dark),
        ..AppSettings::default()
    };
    device.settings.write(&dark).await.unwrap();

    let core = device.launch().await;

    assert_eq!(core.settings().get(), dark);
}

#[tokio::test]
async fn a_picked_appearance_is_kept_and_shown() {
    let device = TestDevice::new();
    let core = device.launch().await;

    core.settings().set_appearance(Appearance::Dark).await.unwrap();

    let dark = AppSettings {
        appearance: Some(Appearance::Dark),
        ..AppSettings::default()
    };
    assert_eq!(device.settings.read().await.unwrap(), Some(dark.clone()));
    assert_eq!(core.settings().get(), dark);
}

#[tokio::test]
async fn an_appearance_the_store_refuses_is_not_shown() {
    let device = TestDevice::new();
    let core = device.launch().await;
    device.settings.fail_next_write_with(refused());

    let set = core.settings().set_appearance(Appearance::Dark).await;

    assert_eq!(set, Err(SettingsError::Store(refused())));
    assert_eq!(core.settings().get(), AppSettings::default());
    assert_eq!(device.settings.read().await.unwrap(), None);
}

#[tokio::test]
async fn unreadable_settings_start_from_nothing_picked_and_say_why() {
    let device = TestDevice::new();
    let unreadable = SettingsStoreError::Unreadable {
        cause: "expected value at line 1 column 1".to_owned(),
    };
    device.settings.fail_next_read_with(unreadable.clone());

    let core = device.launch().await;

    assert_eq!(core.settings().get(), AppSettings::default());
    assert_eq!(core.settings().load_error(), Some(unreadable));
}

#[tokio::test]
async fn a_kept_pick_ends_why_the_settings_couldnt_be_read() {
    let device = TestDevice::new();
    device.settings.fail_next_read_with(SettingsStoreError::Unreadable {
        cause: "expected value at line 1 column 1".to_owned(),
    });
    let core = device.launch().await;

    core.settings().set_appearance(Appearance::Dark).await.unwrap();

    assert_eq!(core.settings().load_error(), None);
}

#[tokio::test]
async fn a_refused_pick_keeps_why_the_settings_couldnt_be_read() {
    let device = TestDevice::new();
    let unreadable = SettingsStoreError::Unreadable {
        cause: "expected value at line 1 column 1".to_owned(),
    };
    device.settings.fail_next_read_with(unreadable.clone());
    let core = device.launch().await;
    device.settings.fail_next_write_with(SettingsStoreError::CouldntWrite {
        message: "Permission denied (os error 13)".to_owned(),
    });

    drop(core.settings().set_appearance(Appearance::Dark).await);

    assert_eq!(core.settings().load_error(), Some(unreadable));
}

#[tokio::test]
async fn changes_start_with_the_settings_now_then_follow_each_pick() {
    let device = TestDevice::new();
    let core = device.launch().await;
    let mut changes = core.settings().changes();

    assert_eq!(changes.next().await, Some(AppSettings::default()));
    core.settings().set_appearance(Appearance::Light).await.unwrap();

    assert_eq!(
        changes.next().await,
        Some(AppSettings {
            appearance: Some(Appearance::Light),
            ..AppSettings::default()
        })
    );
}

#[tokio::test]
async fn a_picked_motion_is_kept_and_shown() {
    let device = TestDevice::new();
    let core = device.launch().await;

    core.settings().set_motion(Motion::Reduced).await.unwrap();

    let reduced = AppSettings {
        motion: Some(Motion::Reduced),
        ..AppSettings::default()
    };
    assert_eq!(device.settings.read().await.unwrap(), Some(reduced.clone()));
    assert_eq!(core.settings().get(), reduced);
}

#[tokio::test]
async fn a_motion_the_store_refuses_is_not_shown() {
    let device = TestDevice::new();
    let core = device.launch().await;
    device.settings.fail_next_write_with(refused());

    let set = core.settings().set_motion(Motion::Reduced).await;

    assert_eq!(set, Err(SettingsError::Store(refused())));
    assert_eq!(core.settings().get(), AppSettings::default());
}

#[tokio::test]
async fn picking_one_setting_keeps_the_others() {
    let device = TestDevice::new();
    let core = device.launch().await;

    core.settings().set_appearance(Appearance::Dark).await.unwrap();
    core.settings().set_motion(Motion::Reduced).await.unwrap();
    core.settings().set_appearance(Appearance::Light).await.unwrap();

    let both = AppSettings {
        appearance: Some(Appearance::Light),
        motion: Some(Motion::Reduced),
        ..AppSettings::default()
    };
    assert_eq!(device.settings.read().await.unwrap(), Some(both.clone()));
    assert_eq!(core.settings().get(), both);
}

#[tokio::test]
async fn picked_link_previews_are_kept_and_shown() {
    let device = TestDevice::new();
    let core = device.launch().await;

    core.settings().set_link_previews(LinkPreviews::Off).await.unwrap();

    let off = AppSettings {
        link_previews: Some(LinkPreviews::Off),
        ..AppSettings::default()
    };
    assert_eq!(device.settings.read().await.unwrap(), Some(off.clone()));
    assert_eq!(core.settings().get(), off);
}

#[tokio::test]
async fn link_previews_are_on_until_picked() {
    assert_eq!(AppSettings::default().link_previews(), LinkPreviews::On);
}

#[tokio::test]
async fn a_picked_dev_mode_is_kept_and_shown() {
    let device = TestDevice::new();
    let core = device.launch().await;

    core.settings().set_dev_mode(DevMode::On).await.unwrap();

    let on = AppSettings {
        dev_mode: Some(DevMode::On),
        ..AppSettings::default()
    };
    assert_eq!(device.settings.read().await.unwrap(), Some(on.clone()));
    assert_eq!(core.settings().get(), on);
}

#[tokio::test]
async fn dev_mode_is_off_until_picked() {
    assert_eq!(AppSettings::default().dev_mode(), DevMode::Off);
}
