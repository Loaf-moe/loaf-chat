//! The audio devices a call captures from and plays on.

use loaf_core::calls::{AudioDirection, DeviceSwitch};

use super::*;

/// The machine's devices: the built-in ones, with a headset when it
/// `has_headset`.
fn machine(has_headset: bool) -> AudioDevices {
    let headset = has_headset.then(|| DeviceName::from("Headset"));
    AudioDevices {
        inputs: [DeviceName::from("Built-in Microphone")]
            .into_iter()
            .chain(headset.clone())
            .collect(),
        default_input: Some(DeviceName::from("Built-in Microphone")),
        outputs: [DeviceName::from("Built-in Speakers")]
            .into_iter()
            .chain(headset)
            .collect(),
        default_output: Some(DeviceName::from("Built-in Speakers")),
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
async fn a_device_that_falls_back_mid_call_is_reported() {
    let fixture = account_with_headset_chosen().await;
    let mut switches = fixture.calls().device_switches().unwrap();
    fixture.join_lounge().await;

    fixture.emit(
        &fixture.tokens,
        MediaEvent::DeviceFellBack {
            direction: AudioDirection::Output,
            gone: "Headset".to_owned(),
            now: "Built-in Speakers".to_owned(),
        },
    );

    let fallback = timeout(Duration::from_secs(5), switches.next()).await.unwrap();
    assert_eq!(
        fallback,
        Some(DeviceSwitch::FellBack {
            direction: AudioDirection::Output,
            gone: "Headset".to_owned(),
            now: "Built-in Speakers".to_owned(),
        })
    );
    // The choice is kept for the next call.
    assert_eq!(settings_of(&fixture.calls()).await.output, device_named("Headset"));
}

#[tokio::test]
async fn a_chosen_device_back_mid_call_is_reported() {
    let fixture = account_with_headset_chosen().await;
    let mut switches = fixture.calls().device_switches().unwrap();
    fixture.join_lounge().await;

    fixture.emit(
        &fixture.tokens,
        MediaEvent::DeviceReturned {
            direction: AudioDirection::Input,
            device: "Headset".to_owned(),
        },
    );

    let returned = timeout(Duration::from_secs(5), switches.next()).await.unwrap();
    assert_eq!(
        returned,
        Some(DeviceSwitch::Returned {
            direction: AudioDirection::Input,
            device: "Headset".to_owned(),
        })
    );
    assert_eq!(settings_of(&fixture.calls()).await.input, device_named("Headset"));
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
    fixture.device.media.refuse_microphone(MicrophoneError::NoInputDevice);
    fixture.join_lounge().await;
    fixture.wait_for_unsent(&[NotHeard::NoInputDevice]).await;

    fixture.device.media.allow_microphone();
    fixture.emit(&fixture.tokens, MediaEvent::InputsChanged);

    fixture.wait_for_published(&[false]).await;
    fixture.wait_for_unsent(&[]).await;
}

#[tokio::test]
async fn a_device_the_engine_cant_move_to_stays_chosen() {
    let fixture = account_in_lounge().await;
    fixture.device.media.set_devices(machine(true));
    fixture.device.media.fail_choices(DeviceNotUsed {
        message: "the device is busy".to_owned(),
    });

    fixture.calls().choose_input(device_named("Headset"));

    assert_eq!(settings_of(&fixture.calls()).await.input, device_named("Headset"));
    assert_eq!(fixture.device.media.chosen().0, DeviceChoice::SystemDefault);
}

#[tokio::test]
async fn devices_that_cant_be_read_are_an_error_with_the_engines_text() {
    let fixture = account_in_lounge().await;
    let unreadable = AudioDevicesError {
        text: "the audio service isn't running".to_owned(),
    };
    fixture.device.media.fail_devices(unreadable.clone());

    assert_eq!(fixture.calls().audio_devices(), Err(unreadable));
}
