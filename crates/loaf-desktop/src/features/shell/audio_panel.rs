//! The audio panel: the device a call captures from and the one it plays
//! on, and how loud each is. A change applies at once.

use alloc::rc::Rc;

use gpui::{App, Div, Entity, IntoElement, ParentElement as _, RenderOnce, SharedString, Styled as _, Window, div};
use loaf_core::calls::{AudioDevice, AudioDeviceId, AudioDevices, DeviceChoice, Volume};

use crate::bridge::ObservedCall;
use crate::messages;
use crate::ui::list_row::IconName;
use crate::ui::select::{Select, SelectOption};
use crate::ui::slider::Slider;
use crate::ui::text::{Text, TextStyle};
use crate::ui::theme::{SPACE_2, SPACE_4};

/// What a select reports for the system's default.
const DEFAULT_KEY: &str = "default";
/// What starts the key a select reports for a device, before its id.
const DEVICE_KEY: &str = "device ";

/// What reading the machine's devices again runs.
type OnList = Rc<dyn Fn(&mut Window, &mut App)>;

/// The audio panel's two groups: "microphone" and "sound".
#[derive(IntoElement)]
pub struct AudioPanel {
    /// The machine's devices, as last read.
    devices: AudioDevices,
    /// The account's call, which holds the settings and takes the changes.
    call: Entity<ObservedCall>,
    /// Reads the machine's devices again, as a select's menu opens.
    on_list: OnList,
}

impl AudioPanel {
    /// The panel over `devices`, for the settings of `call`; `on_list`
    /// reads the devices again.
    pub fn new(
        devices: AudioDevices,
        call: Entity<ObservedCall>,
        on_list: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            devices,
            call,
            on_list: Rc::new(on_list),
        }
    }
}

/// One direction's devices as a select lists them.
struct Choices {
    /// The rows: the system's default, then each device. None on a machine
    /// with no device.
    options: Vec<SelectOption>,
    /// The row that is the current choice; `None` for a chosen device the
    /// machine doesn't have now.
    chosen: Option<usize>,
    /// What the select reads.
    label: SharedString,
}

impl Choices {
    /// The rows for `devices`, of which the system uses `default`, with
    /// `choice` the current one; `none` is what the select reads on a
    /// machine with no device.
    fn new(devices: &[AudioDevice], default: Option<&str>, choice: &DeviceChoice, none: &'static str) -> Self {
        if devices.is_empty() {
            return Self {
                options: Vec::new(),
                chosen: None,
                label: none.into(),
            };
        }
        let system_default = messages::system_default(default);
        let listed = devices
            .iter()
            .map(|device| SelectOption::new(format!("{DEVICE_KEY}{}", device.id.as_str()), device.name.clone()));
        let options = [SelectOption::new(DEFAULT_KEY, system_default.clone())]
            .into_iter()
            .chain(listed)
            .collect();
        let (chosen, label) = match choice {
            DeviceChoice::SystemDefault => (Some(0), system_default),
            DeviceChoice::Device(id) => (
                devices
                    .iter()
                    .position(|device| device.id == *id)
                    .map(|place| place.saturating_add(1)),
                // A device's id is its name.
                id.as_str().to_owned(),
            ),
        };
        Self {
            options,
            chosen,
            label: label.into(),
        }
    }
}

/// The choice a select reports as `key`.
fn choice_keyed(key: &str) -> DeviceChoice {
    key.strip_prefix(DEVICE_KEY).map_or(DeviceChoice::SystemDefault, |id| {
        DeviceChoice::Device(AudioDeviceId::from(id.to_owned()))
    })
}

/// A group titled `title`: a select over a slider.
fn draw_group(title: &'static str, select: Select, slider: Slider) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(SPACE_2)
        .child(Text::new(TextStyle::TitleSm, title))
        .child(select)
        .child(slider)
}

impl RenderOnce for AudioPanel {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let settings = self.call.read(cx).audio().clone();
        let devices = self.devices;
        let inputs = Choices::new(
            &devices.inputs,
            devices.default_input.as_deref(),
            &settings.input,
            messages::NO_INPUT_DEVICE,
        );
        let outputs = Choices::new(
            &devices.outputs,
            devices.default_output.as_deref(),
            &settings.output,
            messages::NO_OUTPUT_DEVICE,
        );
        let no_input = inputs.options.is_empty();
        let (list_inputs, list_outputs) = (Rc::clone(&self.on_list), self.on_list);
        let (input, output, microphone, sound) = (self.call.clone(), self.call.clone(), self.call.clone(), self.call);
        div()
            .flex()
            .flex_col()
            .gap(SPACE_4)
            .child(draw_group(
                messages::MICROPHONE,
                Select::new("input", inputs.label, inputs.options, inputs.chosen)
                    .on_open(move |window, cx| list_inputs(window, cx))
                    .on_choose(move |key, _, cx| input.read(cx).choose_input(choice_keyed(key))),
                Slider::new(
                    messages::MICROPHONE_VOLUME,
                    settings.microphone_volume.percent(),
                    Volume::TOP,
                )
                .icon(IconName::Mic)
                .disabled(no_input)
                .on_change(move |percent, _, cx| {
                    if let Ok(volume) = Volume::try_from(percent) {
                        microphone.read(cx).set_microphone_volume(volume);
                    }
                }),
            ))
            .child(draw_group(
                messages::SOUND,
                Select::new("output", outputs.label, outputs.options, outputs.chosen)
                    .on_open(move |window, cx| list_outputs(window, cx))
                    .on_choose(move |key, _, cx| output.read(cx).choose_output(choice_keyed(key))),
                Slider::new(messages::SOUND_VOLUME, settings.playback_volume.percent(), Volume::TOP)
                    .icon(IconName::Volume2)
                    .on_change(move |percent, _, cx| {
                        if let Ok(volume) = Volume::try_from(percent) {
                            sound.read(cx).set_playback_volume(volume);
                        }
                    }),
            ))
    }
}

#[cfg(test)]
mod unit_tests {
    use super::*;

    /// The device named `name`.
    fn device(name: &str) -> AudioDevice {
        AudioDevice {
            id: AudioDeviceId::from(name.to_owned()),
            name: name.to_owned(),
        }
    }

    #[test]
    fn a_chosen_device_the_machine_lacks_is_read_and_not_ticked() {
        let devices = [device("MacBook Pro Microphone")];
        let gone = DeviceChoice::Device(AudioDeviceId::from("Yeti Nano".to_owned()));
        let choices = Choices::new(&devices, Some("MacBook Pro Microphone"), &gone, "none");
        assert_eq!((choices.chosen, choices.label.as_ref()), (None, "Yeti Nano"));
        assert_eq!(choices.options.len(), 2);

        let here = DeviceChoice::Device(AudioDeviceId::from("MacBook Pro Microphone".to_owned()));
        let choices = Choices::new(&devices, Some("MacBook Pro Microphone"), &here, "none");
        assert_eq!(choices.chosen, Some(1));
    }

    #[test]
    fn a_reported_key_is_the_choice_it_was_listed_for() {
        // A device may be named like the default's key.
        for name in ["Yeti Nano", "default", "device "] {
            let listed = format!("{DEVICE_KEY}{name}");
            assert_eq!(
                choice_keyed(&listed),
                DeviceChoice::Device(AudioDeviceId::from(name.to_owned()))
            );
        }
        assert_eq!(choice_keyed(DEFAULT_KEY), DeviceChoice::SystemDefault);
    }
}
