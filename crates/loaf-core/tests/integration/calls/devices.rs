//! The audio devices a call captures from and plays on.

use loaf_core::calls::{AudioDirection, DeviceFallback};

use super::*;

/// The machine's devices: the built-in ones, with a headset when it
/// `has_headset`.
fn machine(has_headset: bool) -> AudioDevices {
    let device = |name: &str| AudioDevice {
        id: AudioDeviceId::from(name.to_owned()),
        name: name.to_owned(),
    };
    let headset = has_headset.then(|| device("Headset"));
    AudioDevices {
        inputs: [device("Built-in Microphone")]
            .into_iter()
            .chain(headset.clone())
            .collect(),
        default_input: Some("Built-in Microphone".to_owned()),
        outputs: [device("Built-in Speakers")].into_iter().chain(headset).collect(),
        default_output: Some("Built-in Speakers".to_owned()),
    }
}

/// An account in the lounge whose machine has a headset, chosen for both
/// directions.
async fn account_with_headset_chosen() -> Fixture {
    let fixture = account_in_lounge().await;
    fixture.device.media.set_devices(machine(true));
    fixture.calls().choose_input(device_named("Headset"));
    fixture.calls().choose_output(device_named("Headset"));
    fixture
}

#[tokio::test]
async fn a_chosen_device_is_used_at_join() {
    let fixture = account_with_headset_chosen().await;
    // Something else moved the engine off it since.
    fixture
        .device
        .media
        .use_devices(DeviceChoice::SystemDefault, DeviceChoice::SystemDefault);

    fixture.join_lounge().await;

    let headset = device_named("Headset");
    assert_eq!(fixture.device.media.chosen(), (headset.clone(), headset));
}

#[tokio::test]
async fn a_remembered_device_that_is_gone_gives_the_default_and_stays_remembered() {
    let fixture = account_with_headset_chosen().await;
    let mut fallbacks = fixture.calls().device_fallbacks();
    fixture.device.media.set_devices(machine(false));

    fixture.join_lounge().await;

    let default = (DeviceChoice::SystemDefault, DeviceChoice::SystemDefault);
    assert_eq!(fixture.device.media.chosen(), default);
    let settings = audio_of(&fixture.calls()).await;
    assert_eq!(
        (settings.input, settings.output),
        (device_named("Headset"), device_named("Headset"))
    );
    // Nothing fell back: the device wasn't in use.
    timeout(Duration::from_millis(100), fallbacks.next()).await.unwrap_err();

    // It is back for the next call.
    fixture.calls().leave().await;
    fixture.device.media.set_devices(machine(true));
    fixture.join_lounge().await;

    let headset = device_named("Headset");
    assert_eq!(fixture.device.media.chosen(), (headset.clone(), headset));
}

#[tokio::test]
async fn a_device_that_falls_back_mid_call_is_reported() {
    let fixture = account_with_headset_chosen().await;
    let mut fallbacks = fixture.calls().device_fallbacks();
    fixture.join_lounge().await;

    fixture.emit(
        &fixture.tokens,
        MediaEvent::DeviceFellBack {
            direction: AudioDirection::Output,
            gone: "Headset".to_owned(),
            now: "Built-in Speakers".to_owned(),
        },
    );

    let fallback = timeout(Duration::from_secs(5), fallbacks.next()).await.unwrap();
    assert_eq!(
        fallback,
        Some(DeviceFallback {
            direction: AudioDirection::Output,
            gone: "Headset".to_owned(),
            now: "Built-in Speakers".to_owned(),
        })
    );
    // The choice is kept for the next call.
    assert_eq!(audio_of(&fixture.calls()).await.output, device_named("Headset"));
}

#[tokio::test]
async fn choosing_a_device_mid_call_reaches_the_engine() {
    let fixture = account_in_lounge().await;
    fixture.device.media.set_devices(machine(true));
    fixture.join_lounge().await;

    fixture.calls().choose_output(device_named("Headset"));

    assert_eq!(
        fixture.device.media.chosen(),
        (DeviceChoice::SystemDefault, device_named("Headset"))
    );
}

#[tokio::test]
async fn an_input_appearing_publishes_the_microphone() {
    let fixture = account_in_lounge().await;
    let no_input = "no input device was found".to_owned();
    fixture.device.media.refuse_microphone(MediaError::NoAudioInput {
        message: no_input.clone(),
    });
    fixture.join_lounge().await;
    fixture
        .wait_for_unsent(&[CallError::NoAudioInput { text: no_input }])
        .await;

    fixture.device.media.allow_microphone();
    fixture.emit(&fixture.tokens, MediaEvent::InputsChanged);

    fixture.wait_for_published(&[false]).await;
    fixture.wait_for_unsent(&[]).await;
}
